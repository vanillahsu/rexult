//! 蛋的啟動、孵化條件與事件（`EggEvent`、`moves_about` 與對應的 `WorldMap` 方法）。

use super::{Npc, CASTING_SHAPE};
use crate::egg::{CRITERIA_EXTERNAL, CRITERIA_SOMETHING_ON};
use crate::map::{WorldMap, CHUNKS_PER_SIDE};

/// 啟動蛋的結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EggEvent {
    /// 傳送主角到 `(x, y, z)`。
    Teleport(u16, u16, u8),
    /// 執行 usecode 函式 `fun`；`egg` 是蛋的位置與外形（當作 usecode 裡的 item）。
    Usecode { fun: u16, x: u16, y: u16, z: u8, shape: u16, frame: u8 },
    /// 怪物蛋孵化：原始的 data1/2/3 與位置（黑門／蛇島的解讀不同，由遊戲端處理）。
    Monster { data: (u16, u16, u16), x: u16, y: u16, z: u8 },
    /// 點唱機蛋：播放曲號 `track`。
    Music(u8),
    /// 音效蛋：播一次第幾號音效（只有蛇島地圖有）。
    Sfx(u8),
    /// 天氣蛋：種類（1 雪 2 雨 …）與持續分鐘數。
    Weather(u8, u8),
    /// 飛彈蛋（陷阱）開始運作；值是它在 `eggs` 的索引。
    Missile(usize),
    /// 語音蛋：念第 `track` 段語音；`at` 是蛋的位置。
    Voice { track: u8, x: u16, y: u16, z: u8 },
}

/// 怪物蛋指定的行程裡會讓怪物自己走動的（來回踱步、跳舞、耕作、顧店、採礦、跟隨、閒逛、漫遊、
/// 吃草、怕生、玩耍、巡邏）。
pub fn moves_about(schedule: u8) -> bool {
    matches!(schedule, 1 | 2 | 4 | 6 | 7 | 8 | 9 | 11 | 12 | 17 | 18 | 20 | 21 | 22 | 23 | 25 | 27 | 28 | 29 | 31)
}

impl WorldMap {
    /// 在 `(x, y, z)` 放一隻怪物（新增一個 NPC）；回傳它的編號。
    pub fn spawn_monster(&mut self, name: String, shape: u16, frame: u8, (x, y, z): (u16, u16, u8), alignment: u8, info: &crate::monsters::MonsterInfo) -> usize {
        let num = self.npcs.len();
        self.npcs.push(Npc {
            female: false,
            num,
            name,
            shape,
            frame,
            tx: x,
            ty: y,
            tz: z,
            home_z: z,
            usecode: 0,
            unused: false,
            schedule: Vec::new(),
            flags: 0,
            props: info.props(),
            schedule_type: 0,
            alignment,
            ident: 0,
            cur: (x, y),
            path: Vec::new(),
            path_goal: None,
            facing: 16,
            phase: 0,
            wait: 0,
            follow: false,
            scripted: false,
            held: false,
            led: false,
            roam: None,
            monster: true,
            opponent: None,
            swing: 0,
            strike: Vec::new(),
            attack_mode: 0,
            picked: None,
            invulnerable: false,
            beaten: false,
            items: Vec::new(),
            action: None,
            draw: None,
            in_hand: None,
            cast: 0,
            cast_age: 0,
            cast_shape: CASTING_SHAPE,
            protected: false,
            stood_up: false,
            bed: None,
        });
        num
    }

    /// 聖者從 `old` 走到 `new` 換了 chunk 後，移除離開周圍 5×5 chunk 的怪物（Exult 的怪物是暫時物件）。
    /// 編號 `base` 以後是怪物；只標成 `unused`，清單不縮短，別處記的編號才不會錯位。回傳移除的編號。
    pub fn cull_monsters(&mut self, base: usize, old: (u16, u16), new: (u16, u16)) -> Vec<usize> {
        let chunk = |v: u16| v as usize / 16 % CHUNKS_PER_SIDE;
        if (chunk(old.0), chunk(old.1)) == (chunk(new.0), chunk(new.1)) {
            return Vec::new();
        }
        // 世界是環狀的。
        let far = |a: u16, b: u16| {
            let d = chunk(a).abs_diff(chunk(b));
            d.min(CHUNKS_PER_SIDE - d) > 2
        };
        let mut gone = Vec::new();
        for (i, n) in self.npcs.iter_mut().enumerate().skip(base) {
            if n.monster && !n.unused && !n.follow && (far(n.cur.0, new.0) || far(n.cur.1, new.1)) {
                n.unused = true;
                gone.push(i);
            }
        }
        gone
    }

    /// 主角從 `from` 走到 `to`（含高度）之後檢查附近的蛋；回傳要處理的事件。
    /// `roll` 提供 1..=100 的亂數（機率判斷）。
    pub fn check_eggs(&mut self, to: (i32, i32, i32), from: (i32, i32), hour: i64, roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        self.check_eggs_except(&[], to, from, hour, roll)
    }

    /// 被傳送到 `to`：不論多遠都啟動那裡的蛋，但不再傳送一次、也不放音樂（Exult `try_all_eggs`）。
    pub fn check_eggs_arriving(&mut self, to: (i32, i32, i32), from: (i32, i32), hour: i64, roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        self.check_eggs_except(&[crate::egg::TYPE_JUKEBOX, crate::egg::TYPE_TELEPORT], to, from, hour, roll)
    }

