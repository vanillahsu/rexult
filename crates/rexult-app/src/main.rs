//! rexult-translate：Ultima VII（DOS 版）對話／文字的繁體中文翻譯工具（遊戲本體是另一個程式 rexult-game）。
//!
//! 直接讀取原版 DOS 資料檔（USECODE、TEXT.FLX），左側列出所有文字、右側對照編輯譯文。
//! 輸入法（注音、倉頡等）由 gpui 的 Textarea 透過系統 IME 處理。

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{button::*, checkbox::Checkbox, h_flex, v_flex, ActiveTheme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
mod gfx;
mod map_view;
use rexult_ui::talk_view;

use rexult_data::game::GameDir;
use rexult_data::patch;
use rexult_data::translation::{self, check_control_codes, Entry, TranslationFile};
use std::ops::Range;
use std::path::PathBuf;

// 原版字型沒有漢字；視窗文字交給系統 CJK 字型（缺字時 gpui 會自動 fallback）。
#[cfg(target_os = "macos")]
const UI_FONT: &str = "PingFang TC";
#[cfg(target_os = "windows")]
const UI_FONT: &str = "Microsoft JhengHei UI";
#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
const UI_FONT: &str = "Noto Sans CJK TC";

const ROW_HEIGHT: f32 = 46.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Text,
    Gfx,
    Map,
    Talk,
}

actions!(rexult, [Save, Next, Prev]);

struct Viewer {
    title: SharedString,
    game: GameDir,
    path: PathBuf,
    file: TranslationFile,
    /// 目前符合篩選條件的條目（`file.entries` 的索引）。
    visible: Vec<usize>,
    selected: Option<usize>,
    search: Entity<InputState>,
    editor: Entity<TextareaState>,
    only_untranslated: bool,
    only_dialogue: bool,
    dirty: bool,
    backed_up: bool,
    confirm_quit: bool,
    status: SharedString,
    scroll: UniformListScrollHandle,
    gfx: Entity<gfx::GfxView>,
    map: Entity<map_view::MapView>,
    talk: Entity<talk_view::TalkView>,
    tab: Tab,
    _subs: Vec<Subscription>,
}

