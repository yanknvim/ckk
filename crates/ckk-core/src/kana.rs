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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_hiragana_to_katakana() {
        assert_eq!(hiragana_to_katakana("きょうはいい天気"), "キョウハイイ天気");
        assert_eq!(hiragana_to_katakana("ゔぁーっ"), "ヴァーッ");
    }
}
