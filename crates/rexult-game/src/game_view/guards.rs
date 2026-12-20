//! 偷竊與衛兵（Exult `Game_window::theft`／`call_guards`／`stop_arresting`）。

use super::*;

/// Exult `Schedule::arrest_avatar`：走到聖者面前盤問。
pub(super) const ARREST: u8 = 34;
/// 衛兵盤問聖者的 usecode（Exult `ArrestUsecode`）。
const ARREST_USECODE: u16 = 0x625;

/// `TEXT.FLX` 0x400 起的喊話（Exult `items.h`）。
const NEED_HELP: (usize, usize) = (0x30, 0x33);
const CALL_GUARDS_THEFT: (usize, usize) = (0x3c, 0x3e);
const CALL_GUARDS: (usize, usize) = (0x6c, 0x6d);
const THEFT: (usize, usize) = (0x6e, 0x70);
const INVIS_THEFT: (usize, usize) = (0x85, 0x87);
const HEARD: (usize, usize) = (0x95, 0x95);

const CALL_POLICE: (usize, usize) = (0x69, 0x6d);
/// 兩次呼救之間至少隔多久（Exult `fight_back`），免得衛兵越叫越多。
const CRY_PAUSE: std::time::Duration = std::time::Duration::from_secs(10);

/// 打這個人算不算欺負人：陣營中立、不是隊員。善良的不還手，邪惡和混亂的本來就在打。
fn bullied(n: &rexult_data::state::Npc) -> bool {
    !n.unused && n.shape != 0 && !n.follow && n.alignment == 0
}

/// 懂事的（Exult `is_sentient`）：會呼救、叫衛兵。
fn sentient(n: &rexult_data::state::Npc) -> bool {
    n.props[2] > 5
}

/// 在同一個 chunk 裡被抓到幾次了。
#[derive(Default)]
pub(super) struct Theft {
    chunk: (u16, u16),
    warnings: u32,
}

/// 當地的衛兵外形；蛇島有些地方沒有衛兵。
fn guard_shape(is_si: bool, (x, y): (u16, u16)) -> Option<u16> {
    if !is_si {
        return Some(0x3b2);
    }
    let within = |x0, y0, x1, y1| x >= x0 && x < x1 && y >= y0 && y < y1;
    if within(2054, 1698, 2590, 2387) {
        Some(0x103)
    } else if within(895, 1604, 1173, 1960) {
        Some(0x17d)
    } else if within(670, 2430, 1135, 2800) {
        Some(0xe4)
    } else {
        None
    }
}

/// 八方向：0 = 北，順時針。
fn direction(dx: i32, dy: i32) -> u8 {
    let turns = (dx as f32).atan2(-dy as f32) / std::f32::consts::FRAC_PI_4;
    (turns.round() as i32).rem_euclid(8) as u8
}

/// 面向 `facing` 的人看不看得到 `toward` 方向（背後三個方向看不到）。
fn sees(facing: u8, toward: u8) -> bool {
    let diff = (toward + 8 - facing) % 8;
    !(3..=5).contains(&diff)
}

impl GameView {
    /// 附近最近、面向聖者的路人；第二個值是最近的沒看到的人。
    fn find_witness(&self) -> (Option<usize>, Option<usize>) {
        let Ok(l) = &self.data else { return (None, None) };
        let Some(av) = l.map.npcs.first() else { return (None, None) };
        // (距離, NPC 索引)
        let mut seen: Option<(i32, usize)> = None;
        let mut unseen: Option<(i32, usize)> = None;
        for (i, n) in l.map.npcs.iter().enumerate().skip(1) {
            // 智力 6 以上才算懂事（Exult `is_sentient`）；睡著、死亡、麻痺的不算。
            if n.unused || n.shape == 0 || n.follow || n.alignment != 0 || n.props[2] <= 5 || n.knocked_out() || n.flags & (1 << 1 | 1 << 4 | 1 << 7) != 0 {
                continue;
            }
            let (dx, dy) = (rexult_data::map::delta(n.cur.0.into(), av.cur.0.into()), rexult_data::map::delta(n.cur.1.into(), av.cur.1.into()));
            let dist = dx.abs().max(dy.abs());
            if dist > 12 || av.tz / 5 != n.tz / 5 {
                continue;
            }
            if dist > 1 && l.col.find_path_to(n.cur, av.cur, n.tz as i32, av.tz as i32, 2_000).is_none_or(|p| p.iter().any(|t| self.closed_doors.contains(t))) {
                continue;
            }
            let facing = match n.facing {
                48 => 2,
                16 => 4,
                32 => 6,
                _ => 0,
            };
            let best = if sees(facing, direction(dx, dy)) { &mut seen } else { &mut unseen };
            if best.is_none_or(|b| dist < b.0) {
                *best = Some((dist, i));
            }
        }
        (seen.map(|b| b.1), unseen.map(|b| b.1))
    }

