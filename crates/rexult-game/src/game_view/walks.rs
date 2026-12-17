//! usecode 的「走到定點再執行」：`path_run_usecode`、`si_path_run_usecode`、`set_path_failure`。

use super::scripts::{Call, Target};
use super::*;
use rexult_data::walk::Collision;

/// 走到（或走不到）之後要呼叫的函式與它的對象。
#[derive(Clone, Copy)]
pub(crate) struct Run {
    pub function: u16,
    pub target: Target,
    pub event: i64,
}

pub(crate) struct Walk {
    pub npc: usize,
    pub goal: (u16, u16),
    pub success: Option<Run>,
    pub failure: Option<Run>,
    /// `None` 表示還沒起步（要等同一批的 `move_object` 搬完）。
    pub ticks: Option<u32>,
    /// NPC 的路徑被別的事打斷（例如讓路給聖者）後重新尋路的次數。
    pub retries: u8,
}

/// 走了這麼多次 script 時間還沒到，就當作走不到（約兩分鐘）。
const GIVE_UP: u32 = 600;
/// 目的地站不上去時，往外找替代格子的範圍（Exult 的 `find_spot`）。
const SPOT: i32 = 3;
/// 聖者的目的格尋路失敗幾次就當作走不到（緊鄰一圈加指定格）。
const WALK_MISSES: usize = 9;
/// NPC 被打斷後最多重新尋路幾次（Exult 被擋住同樣會重試）。
const RETRIES: u8 = 3;

/// 走到了沒：`Some(true)` 到達、`Some(false)` 走不到、`None` 還在路上。
fn outcome(cur: (u16, u16), goal: (u16, u16), moving: bool, ticks: u32) -> Option<bool> {
    let near = rexult_data::map::dist(cur, goal) <= 1;
    if cur == goal || (near && !moving) {
        Some(true)
    } else if !moving || ticks > GIVE_UP {
        Some(false)
    } else {
        None
    }
}

/// 人已經站在這格：只有確實在目的地旁才算到了。隔著牆、門離目的地三格，不能當作抵達
/// （試煉的門在身後關上、走不回入口，要靠這個才會走到「走不到」的失敗事件）。
fn stays(at: (u16, u16), to: (u16, u16)) -> bool {
    rexult_data::map::dist(at, to) <= 1
}

/// 目的地本身，接著一圈一圈往外。目的地站得上去就只找緊鄰的一圈（被人站著、地上有東西）：走不到
/// 就是走不到，不能挑牆另一邊的格子充數；只有目的地被東西擋住（門、傢俱）時才放寬到三格。
fn spots(to: (u16, u16), wide: bool) -> impl Iterator<Item = (u16, u16)> {
    (0..=if wide { SPOT } else { 1 }).flat_map(move |r| {
        (-r..=r).flat_map(move |dy| (-r..=r).filter(move |dx| (*dx).abs().max(dy.abs()) == r).map(move |dx| (rexult_data::map::wrap(to.0 as i32 + dx), rexult_data::map::wrap(to.1 as i32 + dy))))
    })
}

/// usecode 指定的格子被別的東西佔著時（拉桿前面擺了桌子），要操作的物件旁邊、站得上去的
/// 格子優先：走到指定格的另一側會離物件太遠，usecode 只好一直叫人重走。指定格就是物件本身
/// （椅子、床）時照原本的順序。
fn beside_first(to: (u16, u16), item: Option<(u16, u16)>, open: impl Fn((u16, u16)) -> bool) -> Vec<(u16, u16)> {
    let mut all: Vec<_> = spots(to, true).collect();
    if let Some(item) = item.filter(|&i| i != to) {
        all.sort_by_key(|&g| !(rexult_data::map::dist(g, item) <= 1 && open(g)));
    }
    all
}

/// 聖者依序可以站的目的格。指定格被佔住時見 [`beside_first`]。
fn avatar_goals(col: &Collision, z: i32, to: (u16, u16), item: Option<(u16, u16)>) -> Vec<(u16, u16)> {
    let open = |g: (u16, u16)| !col.blocked(g.0.into(), g.1.into(), z);
    if open(to) {
        spots(to, false).collect()
    } else {
        beside_first(to, item, open)
    }
}

