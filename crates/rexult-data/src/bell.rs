//! 鈴聲呼叫（Exult `Schedule::try_respond_to_bell`，Exult 的增強功能）：玩家搖了櫃檯的鈴（shape 675 影格 20），
//! 30 格內同一層、在顧店（7）或當服務生（23）的人裡最近的一位放下手邊的事，走到鈴旁 3 格內，面向鈴站兩秒，
//! 再走回原來的位置繼續工作。同一時間每個人只應一次鈴。

use crate::forge::approach;
use crate::map::WorldMap;
use crate::state::facing_toward;
use crate::walk::Collision;
use std::collections::HashSet;

pub const BELL_SHAPE: u16 = 675;
pub const BELL_FRAME: u8 = 20;
/// 聽得到鈴的距離。
const EARSHOT: i32 = 30;
/// 走到離鈴幾格就算到了。
const ARRIVED: i32 = 3;
/// 站著等的 tick 數（兩秒）。
const LINGER: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Going,
    Waiting(u8),
    Returning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    bell: (u16, u16),
    back: (u16, u16),
    stage: Stage,
}

impl WorldMap {
    /// 有人搖了 `at` 的鈴；回傳應鈴的人。
    pub fn ring_bell(&mut self, at: (u16, u16, u8)) -> Option<usize> {
        let who = self
            .npcs
            .iter()
            .enumerate()
            .filter(|(i, n)| {
                !n.unused && n.shape != 0 && n.num != 0 && !n.follow && !n.scripted && !n.knocked_out() && matches!(n.action, Some(7 | 23)) && n.tz / 5 == at.2 / 5 && !self.bell_calls.contains_key(i)
            })
            .map(|(i, n)| (crate::map::dist(n.cur, (at.0, at.1)), i))
            .filter(|&(d, _)| d <= EARSHOT)
            .min()
            .map(|(_, i)| i)?;
        let n = self.npcs.get_mut(who)?;
        n.path.clear();
        n.path_goal = None;
        let back = n.cur;
        self.bell_calls.insert(who, Call { bell: (at.0, at.1), back, stage: Stage::Going });
        Some(who)
    }

    /// 應鈴的人：走過去、站一下、走回來。
    pub(crate) fn answer_bells(&mut self, col: &Collision, closed: &HashSet<(u16, u16)>) {
        let mut who: Vec<usize> = self.bell_calls.keys().copied().collect();
        who.sort_unstable();
        for i in who {
            let Some(mut c) = self.bell_calls.get(&i).copied() else { continue };
            let Some(n) = self.npcs.get_mut(i).filter(|n| !n.unused && !n.scripted && !n.knocked_out() && matches!(n.action, Some(7 | 23))) else {
                self.bell_calls.remove(&i);
                continue;
            };
            if n.path_goal.is_some_and(|g| g != n.cur) && !n.path.is_empty() {
                continue; // 還在走。
            }
            match c.stage {
                Stage::Going => {
                    if crate::map::dist(n.cur, c.bell) <= ARRIVED {
                        n.facing = facing_toward(n.cur, c.bell);
                        c.stage = Stage::Waiting(LINGER);
                    } else if !approach(n, col, closed, c.bell, (0, 0)) {
                        self.bell_calls.remove(&i); // 走不過去。
                        continue;
                    }
                }
                Stage::Waiting(left) => c.stage = if left <= 1 { Stage::Returning } else { Stage::Waiting(left - 1) },
                Stage::Returning => {
                    if crate::map::dist(n.cur, c.back) <= 2 || !approach(n, col, closed, c.back, (0, 0)) {
                        self.bell_calls.remove(&i);
                        continue;
                    }
                }
            }
            self.bell_calls.insert(i, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monsters::MonsterInfo;

    fn clerk(m: &mut WorldMap, at: (u16, u16), action: u8) -> usize {
        let i = m.spawn_monster(String::new(), 721, 0, (at.0, at.1, 0), 1, &MonsterInfo::default());
        m.npcs[i].num = i;
        m.npcs[i].action = Some(action);
        i
    }

    /// 最近的顧店或服務生去應鈴，走到鈴旁、站一下、回到原位；其他人不動。
    #[test]
    fn the_nearest_waiter_answers_the_bell_and_goes_back() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        clerk(&mut m, (0, 0), 0); // 0 號是聖者。
        let near = clerk(&mut m, (100, 100), 23);
        let far = clerk(&mut m, (100, 120), 7);
        let idle = clerk(&mut m, (101, 100), 12);
        assert_eq!(m.ring_bell((110, 100, 0)), Some(near), "閒晃的不算，最近的優先");
        assert_eq!(m.ring_bell((110, 100, 0)), Some(far), "第一位已經在應鈴，換下一位");
        assert_eq!(m.ring_bell((110, 100, 0)), None, "沒有人可應了");
        let _ = idle;
        let (col, closed) = (Collision::open(), HashSet::new());
        let mut seen_there = false;
        for _ in 0..300 {
            m.answer_bells(&col, &closed);
            m.advance_npcs(1, &col, &|_, _| true);
            seen_there |= crate::map::dist(m.npcs[near].cur, (110, 100)) <= ARRIVED;
            if m.bell_calls.is_empty() {
                break;
            }
        }
        assert!(seen_there, "走到鈴旁");
        assert!(m.bell_calls.is_empty(), "應完鈴就結束");
        assert!(crate::map::dist(m.npcs[near].cur, (100, 100)) <= 2, "回到原位");
    }

    #[test]
    fn nobody_in_earshot_means_nobody_answers() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        clerk(&mut m, (0, 0), 0);
        clerk(&mut m, (100, 100), 23);
        assert_eq!(m.ring_bell((200, 100, 0)), None);
        assert_eq!(m.ring_bell((100, 105, 5)), None, "不同樓層");
    }
}
