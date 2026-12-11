use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct RomajiTable {
    map: HashMap<String, String>,
    prefixes: HashMap<String, ()>,
}

#[derive(Debug, Deserialize)]
struct CustomRomajiFile {
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    table: HashMap<String, String>,
}

impl Default for RomajiTable {
    fn default() -> Self {
        Self::standard()
    }
}

impl RomajiTable {
    pub fn standard() -> Self {
        let mut map = HashMap::new();
        let entries: &[(&str, &str)] = &[
            // Vowels
            ("a", "あ"),
            ("i", "い"),
            ("u", "う"),
            ("e", "え"),
            ("o", "お"),
            // K
            ("ka", "か"),
            ("ki", "き"),
            ("ku", "く"),
            ("ke", "け"),
            ("ko", "こ"),
            ("kya", "きゃ"),
            ("kyi", "きぃ"),
            ("kyu", "きゅ"),
            ("kye", "きぇ"),
            ("kyo", "きょ"),
            // G
            ("ga", "が"),
            ("gi", "ぎ"),
            ("gu", "ぐ"),
            ("ge", "げ"),
            ("go", "ご"),
            ("gya", "ぎゃ"),
            ("gyi", "ぎぃ"),
            ("gyu", "ぎゅ"),
            ("gye", "ぎぇ"),
            ("gyo", "ぎょ"),
            // S
            ("sa", "さ"),
            ("si", "し"),
            ("shi", "し"),
            ("su", "す"),
            ("se", "せ"),
            ("so", "そ"),
            ("sya", "しゃ"),
            ("syi", "しぃ"),
            ("syu", "しゅ"),
            ("sye", "しぇ"),
            ("syo", "しょ"),
            ("sha", "しゃ"),
            ("shu", "しゅ"),
            ("she", "しぇ"),
            ("sho", "しょ"),
            // Z / J
            ("za", "ざ"),
            ("zi", "じ"),
            ("ji", "じ"),
            ("zu", "ず"),
            ("ze", "ぜ"),
            ("zo", "ぞ"),
            ("zya", "じゃ"),
            ("zyi", "じぃ"),
            ("zyu", "じゅ"),
            ("zye", "じぇ"),
            ("zyo", "じょ"),
            ("ja", "じゃ"),
            ("ju", "じゅ"),
            ("je", "じぇ"),
            ("jo", "じょ"),
            ("jya", "じゃ"),
            ("jyi", "じぃ"),
            ("jyu", "じゅ"),
            ("jye", "じぇ"),
            ("jyo", "じょ"),
            // T / C
            ("ta", "た"),
            ("ti", "ち"),
            ("chi", "ち"),
            ("tu", "つ"),
            ("tsu", "つ"),
            ("te", "て"),
            ("to", "と"),
            ("tya", "ちゃ"),
            ("tyi", "ちぃ"),
            ("tyu", "ちゅ"),
            ("tye", "ちぇ"),
            ("tyo", "ちょ"),
            ("cha", "ちゃ"),
            ("chu", "ちゅ"),
            ("che", "ちぇ"),
            ("cho", "ちょ"),
            ("cya", "ちゃ"),
            ("cyi", "ちぃ"),
            ("cyu", "ちゅ"),
            ("cye", "ちぇ"),
            ("cyo", "ちょ"),
            ("tha", "てゃ"),
            ("thi", "てぃ"),
            ("thu", "てゅ"),
            ("the", "てぇ"),
            ("tho", "てょ"),
            ("tsa", "つぁ"),
            ("tsi", "つぃ"),
            ("tse", "つぇ"),
            ("tso", "つぉ"),
            // D
            ("da", "だ"),
            ("di", "ぢ"),
            ("du", "づ"),
            ("de", "で"),
            ("do", "ど"),
            ("dya", "ぢゃ"),
            ("dyi", "ぢぃ"),
            ("dyu", "ぢゅ"),
            ("dye", "ぢぇ"),
            ("dyo", "ぢょ"),
            ("dha", "でゃ"),
            ("dhi", "でぃ"),
            ("dhu", "でゅ"),
            ("dhe", "でぇ"),
            ("dho", "でょ"),
            // N
            ("na", "な"),
            ("ni", "に"),
            ("nu", "ぬ"),
            ("ne", "ね"),
            ("no", "の"),
            ("nya", "にゃ"),
            ("nyi", "にぃ"),
            ("nyu", "にゅ"),
            ("nye", "にぇ"),
            ("nyo", "にょ"),
            ("nn", "ん"),
            ("n'", "ん"),
            ("xn", "ん"),
            // H / F
            ("ha", "は"),
            ("hi", "ひ"),
            ("hu", "ふ"),
            ("fu", "ふ"),
            ("he", "へ"),
            ("ho", "ほ"),
            ("hya", "ひゃ"),
            ("hyi", "ひぃ"),
            ("hyu", "ひゅ"),
            ("hye", "ひぇ"),
            ("hyo", "ひょ"),
            ("fa", "ふぁ"),
            ("fi", "ふぃ"),
            ("fe", "ふぇ"),
            ("fo", "ふぉ"),
            ("fya", "ふゃ"),
            ("fyu", "ふゅ"),
            ("fyo", "ふょ"),
            // B
            ("ba", "ば"),
            ("bi", "び"),
            ("bu", "ぶ"),
            ("be", "べ"),
            ("bo", "ぼ"),
            ("bya", "びゃ"),
            ("byi", "びぃ"),
            ("byu", "びゅ"),
            ("bye", "びぇ"),
            ("byo", "びょ"),
            // P
            ("pa", "ぱ"),
            ("pi", "ぴ"),
            ("pu", "ぷ"),
            ("pe", "ぺ"),
            ("po", "ぽ"),
            ("pya", "ぴゃ"),
            ("pyi", "ぴぃ"),
            ("pyu", "ぴゅ"),
            ("pye", "ぴぇ"),
            ("pyo", "ぴょ"),
            // M
            ("ma", "ま"),
            ("mi", "み"),
            ("mu", "む"),
            ("me", "め"),
            ("mo", "も"),
            ("mya", "みゃ"),
            ("myi", "みぃ"),
            ("myu", "みゅ"),
            ("mye", "みぇ"),
            ("myo", "みょ"),
            // Y
            ("ya", "や"),
            ("yu", "ゆ"),
            ("ye", "いぇ"),
            ("yo", "よ"),
            // R
            ("ra", "ら"),
            ("ri", "り"),
            ("ru", "る"),
            ("re", "れ"),
            ("ro", "ろ"),
            ("rya", "りゃ"),
            ("ryi", "りぃ"),
            ("ryu", "りゅ"),
            ("rye", "りぇ"),
            ("ryo", "りょ"),
            // W
            ("wa", "わ"),
            ("wi", "うぃ"),
            ("we", "うぇ"),
            ("wo", "を"),
            ("wha", "うぁ"),
            ("whi", "うぃ"),
            ("whu", "う"),
            ("whe", "うぇ"),
            ("who", "うぉ"),
            // V
            ("va", "ゔぁ"),
            ("vi", "ゔぃ"),
            ("vu", "ゔ"),
            ("ve", "ゔぇ"),
            ("vo", "ゔぉ"),
            // Small kana (x / l)
            ("xa", "ぁ"),
            ("xi", "ぃ"),
            ("xu", "ぅ"),
            ("xe", "ぇ"),
            ("xo", "ぉ"),
            ("la", "ぁ"),
            ("li", "ぃ"),
            ("lu", "ぅ"),
            ("le", "ぇ"),
            ("lo", "ぉ"),
            ("xya", "ゃ"),
            ("xyu", "ゅ"),
            ("xyo", "ょ"),
            ("lya", "ゃ"),
            ("lyu", "ゅ"),
            ("lyo", "ょ"),
            ("xtu", "っ"),
            ("xtsu", "っ"),
            ("ltu", "っ"),
            ("ltsu", "っ"),
            ("xwa", "ゎ"),
            ("lwa", "ゎ"),
            // Punctuation & symbols
            (",", "、"),
            (".", "。"),
            ("-", "ー"),
            ("[", "「"),
            ("]", "」"),
            ("z/", "・"),
            ("z.", "…"),
            ("z,", "‥"),
            ("z-", "〜"),
            ("zh", "←"),
            ("zj", "↓"),
            ("zk", "↑"),
            ("zl", "→"),
        ];

        for (k, v) in entries {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Self::from_map(map)
    }

    pub fn from_map(map: HashMap<String, String>) -> Self {
        let mut prefixes = HashMap::new();
        for key in map.keys() {
            let mut prefix = String::new();
            let chars: Vec<char> = key.chars().collect();
            for ch in chars.iter().take(chars.len().saturating_sub(1)) {
                prefix.push(*ch);
                prefixes.insert(prefix.clone(), ());
            }
        }
        Self { map, prefixes }
    }

    pub fn load_with_custom(path: Option<&Path>) -> Self {
        let mut base = Self::standard();
        let Some(path) = path else {
            return base;
        };
        if !path.exists() {
            return base;
        }
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Ok(custom) = toml::from_str::<CustomRomajiFile>(&content) {
                let mut map = if custom.replace {
                    HashMap::new()
                } else {
                    base.map
                };
                for (k, v) in custom.table {
                    map.insert(k, v);
                }
                base = Self::from_map(map);
            }
        }
        base
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(|s| s.as_str())
    }

