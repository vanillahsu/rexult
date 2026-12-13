//! `input_numeric_value` 的拉桿（原版 gump；版面照 Exult 的 `Slider_gump`／`Slider_widget`）。

use super::*;

const SLIDER: u16 = 14;
const DIAMOND: u16 = 15;
const RIGHT: u16 = 16;
const LEFT: u16 = 17;
const CHECK: u16 = 2;
/// 以下是原版像素，相對於 gump 的熱點。
const WIDGET: (f32, f32) = (24.0, 6.0);
const TRACK: f32 = 64.0;
const CHECK_AT: (f32, f32) = (22.0, 18.0);
/// 數字靠右對齊到這裡。
const VALUE_AT: (f32, f32) = (128.0, 7.0);

/// 滑鼠在軌道上的位置（相對軌道起點，原版像素）→ 對齊到每格的數值。
fn value_at(x: f32, length: f32, min: i64, max: i64, step: i64) -> i64 {
    if length <= 0.0 || max <= min {
        return min;
    }
    let raw = (x / length).clamp(0.0, 1.0) * (max - min) as f32;
    let step = step.max(1);
    (min + (raw / step as f32).round() as i64 * step).min(max)
}

impl GameView {
    pub(super) fn slider_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        // 拆分堆疊物品和 usecode 要數字用同一個拉桿。
        let split = self.split.as_ref().map(|s| (rexult_data::vm::NumberAsk { min: 0, max: s.max, step: 1, default: s.max }, s.value));
        let (ask, value) = split.or_else(|| self.talk.read(cx).number())?;
        let k = self.scale as f32;
        let art = &mut self.gump_art;
        let (base, bw, bh, bxl, bya) = art.get(true, SLIDER, 0)?;
        let (left, lw, lh, lxl, lya) = art.get(true, LEFT, 0)?;
        let (right, rw, rh, rxl, rya) = art.get(true, RIGHT, 0)?;
        let (diamond, dw, dh, dxl, dya) = art.get(true, DIAMOND, 0)?;
        let (check, cw, ch, cxl, cya) = art.get(true, CHECK, 0)?;
        // gump 放在畫面中央；`origin` 是它的熱點。
        let origin = ((self.view_w - bw) / 2.0 + bxl, (self.view_h - bh) / 2.0 + bya);
        // Exult 的 `Slider_widget`：左右箭頭與鑽石的位置由各自的外框推出來（一律原版像素再乘倍率）。
        let (lxl_px, lxr, lheight) = (lxl / k, (lw - lxl) / k - 1.0, lh / k);
        let (dxl_px, dwidth, dheight, dybelow) = (dxl / k, dw / k, dh / k, (dh - dya) / k - 1.0);
        let left_x = lxl_px;
        let x_min = left_x + lxr + dxl_px + 1.0;
        let length = TRACK - dwidth;
        let right_x = left_x + lxr + TRACK + rxl / k + 1.0;
        let button_y = lheight - 1.0;
        let diamond_y = button_y + (lh - lya) / k - 1.0 - dybelow - ((lheight - dheight) / 2.0).floor();
        let diamond_x = x_min + if ask.max > ask.min { ((value - ask.min) as f32 * length / (ask.max - ask.min) as f32).floor() } else { 0.0 };
        let at = |x: f32, y: f32, xl: f32, ya: f32| (origin.0 + (WIDGET.0 + x) * k - xl, origin.1 + (WIDGET.1 + y) * k - ya);
        let piece = |(x, y): (f32, f32), w: f32, h: f32, im| div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h)));

        // 軌道：按住拖曳或點一下，鑽石跳到游標處。
        let track_at = at(x_min - dxl_px, button_y - lya / k, 0.0, 0.0);
        let track_w = TRACK * k;
        let left_edge = self.view_bounds().origin.x + px(track_at.0 + dxl);
        let pick = move |t: &mut Self, x: Pixels, cx: &mut Context<Self>| {
            let v = value_at(f32::from(x - left_edge) / k, length, ask.min, ask.max, ask.step);
            match &mut t.split {
                Some(s) => s.value = ask.clamp(v),
                None => t.talk.update(cx, |talk, cx| {
                    talk.set_number(v);
                    cx.notify();
                }),
            }
            cx.notify();
        };
        let step = |key: &'static str| {
            cx.listener(move |t, _: &gpui::ClickEvent, _, cx| {
                match &mut t.split {
                    Some(s) => s.value = ask.clamp(s.value + if key == "left" { -1 } else { 1 }),
                    None => {
                        t.talk.update(cx, |talk, cx| talk.key(key, cx));
                    }
                }
                cx.notify();
            })
        };
        let (check_x, check_y) = (origin.0 + CHECK_AT.0 * k - cxl, origin.1 + CHECK_AT.1 * k - cya);
        Some(
            div()
                .id("slider")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .child(piece((origin.0 - bxl, origin.1 - bya), bw, bh, base))
                .child(
                    div()
                        .id("slider-track")
                        .absolute()
                        .left(px(track_at.0))
                        .top(px(track_at.1))
                        .w(px(track_w))
                        .h(px(lh))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, cx.listener(move |t, ev: &MouseDownEvent, _, cx| pick(t, ev.position.x, cx)))
                        .on_mouse_move(cx.listener(move |t, ev: &gpui::MouseMoveEvent, _, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                pick(t, ev.position.x, cx);
                            }
                        })),
                )
                .child(piece(at(diamond_x, diamond_y, dxl, dya), dw, dh, diamond))
                .child(piece(at(left_x, button_y, lxl, lya), lw, lh, left).id("slider-less").cursor_pointer().on_click(step("left")))
                .child(piece(at(right_x, button_y, rxl, rya), rw, rh, right).id("slider-more").cursor_pointer().on_click(step("right")))
                .child(piece((check_x, check_y), cw, ch, check).id("slider-ok").cursor_pointer().on_click(cx.listener(|t, _, _, cx| {
                    match t.split.is_some() {
                        true => t.finish_split(true, cx),
                        false => t.talk.update(cx, |talk, cx| {
                            talk.confirm_number();
                            cx.notify();
                        }),
                    }
                    cx.notify();
                })))
                .child(
                    div()
                        .absolute()
                        .left(px(origin.0 + (VALUE_AT.0 - 30.0) * k))
                        .top(px(origin.1 + (VALUE_AT.1 - 2.0) * k))
                        .w(px(30.0 * k))
                        .flex()
                        .justify_end()
                        .text_size(px(9.0 * k))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0x2b1a0a))
                        .child(value.to_string()),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::value_at;

    #[test]
    fn drag_snaps_to_steps() {
        assert_eq!(value_at(0.0, 60.0, 0, 10, 1), 0);
        assert_eq!(value_at(30.0, 60.0, 0, 10, 1), 5);
        assert_eq!(value_at(99.0, 60.0, 0, 10, 1), 10);
        assert_eq!(value_at(-5.0, 60.0, 2, 10, 2), 2);
        assert_eq!(value_at(31.0, 60.0, 0, 100, 10), 50);
        assert_eq!(value_at(10.0, 60.0, 3, 3, 1), 3);
    }
}