/// 第一個到得了的目的格。`path` 回傳走不走得到；走不到的尋路很貴，失敗幾次就放棄。
fn first_goal(goals: Vec<(u16, u16)>, from: (u16, u16), to: (u16, u16), mut path: impl FnMut((u16, u16)) -> bool) -> Option<(u16, u16)> {
    let mut misses = 0;
    for g in goals {
        if g == from {
            if stays(from, to) {
                return Some(g);
            }
        } else if path(g) {
            return Some(g);
        } else {
            misses += 1;
            if misses >= WALK_MISSES {
                break;
            }
        }
    }
    None
}

impl GameView {
    /// 給 usecode 用的「聖者走不走得到」，和實際起步用同一套規則。
    pub(super) fn reach_check(&self) -> Option<rexult_data::vm::Reach> {
        let l = self.data.as_ref().ok()?;
        let a = l.map.npcs.first()?;
        let col = l.col.clone();
        let avoid = l.map.door_path_blocks(&l.infos, (a.cur.0, a.cur.1, a.tz), 64);
        let z = a.tz as i32;
        let tile = |p: (i64, i64, i64)| (rexult_data::map::wrap(p.0 as i32), rexult_data::map::wrap(p.1 as i32));
        Some(Box::new(move |from, to, item| {
            let (from, to) = (tile(from), tile(to));
            let goals = avatar_goals(&col, z, to, item.map(tile));
            first_goal(goals, from, to, |g| col.find_path_avoiding(from, g, z, z, 120_000, &avoid).is_some()).is_some()
        }))
    }

    /// 劇情正在帶著聖者走（這時「定住」不擋它）。
    pub(super) fn led(&self) -> bool {
        self.walks.iter().any(|w| w.npc == 0)
    }

    fn start_walk(&mut self, i: usize) -> Option<(u16, u16)> {
        let (npc, to) = (self.walks[i].npc, self.walks[i].goal);
        if npc == 0 {
            let from = self.avatar()?;
            self.path.clear();
            let z = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or(0, |a| a.tz as i32);
            let col = self.data.as_ref().ok().map(|l| l.col.clone())?;
            let item = match self.walks[i].success.map(|r| r.target) {
                Some(Target::Obj { x, y, .. }) => Some((x, y)),
                _ => None,
            };
            let goals = avatar_goals(&col, z, to, item);
            return first_goal(goals, from, to, |g| self.walk_to(g));
        }
        let Ok(l) = &mut self.data else { return None };
        let col = l.col.clone();
        let n = l.map.npcs.get_mut(npc).filter(|n| !n.unused)?;
        let wide = col.blocked(to.0.into(), to.1.into(), n.tz as i32);
        let (goal, mut path) = spots(to, wide).find_map(|g| if g == n.cur { stays(g, to).then(|| (g, Vec::new())) } else { col.find_path(n.cur, g, n.tz as i32, 20_000).map(|p| (g, p)) })?;
        path.reverse();
        n.hold();
        n.path = path;
        n.path_goal = Some(goal);
        Some(goal)
    }

    /// 起步：同一批 usecode 的搬動做完後呼叫。
    pub(super) fn start_walks(&mut self) {
        let mut i = 0;
        while i < self.walks.len() {
            if self.walks[i].ticks.is_some() {
                i += 1;
                continue;
            }
            match self.start_walk(i) {
                Some(goal) => {
                    self.walks[i].goal = goal;
                    self.walks[i].ticks = Some(0);
                    i += 1;
                }
                None => {
                    let w = self.walks.remove(i);
                    self.release(w.npc);
                    self.call_after_walk(w.failure);
                }
            }
        }
    }

