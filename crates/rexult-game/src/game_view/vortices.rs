//! 追蹤型投射物（死亡漩渦、能量霧）：飄向目標、每秒傷人，20 秒後散掉。

use super::*;
use rexult_data::effects::Sprite;
use rexult_data::monsters::explosion_look;
use rexult_data::vortex::Vortex;

impl GameView {
    fn explosion_art(&self, weapon: u16) -> (u16, Option<u16>) {
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        explosion_look(kind, weapon)
    }

    /// `weapon` 是追蹤型的話，放出一團從 `from` 追向 `target` 的東西並回傳 `true`；
    /// 沒有目標的停在原地。
    pub(super) fn release_vortex(&mut self, from: (u16, u16, u8), target: Option<usize>, weapon: u16, strength: i64, by_avatar: bool) -> bool {
        let Ok(l) = &self.data else { return false };
        if !l.looks.homing(weapon) {
            return false;
        }
        let at = (i32::from(from.0), i32::from(from.1), i32::from(from.2));
        let mut vortex = Vortex::new(at, target, weapon, strength);
        vortex.by_avatar = by_avatar;
        self.rt.vortices.push(vortex);
        if let Some(n) = self.explosion_art(weapon).1 {
            self.music.sfx(i64::from(n));
        }
        self.dirty = true;
        true
    }

    /// 每 100ms 前進一步。
    pub(super) fn vortex_tick(&mut self, cx: &mut Context<Self>) {
        let mut vortices = std::mem::take(&mut self.rt.vortices);
        let Ok(l) = &self.data else { return };
        vortices.retain_mut(|v| v.advance(&l.map.npcs));
        for v in vortices.iter().filter(|v| v.pulses()) {
            let at = (rexult_data::map::wrap(v.pos.0), rexult_data::map::wrap(v.pos.1), v.pos.2.clamp(0, 255) as u8);
            let sprite = self.explosion_art(v.weapon).0;
            let Some(struck) = self.hurt_around(at, sprite, v.weapon, None, v.strength, true) else { continue };
            let wounded = struck.wounded.clone();
            self.aftermath(struck, "法術傷到了", cx);
            // 聖者放的：挨打的中立者會找他算帳。
            for i in wounded.into_iter().filter(|_| v.by_avatar) {
                self.provoke(i, cx);
            }
        }
        self.rt.vortices = vortices;
    }

    pub(super) fn vortex_pictures(&self) -> impl Iterator<Item = Sprite> + '_ {
        self.rt.vortices.iter().filter_map(|v| {
            let l = self.data.as_ref().ok()?;
            let sprite = self.explosion_art(v.weapon).0;
            let frames = l.renderer.sprite_frames(sprite).max(1);
            let lift = -4 * v.pos.2;
            Some(Sprite { frame: i64::from(v.age) % frames, off: (lift, lift), ..Sprite::once(sprite, (v.pos.0, v.pos.1, 0)) })
        })
    }
}
