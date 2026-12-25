//! 筆記本（Exult `Notebook_gump`）：劇情把某些全域旗標設起來時自動記一則筆記，N 鍵翻閱。
//! 旗標對應的文字是 Exult 的 `autonotes.txt`；我們不隨程式提供，放在譯文資料夾的 `<bg|si>.autonotes.txt`。

use super::*;

/// 一頁放幾則筆記。
const PER_PAGE: usize = 5;

impl GameView {
    /// 旗標對應的筆記文字（`autonotes.txt` 解析後的）。
    pub fn set_autonotes(&mut self, notes: std::collections::HashMap<u16, String>) {
        self.autonotes = notes;
    }

    /// 取走 usecode 這陣子設起來的旗標，有對應文字的記成筆記。
    pub(super) fn record_flags(&mut self, cx: &mut Context<Self>) {
        let flags = self.talk.update(cx, |t, _| t.take_flags_set());
        if flags.is_empty() || self.autonotes.is_empty() {
            return;
        }
        let at = self.avatar().unwrap_or_default();
        let now = self.day.saturating_mul(1440).saturating_add(self.clock);
        for f in flags {
            let Ok(f) = u16::try_from(f) else { continue };
            if let Some(text) = self.autonotes.get(&f) {
                if self.notebook.add_flag(f, text, now, at) {
                    self.notes_new = true;
                }
            }
        }
    }

    pub(super) fn toggle_notes(&mut self, cx: &mut Context<Self>) {
        self.show_notes = !self.show_notes;
        if self.show_notes {
            // 開啟時翻到最新的一頁。
            self.notes_page = self.notebook.notes.len().saturating_sub(1) / PER_PAGE;
            self.notes_new = false;
        }
        cx.notify();
    }

    pub(super) fn notes_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.show_notes {
            return None;
        }
        let total = self.notebook.notes.len();
        let pages = total.div_ceil(PER_PAGE).max(1);
        let page = self.notes_page.min(pages - 1);
        let ink = rgb(theme::PARCHMENT_INK);
        let mut list = v_flex().gap_2().w(px(460.0));
        if total == 0 {
            let hint = if self.autonotes.is_empty() { "還沒有筆記。（譯文資料夾裡沒有 autonotes 檔，所以不會自動記。）" } else { "還沒有筆記。" };
            list = list.child(div().text_sm().child(hint));
        }
        for (i, n) in self.notebook.notes.iter().enumerate().skip(page * PER_PAGE).take(PER_PAGE) {
            let at = n.at;
            list = list.child(
                v_flex()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().flex_1().text_xs().text_color(rgb(theme::PARCHMENT_MUTED)).child(format!("第 {} 天 {:02}:{:02}　位置 {}, {}", n.day, n.hour, n.minute, n.at.0, n.at.1)))
                            .child(theme::parchment_btn(("note-map", i), "查看位置").on_click(cx.listener(move |t, _, _, cx| {
                                t.show_notes = false;
                                t.map_view_pin = Some(at);
                                cx.notify();
                            })))
                            .child(theme::parchment_btn(("note-del", i), "刪").on_click(cx.listener(move |t, _, _, cx| {
                                t.notebook.remove(i);
                                let pages = t.notebook.notes.len().div_ceil(PER_PAGE).max(1);
                                t.notes_page = t.notes_page.min(pages - 1);
                                cx.notify();
                            }))),
                    )
                    .child(div().text_sm().child(n.text.clone())),
            );
        }
        Some(
            div()
                .id("notes-overlay")
                .occlude()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(theme::BACKDROP))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|t, _, _, cx| {
                        t.show_notes = false;
                        cx.notify();
                    }),
                )
                .child(
                    v_flex()
                        .gap_3()
                        .p_5()
                        .bg(rgb(theme::PARCHMENT_BG))
                        .border_2()
                        .border_color(rgb(theme::PARCHMENT_BORDER))
                        .rounded_sm()
                        .text_color(ink)
                        .child(div().text_lg().font_weight(FontWeight::BOLD).child(format!("筆記本（{}／{}）", page + 1, pages)))
                        .child(list)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(theme::parchment_btn("notes-prev", "上一頁").on_click(cx.listener(|t, _, _, cx| {
                                    t.notes_page = t.notes_page.saturating_sub(1);
                                    cx.notify();
                                })))
                                .child(theme::parchment_btn("notes-next", "下一頁").on_click(cx.listener(move |t, _, _, cx| {
                                    t.notes_page = (t.notes_page + 1).min(pages - 1);
                                    cx.notify();
                                })))
                                .child(theme::parchment_btn("notes-close", "關閉（N）").on_click(cx.listener(|t, _, _, cx| {
                                    t.show_notes = false;
                                    cx.notify();
                                }))),
                        ),
                )
                .into_any_element(),
        )
    }
}
