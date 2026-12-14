//! 追蹤型投射物（死亡漩渦、能量霧）：追著目標飄 20 秒，每秒傷害底下的人（Exult `Homing_projectile`）。

use crate::map::{delta, dist, wrap};
use crate::state::Npc;

/// 存在幾步（一步 100ms）。
const LIFE: u32 = 200;
/// 每幾步傷一次人。
const PULSE: u32 = 10;
/// 目標死了之後找下一個敵人的範圍。
const SEEK: i32 = 30;
/// 敵對陣營（邪惡、混沌）從這個值起。
const EVIL: u8 = 2;
const DEAD: u64 = 1 << 4;
/// 瞄的是目標身高的一半。
const CHEST: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vortex {
    pub pos: (i32, i32, i32),
    pub weapon: u16,
    /// 出手者的力量（算傷害用）。
    pub strength: i64,
    /// 追的人（NPC 索引）；沒有又不是定點，就找最近的敵人。
    target: Option<usize>,
    /// 打向空地的停在原地。
    parked: bool,
    pub age: u32,
    /// 是聖者放的（挨打的人找他算帳）。
    pub by_avatar: bool,
}

fn alive(n: &Npc) -> bool {
    !n.unused && n.shape != 0 && n.flags & DEAD == 0
}

impl Vortex {
    pub fn new(pos: (i32, i32, i32), target: Option<usize>, weapon: u16, strength: i64) -> Self {
        Vortex { pos, weapon, strength, target, parked: target.is_none(), age: 0, by_avatar: false }
    }

    /// 這一步要不要傷人。
    pub fn pulses(&self) -> bool {
        self.age % PULSE == 1
    }

    /// 前進一步（每個方向最多一格）；回傳還在不在。
    pub fn advance(&mut self, npcs: &[Npc]) -> bool {
        if self.age >= LIFE {
            return false;
        }
        self.age += 1;
        if self.parked {
            return true;
        }
        match self.target.and_then(|i| npcs.get(i)).filter(|n| alive(n)) {
            Some(n) => {
                let (x, y, z) = self.pos;
                let toward = (delta(x, n.cur.0.into()).signum(), delta(y, n.cur.1.into()).signum(), (i32::from(n.tz) + CHEST - z).signum());
                self.pos = (wrap(x + toward.0).into(), wrap(y + toward.1).into(), z + toward.2);
            }
            None => self.target = self.nearest_foe(npcs),
        }
        true
    }

    fn nearest_foe(&self, npcs: &[Npc]) -> Option<usize> {
        let here = (wrap(self.pos.0), wrap(self.pos.1));
        npcs.iter().enumerate().skip(1).filter(|(_, n)| alive(n) && !n.follow && n.alignment >= EVIL && dist(n.cur, here) <= SEEK).min_by_key(|(_, n)| dist(n.cur, here)).map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn npc(x: u16, alignment: u8) -> Npc {
        let mut map = crate::map::WorldMap::default();
        map.spawn_monster(String::new(), 1, 0, (x, 100, 0), alignment, &crate::monsters::MonsterInfo::default());
        // 剛建好的清單裡只有這一個。
        let mut n = map.npcs.swap_remove(0);
        n.cur = (x, 100);
        n
    }

    #[test]
    fn follows_its_target_then_the_nearest_foe() {
        let mut npcs = vec![npc(3070, 0), npc(3, 0), npc(20, 2), npc(9, 2)];
        let mut v = Vortex::new((3070, 100, 0), Some(1), 639, 10);
        for _ in 0..5 {
            assert!(v.advance(&npcs));
        }
        assert_eq!(v.pos, (3, 100, 2));
        npcs[1].flags |= DEAD;
        for _ in 0..7 {
            v.advance(&npcs);
        }
        assert_eq!(v.pos.0, 9);
    }

    #[test]
    fn stays_put_on_the_ground_and_fades_after_twenty_seconds() {
        let npcs = [npc(0, 0), npc(50, 2)];
        let mut v = Vortex::new((10, 100, 0), None, 399, 10);
        let (mut steps, mut pulses) = (0, 0);
        while v.advance(&npcs) {
            steps += 1;
            pulses += u32::from(v.pulses());
        }
        assert_eq!((steps, pulses, v.pos), (200, 20, (10, 100, 0)));
    }
}
