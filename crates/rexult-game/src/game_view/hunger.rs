//! 飢餓與自然恢復（Exult `Game_clock::handle_event`、`Actor::use_food`、`mend_wounds`）。
//!
//! Exult 的一分鐘遊戲時間是 5 秒，一小時就是 300 秒。

use super::GameView;
use gpui_kit::Context;
use rexult_data::state::Npc;

/// 一個 Exult 遊戲小時（300 秒）有幾個 250ms 的 tick。
const HOUR_TICKS: u32 = 1200;
/// 飢餓的人每隔幾個 tick 檢查一次（Exult `Npc_hunger_timer`，5 秒）。
const PANG_TICKS: u32 = 20;

/// `TEXT.FLX` 0x400 起的喊話（Exult `items.h`）。
const HUNGRY: (usize, usize) = (0x77, 0x79);
const NEED_FOOD: (usize, usize) = (0x7a, 0x7c);
const STARVING: (usize, usize) = (0x7d, 0x7f);

const ASLEEP: u32 = 1;
const DEAD: u32 = 4;
const PARALYZED: u32 = 7;
const POISONED: u32 = 8;
/// 行程活動：睡覺。
const SLEEP_SCHEDULE: u8 = 14;
/// `props`：力量（也是生命上限）、生命、法力、魔力、食物。
const STRENGTH: usize = 0;
const HEALTH: usize = 3;
const MANA: usize = 5;
const MAGIC: usize = 6;
const FOOD: usize = 9;

#[derive(Default)]
pub(super) struct Hunger {
    ticks: u32,
}

fn flagged(n: &Npc, flag: u32) -> bool {
    n.flags >> flag & 1 != 0
}

/// 這個外形要不要吃東西（Exult `shape_info.txt` 的 `dont_eat`，列出可能入隊的）。
fn eats(si: bool, shape: u16) -> bool {
    !(si && matches!(shape, 658 | 734 | 747 | 945))
}

/// 每小時的恢復：中毒、挨餓的隊員和死人不回；睡覺的多回一些。
fn mend(n: &mut Npc, party: bool, si: bool, roll: &mut dyn FnMut(u32) -> u32) {
    let starving = party && n.props[FOOD] <= 9 && eats(si, n.shape);
    let (hp, max) = (n.props[HEALTH], n.props[STRENGTH]);
    if flagged(n, DEAD) || flagged(n, POISONED) || (starving && hp > 0) || hp >= max || max <= 0 {
        return;
    }
    let gain = if max >= 3 && !starving && n.schedule_type == SLEEP_SCHEDULE { 1 + i64::from(roll((max / 3).min(1000) as u32)) } else { 1 };
    n.props[HEALTH] = (hp + gain).min(max);
}

/// 聖者每小時回法力。
fn restore_mana(n: &mut Npc, roll: &mut dyn FnMut(u32) -> u32) {
    let (mana, max) = (n.props[MANA], n.props[MAGIC]);
    if max <= 0 || mana >= max {
        return;
    }
    let gain = if max >= 3 { 1 + i64::from(roll((max / 3).min(1000) as u32)) } else { 1 };
    n.props[MANA] = (mana + gain).min(max);
}

/// 餓到這個程度時，這次要不要抱怨、講哪一組。
fn complaint(food: i64, roll: &mut dyn FnMut(u32) -> u32) -> Option<(usize, usize)> {
    match food {
        ..=0 => (roll(4) != 0).then_some(STARVING),
        1..=4 => (roll(3) != 0).then_some(NEED_FOOD),
        5..=9 => (roll(2) != 0).then_some(HUNGRY),
        _ => None,
    }
}

/// 聖者和隊員。
fn in_party(i: usize, n: &Npc) -> bool {
    !n.unused && n.shape != 0 && (i == 0 || n.follow)
}

impl GameView {
    pub(super) fn hunger_tick(&mut self, cx: &mut Context<Self>) {
        self.hunger.ticks = self.hunger.ticks.wrapping_add(1);
        let t = self.hunger.ticks;
        if t.is_multiple_of(HOUR_TICKS) {
            self.pass_hour(cx);
        }
        if t.is_multiple_of(PANG_TICKS) {
            self.pangs(cx);
            // 和喊餓一樣是一個遊戲分鐘一次。
            self.cold_tick(cx);
        }
    }

