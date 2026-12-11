use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context, Result};
use clap::Parser;
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};

use ckk_core::config::{default_socket_path, Config};
use ckk_core::dict::DictionaryManager;
use ckk_core::engine::{CkkEngine, EngineOutput, Key, KeyEvent};
use ckk_core::load_converter_or_fallback;
use ckk_core::zenz::NeuralConverter;

#[derive(Debug, Parser)]
#[command(name = "ckkd", about = "CKK conversion daemon (Unix socket JSON-lines RPC)")]
struct Args {
    /// Path to config.toml
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Path to Unix domain socket
    #[arg(short, long)]
    socket: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Ping,
    Key {
        session: String,
        key: Key,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        left: Option<String>,
        right: Option<String>,
    },
    Preview {
        session: String,
        left: Option<String>,
        right: Option<String>,
    },
    Select {
        session: String,
        index: usize,
    },
    Reset {
        session: String,
    },
    DropSession {
        session: String,
    },
    AddDict {
        reading: String,
        surface: String,
    },
}

#[derive(Debug, Serialize)]
struct Response {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zenz_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_debounce_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<EngineOutput>,
}

impl Response {
    fn ok_empty() -> Self {
        Self {
            ok: true,
            error: None,
            zenz_available: None,
            preview_debounce_ms: None,
            output: None,
        }
    }

    fn ok_output(output: EngineOutput) -> Self {
        Self {
            ok: true,
            error: None,
            zenz_available: None,
            preview_debounce_ms: None,
            output: Some(output),
        }
    }

    fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            zenz_available: None,
            preview_debounce_ms: None,
            output: None,
        }
    }
}

struct DaemonState {
    config: Config,
    converter: Arc<dyn NeuralConverter>,
    sessions: HashMap<String, CkkEngine>,
}

impl DaemonState {
    fn session_mut(&mut self, id: &str) -> &mut CkkEngine {
        if !self.sessions.contains_key(id) {
            let dict = DictionaryManager::load(
                self.config.resolved_user_dict_path(),
                self.config.resolved_learning_path(),
                &self.config.resolved_skk_dicts(),
            );
            let engine = CkkEngine::new(self.config.clone(), dict, Arc::clone(&self.converter));
            self.sessions.insert(id.to_string(), engine);
        }
        self.sessions.get_mut(id).unwrap()
    }

    fn handle(&mut self, req: Request) -> Response {
        match req {
            Request::Ping => Response {
                ok: true,
                error: None,
                zenz_available: Some(self.converter.is_available()),
                preview_debounce_ms: Some(self.config.preview_debounce_ms),
                output: None,
            },
            Request::Key {
                session,
                key,
                shift,
                ctrl,
                alt,
                left,
                right,
            } => {
                let ev = KeyEvent {
                    key,
                    shift,
                    ctrl,
                    alt,
                };
                let eng = self.session_mut(&session);
                let out = eng.process_key(&ev, left.as_deref(), right.as_deref());
                Response::ok_output(out)
            }
            Request::Preview {
                session,
                left,
                right,
            } => {
                let eng = self.session_mut(&session);
                let out = eng.refresh_preview(left.as_deref(), right.as_deref());
                Response::ok_output(out)
            }
            Request::Select { session, index } => {
                let eng = self.session_mut(&session);
                let out = eng.select_candidate(index);
                Response::ok_output(out)
            }
            Request::Reset { session } => {
                if let Some(eng) = self.sessions.get_mut(&session) {
                    eng.reset_session();
                }
                Response::ok_empty()
            }
            Request::DropSession { session } => {
                self.sessions.remove(&session);
                Response::ok_empty()
            }
            Request::AddDict { reading, surface } => {
                let mut dict = DictionaryManager::load(
                    self.config.resolved_user_dict_path(),
                    self.config.resolved_learning_path(),
                    &self.config.resolved_skk_dicts(),
                );
                match dict.add_user_entry(&reading, &surface) {
                    Ok(()) => {
                        for eng in self.sessions.values_mut() {
                            let _ = eng.add_user_entry(&reading, &surface);
                        }
                        Response::ok_empty()
                    }
                    Err(e) => Response::err(format!("failed to update user dict: {e}")),
                }
            }
        }
    }
}

fn handle_client(stream: UnixStream, state: Arc<Mutex<DaemonState>>) {
    let Ok(write_stream) = stream.try_clone() else {
        return;
    };
    let reader = BufReader::new(stream);
    let mut writer = write_stream;

    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Request>(trimmed) {
            Ok(req) => match state.lock() {
                Ok(mut guard) => guard.handle(req),
                Err(_) => Response::err("daemon lock poisoned"),
            },
            Err(e) => Response::err(format!("invalid request json: {e}")),
        };
        if let Ok(mut encoded) = serde_json::to_string(&resp) {
            encoded.push('\n');
            if writer.write_all(encoded.as_bytes()).is_err() {
                break;
            }
            let _ = writer.flush();
        }
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let config = match &args.config {
        Some(path) => Config::load_from_path(path)?,
        None => Config::load_default()?,
    };

    let socket_path = args.socket.unwrap_or_else(default_socket_path);
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!("failed to create socket parent dir: {}", parent.display())
        })?;
    }
    if socket_path.exists() {
        // Check if an existing daemon is already alive.
        if UnixStream::connect(&socket_path).is_ok() {
            warn!(
                "ckkd is already listening on {}, exiting",
                socket_path.display()
            );
            return Ok(());
        }
        let _ = fs::remove_file(&socket_path);
    }

    let converter = load_converter_or_fallback(&config);
    info!(
        "Starting ckkd on {} (zenz_available={})",
        socket_path.display(),
        converter.is_available()
    );

    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("failed to bind unix socket: {}", socket_path.display()))?;

    let state = Arc::new(Mutex::new(DaemonState {
        config,
        converter,
        sessions: HashMap::new(),
    }));

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let state = Arc::clone(&state);
                thread::spawn(move || handle_client(stream, state));
            }
            Err(e) => {
                error!("accept error: {e}");
            }
        }
    }

    Ok(())
}
