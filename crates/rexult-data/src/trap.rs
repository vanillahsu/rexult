//! 飛彈蛋（陷阱）發射的一發（Exult `Missile_launcher`）。

use crate::combat::{resisted, usecode_damage};
use crate::egg::Egg;
use crate::monsters::MonsterInfo;
use crate::state::Npc;
use crate::walk::Collision;
use std::collections::HashSet;

const DEAD: u64 = 1 << 4;
const DIRS: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];

/// 飛行中的一發。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missile {
    pub from: (u16, u16),
    pub to: (i32, i32),
    pub z: i32,
    /// 發射它的武器 shape。
    pub weapon: u16,
    /// 每一步前進幾格。
    pub speed: u8,
    /// 瞄準的隊伍成員；`None` 是直射，打到路上第一個人。
    pub aimed: Option<usize>,
    /// 已經飛了幾格。
    pub flown: i32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Flight {
    Flying,
    /// 打中的 NPC 索引。
    Hit(usize),
    /// 撞牆、飛到底或目標躲開了。
    Spent,
}

/// 蛋的 `data2` 低位元組是方向 0–7：沿直線飛 `range` 格；其他值瞄準隨機一位看得到的隊伍成員
/// 當下的位置。`roll(n)` 回傳 `0..n`。
pub fn launch(egg: &Egg, npcs: &[Npc], col: &Collision, closed: &HashSet<(u16, u16)>, range: i32, speed: u8, roll: &mut dyn FnMut(u32) -> u32) -> Option<Missile> {
    let start = (egg.tx as i32, egg.ty as i32);
    let z = egg.tz as i32;
    let dir = (egg.data2 & 0xff) as usize;
    let mut missile = Missile { from: (egg.tx, egg.ty), to: start, z, weapon: egg.data1, speed: speed.max(1), aimed: None, flown: 0 };
    if let Some(&(dx, dy)) = DIRS.get(dir) {
        missile.to = (start.0 + range * dx, start.1 + range * dy);
    } else {
        let seen: Vec<(usize, (i32, i32))> = npcs
            .iter()
            .enumerate()
            .filter(|&(i, n)| (i == 0 || n.follow) && target(n, z))
            .map(|(i, n)| (i, (n.cur.0 as i32, n.cur.1 as i32)))
            .filter(|&(_, at)| col.clear_line(start, at, z, &|x, y| closed.contains(&(crate::map::wrap(x), crate::map::wrap(y)))))
            .collect();
        if seen.is_empty() {
            return None;
        }
        let &(i, at) = seen.get(roll(seen.len() as u32) as usize)?;
        (missile.to, missile.aimed) = (at, Some(i));
    }
    Some(missile)
}

fn target(n: &Npc, z: i32) -> bool {
    !n.unused && n.shape != 0 && n.flags & DEAD == 0 && (n.tz as i32 - z).abs() <= 2
}

impl Missile {
    fn length(&self) -> i32 {
        crate::map::delta(self.from.0.into(), self.to.0).abs().max(crate::map::delta(self.from.1.into(), self.to.1).abs())
    }

    /// 飛了 `k` 格時的位置（和 `Collision::clear_line` 取同一串格子）。
    fn tile(&self, k: i32) -> (i32, i32) {
        let n = self.length().max(1);
        let (dx, dy) = (crate::map::delta(self.from.0.into(), self.to.0), crate::map::delta(self.from.1.into(), self.to.1));
        (self.from.0 as i32 + (dx * k * 2 + n).div_euclid(2 * n), self.from.1 as i32 + (dy * k * 2 + n).div_euclid(2 * n))
    }

    pub fn pos(&self) -> (i32, i32) {
        self.tile(self.flown)
    }

    /// 前進一步（`speed` 格）。
    pub fn advance(&mut self, npcs: &[Npc], col: &Collision, closed: &HashSet<(u16, u16)>) -> Flight {
        let start = (self.from.0 as i32, self.from.1 as i32);
        for _ in 0..self.speed {
            if self.flown >= self.length() {
                break;
            }
            self.flown += 1;
            let at = self.tile(self.flown);
            // `clear_line` 不含兩端：撞到的那一格由下一格發現。
            if !col.clear_line(start, at, self.z, &|x, y| closed.contains(&(crate::map::wrap(x), crate::map::wrap(y)))) {
                return Flight::Spent;
            }
            if self.aimed.is_none() {
                let hit = npcs.iter().position(|n| target(n, self.z) && n.cur == (crate::map::wrap(at.0), crate::map::wrap(at.1)));
                if let Some(i) = hit {
                    return Flight::Hit(i);
                }
            }
        }
        if self.flown < self.length() {
            return Flight::Flying;
        }
        // 瞄準的飛彈到了原地：目標還在兩格內才打得到。
        let near = |n: &Npc| target(n, self.z) && crate::map::delta(self.to.0, n.cur.0.into()).abs().max(crate::map::delta(self.to.1, n.cur.1.into()).abs()) < 3;
        match self.aimed {
            Some(i) if npcs.get(i).is_some_and(near) => Flight::Hit(i),
            _ => Flight::Spent,
        }
    }
}

