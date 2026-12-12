//! usecode 的「走到定點再執行」：`path_run_usecode`、`si_path_run_usecode`、`set_path_failure`。

use super::scripts::{Call, Target};
use super::*;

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
/// NPC 被打斷後最多重新尋路幾次（Exult 被擋住同樣會重試）。
const RETRIES: u8 = 3;

/// 走到了沒：`Some(true)` 到達、`Some(false)` 走不到、`None` 還在路上。
fn outcome(cur: (u16, u16), goal: (u16, u16), moving: bool, ticks: u32) -> Option<bool> {
    let near = (cur.0 as i32 - goal.0 as i32).abs().max((cur.1 as i32 - goal.1 as i32).abs()) <= 1;
    if cur == goal || (near && !moving) {
        Some(true)
    } else if !moving || ticks > GIVE_UP {
        Some(false)
    } else {
        None
    }
}

/// 目的地本身，接著一圈一圈往外。
fn spots(to: (u16, u16)) -> impl Iterator<Item = (u16, u16)> {
    (0..=SPOT).flat_map(move |r| {
        (-r..=r).flat_map(move |dy| (-r..=r).filter(move |dx| (*dx).abs().max(dy.abs()) == r).map(move |dx| ((to.0 as i32 + dx).clamp(0, 3071) as u16, (to.1 as i32 + dy).clamp(0, 3071) as u16)))
    })
}

impl GameView {
    /// 劇情正在帶著聖者走（這時「定住」不擋它）。
    pub(super) fn led(&self) -> bool {
        self.walks.iter().any(|w| w.npc == 0)
    }

    fn start_walk(&mut self, i: usize) -> Option<(u16, u16)> {
        let (npc, to) = (self.walks[i].npc, self.walks[i].goal);
        if npc == 0 {
            let from = self.avatar()?;
            self.pending_talk = None;
            self.path.clear();
            return spots(to).find(|&g| g == from || self.walk_to(g));
        }
        let Ok(l) = &mut self.data else { return None };
        let col = l.col.clone();
        let n = l.map.npcs.get_mut(npc).filter(|n| !n.unused)?;
        let (goal, mut path) = spots(to).find_map(|g| if g == n.cur { Some((g, Vec::new())) } else { col.find_path(n.cur, g, n.tz as i32, 20_000).map(|p| (g, p)) })?;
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
        };
        self.calls.push(call);
    }
}

#[cfg(test)]
mod tests {
    use super::{outcome, spots, GIVE_UP};

    #[test]
    fn walk_outcomes() {
        assert_eq!(outcome((5, 5), (5, 5), true, 0), Some(true));
        assert_eq!(outcome((4, 5), (5, 5), true, 0), None);
        assert_eq!(outcome((4, 5), (5, 5), false, 0), Some(true));
        assert_eq!(outcome((1, 5), (5, 5), false, 0), Some(false));
        assert_eq!(outcome((1, 5), (5, 5), true, GIVE_UP + 1), Some(false));
        assert_eq!(spots((10, 10)).next(), Some((10, 10)));
        assert_eq!(spots((10, 10)).count(), 49);
    }
}
