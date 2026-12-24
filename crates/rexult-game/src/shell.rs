//! 最外層畫面：兩套遊戲都在時先讓玩家挑（Exult 的 `ExultMenu`），挑了才建立 [`GameView`]。

use crate::game_view::{self, title_picture, GameView, LeaveGame};
use gpui_kit::*;
use rexult_data::game::{GameDir, GameKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `dir` 是某一套遊戲時，連同旁邊資料夾的另一套一起回傳，第二個值是指定的那一套；
/// `dir` 是上層資料夾時只回傳底下找到的。
pub fn find_games(dir: &Path) -> (Vec<GameDir>, Option<GameKind>) {
    let chosen = GameDir::detect(dir, None).ok();
    let kind = chosen.as_ref().map(|g| g.kind);
    let root = match &chosen {
        Some(g) => {
            let root = match g.static_dir.file_name() {
                Some(n) if n.eq_ignore_ascii_case("STATIC") => g.static_dir.parent(),
                _ => Some(g.static_dir.as_path()),
            };
            root.and_then(Path::parent).map(Path::to_path_buf)
        }
        None => Some(dir.to_path_buf()),
    };
    let mut games: Vec<GameDir> = chosen.into_iter().collect();
    for name in ["blackgate", "serpentisle"] {
        let Some(found) = root.as_deref().and_then(|r| GameDir::detect(r.join(name), None).ok()) else { continue };
        if games.iter().all(|g| g.kind != found.kind) {
            games.push(found);
        }
    }
    games.sort_by_key(|g| g.kind == GameKind::SerpentIsle);
    (games, kind)
}

/// 補上使用者先前在選取視窗為各款遊戲選好的資料夾（已經找到的不動）。
pub fn add_saved_games(games: &mut Vec<GameDir>) {
    for kind in [GameKind::BlackGate, GameKind::SerpentIsle] {
        if games.iter().any(|g| g.kind == kind) {
            continue;
        }
        let found = crate::paths::saved_game_dir(kind.code()).and_then(|d| GameDir::detect(d, None).ok()).filter(|g| g.kind == kind);
        games.extend(found);
    }
    games.sort_by_key(|g| g.kind == GameKind::SerpentIsle);
}

fn kind_name(kind: GameKind) -> &'static str {
    match kind {
        GameKind::BlackGate => "黑月之門",
        GameKind::SerpentIsle => "蛇島",
    }
}

/// 遊戲譯文：`path` 指定譯文檔，沒指定就找 `translations/`。
pub struct Texts {
    pub patch: Option<Vec<u8>>,
    pub names: std::collections::HashMap<usize, String>,
    pub signs: std::collections::HashMap<String, String>,
    pub voices: rexult_data::translation::VoiceCaptions,
    pub autonotes: std::collections::HashMap<u16, String>,
    pub guide: rexult_data::guide::Guide,
}

type Loader = Box<dyn Fn(&GameDir) -> Texts>;

/// 標題圖和它顯示的寬高。
type Picture = Option<(Arc<RenderImage>, f32, f32)>;

enum Stage {
    Pick,
    /// 訂閱要跟畫面一起活著。
    Play {
        view: Entity<GameView>,
        _leave: Subscription,
    },
}

pub struct Shell {
    games: Vec<(GameDir, Picture)>,
    load: Loader,
    stage: Stage,
    selected: usize,
    focus: FocusHandle,
    /// 選資料夾後找不到遊戲時顯示的說明。
    notice: Option<String>,
    /// 提示是好消息（已指定譯文資料夾）而不是錯誤：用淡綠色。
    notice_ok: bool,
}

impl Shell {
    pub fn new(games: Vec<GameDir>, start: Option<GameKind>, load: Loader, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let games: Vec<_> = games.into_iter().map(|g| (g, None)).collect();
        let only = (games.len() == 1).then(|| games.first().map(|g| g.0.kind)).flatten();
        let mut shell = Self { games, load, stage: Stage::Pick, selected: 0, focus: cx.focus_handle(), notice: None, notice_ok: false };
        match start.or(only).and_then(|k| shell.games.iter().position(|g| g.0.kind == k)) {
            Some(i) => shell.play(i, window, cx),
            None => shell.show_picker(window, cx),
        }
        shell
    }

