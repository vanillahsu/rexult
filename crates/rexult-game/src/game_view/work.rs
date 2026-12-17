//! 邊做事邊說話（Exult 各個 `Schedule::now_what` 裡的 `say`）：吃飯、耕作、採礦、服務生、傳教。
//! 鐵匠、烘焙師等其他行程原版沒有台詞。
//!
//! 我們沒有逐步模擬那些行程的動作，所以照 Exult 的週期與機率換算成平均幾個 tick（250 ms）
//! 喊一次（動畫一格 200 ms）。

use std::collections::HashMap;

use rexult_data::map::{dist, WorldMap};

use super::*;

const EAT: u8 = 5;
const FARM: u8 = 6;
const MINE: u8 = 8;
const WAITER: u8 = 23;
const EAT_AT_INN: u8 = 26;
const PREACH: u8 = 28;

/// `TEXT.FLX` 的台詞範圍（Exult `items.h`）。
const PREACHING: (usize, usize) = (0x03, 0x07);
const COUNSEL: (usize, usize) = (0x08, 0x0b);
const ASK_ORDER: (usize, usize) = (0x1b, 0x1f);
const MORE_FOOD: (usize, usize) = (0x20, 0x24);
const MUNCH: (usize, usize) = (0x25, 0x28);
const FARMING: (usize, usize) = (0x3f, 0x41);
const CROPS: (usize, usize) = (0x60, 0x62);
const MINING: (usize, usize) = (0x42, 0x44);

/// 食物、講台（黑門與蛇島）。
const FOOD: &[u16] = &[377];
const PODIUMS: &[u16] = &[697];
const SI_PODIUMS: &[u16] = &[697, 776];
/// 聖者多遠以內的人才開口（大約是畫面範圍）。
const EARSHOT: u16 = 12;

/// 這個行程平均幾個 tick 喊一次；沒有台詞的行程回傳 `None`。
fn period(kind: u8) -> Option<u32> {
    match kind {
        // 每 5～17 秒醒一次，四分之三的機會出聲。
        EAT | EAT_AT_INN => Some(60),
        // 揮一次鋤約 2 秒、八分之一出聲；找下一株時另有五分之一。
        FARM => Some(44),
        // 挖一次約 3.5 秒、四分之一出聲。
        MINE => Some(56),
        // 一位客人點一次菜。
        WAITER => Some(80),
        // 講台上約每 6 秒一句。
        PREACH => Some(24),
        _ => None,
    }
}

/// 喊哪一組；`food`：身邊有食物。家裡吃飯沒東西時不出聲，只有旅店的客人會催。
fn lines(kind: u8, food: bool, roll: u32) -> Option<(usize, usize)> {
    Some(match kind {
        EAT | EAT_AT_INN if food => MUNCH,
        EAT_AT_INN => MORE_FOOD,
        FARM if roll.is_multiple_of(3) => CROPS,
        FARM => FARMING,
        MINE => MINING,
        WAITER => ASK_ORDER,
        PREACH if roll.is_multiple_of(3) => COUNSEL,
        PREACH => PREACHING,
        _ => return None,
    })
}

/// `at` 周圍 `radius` 格內有沒有這些外形的物件。
fn any_object(map: &WorldMap, at: (u16, u16), radius: u16, shapes: &[u16]) -> bool {
    let span = |v: u16| usize::from(v.saturating_sub(radius) / 16)..=usize::from(v.saturating_add(radius).min(3071) / 16);
    span(at.1).any(|cy| span(at.0).any(|cx| map.objects.get(cy * 192 + cx).is_some_and(|v| v.iter().any(|o| shapes.contains(&o.shape) && dist(at, (o.tx, o.ty)) <= i32::from(radius)))))
}

/// 各人還要幾個 tick 才開口。
#[derive(Default)]
pub(super) struct Work {
    wait: HashMap<usize, u32>,
}

impl GameView {
    pub(super) fn work_tick(&mut self) {
        let Ok(l) = &self.data else { return };
        let Some(av) = l.map.npcs.first().map(|a| (a.cur, a.tz)) else { return };
        let podiums = if self.is_si { SI_PODIUMS } else { PODIUMS };
        // （NPC 索引, 行程, 身邊有食物）
        let busy: Vec<(usize, u8, bool)> = l
            .map
            .npcs
            .iter()
            .enumerate()
            .take(l.base_npcs)
            .filter(|&(i, n)| i != 0 && !n.unused && n.shape != 0 && !n.follow && !n.scripted)
            .filter_map(|(i, n)| Some((i, n, n.action.filter(|&k| period(k).is_some())?)))
            .filter(|(_, n, _)| i32::from(EARSHOT) >= dist(n.cur, av.0) && n.tz / 5 == av.1 / 5)
            // 睡著、麻痺、死了，或天生不會叫的（動物）。
            .filter(|(_, n, _)| n.flags & (1 << status::ASLEEP | 1 << status::PARALYZED) == 0 && !n.knocked_out() && l.monsters.get(&n.shape).is_none_or(|m| !m.cant_yell))
            .filter(|&(_, n, kind)| match kind {
                // 吃飯要坐定了才出聲；其他的差事本來就邊走邊做。
                EAT | EAT_AT_INN => n.path.is_empty(),
                PREACH => any_object(&l.map, n.cur, 17, podiums),
                // 有客人（32 格內，Exult `find_customer`）且客人面前沒有食物才問。
                WAITER => l.map.npcs.iter().any(|c| !c.unused && c.action == Some(EAT_AT_INN) && dist(c.cur, n.cur) <= 32 && !any_object(&l.map, c.cur, 1, FOOD)),
                _ => true,
            })
            .map(|(i, n, kind)| (i, kind, matches!(kind, EAT | EAT_AT_INN) && any_object(&l.map, n.cur, 2, FOOD)))
            .collect();
        self.errands.work.wait.retain(|i, _| busy.iter().any(|b| b.0 == *i));
        for (i, kind, food) in busy {
            let Some(every) = period(kind) else { continue };
            // 剛開工的人隨機錯開。
            let (first, next, roll) = (1 + self.rand(every), every / 2 + 1 + self.rand(every), self.rand(3));
            let wait = self.errands.work.wait.entry(i).or_insert(first);
            *wait -= 1;
            if *wait > 0 {
                continue;
            }
            *wait = next;
            if let Some(range) = lines(kind, food, roll) {
                self.shout(i, range);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rexult_data::map::{FixedObject, ObjKind};

    use super::{any_object, lines, period, CROPS, EAT, EAT_AT_INN, FARM, FOOD, MORE_FOOD, PREACH, PREACHING};
    use rexult_data::map::WorldMap;

    #[test]
    fn every_working_schedule_with_a_period_has_something_to_say() {
        for kind in 0..32 {
            assert_eq!(period(kind).is_some(), lines(kind, true, 1).is_some(), "行程 {kind}");
        }
        assert_eq!(lines(EAT, false, 0), None);
        assert_eq!(lines(EAT_AT_INN, false, 0), Some(MORE_FOOD));
        assert_eq!(lines(FARM, false, 0), Some(CROPS));
        assert_eq!(lines(PREACH, false, 1), Some(PREACHING));
    }

    #[test]
    fn objects_are_found_across_chunk_borders() {
        let mut map = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        let food = FixedObject { kind: ObjKind::Loose, tx: 15, ty: 15, tz: 0, shape: 377, frame: 0, quality: 0, temporary: false };
        map.objects[0].push(food);
        assert!(any_object(&map, (16, 16), 2, FOOD));
        assert!(!any_object(&map, (18, 18), 2, FOOD));
    }
}
