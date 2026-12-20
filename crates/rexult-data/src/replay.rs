//! 模擬層的錄製與重播：把一段「從某個時段開始、聖者站在哪、第幾個 tick 換時段或搬動聖者」的腳本，
//! 配上固定的亂數種子，在原版資料上確定性地跑世界（NPC 日程、走動、日程活動、家具對位），
//! 每隔一段 tick 把世界狀態壓成一個雜湊。同樣的腳本與資料，雜湊序列一定一樣；
//! 改了規則之後再跑一次，雜湊變了就表示行為變了（有意的就重新取得基準，無意的就是退步）。
//!
//! 腳本是純文字，每行一個指令（`#` 開頭是註解）：
//! ```text
//! seed 7          亂數種子
//! slot 3          起始時段（0–7）
//! avatar 1000 500 聖者起始位置
//! ticks 2000      總共跑幾個 tick（每個 tick 約 0.2 秒）
//! every 250       每幾個 tick 記一次雜湊
//! at 600 slot 4   第 600 個 tick 換到時段 4
//! at 900 avatar 1010 520   第 900 個 tick 把聖者搬到這裡
//! at 500 hurt 6           聖者 20 格內的 NPC 各扣 6 點血（最少留 1）
//! at 500 activity 23      聖者 20 格內的 NPC 改做日程活動 23
//! at 500 doors open       聖者 20 格內的門全部打開（`close` 是關上，上鎖的不動）
//! ```
//! 只模擬 `rexult-data` 這一層；視窗、輸入事件、戰鬥與 usecode 對話不在裡面。

use crate::game::GameDir;
use crate::map::{ObjKind, ShapeInfos, WorldMap};
use crate::{fmt_err, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Slot(u8),
    Avatar(u16, u16),
    /// 聖者附近的 NPC 各扣這麼多血。
    Hurt(i64),
    /// 聖者附近的 NPC 改做這個日程活動。
    Activity(u8),
    /// 聖者附近的門全部開（`true`）或關。
    Doors(bool),
}

/// 「聖者附近」的範圍（格）。
const NEAR: i32 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub seed: u64,
    pub slot: u8,
    pub avatar: Option<(u16, u16)>,
    pub ticks: u32,
    pub every: u32,
    pub events: Vec<(u32, Command)>,
}

impl Script {
    pub fn parse(text: &str) -> Result<Self> {
        let mut s = Script { seed: 1, slot: 3, avatar: None, ticks: 1000, every: 250, events: Vec::new() };
        for (no, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let w: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| -> Result<u32> { w.get(i).and_then(|t| t.parse().ok()).map_or_else(|| fmt_err("腳本", format!("第 {} 行：{line} 缺數字", no + 1)), Ok) };
            let cmd = |i: usize| -> Result<Command> {
                match w.get(i).copied() {
                    Some("slot") => Ok(Command::Slot(num(i + 1)?.min(7) as u8)),
                    Some("avatar") => Ok(Command::Avatar(num(i + 1)? as u16, num(i + 2)? as u16)),
                    Some("hurt") => Ok(Command::Hurt(i64::from(num(i + 1)?))),
                    Some("activity") => Ok(Command::Activity(num(i + 1)?.min(255) as u8)),
                    Some("doors") => match w.get(i + 1).copied() {
                        Some("open") => Ok(Command::Doors(true)),
                        Some("close") => Ok(Command::Doors(false)),
                        _ => fmt_err("腳本", format!("第 {} 行：doors 要接 open 或 close", no + 1)),
                    },
                    _ => fmt_err("腳本", format!("第 {} 行：看不懂 {line}", no + 1)),
                }
            };
            match w[0] {
                "seed" => s.seed = u64::from(num(1)?),
                "slot" => s.slot = num(1)?.min(7) as u8,
                "avatar" => s.avatar = Some((num(1)? as u16, num(2)? as u16)),
                "ticks" => s.ticks = num(1)?,
                "every" => s.every = num(1)?.max(1),
                "at" => s.events.push((num(1)?, cmd(2)?)),
                _ => return fmt_err("腳本", format!("第 {} 行：看不懂 {line}", no + 1)),
            }
        }
        s.events.sort_by_key(|e| e.0);
        Ok(s)
    }
}

/// FNV-1a。
struct Hash(u64);

