use std::path::{Path, PathBuf};

use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config file {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub sticky_shift_key: String,
    pub preview_debounce_ms: u64,
    pub show_live_preview: bool,
    pub zenz: ZenzConfig,
    pub dictionary: DictionaryConfig,
    pub romaji: RomajiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ZenzConfig {
    pub model_path: String,
    pub profile: String,
    pub max_left_context_chars: usize,
    pub max_right_context_chars: usize,
    pub n_ctx: u32,
    pub n_threads: u32,
    pub beam_width: usize,
    pub max_gen_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DictionaryConfig {
    pub user_dict_path: String,
    pub learning_path: String,
    pub skk_dicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RomajiConfig {
    pub custom_table_path: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sticky_shift_key: ";".to_string(),
            preview_debounce_ms: 40,
            show_live_preview: true,
            zenz: ZenzConfig::default(),
            dictionary: DictionaryConfig::default(),
            romaji: RomajiConfig::default(),
        }
    }
}

impl Default for ZenzConfig {
    fn default() -> Self {
        Self {
            model_path: "~/.local/share/ckk/models/zenz-v3.2-small-Q5_K_M.gguf".to_string(),
            profile: String::new(),
            max_left_context_chars: 64,
            max_right_context_chars: 32,
            n_ctx: 512,
            n_threads: 4,
            beam_width: 6,
            max_gen_tokens: 64,
        }
    }
}

impl Default for DictionaryConfig {
    fn default() -> Self {
        Self {
            user_dict_path: "~/.local/share/ckk/user.jisyo".to_string(),
            learning_path: "~/.local/share/ckk/learning.json".to_string(),
            skk_dicts: Vec::new(),
        }
    }
}

impl Config {
    pub fn default_config_path() -> PathBuf {
        if let Ok(path) = std::env::var("CKK_CONFIG") {
            if !path.is_empty() {
                return PathBuf::from(path);
            }
        }
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("ckk").join("config.toml");
            }
        }
        if let Some(dirs) = BaseDirs::new() {
            let xdg_default = dirs.home_dir().join(".config").join("ckk").join("config.toml");
            if xdg_default.exists() {
                return xdg_default;
            }
            let platform_default = dirs.config_dir().join("ckk").join("config.toml");
            if platform_default.exists() {
                return platform_default;
            }
            return xdg_default;
        }
        PathBuf::from("config.toml")
    }

    pub fn load_default() -> Result<Self, ConfigError> {
        let path = Self::default_config_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let content = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        toml::from_str(&content).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })
    }

    pub fn sticky_shift_char(&self) -> Option<char> {
        self.sticky_shift_key.chars().next()
    }

    pub fn resolved_model_path(&self) -> PathBuf {
        expand_tilde(&self.zenz.model_path)
    }

    pub fn resolved_user_dict_path(&self) -> PathBuf {
        expand_tilde(&self.dictionary.user_dict_path)
    }

    pub fn resolved_learning_path(&self) -> PathBuf {
        expand_tilde(&self.dictionary.learning_path)
    }

    pub fn resolved_skk_dicts(&self) -> Vec<PathBuf> {
        self.dictionary
            .skk_dicts
            .iter()
            .map(|p| expand_tilde(p))
            .collect()
    }

    pub fn resolved_custom_romaji_path(&self) -> Option<PathBuf> {
        self.romaji.custom_table_path.as_deref().map(expand_tilde)
    }
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(dirs) = BaseDirs::new() {
            return dirs.home_dir().join(rest);
        }
    }
    PathBuf::from(raw)
}

pub fn default_socket_path() -> PathBuf {
    if let Ok(path) = std::env::var("CKK_SOCKET") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !runtime_dir.is_empty() {
            return PathBuf::from(runtime_dir).join("ckkd.sock");
        }
    }
    PathBuf::from(format!("/tmp/ckk-{}", current_uid())).join("ckkd.sock")
}

fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}
