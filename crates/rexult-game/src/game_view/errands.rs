//! 日程之外的小差事：盜賊摸聖者的錢（Exult `Thief_schedule`），路上的人順手點燈、熄燈、
//! 開關百葉窗、換燒完的蠟燭（`Schedule::try_street_maintenance`）。

use super::*;

/// 金幣、金塊、金條。
const GOLD: [u16; 3] = [644, 645, 646];
/// `TEXT.FLX` 的台詞範圍（Exult `items.h`）。
const THIEF_LINES: (usize, usize) = (0x10, 0x13);
const LAMP_ON_LINES: (usize, usize) = (0x63, 0x66);
const LAMP_OFF_LINE: (usize, usize) = (0x67, 0x67);
const CANDLE_LINE: (usize, usize) = (0x68, 0x68);
const CLOSE_SHUTTERS: (usize, usize) = (0x71, 0x73);
const OPEN_SHUTTERS: (usize, usize) = (0x74, 0x76);

/// 百葉窗開關時喊的話（Exult `Street_maintenance_schedule::now_what`）：黑門 290、291 一律是開，蛇島看影格。
fn shutter_lines(shape: u16, frame: u8, black_gate: bool) -> Option<(usize, usize)> {
    match shape {
        322 | 372 => Some(CLOSE_SHUTTERS),
        290 | 291 if black_gate || frame <= 3 => Some(OPEN_SHUTTERS),
        290 | 291 => Some(CLOSE_SHUTTERS),
        _ => None,
    }
}
/// 兩件差事之間至少隔幾個 tick（30 秒），走不到時幾個 tick 後放棄。
const ERRAND_REST: u32 = 120;
const ERRAND_GIVE_UP: u32 = 80;

/// 正要去處理某盞燈的人。
pub(super) struct Errand {
    npc: usize,
    at: (u16, u16, u8),
    shape: u16,
    left: u32,
}

#[derive(Default)]
pub(super) struct Errands {
    /// 盜賊下次動手前要等幾個 tick。
    thief_wait: u32,
    /// 下一件差事前要等幾個 tick。
    rest: u32,
    lamp: Option<Errand>,
    pub(super) work: super::work::Work,
}

/// 這個時刻要處理的外形（`minute` 是一天中的第幾分鐘）。清晨和黃昏沒事做。
fn chores(si: bool, minute: u32) -> &'static [u16] {
    match minute / 60 {
        // 白天：開百葉窗（只有黑門）、換蠟燭、熄燈。
        9..18 if si => &[338, 997, 526],
        9..18 => &[290, 291, 338, 997, 526],
        // 晚上：關百葉窗、點燈、換蠟燭。
        6..9 => &[],
        _ if si => &[336, 997, 889],
        _ => &[322, 372, 336, 997, 889],
    }
}

/// 第一堆金子（連袋子裡的一起找）。
fn take_gold(list: &mut Vec<Item>) -> Option<Item> {
    if let Some(i) = list.iter().position(|i| GOLD.contains(&i.shape)) {
        return Some(list.remove(i));
    }
    list.iter_mut().find_map(|i| take_gold(&mut i.children))
}

impl GameView {
    pub(super) fn errands_tick(&mut self, cx: &mut Context<Self>) {
        self.thief_tick(cx);
        self.lamp_tick();
        self.work_tick();
    }