    fn check_eggs_except(&mut self, skip: &[u8], to: (i32, i32, i32), from: (i32, i32), hour: i64, mut roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        let mut events = Vec::new();
        for i in 0..self.eggs.len() {
            let g = &self.eggs[i];
            // 離開範圍的蛋，若會自動重設就重新武裝。
            let inside = g.contains(to.0, to.1);
            if g.hatched && g.auto_reset && !g.once && !inside {
                self.eggs[i].hatched = false;
                continue;
            }
            if !inside && g.criteria != 3 {
                continue;
            }
            if skip.contains(&g.kind) || !g.is_active(to, from, hour) {
                continue;
            }
            if g.prob < 100 && roll() > g.prob {
                continue;
            }
            self.hatch(i, &mut events, &mut roll);
        }
        events
    }

    /// 一件東西放到 `at` 或從那裡拿起（Exult `something_on`）：踩不到、只認物品的機關。
    pub fn check_eggs_under(&mut self, (x, y, z): (i32, i32, i32), hour: i64, mut roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        let mut events = Vec::new();
        for i in 0..self.eggs.len() {
            let Some(g) = self.eggs.get(i) else { continue };
            let under = g.criteria == CRITERIA_SOMETHING_ON && (z - g.tz as i32) / 4 == 0 && g.contains(x, y);
            let spent = g.gone() || g.hatched && !g.auto_reset;
            let asleep = g.nocturnal && (5..21).contains(&hour);
            if under && !spent && !asleep && (g.prob >= 100 || roll() <= g.prob) {
                self.hatch(i, &mut events, &mut roll);
            }
        }
        // 傳送只帶得走隊伍，東西觸發的傳送蛋沒有作用。
        events.retain(|e| !matches!(e, EggEvent::Teleport(..)));
        events
    }

    /// 劇情把蛋拿掉（Exult `remove_this`）。
    pub fn remove_egg(&mut self, i: usize) {
        if let Some(g) = self.eggs.get_mut(i) {
            (g.removed, g.changed) = (true, true);
        }
    }

    /// `at` 上外形、影格相符、還在的蛋。
    pub fn egg_at(&self, at: (u16, u16, u8), shape: u16, frame: u8) -> Option<usize> {
        self.eggs.iter().position(|g| !g.gone() && (g.tx, g.ty, g.tz, g.shape, g.frame) == (at.0, at.1, at.2, shape, frame))
    }

    /// script 的 `set_egg` 指令。
    pub fn set_egg(&mut self, at: (u16, u16, u8), shape: u16, frame: u8, criteria: u8, distance: u8, infos: &crate::map::ShapeInfos) {
        if let Some(g) = self.eggs.iter_mut().find(|g| !g.gone() && (g.tx, g.ty, g.tz, g.shape, g.frame) == (at.0, at.1, at.2, shape, frame)) {
            g.set(criteria, distance, infos);
        }
    }

    /// script 的 `egg` 指令：啟動 `at` 上的怪物、飛彈或按鈕蛋（Exult `activate_egg`）。
    /// 不管啟動條件、機率；孵化過的也再孵，只孵一次的除外。
    pub fn activate_egg(&mut self, at: (u16, u16, u8), shape: u16, frame: u8, mut roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        let mut events = Vec::new();
        let found = self.eggs.iter().position(|g| !g.gone() && (g.tx, g.ty, g.tz, g.shape, g.frame) == (at.0, at.1, at.2, shape, frame) && matches!(g.kind, 1 | 6 | 10));
        if let Some(i) = found {
            self.hatch(i, &mut events, &mut roll);
        }
        events
    }

    /// 蛋 `i` 孵化（Exult `Egg_object::hatch_now`）。按鈕蛋會再孵化附近等外部啟動的蛋。
    pub(super) fn hatch(&mut self, i: usize, events: &mut Vec<EggEvent>, roll: &mut impl FnMut() -> u8) {
        let Some(g) = self.eggs.get_mut(i) else { return };
        g.hatched = true;
        let Some(g) = self.eggs.get(i) else { return };
        if let Some((x, y, z)) = g.teleport_dest(&self.eggs) {
            events.push(EggEvent::Teleport(x, y, z));
            return;
        }
        match g.kind {
            1 => events.push(EggEvent::Monster { data: (g.data1, g.data2, g.data3), x: g.tx, y: g.ty, z: g.tz }),
            2 => events.push(EggEvent::Music((g.data1 & 0xff) as u8)),
            3 => events.push(EggEvent::Sfx((g.data1 & 0xff) as u8)),
            6 => events.push(EggEvent::Missile(i)),
            4 => events.push(EggEvent::Voice { track: (g.data1 & 0xff) as u8, x: g.tx, y: g.ty, z: g.tz }),
            5 if g.data2 != 0 => events.push(EggEvent::Usecode { fun: g.data2, x: g.tx, y: g.ty, z: g.tz, shape: g.shape, frame: g.frame }),
            8 => events.push(EggEvent::Weather((g.data1 & 0xff) as u8, (g.data1 >> 8) as u8)),
            10 => {
                let (x, y, dist) = (g.tx, g.ty, g.data1 & 0xff);
                let wired: Vec<usize> = (0..self.eggs.len())
                    .filter(|&j| {
                        let e = &self.eggs[j];
                        j != i
                            && matches!(e.shape, 200 | 275)
                            && e.criteria == CRITERIA_EXTERNAL
                            && crate::map::delta(x.into(), e.tx.into()).unsigned_abs() <= u32::from(dist)
                            && crate::map::delta(y.into(), e.ty.into()).unsigned_abs() <= u32::from(dist)
                    })
                    .collect();
                for j in wired {
                    // 連鎖中可能已被別的按鈕蛋孵化過。
                    let Some(e) = self.eggs.get(j).filter(|e| !e.hatched && !e.removed) else { continue };
                    if e.prob >= 100 || roll() <= e.prob {
                        self.hatch(j, events, roll);
                    }
                }
            }
            _ => {}
        }
    }
}
