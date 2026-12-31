//! 決鬥場的練習靶（Exult `Duel_schedule::find_opponents`、`now_what`、`Game_object::attacked`）：
//! 決鬥的人有三分之一的機會改找最近的箭靶（735，拿弓射）或劍術假人（860，拿劍砍）練習，而不是找人切磋。
//! 箭射中箭靶，箭靶的影格就往前一格（空的 → 隨機一組的第一格，同一組裡每中一箭加一格）；一組滿了
//! 就收工、箭靶清空；打滿 8 下也收工，歇一陣子再找下一個對象。這裡的練習一定打中（不看命中）。

use crate::forge::approach;
use crate::map::WorldMap;
use crate::state::{chunk_index, nearby};
use crate::walk::Collision;
use std::collections::HashSet;

pub const ARCHERY_TARGET: u16 = 735;
pub const DUMMY: u16 = 860;
pub const BOW: u16 = 597;
pub const ARROW: u16 = 722;
pub const SWORD: u16 = 602;
/// 找靶子的距離（Exult `find_closest` 的預設）。
const SIGHT: i32 = 24;
/// 射箭離靶子幾格；劍術假人要貼身。
const SHOOTING_RANGE: i32 = 4;

/// 一位決鬥者的練習進度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Practice {
    pub target: (u16, u16),
    pub shape: u16,
    /// 離下一下還有幾個 tick。
    pub wait: u8,
    pub swings: u8,
}

/// 練習的一下：交給畫面層做出手動作、射箭和音效。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PracticeSwing {
    pub npc: usize,
    pub weapon: u16,
    pub to: (u16, u16),
    pub shooting: bool,
}

/// 箭射中靶：空的靶隨機換成一組（每組三格）的第一格，同一組沒滿就加一格，滿了不動（Exult `attacked`）。
pub fn arrow_frame(frame: u8, group: u32) -> u8 {
    if frame == 0 {
        (3 * (group % 8) + 1) as u8
    } else if !frame.is_multiple_of(3) {
        frame + 1
    } else {
        frame
    }
}

/// 一組箭射滿了？
pub fn target_full(frame: u8) -> bool {
    frame > 0 && frame.is_multiple_of(3)
}

impl WorldMap {
    /// 24 格內同一層最近的靶子；沒有回傳 `None`。
    pub(crate) fn practice_target(&self, from: (u16, u16), z: u8, shape: u16) -> Option<(u16, u16)> {
        nearby(&self.objects, from, |o| o.shape == shape && o.tz / 5 == z / 5).into_iter().find(|&t| crate::map::dist(t, from) <= SIGHT)
    }

    /// 這個人手上該拿的練習武器。
    pub fn practice_weapon(&self, who: usize) -> Option<u16> {
        self.practice.get(&who).map(|p| if p.shape == ARCHERY_TARGET { BOW } else { SWORD })
    }