impl Viewer {
    fn new(title: String, game: GameDir, path: PathBuf, file: TranslationFile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜尋原文、譯文或 key（如 uc:0096）"));
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("在此輸入繁體中文譯文…"));
        let mut subs = vec![
            cx.subscribe(&search, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.refilter(cx);
                }
            }),
            cx.subscribe(&editor, |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    if let Some(i) = this.selected {
                        let text = state.read(cx).value().to_string();
                        if this.file.entries[i].target != text {
                            this.file.entries[i].target = text;
                            this.dirty = true;
                            cx.notify();
                        }
                    }
                }
            }),
        ];
        let gfx = cx.new(|cx| gfx::GfxView::new(&game, window, cx));
        let map = cx.new(|cx| map_view::MapView::new(&game, window, cx));
        let talk = cx.new(|cx| talk_view::TalkView::new(&game, window, cx));
        subs.push(cx.subscribe(&map, |this: &mut Self, _, ev: &map_view::OpenTalk, cx| {
            this.tab = Tab::Talk;
            this.refresh_talk_patch(cx);
            let n = ev.0;
            this.talk.update(cx, |t, cx| {
                t.start(n);
                cx.notify();
            });
            cx.notify();
        }));
        let mut v = Self {
            title: title.into(),
            game,
            path,
            file,
            visible: Vec::new(),
            selected: None,
            search,
            editor,
            only_untranslated: false,
            only_dialogue: true,
            dirty: false,
            backed_up: false,
            confirm_quit: false,
            status: "就緒".into(),
            scroll: UniformListScrollHandle::new(),
            gfx,
            map,
            talk,
            tab: match std::env::var("REXULT_TAB").as_deref() {
                Ok("gfx") => Tab::Gfx,
                Ok("map") => Tab::Map,
                Ok("talk") => Tab::Talk,
                _ => Tab::Text,
            },
            _subs: subs,
        };
        v.refilter(cx);
        if let Some(&first) = v.visible.first() {
            v.select(first, window, cx);
        }
        let e = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            e.update(cx, |this, cx| {
                if !this.dirty {
                    return true;
                }
                this.confirm_quit = true;
                cx.notify();
                false
            })
            .unwrap_or(true)
        });
        v
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let q = self.search.read(cx).value().to_lowercase();
        self.visible = self
            .file
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                (!self.only_untranslated || !e.is_translated())
                    && (!self.only_dialogue || is_dialogue_like(e))
                    && (q.is_empty() || e.key.contains(&q) || e.source.to_lowercase().contains(&q) || e.target.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        cx.notify();
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(index);
        let target = self.file.entries[index].target.clone();
        self.editor.update(cx, |ed, cx| ed.set_value(target, window, cx));
        if let Some(pos) = self.visible.iter().position(|&i| i == index) {
            self.scroll.scroll_to_item(pos, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible.is_empty() {
            return;
        }
        let Some(cur) = self.selected else { return };
        let pos = self.visible.iter().position(|&i| i == cur).unwrap_or(0) as isize;
        let next = (pos + delta).clamp(0, self.visible.len() as isize - 1);
        if let Some(&i) = self.visible.get(next as usize) {
            self.select(i, window, cx);
        }
    }

    /// 依目前譯文產生 usecode 補丁，交給對話分頁預覽（沒有任何譯文時不提供）。
    fn refresh_talk_patch(&mut self, cx: &mut Context<Self>) {
        let patch = if self.file.progress().0 == 0 {
            None
        } else {
            self.game.file("USECODE").ok().and_then(|p| std::fs::read(p).ok()).and_then(|orig| patch::build_usecode_patch(&orig, &self.file).ok()).map(|(bytes, _)| bytes)
        };
        self.talk.update(cx, |t, _| t.set_patch(patch));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.backed_up && self.path.exists() {
            let mut bak = self.path.as_os_str().to_os_string();
            bak.push(".bak");
            if let Err(e) = std::fs::copy(&self.path, PathBuf::from(bak)) {
                self.status = format!("備份失敗：{e}").into();
                cx.notify();
                return;
            }
            self.backed_up = true;
        }
        self.status = match self.file.save(&self.path) {
            Ok(()) => {
                self.dirty = false;
                format!("已儲存 → {}", self.path.display()).into()
            }
            Err(e) => format!("儲存失敗：{e}").into(),
        };
        cx.notify();
    }

    /// 匯出 Exult 補丁到「翻譯檔所在目錄/patch」；匯出前先存檔，確保補丁與檔案一致。
    fn export_patch(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
        if self.dirty {
            return; // 存檔失敗，狀態列已顯示原因
        }
        let out = self.path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new(".")).join("patch");
        self.status = match patch::write_patch_dir(&self.game, &self.file, &out) {
            Ok(sum) => {
                let r = &sum.report;
                let mut msg = format!("已匯出補丁：{} 個函式／{} 個字串、text.flx {} 筆 → {}", r.functions_patched, r.strings_replaced, sum.text_replaced, out.display());
                if !r.failed.is_empty() {
                    msg += &format!("（{} 個函式無法改寫、沿用原版）", r.failed.len());
                }
                msg.into()
            }
            Err(e) => format!("匯出失敗：{e}").into(),
        };
        cx.notify();
    }

    fn fill_by_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.file.fill_by_source();
        self.dirty |= n > 0;
        self.status = format!("相同原文自動套用譯文：{n} 筆").into();
        if let Some(i) = self.selected {
            let t = self.file.entries[i].target.clone();
            self.editor.update(cx, |ed, cx| ed.set_value(t, window, cx));
        }
        self.refilter(cx);
    }

    fn render_row(&self, pos: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let idx = self.visible[pos];
        let e = &self.file.entries[idx];
        let active = self.selected == Some(idx);
        let theme = cx.theme();
        let dot = if e.is_translated() { theme.success } else { theme.muted_foreground.opacity(0.35) };
        let one_line = |s: &str| SharedString::from(s.replace('\n', " "));
        h_flex()
            .id(("row", idx))
            .h(px(ROW_HEIGHT))
            .px_3()
            .gap_2()
            .items_center()
            .cursor_pointer()
            .when(active, |d| d.bg(theme.list_active))
            .hover(|d| d.bg(theme.accent))
            .on_click(cx.listener(move |this, _, window, cx| this.select(idx, window, cx)))
            .child(div().size(px(8.)).rounded_full().bg(dot).flex_none())
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_sm().truncate().child(one_line(&e.source)))
                    .child(div().text_xs().truncate().text_color(theme.muted_foreground).child(if e.is_translated() { one_line(&e.target) } else { SharedString::from(e.key.clone()) })),
            )
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let Some(idx) = self.selected else {
            return v_flex().flex_1().items_center().justify_center().child("沒有符合條件的項目").into_any_element();
        };
        let e = &self.file.entries[idx];
        let warnings = check_control_codes(&e.source, &e.target);

        // 同一個 usecode 函式的前後文（key 前綴相同者）。
        let prefix = e.key.rsplit_once(':').map(|(p, _)| p).unwrap_or(&e.key).to_string();
        let ctx_items: Vec<usize> = {
            let same = |i: usize| self.file.entries[i].key.strip_prefix(&prefix).is_some_and(|r| r.is_empty() || r.starts_with(':'));
            let (mut lo, mut hi) = (idx, idx);
            while lo > 0 && same(lo - 1) && idx - lo < 12 {
                lo -= 1;
            }
            while hi + 1 < self.file.entries.len() && same(hi + 1) && hi - idx < 12 {
                hi += 1;
            }
            (lo..=hi).collect()
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().font_weight(FontWeight::BOLD).child(e.key.clone()))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(format!("[{}]", e.roles.join(", ")))),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(theme.muted_foreground).child("原文（DOS 資料檔）"))
                    .child(div().p_2().rounded_md().border_1().border_color(theme.border).bg(theme.muted.opacity(0.4)).child(e.source.clone())),
            )
            .child(v_flex().gap_1().child(div().text_xs().text_color(theme.muted_foreground).child("繁體中文譯文")).child(Textarea::new(&self.editor).h(px(150.))))
            .children(warnings.into_iter().map(|w| div().text_sm().text_color(theme.danger).child(format!("⚠ {w}"))))
            .child(div().text_xs().text_color(theme.muted_foreground).child("控制碼：@ = 引號、* = 按鍵繼續、~ = 換段、% = 佔位。譯文須保留相同數量。"))
            .child(div().h_px().bg(theme.border))
            .child(div().text_xs().text_color(theme.muted_foreground).child("同一函式的前後文"))
            .child(v_flex().id("ctx").gap_1().overflow_y_scroll().flex_1().children(ctx_items.into_iter().map(|i| {
                let c = &self.file.entries[i];
                h_flex()
                    .id(("ctx", i))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == idx, |d| d.bg(theme.list_active))
                    .hover(|d| d.bg(theme.accent))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(i, window, cx)))
                    .child(div().w(px(46.)).flex_none().text_xs().text_color(theme.muted_foreground).child(c.key.rsplit(':').next().unwrap_or("").to_string()))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().text_sm().child(c.source.replace('\n', " ")))
                            .when(c.is_translated(), |d| d.child(div().text_sm().text_color(theme.primary).child(c.target.replace('\n', " ")))),
                    )
            })))
            .into_any_element()
    }
}

