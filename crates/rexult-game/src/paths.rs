//! 跨平台的資料夾位置：存檔資料夾與 Exult 的預設資料夾。只用標準函式庫。

use std::path::PathBuf;

/// rexult 自己的資料夾（存檔、啟動器記住的遊戲資料夾等）。
/// macOS：`~/Library/Application Support/rexult`；Windows：`%APPDATA%\rexult`；
/// 其他：`$XDG_DATA_HOME/rexult`，沒有就 `~/.local/share/rexult`。
pub fn data_dir() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/rexult")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default()).join("rexult")
    } else {
        std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("rexult")
    }
}

/// 沒指定遊戲資料夾時找的預設位置（Exult 的安裝處）。
pub fn default_game_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files")).join("Exult")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/Exult")
    } else {
        PathBuf::from("/usr/share/exult")
    }
}

/// Exult 放數位音效包的 `data` 資料夾（使用者層級）。
pub fn exult_user_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(default_game_dir().join("data"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/Exult/data"))
    } else {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".exult/data"))
    }
}

/// 記住某款遊戲（`bg`／`si`）資料夾的檔案。
fn game_dir_file(code: &str) -> PathBuf {
    data_dir().join(format!("{code}.game_dir"))
}

/// 上次在選取視窗為這款遊戲選的資料夾（資料夾還在才算）。
pub fn saved_game_dir(code: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(game_dir_file(code)).ok()?;
    let dir = PathBuf::from(text.trim());
    dir.is_dir().then_some(dir)
}

/// 記住這款遊戲的資料夾，下次啟動直接使用；寫不進去就算了（只是下次要再選）。
pub fn save_game_dir(code: &str, dir: &std::path::Path) {
    let file = game_dir_file(code);
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, dir.to_string_lossy().as_bytes());
}

/// 記住譯文資料夾的檔案。
fn translations_dir_file() -> PathBuf {
    data_dir().join("translations.dir")
}

/// 資料夾裡有沒有 `<bg|si>…zh-TW.json` 譯文檔（`bg.zh-TW.json`、`si.signs.zh-TW.json` 等）。
fn has_translation_files(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| rd.flatten().any(|e| e.file_name().to_str().is_some_and(|n| (n.starts_with("bg.") || n.starts_with("si.")) && n.ends_with(".zh-TW.json"))))
}

/// 使用者選的資料夾裡找譯文：資料夾本身有譯文檔就用它，否則看底下的 `translations/`；都沒有回 `None`。
pub fn resolve_translations_dir(chosen: &std::path::Path) -> Option<PathBuf> {
    [chosen.to_path_buf(), chosen.join("translations")].into_iter().find(|d| has_translation_files(d))
}

/// 上次選的譯文資料夾（資料夾還在才算）。
pub fn saved_translations_dir() -> Option<PathBuf> {
    let text = std::fs::read_to_string(translations_dir_file()).ok()?;
    let dir = PathBuf::from(text.trim());
    dir.is_dir().then_some(dir)
}

/// 記住譯文資料夾，下次啟動直接使用；寫不進去就算了。
pub fn save_translations_dir(dir: &std::path::Path) {
    let file = translations_dir_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, dir.to_string_lossy().as_bytes());
}

/// 某款遊戲的存檔路徑（`bg.sav`／`si.sav`）。
pub fn save_path(code: &str) -> PathBuf {
    data_dir().join(format!("{code}.sav"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translations_dir_accepts_the_folder_or_its_parent() {
        let root = std::env::temp_dir().join(format!("rexult-tr-test-{}", std::process::id()));
        let inner = root.join("translations");
        let _ = std::fs::create_dir_all(&inner);
        assert_eq!(resolve_translations_dir(&root), None);
        let _ = std::fs::write(inner.join("bg.zh-TW.json"), b"{}");
        assert_eq!(resolve_translations_dir(&inner), Some(inner.clone()));
        assert_eq!(resolve_translations_dir(&root), Some(inner.clone()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_path_is_inside_data_dir() {
        let p = save_path("bg");
        assert!(p.starts_with(data_dir()));
        assert_eq!(p.file_name().and_then(|n| n.to_str()), Some("bg.sav"));
    }
}
