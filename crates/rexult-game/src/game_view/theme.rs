//! Ultima VII 古典介面色票與共用按鈕元件（深胡桃木／皮革 HUD ＋ 羊皮紙卷軸面板）。

use gpui_kit::*;

/// 遊戲畫布外框底色（黑曜石深木）。
pub(super) const BG_WORLD: u32 = 0x120e0a;
/// 頂部 HUD 條：深皮革／木紋底色、古銅邊框、文字。
pub(super) const HUD_BG: u32 = 0x221810;
pub(super) const HUD_BORDER: u32 = 0x5c4324;
pub(super) const HUD_TEXT: u32 = 0xe8cc8c;
pub(super) const HUD_MUTED: u32 = 0xa89168;
pub(super) const HUD_BTN_BG: u32 = 0x2f2116;
pub(super) const HUD_BTN_HOVER: u32 = 0x43301f;
pub(super) const HUD_BTN_ACTIVE: u32 = 0x6b281c;
pub(super) const HUD_BTN_ACTIVE_BORDER: u32 = 0xc96a4a;

/// 羊皮紙面板色票。
pub(super) const PARCHMENT_BG: u32 = 0xe8dab0;
pub(super) const PARCHMENT_BORDER: u32 = 0x6b4a1c;
pub(super) const PARCHMENT_INK: u32 = 0x2b1a0a;
pub(super) const PARCHMENT_MUTED: u32 = 0x7a5a2c;
pub(super) const PARCHMENT_BTN_BG: u32 = 0xd8c48d;
pub(super) const PARCHMENT_BTN_HOVER: u32 = 0xcab06e;

/// 覆蓋層暗幕。
pub(super) const BACKDROP: u32 = 0x00000099;

/// 深皮革／古銅風格的 HUD 按鈕。
pub(super) fn wood_btn(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    let (bg, border, hover) = if active { (HUD_BTN_ACTIVE, HUD_BTN_ACTIVE_BORDER, 0x823224) } else { (HUD_BTN_BG, HUD_BORDER, HUD_BTN_HOVER) };
    div().id(id).px_2().py_1().rounded_xs().bg(rgb(bg)).border_1().border_color(rgb(border)).text_xs().text_color(rgb(HUD_TEXT)).cursor_pointer().hover(move |s| s.bg(rgb(hover))).child(label.into())
}

/// 羊皮紙風格的面板內按鈕。
pub(super) fn parchment_btn(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_xs()
        .bg(rgb(PARCHMENT_BTN_BG))
        .border_1()
        .border_color(rgb(PARCHMENT_BORDER))
        .text_xs()
        .text_color(rgb(PARCHMENT_INK))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(PARCHMENT_BTN_HOVER)))
        .child(label.into())
}