fn is_dialogue_like(e: &Entry) -> bool {
    e.key.starts_with("text:") || e.roles.iter().any(|r| r == "say" || r == "item_say" || r.starts_with("call_"))
}

impl Render for Viewer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (done, total) = self.file.progress();
        let theme = cx.theme();
        let (border, fg, muted_fg, bg) = (theme.border, theme.foreground, theme.muted_foreground, theme.background);
        let count = self.visible.len();

        v_flex()
            .relative()
            .size_full()
            .font_family(UI_FONT)
            .bg(bg)
            .text_color(fg)
            .key_context("Viewer")
            .on_action(cx.listener(|this, _: &Save, _, cx| this.save(cx)))
            .on_action(cx.listener(|this, _: &Next, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &Prev, window, cx| this.step(-1, window, cx)))
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(border)
                    .child(div().font_weight(FontWeight::BOLD).child(self.title.clone()))
                    .children([(Tab::Text, "翻譯"), (Tab::Gfx, "圖形與字型"), (Tab::Map, "地圖"), (Tab::Talk, "對話")].map(|(t, label)| {
                        Button::new(("tab", t as usize)).label(label).when(self.tab == t, |b| b.primary()).on_click(cx.listener(move |this, _, _, cx| {
                            this.tab = t;
                            if t == Tab::Talk {
                                this.refresh_talk_patch(cx);
                            }
                            cx.notify();
                        }))
                    }))
                    .child(div().text_sm().text_color(muted_fg).child(format!("已翻譯 {done} / {total}（{:.1}%）", if total == 0 { 0.0 } else { done as f32 * 100.0 / total as f32 })))
                    .child(div().flex_1())
                    .child(div().text_sm().text_color(muted_fg).child(self.status.clone()))
                    .child(Button::new("fill").label("相同原文套用").on_click(cx.listener(|this, _, window, cx| this.fill_by_source(window, cx))))
                    .child(Button::new("prev").label("上一筆").on_click(cx.listener(|this, _, w, cx| this.step(-1, w, cx))))
                    .child(Button::new("next").label("下一筆").on_click(cx.listener(|this, _, w, cx| this.step(1, w, cx))))
                    .child(Button::new("export").label("匯出補丁").on_click(cx.listener(|this, _, _, cx| this.export_patch(cx))))
                    .child(Button::new("save").primary().label(if self.dirty { "儲存 ●" } else { "儲存" }).on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
            )
            .child(if self.tab == Tab::Gfx {
                div().flex_1().min_h_0().child(self.gfx.clone()).into_any_element()
            } else if self.tab == Tab::Map {
                div().flex_1().min_h_0().child(self.map.clone()).into_any_element()
            } else if self.tab == Tab::Talk {
                div().flex_1().min_h_0().child(self.talk.clone()).into_any_element()
            } else {
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .w(px(420.))
                            .flex_none()
                            .h_full()
                            .border_r_1()
                            .border_color(border)
                            .child(
                                v_flex()
                                    .p_3()
                                    .gap_2()
                                    .child(Input::new(&self.search))
                                    .child(
                                        h_flex()
                                            .gap_4()
                                            .child(Checkbox::new("only-dialogue").label("僅對話文字").checked(self.only_dialogue).on_click(cx.listener(|this, v: &bool, _, cx| {
                                                this.only_dialogue = *v;
                                                this.refilter(cx);
                                            })))
                                            .child(Checkbox::new("only-todo").label("僅未翻譯").checked(self.only_untranslated).on_click(cx.listener(|this, v: &bool, _, cx| {
                                                this.only_untranslated = *v;
                                                this.refilter(cx);
                                            }))),
                                    )
                                    .child(div().text_xs().text_color(muted_fg).child(format!("符合 {count} 筆"))),
                            )
                            .child(
                                uniform_list("entries", count, cx.processor(|this, range: Range<usize>, _, cx| range.map(|pos| this.render_row(pos, cx)).collect::<Vec<_>>()))
                                    .track_scroll(&self.scroll)
                                    .flex_1(),
                            ),
                    )
                    .child(self.render_detail(cx))
                    .into_any_element()
            })
            .when(self.confirm_quit, |d| {
                d.child(
                    div().occlude().absolute().top_0().bottom_0().left_0().right_0().flex().items_center().justify_center().bg(gpui_kit::rgba(0x00000088)).child(
                        v_flex()
                            .p_5()
                            .gap_3()
                            .rounded_md()
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(border)
                            .child(div().font_weight(FontWeight::BOLD).child("尚有未儲存的變更"))
                            .child(div().text_sm().text_color(muted_fg).child("確定要放棄變更並關閉視窗嗎？"))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .justify_end()
                                    .child(Button::new("cancel-quit").label("取消").on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_quit = false;
                                        cx.notify();
                                    })))
                                    .child(Button::new("save-and-quit").label("儲存並離開").primary().on_click(cx.listener(|this, _, _, cx| {
                                        this.save(cx);
                                        if !this.dirty {
                                            cx.quit();
                                        }
                                    })))
                                    .child(Button::new("discard-quit").label("放棄並離開").on_click(cx.listener(|_, _, _, cx| cx.quit()))),
                            ),
                    ),
                )
            })
    }
}

