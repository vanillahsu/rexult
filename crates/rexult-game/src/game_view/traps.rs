//! 飛彈蛋（陷阱）：啟動後按間隔發射（Exult `Missile_launcher`）。

use super::*;
use rexult_data::combat;
use rexult_data::{field, trap};

/// 一座啟動中的陷阱：蛋的索引，以及離下一發還有幾個 tick。
pub(super) struct Trap {
    pub egg: usize,
    wait: u32,
}

/// 聖者離蛋超過這麼遠（大約畫面外）就先不發射。
const SIGHT: (u16, u16) = (30, 23);

impl GameView {
    pub(super) fn arm_trap(&mut self, egg: usize) {
        if !self.rt.traps.iter().any(|t| t.egg == egg) {
            self.rt.traps.push(Trap { egg, wait: 0 });
        }
    }

    /// 到時間的陷阱發射一發。
    pub(super) fn traps_tick(&mut self) {
        if self.rt.traps.is_empty() {
            return;
        }
        let mut traps = std::mem::take(&mut self.rt.traps);
        let rng = &mut self.rng;
        let mut roll = |n: u32| next(rng, n);
        let Ok(l) = &self.data else { return };
        traps.retain_mut(|t| {
            let Some(egg) = l.map.eggs.get(t.egg) else { return false };
            let Some(a) = l.map.npcs.first().map(|a| a.cur) else { return true };
            let (dx, dy) = (rexult_data::map::delta(egg.tx.into(), a.0.into()).unsigned_abs() as u16, rexult_data::map::delta(egg.ty.into(), a.1.into()).unsigned_abs() as u16);
            // 「隊伍／主角靠近」的陷阱在範圍內不斷發射；其他條件只射一發。
            let repeats = matches!(egg.criteria, 1 | 2);
            let weapon = l.shots.get(&egg.data1);
            let range = weapon.map_or(20, |s| s.range as i32);
            if repeats && (dx > SIGHT.0 || dy > SIGHT.1 || dx.max(dy) as i32 > range) {
                t.wait = 0;
                return true;
            }
            if t.wait > 0 {
                t.wait -= 1;
                return true;
            }
            // 間隔以 200ms 為單位，我們一個 tick 是 250ms。
            t.wait = ((egg.data2 >> 8) as u32 * 200 / 250).max(1);
            let speed = weapon.map_or(4, |s| s.speed);
            self.rt.missiles.extend(trap::launch(egg, &l.map.npcs, &l.col, &self.closed_doors, range, speed, &mut roll));
            repeats
        });
        self.rt.traps = traps;
    }

    /// 飛行中的飛彈前進一步（每 100ms），打中就扣血。世界暫停時停在半空。
    pub(super) fn missile_tick(&mut self, cx: &mut Context<Self>) {
        if (self.rt.missiles.is_empty() && self.rt.flights.is_empty() && self.rt.vortices.is_empty())
            || self.talking
            || self.choosing
            || self.confirm_quit
            || self.rt.time_stop > 0
            || self.rt.dying.is_some()
        {
            return;
        }
        self.rt.flights.retain_mut(rexult_data::projectile::Shot::advance);
        self.vortex_tick(cx);
        let worn = self.worn_shapes();
        let mut missiles = std::mem::take(&mut self.rt.missiles);
        let mut dead = Vec::new();
        let mut wounds = Vec::new();
        let mut immune = Vec::new();
        let rng = &mut self.rng;
        let mut roll = |n: u32| next(rng, n);
        let Ok(l) = &mut self.data else { return };
        missiles.retain_mut(|m| {
            let i = match m.advance(&l.map.npcs, &l.col, &self.closed_doors) {
                trap::Flight::Flying => return true,
                trap::Flight::Spent => return false,
                trap::Flight::Hit(i) => i,
            };
            let points = l.weapons.get(&m.weapon).map_or(0, |&d| d as i64);
            let Some(n) = l.map.npcs.get_mut(i) else { return false };
            let armor = match i {
                0 => combat::armor_of(&l.armor, worn.iter().copied()),
                _ => combat::armor_points(&l.monsters, &l.armor, n.shape, &combat::gear_shapes(n, &l.ready)),
            };
            let kind = l.damage_types.get(&m.weapon).copied().unwrap_or(0);
            let warded = match i {
                0 => combat::warded(&l.immunity, worn.iter().copied(), kind),
                _ => combat::warded(&l.immunity, combat::gear_shapes(n, &l.ready).into_iter(), kind),
            };
            let lost = match trap::strike(n, (points, kind), armor, warded, l.monsters.get(&n.shape), &mut roll) {
                trap::Impact::Dealt(lost) => lost,
                trap::Impact::Warded => {
                    immune.push(i);
                    return false;
                }
                trap::Impact::Missed => return false,
            };
            wounds.push((i, lost, kind));
            if i == 0 && lost > 0 {
                self.status = if n.props[3] <= 0 { "你昏倒了".into() } else { format!("你受到 {lost} 點傷害（剩 {}）", n.props[3]).into() };
            } else if i != 0 && lost > 0 && n.is_dying() {
                dead.push(i);
            }
            false
        });
        self.rt.missiles = missiles;
        for i in immune {
            self.blocked_now(i, false);
        }
        // 埋葬之前先喊（死掉的人就叫不出聲了）。
        for (i, lost, kind) in wounds {
            if lost == 0 {
                self.blocked_now(i, true);
            }
            self.wounded(i, lost, kind);
        }
        for n in dead {
            self.bury(n, cx);
        }
        self.dirty = true;
        cx.notify();
    }
}

