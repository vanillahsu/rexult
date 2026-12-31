//! 蓋住畫面、點一下收起的圖：布地圖（Exult `Paint_map`）與水晶球（`display_area`）。

use super::*;
use rexult_data::vm::Picture;

/// 水晶球的外框在 `SPRITES.VGA` 的編號（320×200，中間是半透明的球面）。
const ORB_FRAME: u16 = 10;

impl GameView {
    pub(super) fn drop_area_art(&mut self) {
        if let Some((_, old)) = self.area_art.take() {
            self.stale_images.push(old);
        }
    }

    pub(super) fn picture_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.talking {
            self.drop_area_art();
            return None;
        }
        let Some(picture) = self.talk.read(cx).picture() else {
            self.drop_area_art();
            return None;
        };
        let k = self.scale as f32;
        let layer = div().id("picture").occlude().absolute().top_0().left_0().right_0().bottom_0().on_mouse_down(
            MouseButton::Left,
            cx.listener(|t, _, _, cx| {
                cx.stop_propagation();
                t.drop_area_art();
                t.talk.update(cx, |v, cx| v.dismiss_sign(cx));
            }),
        );
        let place = |x: f32, y: f32, w: f32, h: f32| div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h));
        let layer = match picture {
            Picture::Sprite { shape, locate } => {
                let (map, w, h, ..) = self.gump_art.get_sprite(shape)?;
                let (left, top) = ((self.view_w - w) / 2.0, (self.view_h - h) / 2.0);
                let mut layer = layer.child(place(left, top, w, h).child(img(map).w(px(w)).h(px(h))));
                // 有六分儀而且在室外：畫十字標出位置（座標是地圖圖上的像素）。
                let outdoors = self.lift_cutoff == 255;
                if let Some((ax, ay)) = self.avatar().filter(|_| locate && outdoors) {
                    let (ax, ay) = (ax as f32, ay as f32);
                    let (x, y) = cheats::map_point(self.is_si, ax, ay);
                    let (x, y) = (left + x.round() * k, top + y.round() * k);
                    let red = rgb(0xe01818);
                    layer = layer.child(place(x, y - 2.0 * k, k, 5.0 * k).bg(red)).child(place(x - 2.0 * k, y, 5.0 * k, k).bg(red));
                }
                layer
            }
            Picture::Area { x, y } => {
                let key = (x, y, self.scale);
                if self.area_art.as_ref().is_none_or(|a| a.0 != key) {
                    let l = self.data.as_ref().ok()?;
                    let view = View { tx: x as i32 - 20, ty: y as i32 - 12, w: 40, h: 25, lift_cutoff: 4, layers: rexult_data::map::ALL_LAYERS };
                    // 外框當成特效畫上去，半透明的部分才會和地圖混色。
                    let orb = l.renderer.sprite_origin(ORB_FRAME).map(|(xleft, yabove)| rexult_data::effects::Sprite {
                        num: ORB_FRAME,
                        shape: false,
                        at: (view.tx, view.ty, 0),
                        follow: None,
                        off: (xleft, yabove),
                        delta: (0, 0),
                        frame: 0,
                        reps: 0,
                        age: 0,
                    });
                    let c = l.renderer.render_with(&l.map, view, orb.as_slice());
                    let img = rexult_ui::make_image(&c.rgba, c.width, c.height, self.scale)?;
                    self.drop_area_art();
                    self.area_art = Some((key, img));
                }
                let area = self.area_art.as_ref()?.1.clone();
                let (w, h) = (320.0 * k, 200.0 * k);
                let (left, top) = ((self.view_w - w) / 2.0, (self.view_h - h) / 2.0);
                layer.bg(rgb(0x000000)).child(place(left, top, w, h).child(img(area).w(px(w)).h(px(h))))
            }
        };
        Some(layer.into_any_element())
    }
}