    pub(super) fn walk_tick(&mut self) {
        // 不經過死亡結算那條路排進來的，在這裡起步。
        if self.moves.is_empty() {
            self.start_walks();
        }
        let mut i = 0;
        while i < self.walks.len() {
            let w = &self.walks[i];
            let Some(ticks) = w.ticks else {
                i += 1;
                continue;
            };
            let (npc, goal) = (w.npc, w.goal);
            let state = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(npc)).filter(|n| !n.unused).map(|n| (n.cur, if npc == 0 { !self.path.is_empty() } else { !n.path.is_empty() }));
            let done = match state {
                Some((cur, moving)) => outcome(cur, goal, moving, ticks),
                None => Some(false),
            };
            // 聖者的路徑斷掉多半是玩家改走別處，不替他重找。
            if done == Some(false) && npc != 0 && w.retries < RETRIES && ticks <= GIVE_UP && self.start_walk(i).is_some() {
                self.walks[i].retries += 1;
                i += 1;
                continue;
            }
            match done {
                Some(arrived) => {
                    let w = self.walks.remove(i);
                    self.release(w.npc);
                    self.call_after_walk(if arrived { w.success } else { w.failure });
                }
                None => {
                    self.walks[i].ticks = Some(ticks + 1);
                    i += 1;
                }
            }
        }
    }

    /// 走完（或放棄）後放開 NPC，讓日程接手；原本就在等待的照舊留在原地。
    fn release(&mut self, npc: usize) {
        if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.get_mut(npc)) {
            n.held = n.action == Some(15);
        }
    }

    fn call_after_walk(&mut self, run: Option<Run>) {
        let Some(Run { function, target, event }) = run else { return };
        let call = match target {
            Target::Npc(n) => {
                let Some(m) = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(n)) else { return };
                Call { function, at: (m.cur.0, m.cur.1, m.tz), shape: m.shape, frame: m.frame, event, npc: Some(n) }
            }
            Target::Obj { x, y, z, shape } => Call { function, at: (x, y, z), shape, frame: 0, event, npc: None },
            Target::Virtual { x, y, z, shape, frame } => Call { function, at: (x, y, z), shape, frame, event, npc: None },
            // 身上的東西不會走路。
            Target::Carried(_) => return,
        };
        self.calls.push(call);
    }
}

#[cfg(test)]
mod tests {
    use super::{beside_first, first_goal, outcome, spots, GIVE_UP, WALK_MISSES};

    #[test]
    fn unreachable_goals_are_given_up_quickly() {
        let mut tried = 0;
        let found = first_goal(spots((10, 10), true).collect(), (0, 0), (10, 10), |_| {
            tried += 1;
            false
        });
        assert_eq!((found, tried), (None, WALK_MISSES));
        // 已經站在目的地旁就算到了，不必尋路。
        assert_eq!(first_goal(vec![(10, 11)], (10, 11), (10, 10), |_| false), Some((10, 11)));
    }

    #[test]
    fn a_blocked_spot_is_replaced_by_one_next_to_the_item() {
        // 蛇島 Fawn 牢房：指定格 (9,14) 是桌子，拉桿在 (8,13)，只有北側那一排碰得到。
        let open = |g: (u16, u16)| g.1 == 12 || g.1 == 15;
        let first = beside_first((9, 14), Some((8, 13)), open)[0];
        assert_eq!(first.1, 12);
        // 指定格就是物件本身：順序不變。
        assert_eq!(beside_first((9, 14), Some((9, 14)), open), spots((9, 14), true).collect::<Vec<_>>());
    }

    #[test]
    fn walk_outcomes() {
        assert_eq!(outcome((5, 5), (5, 5), true, 0), Some(true));
        assert_eq!(outcome((4, 5), (5, 5), true, 0), None);
        assert_eq!(outcome((4, 5), (5, 5), false, 0), Some(true));
        assert_eq!(outcome((1, 5), (5, 5), false, 0), Some(false));
        assert_eq!(outcome((1, 5), (5, 5), true, GIVE_UP + 1), Some(false));
        assert_eq!(spots((10, 10), true).next(), Some((10, 10)));
        assert_eq!(spots((10, 10), false).count(), 9);
        assert_eq!(spots((10, 10), true).count(), 49);
    }
}