    fn thief_tick(&mut self, cx: &mut Context<Self>) {
        if self.errands.thief_wait > 0 {
            self.errands.thief_wait -= 1;
            return;
        }
        let Ok(l) = &self.data else { return };
        let Some(at) = l.map.npcs.first().map(|a| (a.cur, a.tz)) else { return };
        let near = |n: &rexult_data::state::Npc| rexult_data::map::dist(n.cur, (at.0 .0, at.0 .1)) as u16;
        let Some(thief) = l.map.npcs.iter().position(|n| n.num != 0 && !n.unused && !n.follow && !n.scripted && n.action == Some(22) && near(n) <= 10) else { return };
        if near(&l.map.npcs[thief]) <= 1 {
            let lucky = self.rand(3) != 0;
            self.errands.thief_wait = 32 + self.rand(32);
            if !lucky {
                return;
            }
            self.shout(thief, THIEF_LINES);
            let Some(loot) = take_gold(&mut self.inventory) else { return };
            self.open.retain(|o| o.r.root != Root::Inv);
            if let Ok(l) = &mut self.data {
                if let Some(n) = l.map.npcs.get_mut(thief) {
                    n.items.push(loot);
                }
            }
            cx.notify();
        } else {
            self.walk_beside(thief, at.0, at.1);
        }
    }

    /// 讓 `npc` 走到 `to` 旁邊。
    fn walk_beside(&mut self, npc: usize, to: (u16, u16), z: u8) {
        let Ok(l) = &mut self.data else { return };
        let Some(n) = l.map.npcs.get_mut(npc).filter(|n| n.path.is_empty()) else { return };
        let closed = &self.closed_doors;
        let open = |p: &Vec<(u16, u16)>| p.iter().all(|t| !closed.contains(t));
        let mut path = l.col.find_path_to(n.cur, to, n.tz as i32, z as i32, 4_000).filter(open).map(|mut p| {
            p.pop();
            p
        });
        if path.is_none() {
            // 目標本身站不上去（燈柱、桌上的蠟燭）：走到旁邊的空位。
            path = [(1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, -1), (2, 0), (0, 2), (-2, 0), (0, -2)].into_iter().find_map(|(dx, dy)| {
                let (x, y) = (u16::try_from(i32::from(to.0) + dx).ok()?, u16::try_from(i32::from(to.1) + dy).ok()?);
                l.col.find_path(n.cur, (x, y), n.tz as i32, 2_000).filter(open)
            });
        }
        if let Some(mut p) = path {
            n.path_goal = p.last().copied().or(Some(n.cur));
            p.reverse();
            n.path = p;
        }
    }

    fn lamp_tick(&mut self) {
        self.step_errand();
        let busy = self.errands.lamp.as_ref().map(|e| e.npc);
        if let Ok(l) = &mut self.data {
            l.map.on_errand = busy;
        }
    }

    fn step_errand(&mut self) {
        let todo = chores(self.is_si, self.clock);
        if let Some(mut e) = self.errands.lamp.take() {
            let Ok(l) = &self.data else { return };
            let Some(n) = l.map.npcs.get(e.npc).filter(|n| !n.unused && !n.scripted && todo.contains(&e.shape)) else { return };
            if (rexult_data::map::dist(n.cur, (e.at.0, e.at.1)) as u16) <= 2 {
                self.tend(&e);
            } else if e.left > 0 {
                e.left -= 1;
                self.walk_beside(e.npc, (e.at.0, e.at.1), e.at.2);
                self.errands.lamp = Some(e);
            }
            return;
        }
        if self.errands.rest > 0 {
            self.errands.rest -= 1;
            return;
        }
        if todo.is_empty() {
            return;
        }
        self.errands.rest = ERRAND_REST;
        let Ok(l) = &self.data else { return };
        let Some(at) = l.map.npcs.first().map(|a| a.cur) else { return };
        // 畫面上閒著的人（顧店、站著、閒逛、漫遊），怪物不做。
        let found = l.map.npcs.iter().enumerate().skip(1).find_map(|(i, n)| {
            let idle = !n.unused && n.shape != 0 && !n.follow && !n.monster && !n.scripted && matches!(n.action, Some(7 | 10 | 11 | 12));
            if !idle || rexult_data::map::delta(at.0.into(), n.cur.0.into()).abs() > 24 || rexult_data::map::delta(at.1.into(), n.cur.1.into()).abs() > 16 {
                return None;
            }
            rexult_data::map::chunks_near(n.cur.0.into(), n.cur.1.into(), 16)
                .filter_map(|c| l.map.objects.get(c))
                .flatten()
                .find(|o| todo.contains(&o.shape) && o.tz / 5 == n.tz / 5 && (rexult_data::map::dist((o.tx, o.ty), n.cur) as u16) <= 16)
                .map(|o| Errand { npc: i, at: (o.tx, o.ty, o.tz), shape: o.shape, left: ERRAND_GIVE_UP })
        });
        // 原本的日程路徑丟掉，改走去燈那裡。
        if let (Some(e), Ok(l)) = (&found, &mut self.data) {
            if let Some(n) = l.map.npcs.get_mut(e.npc) {
                n.path.clear();
            }
        }
        self.errands.lamp = found;
    }

