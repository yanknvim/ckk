use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::context::{ContextTracker, ConversionContext};
use crate::dict::{Candidate, CandidateSource, DictionaryManager};
use crate::kana::hiragana_to_katakana;
use crate::romaji::{RomajiBuffer, RomajiTable};
use crate::zenz::NeuralConverter;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputMode {
    Hiragana,
    Katakana,
    Latin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    Char(char),
    Space,
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyEvent {
    pub key: Key,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreeditView {
    /// Display string (e.g. "▽きょう" or "▼今日" or pending romaji "k")
    pub text: String,
    pub cursor_bytes: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateView {
    pub items: Vec<Candidate>,
    pub selected: usize,
    /// True when showing Stage-1 live preview during ▽ (not yet in ▼ selection mode)
    pub is_preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineOutput {
    pub consumed: bool,
    pub commit: Option<String>,
    pub preedit: PreeditView,
    pub candidates: CandidateView,
    /// True when ▽ reading changed and caller should run debounced `refresh_preview()`
    pub preview_needed: bool,
    pub mode: InputMode,
}

#[derive(Debug, Clone)]
enum State {
    Direct,
    Preedit {
        reading: String,
        abbrev: bool,
        preview: Option<Candidate>,
        preview_reading: String,
    },
    Converting {
        reading: String,
        abbrev: bool,
        candidates: Vec<Candidate>,
        index: usize,
        context: ConversionContext,
        expanded: bool,
    },
}

pub struct CkkEngine {
    config: Config,
    mode: InputMode,
    state: State,
    romaji: RomajiBuffer,
    dict: DictionaryManager,
    converter: Arc<dyn NeuralConverter>,
    context_tracker: ContextTracker,
}

impl CkkEngine {
    pub fn new(
        config: Config,
        dict: DictionaryManager,
        converter: Arc<dyn NeuralConverter>,
    ) -> Self {
        let table = RomajiTable::load_with_custom(config.resolved_custom_romaji_path().as_deref());
        Self {
            config,
            mode: InputMode::Hiragana,
            state: State::Direct,
            romaji: RomajiBuffer::new(table),
            dict,
            converter,
            context_tracker: ContextTracker::default(),
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn mode(&self) -> InputMode {
        self.mode
    }

    pub fn is_in_preedit(&self) -> bool {
        matches!(self.state, State::Preedit { .. })
    }

    pub fn reset_context(&mut self) {
        self.context_tracker.reset();
    }

    pub fn reset_session(&mut self) {
        self.state = State::Direct;
        self.romaji.clear();
        self.context_tracker.reset();
    }

    pub fn add_user_entry(&mut self, reading: &str, surface: &str) -> std::io::Result<()> {
        self.dict.add_user_entry(reading, surface)
    }

    fn resolve_context(
        &self,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> ConversionContext {
        self.context_tracker.resolve(
            surrounding_left,
            surrounding_right,
            self.config.zenz.max_left_context_chars,
            self.config.zenz.max_right_context_chars,
        )
    }

    fn format_direct_kana(&self, hiragana: &str) -> String {
        match self.mode {
            InputMode::Katakana => hiragana_to_katakana(hiragana),
            InputMode::Hiragana | InputMode::Latin => hiragana.to_string(),
        }
    }

    /// Stage-1 incremental preview refresh (fast Greedy + user-dict exact match).
    /// Called after the configured debounce while in ▽ state.
    pub fn refresh_preview(
        &mut self,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        let ctx = self.resolve_context(surrounding_left, surrounding_right);
        if let State::Preedit {
            reading,
            abbrev,
            preview,
            preview_reading,
        } = &mut self.state
        {
            let effective_reading = if !*abbrev && self.romaji.pending() == "n" {
                format!("{reading}ん")
            } else {
                reading.clone()
            };

            if effective_reading.is_empty() {
                *preview = None;
                preview_reading.clear();
            } else if *preview_reading != effective_reading {
                // Layer 1: user dictionary exact match takes immediate top priority
                let cand = if let Some(user_cand) = self.dict.first_user_match(&effective_reading) {
                    Some(user_cand)
                } else if let Some((surface, _score)) =
                    self.converter
                        .convert_greedy(&effective_reading, &ctx, *abbrev)
                {
                    Some(Candidate {
                        surface,
                        annotation: None,
                        source: CandidateSource::Zenz,
                    })
                } else {
                    self.dict
                        .merge_candidates(&effective_reading, &ctx.left, Vec::new())
                        .into_iter()
                        .next()
                };
                *preview = cand;
                *preview_reading = effective_reading;
            }
        }
        self.snapshot(false, None, false)
    }

    /// Main key event entry point.
    pub fn process_key(
        &mut self,
        event: &KeyEvent,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        // Pass through Alt shortcuts untouched.
        if event.alt {
            return self.snapshot(false, None, false);
        }

        // Ctrl-j returns from Latin mode to Hiragana mode (SKK convention).
        if event.ctrl && matches!(event.key, Key::Char('j') | Key::Char('J')) {
            if self.mode == InputMode::Latin {
                self.mode = InputMode::Hiragana;
                return self.snapshot(true, None, false);
            }
        }

        // Latin mode passes everything through directly.
        if self.mode == InputMode::Latin {
            if matches!(event.key, Key::Enter | Key::Left | Key::Right | Key::Up | Key::Down) {
                self.context_tracker.reset();
            } else if let Key::Char(c) = event.key {
                if !event.ctrl {
                    let mut s = String::new();
                    s.push(c);
                    self.context_tracker.push_committed(&s);
                }
            }
            return self.snapshot(false, None, false);
        }

        match self.state.clone() {
            State::Direct => self.handle_direct(event),
            State::Preedit { .. } => self.handle_preedit(event, surrounding_left, surrounding_right),
            State::Converting { .. } => {
                self.handle_converting(event, surrounding_left, surrounding_right)
            }
        }
    }

    fn handle_direct(&mut self, event: &KeyEvent) -> EngineOutput {
        // Ctrl combinations in Direct mode
        if event.ctrl {
            match event.key {
                Key::Char('j') | Key::Char('J') => {
                    let flushed = self.romaji.flush_n();
                    let committed = if flushed.is_empty() {
                        None
                    } else {
                        let out = self.format_direct_kana(&flushed);
                        self.context_tracker.push_committed(&out);
                        Some(out)
                    };
                    self.romaji.clear();
                    return self.snapshot(true, committed, false);
                }
                Key::Char('g') | Key::Char('G') => {
                    if !self.romaji.is_empty() {
                        self.romaji.clear();
                        return self.snapshot(true, None, false);
                    }
                    return self.snapshot(false, None, false);
                }
                _ => return self.snapshot(false, None, false),
            }
        }

        match event.key {
            Key::Backspace => {
                if self.romaji.pop() {
                    return self.snapshot(true, None, false);
                }
                self.context_tracker.pop_char();
                self.snapshot(false, None, false)
            }
            Key::Enter => {
                let flushed = self.romaji.flush_n();
                self.romaji.clear();
                self.context_tracker.reset();
                if !flushed.is_empty() {
                    let out = self.format_direct_kana(&flushed);
                    return self.snapshot(true, Some(out), false);
                }
                self.snapshot(false, None, false)
            }
            Key::Left | Key::Right | Key::Up | Key::Down => {
                self.romaji.clear();
                self.context_tracker.reset();
                self.snapshot(false, None, false)
            }
            Key::Space => {
                let flushed = self.romaji.flush_n();
                self.romaji.clear();
                if !flushed.is_empty() {
                    let mut out = self.format_direct_kana(&flushed);
                    out.push(' ');
                    self.context_tracker.push_committed(&out);
                    return self.snapshot(true, Some(out), false);
                }
                self.context_tracker.push_committed(" ");
                self.snapshot(false, None, false)
            }
            Key::Tab | Key::Escape | Key::Other(_) => self.snapshot(false, None, false),
            Key::Char(ch) => self.handle_direct_char(ch, event.shift),
        }
    }

    fn handle_direct_char(&mut self, ch: char, shift: bool) -> EngineOutput {
        // Flush lone 'n' -> 'ん' before entering conversion or switching mode.
        let sticky = self.config.sticky_shift_char();

        // Sticky shift key (default ';') -> enter ▽ mode
        if sticky == Some(ch) && !shift {
            let mut commit = String::new();
            let flushed = self.romaji.flush_n();
            if !flushed.is_empty() {
                commit.push_str(&self.format_direct_kana(&flushed));
            }
            self.romaji.clear();
            if !commit.is_empty() {
                self.context_tracker.push_committed(&commit);
            }
            self.state = State::Preedit {
                reading: String::new(),
                abbrev: false,
                preview: None,
                preview_reading: String::new(),
            };
            return self.snapshot(
                true,
                if commit.is_empty() { None } else { Some(commit) },
                false,
            );
        }

        // Mode keys when romaji buffer is empty (or flush lone 'n' first)
        if !shift {
            match ch {
                'q' if self.romaji.is_empty() || self.romaji.pending() == "n" => {
                    let flushed = self.romaji.flush_n();
                    let commit = if flushed.is_empty() {
                        None
                    } else {
                        let out = self.format_direct_kana(&flushed);
                        self.context_tracker.push_committed(&out);
                        Some(out)
                    };
                    self.mode = match self.mode {
                        InputMode::Hiragana => InputMode::Katakana,
                        InputMode::Katakana => InputMode::Hiragana,
                        InputMode::Latin => InputMode::Hiragana,
                    };
                    return self.snapshot(true, commit, false);
                }
                'l' if self.romaji.is_empty() || self.romaji.pending() == "n" => {
                    let flushed = self.romaji.flush_n();
                    let commit = if flushed.is_empty() {
                        None
                    } else {
                        let out = self.format_direct_kana(&flushed);
                        self.context_tracker.push_committed(&out);
                        Some(out)
                    };
                    self.mode = InputMode::Latin;
                    return self.snapshot(true, commit, false);
                }
                '/' if self.romaji.is_empty() || self.romaji.pending() == "n" => {
                    let flushed = self.romaji.flush_n();
                    let commit = if flushed.is_empty() {
                        None
                    } else {
                        let out = self.format_direct_kana(&flushed);
                        self.context_tracker.push_committed(&out);
                        Some(out)
                    };
                    self.state = State::Preedit {
                        reading: String::new(),
                        abbrev: true,
                        preview: None,
                        preview_reading: String::new(),
                    };
                    return self.snapshot(true, commit, false);
                }
                _ => {}
            }
        }

        // Shift + ASCII uppercase letter -> enter ▽ mode and feed lowercased letter!
        if ch.is_ascii_uppercase() || (shift && ch.is_ascii_alphabetic()) {
            let mut commit = String::new();
            let flushed = self.romaji.flush_n();
            if !flushed.is_empty() {
                commit.push_str(&self.format_direct_kana(&flushed));
            }
            self.romaji.clear();
            if !commit.is_empty() {
                self.context_tracker.push_committed(&commit);
            }

            let lower = ch.to_ascii_lowercase();
            let produced = self.romaji.push(lower);
            let preview_needed = !produced.is_empty();
            self.state = State::Preedit {
                reading: produced,
                abbrev: false,
                preview: None,
                preview_reading: String::new(),
            };
            return self.snapshot(
                true,
                if commit.is_empty() { None } else { Some(commit) },
                preview_needed,
            );
        }

        // Standard direct romaji input -> immediate commit!
        let produced = self.romaji.push(ch);
        if produced.is_empty() {
            return self.snapshot(true, None, false);
        }
        let out = self.format_direct_kana(&produced);
        self.context_tracker.push_committed(&out);
        self.snapshot(true, Some(out), false)
    }

    fn handle_preedit(
        &mut self,
        event: &KeyEvent,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        // Ctrl-j: commit reading as-is (SKK convention)
        if event.ctrl && matches!(event.key, Key::Char('j') | Key::Char('J')) {
            return self.commit_preedit_literal();
        }
        // Ctrl-g: abort ▽ and discard reading
        if event.ctrl && matches!(event.key, Key::Char('g') | Key::Char('G')) {
            self.romaji.clear();
            self.state = State::Direct;
            return self.snapshot(true, None, false);
        }
        if event.ctrl {
            return self.snapshot(true, None, false);
        }

        match event.key {
            Key::Escape => {
                self.romaji.clear();
                self.state = State::Direct;
                self.snapshot(true, None, false)
            }
            Key::Enter => self.commit_preedit_literal(),
            Key::Backspace => {
                if self.romaji.pop() {
                    return self.snapshot(true, None, false);
                }
                let mut cancel = false;
                let mut preview_needed = false;
                if let State::Preedit {
                    reading,
                    preview,
                    preview_reading,
                    ..
                } = &mut self.state
                {
                    if reading.pop().is_some() {
                        *preview = None;
                        preview_reading.clear();
                        preview_needed = !reading.is_empty();
                    } else {
                        cancel = true;
                    }
                }
                if cancel {
                    self.state = State::Direct;
                }
                self.snapshot(true, None, preview_needed)
            }
            Key::Space => self.enter_converting(surrounding_left, surrounding_right),
            Key::Tab => self.commit_preedit_top_candidate(surrounding_left, surrounding_right),
            Key::Char(ch) => self.handle_preedit_char(ch, event.shift),
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Other(_) => {
                self.snapshot(true, None, false)
            }
        }
    }

    fn handle_preedit_char(&mut self, ch: char, shift: bool) -> EngineOutput {
        let sticky = self.config.sticky_shift_char();

        let abbrev = matches!(self.state, State::Preedit { abbrev: true, .. });
        if abbrev {
            if let State::Preedit {
                reading,
                preview,
                preview_reading,
                ..
            } = &mut self.state
            {
                reading.push(ch);
                *preview = None;
                preview_reading.clear();
            }
            return self.snapshot(true, None, true);
        }

        // Ignore additional sticky shift keys inside ▽ (Q18=A).
        if sticky == Some(ch) && !shift {
            return self.snapshot(true, None, false);
        }

        // 'q' inside ▽ converts reading to katakana and commits immediately (Q16=A).
        if ch == 'q' && !shift && (self.romaji.is_empty() || self.romaji.pending() == "n") {
            let tail_n = self.romaji.flush_n();
            self.romaji.clear();
            let reading = match std::mem::replace(&mut self.state, State::Direct) {
                State::Preedit { mut reading, .. } => {
                    reading.push_str(&tail_n);
                    reading
                }
                _ => String::new(),
            };
            if reading.is_empty() {
                return self.snapshot(true, None, false);
            }
            let katakana = hiragana_to_katakana(&reading);
            self.context_tracker.push_committed(&katakana);
            return self.snapshot(true, Some(katakana), false);
        }

        // Second Shift / uppercase letter inside ▽: NO okurigana sub-state; append as lowercase (Q18=A).
        let input_ch = if ch.is_ascii_uppercase() {
            ch.to_ascii_lowercase()
        } else {
            ch
        };

        let produced = self.romaji.push(input_ch);
        let mut preview_needed = false;
        if !produced.is_empty() {
            if let State::Preedit {
                reading,
                preview,
                preview_reading,
                ..
            } = &mut self.state
            {
                reading.push_str(&produced);
                *preview = None;
                preview_reading.clear();
                preview_needed = true;
            }
        }
        self.snapshot(true, None, preview_needed)
    }

    fn commit_preedit_literal(&mut self) -> EngineOutput {
        let tail_n = self.romaji.flush_n();
        self.romaji.clear();
        let (mut reading, abbrev) = match std::mem::replace(&mut self.state, State::Direct) {
            State::Preedit { reading, abbrev, .. } => (reading, abbrev),
            _ => (String::new(), false),
        };
        if !abbrev {
            reading.push_str(&tail_n);
        }
        if reading.is_empty() {
            return self.snapshot(true, None, false);
        }
        let out = if abbrev {
            reading
        } else {
            self.format_direct_kana(&reading)
        };
        self.context_tracker.push_committed(&out);
        self.snapshot(true, Some(out), false)
    }

    fn commit_preedit_top_candidate(
        &mut self,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        let ctx = self.resolve_context(surrounding_left, surrounding_right);
        let tail_n = self.romaji.flush_n();
        self.romaji.clear();

        let (mut reading, abbrev, cached_preview, cached_reading) =
            match std::mem::replace(&mut self.state, State::Direct) {
                State::Preedit {
                    reading,
                    abbrev,
                    preview,
                    preview_reading,
                } => (reading, abbrev, preview, preview_reading),
                _ => return self.snapshot(true, None, false),
            };
        if !abbrev {
            reading.push_str(&tail_n);
        }
        if reading.is_empty() {
            return self.snapshot(true, None, false);
        }

        let top = if cached_reading == reading && cached_preview.is_some() {
            cached_preview.unwrap().surface
        } else if let Some(u) = self.dict.first_user_match(&reading) {
            u.surface
        } else if let Some((surface, _)) = self.converter.convert_greedy(&reading, &ctx, abbrev) {
            surface
        } else {
            self.dict
                .merge_candidates(&reading, &ctx.left, Vec::new())
                .into_iter()
                .next()
                .map(|c| c.surface)
                .unwrap_or_else(|| reading.clone())
        };

        self.dict.record_selection(&reading, &ctx.left, &top);
        self.context_tracker.push_committed(&top);
        self.snapshot(true, Some(top), false)
    }

    /// Stage 1 -> Stage 2 transition on Space inside ▽.
    /// Always enters ▼ at candidate index 0 (deterministic, zero race condition).
    fn enter_converting(
        &mut self,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        let ctx = self.resolve_context(surrounding_left, surrounding_right);
        let tail_n = self.romaji.flush_n();
        self.romaji.clear();

        let (mut reading, abbrev, cached_preview, cached_reading) = match &self.state {
            State::Preedit {
                reading,
                abbrev,
                preview,
                preview_reading,
            } => (
                reading.clone(),
                *abbrev,
                preview.clone(),
                preview_reading.clone(),
            ),
            _ => return self.snapshot(true, None, false),
        };
        if !abbrev {
            reading.push_str(&tail_n);
        }
        if reading.is_empty() {
            self.state = State::Direct;
            return self.snapshot(true, None, false);
        }

        // Fast path: if Stage-1 preview already matched this exact reading, enter ▼ immediately
        // (0ms perceived latency) and lazily expand beam candidates on 2nd Space!
        if cached_reading == reading {
            if let Some(first_cand) = cached_preview {
                let mut initial = vec![first_cand.clone()];
                // Also include any fast dictionary matches immediately without blocking on beam search.
                let dict_only = self.dict.merge_candidates(&reading, &ctx.left, Vec::new());
                for c in dict_only {
                    if !initial.iter().any(|x| x.surface == c.surface) {
                        initial.push(c);
                    }
                }
                if !initial.iter().any(|x| x.surface == reading) {
                    initial.push(Candidate {
                        surface: reading.clone(),
                        annotation: None,
                        source: CandidateSource::Zenz,
                    });
                }

                self.state = State::Converting {
                    reading,
                    abbrev,
                    candidates: initial,
                    index: 0,
                    context: ctx,
                    expanded: !self.converter.is_available(),
                };
                return self.snapshot(true, None, false);
            }
        }

        // Otherwise run full Stage-2 beam search + 4-layer merge right now.
        let candidates = self.build_full_candidates(&reading, &ctx, abbrev);
        self.state = State::Converting {
            reading,
            abbrev,
            candidates,
            index: 0,
            context: ctx,
            expanded: true,
        };
        self.snapshot(true, None, false)
    }

    fn build_full_candidates(
        &self,
        reading: &str,
        ctx: &ConversionContext,
        abbrev: bool,
    ) -> Vec<Candidate> {
        let mut zenz_cands = if self.converter.is_available() {
            let beam = self.converter.convert_beam(
                reading,
                ctx,
                self.config.zenz.beam_width,
                abbrev,
            );
            if beam.is_empty() {
                self.converter
                    .convert_greedy(reading, ctx, abbrev)
                    .into_iter()
                    .collect()
            } else {
                beam
            }
        } else {
            Vec::new()
        };

        // Ensure greedy top-1 is always present if beam search pruned it.
        if zenz_cands.is_empty() && self.converter.is_available() {
            if let Some(g) = self.converter.convert_greedy(reading, ctx, abbrev) {
                zenz_cands.push(g);
            }
        }

        let mut merged = self.dict.merge_candidates(reading, &ctx.left, zenz_cands);
        if !merged.iter().any(|c| c.surface == reading) {
            merged.push(Candidate {
                surface: reading.to_string(),
                annotation: None,
                source: CandidateSource::Zenz,
            });
        }
        merged
    }

    fn ensure_expanded(&mut self) {
        let needs = matches!(self.state, State::Converting { expanded: false, .. });
        if !needs {
            return;
        }
        let (reading, abbrev, ctx, current_surface) = match &self.state {
            State::Converting {
                reading,
                abbrev,
                context,
                candidates,
                index,
                ..
            } => (
                reading.clone(),
                *abbrev,
                context.clone(),
                candidates.get(*index).map(|c| c.surface.clone()),
            ),
            _ => return,
        };

        let mut full = self.build_full_candidates(&reading, &ctx, abbrev);
        // Keep the already-shown first candidate at position 0 so cycling to index 1 never repeats it!
        if let Some(cur) = current_surface {
            if let Some(pos) = full.iter().position(|c| c.surface == cur) {
                if pos != 0 {
                    let item = full.remove(pos);
                    full.insert(0, item);
                }
            }
        }

        if let State::Converting {
            candidates,
            expanded,
            ..
        } = &mut self.state
        {
            *candidates = full;
            *expanded = true;
        }
    }

    fn handle_converting(
        &mut self,
        event: &KeyEvent,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        // Ctrl-j or Enter: commit selected candidate
        if (event.ctrl && matches!(event.key, Key::Char('j') | Key::Char('J')))
            || (!event.ctrl && matches!(event.key, Key::Enter))
        {
            return self.commit_converting_selected();
        }

        // Backspace / Ctrl-g / Escape: return to ▽ keeping reading intact (Q18=A)
        if (event.ctrl && matches!(event.key, Key::Char('g') | Key::Char('G')))
            || (!event.ctrl && matches!(event.key, Key::Backspace | Key::Escape))
        {
            if let State::Converting { reading, abbrev, .. } =
                std::mem::replace(&mut self.state, State::Direct)
            {
                self.state = State::Preedit {
                    reading,
                    abbrev,
                    preview: None,
                    preview_reading: String::new(),
                };
            }
            return self.snapshot(true, None, false);
        }

        if event.ctrl {
            return self.snapshot(true, None, false);
        }

        match event.key {
            Key::Space | Key::Down => {
                self.ensure_expanded();
                if let State::Converting {
                    candidates, index, ..
                } = &mut self.state
                {
                    if !candidates.is_empty() {
                        *index = (*index + 1) % candidates.len();
                    }
                }
                self.snapshot(true, None, false)
            }
            Key::Char('x') if !event.shift => {
                let mut back_to_preedit = false;
                if let State::Converting { index, .. } = &mut self.state {
                    if *index == 0 {
                        back_to_preedit = true;
                    } else {
                        *index -= 1;
                    }
                }
                if back_to_preedit {
                    if let State::Converting { reading, abbrev, .. } =
                        std::mem::replace(&mut self.state, State::Direct)
                    {
                        self.state = State::Preedit {
                            reading,
                            abbrev,
                            preview: None,
                            preview_reading: String::new(),
                        };
                    }
                }
                self.snapshot(true, None, false)
            }
            Key::Up => {
                if let State::Converting { index, .. } = &mut self.state {
                    if *index > 0 {
                        *index -= 1;
                    }
                }
                self.snapshot(true, None, false)
            }
            Key::Tab => self.commit_converting_selected(),
            // Any other printable key: IMPLICIT COMMIT + re-process in Direct mode!
            Key::Char(_) => {
                let committed = self.take_converting_selected();
                let mut next = self.process_key(event, surrounding_left, surrounding_right);
                next.commit = match (committed, next.commit) {
                    (Some(mut a), Some(b)) => {
                        a.push_str(&b);
                        Some(a)
                    }
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                next
            }
            Key::Left | Key::Right | Key::Other(_) => {
                let committed = self.take_converting_selected();
                self.context_tracker.reset();
                self.snapshot(false, committed, false)
            }
            Key::Enter | Key::Backspace | Key::Escape => unreachable!(),
        }
    }

    fn take_converting_selected(&mut self) -> Option<String> {
        let State::Converting {
            reading,
            candidates,
            index,
            context,
            ..
        } = std::mem::replace(&mut self.state, State::Direct)
        else {
            return None;
        };
        let surface = candidates
            .get(index)
            .map(|c| c.surface.clone())
            .unwrap_or(reading.clone());
        self.dict.record_selection(&reading, &context.left, &surface);
        self.context_tracker.push_committed(&surface);
        Some(surface)
    }

    fn commit_converting_selected(&mut self) -> EngineOutput {
        let committed = self.take_converting_selected();
        self.snapshot(true, committed, false)
    }

    /// Select a candidate directly by index (e.g. mouse click in fcitx5 candidate panel).
    pub fn select_candidate(&mut self, idx: usize) -> EngineOutput {
        match &self.state {
            State::Converting { candidates, .. } if idx < candidates.len() => {
                if let State::Converting { index, .. } = &mut self.state {
                    *index = idx;
                }
                self.commit_converting_selected()
            }
            State::Preedit {
                reading,
                preview: Some(cand),
                ..
            } if idx == 0 => {
                let surface = cand.surface.clone();
                let reading = reading.clone();
                self.romaji.clear();
                self.state = State::Direct;
                let ctx = self.context_tracker.resolve(
                    None,
                    None,
                    self.config.zenz.max_left_context_chars,
                    0,
                );
                self.dict.record_selection(&reading, &ctx.left, &surface);
                self.context_tracker.push_committed(&surface);
                self.snapshot(true, Some(surface), false)
            }
            _ => self.snapshot(false, None, false),
        }
    }

    fn snapshot(
        &self,
        consumed: bool,
        commit: Option<String>,
        preview_needed: bool,
    ) -> EngineOutput {
        let (preedit, candidates) = match &self.state {
            State::Direct => {
                let text = self.romaji.pending().to_string();
                let cursor_bytes = text.len();
                (
                    PreeditView { text, cursor_bytes },
                    CandidateView::default(),
                )
            }
            State::Preedit {
                reading, preview, ..
            } => {
                let mut text = String::from("▽");
                text.push_str(reading);
                text.push_str(self.romaji.pending());
                let cursor_bytes = text.len();

                let cands = if self.config.show_live_preview {
                    if let Some(p) = preview {
                        CandidateView {
                            items: vec![p.clone()],
                            selected: 0,
                            is_preview: true,
                        }
                    } else {
                        CandidateView::default()
                    }
                } else {
                    CandidateView::default()
                };

                (PreeditView { text, cursor_bytes }, cands)
            }
            State::Converting {
                candidates, index, ..
            } => {
                let surface = candidates
                    .get(*index)
                    .map(|c| c.surface.as_str())
                    .unwrap_or("");
                let text = format!("▼{surface}");
                let cursor_bytes = text.len();
                (
                    PreeditView { text, cursor_bytes },
                    CandidateView {
                        items: candidates.clone(),
                        selected: *index,
                        is_preview: false,
                    },
                )
            }
        };

        EngineOutput {
            consumed,
            commit,
            preedit,
            candidates,
            preview_needed,
            mode: self.mode,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockZenz;

    impl NeuralConverter for MockZenz {
        fn is_available(&self) -> bool {
            true
        }

        fn convert_greedy(
            &self,
            reading: &str,
            ctx: &ConversionContext,
            _abbrev: bool,
        ) -> Option<(String, f32)> {
            self.convert_beam(reading, ctx, 4, _abbrev).into_iter().next()
        }

        fn convert_beam(
            &self,
            reading: &str,
            ctx: &ConversionContext,
            _beam_width: usize,
            _abbrev: bool,
        ) -> Vec<(String, f32)> {
            match reading {
                "きょう" => vec![("今日".into(), -0.1), ("京".into(), -1.2)],
                "てんき" => vec![("天気".into(), -0.1), ("転機".into(), -1.4)],
                "かく" => vec![("書く".into(), -0.1), ("各".into(), -1.0)],
                "はし" => {
                    if ctx.right.contains("渡る") {
                        vec![("橋".into(), -0.1), ("箸".into(), -1.5)]
                    } else if ctx.left.contains("ご飯") {
                        vec![("箸".into(), -0.1), ("橋".into(), -1.5)]
                    } else {
                        vec![("端".into(), -0.2), ("橋".into(), -0.5)]
                    }
                }
                "skk" => vec![("SKK".into(), -0.1)],
                _ => vec![(reading.into(), -0.5)],
            }
        }
    }

    fn key_char(c: char) -> KeyEvent {
        KeyEvent {
            key: Key::Char(c),
            shift: c.is_ascii_uppercase(),
            ctrl: false,
            alt: false,
        }
    }

    fn key(k: Key) -> KeyEvent {
        KeyEvent {
            key: k,
            shift: false,
            ctrl: false,
            alt: false,
        }
    }

    fn type_sequence(engine: &mut CkkEngine, events: &[KeyEvent]) -> String {
        let mut committed = String::new();
        for ev in events {
            let out = engine.process_key(ev, None, None);
            if let Some(c) = out.commit {
                committed.push_str(&c);
            }
        }
        committed
    }

    #[test]
    fn types_kyou_space_haii_tenki_space_desune() {
        let mut engine = CkkEngine::new(
            Config::default(),
            DictionaryManager::in_memory(),
            Arc::new(MockZenz),
        );

        let mut events = Vec::new();
        for c in ";kyou".chars() {
            events.push(key_char(c));
        }
        events.push(key(Key::Space));
        for c in "haii;tenki".chars() {
            events.push(key_char(c));
        }
        events.push(key(Key::Space));
        for c in "desune.".chars() {
            events.push(key_char(c));
        }

        let result = type_sequence(&mut engine, &events);
        assert_eq!(result, "今日はいい天気ですね。");
    }

    #[test]
    fn okurigana_shift_not_needed_and_accidental_shift_safe() {
        let mut engine = CkkEngine::new(
            Config::default(),
            DictionaryManager::in_memory(),
            Arc::new(MockZenz),
        );

        // ";kaku<Space><Enter>" -> "書く"
        let mut evs: Vec<KeyEvent> = ";kaku".chars().map(key_char).collect();
        evs.push(key(Key::Space));
        evs.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs), "書く");

        // Accidental SKK habit "KaKu<Space><Enter>" -> still "書く" (no broken okurigana state)
        let mut evs2: Vec<KeyEvent> = "KaKu".chars().map(key_char).collect();
        evs2.push(key(Key::Space));
        evs2.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs2), "書く");
    }

    #[test]
    fn space_is_deterministic_even_after_live_preview() {
        let mut engine = CkkEngine::new(
            Config::default(),
            DictionaryManager::in_memory(),
            Arc::new(MockZenz),
        );

        for c in ";kyou".chars() {
            engine.process_key(&key_char(c), None, None);
        }
        let preview = engine.refresh_preview(None, None);
        assert_eq!(preview.preedit.text, "▽きょう");
        assert!(preview.candidates.is_preview);
        assert_eq!(preview.candidates.items[0].surface, "今日");

        // 1st Space MUST enter ▼今日 (index 0), NOT skip to index 1!
        let conv1 = engine.process_key(&key(Key::Space), None, None);
        assert_eq!(conv1.preedit.text, "▼今日");
        assert!(!conv1.candidates.is_preview);
        assert_eq!(conv1.candidates.selected, 0);

        // 2nd Space moves to candidate #2 ("京")
        let conv2 = engine.process_key(&key(Key::Space), None, None);
        assert_eq!(conv2.preedit.text, "▼京");
        assert_eq!(conv2.candidates.selected, 1);

        // 'x' moves back to "今日"
        let conv3 = engine.process_key(&key_char('x'), None, None);
        assert_eq!(conv3.preedit.text, "▼今日");
    }

    #[test]
    fn right_context_disambiguates_homophones() {
        let mut engine = CkkEngine::new(
            Config::default(),
            DictionaryManager::in_memory(),
            Arc::new(MockZenz),
        );

        for c in ";hasi".chars() {
            engine.process_key(&key_char(c), Some("川にかかる"), Some("を渡る"));
        }
        let out = engine.process_key(&key(Key::Space), Some("川にかかる"), Some("を渡る"));
        assert_eq!(out.preedit.text, "▼橋");
    }

    #[test]
    fn preedit_enter_commits_hiragana_and_tab_commits_top_candidate() {
        let mut engine = CkkEngine::new(
            Config::default(),
            DictionaryManager::in_memory(),
            Arc::new(MockZenz),
        );

        // Enter in ▽ commits hiragana
        let mut evs: Vec<KeyEvent> = ";kyou".chars().map(key_char).collect();
        evs.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs), "きょう");

        // Tab in ▽ commits candidate #1 immediately
        let mut evs2: Vec<KeyEvent> = ";kyou".chars().map(key_char).collect();
        evs2.push(key(Key::Tab));
        assert_eq!(type_sequence(&mut engine, &evs2), "今日");
    }

    #[test]
    fn modes_katakana_latin_and_abbrev_work() {
        let mut engine = CkkEngine::new(
            Config::default(),
            DictionaryManager::in_memory(),
            Arc::new(MockZenz),
        );

        // q inside ▽ converts reading to katakana
        let mut evs: Vec<KeyEvent> = ";tenkiq".chars().map(key_char).collect();
        assert_eq!(type_sequence(&mut engine, &evs), "テンキ");

        // / enters abbrev mode
        evs = "/skk".chars().map(key_char).collect();
        evs.push(key(Key::Space));
        evs.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs), "SKK");

        // l enters Latin mode, Ctrl-j returns
        engine.process_key(&key_char('l'), None, None);
        assert_eq!(engine.mode(), InputMode::Latin);
        let out = engine.process_key(&key_char('a'), None, None);
        assert!(!out.consumed);
        engine.process_key(
            &KeyEvent {
                key: Key::Char('j'),
                shift: false,
                ctrl: true,
                alt: false,
            },
            None,
            None,
        );
        assert_eq!(engine.mode(), InputMode::Hiragana);
    }
}
