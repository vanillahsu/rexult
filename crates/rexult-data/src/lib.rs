//! 讀取 Ultima VII（DOS 版）原始資料檔，並抽出可翻譯文字的函式庫。
//!
//! 資料格式參考 Exult（GPL-2.0-or-later）：
//! - [`flex`]：FLEX 封存檔（`TEXT.FLX`、`SHAPES.VGA` 等）
//! - [`usecode`]：`USECODE` 檔，對話腳本的字串都在函式的資料區
//! - [`text`]：`TEXT.FLX` 內的物品名稱／雜項訊息
//! - [`palette`]、[`shape`]：調色盤與 RLE 圖形（SHAPES.VGA、FACES.VGA…）
//! - [`map`]、[`render`]：世界地圖（U7MAP/U7CHUNKS/U7IFIX）與等角投影渲染
//! - [`state`]：初始遊戲狀態（INITGAME.DAT：NPC 與可移動物件）
//! - [`font`]：原版點陣字型 + TrueType 漢字的混排文字繪製
//! - [`game`]：遊戲目錄偵測（Black Gate / Serpent Isle）
//! - [`patch`]：把譯文寫成 Exult 可載入的 `patch/usecode`、`patch/text.flx`
//! - [`translation`]：翻譯檔（原文 → 繁體中文）與控制碼驗證

pub mod ambient;
pub mod barge;
pub mod bell;
pub mod bodies;
pub mod book;
pub mod breakable;
pub mod combat;
pub mod craft;
pub mod desk;
pub mod dialog;
pub mod dungeon;
pub mod eat;
pub mod effects;
pub mod egg;
pub mod field;
pub mod flex;
pub mod fli;
pub mod font;
pub mod forge;
pub mod formation;
pub mod game;
pub mod guide;
pub mod intrinsics;
pub mod items;
pub mod light;
pub mod map;
pub mod monsters;
pub mod names;
pub mod notebook;
pub mod palette;
pub mod paperdoll;
pub mod patch;
pub mod patrol;
pub mod practice;
pub mod projectile;
pub mod render;
pub mod replay;
pub mod save;
pub mod script;
pub mod shape;
pub mod spells;
pub mod state;
pub mod text;
pub mod translation;
pub mod trap;
pub mod usecode;
pub mod vm;
pub mod vortex;
pub mod waiter;
pub mod walk;

/// DOS 資料檔的文字是單位元組，這裡用 Latin-1 對應（byte → U+0000..U+00FF），
/// 保證任何位元組都能無損來回轉換。
pub fn decode_dos(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// [`decode_dos`] 的反向；超出 Latin-1 範圍的字元回傳 `None`
/// （例如已翻成中文的字串，不能直接寫回單位元組資料）。
pub fn encode_dos(s: &str) -> Option<Vec<u8>> {
    s.chars().map(|c| u8::try_from(c as u32).ok()).collect()
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O 錯誤：{0}")]
    Io(#[from] std::io::Error),
    #[error("{what} 格式錯誤：{detail}")]
    Format { what: &'static str, detail: String },
    #[error("JSON 錯誤：{0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn fmt_err<T>(what: &'static str, detail: impl Into<String>) -> Result<T> {
    Err(Error::Format { what, detail: detail.into() })
}
