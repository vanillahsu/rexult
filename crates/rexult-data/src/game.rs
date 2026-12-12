//! 遊戲目錄偵測。DOS 版安裝目錄結構為 `<根>/STATIC/{USECODE,TEXT.FLX,...}`。

use crate::{fmt_err, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GameKind {
    BlackGate,
    SerpentIsle,
}

impl GameKind {
    pub fn code(self) -> &'static str {
        match self {
            GameKind::BlackGate => "bg",
            GameKind::SerpentIsle => "si",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            GameKind::BlackGate => "Ultima VII: The Black Gate",
            GameKind::SerpentIsle => "Ultima VII Part Two: Serpent Isle",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "bg" | "blackgate" => Some(Self::BlackGate),
            "si" | "serpentisle" => Some(Self::SerpentIsle),
            _ => None,
        }
    }

    pub fn intrinsic_name(self, id: usize) -> Option<&'static str> {
        use crate::intrinsics::{BG_INTRINSICS, SI_INTRINSICS};
        match self {
            GameKind::BlackGate => BG_INTRINSICS.get(id),
            GameKind::SerpentIsle => SI_INTRINSICS.get(id),
        }
        .copied()
    }
}

#[derive(Debug, Clone)]
pub struct GameDir {
    pub kind: GameKind,
    pub static_dir: PathBuf,
}

/// 在 `dir` 底下以不分大小寫尋找檔名（DOS 檔名在 macOS/Linux 上大小寫不定）。
pub fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
}

impl GameDir {
    /// `path` 可以是遊戲根目錄或其 `STATIC` 子目錄。`kind` 為 `None` 時依檔案自動判斷。
    pub fn detect(path: impl AsRef<Path>, kind: Option<GameKind>) -> Result<Self> {
        let path = path.as_ref();
        let static_dir = if find_file(path, "USECODE").is_some() {
            path.to_path_buf()
        } else if let Some(s) = find_file(path, "STATIC") {
            s
        } else {
            return fmt_err("遊戲目錄", format!("{} 底下找不到 STATIC/USECODE", path.display()));
        };
        if find_file(&static_dir, "USECODE").is_none() {
            return fmt_err("遊戲目錄", format!("{} 缺少 USECODE", static_dir.display()));
        }
        let kind = match kind {
            Some(k) => k,
            // SI 才有 INTRO.DAT / MAINMENU.DRV；BG 才有 INTROADM.DAT / ENDGAME.DAT。
            None if ["INTRO.DAT", "MAINMENU.DRV", "SERPENT.OFX"]
                .iter()
                .any(|n| find_file(&static_dir, n).is_some()) =>
            {
                GameKind::SerpentIsle
            }
            None => GameKind::BlackGate,
        };
        Ok(Self { kind, static_dir })
    }

    pub fn file(&self, name: &str) -> Result<PathBuf> {
        match find_file(&self.static_dir, name) {
            Some(p) => Ok(p),
            None => fmt_err("遊戲目錄", format!("找不到 {name}")),
        }
    }
}
