//! `TEXT.FLX`：每個 FLEX 項目是一個以 NUL 結尾的字串。
//! 0x000–0x3FF 為物品名稱（索引即 shape 編號）、0x400– 為訊息、0x500– 為雜項。

use crate::{decode_dos, flex::Flex, Result};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEntry {
    pub index: usize,
    pub text: String,
}

pub fn read_text_flx(path: impl AsRef<Path>) -> Result<Vec<TextEntry>> {
    Ok(entries_from_flex(&Flex::open(path)?))
}

pub fn entries_from_flex(flex: &Flex) -> Vec<TextEntry> {
    (0..flex.len())
        .filter_map(|index| {
            let raw = flex.get(index)?;
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            (end > 0).then(|| TextEntry { index, text: decode_dos(&raw[..end]) })
        })
        .collect()
}

/// `TEXT.FLX` 的物品名稱可能是 `冠詞/名稱/單數字尾/複數字尾`（和 Exult 的 `get_name` 相同）。
/// 數量大於 1 時前面加數字；中文譯名不需要英文的單複數字尾。
pub fn display_name(raw: &str, quantity: u16) -> String {
    let parts: Vec<&str> = raw.split('/').collect();
    let [article, name, singular, plural] = parts[..] else {
        return if quantity > 1 { format!("{quantity} {raw}") } else { raw.to_string() };
    };
    let english = name.is_ascii();
    let suffix = |s: &'_ str| if english { s.to_string() } else { String::new() };
    if quantity > 1 {
        format!("{quantity} {name}{}", suffix(plural))
    } else if english && !article.is_empty() {
        format!("{article} {name}{}", suffix(singular))
    } else {
        format!("{name}{}", suffix(singular))
    }
}

pub fn category(index: usize) -> &'static str {
    match index {
        0..=0x3ff => "物品名稱",
        0x400..=0x4ff => "訊息",
        _ => "雜項",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flex::write_flex;

    #[test]
    fn names_with_slashes() {
        assert_eq!(display_name("a/gold coin//s", 1), "a gold coin");
        assert_eq!(display_name("a/gold coin//s", 5), "5 gold coins");
        assert_eq!(display_name("/金幣//s", 1), "金幣");
        assert_eq!(display_name("/金幣//s", 5), "5 金幣");
        assert_eq!(display_name("背包", 1), "背包");
    }

    #[test]
    fn skips_empty() {
        let f = Flex::from_bytes(write_flex("t", &[&b"Sword\0"[..], &b""[..], &b"\0"[..], &b"Shield\0pad"[..]])).unwrap();
        let e = entries_from_flex(&f);
        assert_eq!(e.iter().map(|e| (e.index, e.text.as_str())).collect::<Vec<_>>(), [(0, "Sword"), (3, "Shield")]);
    }
}
