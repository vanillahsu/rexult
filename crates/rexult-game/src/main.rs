//! rexult-game：Ultima VII（DOS 版）遊戲本體——Rust + gpui 重新實作的引擎。
//!
//! 直接讀原版資料檔，不需要 Exult。譯文（`translations/<bg|si>.zh-TW.json`）若存在就自動套用；
//! 翻譯與資料檢視是另一個程式 `rexult-translate`。

use gpui_kit::*;
use rexult_data::game::GameDir;
use rexult_data::patch;
use rexult_data::translation::{load_sign_captions, load_voice_captions, TranslationFile};
use std::path::PathBuf;

mod audio;
mod clock;
mod game_view;
mod mouse;
mod paths;
mod prefs;
mod shell;

/// 依序找：選單指定的譯文資料夾（只對 `translations/` 底下的檔）、目前目錄、執行檔往上幾層（從 target/release 直接執行時能找到專案的 translations/）。
fn find_file(name: &str) -> PathBuf {
    // 使用者在選單指定過譯文資料夾就先看那裡。
    let chosen = name.strip_prefix("translations/").and_then(|base| Some(paths::saved_translations_dir()?.join(base))).filter(|p| p.exists());
    if let Some(p) = chosen {
        return p;
    }
    let mut cands = vec![PathBuf::from(name), paths::data_dir().join(name)];
    if let Ok(exe) = std::env::current_exe() {
        cands.extend(exe.ancestors().skip(1).take(4).map(|d| d.join(name)));
    }
    cands.into_iter().find(|p| p.exists()).unwrap_or_else(|| PathBuf::from(name))
}

/// 讀譯文檔，回傳 usecode 補丁與物品名稱譯文；沒有譯文就都是空的。
fn load_translation(game: &GameDir, path: Option<PathBuf>) -> (Option<Vec<u8>>, std::collections::HashMap<usize, String>) {
    let path = path.unwrap_or_else(|| find_file(&format!("translations/{}.zh-TW.json", game.kind.code())));
    let Ok(file) = TranslationFile::load(&path) else {
        eprintln!("沒有譯文檔（{}），使用原文。", path.display());
        return (None, Default::default());
    };
    let (done, total) = file.progress();
    eprintln!("載入譯文 {} → {done}/{total}", path.display());
    if done == 0 {
        return (None, Default::default());
    }
    let patch = game.file("USECODE").ok().and_then(|p| std::fs::read(p).ok()).and_then(|orig| patch::build_usecode_patch(&orig, &file).ok()).map(|(bytes, _)| bytes);
    let names = file
        .entries
        .iter()
        .filter(|e| e.is_translated())
        .filter_map(|e| Some((usize::from_str_radix(e.key.strip_prefix("text:")?, 16).ok()?, e.target.clone())))
        // shape 名稱（< 0x400）、喊話（0x400 起）與依外觀區分的雜項名稱（0x500 起）。
        .collect();
    (patch, names)
}

fn main() {
    let requested = shell::requested_dir();
    let dir = requested.clone().unwrap_or_else(paths::default_game_dir);
    let (mut games, chosen) = shell::find_games(&dir);
    shell::add_saved_games(&mut games);
    if games.is_empty() {
        // 不離開：進畫面後讓使用者自己選資料夾。
        eprintln!("用法：rexult-game [遊戲目錄] [譯文檔.json]\n（或設定環境變數 REXULT_GAME_DIR）\n{} 底下找不到遊戲，改由畫面選擇。", dir.display());
    }
    // 有指定目錄才直接進那一套，否則先挑。
    let start = chosen.filter(|_| requested.is_some());
    // 第二個參數指定的譯文檔只用在指定的那一套。
    let custom = std::env::args().skip(1).filter(|a| !a.starts_with('-')).nth(1).map(PathBuf::from);
    let load = Box::new(move |game: &GameDir| {
        let (patch, names) = load_translation(game, custom.clone().filter(|_| Some(game.kind) == start));
        let signs = load_sign_captions(&find_file(&format!("translations/{}.signs.zh-TW.json", game.kind.code())));
        let voices = load_voice_captions(&find_file(&format!("translations/{}.voices.zh-TW.json", game.kind.code())));
        let autonotes = std::fs::read_to_string(find_file(&format!("translations/{}.autonotes.txt", game.kind.code()))).map(|t| rexult_data::notebook::parse_autonotes(&t)).unwrap_or_default();
        let guide = rexult_data::guide::Guide::load(&find_file(&format!("translations/{}.guide.json", game.kind.code()))).unwrap_or_default();
        shell::Texts { patch, names, signs, voices, autonotes, guide }
    });
    let init_scale = match prefs::Prefs::load().scale_mode {
        0 => rexult_ui::scale::Mode::Pixel,
        2 => rexult_ui::scale::Mode::Smooth,
        _ => rexult_ui::scale::Mode::Sharp,
    };
    rexult_ui::scale::set_mode(init_scale);
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys([gpui::KeyBinding::new("cmd-q", game_view::Quit, None)]);
        cx.set_menus(vec![gpui::Menu { name: "rexult".into(), items: vec![gpui::MenuItem::action("離開 rexult", game_view::Quit)], disabled: false }]);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("rexult".into()), ..Default::default() }),
            window_bounds: Some(if prefs::Prefs::load().fullscreen {
                WindowBounds::Fullscreen(Bounds::centered(None, size(px(1240.), px(780.)), cx))
            } else {
                WindowBounds::Windowed(Bounds::centered(None, size(px(1240.), px(780.)), cx))
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| shell::Shell::new(games, start, load, window, cx))).map(|(handle, _)| handle).ok();
        cx.activate(true);
    });
}
