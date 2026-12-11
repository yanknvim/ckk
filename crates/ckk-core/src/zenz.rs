use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_float, c_int};
use std::path::Path;
use std::sync::{Mutex, Once};

use thiserror::Error;

use crate::config::ZenzConfig;
use crate::context::ConversionContext;
use crate::kana::hiragana_to_katakana;

/// Zenz v3.2 special Unicode PUA control markers.
pub const MARKER_INPUT: char = '\u{EE00}';
pub const MARKER_OUTPUT: char = '\u{EE01}';
pub const MARKER_LEFT_CONTEXT: char = '\u{EE02}';
pub const MARKER_PROFILE: char = '\u{EE03}';
pub const MARKER_RIGHT_CONTEXT: char = '\u{EE07}';

#[derive(Debug, Error)]
pub enum ZenzError {
    #[error("model file does not exist: {0}")]
    ModelNotFound(String),
    #[error("failed to load GGUF model via llama.cpp: {0}")]
    LoadFailed(String),
}

/// Build a zenz-v3.2 prompt string with optional profile, left context, and right context.
/// Format: [\uEE03<profile>][\uEE02<left>][\uEE07<right>]\uEE00<input_katakana>\uEE01
pub fn build_zenz_v3_2_prompt(
    reading: &str,
    ctx: &ConversionContext,
    profile: &str,
    abbrev: bool,
) -> String {
    let mut prompt = String::with_capacity(reading.len() * 3 + ctx.left.len() + ctx.right.len() + 32);
    if !profile.is_empty() {
        prompt.push(MARKER_PROFILE);
        prompt.push_str(profile);
    }
    if !ctx.left.is_empty() {
        prompt.push(MARKER_LEFT_CONTEXT);
        prompt.push_str(&ctx.left);
    }
    if !ctx.right.is_empty() {
        prompt.push(MARKER_RIGHT_CONTEXT);
        prompt.push_str(&ctx.right);
    }
    prompt.push(MARKER_INPUT);
    if abbrev {
        prompt.push_str(reading);
    } else {
        prompt.push_str(&hiragana_to_katakana(reading));
    }
    prompt.push(MARKER_OUTPUT);
    prompt
}

/// Trait abstracting the neural converter so the state machine can be unit-tested
/// deterministically without loading a GGUF model, and gracefully degrade when
/// no model is installed.
pub trait NeuralConverter: Send + Sync {
    fn is_available(&self) -> bool;

    /// Stage 1: Fast single-candidate greedy conversion (for incremental preview).
    fn convert_greedy(
        &self,
        reading: &str,
        ctx: &ConversionContext,
        abbrev: bool,
    ) -> Option<(String, f32)>;

    /// Stage 2: Multi-candidate beam search conversion (for ▼ candidate list).
    fn convert_beam(
        &self,
        reading: &str,
        ctx: &ConversionContext,
        beam_width: usize,
        abbrev: bool,
    ) -> Vec<(String, f32)>;
}

/// No-op converter used when no GGUF model is available (safe fallback mode).
#[derive(Debug, Default)]
pub struct NullConverter;

impl NeuralConverter for NullConverter {
    fn is_available(&self) -> bool {
        false
    }

    fn convert_greedy(
        &self,
        _reading: &str,
        _ctx: &ConversionContext,
        _abbrev: bool,
    ) -> Option<(String, f32)> {
        None
    }

    fn convert_beam(
        &self,
        _reading: &str,
        _ctx: &ConversionContext,
        _beam_width: usize,
        _abbrev: bool,
    ) -> Vec<(String, f32)> {
        Vec::new()
    }
}

#[cfg(feature = "llama")]
mod ffi {
    use super::*;

    #[repr(C)]
    pub struct CkkLlamaHandle {
        _private: [u8; 0],
    }

    unsafe extern "C" {
        pub fn ckk_llama_init_backend();

        #[cfg(test)]
        pub fn ckk_find_stop_byte_offset(buf: *const c_char, len: c_int) -> c_int;

        pub fn ckk_llama_load(
            model_path: *const c_char,
            n_ctx: u32,
            n_threads: c_int,
        ) -> *mut CkkLlamaHandle;

        pub fn ckk_llama_free(h: *mut CkkLlamaHandle);

        pub fn ckk_llama_greedy(
            h: *mut CkkLlamaHandle,
            prompt_utf8: *const c_char,
            prompt_len: c_int,
            max_tokens: c_int,
            out_buf: *mut c_char,
            out_cap: c_int,
            out_score: *mut c_float,
        ) -> c_int;

        pub fn ckk_llama_beam(
            h: *mut CkkLlamaHandle,
            prompt_utf8: *const c_char,
            prompt_len: c_int,
            beam_width: c_int,
            max_tokens: c_int,
            out_flat_buf: *mut c_char,
            stride_bytes: c_int,
            out_scores: *mut c_float,
            max_out_cands: c_int,
        ) -> c_int;
    }
}

#[cfg(feature = "llama")]
struct SendHandle(*mut ffi::CkkLlamaHandle);

#[cfg(feature = "llama")]
unsafe impl Send for SendHandle {}

#[cfg(feature = "llama")]
impl Drop for SendHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { ffi::ckk_llama_free(self.0) };
        }
    }
}

#[cfg(feature = "llama")]
pub struct LlamaZenzConverter {
    handle: Mutex<SendHandle>,
    profile: String,
    max_gen_tokens: usize,
}

