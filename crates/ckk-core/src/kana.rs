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

/// Convert printable ASCII (including space) to full-width characters (SKK 全角英数).
pub fn ascii_to_fullwidth(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            ' ' => '　',
            '!'..='~' => char::from_u32(c as u32 + 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Convert hiragana / full-width katakana and Japanese punctuation to JIS X 0201
/// half-width katakana (preserving other characters).
pub fn hiragana_to_halfwidth_katakana(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        let code = c as u32;
        let kata = if (0x3041..=0x3096).contains(&code) {
            char::from_u32(code + 0x60).unwrap_or(c)
        } else {
            c
        };
        let mapped: Option<&str> = match kata {
            'ァ' => Some("ｧ"),
            'ア' => Some("ｱ"),
            'ィ' => Some("ｨ"),
            'イ' => Some("ｲ"),
            'ゥ' => Some("ｩ"),
            'ウ' => Some("ｳ"),
            'ェ' => Some("ｪ"),
            'エ' => Some("ｴ"),
            'ォ' => Some("ｫ"),
            'オ' => Some("ｵ"),
            'カ' => Some("ｶ"),
            'ガ' => Some("ｶﾞ"),
            'キ' => Some("ｷ"),
            'ギ' => Some("ｷﾞ"),
            'ク' => Some("ｸ"),
            'グ' => Some("ｸﾞ"),
            'ケ' => Some("ｹ"),
            'ゲ' => Some("ｹﾞ"),
            'コ' => Some("ｺ"),
            'ゴ' => Some("ｺﾞ"),
            'サ' => Some("ｻ"),
            'ザ' => Some("ｻﾞ"),
            'シ' => Some("ｼ"),
            'ジ' => Some("ｼﾞ"),
            'ス' => Some("ｽ"),
            'ズ' => Some("ｽﾞ"),
            'セ' => Some("ｾ"),
            'ゼ' => Some("ｾﾞ"),
            'ソ' => Some("ｿ"),
            'ゾ' => Some("ｿﾞ"),
            'タ' => Some("ﾀ"),
            'ダ' => Some("ﾀﾞ"),
            'チ' => Some("ﾁ"),
            'ヂ' => Some("ﾁﾞ"),
            'ッ' => Some("ｯ"),
            'ツ' => Some("ﾂ"),
            'ヅ' => Some("ﾂﾞ"),
            'テ' => Some("ﾃ"),
            'デ' => Some("ﾃﾞ"),
            'ト' => Some("ﾄ"),
            'ド' => Some("ﾄﾞ"),
            'ナ' => Some("ﾅ"),
            'ニ' => Some("ﾆ"),
            'ヌ' => Some("ﾇ"),
            'ネ' => Some("ﾈ"),
            'ノ' => Some("ﾉ"),
            'ハ' => Some("ﾊ"),
            'バ' => Some("ﾊﾞ"),
            'パ' => Some("ﾊﾟ"),
            'ヒ' => Some("ﾋ"),
            'ビ' => Some("ﾋﾞ"),
            'ピ' => Some("ﾋﾟ"),
            'フ' => Some("ﾌ"),
            'ブ' => Some("ﾌﾞ"),
            'プ' => Some("ﾌﾟ"),
            'ヘ' => Some("ﾍ"),
            'ベ' => Some("ﾍﾞ"),
            'ペ' => Some("ﾍﾟ"),
            'ホ' => Some("ﾎ"),
            'ボ' => Some("ﾎﾞ"),
            'ポ' => Some("ﾎﾟ"),
            'マ' => Some("ﾏ"),
            'ミ' => Some("ﾐ"),
            'ム' => Some("ﾑ"),
            'メ' => Some("ﾒ"),
            'モ' => Some("ﾓ"),
            'ャ' => Some("ｬ"),
            'ヤ' => Some("ﾔ"),
            'ュ' => Some("ｭ"),
            'ユ' => Some("ﾕ"),
            'ョ' => Some("ｮ"),
            'ヨ' => Some("ﾖ"),
            'ラ' => Some("ﾗ"),
            'リ' => Some("ﾘ"),
            'ル' => Some("ﾙ"),
            'レ' => Some("ﾚ"),
            'ロ' => Some("ﾛ"),
            'ヮ' | 'ワ' => Some("ﾜ"),
            'ヰ' => Some("ｲ"),
            'ヱ' => Some("ｴ"),
            'ヲ' => Some("ｦ"),
            'ン' => Some("ﾝ"),
            'ヴ' => Some("ｳﾞ"),
            'ヵ' => Some("ｶ"),
            'ヶ' => Some("ｹ"),
            'ヷ' => Some("ﾜﾞ"),
            'ヸ' => Some("ｲﾞ"),
            'ヹ' => Some("ｴﾞ"),
            'ヺ' => Some("ｦﾞ"),
            '。' => Some("｡"),
            '「' => Some("｢"),
            '」' => Some("｣"),
            '、' => Some("､"),
            '・' => Some("･"),
            'ー' => Some("ｰ"),
            '゛' => Some("ﾞ"),
            '゜' => Some("ﾟ"),
            _ => None,
        };
        match mapped {
            Some(s) => out.push_str(s),
            None => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_hiragana_to_katakana() {
        assert_eq!(hiragana_to_katakana("きょうはいい天気"), "キョウハイイ天気");
        assert_eq!(hiragana_to_katakana("ゔぁーっ"), "ヴァーッ");
    }

    #[test]
    fn converts_ascii_to_fullwidth() {
        assert_eq!(ascii_to_fullwidth("Rust 123!"), "Ｒｕｓｔ　１２３！");
        assert_eq!(ascii_to_fullwidth("abcXYZ~\\"), "ａｂｃＸＹＺ～＼");
    }

    #[test]
    fn converts_hiragana_to_halfwidth_katakana() {
        assert_eq!(
            hiragana_to_halfwidth_katakana("きょうはいい天気"),
            "ｷｮｳﾊｲｲ天気"
        );
        assert_eq!(
            hiragana_to_halfwidth_katakana("がぎぐげごぱぴぷぺぽゔぁーっ"),
            "ｶﾞｷﾞｸﾞｹﾞｺﾞﾊﾟﾋﾟﾌﾟﾍﾟﾎﾟｳﾞｧｰｯ"
        );
        assert_eq!(
            hiragana_to_halfwidth_katakana("「てすと」、・。"),
            "｢ﾃｽﾄ｣､･｡"
        );
        assert_eq!(
            hiragana_to_halfwidth_katakana("カタカナABC123"),
            "ｶﾀｶﾅABC123"
        );
    }
}