    /// 練習中的人：走到靶子旁，隔幾個 tick 出一下，打夠了或靶滿了就收工歇一陣子。
    pub(crate) fn practise(&mut self, col: &Collision, closed: &HashSet<(u16, u16)>, rand: &mut dyn FnMut(u32) -> u32) {
        let mut who: Vec<usize> = self.practice.keys().copied().collect();
        who.sort_unstable();
        for i in who {
            let Some(mut p) = self.practice.get(&i).copied() else { continue };
            let ready = self.npcs.get(i).is_some_and(|n| !n.unused && n.shape != 0 && !n.scripted && !n.knocked_out() && n.action == Some(27) && n.opponent.is_none());
            let there = self.objects.get(chunk_index(p.target.0, p.target.1)).is_some_and(|v| v.iter().any(|o| (o.tx, o.ty) == p.target && o.shape == p.shape));
            if !ready || !there {
                self.practice.remove(&i);
                continue;
            }
            let archery = p.shape == ARCHERY_TARGET;
            let Some(n) = self.npcs.get_mut(i) else { continue };
            if n.path_goal.is_some_and(|g| g != n.cur) && !n.path.is_empty() {
                continue; // 還在走。
            }
            let gap = crate::map::dist(n.cur, p.target);
            let (spot, reach) = if archery { ((0, SHOOTING_RANGE), SHOOTING_RANGE) } else { ((0, 1), 1) };
            if gap > reach.max(1) + 1 {
                if !approach(n, col, closed, p.target, spot) {
                    self.practice.remove(&i);
                    self.rest(i, 30 + rand(40) as u8);
                }
                continue;
            }
            if p.wait > 0 {
                p.wait -= 1;
                self.practice.insert(i, p);
                continue;
            }
            p.wait = 5 + rand(4) as u8;
            p.swings += 1;
            let to = p.target;
            self.practice_swings.push(PracticeSwing { npc: i, weapon: if archery { BOW } else { SWORD }, to, shooting: archery });
            let mut full = false;
            if archery {
                let group = rand(8);
                if let Some(o) = self.objects.get_mut(chunk_index(to.0, to.1)).and_then(|v| v.iter_mut().find(|o| (o.tx, o.ty) == to && o.shape == ARCHERY_TARGET)) {
                    o.frame = arrow_frame(o.frame, group);
                    full = target_full(o.frame);
                    if full {
                        o.frame = 0; // 收工時把靶清空（Exult 下一次 `now_what` 才清；這裡一起做）。
                    }
                }
            }
            if full || p.swings.is_multiple_of(8) {
                self.practice.remove(&i);
                self.rest(i, 30 + rand(40) as u8);
                self.breakoff.insert(i);
            } else {
                self.practice.insert(i, p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{FixedObject, ObjKind};
    use crate::monsters::MonsterInfo;

    fn put(m: &mut WorldMap, shape: u16, at: (u16, u16)) {
        m.objects[chunk_index(at.0, at.1)].push(FixedObject { kind: ObjKind::Loose, tx: at.0, ty: at.1, tz: 0, shape, frame: 0, quality: 0, temporary: false });
    }

    #[test]
    fn arrows_fill_a_group_of_three_then_stop() {
        assert_eq!(arrow_frame(0, 0), 1);
        assert_eq!(arrow_frame(0, 7), 22);
        assert_eq!(arrow_frame(0, 9), 4, "組數取 8 的餘數");
        assert_eq!((arrow_frame(1, 0), arrow_frame(2, 0), arrow_frame(3, 0)), (2, 3, 3));
        assert!(!target_full(0) && !target_full(2) && target_full(3) && target_full(24));
    }

    fn duelist(m: &mut WorldMap) -> usize {
        let i = m.spawn_monster(String::new(), 721, 0, (100, 100, 0), 1, &MonsterInfo::default());
        m.npcs[i].action = Some(27);
        i
    }

    #[test]
    fn a_free_duelist_shoots_the_archery_target_until_a_group_is_full_then_rests() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        put(&mut m, ARCHERY_TARGET, (100, 104));
        let a = duelist(&mut m);
        m.practice.insert(a, Practice { target: (100, 104), shape: ARCHERY_TARGET, wait: 0, swings: 0 });
        let (col, closed) = (Collision::open(), HashSet::new());
        let mut rand = |_: u32| 0;
        let mut shots = 0;
        for _ in 0..200 {
            m.practise(&col, &closed, &mut rand);
            let out = std::mem::take(&mut m.practice_swings);
            assert!(out.iter().all(|s| s.shooting && s.weapon == BOW && s.to == (100, 104)));
            shots += out.len();
            if !m.practice.contains_key(&a) {
                break;
            }
        }
        assert_eq!(shots, 3, "第一組（1、2、3）三箭射滿就收工");
        assert!(!m.practice.contains_key(&a));
        assert_eq!(m.objects.iter().flatten().find(|o| o.shape == ARCHERY_TARGET).map(|o| o.frame), Some(0), "收工時靶是空的");
    }

    #[test]
    fn a_duelist_with_a_dummy_swings_eight_times_and_the_practice_ends_with_the_dummy_gone_or_the_schedule_changed() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        put(&mut m, DUMMY, (100, 101));
        let a = duelist(&mut m);
        m.practice.insert(a, Practice { target: (100, 101), shape: DUMMY, wait: 0, swings: 0 });
        let (col, closed) = (Collision::open(), HashSet::new());
        let mut rand = |_: u32| 0;
        let mut swings = 0;
        for _ in 0..500 {
            m.practise(&col, &closed, &mut rand);
            swings += std::mem::take(&mut m.practice_swings).iter().inspect(|s| assert!(!s.shooting && s.weapon == SWORD)).count();
        }
        assert_eq!(swings, 8, "打滿 8 下收工");
        assert!(m.practice.is_empty());
        // 靶子不見了（或換了日程）就不練了。
        m.practice.insert(a, Practice { target: (100, 101), shape: DUMMY, wait: 0, swings: 0 });
        m.objects.iter_mut().for_each(|v| v.retain(|o| o.shape != DUMMY));
        m.practise(&col, &closed, &mut rand);
        assert!(m.practice.is_empty() && m.practice_swings.is_empty());
    }

    #[test]
    fn the_closest_target_on_the_same_floor_within_sight_is_chosen() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        put(&mut m, DUMMY, (110, 100));
        put(&mut m, DUMMY, (104, 100));
        put(&mut m, DUMMY, (180, 100));
        assert_eq!(m.practice_target((100, 100), 0, DUMMY), Some((104, 100)));
        assert_eq!(m.practice_target((100, 100), 0, ARCHERY_TARGET), None);
        assert_eq!(m.practice_target((170, 100), 0, DUMMY), Some((180, 100)));
        assert_eq!(m.practice_target((100, 100), 10, DUMMY), None, "不同樓層");
    }
}
