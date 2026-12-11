pub mod config;
pub mod context;
pub mod dict;
pub mod engine;
pub mod kana;
pub mod romaji;
pub mod zenz;

use std::sync::{Arc, RwLock};
use tracing::{info, warn};

use crate::config::Config;
use crate::dict::DictionaryManager;
use crate::zenz::{NeuralConverter, NullConverter};

/// Create the best available neural converter from config, falling back safely to
/// `NullConverter` if the model is missing or fails to load.
pub fn load_converter_or_fallback(config: &Config) -> Arc<dyn NeuralConverter> {
    #[cfg(feature = "llama")]
    {
        let model_path = config.resolved_model_path();
        match zenz::LlamaZenzConverter::load(&model_path, &config.zenz) {
            Ok(conv) => {
                info!("Loaded Zenz GGUF model: {}", model_path.display());
                return Arc::new(conv);
            }
            Err(err) => {
                warn!(
                    "Zenz model unavailable ({}); falling back to dictionary/hiragana mode",
                    err
                );
            }
        }
    }
    Arc::new(NullConverter)
}

/// Convenience helper to construct an engine from default/specified config.
pub fn build_engine(config: Config) -> engine::CkkEngine {
    let dict = Arc::new(RwLock::new(DictionaryManager::load(
        config.resolved_user_dict_path(),
        config.resolved_learning_path(),
        &config.resolved_skk_dicts(),
    )));
    let converter = load_converter_or_fallback(&config);
    engine::CkkEngine::new(config, dict, converter)
}