    /// 讓 `npc` 喊 `range` 裡的一句。
    /// 傳道與端盤子的人偶爾講話（Exult `Preach_schedule`／`Waiter_schedule` 的台詞）。
    pub(super) fn schedule_chatter(&mut self) {
        if self.rand(40) != 0 {
            return;
        }
        let Ok(l) = &self.data else { return };
        let Some(at) = l.map.npcs.first().map(|a| a.cur) else { return };
        let speaker = l.map.npcs.iter().enumerate().skip(1).find_map(|(i, n)| {
            let lines = match n.action {
                Some(28) => (0x03, 0x07),
                Some(23) => (0x1b, 0x1f),
                _ => return None,
            };
            (!n.unused && !n.follow && (rexult_data::map::dist(n.cur, at) as u16) <= 10).then_some((i, lines))
        });
        if let Some((i, lines)) = speaker {
            self.shout(i, lines);
        }
    }

    pub(super) fn shout(&mut self, npc: usize, (first, last): (usize, usize)) {
        let i = first + self.rand((last - first + 1) as u32) as usize;
        let Ok(l) = &self.data else { return };
        let text = self.name_override.get(&(0x400 + i)).or_else(|| l.messages.get(i)).map(|t| t.trim_matches(['@', ' ']).to_string()).unwrap_or_default();
        self.add_label(LabelAt::Npc(npc), text);
    }

    /// 聖者拿了別人的東西（Exult `Game_window::theft`）：先警告幾次，再叫衛兵。
    pub(super) fn theft(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some(av) = l.map.npcs.first() else { return };
        let chunk = (av.cur.0 / 16, av.cur.1 / 16);
        let (at, invisible) = (av.cur, av.flags & 1 != 0);
        if self.theft.chunk != chunk {
            self.theft = Theft { chunk, warnings: 0 };
        }
        let (witness, closest) = self.find_witness();
        let Some(w) = witness else {
            if let Some(n) = closest.filter(|_| self.rand(2) == 0) {
                self.shout(n, HEARD);
            }
            return;
        };
        if invisible {
            self.shout(w, INVIS_THEFT);
            return;
        }
        // 轉過來看著聖者。
        if let Ok(l) = &mut self.data {
            let r = &l.renderer;
            if let Some(n) = l.map.npcs.get_mut(w) {
                let dir = direction(rexult_data::map::delta(n.cur.0.into(), at.0.into()), rexult_data::map::delta(n.cur.1.into(), at.1.into()));
                n.facing = [0, 48, 48, 16, 16, 32, 32, 0][dir as usize & 7];
                n.stand(&|s, f| r.has_frame(s, f));
                // 沒在打架就改成盯人（Exult 把目擊者換成 hound 日程，直到下一個時段）。
                if !matches!(n.action, Some(0 | 9)) {
                    n.action = Some(9);
                    n.roam = None;
                    n.path.clear();
                    n.path_goal = None;
                }
                l.map.sync_npc_objects();
            }
        }
        self.theft.warnings += 1;
        if self.theft.warnings < 2 + self.rand(3) {
            self.shout(w, THEFT);
            return;
        }
        self.close_all();
        self.call_guards(Some(w), true, cx);
    }