/// 陷阱飛彈打到人的結果。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Impact {
    /// 沒打中，或飛彈本來就不傷人。
    Missed,
    /// 防具對這種傷害免疫。
    Warded,
    /// 扣掉的生命；0 是被護甲擋掉。
    Dealt(i64),
}

/// 打中了扣血。陷阱的命中率很高（Exult 攻擊值 60）：只有 1/30 會失手。
/// `weapon` 是（傷害值, 傷害種類）；`info` 是目標外形的怪物資料。
pub fn strike(npc: &mut Npc, weapon: (i64, u8), armor: i64, warded: bool, info: Option<&MonsterInfo>, roll: &mut dyn FnMut(u32) -> u32) -> Impact {
    let (points, kind) = weapon;
    if points <= 0 || roll(30) == 0 {
        return Impact::Missed;
    }
    if warded {
        return Impact::Warded;
    }
    // 先扣護甲，免疫、弱點算在扣完的傷害上（Exult `apply_damage` → `reduce_health`）。
    let lost = resisted(info, usecode_damage(0, points, i64::from(kind), armor, roll), kind);
    npc.lose_health(lost);
    Impact::Dealt(lost)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    fn egg(dir: u16) -> Egg {
        Egg {
            removed: false,
            changed: false,
            tx: 100,
            ty: 100,
            tz: 0,
            shape: 200,
            frame: 0,
            kind: 6,
            criteria: 2,
            distance: 0,
            prob: 100,
            nocturnal: false,
            once: false,
            hatched: true,
            auto_reset: false,
            data1: 9,
            data2: dir,
            data3: 0,
            area: (100, 100, 100, 100),
        }
    }

    /// 蛋的啟動範圍跨過接縫時兩邊都算（Exult `Tile_coord` 的環面比較）。
    #[test]
    fn egg_areas_reach_across_the_seam() {
        let mut e = egg(0);
        (e.tx, e.prob, e.hatched) = (1, 100, false);
        e.set(1, 4, &crate::map::ShapeInfos::default());
        assert!(e.is_active((3070, 100, 0), (3060, 100), 12));
        assert!(e.is_active((4, 100, 0), (20, 100), 12));
        assert!(!e.is_active((3060, 100, 0), (3050, 100), 12));
        // 走過地圖上的蛋時用的是同一套比較。
        let mut map = crate::map::WorldMap::default();
        (e.criteria, e.kind) = (4, 6);
        map.eggs.push(e);
        assert!(!map.check_eggs((3070, 100, 0), (3060, 100), 12, || 1).is_empty() || map.eggs[0].hatched);
    }

    #[test]
    fn traps_hit_the_first_one_in_line_or_aim_at_the_party() {
        let col = Collision::open();
        let closed = HashSet::from([(100, 103)]);
        let mut map = WorldMap::default();
        for pos in [(105, 100), (103, 100), (100, 106)] {
            map.spawn_monster(String::new(), 721, 0, (pos.0, pos.1, 0), 0, &MonsterInfo::default());
        }
        let npcs = map.npcs;
        let mut roll = |_| 0;
        let fly = |dir: u16, npcs: &[Npc]| {
            let mut m = launch(&egg(dir), npcs, &col, &closed, 12, 2, &mut |_| 0)?;
            loop {
                match m.advance(npcs, &col, &closed) {
                    Flight::Flying => {}
                    end => return Some(end),
                }
            }
        };
        // 朝東：先打到比較近的那位。
        assert_eq!(fly(2, &npcs), Some(Flight::Hit(1)));
        // 朝南：關著的門擋住了後面的人。
        assert_eq!(fly(4, &npcs), Some(Flight::Spent));
        // 沒有方向：瞄準隊伍成員（這裡只有聖者）。
        assert_eq!(fly(8, &npcs), Some(Flight::Hit(0)));

        // 瞄準後跑開三格就躲掉了。
        let mut m = launch(&egg(8), &npcs, &col, &closed, 12, 2, &mut roll);
        let mut moved = npcs.clone();
        moved[0].cur.1 += 3;
        let end = m.as_mut().map(|m| loop {
            match m.advance(&moved, &col, &closed) {
                Flight::Flying => {}
                end => break end,
            }
        });
        assert_eq!(end, Some(Flight::Spent));
    }

    #[test]
    fn immune_armour_stops_a_trap_that_would_have_hit() {
        let mut map = WorldMap::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &MonsterInfo::default());
        let n = &mut map.npcs[0];
        n.props[3] = 10;
        let mut max = |m: u32| m - 1;
        assert_eq!(strike(n, (4, 0), 0, true, None, &mut max), Impact::Warded);
        assert_eq!((strike(n, (4, 0), 0, true, None, &mut |_| 0), n.props[3]), (Impact::Missed, 10));
        assert_eq!((strike(n, (4, 0), 0, false, None, &mut max), n.props[3]), (Impact::Dealt(4), 6));
        // 弱點加倍算在扣完護甲之後。
        let weak = MonsterInfo { vulnerable: 1 << 2, ..Default::default() };
        n.props[3] = 20;
        assert_eq!((strike(n, (6, 2), 2, false, Some(&weak), &mut max), n.props[3]), (Impact::Dealt(8), 12));
        // 閃電無視護甲。
        assert_eq!(strike(n, (4, 3), 9, false, None, &mut max), Impact::Dealt(4));
    }
}
