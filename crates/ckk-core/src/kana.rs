/// Convert hiragana characters to katakana (preserving other characters).
pub fn hiragana_to_katakana(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            let code = c as u32;
            if (0x3041..=0x3096).contains(&code) {
                char::from_u32(code + 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

/// Convert katakana characters to hiragana (preserving other characters).
pub fn katakana_to_hiragana(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            let code = c as u32;
            if (0x30A1..=0x30F6).contains(&code) {
                char::from_u32(code - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_hiragana_katakana_roundtrip() {
        assert_eq!(hiragana_to_katakana("きょうはいい天気"), "キョウハイイ天気");
        assert_eq!(hiragana_to_katakana("ゔぁーっ"), "ヴァーッ");
        assert_eq!(katakana_to_hiragana("キョウハイイ"), "きょうはいい");
    }
}
