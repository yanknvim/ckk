use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::context::{ContextTracker, ConversionContext};
use crate::dict::{Candidate, CandidateSource, DictionaryManager};
use crate::kana::{ascii_to_fullwidth, hiragana_to_halfwidth_katakana, hiragana_to_katakana};
use crate::romaji::{RomajiBuffer, RomajiTable};
use crate::zenz::NeuralConverter;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputMode {
    Hiragana,
    Katakana,
    HalfWidthKatakana,
    Latin,
    FullWidthLatin,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreeditKind {
    Kana,
    Abbrev,
    InlineEnglish,
}

#[derive(Debug, Clone)]
enum State {
    Direct,
    Preedit {
        reading: String,
        kind: PreeditKind,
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
    dict: Arc<RwLock<DictionaryManager>>,
    converter: Arc<dyn NeuralConverter>,
    context_tracker: ContextTracker,
}

impl CkkEngine {
    pub fn new(
        config: Config,
        dict: Arc<RwLock<DictionaryManager>>,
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

    pub fn mode(&self) -> InputMode {
        self.mode
    }

    /// Commit any active composition (converting candidate, preedit text, or pending 'n')
    /// and return to Direct state. Used by IME frontends when focus/cursor moves mid-composition.
    pub fn commit_composition(&mut self) -> EngineOutput {
        let committed = match &self.state {
            State::Converting { .. } => self.take_converting_selected(),
            State::Preedit { .. } => self.take_preedit_literal(),
            State::Direct => {
                let flushed = self.flush_pending_n();
                self.romaji.clear();
                flushed
            }
        };
        self.context_tracker.reset();
        self.snapshot(true, committed, false)
    }

    /// Explicitly switch input mode (e.g. from macOS Input Menu or JIS 英数/かな keys),
    /// committing any active composition cleanly first.
    pub fn set_mode(&mut self, mode: InputMode) -> EngineOutput {
        let committed = match &self.state {
            State::Converting { .. } => self.take_converting_selected(),
            State::Preedit { .. } => self.take_preedit_literal(),
            State::Direct => {
                let flushed = self.flush_pending_n();
                self.romaji.clear();
                flushed
            }
        };
        self.mode = mode;
        self.snapshot(true, committed, false)
    }

    pub fn reset_session(&mut self) {
        self.state = State::Direct;
        self.romaji.clear();
        self.context_tracker.reset();
    }

    fn flush_pending_n(&mut self) -> Option<String> {
        let flushed = self.romaji.flush_n();
        if flushed.is_empty() {
            return None;
        }
        let out = self.format_direct_kana(&flushed);
        self.context_tracker.push_committed(&out);
        Some(out)
    }

    fn preview_top_candidate(
        &self,
        reading: &str,
        ctx: &ConversionContext,
        abbrev: bool,
    ) -> Option<Candidate> {
        if let Ok(dict) = self.dict.read() {
            if let Some(user_cand) = dict.first_user_match(reading) {
                return Some(user_cand);
            }
            if let Some(learned_cand) = dict.top_learned_for_context(reading, &ctx.left) {
                return Some(learned_cand);
            }
        }
        if let Some((surface, _score)) = self.converter.convert_greedy(reading, ctx, abbrev) {
            return Some(Candidate {
                surface,
                annotation: None,
                source: CandidateSource::Zenz,
            });
        }
        self.dict
            .read()
            .ok()?
            .merge_candidates(reading, &ctx.left, Vec::new())
            .into_iter()
            .next()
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
            InputMode::HalfWidthKatakana => hiragana_to_halfwidth_katakana(hiragana),
            InputMode::Hiragana | InputMode::Latin | InputMode::FullWidthLatin => {
                hiragana.to_string()
            }
        }
    }

    /// Stage-1 incremental preview refresh (user dict, learned context, then fast Greedy).
    /// Called after the configured debounce while in ▽ state.
    pub fn refresh_preview(
        &mut self,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        let ctx = self.resolve_context(surrounding_left, surrounding_right);
        let lookup = match &self.state {
            State::Preedit {
                reading,
                kind: PreeditKind::Kana,
                preview_reading,
                ..
            } => {
                let effective_reading = if self.romaji.pending() == "n" {
                    format!("{reading}ん")
                } else {
                    reading.clone()
                };
                Some((effective_reading, false, preview_reading.clone()))
            }
            State::Preedit {
                reading,
                kind: PreeditKind::Abbrev,
                preview_reading,
                ..
            } => Some((reading.clone(), true, preview_reading.clone())),
            _ => None,
        };

        if let Some((effective_reading, abbrev, prev_reading)) = lookup {
            if effective_reading.is_empty() {
                if let State::Preedit {
                    preview,
                    preview_reading,
                    ..
                } = &mut self.state
                {
                    *preview = None;
                    preview_reading.clear();
                }
            } else if prev_reading != effective_reading {
                let cand = self.preview_top_candidate(&effective_reading, &ctx, abbrev);
                if let State::Preedit {
                    preview,
                    preview_reading,
                    ..
                } = &mut self.state
                {
                    *preview = cand;
                    *preview_reading = effective_reading;
                }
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
        if event.ctrl
            && matches!(event.key, Key::Char('j') | Key::Char('J'))
            && matches!(self.mode, InputMode::Latin | InputMode::FullWidthLatin)
        {
            self.mode = InputMode::Hiragana;
            return self.snapshot(true, None, false);
        }

        // Latin mode passes everything through directly.
        if self.mode == InputMode::Latin {
            if matches!(
                event.key,
                Key::Enter | Key::Left | Key::Right | Key::Up | Key::Down
            ) {
                self.context_tracker.reset();
            } else if let Key::Char(c) = event.key
                && !event.ctrl
            {
                let mut s = String::new();
                s.push(c);
                self.context_tracker.push_committed(&s);
            }
            return self.snapshot(false, None, false);
        }

        // Full-width alphanumerics (SKK 全英モード): each key commits a full-width char.
        if self.mode == InputMode::FullWidthLatin {
            return self.handle_fullwidth_latin(event);
        }

        match &self.state {
            State::Direct => self.handle_direct(event),
            State::Preedit { .. } => {
                self.handle_preedit(event, surrounding_left, surrounding_right)
            }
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
                    let committed = self.flush_pending_n();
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
                Key::Char('q') | Key::Char('Q') => {
                    let committed = self.flush_pending_n();
                    self.romaji.clear();
                    self.mode = match self.mode {
                        InputMode::HalfWidthKatakana => InputMode::Hiragana,
                        InputMode::Hiragana
                        | InputMode::Katakana
                        | InputMode::Latin
                        | InputMode::FullWidthLatin => InputMode::HalfWidthKatakana,
                    };
                    return self.snapshot(true, committed, false);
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
            let commit = self.flush_pending_n();
            self.romaji.clear();
            self.state = State::Preedit {
                reading: String::new(),
                kind: PreeditKind::Kana,
                preview: None,
                preview_reading: String::new(),
            };
            return self.snapshot(true, commit, false);
        }

        // Mode keys when romaji buffer is empty (or flush lone 'n' first)
        if !shift && (self.romaji.is_empty() || self.romaji.pending() == "n") {
            match ch {
                'q' => {
                    let commit = self.flush_pending_n();
                    self.mode = match self.mode {
                        InputMode::Hiragana => InputMode::Katakana,
                        InputMode::Katakana
                        | InputMode::HalfWidthKatakana
                        | InputMode::Latin
                        | InputMode::FullWidthLatin => InputMode::Hiragana,
                    };
                    return self.snapshot(true, commit, false);
                }
                'l' => {
                    let commit = self.flush_pending_n();
                    self.mode = InputMode::Latin;
                    return self.snapshot(true, commit, false);
                }
                '/' => {
                    let commit = self.flush_pending_n();
                    self.state = State::Preedit {
                        reading: String::new(),
                        kind: PreeditKind::Abbrev,
                        preview: None,
                        preview_reading: String::new(),
                    };
                    return self.snapshot(true, commit, false);
                }
                _ => {}
            }
        }

        // Shift-L enters full-width alphanumerics mode (SKK 全英モード).
        if shift
            && matches!(ch, 'l' | 'L')
            && (self.romaji.is_empty() || self.romaji.pending() == "n")
        {
            let commit = self.flush_pending_n();
            self.mode = InputMode::FullWidthLatin;
            return self.snapshot(true, commit, false);
        }

        // Shift + ASCII letter -> start inline English preedit (e.g. Rust, TypeScript, API).
        if ch.is_ascii_uppercase() || (shift && ch.is_ascii_alphabetic()) {
            let commit = self.flush_pending_n();
            self.romaji.clear();
            let first = if shift { ch.to_ascii_uppercase() } else { ch };
            self.state = State::Preedit {
                reading: first.to_string(),
                kind: PreeditKind::InlineEnglish,
                preview: None,
                preview_reading: String::new(),
            };
            return self.snapshot(true, commit, false);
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

    fn handle_fullwidth_latin(&mut self, event: &KeyEvent) -> EngineOutput {
        match &event.key {
            // Shift-L toggles back to hiragana.
            Key::Char('l' | 'L') if event.shift && !event.ctrl => {
                self.mode = InputMode::Hiragana;
                self.snapshot(true, None, false)
            }
            Key::Char(c) if !event.ctrl => {
                let committed = ascii_to_fullwidth(&c.to_string());
                self.context_tracker.push_committed(&committed);
                self.snapshot(true, Some(committed), false)
            }
            Key::Space => {
                self.context_tracker.push_committed("　");
                self.snapshot(true, Some("　".to_string()), false)
            }
            Key::Enter | Key::Left | Key::Right | Key::Up | Key::Down => {
                self.context_tracker.reset();
                self.snapshot(false, None, false)
            }
            _ => self.snapshot(false, None, false),
        }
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
        // Ctrl-q inside ▽ (Kana): convert reading to half-width katakana and commit immediately
        if event.ctrl && matches!(event.key, Key::Char('q') | Key::Char('Q')) {
            if matches!(
                self.state,
                State::Preedit {
                    kind: PreeditKind::Kana,
                    ..
                }
            ) {
                return self.commit_preedit_kana(hiragana_to_halfwidth_katakana);
            }
            return self.snapshot(true, None, false);
        }
        if event.ctrl {
            return self.snapshot(true, None, false);
        }

        let is_inline_english = matches!(
            self.state,
            State::Preedit {
                kind: PreeditKind::InlineEnglish,
                ..
            }
        );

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
                    kind,
                    preview,
                    preview_reading,
                } = &mut self.state
                {
                    if reading.pop().is_some() {
                        *preview = None;
                        preview_reading.clear();
                        if *kind == PreeditKind::InlineEnglish && reading.is_empty() {
                            cancel = true;
                        } else {
                            preview_needed =
                                *kind != PreeditKind::InlineEnglish && !reading.is_empty();
                        }
                    } else {
                        cancel = true;
                    }
                }
                if cancel {
                    self.state = State::Direct;
                }
                self.snapshot(true, None, preview_needed)
            }
            Key::Space if is_inline_english => self.commit_inline_english_with_space(),
            Key::Space => self.enter_converting(surrounding_left, surrounding_right),
            Key::Tab => self.commit_preedit_top_candidate(surrounding_left, surrounding_right),
            Key::Char(ch) => self.handle_preedit_char(ch, event.shift),
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Other(_) if is_inline_english => {
                let committed = self.take_preedit_literal();
                self.context_tracker.reset();
                self.snapshot(false, committed, false)
            }
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Other(_) => {
                self.snapshot(true, None, false)
            }
        }
    }

    fn handle_preedit_char(&mut self, ch: char, shift: bool) -> EngineOutput {
        let sticky = self.config.sticky_shift_char();

        let kind = match self.state {
            State::Preedit { kind, .. } => kind,
            _ => return self.snapshot(true, None, false),
        };

        if kind == PreeditKind::InlineEnglish {
            // Sticky shift (default ';') commits English and starts ▽ kana conversion seamlessly.
            if sticky == Some(ch) && !shift {
                let committed = self.take_preedit_literal();
                self.state = State::Preedit {
                    reading: String::new(),
                    kind: PreeditKind::Kana,
                    preview: None,
                    preview_reading: String::new(),
                };
                return self.snapshot(true, committed, false);
            }
            let out_ch = if shift && ch.is_ascii_lowercase() {
                ch.to_ascii_uppercase()
            } else {
                ch
            };
            if let State::Preedit { reading, .. } = &mut self.state {
                reading.push(out_ch);
            }
            return self.snapshot(true, None, false);
        }

        if kind == PreeditKind::Abbrev {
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
            return self.commit_preedit_kana(hiragana_to_katakana);
        }

        // Second Shift / uppercase letter inside ▽: NO okurigana sub-state; append as lowercase (Q18=A).
        let input_ch = if ch.is_ascii_uppercase() {
            ch.to_ascii_lowercase()
        } else {
            ch
        };

        let produced = self.romaji.push(input_ch);
        let mut preview_needed = false;
        if !produced.is_empty()
            && let State::Preedit {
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
        self.snapshot(true, None, preview_needed)
    }

    fn commit_preedit_kana(&mut self, convert: fn(&str) -> String) -> EngineOutput {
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
        let converted = convert(&reading);
        self.context_tracker.push_committed(&converted);
        self.snapshot(true, Some(converted), false)
    }

    fn take_preedit_literal(&mut self) -> Option<String> {
        let tail_n = self.romaji.flush_n();
        self.romaji.clear();
        let (mut reading, kind) = match std::mem::replace(&mut self.state, State::Direct) {
            State::Preedit { reading, kind, .. } => (reading, kind),
            _ => return None,
        };
        if kind == PreeditKind::Kana {
            reading.push_str(&tail_n);
        }
        if reading.is_empty() {
            return None;
        }
        let out = if kind == PreeditKind::Kana {
            self.format_direct_kana(&reading)
        } else {
            reading
        };
        self.context_tracker.push_committed(&out);
        Some(out)
    }

    fn commit_preedit_literal(&mut self) -> EngineOutput {
        let committed = self.take_preedit_literal();
        self.snapshot(true, committed, false)
    }

    fn commit_inline_english_with_space(&mut self) -> EngineOutput {
        let Some(mut word) = self.take_preedit_literal() else {
            return self.snapshot(true, None, false);
        };
        word.push(' ');
        self.context_tracker.push_committed(" ");
        self.snapshot(true, Some(word), false)
    }

    fn commit_preedit_top_candidate(
        &mut self,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
    ) -> EngineOutput {
        let ctx = self.resolve_context(surrounding_left, surrounding_right);
        let tail_n = self.romaji.flush_n();
        self.romaji.clear();

        let (mut reading, kind, cached_preview, cached_reading) =
            match std::mem::replace(&mut self.state, State::Direct) {
                State::Preedit {
                    reading,
                    kind,
                    preview,
                    preview_reading,
                } => (reading, kind, preview, preview_reading),
                _ => return self.snapshot(true, None, false),
            };
        if kind == PreeditKind::Kana {
            reading.push_str(&tail_n);
        }
        if reading.is_empty() {
            return self.snapshot(true, None, false);
        }

        if kind == PreeditKind::InlineEnglish {
            let top = self
                .dict
                .read()
                .ok()
                .and_then(|d| d.first_user_match(&reading))
                .map(|c| c.surface)
                .unwrap_or(reading);
            self.context_tracker.push_committed(&top);
            return self.snapshot(true, Some(top), false);
        }

        let abbrev = kind == PreeditKind::Abbrev;
        let top = if cached_reading == reading
            && let Some(preview) = cached_preview
        {
            preview.surface
        } else {
            self.preview_top_candidate(&reading, &ctx, abbrev)
                .map(|c| c.surface)
                .unwrap_or_else(|| reading.clone())
        };

        if let Ok(mut dict) = self.dict.write() {
            dict.record_selection(&reading, &ctx.left, &top);
        }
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
                kind,
                preview,
                preview_reading,
            } => (
                reading.clone(),
                *kind == PreeditKind::Abbrev,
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
        if cached_reading == reading
            && let Some(first_cand) = cached_preview
        {
            let mut initial = vec![first_cand.clone()];
            // Also include any fast dictionary matches immediately without blocking on beam search.
            let dict_only = self
                .dict
                .read()
                .map(|d| d.merge_candidates(&reading, &ctx.left, Vec::new()))
                .unwrap_or_default();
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
        let zenz_cands = if self.converter.is_available() {
            let beam =
                self.converter
                    .convert_beam(reading, ctx, self.config.zenz.beam_width, abbrev);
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

        let mut merged = self
            .dict
            .read()
            .map(|d| d.merge_candidates(reading, &ctx.left, zenz_cands))
            .unwrap_or_default();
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
        let needs = matches!(
            self.state,
            State::Converting {
                expanded: false,
                ..
            }
        );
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
        if let Some(cur) = current_surface
            && let Some(pos) = full.iter().position(|c| c.surface == cur)
            && pos != 0
        {
            let item = full.remove(pos);
            full.insert(0, item);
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
            if let State::Converting {
                reading, abbrev, ..
            } = std::mem::replace(&mut self.state, State::Direct)
            {
                self.state = State::Preedit {
                    reading,
                    kind: if abbrev {
                        PreeditKind::Abbrev
                    } else {
                        PreeditKind::Kana
                    },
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
                    && !candidates.is_empty()
                {
                    *index = (*index + 1) % candidates.len();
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
                if back_to_preedit
                    && let State::Converting {
                        reading, abbrev, ..
                    } = std::mem::replace(&mut self.state, State::Direct)
                {
                    self.state = State::Preedit {
                        reading,
                        kind: if abbrev {
                            PreeditKind::Abbrev
                        } else {
                            PreeditKind::Kana
                        },
                        preview: None,
                        preview_reading: String::new(),
                    };
                }
                self.snapshot(true, None, false)
            }
            Key::Up => {
                if let State::Converting { index, .. } = &mut self.state
                    && *index > 0
                {
                    *index -= 1;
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
        if let Ok(mut dict) = self.dict.write() {
            dict.record_selection(&reading, &context.left, &surface);
        }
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
                kind,
                preview: Some(cand),
                ..
            } if idx == 0 => {
                let surface = cand.surface.clone();
                let mut reading = reading.clone();
                let kind = *kind;
                let tail_n = self.romaji.flush_n();
                self.romaji.clear();
                if kind == PreeditKind::Kana {
                    reading.push_str(&tail_n);
                }
                self.state = State::Direct;
                let ctx = self.context_tracker.resolve(
                    None,
                    None,
                    self.config.zenz.max_left_context_chars,
                    0,
                );
                if let Ok(mut dict) = self.dict.write() {
                    dict.record_selection(&reading, &ctx.left, &surface);
                }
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
                (PreeditView { text, cursor_bytes }, CandidateView::default())
            }
            State::Preedit {
                reading,
                kind,
                preview,
                ..
            } => {
                let text = if *kind == PreeditKind::InlineEnglish {
                    reading.clone()
                } else {
                    let mut t = String::from("▽");
                    t.push_str(reading);
                    t.push_str(self.romaji.pending());
                    t
                };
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
            self.convert_beam(reading, ctx, 4, _abbrev)
                .into_iter()
                .next()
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

    fn new_test_engine() -> CkkEngine {
        CkkEngine::new(
            Config::default(),
            Arc::new(RwLock::new(DictionaryManager::in_memory())),
            Arc::new(MockZenz),
        )
    }

    #[test]
    fn types_kyou_space_haii_tenki_space_desune() {
        let mut engine = new_test_engine();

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
        let mut engine = new_test_engine();

        // ";kaku<Space><Enter>" -> "書く"
        let mut evs: Vec<KeyEvent> = ";kaku".chars().map(key_char).collect();
        evs.push(key(Key::Space));
        evs.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs), "書く");

        // Accidental SKK okurigana Shift inside ▽ (";kaKu<Space><Enter>") -> still "書く"
        let mut evs2: Vec<KeyEvent> = ";kaKu".chars().map(key_char).collect();
        evs2.push(key(Key::Space));
        evs2.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs2), "書く");
    }

    #[test]
    fn shift_starts_inline_english_with_seamless_japanese_mixing() {
        let mut engine = new_test_engine();

        // "Rust<Enter>no;kaku<Space><Enter>" -> "Rustの書く"
        let mut evs: Vec<KeyEvent> = "Rust".chars().map(key_char).collect();
        evs.push(key(Key::Enter));
        evs.extend("no;kaku".chars().map(key_char));
        evs.push(key(Key::Space));
        evs.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs), "Rustの書く");

        // Space commits English + trailing half-width space: "TypeScript<Space>de;kaku<Space><Enter>"
        let mut evs2: Vec<KeyEvent> = "TypeScript".chars().map(key_char).collect();
        evs2.push(key(Key::Space));
        evs2.extend("de;kaku".chars().map(key_char));
        evs2.push(key(Key::Space));
        evs2.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs2), "TypeScript で書く");

        // Sticky shift ';' chains straight from English into ▽ conversion: "API;kyou<Space><Enter>" -> "API今日"
        let mut evs3: Vec<KeyEvent> = "API;kyou".chars().map(key_char).collect();
        evs3.push(key(Key::Space));
        evs3.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs3), "API今日");

        // Implicit commit from ▼ into Shift English + pending 'n' flush: ";kyou<Space>Rust<Enter>" -> "今日Rust"
        let mut evs4: Vec<KeyEvent> = ";kyou".chars().map(key_char).collect();
        evs4.push(key(Key::Space));
        evs4.extend("Rust".chars().map(key_char));
        evs4.push(key(Key::Enter));
        assert_eq!(type_sequence(&mut engine, &evs4), "今日Rust");

        // Backspace to empty exits inline English cleanly without leaving empty preedit.
        engine.process_key(&key_char('A'), None, None);
        let out = engine.process_key(&key(Key::Backspace), None, None);
        assert_eq!(out.preedit.text, "");
        assert_eq!(type_sequence(&mut engine, &[key_char('a')]), "あ");
    }

    #[test]
    fn space_is_deterministic_even_after_live_preview() {
        let mut engine = new_test_engine();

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
        let mut engine = new_test_engine();

        for c in ";hasi".chars() {
            engine.process_key(&key_char(c), Some("川にかかる"), Some("を渡る"));
        }
        let out = engine.process_key(&key(Key::Space), Some("川にかかる"), Some("を渡る"));
        assert_eq!(out.preedit.text, "▼橋");
    }

    #[test]
    fn preedit_enter_commits_hiragana_and_tab_commits_top_candidate() {
        let mut engine = new_test_engine();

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
        let mut engine = new_test_engine();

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

    #[test]
    fn shift_l_toggles_fullwidth_latin_mode() {
        let mut engine = new_test_engine();

        let enter = engine.process_key(&key_char('L'), None, None);
        assert!(enter.consumed);
        assert_eq!(enter.commit, None);
        assert_eq!(enter.mode, InputMode::FullWidthLatin);
        assert_eq!(engine.mode(), InputMode::FullWidthLatin);

        let evs: Vec<KeyEvent> = "Rust 1".chars().map(key_char).collect();
        assert_eq!(type_sequence(&mut engine, &evs), "Ｒｕｓｔ　１");

        // Shift-L leaves the mode without committing the key itself.
        let leave = engine.process_key(&key_char('L'), None, None);
        assert_eq!(leave.mode, InputMode::Hiragana);
        assert_eq!(leave.commit, None);

        // Ctrl-j also returns to Hiragana.
        engine.process_key(&key_char('L'), None, None);
        let ctrl_j = KeyEvent {
            key: Key::Char('j'),
            shift: false,
            ctrl: true,
            alt: false,
        };
        let back = engine.process_key(&ctrl_j, None, None);
        assert_eq!(back.mode, InputMode::Hiragana);
        assert_eq!(type_sequence(&mut engine, &[key_char('a')]), "あ");

        // Shift-L while composing ▽ is not a mode switch and appends lowercase 'l'.
        engine.process_key(&key_char(';'), None, None);
        engine.process_key(&key_char('k'), None, None);
        let composing = engine.process_key(&key_char('L'), None, None);
        assert_eq!(composing.mode, InputMode::Hiragana);
        assert!(composing.preedit.text.ends_with('l'));
    }

    #[test]
    fn ctrl_q_toggles_halfwidth_katakana_and_converts_preedit() {
        let mut engine = new_test_engine();
        let ctrl_q = KeyEvent {
            key: Key::Char('q'),
            shift: false,
            ctrl: true,
            alt: false,
        };

        // Direct mode: Ctrl-q switches Hiragana -> HalfWidthKatakana
        let out = engine.process_key(&ctrl_q, None, None);
        assert!(out.consumed);
        assert_eq!(engine.mode(), InputMode::HalfWidthKatakana);

        let mut evs: Vec<KeyEvent> = "gakkou,.".chars().map(key_char).collect();
        assert_eq!(type_sequence(&mut engine, &evs), "ｶﾞｯｺｳ､｡");

        // Ctrl-q again flushes pending 'n' as 'ﾝ' and returns to Hiragana
        engine.process_key(&key_char('k'), None, None);
        engine.process_key(&key_char('a'), None, None);
        engine.process_key(&key_char('n'), None, None);
        let back = engine.process_key(&ctrl_q, None, None);
        assert_eq!(back.commit.as_deref(), Some("ﾝ"));
        assert_eq!(engine.mode(), InputMode::Hiragana);

        // From Katakana, Ctrl-q enters HalfWidthKatakana, and 'q' returns to Hiragana
        engine.process_key(&key_char('q'), None, None);
        assert_eq!(engine.mode(), InputMode::Katakana);
        engine.process_key(&ctrl_q, None, None);
        assert_eq!(engine.mode(), InputMode::HalfWidthKatakana);
        engine.process_key(&key_char('q'), None, None);
        assert_eq!(engine.mode(), InputMode::Hiragana);

        // Inside ▽, Ctrl-q converts reading (including trailing 'n') to half-width katakana
        evs = ";tenki".chars().map(key_char).collect();
        evs.push(ctrl_q.clone());
        assert_eq!(type_sequence(&mut engine, &evs), "ﾃﾝｷ");
        assert_eq!(engine.mode(), InputMode::Hiragana);

        evs = ";kan".chars().map(key_char).collect();
        evs.push(ctrl_q.clone());
        assert_eq!(type_sequence(&mut engine, &evs), "ｶﾝ");

        // In Latin mode, Ctrl-q passes through untouched
        engine.process_key(&key_char('l'), None, None);
        assert_eq!(engine.mode(), InputMode::Latin);
        let passthrough = engine.process_key(&ctrl_q, None, None);
        assert!(!passthrough.consumed);
        assert_eq!(engine.mode(), InputMode::Latin);
    }

    #[test]
    fn live_preview_and_select_candidate_honor_learning_and_trailing_n() {
        let dict = Arc::new(RwLock::new(DictionaryManager::in_memory()));
        dict.write()
            .unwrap()
            .record_selection("はし", "これは", "箸");
        let mut engine = CkkEngine::new(Config::default(), Arc::clone(&dict), Arc::new(MockZenz));

        // MockZenz returns "端" first without right context, but learning must win in preview too.
        for c in ";hasi".chars() {
            engine.process_key(&key_char(c), Some("これは"), None);
        }
        let prev = engine.refresh_preview(Some("これは"), None);
        assert_eq!(prev.candidates.items[0].surface, "箸");

        // Clicking preview with pending trailing 'n' must record "てん" (not "て").
        engine.reset_session();
        for c in ";ten".chars() {
            engine.process_key(&key_char(c), Some("これは"), None);
        }
        let _ = engine.refresh_preview(Some("これは"), None);
        let sel = engine.select_candidate(0);
        assert_eq!(sel.commit.as_deref(), Some("てん"));
        assert!(
            dict.read()
                .unwrap()
                .top_learned_for_context("て", "")
                .is_none()
        );
    }

    #[test]
    fn set_mode_and_commit_composition_flush_active_state() {
        let mut engine = new_test_engine();

        for c in ";kyou".chars() {
            engine.process_key(&key_char(c), None, None);
        }
        engine.process_key(&key(Key::Space), None, None);
        let out = engine.commit_composition();
        assert_eq!(out.commit.as_deref(), Some("今日"));
        assert_eq!(out.preedit.text, "");

        for c in ";tenki".chars() {
            engine.process_key(&key_char(c), None, None);
        }
        let switched = engine.set_mode(InputMode::Latin);
        assert_eq!(switched.commit.as_deref(), Some("てんき"));
        assert_eq!(switched.mode, InputMode::Latin);
        assert_eq!(engine.mode(), InputMode::Latin);

        let back = engine.set_mode(InputMode::Katakana);
        assert_eq!(back.mode, InputMode::Katakana);
        assert_eq!(type_sequence(&mut engine, &[key_char('a')]), "ア");
    }
}