    /// 過了一小時：回血、回法力，隊伍消耗食物。
    fn pass_hour(&mut self, cx: &mut Context<Self>) {
        let si = self.is_si;
        let count = self.data.as_ref().map_or(0, |l| l.map.npcs.len());
        for i in 0..count {
            let mut rolls = [(); 2].map(|_| self.rand(1 << 16)).into_iter();
            let mut roll = |n: u32| rolls.next().unwrap_or(0) % n.max(1);
            let eaten = i64::from(self.rand(4));
            let Some((num, shape)) = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(i)).map(|n| (n.num, n.shape)) else { continue };
            let cold = self.freezing(num, shape, cx);
            let Ok(l) = &mut self.data else { return };
            let Some(n) = l.map.npcs.get_mut(i).filter(|n| !n.unused && n.shape != 0) else { continue };
            let party = in_party(i, n);
            // 凍著的隊員不回血也不回法力（Exult `mend_wounds`）。
            let cold = party && cold;
            if !cold {
                mend(n, party, si, &mut roll);
            }
            if i == 0 && !cold {
                restore_mana(n, &mut roll);
            }
            if !party || !eats(si, n.shape) {
                continue;
            }
            n.props[FOOD] = (n.props[FOOD] - eaten).max(0);
            if !(flagged(n, ASLEEP) || flagged(n, PARALYZED) || flagged(n, DEAD)) {
                let food = n.props[FOOD];
                self.complain(i, food);
            }
        }
        self.dirty = true;
    }

    fn complain(&mut self, i: usize, food: i64) {
        let mut die = self.rand(12);
        // 12 是 2、3、4 的公倍數，一顆骰子就夠。
        if let Some(lines) = complaint(food, &mut |n| std::mem::take(&mut die) % n.max(1)) {
            self.shout(i, lines);
        }
    }

    /// 挨餓的隊員偶爾喊餓；完全沒食物會掉血。
    fn pangs(&mut self, cx: &mut Context<Self>) {
        let si = self.is_si;
        let hungry: Vec<(usize, i64)> = match &self.data {
            Ok(l) => l
                .map
                .npcs
                .iter()
                .enumerate()
                .filter(|&(i, n)| in_party(i, n) && eats(si, n.shape) && n.props[FOOD] <= 9 && !n.knocked_out() && !flagged(n, DEAD))
                .map(|(i, n)| (i, n.props[FOOD]))
                .collect(),
            Err(_) => return,
        };
        for (i, food) in hungry {
            if self.rand(3) == 0 {
                self.complain(i, food);
            }
            if food > 0 || self.rand(5) >= 2 {
                continue;
            }
            let Ok(l) = &mut self.data else { return };
            // 無敵的人照樣喊餓，但不扣血（Exult `reduce_health` 直接返回）。
            let Some(n) = l.map.npcs.get_mut(i).filter(|n| !n.invulnerable) else { continue };
            n.props[HEALTH] -= 1;
            let dying = n.is_dying();
            self.dirty = true;
            // Exult `starvation_damage`（3）：喊痛、閃紅，不流血。
            self.wounded(i, 1, 3);
            // 聖者的死亡由 `check_avatar_death` 處理。
            if dying && i != 0 {
                self.bury(i, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexult_data::map::WorldMap;

    fn npc(map: &mut WorldMap) -> Option<&mut Npc> {
        let num = map.spawn_monster(String::new(), 1, 0, (1, 1, 0), 0, &Default::default());
        let n = map.npcs.get_mut(num)?;
        n.props = [30, 10, 10, 5, 10, 0, 30, 0, 0, 20];
        Some(n)
    }

    #[test]
    fn wounds_mend_unless_poisoned_or_starving() {
        let mut map = WorldMap::default();
        let Some(n) = npc(&mut map) else { return };
        let mut top = |k: u32| k - 1;
        mend(n, true, false, &mut top);
        assert_eq!(n.props[HEALTH], 6);
        n.schedule_type = SLEEP_SCHEDULE;
        mend(n, true, false, &mut top);
        assert_eq!(n.props[HEALTH], 16, "睡覺回得多");
        n.props[FOOD] = 9;
        mend(n, true, false, &mut top);
        assert_eq!(n.props[HEALTH], 16, "隊員挨餓不回");
        mend(n, false, false, &mut top);
        assert!(n.props[HEALTH] > 16, "外人不受食物影響");
        n.props[HEALTH] = 1;
        n.flags |= 1 << POISONED;
        mend(n, false, false, &mut top);
        assert_eq!(n.props[HEALTH], 1);
        restore_mana(n, &mut top);
        assert_eq!(n.props[MANA], 10);
    }

    #[test]
    fn complaints_get_stronger() {
        let mut yes = |_: u32| 1;
        assert_eq!(complaint(10, &mut yes), None);
        assert_eq!(complaint(9, &mut yes), Some(HUNGRY));
        assert_eq!(complaint(4, &mut yes), Some(NEED_FOOD));
        assert_eq!(complaint(0, &mut yes), Some(STARVING));
        assert_eq!(complaint(0, &mut |_| 0), None);
    }
}
