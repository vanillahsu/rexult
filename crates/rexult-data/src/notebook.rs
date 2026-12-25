//! 筆記本（Exult `Notebook_gump`）：某些全域旗標被設起來時，自動記下一則筆記，附上當時的日期、時間與位置。
//!
//! 旗標對應的文字來自 Exult 的 `autonotes.txt` 格式（`0x1B:一段話`，`#` 開頭是註解）。這份文字不隨程式提供，
//! 由使用者放在譯文資料夾（見 [`parse_autonotes`]）。

use std::collections::HashMap;

/// 一則筆記。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// 遊戲第幾天（從 1 起算）。
    pub day: u32,
    pub hour: u8,
    pub minute: u8,
    /// 記下筆記時聖者所在的 tile。
    pub at: (u16, u16),
    /// 由哪個全域旗標觸發。
    pub flag: Option<u16>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notebook {
    pub notes: Vec<Note>,
}

impl Notebook {
    /// 旗標 `flag` 被設起來：沒記過就新增一則，回傳有沒有新增（Exult 同一旗標只記一次）。
    pub fn add_flag(&mut self, flag: u16, text: &str, clock_minutes: u32, at: (u16, u16)) -> bool {
        if text.trim().is_empty() || self.notes.iter().any(|n| n.flag == Some(flag)) {
            return false;
        }
        self.notes.push(Note { day: clock_minutes / (24 * 60) + 1, hour: (clock_minutes / 60 % 24) as u8, minute: (clock_minutes % 60) as u8, at, flag: Some(flag), text: text.trim().to_string() });
        true
    }

    /// 玩家手動新增一則無旗標筆記。
    pub fn add_manual(&mut self, text: &str, clock_minutes: u32, at: (u16, u16)) -> bool {
        let body = text.trim();
        if body.is_empty() {
            return false;
        }
        self.notes.push(Note { day: clock_minutes / (24 * 60) + 1, hour: (clock_minutes / 60 % 24) as u8, minute: (clock_minutes % 60) as u8, at, flag: None, text: body.to_string() });
        true
    }

    /// 刪除第 `idx` 則筆記。
    pub fn remove(&mut self, idx: usize) -> bool {
        if idx >= self.notes.len() {
            return false;
        }
        self.notes.remove(idx);
        true
    }
}

/// 讀 `autonotes.txt`：每行 `旗標編號:文字`，編號可寫 `0x1B` 或十進位；`#` 開頭是註解。
/// 文字裡的 `\n` 是換行。Exult 的檔案也列了只有識別名稱（`MET_IOLO` 這種全大寫）的旗標，那不是給人看的，略過。
pub fn parse_autonotes(text: &str) -> HashMap<u16, String> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let (n, body) = l.split_once(':')?;
            let n = n.trim();
            let flag = n.strip_prefix("0x").or_else(|| n.strip_prefix("0X")).map_or_else(|| n.parse().ok(), |h| u16::from_str_radix(h, 16).ok())?;
            let body = body.trim().replace("\\n", "\n");
            let identifier = body.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            (!body.is_empty() && !identifier).then_some((flag, body))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autonotes_keep_sentences_and_skip_identifiers_and_comments() {
        let notes = parse_autonotes("# 註解\n0x0:SEEN_TETRA\n0x1B:A clue about the mill.\n#0x1F:WHEEL_1\n12:Two\\nlines\nbad line\n0x20:\n");
        assert_eq!(notes.len(), 2);
        assert_eq!(notes.get(&0x1B).map(String::as_str), Some("A clue about the mill."));
        assert_eq!(notes.get(&12).map(String::as_str), Some("Two\nlines"));
    }

    #[test]
    fn a_flag_is_noted_once_with_the_time_and_place() {
        let mut book = Notebook::default();
        assert!(book.add_flag(27, "  A clue about the mill.  ", 2 * 24 * 60 + 13 * 60 + 5, (100, 200)));
        assert!(!book.add_flag(27, "again", 3 * 24 * 60, (1, 1)), "同一旗標只記一次");
        assert!(!book.add_flag(28, "   ", 0, (1, 1)), "空白不記");
        assert_eq!(book.notes, vec![Note { day: 3, hour: 13, minute: 5, at: (100, 200), flag: Some(27), text: "A clue about the mill.".into() }]);
    }

    #[test]
    fn manual_notes_can_be_added_and_removed() {
        let mut nb = Notebook::default();
        assert!(!nb.add_manual("   ", 100, (10, 20)));
        assert!(nb.add_manual("記住暗門位置", 24 * 60 + 90, (100, 200)));
        assert_eq!(nb.notes.len(), 1);
        assert_eq!(nb.notes[0].flag, None);
        assert_eq!((nb.notes[0].day, nb.notes[0].hour, nb.notes[0].minute), (2, 1, 30));
        assert!(nb.remove(0));
        assert!(!nb.remove(0));
        assert!(nb.notes.is_empty());
    }
}
