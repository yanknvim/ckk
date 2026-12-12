use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Color, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::execute;

use ckk_core::build_engine;
use ckk_core::config::{default_socket_path, Config};
use ckk_core::context::ConversionContext;
use ckk_core::dict::DictionaryManager;
use ckk_core::engine::{CandidateView, CkkEngine, InputMode, Key, KeyEvent, PreeditView};
use ckk_core::load_converter_or_fallback;

#[derive(Debug, Parser)]
#[command(
    name = "ckk-cli",
    about = "CKK (Complicated Kana to Kanji) simulator, converter, and dictionary CLI"
)]
struct Cli {
    /// Path to config.toml
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Convert a single reading with optional left/right context and show timing
    Convert {
        /// Reading in hiragana (or ASCII with --abbrev)
        reading: String,
        #[arg(long, default_value = "")]
        left: String,
        #[arg(long, default_value = "")]
        right: String,
        #[arg(long)]
        beam: Option<usize>,
        #[arg(long)]
        abbrev: bool,
    },
    /// Simulate keystroke sequences (e.g. ";kyou<Space>haii;tenki<Space>desune.")
    Sim {
        /// Keystroke sequence supporting <Space>, <Enter>, <Tab>, <BS>, <Esc>, <C-j>, <C-g>
        sequence: String,
        #[arg(long)]
        left: Option<String>,
        #[arg(long)]
        right: Option<String>,
        /// Show step-by-step state transitions
        #[arg(short, long)]
        verbose: bool,
    },
    /// Real-time interactive TUI playground (raw keystrokes, live preview, left/right context)
    Repl {
        /// Optional initial text before cursor
        #[arg(long, default_value = "")]
        left: String,
        /// Optional initial text after cursor (for testing right context)
        #[arg(long, default_value = "")]
        right: String,
    },
    /// Manage the manual user dictionary
    Dict {
        #[command(subcommand)]
        action: DictCommands,
    },
    /// Download a zenz-v3.2 GGUF model from Hugging Face into ~/.local/share/ckk/models/
    DownloadModel {
        #[arg(long, value_enum, default_value = "small")]
        variant: ModelVariant,
        /// Optional custom output path
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Check config, model availability, and ckkd daemon status
    Status,
}

#[derive(Debug, Subcommand)]
enum DictCommands {
    /// Add or promote an entry in the manual user dictionary
    Add {
        reading: String,
        surface: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModelVariant {
    Small,
    Xsmall,
}

fn load_config(path: Option<&PathBuf>) -> Result<Config> {
    match path {
        Some(p) => Ok(Config::load_from_path(p)?),
        None => Ok(Config::load_default()?),
    }
}

fn parse_key_sequence(seq: &str) -> Result<Vec<KeyEvent>> {
    let mut events = Vec::new();
    let chars: Vec<char> = seq.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '<' {
            if let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == '>') {
                let tag: String = chars[i + 1..i + 1 + end_rel].iter().collect();
                let ev = match tag.as_str() {
                    "Space" | "SPC" | "space" => KeyEvent {
                        key: Key::Space,
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                    "Enter" | "CR" | "Ret" | "enter" => KeyEvent {
                        key: Key::Enter,
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                    "Tab" | "tab" => KeyEvent {
                        key: Key::Tab,
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                    "BS" | "Backspace" | "bs" => KeyEvent {
                        key: Key::Backspace,
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                    "Esc" | "Escape" | "esc" => KeyEvent {
                        key: Key::Escape,
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                    "C-j" | "Ctrl-j" => KeyEvent {
                        key: Key::Char('j'),
                        shift: false,
                        ctrl: true,
                        alt: false,
                    },
                    "C-g" | "Ctrl-g" => KeyEvent {
                        key: Key::Char('g'),
                        shift: false,
                        ctrl: true,
                        alt: false,
                    },
                    "C-q" | "Ctrl-q" => KeyEvent {
                        key: Key::Char('q'),
                        shift: false,
                        ctrl: true,
                        alt: false,
                    },
                    other => bail!("unknown key tag <{other}>"),
                };
                events.push(ev);
                i += end_rel + 2;
                continue;
            }
        }

        let ch = chars[i];
        events.push(KeyEvent {
            key: Key::Char(ch),
            shift: ch.is_ascii_uppercase(),
            ctrl: false,
            alt: false,
        });
        i += 1;
    }

    Ok(events)
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, Hide)?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = execute!(stdout, ResetColor, Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

fn translate_crossterm_key(k: event::KeyEvent) -> Option<KeyEvent> {
    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);

    let key = match k.code {
        KeyCode::Char(' ') => Key::Space,
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Esc => Key::Escape,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        _ => return None,
    };

    let is_upper = matches!(&key, Key::Char(c) if c.is_ascii_uppercase());
    Some(KeyEvent {
        key,
        shift: shift || is_upper,
        ctrl,
        alt,
    })
}

fn mode_badge(mode: InputMode) -> &'static str {
    match mode {
        InputMode::Hiragana => "あ ひらがな",
        InputMode::Katakana => "ア カタカナ",
        InputMode::HalfWidthKatakana => "ｱ 半角ｶﾅ",
        InputMode::Latin => "A  英数 (Ctrl-jで復帰)",
    }
}

#[allow(clippy::too_many_arguments)]
fn render_tui(
    stdout: &mut io::Stdout,
    left_buf: &str,
    right_buf: &str,
    preedit: &PreeditView,
    candidates: &CandidateView,
    mode: InputMode,
    zenz_ok: bool,
    last_latency_ms: Option<f64>,
    status_msg: &str,
) -> Result<()> {
    execute!(stdout, MoveTo(0, 0), Clear(ClearType::All))?;

    // Header
    execute!(
        stdout,
        SetAttribute(Attribute::Bold),
        SetForegroundColor(Color::Cyan)
    )?;
    write!(stdout, " CKK Interactive Playground ")?;
    execute!(stdout, ResetColor)?;
    write!(stdout, " | Mode: ")?;
    execute!(
        stdout,
        SetAttribute(Attribute::Bold),
        SetForegroundColor(Color::Yellow)
    )?;
    write!(stdout, "[{}]", mode_badge(mode))?;
    execute!(stdout, ResetColor)?;
    write!(
        stdout,
        " | Zenz: {}",
        if zenz_ok { "ONLINE" } else { "FALLBACK" }
    )?;
    if let Some(ms) = last_latency_ms {
        write!(stdout, " ({ms:.1} ms)")?;
    }
    write!(stdout, "\r\n")?;

    execute!(stdout, SetForegroundColor(Color::DarkGrey))?;
    write!(
        stdout,
        " ;: 変換開始(▽) | Shift+英字: 一時英語 | Space: 変換(▼)/次候補 | x: 前候補 | Tab: 即確定 | Enter: 確定 | q/Ctrl-q/l//: モード | ←→: カーソル | Ctrl-u: クリア | Ctrl-c: 終了\r\n"
    )?;
    write!(
        stdout,
        " ──────────────────────────────────────────────────────────────────────────────────────────────────\r\n\r\n"
    )?;
    execute!(stdout, ResetColor)?;

    // Document display with cursor & inline preedit
    let left_lines: Vec<&str> = left_buf.split('\n').collect();
    let (prefix_lines, cur_left) = left_lines.split_at(left_lines.len().saturating_sub(1));
    let cur_left = cur_left.first().copied().unwrap_or("");
    let (cur_right, suffix_rest) = match right_buf.split_once('\n') {
        Some((first, rest)) => (first, Some(rest)),
        None => (right_buf, None),
    };

    for line in prefix_lines {
        write!(stdout, "  {line}\r\n")?;
    }

    write!(stdout, "  {cur_left}")?;
    if !preedit.text.is_empty() {
        execute!(
            stdout,
            SetAttribute(Attribute::Underlined),
            SetForegroundColor(Color::Green)
        )?;
        write!(stdout, "{}", preedit.text)?;
        execute!(stdout, ResetColor)?;
    }
    // Visible caret between preedit and right context
    execute!(stdout, SetForegroundColor(Color::Magenta))?;
    write!(stdout, "▏")?;
    execute!(stdout, ResetColor)?;
    write!(stdout, "{cur_right}\r\n")?;

    if let Some(rest) = suffix_rest {
        for line in rest.split('\n') {
            write!(stdout, "  {line}\r\n")?;
        }
    }

    write!(stdout, "\r\n")?;

    // Candidate / live preview box
    if !candidates.items.is_empty() {
        execute!(stdout, SetForegroundColor(Color::DarkGrey))?;
        if candidates.is_preview {
            write!(stdout, "  [ライブプレビュー (Tabで即確定 / Spaceで▼変換)]\r\n")?;
        } else {
            write!(stdout, "  [変換候補 (Space: 次 / x: 前 / 文字入力: 暗黙確定 / BS: ▽へ戻す)]\r\n")?;
        }
        execute!(stdout, ResetColor)?;

        for (i, cand) in candidates.items.iter().take(9).enumerate() {
            let is_sel = i == candidates.selected;
            if is_sel {
                execute!(
                    stdout,
                    SetAttribute(Attribute::Bold),
                    SetForegroundColor(Color::Black),
                    crossterm::style::SetBackgroundColor(Color::Cyan)
                )?;
                write!(stdout, "  > {}: {} ", i + 1, cand.surface)?;
                execute!(stdout, ResetColor)?;
            } else {
                write!(stdout, "    {}: {} ", i + 1, cand.surface)?;
            }
            execute!(stdout, SetForegroundColor(Color::DarkGrey))?;
            write!(stdout, "[{:?}]", cand.source)?;
            if let Some(ref ann) = cand.annotation {
                write!(stdout, " ({ann})")?;
            }
            execute!(stdout, ResetColor)?;
            write!(stdout, "\r\n")?;
        }
    }

    if !status_msg.is_empty() {
        execute!(stdout, SetForegroundColor(Color::DarkGrey))?;
        write!(stdout, "\r\n  {status_msg}\r\n")?;
        execute!(stdout, ResetColor)?;
    }

    stdout.flush()?;
    Ok(())
}

fn run_tui_repl(config: Config, initial_left: String, initial_right: String) -> Result<()> {
    let converter = load_converter_or_fallback(&config);
    let zenz_ok = converter.is_available();
    let dict = Arc::new(RwLock::new(DictionaryManager::load(
        config.resolved_user_dict_path(),
        config.resolved_learning_path(),
        &config.resolved_skk_dicts(),
    )));
    let debounce = Duration::from_millis(config.preview_debounce_ms);
    let mut engine = CkkEngine::new(config, dict, converter);

    let _guard = TerminalGuard::enter()?;
    let mut stdout = io::stdout();

    let mut left_buf = initial_left;
    let mut right_buf = initial_right;
    let mut preedit = PreeditView::default();
    let mut candidates = CandidateView::default();
    let mut mode = engine.mode();
    let mut preview_deadline: Option<Instant> = None;
    let mut last_latency_ms: Option<f64> = None;
    let mut status_msg = String::from("ヒント: そのまま ;kyou<Space>haii;tenki<Space>desune. と打ってみてください！");

    render_tui(
        &mut stdout,
        &left_buf,
        &right_buf,
        &preedit,
        &candidates,
        mode,
        zenz_ok,
        last_latency_ms,
        &status_msg,
    )?;

    loop {
        // Wait either until preview debounce fires or for the next terminal key event.
        let poll_timeout = match preview_deadline {
            Some(dl) => dl.saturating_duration_since(Instant::now()),
            None => Duration::from_millis(200),
        };

        if event::poll(poll_timeout)? {
            match event::read()? {
                Event::Key(kev) if kev.kind != KeyEventKind::Release => {
                    // Ctrl-c: exit cleanly
                    if kev.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(kev.code, KeyCode::Char('c') | KeyCode::Char('C'))
                    {
                        break;
                    }

                    // Ctrl-u: clear document buffer & reset session
                    if kev.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(kev.code, KeyCode::Char('u') | KeyCode::Char('U'))
                    {
                        left_buf.clear();
                        right_buf.clear();
                        engine.reset_session();
                        preedit = PreeditView::default();
                        candidates = CandidateView::default();
                        preview_deadline = None;
                        status_msg = "バッファをクリアしました".to_string();
                        render_tui(
                            &mut stdout,
                            &left_buf,
                            &right_buf,
                            &preedit,
                            &candidates,
                            engine.mode(),
                            zenz_ok,
                            last_latency_ms,
                            &status_msg,
                        )?;
                        continue;
                    }

                    let Some(ckk_ev) = translate_crossterm_key(kev) else {
                        continue;
                    };

                    let t0 = Instant::now();
                    let out = engine.process_key(&ckk_ev, Some(&left_buf), Some(&right_buf));
                    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    if matches!(ckk_ev.key, Key::Space | Key::Tab) && out.consumed {
                        last_latency_ms = Some(elapsed_ms);
                    }

                    if let Some(ref committed) = out.commit {
                        left_buf.push_str(committed);
                    }

                    if !out.consumed {
                        // Direct document editing when CKK did not consume the key
                        match ckk_ev.key {
                            Key::Backspace => {
                                left_buf.pop();
                            }
                            Key::Enter => {
                                left_buf.push('\n');
                            }
                            Key::Space => {
                                left_buf.push(' ');
                            }
                            Key::Char(c) if !ckk_ev.ctrl && !ckk_ev.alt => {
                                left_buf.push(c);
                            }
                            Key::Left => {
                                if let Some(ch) = left_buf.pop() {
                                    right_buf.insert(0, ch);
                                }
                            }
                            Key::Right => {
                                if !right_buf.is_empty() {
                                    let ch = right_buf.remove(0);
                                    left_buf.push(ch);
                                }
                            }
                            _ => {}
                        }
                    }

                    preedit = out.preedit;
                    candidates = out.candidates;
                    mode = out.mode;
                    if out.preview_needed {
                        preview_deadline = Some(Instant::now() + debounce);
                    } else {
                        preview_deadline = None;
                    }
                    status_msg.clear();

                    render_tui(
                        &mut stdout,
                        &left_buf,
                        &right_buf,
                        &preedit,
                        &candidates,
                        mode,
                        zenz_ok,
                        last_latency_ms,
                        &status_msg,
                    )?;
                }
                Event::Resize(_, _) => {
                    render_tui(
                        &mut stdout,
                        &left_buf,
                        &right_buf,
                        &preedit,
                        &candidates,
                        mode,
                        zenz_ok,
                        last_latency_ms,
                        &status_msg,
                    )?;
                }
                _ => {}
            }
        } else if let Some(dl) = preview_deadline {
            if Instant::now() >= dl {
                preview_deadline = None;
                let t0 = Instant::now();
                let out = engine.refresh_preview(Some(&left_buf), Some(&right_buf));
                last_latency_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
                preedit = out.preedit;
                candidates = out.candidates;
                mode = out.mode;
                render_tui(
                    &mut stdout,
                    &left_buf,
                    &right_buf,
                    &preedit,
                    &candidates,
                    mode,
                    zenz_ok,
                    last_latency_ms,
                    &status_msg,
                )?;
            }
        }
    }

    Ok(())
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();
    let config = load_config(cli.config.as_ref())?;

    match cli.command {
        Commands::Convert {
            reading,
            left,
            right,
            beam,
            abbrev,
        } => {
            let dict = DictionaryManager::load(
                config.resolved_user_dict_path(),
                config.resolved_learning_path(),
                &config.resolved_skk_dicts(),
            );
            let converter = load_converter_or_fallback(&config);
            let ctx = ConversionContext { left, right };
            let bw = beam.unwrap_or(config.zenz.beam_width);

            let t0 = Instant::now();
            let greedy = converter.convert_greedy(&reading, &ctx, abbrev);
            let greedy_ms = t0.elapsed().as_secs_f64() * 1000.0;

            let t1 = Instant::now();
            let beam_cands = converter.convert_beam(&reading, &ctx, bw, abbrev);
            let beam_ms = t1.elapsed().as_secs_f64() * 1000.0;

            let merged = dict.merge_candidates(&reading, &ctx.left, beam_cands);

            println!(
                "Zenz available: {} | greedy: {:.1} ms | beam(w={}): {:.1} ms",
                converter.is_available(),
                greedy_ms,
                bw,
                beam_ms
            );
            if let Some((g, score)) = greedy {
                println!("Stage-1 greedy: {g} (score={score:.3})");
            }
            println!("Merged candidates ({}):", merged.len());
            for (idx, c) in merged.iter().enumerate() {
                println!("  {}: {} [{:?}]", idx + 1, c.surface, c.source);
            }
        }
        Commands::Sim {
            sequence,
            left,
            right,
            verbose,
        } => {
            let events = parse_key_sequence(&sequence)?;
            let mut engine = build_engine(config);
            let mut committed = String::new();

            for ev in &events {
                let mut out = engine.process_key(ev, left.as_deref(), right.as_deref());
                if let Some(ref c) = out.commit {
                    committed.push_str(c);
                }
                if out.preview_needed {
                    out = engine.refresh_preview(left.as_deref(), right.as_deref());
                }
                if verbose {
                    let preview_str = out
                        .candidates
                        .items
                        .first()
                        .map(|c| c.surface.as_str())
                        .unwrap_or("");
                    println!(
                        "key={:?} -> commit={:?} preedit={:?} cands={}({})",
                        ev.key,
                        out.commit,
                        out.preedit.text,
                        out.candidates.items.len(),
                        preview_str
                    );
                }
            }
            println!("{committed}");
        }
        Commands::Repl { left, right } => {
            run_tui_repl(config, left, right)?;
        }
        Commands::Dict { action } => match action {
            DictCommands::Add { reading, surface } => {
                let mut dict = DictionaryManager::load(
                    config.resolved_user_dict_path(),
                    config.resolved_learning_path(),
                    &config.resolved_skk_dicts(),
                );
                dict.add_user_entry(&reading, &surface)?;
                println!(
                    "Added '{reading} /{surface}/' to {}",
                    config.resolved_user_dict_path().display()
                );

                let sock = default_socket_path();
                if let Ok(mut stream) = UnixStream::connect(&sock) {
                    let req = serde_json::json!({
                        "op": "add_dict",
                        "reading": reading,
                        "surface": surface,
                    });
                    let _ = writeln!(stream, "{req}");
                }
            }
        },
        Commands::DownloadModel { variant, output } => {
            let (url, default_name) = match variant {
                ModelVariant::Small => (
                    "https://huggingface.co/Miwa-Keita/zenz-v3.2-small-gguf/resolve/main/ggml-model-Q5_K_M.gguf",
                    "zenz-v3.2-small-Q5_K_M.gguf",
                ),
                ModelVariant::Xsmall => (
                    "https://huggingface.co/Miwa-Keita/zenz-v3.2-xsmall-gguf/resolve/main/ggml-model-Q5_K_M.gguf",
                    "zenz-v3.2-xsmall-Q5_K_M.gguf",
                ),
            };
            let dest = output.unwrap_or_else(|| {
                let mut p = config.resolved_model_path();
                if let Some(parent) = p.parent() {
                    p = parent.join(default_name);
                }
                p
            });
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            println!("Downloading {url}\n  -> {}", dest.display());
            let status = Command::new("curl")
                .args(["-fL", "--progress-bar", "-o"])
                .arg(&dest)
                .arg(url)
                .status()
                .context("failed to execute curl")?;
            if !status.success() {
                bail!("curl exited with status {status}");
            }
            println!("Downloaded successfully: {}", dest.display());
        }
        Commands::Status => {
            let cfg_path = Config::default_config_path();
            let model_path = config.resolved_model_path();
            let sock_path = default_socket_path();
            println!(
                "Config:  {} (exists={})",
                cfg_path.display(),
                cfg_path.exists()
            );
            println!(
                "Model:   {} (exists={})",
                model_path.display(),
                model_path.exists()
            );
            println!(
                "UserDic: {} (exists={})",
                config.resolved_user_dict_path().display(),
                config.resolved_user_dict_path().exists()
            );
            print!("Daemon:  {} -> ", sock_path.display());
            match UnixStream::connect(&sock_path) {
                Ok(mut stream) => {
                    let _ = writeln!(stream, r#"{{"op":"ping"}}"#);
                    let mut reader = BufReader::new(stream);
                    let mut resp = String::new();
                    let _ = reader.read_line(&mut resp);
                    println!("ONLINE ({})", resp.trim());
                }
                Err(_) => println!("OFFLINE"),
            }
        }
    }

    Ok(())
}