impl GameView {
    /// 站在火焰、鐵蒺藜上會受傷：踏進去當下一次，之後大約每秒一次。
    /// 只算隊伍和怪物：居民的日程不會閃避營火，算下去會把人燒死。
    pub(super) fn fields_tick(&mut self, cx: &mut Context<Self>) {
        let rng = &mut self.rng;
        let mut roll = |n: u32| next(rng, n);
        let Ok(l) = &mut self.data else { return };
        let Some(at) = l.map.npcs.first().map(|a| a.cur) else { return };
        let mut standing = std::collections::HashSet::new();
        let mut dead = Vec::new();
        let mut wounds = Vec::new();
        let mut afflicted = Vec::new();
        for i in 0..l.map.npcs.len() {
            let Some(n) = l.map.npcs.get(i) else { continue };
            let exposed = i == 0 || n.follow || n.monster;
            if !exposed || n.unused || n.shape == 0 || n.flags & (1 << 4) != 0 || (rexult_data::map::dist(n.cur, at) as u16) > 20 {
                continue;
            }
            let Some(kind) = field::under(&l.map, &l.infos, self.is_si, (n.cur.0, n.cur.1, n.tz)) else { continue };
            standing.insert(i);
            if self.rt.scorched.contains(&i) && roll(4) != 0 {
                continue;
            }
            if let field::Field::Poison | field::Field::Sleep = kind {
                // Exult：一半機率中招，中了力場就消失。
                if roll(2) == 0 {
                    afflicted.push((i, kind));
                }
                continue;
            }
            let lost = field::damage(kind, n.props[2], &mut roll);
            let lost = combat::resisted(l.monsters.get(&n.shape), lost, u8::from(kind == field::Field::Fire));
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            n.lose_health(lost);
            // Exult `egg.cc`：火傷不流血，鐵蒺藜是一般傷害。
            wounds.push((i, lost, u8::from(kind == field::Field::Fire)));
            if kind == field::Field::Fire && lost > 0 && combat::weak_to(l.monsters.get(&n.shape), 1) {
                self.rt.seared.insert(i);
            }
            // 火燒得醒睡著的人（Exult）。
            if kind == field::Field::Fire && n.props[3] > 0 && n.flags >> status::ASLEEP & 1 != 0 {
                let num = n.num;
                self.talk.update(cx, |t, _| t.clear_npc_flag(num, status::ASLEEP));
            }
            if i == 0 && lost > 0 {
                self.status = if n.props[3] <= 0 { "你昏倒了".into() } else { format!("你受到 {lost} 點傷害（剩 {}）", n.props[3]).into() };
                cx.notify();
            } else if i != 0 && lost > 0 && n.is_dying() {
                dead.push(i);
            }
        }
        self.rt.scorched = standing;
        for (i, lost, kind) in wounds {
            self.wounded(i, lost, kind);
        }
        for (i, kind) in afflicted {
            let flag = if kind == field::Field::Poison { status::POISONED } else { status::ASLEEP };
            if self.afflict(i, flag, cx) {
                self.spend_field(i, kind);
            }
        }
        for n in dead {
            self.bury(n, cx);
        }
    }
}

impl GameView {
    /// 中招的毒／睡眠力場從地上消失。
    fn spend_field(&mut self, i: usize, kind: field::Field) {
        // 對話與拖拉記著物件在清單裡的位置，這時先不移除。
        if self.session.is_some() || self.drag.is_some() {
            return;
        }
        let Ok(l) = &mut self.data else { return };
        let Some(at) = l.map.npcs.get(i).map(|n| (n.cur.0, n.cur.1, n.tz)) else { return };
        if field::remove(&mut l.map, &l.infos, self.is_si, at, kind) {
            self.dirty = true;
        }
    }
}

pub(super) fn next(rng: &mut u64, n: u32) -> u32 {
    *rng ^= *rng << 13;
    *rng ^= *rng >> 7;
    *rng ^= *rng << 17;
    (*rng % n.max(1) as u64) as u32
}