impl Hash {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn put(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// 世界目前的狀態雜湊：每位 NPC 的位置、影格、日程活動、血量、坐臥位置，以及所有可移動物件。
pub fn digest(map: &WorldMap) -> u64 {
    let mut h = Hash::new();
    for n in map.npcs.iter().filter(|n| !n.unused) {
        h.put(n.num as u64);
        h.put(u64::from(n.cur.0) | u64::from(n.cur.1) << 16 | u64::from(n.tz) << 32 | u64::from(n.frame) << 40 | u64::from(n.facing) << 48);
        h.put(n.action.map_or(255, u64::from));
        h.put(n.props[3] as u64);
        h.put(n.draw.map_or(u64::MAX, |d| u64::from(d.0) | u64::from(d.1) << 16 | u64::from(d.2) << 32));
        h.put(n.opponent.map_or(u64::MAX, |o| o as u64));
    }
    for o in map.objects.iter().flatten().filter(|o| o.kind != ObjKind::Npc) {
        h.put(u64::from(o.tx) | u64::from(o.ty) << 16 | u64::from(o.tz) << 32 | u64::from(o.frame) << 40 | u64::from(o.temporary) << 48);
        h.put(u64::from(o.shape));
    }
    h.0
}

/// 跑一遍腳本，回傳每個檢查點的 `(tick, 雜湊)`。最後一個 tick 一定會記。
pub fn run(game: &GameDir, script: &Script) -> Result<Vec<(u32, u64)>> {
    let infos = ShapeInfos::load(game)?;
    let mut m = WorldMap::load(game)?;
    m.add_initial_state(game, &infos)?;
    m.place_npcs(Some(script.slot));
    let col = crate::walk::Collision::build(&m, &infos);
    m.settle_heights(&col);
    let mut col = col;
    let mut closed = m.closed_door_tiles(&infos);
    let has = |_: u16, _: u8| true;
    let mut state = script.seed | 1;
    let mut rand = move |n: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % u64::from(n.max(1))) as u32
    };
    let mut at = script.avatar.or_else(|| m.npcs.first().map(|a| a.cur)).unwrap_or((0, 0));
    if let Some(a) = m.npcs.first_mut() {
        a.cur = at;
    }
    let mut out = Vec::new();
    let mut next = 0;
    for tick in 0..script.ticks {
        while let Some((_, cmd)) = script.events.get(next).filter(|e| e.0 <= tick) {
            match cmd {
                Command::Slot(slot) => {
                    m.step_npcs(*slot, 0, &col);
                }
                Command::Avatar(x, y) => {
                    at = (*x, *y);
                    if let Some(a) = m.npcs.first_mut() {
                        a.cur = at;
                    }
                }
                Command::Hurt(hp) => {
                    for n in m.npcs.iter_mut().skip(1).filter(|n| !n.unused && n.shape != 0 && crate::map::dist(n.cur, at) <= NEAR) {
                        n.props[3] = (n.props[3] - hp).max(1);
                    }
                }
                Command::Activity(kind) => {
                    for n in m.npcs.iter_mut().skip(1).filter(|n| !n.unused && n.shape != 0 && crate::map::dist(n.cur, at) <= NEAR) {
                        n.set_activity(*kind, &has);
                    }
                }
                Command::Doors(open) => {
                    for (ci, i) in m.doors_near(&infos, at.0, at.1, NEAR) {
                        let closed_now = WorldMap::door_is_closed(&m.objects[ci][i]);
                        if closed_now == *open {
                            m.toggle_door(ci, i);
                        }
                    }
                    col = crate::walk::Collision::build(&m, &infos);
                    closed = m.closed_door_tiles(&infos);
                }
            }
            next += 1;
        }
        m.roam_npcs(&col, &closed, at, &mut rand);
        m.advance_npcs(1, &col, &has);
        m.assign_furniture(&infos, &has);
        m.reshaped = false;
        m.practice_swings.clear();
        m.thefts.clear();
        if (tick + 1) % script.every == 0 || tick + 1 == script.ticks {
            out.push((tick + 1, digest(&m)));
        }
    }
    Ok(out)
}

/// 雜湊序列的文字形式（一行一個檢查點）。
pub fn render(trace: &[(u32, u64)]) -> String {
    trace.iter().map(|(t, h)| format!("{t} {h:016x}\n")).collect()
}

/// 和基準比較；一致回傳 `None`，不一致回傳第一個不同的檢查點說明。
pub fn compare(got: &[(u32, u64)], golden: &str) -> Option<String> {
    let want: Vec<&str> = golden.lines().filter(|l| !l.trim().is_empty()).collect();
    let have: Vec<String> = got.iter().map(|(t, h)| format!("{t} {h:016x}")).collect();
    if let Some(i) = (0..want.len().max(have.len())).find(|&i| want.get(i).copied() != have.get(i).map(String::as_str)) {
        return Some(format!("第 {} 個檢查點不同：基準 {}，這次 {}", i + 1, want.get(i).unwrap_or(&"（沒有）"), have.get(i).map_or("（沒有）", String::as_str)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_parse_and_reject_garbage() {
        let s = Script::parse("# 註解\nseed 9\nslot 2\navatar 10 20\nticks 500\nevery 100\nat 300 slot 5 # 換時段\nat 100 avatar 1 2\n").unwrap();
        assert_eq!((s.seed, s.slot, s.avatar, s.ticks, s.every), (9, 2, Some((10, 20)), 500, 100));
        assert_eq!(s.events, vec![(100, Command::Avatar(1, 2)), (300, Command::Slot(5))], "依 tick 排序");
        let t = Script::parse("at 5 hurt 3\nat 6 activity 23\nat 7 doors open\nat 8 doors close").unwrap();
        assert_eq!(t.events.iter().map(|e| e.1.clone()).collect::<Vec<_>>(), vec![Command::Hurt(3), Command::Activity(23), Command::Doors(true), Command::Doors(false)]);
        assert!(Script::parse("at 5 doors ajar").is_err());
        assert!(Script::parse("jump 3").is_err());
        assert!(Script::parse("at 5 dance").is_err());
        assert!(Script::parse("ticks").is_err());
    }

    #[test]
    fn traces_compare_line_by_line() {
        let trace = [(250, 0xabc), (500, 0xdef)];
        let text = render(&trace);
        assert_eq!(compare(&trace, &text), None);
        assert!(compare(&trace[..1], &text).unwrap().contains("第 2 個"));
        assert!(compare(&[(250, 0xabc), (500, 0xdee)], &text).unwrap().contains("第 2 個"));
    }
}
