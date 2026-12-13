use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use anyhow::{bail, Context, Result};
use clap::Parser;
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);
static WAKE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_shutdown_signal(_sig: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
    let fd = WAKE_WRITE_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        let byte: u8 = 1;
        unsafe {
            let _ = libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
        }
    }
}

fn create_wake_pipe() -> io::Result<(i32, i32)> {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in fds {
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
            let fd_flags = libc::fcntl(fd, libc::F_GETFD);
            if fd_flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
            }
        }
    }
    Ok((fds[0], fds[1]))
}

fn install_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_shutdown_signal as *const () as usize;
        sa.sa_flags = 0;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
    }
}

fn ensure_private_socket_dir(parent: &Path) -> Result<()> {
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create socket parent dir: {}", parent.display()))?;
    let meta = fs::symlink_metadata(parent)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("socket parent path is not a real directory: {}", parent.display());
    }
    let my_uid = unsafe { libc::geteuid() };
    if meta.uid() != my_uid {
        bail!(
            "socket parent dir {} is owned by uid {}, expected {}",
            parent.display(),
            meta.uid(),
            my_uid
        );
    }
    if (meta.mode() & 0o077) != 0 {
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

use ckk_core::config::{default_socket_path, Config};
use ckk_core::dict::DictionaryManager;
use ckk_core::engine::{CkkEngine, EngineOutput, InputMode, Key, KeyEvent};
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
    SetMode {
        session: String,
        mode: InputMode,
    },
    Commit {
        session: String,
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
    dict: Arc<RwLock<DictionaryManager>>,
    converter: Arc<dyn NeuralConverter>,
    sessions: HashMap<String, CkkEngine>,
}

impl DaemonState {
    fn session_mut(&mut self, id: &str) -> &mut CkkEngine {
        if !self.sessions.contains_key(id) {
            let engine = CkkEngine::new(
                self.config.clone(),
                Arc::clone(&self.dict),
                Arc::clone(&self.converter),
            );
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
            Request::SetMode { session, mode } => {
                let eng = self.session_mut(&session);
                let out = eng.set_mode(mode);
                Response::ok_output(out)
            }
            Request::Commit { session } => {
                let eng = self.session_mut(&session);
                let out = eng.commit_composition();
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
            Request::AddDict { reading, surface } => match self.dict.write() {
                Ok(mut dict) => match dict.add_user_entry(&reading, &surface) {
                    Ok(()) => Response::ok_empty(),
                    Err(e) => Response::err(format!("failed to update user dict: {e}")),
                },
                Err(_) => Response::err("dictionary lock poisoned"),
            },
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
        ensure_private_socket_dir(parent)?;
    }

    // Hold an exclusive lockfile so concurrent launches cannot race-delete each other's socket.
    let lock_path = socket_path.with_extension("sock.lock");
    let lock_file: File = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open lockfile: {}", lock_path.display()))?;
    if lock_file.try_lock().is_err() {
        warn!(
            "ckkd is already running for {}, exiting",
            socket_path.display()
        );
        return Ok(());
    }

    if socket_path.exists() {
        let _ = fs::remove_file(&socket_path);
    }

    let (wake_read_fd, wake_write_fd) =
        create_wake_pipe().context("failed to create shutdown wake pipe")?;
    WAKE_WRITE_FD.store(wake_write_fd, Ordering::SeqCst);
    install_signal_handlers();

    let dict = Arc::new(RwLock::new(DictionaryManager::load(
        config.resolved_user_dict_path(),
        config.resolved_learning_path(),
        &config.resolved_skk_dicts(),
    )));
    let converter = load_converter_or_fallback(&config);
    info!(
        "Starting ckkd on {} (zenz_available={})",
        socket_path.display(),
        converter.is_available()
    );

    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("failed to bind unix socket: {}", socket_path.display()))?;
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("failed to chmod socket: {}", socket_path.display()))?;
    listener
        .set_nonblocking(true)
        .context("failed to set listener nonblocking")?;

    let state = Arc::new(Mutex::new(DaemonState {
        config,
        dict,
        converter,
        sessions: HashMap::new(),
    }));

    let mut poll_fds = [
        libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_read_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];

    while !SHUTDOWN.load(Ordering::SeqCst) {
        poll_fds[0].revents = 0;
        poll_fds[1].revents = 0;
        let ready = unsafe { libc::poll(poll_fds.as_mut_ptr(), 2, -1) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            error!("poll error: {err}");
            break;
        }
        if SHUTDOWN.load(Ordering::SeqCst) || (poll_fds[1].revents & libc::POLLIN) != 0 {
            break;
        }
        if (poll_fds[0].revents & libc::POLLIN) != 0 {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let state = Arc::clone(&state);
                        thread::spawn(move || handle_client(stream, state));
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        if SHUTDOWN.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                    Err(e) => {
                        error!("accept error: {e}");
                        break;
                    }
                }
            }
        }
    }

    info!("Shutting down ckkd, removing {}", socket_path.display());
    WAKE_WRITE_FD.store(-1, Ordering::SeqCst);
    unsafe {
        libc::close(wake_read_fd);
        libc::close(wake_write_fd);
    }
    let _ = fs::remove_file(&socket_path);
    drop(lock_file);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ckk_core::zenz::NullConverter;

    #[test]
    fn socket_sessions_share_dictionary_without_overwriting_each_other() {
        let dir = std::env::temp_dir().join(format!("ckkd-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let user_path = dir.join("user.jisyo");
        let learn_path = dir.join("learning.json");

        let mut config = Config::default();
        config.dictionary.user_dict_path = user_path.to_string_lossy().into_owned();
        config.dictionary.learning_path = learn_path.to_string_lossy().into_owned();

        let dict = Arc::new(RwLock::new(DictionaryManager::load(
            user_path.clone(),
            learn_path.clone(),
            &[],
        )));
        let state = Arc::new(Mutex::new(DaemonState {
            config,
            dict,
            converter: Arc::new(NullConverter),
            sessions: HashMap::new(),
        }));

        let (server_sock, mut client_sock) = UnixStream::pair().unwrap();
        let state_srv = Arc::clone(&state);
        let srv = thread::spawn(move || handle_client(server_sock, state_srv));
        let mut reader = BufReader::new(client_sock.try_clone().unwrap());

        let mut rpc = |req: &str| -> serde_json::Value {
            writeln!(client_sock, "{req}").unwrap();
            client_sock.flush().unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        };

        assert_eq!(rpc(r#"{"op":"ping"}"#)["ok"], true);
        assert_eq!(
            rpc(r#"{"op":"add_dict","reading":"きょう","surface":"今日"}"#)["ok"],
            true
        );

        // Session A and Session B both see the shared dictionary entry immediately.
        for req in [
            r#"{"op":"key","session":"a","key":{"Char":";"}}"#,
            r#"{"op":"key","session":"a","key":{"Char":"k"}}"#,
            r#"{"op":"key","session":"a","key":{"Char":"y"}}"#,
            r#"{"op":"key","session":"a","key":{"Char":"o"}}"#,
            r#"{"op":"key","session":"a","key":{"Char":"u"}}"#,
        ] {
            assert_eq!(rpc(req)["ok"], true);
        }
        let conv = rpc(r#"{"op":"key","session":"a","key":"Space"}"#);
        assert_eq!(conv["output"]["preedit"]["text"], "▼今日");

        let committed = rpc(r#"{"op":"commit","session":"a"}"#);
        assert_eq!(committed["output"]["commit"], "今日");

        let switched = rpc(r#"{"op":"set_mode","session":"a","mode":"Katakana"}"#);
        assert_eq!(switched["output"]["mode"], "Katakana");

        // Adding another word must preserve "きょう" in user.jisyo even with active sessions.
        assert_eq!(
            rpc(r#"{"op":"add_dict","reading":"あした","surface":"明日"}"#)["ok"],
            true
        );
        assert_eq!(rpc(r#"{"op":"drop_session","session":"a"}"#)["ok"], true);

        drop(client_sock);
        drop(reader);
        srv.join().unwrap();

        let reloaded = DictionaryManager::load(user_path, learn_path, &[]);
        assert_eq!(reloaded.first_user_match("きょう").unwrap().surface, "今日");
        assert_eq!(reloaded.first_user_match("あした").unwrap().surface, "明日");

        let _ = fs::remove_dir_all(&dir);
    }
}