fn locate_game_dir() -> Option<PathBuf> {
    let mut it = std::env::args().skip(1).filter(|a| !a.starts_with('-'));
    if let Some(p) = it.next() {
        return Some(p.into());
    }
    if let Ok(p) = std::env::var("REXULT_GAME_DIR") {
        return Some(p.into());
    }
    ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"].iter().map(PathBuf::from).find(|p| p.exists())
}

fn load(game_dir: PathBuf, tr_path: Option<PathBuf>) -> Result<(GameDir, PathBuf, TranslationFile), Box<dyn std::error::Error>> {
    let game = GameDir::detect(&game_dir, None)?;
    let mut fresh = TranslationFile::new(game.kind, translation::extract(&game)?);
    let path = tr_path.unwrap_or_else(|| PathBuf::from(format!("translations/{}.zh-TW.json", game.kind.code())));
    if path.exists() {
        let old = TranslationFile::load(&path)?;
        if old.game != fresh.game {
            return Err(format!("翻譯檔遊戲（{}）與指定遊戲目錄（{}）不符，已拒絕載入", old.game.code(), fresh.game.code()).into());
        }
        let (kept, dropped) = fresh.merge_from(&old);
        if !dropped.is_empty() {
            let drop_set: std::collections::HashSet<&str> = dropped.iter().map(String::as_str).collect();
            let dropped_entries: Vec<_> = old.entries.iter().filter(|e| drop_set.contains(e.key.as_str())).cloned().collect();
            let mut dropped_path = path.as_os_str().to_os_string();
            dropped_path.push(".dropped.json");
            let dropped_path = PathBuf::from(dropped_path);
            let mut dropped_file = TranslationFile::new(old.game, dropped_entries);
            if dropped_path.exists() {
                let prev = TranslationFile::load(&dropped_path)?;
                let existing: std::collections::HashSet<(String, String, String)> = dropped_file.entries.iter().map(|e| (e.key.clone(), e.source.clone(), e.target.clone())).collect();
                for pe in prev.entries {
                    if !existing.contains(&(pe.key.clone(), pe.source.clone(), pe.target.clone())) {
                        dropped_file.entries.push(pe);
                    }
                }
            }
            dropped_file.save(&dropped_path)?;
            eprintln!("載入既有譯文 {kept} 筆；{} 筆因原文變動或缺失而捨棄（已另存 {}）", dropped.len(), dropped_path.display());
        } else {
            eprintln!("載入既有譯文 {kept} 筆；0 筆捨棄");
        }
    }
    Ok((game, path, fresh))
}

