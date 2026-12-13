use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use encoding_rs::EUC_JP;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::context::tail_chars;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandidateSource {
    UserDict,
    Zenz,
    ZenzLearned,
    SkkDict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub surface: String,
    pub annotation: Option<String>,
    pub source: CandidateSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct LearningDb {
    entries: HashMap<String, Vec<LearningEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LearningEntry {
    surface: String,
    /// Last few characters of left context when chosen (empty if unknown)
    context_tail: String,
    count: u32,
    last_used_unix: u64,
}

pub type SkkJisyoEntries = HashMap<String, Vec<(String, Option<String>)>>;

#[derive(Debug, Clone)]
pub struct DictionaryManager {
    user_dict_path: PathBuf,
    learning_path: PathBuf,
    user_entries: SkkJisyoEntries,
    skk_entries: SkkJisyoEntries,
    learning: LearningDb,
}

impl DictionaryManager {
    pub fn load(user_dict_path: PathBuf, learning_path: PathBuf, skk_dicts: &[PathBuf]) -> Self {
        let user_entries = if user_dict_path.exists() {
            parse_skk_jisyo_file(&user_dict_path).unwrap_or_default()
        } else {
            HashMap::new()
        };

        let mut skk_entries: HashMap<String, Vec<(String, Option<String>)>> = HashMap::new();
        for path in skk_dicts {
            if !path.exists() {
                warn!("SKK dictionary not found: {}", path.display());
                continue;
            }
            if let Ok(parsed) = parse_skk_jisyo_file(path) {
                for (k, vals) in parsed {
                    let entry = skk_entries.entry(k).or_default();
                    for val in vals {
                        if !entry.iter().any(|(s, _)| s == &val.0) {
                            entry.push(val);
                        }
                    }
                }
            }
        }

        let learning = if learning_path.exists() {
            fs::read_to_string(&learning_path)
                .ok()
                .and_then(|s| serde_json::from_str::<LearningDb>(&s).ok())
                .unwrap_or_default()
        } else {
            LearningDb::default()
        };

        Self {
            user_dict_path,
            learning_path,
            user_entries,
            skk_entries,
            learning,
        }
    }

    pub fn in_memory() -> Self {
        Self {
            user_dict_path: PathBuf::new(),
            learning_path: PathBuf::new(),
            user_entries: HashMap::new(),
            skk_entries: HashMap::new(),
            learning: LearningDb::default(),
        }
    }

    /// Add or promote an entry in the manual user dictionary and persist it atomically.
    pub fn add_user_entry(&mut self, reading: &str, surface: &str) -> std::io::Result<()> {
        if reading.is_empty() || reading.chars().any(char::is_whitespace) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "reading must be non-empty and contain no whitespace",
            ));
        }
        if surface.is_empty()
            || surface
                .chars()
                .any(|c| matches!(c, '/' | ';' | '\n' | '\r'))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "surface must be non-empty and must not contain '/', ';', or newlines",
            ));
        }

        // Reload from disk first: the file may have been hand-edited since startup,
        // and rewriting from our stale in-memory copy would silently revert those edits.
        if let Ok(parsed) = parse_skk_jisyo_file(&self.user_dict_path) {
            self.user_entries = parsed;
        }

        let entry = self.user_entries.entry(reading.to_string()).or_default();
        entry.retain(|(s, _)| s != surface);
        entry.insert(0, (surface.to_string(), None));

        if self.user_dict_path.as_os_str().is_empty() {
            return Ok(());
        }

        let mut keys: Vec<&String> = self.user_entries.keys().collect();
        keys.sort();

        let mut out = String::from(";; okuri-nasi entries.\n");
        for k in keys {
            if let Some(vals) = self.user_entries.get(k) {
                if vals.is_empty() {
                    continue;
                }
                out.push_str(k);
                out.push_str(" /");
                for (s, ann) in vals {
                    out.push_str(s);
                    if let Some(a) = ann {
                        out.push(';');
                        out.push_str(a);
                    }
                    out.push('/');
                }
                out.push('\n');
            }
        }
        atomic_write(&self.user_dict_path, out.as_bytes())
    }

    /// Record a committed candidate for modest context-aware learning.
    pub fn record_selection(&mut self, reading: &str, left_context: &str, surface: &str) {
        let tail = tail_chars(left_context, 4);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let list = self
            .learning
            .entries
            .entry(reading.to_string())
            .or_default();
        if let Some(existing) = list
            .iter_mut()
            .find(|e| e.surface == surface && e.context_tail == tail)
        {
            existing.count = existing.count.saturating_add(1);
            existing.last_used_unix = now;
        } else {
            list.push(LearningEntry {
                surface: surface.to_string(),
                context_tail: tail,
                count: 1,
                last_used_unix: now,
            });
            // Keep per-reading learning history compact.
            if list.len() > 16 {
                list.sort_by_key(|e| std::cmp::Reverse((e.count, e.last_used_unix)));
                list.truncate(16);
            }
        }

        if !self.learning_path.as_os_str().is_empty()
            && let Ok(json) = serde_json::to_string_pretty(&self.learning)
        {
            let _ = atomic_write(&self.learning_path, json.as_bytes());
        }
    }

    /// Lookup top user-dict exact match (used for instant Stage-1 preview alongside Zenz).
    pub fn first_user_match(&self, reading: &str) -> Option<Candidate> {
        self.user_entries
            .get(reading)
            .and_then(|v| v.first())
            .map(|(surface, annotation)| Candidate {
                surface: surface.clone(),
                annotation: annotation.clone(),
                source: CandidateSource::UserDict,
            })
    }

    /// Lookup best exact left-context learned candidate so Stage-1 preview and Stage-2 agree.
    pub fn top_learned_for_context(&self, reading: &str, left_context: &str) -> Option<Candidate> {
        let tail = tail_chars(left_context, 4);
        if tail.is_empty() {
            return None;
        }
        self.learning
            .entries
            .get(reading)?
            .iter()
            .filter(|e| e.context_tail == tail)
            .max_by_key(|e| (e.count, e.last_used_unix))
            .map(|e| Candidate {
                surface: e.surface.clone(),
                annotation: None,
                source: CandidateSource::ZenzLearned,
            })
    }

    /// 4-layer candidate merge (Q20=A):
    /// 1. Manual user dictionary (highest priority)
    /// 2. Zenz candidates (primary) + modest context-aware learning boost
    /// 3. External SKK-JISYO okuri-nasi exact matches (deduplicated tail)
    pub fn merge_candidates(
        &self,
        reading: &str,
        left_context: &str,
        zenz_candidates: Vec<(String, f32)>,
    ) -> Vec<Candidate> {
        let mut seen = HashSet::new();
        let mut result = Vec::new();

        // Layer 1: Manual user dictionary
        if let Some(entries) = self.user_entries.get(reading) {
            for (surface, annotation) in entries {
                if seen.insert(surface.clone()) {
                    result.push(Candidate {
                        surface: surface.clone(),
                        annotation: annotation.clone(),
                        source: CandidateSource::UserDict,
                    });
                }
            }
        }

        // Layer 2: Exact left-context learned match (matches Stage-1 preview rule)
        if let Some(learned_top) = self.top_learned_for_context(reading, left_context)
            && seen.insert(learned_top.surface.clone())
        {
            result.push(learned_top);
        }

        // Layer 2 + 3: Zenz candidates with modest context-aware learning boost.
        let tail = tail_chars(left_context, 4);
        let learned = self.learning.entries.get(reading);

        let mut scored_zenz: Vec<(String, f32, bool)> = zenz_candidates
            .into_iter()
            .filter(|(s, _)| !s.is_empty())
            .map(|(surface, score)| {
                let mut boost = 0.0_f32;
                let mut boosted = false;
                if let Some(entries) = learned {
                    // Exact context tail match gets a stronger boost; context-free gets a gentle boost.
                    for e in entries {
                        if e.surface == surface {
                            if !tail.is_empty() && e.context_tail == tail {
                                boost = boost.max(1.2 + (e.count as f32).ln_1p() * 0.4);
                                boosted = true;
                            } else if e.count >= 2 {
                                boost = boost.max(0.35);
                                boosted = true;
                            }
                        }
                    }
                }
                (surface, score + boost, boosted)
            })
            .collect();

        scored_zenz.sort_by(|a, b| b.1.total_cmp(&a.1));

        for (surface, _, boosted) in scored_zenz {
            if seen.insert(surface.clone()) {
                result.push(Candidate {
                    surface,
                    annotation: None,
                    source: if boosted {
                        CandidateSource::ZenzLearned
                    } else {
                        CandidateSource::Zenz
                    },
                });
            }
        }

        // Layer 4: External SKK-JISYO (okuri-nasi exact matches)
        if let Some(entries) = self.skk_entries.get(reading) {
            for (surface, annotation) in entries {
                if seen.insert(surface.clone()) {
                    result.push(Candidate {
                        surface: surface.clone(),
                        annotation: annotation.clone(),
                        source: CandidateSource::SkkDict,
                    });
                }
            }
        }

        result
    }
}

fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}

/// Parse an SKK-JISYO file (UTF-8 or EUC-JP), loading okuri-nasi entries.
pub fn parse_skk_jisyo_file(path: &Path) -> std::io::Result<SkkJisyoEntries> {
    let bytes = fs::read(path)?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (decoded, _, _) = EUC_JP.decode(&bytes);
            decoded.into_owned()
        }
    };
    Ok(parse_skk_jisyo_str(&text))
}

pub fn parse_skk_jisyo_str(text: &str) -> SkkJisyoEntries {
    let mut map: SkkJisyoEntries = HashMap::new();
    let mut in_okuri_ari = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with(";;") {
            if line.contains("okuri-ari entries") {
                in_okuri_ari = true;
            } else if line.contains("okuri-nasi entries") {
                in_okuri_ari = false;
            }
            continue;
        }
        if in_okuri_ari {
            continue;
        }

        let Some((key, rest)) = line.split_once(' ') else {
            continue;
        };
        let key = key.trim();
        let rest = rest.trim();
        if key.is_empty() || !rest.starts_with('/') {
            continue;
        }

        let entry = map.entry(key.to_string()).or_default();
        for part in rest.split('/') {
            if part.is_empty() {
                continue;
            }
            let (surface, annotation) = match part.split_once(';') {
                Some((s, a)) => (s.to_string(), Some(a.to_string())),
                None => (part.to_string(), None),
            };
            if !surface.is_empty() && !entry.iter().any(|(s, _)| s == &surface) {
                entry.push((surface, annotation));
            }
        }
    }

    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_skk_jisyo_okuri_nasi_only() {
        let sample = "\
;; okuri-ari entries.
かk /書/描/
;; okuri-nasi entries.
きょう /今日/京;京都/
にほんご /日本語/
";
        let parsed = parse_skk_jisyo_str(sample);
        assert!(!parsed.contains_key("かk"));
        assert_eq!(parsed["きょう"][0], ("今日".to_string(), None));
        assert_eq!(
            parsed["きょう"][1],
            ("京".to_string(), Some("京都".to_string()))
        );
    }

    #[test]
    fn merges_four_layers_in_order() {
        let mut mgr = DictionaryManager::in_memory();
        mgr.add_user_entry("きょう", "俺の今日").unwrap();
        mgr.skk_entries.insert(
            "きょう".to_string(),
            vec![("今日".to_string(), None), ("教".to_string(), None)],
        );

        let merged = mgr.merge_candidates(
            "きょう",
            "これは",
            vec![("今日".to_string(), -0.2), ("京".to_string(), -1.5)],
        );

        let surfaces: Vec<&str> = merged.iter().map(|c| c.surface.as_str()).collect();
        assert_eq!(surfaces, vec!["俺の今日", "今日", "京", "教"]);
        assert_eq!(merged[0].source, CandidateSource::UserDict);
        assert_eq!(merged[1].source, CandidateSource::Zenz);
        assert_eq!(merged[3].source, CandidateSource::SkkDict);
    }

    #[test]
    fn add_user_entry_preserves_hand_edits_on_disk() {
        let dir = std::env::temp_dir().join(format!("ckk-dict-reload-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let user_path = dir.join("user.jisyo");
        let learn_path = dir.join("learning.json");

        let mut mgr = DictionaryManager::load(user_path.clone(), learn_path.clone(), &[]);
        mgr.add_user_entry("きょう", "今日").unwrap();

        // Simulate a text editor changing the file after the manager (daemon) started.
        fs::write(&user_path, ";; okuri-nasi entries.\nてすと /テスト/\n").unwrap();

        mgr.add_user_entry("あした", "明日").unwrap();

        // The hand edit survives the daemon-side rewrite.
        assert_eq!(mgr.first_user_match("てすと").unwrap().surface, "テスト");
        assert_eq!(mgr.first_user_match("あした").unwrap().surface, "明日");

        let reloaded = DictionaryManager::load(user_path, learn_path, &[]);
        assert_eq!(
            reloaded.first_user_match("てすと").unwrap().surface,
            "テスト"
        );
        assert_eq!(reloaded.first_user_match("あした").unwrap().surface, "明日");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_dict_validates_delimiters_and_persists_atomically() {
        let dir = std::env::temp_dir().join(format!("ckk-dict-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let user_path = dir.join("user.jisyo");
        let learn_path = dir.join("learning.json");

        let mut mgr = DictionaryManager::load(user_path.clone(), learn_path.clone(), &[]);
        assert!(mgr.add_user_entry("bad key", "候補").is_err());
        assert!(mgr.add_user_entry("すらっしゅ", "A/B").is_err());
        assert!(mgr.add_user_entry("せみ", "a;b").is_err());
        assert!(mgr.add_user_entry("改行", "a\nb").is_err());

        mgr.add_user_entry("きょう", "今日").unwrap();
        mgr.record_selection("はし", "ご飯を", "箸");

        let reloaded = DictionaryManager::load(user_path, learn_path, &[]);
        assert_eq!(reloaded.first_user_match("きょう").unwrap().surface, "今日");
        assert_eq!(
            reloaded
                .top_learned_for_context("はし", "ご飯を")
                .unwrap()
                .surface,
            "箸"
        );
        let merged = reloaded.merge_candidates("はし", "ご飯を", vec![("橋".into(), -0.1)]);
        assert_eq!(merged[0].surface, "箸");
        assert_eq!(merged[0].source, CandidateSource::ZenzLearned);

        let _ = fs::remove_dir_all(&dir);
    }
}
