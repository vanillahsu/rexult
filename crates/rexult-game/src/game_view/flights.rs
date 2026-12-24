//! 飛行中的箭矢、投擲物、法術彈與陷阱飛彈的畫面（傷害在別處結算）。

use super::*;
use rexult_data::effects::Sprite;
use rexult_data::projectile::{self, Shot};

/// 資料裡沒寫飛行速度時，每 100ms 走幾格。
const SPEED: u8 = 4;

/// 一發要畫的東西。
pub(super) struct Launch {
    /// 出手的人（NPC 索引）。
    pub(super) shooter: Option<usize>,
    pub(super) from: (i32, i32, i32),
    pub(super) to: (i32, i32),
    pub(super) weapon: u16,
    pub(super) ammo: Option<u16>,
    /// usecode 直接指定的飛行物外形。
    pub(super) sprite: Option<u16>,
    pub(super) returns: bool,
}

impl GameView {
    /// 從 NPC `shooter` 身上朝 `to` 發射 `weapon`。
    pub(super) fn shoot(&mut self, shooter: usize, to: (u16, u16), weapon: u16, ammo: Option<u16>, returns: bool) -> Option<u32> {
        let from = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(shooter)).map(|n| (i32::from(n.cur.0), i32::from(n.cur.1), i32::from(n.tz)))?;
        self.launch(Launch { shooter: Some(shooter), from, to: (to.0.into(), to.1.into()), weapon, ammo, sprite: None, returns })
    }

    /// usecode 叫人出手時，這個距離看不看得到東西飛過去：遠程武器，或超出近戰範圍
    /// （Exult `not_in_melee_range`）。
    pub(super) fn flies(&self, weapon: u16, from: (i32, i32), to: (i32, i32)) -> bool {
        let Some(w) = self.data.as_ref().ok().and_then(|l| l.shots.get(&weapon)) else { return true };
        let dist = rexult_data::map::delta(from.0, to.0).abs().max(rexult_data::map::delta(from.1, to.1).abs());
        w.uses == 3 || dist > i32::from(w.range)
    }

    /// 回傳命中聲要等幾拍（第一拍留給出手聲）；沒有東西可畫就是 `None`。
    pub(super) fn launch(&mut self, shot: Launch) -> Option<u32> {
        let Ok(l) = &self.data else { return None };
        let shape = shot.sprite.or_else(|| l.looks.sprite(shot.weapon, shot.ammo))?;
        let explosive = [Some(shot.weapon), shot.ammo].into_iter().flatten().any(|s| l.explosives.contains_key(&s));
        let (x, y, mut z) = shot.from;
        let frame = projectile::first_frame(l.renderer.shape_frames(shape), explosive, (x, y), shot.to)?;
        // 從出手的人身高四分之三的地方飛出去（Exult `get_missile_tile`）。
        if let Some(n) = shot.shooter.and_then(|i| l.map.npcs.get(i)) {
            z += l.infos.dims(n.shape, n.frame).2 * 3 / 4;
        }
        let speed = l.shots.get(&shot.weapon).filter(|_| shot.sprite.is_none()).map_or(SPEED, |w| w.speed);
        self.rt.flights.push(Shot::new(shape, frame, (x, y), shot.to, z).flying(speed, l.looks.spin(shot.weapon), shot.returns));
        self.dirty = true;
        let distance = rexult_data::map::delta(x, shot.to.0).abs().max(rexult_data::map::delta(y, shot.to.1).abs());
        Some(1 + super::sounds::arrival_ticks(distance, speed))
    }

    /// 這一刻所有要蓋在畫面上的圖：特效、飛行物、陷阱飛彈。
    pub(super) fn overlays(&self) -> Vec<Sprite> {
        let mut out = self.effects.clone();
        out.extend(self.rt.flights.iter().map(Shot::picture));
        out.extend(self.vortex_pictures());
        let Ok(l) = &self.data else { return out };
        out.extend(self.rt.missiles.iter().filter_map(|m| {
            let shape = l.looks.trap_sprite(m.weapon);
            let from = (i32::from(m.from.0), i32::from(m.from.1));
            let mut frame = projectile::first_frame(l.renderer.shape_frames(shape), l.explosives.contains_key(&m.weapon), from, m.to)?;
            let spin = l.looks.spin(m.weapon);
            if spin > 0 && l.renderer.shape_frames(shape) >= 24 {
                for _ in 0..m.flown / i32::from(m.speed) {
                    frame = projectile::spun(frame, spin);
                }
            }
            Some(projectile::picture(shape, frame, m.pos(), m.z))
        }));
        out
    }
}
