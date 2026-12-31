//! 翻譯檔（JSON）：每筆以穩定的 key 對應原文，保存繁體中文譯文。
//!
//! key 格式：`uc:<函式id 4 位十六進位>:<字串位移 4 位十六進位>`（USECODE 對話）、
//! `text:<索引 4 位十六進位>`（TEXT.FLX）。

use crate::game::{GameDir, GameKind};
use crate::{text, usecode::Usecode, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    /// 原文（Latin-1 解碼後的 DOS 字串）。
    pub source: String,
    /// 繁體中文譯文；空字串表示尚未翻譯。
    #[serde(default)]
    pub target: String,
    /// 用途標籤，如 `say`、`match`、`add_answer`、`item_name`。
    #[serde(default)]
    pub roles: Vec<String>,
}

impl Entry {
    pub fn is_translated(&self) -> bool {
        !self.target.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationFile {
    pub format: u32,
    pub game: GameKind,
    pub language: String,
    pub entries: Vec<Entry>,
}

impl TranslationFile {
    pub fn new(game: GameKind, entries: Vec<Entry>) -> Self {
        Self { format: FORMAT_VERSION, game, language: "zh-TW".into(), entries }
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        Ok(serde_json::from_slice(&std::fs::read(path)?)?)
    }

    /// 原子寫入（先寫暫存檔再改名），避免翻到一半當機弄壞檔案。
    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// 把先前的譯文併入剛從遊戲資料抽出的新條目：key 相同且原文未變者沿用譯文。
    /// 回傳 (沿用數, 原文已變或新擷取中已不存在而丟棄的譯文 key)。
    pub fn merge_from(&mut self, old: &TranslationFile) -> (usize, Vec<String>) {
        let old_by_key: HashMap<&str, &Entry> = old.entries.iter().map(|e| (e.key.as_str(), e)).collect();
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::with_capacity(self.entries.len());
        let (mut kept, mut dropped) = (0, Vec::new());
        for e in &mut self.entries {
            seen.insert(e.key.as_str());
            if let Some(o) = old_by_key.get(e.key.as_str()) {
                if o.source == e.source {
                    if o.is_translated() {
                        e.target = o.target.clone();
                        kept += 1;
                    }
                } else if o.is_translated() {
                    dropped.push(e.key.clone());
                }
            }
        }
        for o in &old.entries {
            if o.is_translated() && !seen.contains(o.key.as_str()) {
                dropped.push(o.key.clone());
            }
        }
        (kept, dropped)
    }

    /// 相同原文的未翻譯條目，沿用已翻譯條目的譯文。回傳補上的數量。
    pub fn fill_by_source(&mut self) -> usize {
        let mut memo: HashMap<String, String> = HashMap::new();
        for e in self.entries.iter().filter(|e| e.is_translated()) {
            memo.entry(e.source.clone()).or_insert_with(|| e.target.clone());
        }
        let mut n = 0;
        for e in self.entries.iter_mut().filter(|e| !e.is_translated()) {
            if let Some(t) = memo.get(&e.source) {
                e.target = t.clone();
                n += 1;
            }
        }
        n
    }

    pub fn progress(&self) -> (usize, usize) {
        (self.entries.iter().filter(|e| e.is_translated()).count(), self.entries.len())
    }
}

pub fn usecode_key(func: u32, offset: u32) -> String {
    format!("uc:{func:04x}:{offset:04x}")
}

pub fn text_key(index: usize) -> String {
    format!("text:{index:04x}")
}

/// 從遊戲目錄抽出所有可翻譯條目（TEXT.FLX + USECODE 字串）。
pub fn extract(game: &GameDir) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    if let Ok(path) = game.file("TEXT.FLX") {
        for t in text::read_text_flx(path)? {
            entries.push(Entry { key: text_key(t.index), source: t.text, target: String::new(), roles: vec![text::category(t.index).to_string()] });
        }
    }
    let uc = Usecode::open(game.file("USECODE")?)?;
    for f in &uc.functions {
        for s in &f.strings {
            entries.push(Entry { key: usecode_key(f.id, s.offset), source: s.text.clone(), target: String::new(), roles: s.roles(game.kind) });
        }
    }
    Ok(entries)
}

/// 檢查譯文是否保留了原文的控制碼。
///
/// 遊戲文字裡 `@` 是引號、`*` 是「按鍵繼續」、`~` 是換段，`%` 是格式佔位；
/// 譯文若少了或多了這些符號，遊戲內顯示會錯亂。回傳空陣列表示沒問題。
pub fn check_control_codes(source: &str, target: &str) -> Vec<String> {
    if target.is_empty() {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    for (c, name) in [('@', "引號 @"), ('*', "等待按鍵 *"), ('~', "換段 ~"), ('%', "佔位 %")] {
        let (a, b) = (source.matches(c).count(), target.matches(c).count());
        if a != b {
            warnings.push(format!("{name} 數量不符（原文 {a}、譯文 {b}）"));
        }
    }
    warnings
}

/// 告示牌內容的查詢鍵：符文合字展開、轉大寫、空白正規化，各行以 `/` 相連。
pub fn sign_key(lines: &[String]) -> String {
    lines.iter().map(|l| crate::vm::spell_out(&l.replace('~', " ")).split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("/")
}

/// 讀告示牌的中文說明檔（`{ 查詢鍵: 說明 }`）；沒有或讀不懂就是空的。
pub fn load_sign_captions(path: &std::path::Path) -> std::collections::HashMap<String, String> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// 過場語音的字幕。鍵是「哪一段:第幾段語音」，值是（語音開始後的毫秒數, 字幕）依序排列；
/// 空字串表示收掉。
pub type VoiceCaptions = std::collections::HashMap<String, Vec<(u64, String)>>;

/// 讀過場字幕檔；沒有或壞掉就是沒有字幕。台詞的譯文和其他譯文一樣放在 `translations/`，不進版本庫。
pub fn load_voice_captions(path: &std::path::Path) -> VoiceCaptions {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(key: &str, source: &str, target: &str) -> Entry {
        Entry { key: key.into(), source: source.into(), target: target.into(), roles: vec![] }
    }

    #[test]
    fn control_codes() {
        assert!(check_control_codes("@Hi*~", "@嗨*~").is_empty());
        assert_eq!(check_control_codes("@Hi@", "嗨").len(), 1);
        assert!(check_control_codes("@Hi@", "").is_empty());
    }

    #[test]
    fn merge_keeps_only_unchanged_sources() {
        let old = TranslationFile::new(GameKind::BlackGate, vec![e("a", "x", "甲"), e("b", "y", "乙"), e("c", "z", ""), e("gone", "g", "舊")]);
        let mut fresh = TranslationFile::new(GameKind::BlackGate, vec![e("a", "x", ""), e("b", "y2", ""), e("d", "w", "")]);
        let (kept, dropped) = fresh.merge_from(&old);
        assert_eq!((kept, dropped), (1, vec!["b".to_string(), "gone".to_string()]));
        assert_eq!(fresh.entries[0].target, "甲");
        assert_eq!(fresh.entries[1].target, "");
    }

    #[test]
    fn fill_by_source() {
        let mut f = TranslationFile::new(GameKind::BlackGate, vec![e("a", "Yes", "是"), e("b", "Yes", ""), e("c", "No", "")]);
        assert_eq!(f.fill_by_source(), 1);
        assert_eq!(f.entries[1].target, "是");
        assert_eq!(f.progress(), (2, 3));
    }
}
