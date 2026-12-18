//! 巡邏行程（Exult `Patrol_schedule`）：依序走訪附近的路徑標記（shape 607），
//! 影格是順序編號，品質是到達後要做的事。

use crate::state::Npc;
use crate::walk::Collision;

/// 找下一個路徑標記的範圍。
const RANGE: i32 = 25;

/// 路徑標記。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathMark {
    pub pos: (u16, u16, u8),
    /// 順序編號（影格）。
    pub num: u8,
    pub quality: u8,
}

/// 一位 NPC 的巡邏進度。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Patrol {
    num: i32,
    dir: i32,
    /// 正走向的標記。
    target: Option<PathMark>,
    /// 品質旗標 64：一直重複最後一個標記。
    forever: bool,
    /// 在這個點附近閒逛（品質 6）。
    loiter: bool,
    /// 還要踱步幾趟（品質 9、10）與方向。
    paces: u8,
    horizontal: bool,
    /// 連續幾次找不到或走不到下一個標記。
    failures: u8,
    /// 放棄巡邏，改在原地閒逛（到換時段為止）。
    pub lost: bool,
    /// 剛走到要執行 usecode 的標記（品質 15）；由呼叫端取走。
    pub usecode: bool,
    /// 品質旗標 32：巡邏時留意敵人。
    pub seek: bool,
}

impl Default for Patrol {
    fn default() -> Self {
        Self { num: -1, dir: 1, target: None, forever: false, loiter: false, paces: 0, horizontal: false, failures: 0, lost: false, usecode: false, seek: false }
    }
}

fn distance(a: (u16, u16), b: (u16, u16)) -> i32 {
    crate::map::dist(a, b)
}

/// 連續失敗這麼多次就放棄巡邏。
const MAX_FAILURES: u8 = 4;
/// 尋路最多展開的節點數。
const BUDGET: usize = 4_000;

/// 走到 `to`（終點本身被擋也可以）。成功回傳 true。
fn walk(n: &mut Npc, col: &Collision, to: (u16, u16), z: u8) -> bool {
    if n.cur == to {
        return true;
    }
    let Some(mut p) = col.find_path_to(n.cur, to, n.tz as i32, z as i32, BUDGET) else { return false };
    p.reverse();
    n.path = p;
    n.path_goal = Some(to);
    true
}

impl Patrol {
    fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.lost = self.failures >= MAX_FAILURES;
    }
}

/// NPC 停下來時呼叫。回傳要歇幾個 tick；`pace` 為 true 時由呼叫端踱一趟。
pub(crate) fn step(n: &mut Npc, patrol: &mut Patrol, col: &Collision, marks: &[PathMark], rand: &mut dyn FnMut(u32) -> u32) -> (u8, Option<bool>) {
    if patrol.paces > 0 {
        patrol.paces -= 1;
        return (1, Some(patrol.horizontal));
    }
    if patrol.loiter {
        if rand(5) == 0 {
            patrol.loiter = false;
        } else if let Some(m) = patrol.target {
            let mut near = |c: u16| crate::map::wrap(c as i32 - 12 + rand(24) as i32);
            let to = (near(m.pos.0), near(m.pos.1));
            if col.lift_at(to.0 as i32, to.1 as i32, n.tz as i32, 3).is_some() {
                walk(n, col, to, m.pos.2);
            }
            return (rand(8) as u8, None);
        }
    }
    let floor = n.tz / 5;
    // 附近完全沒有路徑標記：直接改成閒逛（Exult 同樣如此）。
    if !marks.iter().any(|m| m.pos.2 / 5 == floor && distance(n.cur, (m.pos.0, m.pos.1)) <= RANGE) {
        patrol.lost = true;
        return (1, None);
    }
    let nearest = |num: i32| {
        marks.iter().filter(|m| m.num as i32 == num && m.pos.2 / 5 == floor).map(|m| (distance(n.cur, (m.pos.0, m.pos.1)), *m)).filter(|&(d, _)| d <= RANGE).min_by_key(|&(d, _)| d).map(|(_, m)| m)
    };
    let mut pause = 1;
    if let Some(m) = patrol.target.take() {
        if patrol.forever || distance(n.cur, (m.pos.0, m.pos.1)) < 2 {
            let q = m.quality;
            patrol.forever = q & 64 != 0 && q & 31 != 0;
            patrol.seek = q & 32 != 0;
            match q & 31 {
                25 if rand(2) == 0 => {}
                1 | 25 => (patrol.num, patrol.dir) = (-1, 1),
                2 => pause = 4,
                // 坐下、讀書。
                3 | 24 => pause = 20 + rand(40) as u8,
                // 跪拜、鞠躬。
                4 | 5 => pause = 28,
                16 | 17 => pause = 6,
                6 => {
                    patrol.loiter = true;
                    patrol.target = Some(m);
                    return (2, None);
                }
                // 向後轉。
                7 | 8 => {
                    n.facing = match n.facing {
                        0 => 16,
                        16 => 0,
                        32 => 48,
                        _ => 32,
                    };
                    pause = 6;
                }
                9 | 10 => {
                    patrol.paces = 6;
                    patrol.horizontal = q & 1 != 0;
                    return (2, None);
                }
                11 if rand(2) == 0 => patrol.dir = -patrol.dir,
                12 if rand(2) == 0 => patrol.num += patrol.dir,
                // 執行自己的 usecode（事件 0）：蛇島開場靠這個把聖者搬上船。
                15 => {
                    patrol.usecode = true;
                    pause = 3;
                }
                // 揮動武器、敲打。
                13 | 22 | 23 => pause = 8,
                _ => {}
            }
        } else {
            // 還沒走到（被擋住）：再走一次。
            patrol.target = Some(m);
            let to = (m.pos.0, m.pos.1);
            if !walk(n, col, to, m.pos.2) {
                patrol.target = None;
                patrol.failed();
            }
            return (4, None);
        }
    }
    if !patrol.forever {
        patrol.num += patrol.dir;
    }
    if patrol.num <= 0 && patrol.dir < 0 {
        (patrol.num, patrol.dir) = (0, 1);
    }
    match nearest(patrol.num.max(0)) {
        Some(m) => {
            if walk(n, col, (m.pos.0, m.pos.1), m.pos.2) {
                patrol.target = Some(m);
                patrol.failures = 0;
                (pause, None)
            } else {
                // 走不到：等一下再找下一個。
                patrol.failed();
                (8, None)
            }
        }
        // 到底了就掉頭。
        None => {
            patrol.dir = -patrol.dir;
            patrol.num += patrol.dir;
            patrol.failed();
            (pause.max(2), None)
        }
    }
}
