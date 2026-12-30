//! 設定與操作說明覆蓋層（羊皮紙面板）。
//! 集中管理顯示偏好切換（Exult 調色盤、像素放大模式、HD-2D 模式與移軸景深）、音量控制與分組快捷鍵說明。

use super::*;

fn toggle_label(name: &str, on: bool) -> String {
    format!("{name}：{}", if on { "開" } else { "關" })
}

fn section_card(title: &'static str, rows: &[(&'static str, &'static str)]) -> Div {
    let mut card =
        v_flex().flex_1().gap_1().p_2().rounded_sm().border_1().border_color(rgb(0xb8a67e)).child(div().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(theme::PARCHMENT_BORDER)).child(title));
    for &(key, desc) in rows {
        card = card.child(
            h_flex()
                .gap_2()
                .items_start()
                .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(theme::PARCHMENT_INK)).child(key))
                .child(div().text_xs().text_color(rgb(0x4a3519)).flex_1().child(desc)),
        );
    }
    card
}

impl GameView {
    pub(super) fn help_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.show_help {
            return None;
        }
        let (mv, sv, vv) = self.music.volumes();
        let track_label = match (self.music.current, self.music.status.is_empty()) {
            (Some(c), _) => format!("曲 {c}"),
            (None, true) => "無曲".to_string(),
            (None, false) => self.music.status.clone(),
        };
        let vol_row = |label: &'static str, idx: usize, val: f32, cx: &mut Context<Self>| {
            let pct = (val * 100.0).round() as u32;
            h_flex()
                .gap_1()
                .items_center()
                .child(div().text_xs().w(px(34.0)).text_color(rgb(theme::PARCHMENT_MUTED)).child(label))
                .child(theme::parchment_btn(("vol-dec", idx), "−").on_click(cx.listener(move |t, _, _, cx| {
                    let (mut m, mut s, mut v) = t.music.volumes();
                    let target = match idx {
                        0 => &mut m,
                        1 => &mut s,
                        _ => &mut v,
                    };
                    *target = ((*target * 10.0).round() - 1.0).clamp(0.0, 10.0) / 10.0;
                    t.music.set_volumes(m, s, v);
                    t.save_prefs();
                    cx.notify();
                })))
                .child(div().text_xs().w(px(38.0)).text_center().child(format!("{pct}%")))
                .child(theme::parchment_btn(("vol-inc", idx), "+").on_click(cx.listener(move |t, _, _, cx| {
                    let (mut m, mut s, mut v) = t.music.volumes();
                    let target = match idx {
                        0 => &mut m,
                        1 => &mut s,
                        _ => &mut v,
                    };
                    *target = ((*target * 10.0).round() + 1.0).clamp(0.0, 10.0) / 10.0;
                    t.music.set_volumes(m, s, v);
                    t.save_prefs();
                    cx.notify();
                })))
        };

        let display_row = h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(theme::parchment_btn("save", "快速存檔 (F5)").on_click(cx.listener(|t, _, _, cx| t.save_game(cx))))
            .child(theme::parchment_btn("load", "快速讀檔 (F9)").on_click(cx.listener(|t, _, _, cx| t.load_game(cx))))
            .child(theme::parchment_btn("pal-toggle", toggle_label("Exult 調色盤", self.exult_palette)).on_click(cx.listener(|t, _, _, cx| {
                t.exult_palette = !t.exult_palette;
                t.status = if t.exult_palette { "日夜調色盤：Exult" } else { "日夜調色盤：簡化色調" }.into();
                t.save_prefs();
                t.dirty = true;
                cx.notify();
            })))
            .child(theme::parchment_btn("scale-toggle", format!("放大模式：{}", rexult_ui::scale::mode().name())).on_click(cx.listener(|t, _, _, cx| t.cycle_scaling(cx))))
            .child(theme::parchment_btn("hd2d-toggle", format!("HD-2D：{}", hd2d::Hd2dMode::label(self.hd2d))).on_click(cx.listener(|t, _, _, cx| {
                t.hd2d = (t.hd2d + 1) % 3;
                t.status = format!("HD-2D 氛圍模式：{}", hd2d::Hd2dMode::label(t.hd2d)).into();
                t.save_prefs();
                t.dirty = true;
                cx.notify();
            })))
            .child(theme::parchment_btn("hd2d-dof-toggle", toggle_label("HD-2D 移軸景深", self.hd2d_dof)).on_click(cx.listener(|t, _, _, cx| {
                t.hd2d_dof = !t.hd2d_dof;
                t.status = if t.hd2d_dof { "HD-2D 移軸景深：開" } else { "HD-2D 移軸景深：關" }.into();
                t.save_prefs();
                t.dirty = true;
                cx.notify();
            })));

        let audio_row = h_flex()
            .flex_wrap()
            .gap_3()
            .items_center()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(theme::parchment_btn("music-prev", "◀").on_click(cx.listener(|t, _, _, cx| {
                        t.music.step(-1);
                        cx.notify();
                    })))
                    .child(div().text_xs().min_w(px(40.0)).text_center().child(track_label))
                    .child(theme::parchment_btn("music-next", "▶").on_click(cx.listener(|t, _, _, cx| {
                        t.music.step(1);
                        cx.notify();
                    })))
                    .child(theme::parchment_btn("music", toggle_label("音樂", !self.music.muted)).on_click(cx.listener(|t, _, _, cx| {
                        let m = !t.music.muted;
                        t.music.set_muted(m);
                        t.save_prefs();
                        cx.notify();
                    }))),
            )
            .child(h_flex().gap_3().child(vol_row("配樂", 0, mv, cx)).child(vol_row("音效", 1, sv, cx)).child(vol_row("語音", 2, vv, cx)));

        let move_rows = [("左鍵", "點空地走過去；按住朝游標移動"), ("右鍵", "按住朝滑鼠方向走；雙擊走到該處"), ("方向鍵", "移動（按住 Shift 慢走）"), ("Alt+方向鍵", "捲動鏡頭；Home 回到聖者")];
        let interact_rows = [("左鍵點人", "查看名字；雙擊與對方對話"), ("雙擊物品", "撿起、開箱或使用"), ("空白鍵", "與附近的人對話（戰鬥中暫停）"), ("C / T / K", "戰鬥模式 / 點選目標 / 用鑰匙")];
        let ui_rows = [
            ("I / 1–8", "聖者與隊友的物品欄"),
            ("B / Z / R / L", "法術書 / 狀態 / 頭像列 / 戰鬥數值"),
            ("N / M / Tab", "筆記本 / 地圖 / 顯示或隱藏工具列"),
            ("道具", "F 食物 G 算盤 W 錶 X 六分儀 P 開鎖器 O 月亮之球 J 下顎骨"),
        ];
        let adv_rows = [
            ("S / F5 / F9", "存檔欄位 / 快速存檔 / 快速讀檔（Ctrl-S / R）"),
            ("V / Shift-V", "切換像素放大模式 / 音樂與語音開關"),
            ("Cmd-Ctrl-F", "切換全螢幕（或 Alt-Enter）"),
            ("Ctrl-Alt-L / D", "Exult 調色盤 / 切換 HD-2D 模式"),
            ("Ctrl-H / F2", "作弊選單；Alt-G/H/I 無敵、搬物、夜視"),
            ("F3 / Shift-F3", "傳送地圖 / 輸出小地圖 PNG"),
        ];

        Some(
            div()
                .id("help-overlay")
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
                        t.show_help = false;
                        cx.notify();
                    }),
                )
                .child(
                    v_flex()
                        .id("help-panel")
                        .w(px(680.0))
                        .max_h(px(580.0))
                        .overflow_y_scroll()
                        .p_5()
                        .gap_3()
                        .bg(rgb(theme::PARCHMENT_BG))
                        .border_2()
                        .border_color(rgb(theme::PARCHMENT_BORDER))
                        .rounded_sm()
                        .text_color(rgb(theme::PARCHMENT_INK))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_lg().font_weight(FontWeight::BOLD).child("設定與操作說明"))
                                .child(div().text_xs().text_color(rgb(theme::PARCHMENT_MUTED)).child("按 H 或 Esc 關閉")),
                        )
                        .child(display_row)
                        .child(audio_row)
                        .child(div().h(px(1.0)).bg(rgb(theme::PARCHMENT_BORDER)).opacity(0.35))
                        .child(h_flex().gap_2().items_stretch().child(section_card("移動", &move_rows)).child(section_card("互動", &interact_rows)))
                        .child(h_flex().gap_2().items_stretch().child(section_card("介面", &ui_rows)).child(section_card("進階與快捷鍵", &adv_rows)))
                        .child(h_flex().pt_1().justify_end().child(theme::parchment_btn("help-close", "關閉（H）").on_click(cx.listener(|t, _, _, cx| {
                            t.show_help = false;
                            cx.notify();
                        })))),
                )
                .into_any_element(),
        )
    }
}