fn main() {
    let mut args = std::env::args().skip(1).filter(|a| !a.starts_with('-'));
    let _ = args.next();
    let tr_path = args.next().map(PathBuf::from);
    let Some(dir) = locate_game_dir() else {
        eprintln!("用法：rexult-translate <遊戲目錄> [翻譯檔.json]\n（或設定環境變數 REXULT_GAME_DIR）");
        std::process::exit(2);
    };
    let (game, path, file) = match load(dir, tr_path) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("錯誤：{e}");
            std::process::exit(1);
        }
    };

    let title = game.kind.title().to_string();
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("cmd-s", Save, None), KeyBinding::new("ctrl-s", Save, None), KeyBinding::new("cmd-]", Next, None), KeyBinding::new("cmd-[", Prev, None)]);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some(format!("rexult — {title}").into()), ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1240.), px(780.)), cx))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Viewer::new(title, game, path, file, window, cx))).map(|(handle, _)| handle).ok();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::is_dialogue_like;
    use rexult_data::translation::Entry;

    fn entry(key: &str, roles: &[&str]) -> Entry {
        Entry { key: key.into(), source: String::new(), target: String::new(), roles: roles.iter().map(|s| (*s).into()).collect() }
    }

    #[test]
    fn is_dialogue_like_matches_text_and_speech_roles() {
        assert!(is_dialogue_like(&entry("text:0123", &[])));
        assert!(is_dialogue_like(&entry("uc:0400:0", &["say"])));
        assert!(is_dialogue_like(&entry("uc:0400:1", &["item_say"])));
        assert!(is_dialogue_like(&entry("uc:0400:2", &["call_0x01"])));
        assert!(!is_dialogue_like(&entry("uc:0400:3", &["data"])));
    }
}
