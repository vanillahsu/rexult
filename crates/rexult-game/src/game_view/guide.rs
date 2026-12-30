//! 外部攻略／任務提示覆蓋層（讀取譯文資料夾的 `<bg|si>.guide.json`）。
//! 依 usecode 全域旗標自動顯示目前進行中、已完成與未解鎖的步驟，支援分級防暴雷提示。

use super::*;
use rexult_data::guide::{Guide, StepStatus};

impl GameView {
    pub fn set_guide(&mut self, guide: Guide) {
        self.guide = guide;
    }

    pub(super) fn toggle_guide(&mut self, cx: &mut Context<Self>) {
        self.show_guide = !self.show_guide;
        cx.notify();
    }

    pub(super) fn guide_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.show_guide {
            return None;
        }
        let ink = rgb(theme::PARCHMENT_INK);
        let talk = self.talk.read(cx);
        let mut list = v_flex().id("guide-list").gap_2().w(px(500.0)).max_h(px(460.0)).overflow_y_scroll();
        let mut heading_extra = String::new();
        if self.guide.is_empty() {
            let file_name = if self.is_si { "si.guide.json" } else { "bg.guide.json" };
            let saved = crate::paths::saved_translations_dir();
            let target_dir = saved.clone().unwrap_or_else(|| crate::paths::data_dir().join("translations"));
            let target_path = target_dir.join(file_name);
            let mut empty = v_flex()
                .gap_2()
                .p_3()
                .rounded_sm()
                .border_1()
                .border_color(rgb(0xb8a67e))
                .child(div().text_sm().font_weight(FontWeight::BOLD).child("尚未載入攻略"))
                .child(div().text_xs().child(format!("請將 {file_name} 放入以下譯文資料夾後重新開啟遊戲：")))
                .child(div().px_2().py_1().rounded_xs().bg(rgb(0xd8c48d)).border_1().border_color(rgb(theme::PARCHMENT_BORDER)).text_xs().text_color(ink).child(target_path.display().to_string()));
            if saved.is_none() {
                empty = empty.child(div().text_xs().text_color(rgb(theme::PARCHMENT_MUTED)).child("也可在啟動器中選擇包含 <bg|si>.guide.json 的譯文資料夾。"));
            }
            list = list.child(empty);
        } else {
            let mut active_rows = Vec::new();
            let mut done_rows = Vec::new();
            let mut locked_count = 0usize;
            for (idx, step) in self.guide.steps.iter().enumerate() {
                let status = step.status(|f| talk.global_flag(usize::from(f)));
                if status == StepStatus::Locked {
                    locked_count += 1;
                    continue;
                }
                let badge = if status == StepStatus::Done { "✓" } else { "▶" };
                let title_color = if status == StepStatus::Done { rgb(0x6e6252) } else { ink };
                let mut row = v_flex().gap_1().p_2().rounded_sm().border_1().border_color(if status == StepStatus::Active { rgb(0x8b5a2b) } else { rgb(0xb8a67e) });
                let loc = step.location.map_or_else(String::new, |(x, y)| format!("（{x}, {y}）"));
                let mut header = h_flex().gap_2().items_center().child(div().text_sm().font_weight(FontWeight::BOLD).text_color(title_color).child(format!("{badge} {}{loc}", step.title)));
                if let Some((x, y)) = step.location {
                    header = header.child(theme::parchment_btn(("guide-map", idx), "查看位置").on_click(cx.listener(move |t, _, _, cx| {
                        t.status = format!("攻略目標座標：({x}, {y})").into();
                        t.show_guide = false;
                        t.map_view_pin = Some((x, y));
                        cx.notify();
                    })));
                }
                row = row.child(header);
                if status == StepStatus::Active && !step.hints.is_empty() {
                    let shown = self.guide_hints.get(&idx).copied().unwrap_or(1).min(step.hints.len());
                    for hint in step.hints.iter().take(shown) {
                        row = row.child(div().text_xs().text_color(rgb(0x4a3519)).child(format!("• {hint}")));
                    }
                    if shown < step.hints.len() {
                        row = row.child(h_flex().child(theme::parchment_btn(("guide-hint", idx), format!("再提示一點（{shown}/{}）", step.hints.len())).on_click(cx.listener(move |t, _, _, cx| {
                            let next = shown + 1;
                            t.guide_hints.insert(idx, next);
                            cx.notify();
                        }))));
                    }
                }
                if status == StepStatus::Active {
                    active_rows.push(row);
                } else {
                    done_rows.push(row);
                }
            }
            heading_extra = format!("（{} / {} 已完成，{} 進行中）", done_rows.len(), self.guide.steps.len(), active_rows.len());
            for row in active_rows {
                list = list.child(row);
            }
            if !done_rows.is_empty() && self.show_guide_done {
                list = list.child(div().pt_1().text_xs().text_color(rgb(theme::PARCHMENT_MUTED)).child("已完成"));
                for row in done_rows {
                    list = list.child(row);
                }
            }
            if locked_count > 0 {
                list = list.child(div().text_xs().text_color(rgb(theme::PARCHMENT_MUTED)).child(format!("（尚有 {locked_count} 個未解鎖步驟已折疊隱藏）")));
            }
        }
        let heading = if self.guide.title.is_empty() { format!("攻略與任務提示{heading_extra}") } else { format!("攻略：{}{heading_extra}", self.guide.title) };
        Some(
            div()
                .id("guide-overlay")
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
                        t.show_guide = false;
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
                        .child(div().text_lg().font_weight(FontWeight::BOLD).child(heading))
                        .child(list)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(theme::parchment_btn("guide-done-toggle", if self.show_guide_done { "隱藏已完成" } else { "顯示已完成" }).on_click(cx.listener(|t, _, _, cx| {
                                    t.show_guide_done = !t.show_guide_done;
                                    cx.notify();
                                })))
                                .child(theme::parchment_btn("guide-close", "關閉").on_click(cx.listener(|t, _, _, cx| {
                                    t.show_guide = false;
                                    cx.notify();
                                }))),
                        ),
                )
                .into_any_element(),
        )
    }
}
