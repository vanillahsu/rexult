//! 畫面特效：`sprite_effect`、`obj_sprite_effect`、`lightning`、`earthquake`。

use super::*;
use rexult_data::effects::Sprite;
use rexult_data::font::Canvas;

/// 一道閃電亮幾格（一格 0.2 秒）。
pub(super) const LIGHTNING_TICKS: u32 = 2;
/// 同時播放的特效上限。
const MAX_EFFECTS: usize = 64;
/// 地震時畫面最多偏移幾個像素（Exult）。
const SHAKE: i64 = 4;

/// 閃電把畫面打亮；地震把整張圖隨機平移，露出的邊塗黑。
pub(super) fn flash_and_shake(c: &mut Canvas, lightning: u32, quake: u32, rng: &mut u64) {
    // 第一格最亮，之後減弱。
    if lightning > 0 {
        let k = if lightning >= LIGHTNING_TICKS { 170 } else { 70 };
        for px in c.rgba.as_chunks_mut::<4>().0 {
            for ch in &mut px[..3] {
                *ch += ((255 - *ch as u32) * k / 255) as u8;
            }
        }
    }
    if quake > 0 {
        let mut roll = || {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % (2 * SHAKE as u64 + 1)) as i64 - SHAKE
        };
        let (dx, dy) = (roll(), roll());
        shift(c, dx, dy);
    }
}

fn shift(c: &mut Canvas, dx: i64, dy: i64) {
    let (w, h) = (c.width as i64, c.height as i64);
    let src = std::mem::replace(&mut c.rgba, [0, 0, 0, 255].repeat((w * h) as usize));
    for y in dy.max(0)..(h + dy).min(h) {
        let (from, to, n) = ((-dx).max(0), dx.max(0), (w - dx.abs()).max(0));
        let s = (((y - dy) * w + from) * 4) as usize;
        let d = ((y * w + to) * 4) as usize;
        let len = (n * 4) as usize;
        if let (Some(src), Some(dst)) = (src.get(s..s + len), c.rgba.get_mut(d..d + len)) {
            dst.copy_from_slice(src);
        }
    }
}

impl GameView {
    pub(super) fn add_effect(&mut self, mut sprite: Sprite) {
        let Ok(l) = &self.data else { return };
        if l.renderer.sprite_frames(sprite.num) == 0 || self.effects.len() >= MAX_EFFECTS {
            return;
        }
        follow(&mut sprite, &l.map);
        self.effects.push(sprite);
        self.dirty = true;
    }

    pub(super) fn effect_tick(&mut self, cx: &mut Context<Self>) {
        self.watch_edges(cx);
        if self.effects.is_empty() && self.rt.lightning == 0 && self.rt.quake == 0 && self.hurt.idle() {
            return;
        }
        let Ok(l) = &self.data else { return };
        self.effects.retain_mut(|s| {
            follow(s, &l.map);
            s.advance(l.renderer.sprite_frames(s.num))
        });
        self.rt.lightning = self.rt.lightning.saturating_sub(1);
        self.rt.quake = self.rt.quake.saturating_sub(1);
        self.hurt.tick();
        self.dirty = true;
        cx.notify();
    }
}

fn follow(s: &mut Sprite, map: &rexult_data::map::WorldMap) {
    if let Some(n) = s.follow.and_then(|i| map.npcs.get(i)) {
        s.at = (n.cur.0 as i32, n.cur.1 as i32, n.tz as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::{shift, Canvas};

    #[test]
    fn shaking_moves_the_picture() {
        let mut c = Canvas::new(3, 2);
        c.rgba[0] = 9;
        shift(&mut c, 1, 1);
        assert_eq!(c.rgba[(3 + 1) * 4], 9);
        assert_eq!(c.rgba[0], 0);
        shift(&mut c, -1, -1);
        assert_eq!(c.rgba[0], 9);
        shift(&mut c, 5, -5);
        assert!(c.rgba.chunks(4).all(|p| p[0] == 0));
    }
}