    pub fn is_prefix(&self, key: &str) -> bool {
        self.prefixes.contains_key(key)
    }
}

#[derive(Debug, Clone)]
pub struct RomajiBuffer {
    table: RomajiTable,
    pending: String,
}

impl RomajiBuffer {
    pub fn new(table: RomajiTable) -> Self {
        Self {
            table,
            pending: String::new(),
        }
    }

    pub fn pending(&self) -> &str {
        &self.pending
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    pub fn pop(&mut self) -> bool {
        self.pending.pop().is_some()
    }

    /// Flush trailing lone `n` as `ん` (used before Space/Enter/Tab).
    pub fn flush_n(&mut self) -> String {
        if self.pending == "n" {
            self.pending.clear();
            return "ん".to_string();
        }
        String::new()
    }

    /// Flush everything in pending buffer (turning lone `n` into `ん`, otherwise returning raw).
    pub fn flush_all(&mut self) -> String {
        if self.pending == "n" {
            self.pending.clear();
            return "ん".to_string();
        }
        std::mem::take(&mut self.pending)
    }

    /// Push one character and return any newly produced hiragana/punctuation.
    pub fn push(&mut self, ch: char) -> String {
        let mut out = String::new();
        self.push_internal(ch, &mut out);
        out
    }

    fn push_internal(&mut self, ch: char, out: &mut String) {
        // Handle lone 'n' followed by a char that cannot continue an n-sequence.
        if self.pending == "n" {
            let mut candidate = String::with_capacity(2);
            candidate.push('n');
            candidate.push(ch);
            if let Some(kana) = self.table.get(&candidate) {
                out.push_str(kana);
                self.pending.clear();
                return;
            }
            if self.table.is_prefix(&candidate) {
                self.pending = candidate;
                return;
            }
            // Otherwise commit 'ん' and re-process ch.
            out.push('ん');
            self.pending.clear();
            self.push_internal(ch, out);
            return;
        }

        // Handle geminate consonants (e.g., kk -> っ + k, tt -> っ + t).
        if self.pending.len() == 1 {
            let prev = self.pending.chars().next().unwrap();
            if prev == ch
                && ch.is_ascii_alphabetic()
                && !matches!(ch, 'a' | 'i' | 'u' | 'e' | 'o' | 'n')
            {
                let mut candidate = String::with_capacity(2);
                candidate.push(prev);
                candidate.push(ch);
                if self.table.get(&candidate).is_none() && !self.table.is_prefix(&candidate) {
                    out.push('っ');
                    // keep single `ch` in pending
                    return;
                }
            }
        }

        let mut candidate = self.pending.clone();
        candidate.push(ch);

        if let Some(kana) = self.table.get(&candidate) {
            out.push_str(kana);
            self.pending.clear();
            return;
        }

        if self.table.is_prefix(&candidate) {
            self.pending = candidate;
            return;
        }

        // No match and not a prefix.
        if !self.pending.is_empty() {
            // Discard invalid prefix or emit if non-alphabetic, then retry ch fresh.
            self.pending.clear();
            self.push_internal(ch, out);
            return;
        }

        // Direct character passthrough (e.g., digits, unknown symbols).
        out.push(ch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert_str(s: &str) -> String {
        let mut buf = RomajiBuffer::new(RomajiTable::standard());
        let mut out = String::new();
        for ch in s.chars() {
            out.push_str(&buf.push(ch));
        }
        out.push_str(&buf.flush_all());
        out
    }

    #[test]
    fn converts_basic_sentences() {
        assert_eq!(convert_str("kyouhaiitenkidesune."), "きょうはいいてんきですね。");
        assert_eq!(convert_str("nihongo"), "にほんご");
        assert_eq!(convert_str("kitte"), "きって");
        assert_eq!(convert_str("shinkansen"), "しんかんせん");
        assert_eq!(convert_str("kon'nichiha"), "こんにちは");
        assert_eq!(convert_str("z/"), "・");
    }
}