#[cfg(feature = "llama")]
impl LlamaZenzConverter {
    pub fn load(model_path: &Path, cfg: &ZenzConfig) -> Result<Self, ZenzError> {
        if !model_path.exists() {
            return Err(ZenzError::ModelNotFound(model_path.display().to_string()));
        }
        let c_path = CString::new(model_path.to_string_lossy().as_bytes())
            .map_err(|_| ZenzError::LoadFailed("invalid model path".to_string()))?;

        static BACKEND_INIT: Once = Once::new();
        BACKEND_INIT.call_once(|| unsafe {
            ffi::ckk_llama_init_backend();
        });

        let raw = unsafe {
            ffi::ckk_llama_load(c_path.as_ptr(), cfg.n_ctx, cfg.n_threads as c_int)
        };
        if raw.is_null() {
            return Err(ZenzError::LoadFailed(model_path.display().to_string()));
        }

        Ok(Self {
            handle: Mutex::new(SendHandle(raw)),
            profile: cfg.profile.clone(),
            max_gen_tokens: cfg.max_gen_tokens,
        })
    }
}

#[cfg(feature = "llama")]
impl NeuralConverter for LlamaZenzConverter {
    fn is_available(&self) -> bool {
        true
    }

    fn convert_greedy(
        &self,
        reading: &str,
        ctx: &ConversionContext,
        abbrev: bool,
    ) -> Option<(String, f32)> {
        if reading.is_empty() {
            return None;
        }
        let prompt = build_zenz_v3_2_prompt(reading, ctx, &self.profile, abbrev);
        let Ok(guard) = self.handle.lock() else {
            return None;
        };

        let mut buf = vec![0u8; 512];
        let mut score: c_float = 0.0;
        let max_tok = self
            .max_gen_tokens
            .min(reading.chars().count().saturating_mul(2).saturating_add(16));

        let n = unsafe {
            ffi::ckk_llama_greedy(
                guard.0,
                prompt.as_ptr() as *const c_char,
                prompt.len() as c_int,
                max_tok as c_int,
                buf.as_mut_ptr() as *mut c_char,
                buf.len() as c_int,
                &mut score,
            )
        };
        if n <= 0 {
            return None;
        }
        let text = match std::str::from_utf8(&buf[..n as usize]) {
            Ok(s) => s.trim().to_string(),
            Err(_) => return None,
        };
        if text.is_empty() || text.contains('\u{FFFD}') {
            None
        } else {
            Some((text, score))
        }
    }

    fn convert_beam(
        &self,
        reading: &str,
        ctx: &ConversionContext,
        beam_width: usize,
        abbrev: bool,
    ) -> Vec<(String, f32)> {
        if reading.is_empty() {
            return Vec::new();
        }
        let prompt = build_zenz_v3_2_prompt(reading, ctx, &self.profile, abbrev);
        let Ok(guard) = self.handle.lock() else {
            return Vec::new();
        };

        let stride = 512usize;
        let max_cands = beam_width.clamp(1, 8);
        let mut flat = vec![0u8; stride * max_cands];
        let mut scores = vec![0.0f32; max_cands];
        let max_tok = self
            .max_gen_tokens
            .min(reading.chars().count().saturating_mul(2).saturating_add(16));

        let count = unsafe {
            ffi::ckk_llama_beam(
                guard.0,
                prompt.as_ptr() as *const c_char,
                prompt.len() as c_int,
                max_cands as c_int,
                max_tok as c_int,
                flat.as_mut_ptr() as *mut c_char,
                stride as c_int,
                scores.as_mut_ptr(),
                max_cands as c_int,
            )
        };
        if count <= 0 {
            return Vec::new();
        }

        let mut out = Vec::with_capacity(count as usize);
        for i in 0..(count as usize) {
            let slot = &flat[i * stride..(i + 1) * stride];
            if let Ok(cstr) = CStr::from_bytes_until_nul(slot) {
                if let Ok(raw) = cstr.to_str() {
                    let s = raw.trim().to_string();
                    if !s.is_empty() && !s.contains('\u{FFFD}') {
                        out.push((s, scores[i]));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_zenz_v3_2_prompt_with_left_right_and_profile() {
        let ctx = ConversionContext {
            left: "川にかかる".to_string(),
            right: "を渡る".to_string(),
        };
        let prompt = build_zenz_v3_2_prompt("はし", &ctx, "エンジニア", false);
        assert_eq!(
            prompt,
            "\u{EE03}エンジニア\u{EE02}川にかかる\u{EE07}を渡る\u{EE00}ハシ\u{EE01}"
        );
    }

    #[cfg(feature = "llama")]
    #[test]
    fn c_stop_byte_offset_detects_pua_markers_and_newlines() {
        let with_pua = "狂\u{EE08}次";
        let off = unsafe {
            ffi::ckk_find_stop_byte_offset(
                with_pua.as_ptr() as *const c_char,
                with_pua.len() as c_int,
            )
        };
        assert_eq!(off as usize, "狂".len());

        let with_nl = "天気\n";
        let off2 = unsafe {
            ffi::ckk_find_stop_byte_offset(
                with_nl.as_ptr() as *const c_char,
                with_nl.len() as c_int,
            )
        };
        assert_eq!(off2 as usize, "天気".len());

        let clean = "橋";
        let off3 = unsafe {
            ffi::ckk_find_stop_byte_offset(
                clean.as_ptr() as *const c_char,
                clean.len() as c_int,
            )
        };
        assert_eq!(off3, -1);
    }
}