    /// 到了：換外形，百葉窗則照雙擊跑它的 usecode。
    fn tend(&mut self, e: &Errand) {
        let night = !(9..18).contains(&(self.clock / 60));
        let candle = 30 + self.rand(27) as u8;
        let black_gate = !self.is_si;
        let chunk = (e.at.1 as usize / 16) * 192 + e.at.0 as usize / 16;
        let Ok(l) = &mut self.data else { return };
        let Some(o) = l.map.objects.get_mut(chunk).and_then(|v| v.iter_mut().find(|o| o.shape == e.shape && (o.tx, o.ty, o.tz) == e.at)) else { return };
        let (to, lines) = match e.shape {
            336 => (338, LAMP_ON_LINES),
            889 => (526, LAMP_ON_LINES),
            338 => (336, LAMP_OFF_LINE),
            526 => (889, LAMP_OFF_LINE),
            997 => {
                o.quality = candle;
                (if night { 338 } else { 336 }, CANDLE_LINE)
            }
            _ => {
                let call = scripts::Call { function: e.shape, at: e.at, shape: e.shape, frame: o.frame, event: 1, npc: None };
                let lines = shutter_lines(e.shape, o.frame, black_gate);
                self.calls.push(call);
                if let Some(lines) = lines {
                    self.shout(e.npc, lines);
                }
                return;
            }
        };
        o.shape = to;
        // 物主記在外形上，換外形要跟著搬，店家的燈才不會變成無主。
        if l.map.owned.remove(&(e.at.0, e.at.1, e.at.2, e.shape)) {
            l.map.owned.insert((e.at.0, e.at.1, e.at.2, to));
        }
        self.dirty = true;
        self.shout(e.npc, lines);
    }
}

#[cfg(test)]
mod tests {
    use super::{chores, shutter_lines, take_gold, Item};

    #[test]
    fn shutters_talk_by_game_and_frame() {
        assert_eq!(shutter_lines(322, 0, true), Some((0x71, 0x73)));
        assert_eq!(shutter_lines(290, 5, true), Some((0x74, 0x76)));
        assert_eq!(shutter_lines(290, 2, false), Some((0x74, 0x76)));
        assert_eq!(shutter_lines(290, 5, false), Some((0x71, 0x73)));
        assert_eq!(shutter_lines(526, 0, false), None);
    }

    #[test]
    fn lamps_are_lit_at_night_and_put_out_by_day() {
        assert!(chores(false, 20 * 60).contains(&336) && !chores(false, 20 * 60).contains(&338));
        assert!(chores(false, 12 * 60).contains(&338) && !chores(true, 12 * 60).contains(&290));
        assert!(chores(false, 7 * 60).is_empty());
    }

    #[test]
    fn thieves_find_gold_inside_bags() {
        let mut bag = Item::new(801, 0, 1);
        bag.children.push(Item::new(644, 0, 9));
        let mut pack = vec![bag];
        assert_eq!(take_gold(&mut pack).map(|i| i.quantity), Some(9));
        assert!(take_gold(&mut pack).is_none());
    }
}