    fn show_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (game, picture) in &mut self.games {
            if picture.is_none() {
                *picture = title_picture(game, 2);
            }
        }
        self.stage = Stage::Pick;
        window.set_window_title("rexult");
        window.focus(&self.focus, cx);
        // 這裡沒有進度可丟，關視窗直接離開（也蓋掉上一個遊戲畫面留下的確認框）。
        window.on_window_should_close(cx, |_, cx| {
            cx.quit();
            true
        });
        cx.notify();
    }

    /// 開始第 `i` 套遊戲；超過清單就是「離開」。
    fn play(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = i.checked_sub(self.games.len()).and_then(|k| self.missing().get(k).copied()) {
            self.choose_dir(kind, window, cx);
            return;
        }
        if i == self.games.len() + self.missing().len() {
            self.choose_translations(cx);
            return;
        }
        let Some((game, _)) = self.games.get(i) else {
            cx.quit();
            return;
        };
        self.selected = i;
        let texts = (self.load)(game);
        window.set_window_title(&format!("rexult — {}", game.kind.title()));
        let can_leave = self.games.len() > 1;
        let view = cx.new(|cx| {
            let mut g = GameView::new(game, window, cx);
            g.set_patch(texts.patch, cx);
            g.set_item_names(texts.names, cx);
            g.set_sign_captions(texts.signs);
            g.set_voice_captions(texts.voices);
            g.set_autonotes(texts.autonotes);
            g.set_guide(texts.guide);
            g.set_can_leave(can_leave);
            g
        });
        let sub = cx.subscribe_in(&view, window, |shell, _, _: &LeaveGame, window, cx| shell.show_picker(window, cx));
        self.stage = Stage::Play { view, _leave: sub };
        cx.notify();
    }

    /// 跳出系統的選資料夾視窗，選了就重新找遊戲。
    fn choose_dir(&mut self, kind: GameKind, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(format!("選擇「{}」（{}）的遊戲資料夾", kind_name(kind), kind.title()).into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            this.update_in(cx, |t, window, cx| t.use_dir(kind, dir, window, cx)).ok();
        })
        .detach();
    }

    /// 跳出系統的選資料夾視窗讓使用者指定譯文放哪裡（選譯文資料夾本身，或它的上一層）。
    fn choose_translations(&mut self, cx: &mut Context<Self>) {
        let rx =
            cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("選擇譯文資料夾（內含 bg.zh-TW.json、si.zh-TW.json）".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            this.update(cx, |t, cx| {
                match crate::paths::resolve_translations_dir(&dir) {
                    Some(found) => {
                        crate::paths::save_translations_dir(&found);
                        t.notice_ok = true;
                        t.notice = Some(format!("已指定譯文資料夾：{}（下次開始遊戲時套用）", found.display()));
                    }
                    None => {
                        t.notice_ok = false;
                        t.notice = Some(format!("「{}」裡找不到譯文檔（bg.zh-TW.json、si.zh-TW.json）。請選含有它們的資料夾，或它的上一層。", dir.display()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 還沒找到的遊戲（選單會多一格讓使用者指定它的資料夾）。
    fn missing(&self) -> Vec<GameKind> {
        [GameKind::BlackGate, GameKind::SerpentIsle].into_iter().filter(|k| self.games.iter().all(|g| g.0.kind != *k)).collect()
    }

    /// 使用者為 `kind` 選了 `dir`；不是那一款就留在選單並說明。
    fn use_dir(&mut self, kind: GameKind, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = kind_name(kind);
        let found = GameDir::detect(&dir, None).ok();
        let game = match found {
            Some(g) if g.kind == kind => g,
            Some(g) => {
                self.notice_ok = false;
                self.notice = Some(format!("「{}」是{}的資料夾，不是{name}。請重新選擇{name}的資料夾。", dir.display(), kind_name(g.kind)));
                cx.notify();
                return;
            }
            None => {
                self.notice_ok = false;
                self.notice = Some(format!("「{}」底下找不到遊戲。請選{name}含有 STATIC 的資料夾（或直接含 USECODE 的那層）。", dir.display()));
                cx.notify();
                return;
            }
        };
        crate::paths::save_game_dir(kind.code(), &dir);
        self.notice = None;
        self.games.push((game, None));
        self.games.sort_by_key(|g| g.0.kind == GameKind::SerpentIsle);
        self.selected = 0;
        self.show_picker(window, cx);
    }

    fn key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        // 遊戲之後是各款缺少的遊戲的「選擇資料夾」，最後一格是「離開」。
        let n = self.games.len() + self.missing().len() + 2;
        match key {
            "up" | "left" => self.selected = (self.selected + n - 1) % n,
            "down" | "right" | "tab" => self.selected = (self.selected + 1) % n,
            "enter" | "space" => self.play(self.selected, window, cx),
            _ => return,
        }
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Stage::Play { view, .. } = &self.stage {
            return div().size_full().child(view.clone()).into_any_element();
        }
        let entry = |i: usize, cx: &mut Context<Self>| {
            let chosen = i == self.selected;
            div()
                .id(("game", i))
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .px_6()
                .py_3()
                .cursor_pointer()
                .border_2()
                .border_color(if chosen { rgb(0xc8a050) } else { rgb(0x000000) })
                .text_color(if chosen { rgb(0xffe8a0) } else { rgb(0xa09070) })
                .on_mouse_move(cx.listener(move |t, _, _, cx| {
                    if std::mem::replace(&mut t.selected, i) != i {
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |t, _, window, cx| t.play(i, window, cx)))
        };
        let mut layer = div()
            .id("picker")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .bg(rgb(0x000000))
            .track_focus(&self.focus)
            .on_action(|_: &game_view::Quit, _, cx| cx.quit())
            .on_key_down(cx.listener(|t, ev: &KeyDownEvent, window, cx| t.key(ev.keystroke.key.as_str(), window, cx)));
        for (i, (game, picture)) in self.games.iter().enumerate() {
            let label = kind_name(game.kind);
            let mut item = entry(i, cx);
            if let Some((image, w, h)) = picture {
                item = item.child(img(image.clone()).w(px(*w)).h(px(*h)));
            }
            layer = layer.child(item.child(label));
        }
        if self.games.is_empty() {
            layer = layer.child(div().text_color(rgb(0xffe8a0)).child("找不到 Ultima VII 遊戲資料"));
        }
        if let Some(notice) = &self.notice {
            layer = layer.child(div().max_w(px(640.)).text_color(rgb(if self.notice_ok { 0x9ad88a } else { 0xe08070 })).child(notice.clone()));
        }
        let missing = self.missing();
        for (k, kind) in missing.iter().enumerate() {
            layer = layer.child(entry(self.games.len() + k, cx).child(format!("選擇{}的資料夾…", kind_name(*kind))));
        }
        let current = crate::paths::saved_translations_dir().map_or_else(|| "目前：放在程式旁的 translations/".to_string(), |d| format!("目前：{}", d.display()));
        layer = layer.child(entry(self.games.len() + missing.len(), cx).flex().flex_col().items_center().child("選擇譯文資料夾…").child(div().text_xs().child(current)));
        layer.child(entry(self.games.len() + missing.len() + 1, cx).child("離開")).into_any_element()
    }
}

/// 指定的目錄：命令列第一個參數，其次環境變數，最後是 Exult 的安裝位置。
pub fn requested_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::args().skip(1).find(|a| !a.starts_with('-')) {
        return Some(p.into());
    }
    std::env::var_os("REXULT_GAME_DIR").map(Into::into)
}