    /// 聖者動手打人（Exult `Actor::fight_back`）：中立的人還手；懂事的人（或看到的路人）
    /// 呼救，叫來衛兵和附近的人一起打。
    pub(super) fn provoke(&mut self, victim: usize, cx: &mut Context<Self>) {
        let luck = self.rand(10);
        let repeat = self.rand(20);
        let Ok(l) = &mut self.data else { return };
        let Some(n) = l.map.npcs.get_mut(victim).filter(|n| bullied(n)) else { return };
        n.opponent = Some(0);
        // 盤問中的衛兵挨打就不盤問了。
        if n.action == Some(ARREST) {
            (n.action, n.schedule_type, n.alignment) = (Some(0), 0, 3);
        }
        if !sentient(n) {
            return;
        }
        // 挨打的人自己喊；喊不出來就看附近有沒有目擊者（沒看到的人偶爾聽得見）。
        let able = !n.is_dying() && !n.knocked_out() && n.flags & (1 << 1 | 1 << 7) == 0;
        let witness = if able {
            Some(victim)
        } else {
            let (seen, unseen) = self.find_witness();
            seen.or_else(|| unseen.filter(|_| luck == 0))
        };
        let Some(witness) = witness else { return };
        if self.last_cry.is_some_and(|t| t.elapsed() < CRY_PAUSE) && repeat != 0 {
            return;
        }
        self.last_cry = Some(crate::clock::Instant::now());
        let Ok(l) = &self.data else { return };
        let Some((at, az)) = l.map.npcs.first().map(|a| (a.cur, a.tz)) else { return };
        let dungeon = l.map.in_dungeon(if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate }, &l.infos, (at.0, at.1, az));
        match guard_shape(self.is_si, at).filter(|_| !dungeon) {
            Some(shape) => {
                self.shout(witness, CALL_POLICE);
                let count = 1 + self.rand(2);
                for num in self.spawn_guards(shape, count, at, az) {
                    let Ok(l) = &mut self.data else { return };
                    if let Some(g) = l.map.npcs.get_mut(num) {
                        (g.alignment, g.opponent) = (3, Some(0));
                    }
                }
            }
            None => self.shout(witness, NEED_HELP),
        }
        self.attack_avatar();
        self.dirty = true;
        cx.notify();
    }

    /// 在聖者附近生出 `count` 個衛兵，回傳他們的編號。
    fn spawn_guards(&mut self, shape: u16, count: u32, at: (u16, u16), az: u8) -> Vec<usize> {
        let mut spawned = Vec::new();
        for _ in 0..count {
            let Some(spot) = self.guard_spot(at, az) else { break };
            let Ok(l) = &mut self.data else { break };
            if l.map.npcs.len() > 400 {
                break;
            }
            let info = l.monsters.get(&shape).copied().unwrap_or_default();
            spawned.push(monsters::spawn_with_gear(l, &mut self.rng, shape, 0, spot, 0, &info));
            l.map.sync_npc_objects();
        }
        spawned
    }

    /// 叫衛兵（Exult `call_guards`）；當地沒有衛兵就讓路人自己動手。
    pub(super) fn call_guards(&mut self, witness: Option<usize>, theft: bool, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some((at, az)) = l.map.npcs.first().map(|a| (a.cur, a.tz)) else { return };
        // 地城裡沒有人管（Exult `call_guards` 直接返回）。
        if l.map.in_dungeon(if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate }, &l.infos, (at.0, at.1, az)) {
            return;
        }
        let shape = guard_shape(self.is_si, at);
        if let Some(w) = witness.or_else(|| self.find_witness().0) {
            let lines = match shape {
                None => NEED_HELP,
                Some(_) if theft => CALL_GUARDS_THEFT,
                Some(_) => CALL_GUARDS,
            };
            self.shout(w, lines);
        }
        let Some(shape) = shape else {
            self.attack_avatar();
            return;
        };
        let count = 1 + self.rand(3);
        for num in self.spawn_guards(shape, count, at, az) {
            let Ok(l) = &mut self.data else { return };
            if let Some(n) = l.map.npcs.get_mut(num) {
                n.schedule_type = ARREST;
                n.action = Some(ARREST);
            }
        }
        self.dirty = true;
        cx.notify();
    }

    /// 衛兵出現的地方：盡量在畫面外、走得到聖者身邊；室內找不到就退到近處。
    fn guard_spot(&mut self, at: (u16, u16), z: u8) -> Option<(u16, u16, u8)> {
        self.spot_around(at, z, &[22, 18, 14, 10, 6])
    }

    /// 在聖者四周 `radii` 這些距離上找走得到聖者身邊的空位。
    pub(super) fn spot_around(&mut self, at: (u16, u16), z: u8, radii: &[i32]) -> Option<(u16, u16, u8)> {
        let turn = self.rand(8) as i32;
        for &radius in radii {
            for k in 0..8 {
                let (dx, dy) = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)][((k + turn) % 8) as usize];
                let target = (at.0 as i32 + dx * radius, at.1 as i32 + dy * radius);
                let Some(spot) = self.free_spot(target, z as i32, 2) else { continue };
                let Ok(l) = &self.data else { return None };
                let path = l.col.find_path_to((spot.0, spot.1), at, spot.2 as i32, z as i32, 4_000);
                if spot.2 / 5 == z / 5 && path.is_some_and(|p| p.iter().all(|t| !self.closed_doors.contains(t))) {
                    return Some(spot);
                }
            }
        }
        self.free_spot((at.0 as i32, at.1 as i32), z as i32, 5)
    }

    /// 盤問中的衛兵走到了：執行盤問的 usecode。
    pub(super) fn arrest(&mut self, i: usize, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.get(i) else { return };
        let call = scripts::Call { function: ARREST_USECODE, at: (n.cur.0, n.cur.1, n.tz), shape: n.shape, frame: n.frame, event: 1, npc: Some(i) };
        self.run_call(call, cx);
    }

    /// `stop_arresting`：附近盤問中的衛兵收手。
    pub(super) fn stop_arresting(&mut self) {
        let Ok(l) = &mut self.data else { return };
        let Some(at) = l.map.npcs.first().map(|a| a.cur) else { return };
        let Some(shape) = guard_shape(self.is_si, at) else { return };
        let r = &l.renderer;
        for n in l.map.npcs.iter_mut().skip(1) {
            if n.shape == shape && !n.follow && n.action == Some(ARREST) && (rexult_data::map::dist(n.cur, at) as u16) <= 20 {
                n.set_activity(12, &|s, f| r.has_frame(s, f));
                n.alignment = 0;
            }
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::{bullied, direction, guard_shape, sees};

    #[test]
    fn only_neutral_bystanders_count_as_bullied() {
        let mut map = rexult_data::map::WorldMap::default();
        let num = map.spawn_monster(String::new(), 1, 0, (1, 1, 0), 0, &Default::default());
        let Some(n) = map.npcs.get_mut(num) else { return };
        n.props[3] = 10;
        assert!(bullied(n));
        for alignment in [1, 2, 3] {
            n.alignment = alignment;
            assert!(!bullied(n));
        }
    }

    #[test]
    fn guards_depend_on_the_town() {
        assert_eq!(guard_shape(false, (0, 0)), Some(0x3b2));
        assert_eq!(guard_shape(true, (2054, 1698)), Some(0x103));
        assert_eq!(guard_shape(true, (900, 1700)), Some(0x17d));
        assert_eq!(guard_shape(true, (0, 0)), None);
    }

    #[test]
    fn people_see_ahead_and_to_the_sides() {
        assert_eq!(direction(0, -5), 0);
        assert_eq!(direction(5, 0), 2);
        assert_eq!(direction(-5, 5), 5);
        assert!(sees(0, 2) && sees(0, 6) && sees(6, 7));
        assert!(!sees(0, 4) && !sees(2, 6));
    }
}
