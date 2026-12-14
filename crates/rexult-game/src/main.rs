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
mod game_view;
mod mouse;

fn locate_game_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::args().skip(1).find(|a| !a.starts_with('-')) {
        return Some(p.into());
    }
    if let Ok(p) = std::env::var("REXULT_GAME_DIR") {
        return Some(p.into());
    }
    ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"].iter().map(PathBuf::from).find(|p| p.exists())
}

/// 依序找：目前目錄、執行檔往上幾層（從 target/release 直接執行時能找到專案的 translations/）。
fn find_file(name: &str) -> PathBuf {
    let mut cands = vec![PathBuf::from(name)];
    if let Ok(exe) = std::env::current_exe() {
        cands.extend(exe.ancestors().skip(1).take(4).map(|d| d.join(name)));
    }
    cands.into_iter().find(|p| p.exists()).unwrap_or_else(|| PathBuf::from(name))
}

/// 讀譯文檔，回傳 usecode 補丁與物品名稱譯文；沒有譯文就都是空的。
fn load_translation(game: &GameDir) -> (Option<Vec<u8>>, std::collections::HashMap<usize, String>) {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    let path = args.get(1).map(PathBuf::from).unwrap_or_else(|| find_file(&format!("translations/{}.zh-TW.json", game.kind.code())));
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
    let Some(dir) = locate_game_dir() else {
        eprintln!("用法：rexult-game <遊戲目錄> [譯文檔.json]\n（或設定環境變數 REXULT_GAME_DIR）");
        std::process::exit(2);
    };
    let game = match GameDir::detect(&dir, None) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("錯誤：{e}");
            std::process::exit(1);
        }
    };
    let (patch, names) = load_translation(&game);
    let signs = load_sign_captions(&find_file(&format!("translations/{}.signs.zh-TW.json", game.kind.code())));
    let voices = load_voice_captions(&find_file(&format!("translations/{}.voices.zh-TW.json", game.kind.code())));
    let title = game.kind.title().to_string();
    rexult_ui::scale::set_mode(rexult_ui::scale::Mode::Sharp);
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys([gpui::KeyBinding::new("cmd-q", game_view::Quit, None)]);
        cx.set_menus(vec![gpui::Menu { name: "rexult".into(), items: vec![gpui::MenuItem::action("離開 rexult", game_view::Quit)], disabled: false }]);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some(format!("rexult — {title}").into()), ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1240.), px(780.)), cx))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let mut g = game_view::GameView::new(&game, window, cx);
                g.set_patch(patch, cx);
                g.set_item_names(names, cx);
                g.set_sign_captions(signs);
                g.set_voice_captions(voices);
                g
            })
        })
        .map(|(handle, _)| handle)
        .ok();
        cx.activate(true);
    });
}
