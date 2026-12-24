//! 戰鬥模式下聖者自己找敵人打（Exult 的聖者也排進 `Combat_schedule`）。
//! 玩家走動時讓玩家優先。

use super::GameView;
use gpui_kit::Context;
use rexult_data::combat::{avatar_target, swing_ticks};

#[derive(Default)]
pub(super) struct AutoFight {
    pub(super) target: Option<usize>,
    /// 玩家點名要補刀的昏倒對象；自動挑對手平常不挑昏倒的。
    pub(super) finish: Option<usize>,
    cooldown: u8,
}

impl GameView {
    /// 聖者出一次手；離上一次太近就不動。
    pub(super) fn swing_at(&mut self, num: usize, cx: &mut Context<Self>) {
        if self.rt.auto.cooldown > 0 || self.paused() {
            return;
        }
        let dex = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or(1, |a| a.props[1]);
        self.rt.auto.cooldown = swing_ticks(dex);
        self.attack(num, cx);
    }

    pub(super) fn auto_fight(&mut self, cx: &mut Context<Self>) {
        // 戰鬥模式關掉也要倒數，否則切一下就能連打。
        self.rt.auto.cooldown = self.rt.auto.cooldown.saturating_sub(1);
        if !self.combat {
            self.rt.auto.target = None;
            return;
        }
        // 施法等動作播放中不打斷。
        if self.data.as_ref().is_ok_and(|l| l.map.npcs.first().is_some_and(|a| a.scripted)) {
            return;
        }
        if !self.path.is_empty() || self.right.hold().is_some() || self.session.is_some() || self.confirm_quit || self.idle < 4 {
            return;
        }
        let Some(range) = self.weapon_reach().map(|r| r.range) else { return };
        // 挑對手最多擲兩次（死戰：先決定要不要亂挑，再挑誰）。
        let mut dice = vec![self.rand(1 << 16), self.rand(1 << 16)];
        let in_dungeon = self.avatar_in_dungeon();
        let Ok(l) = &self.data else { return };
        let finishing = self.rt.auto.finish.filter(|&i| self.rt.auto.target == Some(i) && l.map.npcs.get(i).is_some_and(|n| !n.unused && n.knocked_out()));
        self.rt.auto.finish = finishing;
        self.rt.auto.target = finishing.or_else(|| avatar_target(&l.map.npcs, self.rt.auto.target, in_dungeon, &mut |n| dice.pop().unwrap_or(0) % n.max(1)));
        let Some(i) = self.rt.auto.target else { return };
        let (Some(a), Some(t)) = (l.map.npcs.first(), l.map.npcs.get(i)) else { return };
        let (from, to, z, to_z, num) = (a.cur, t.cur, a.tz as i32, t.tz as i32, t.num);
        let (from_i, to_i) = ((from.0 as i32, from.1 as i32), (to.0 as i32, to.1 as i32));
        let d = rexult_data::map::dist(from, to);
        let closed = &self.closed_doors;
        if d <= range && (d <= 1 || l.col.clear_line(from_i, to_i, z, &|x, y| closed.contains(&(x as u16, y as u16)))) {
            self.swing_at(num, cx);
            return;
        }
        // 走向目標旁邊：每個 tick 一步，不走進目標那一格。
        let Some(path) = l.col.find_path_to(from, to, z, to_z, 5_000) else { return };
        let Some(&next) = path.first().filter(|_| path.len() > 1) else { return };
        let idle = self.idle;
        self.step(rexult_data::map::delta(from_i.0, next.0.into()).signum(), rexult_data::map::delta(from_i.1, next.1.into()).signum(), false, cx);
        // 自動走的步不算玩家的操作。
        self.idle = idle;
    }
}
