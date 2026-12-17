//! 駕駛船、馬車、飛毯：行進中滑鼠控制的是船（Exult 的 barge mode）。

use super::scripts::Call;
use super::*;
use rexult_data::barge::{Moved, SEAT};

/// 船隻共用的駕駛 usecode（Exult `BargeUsecode`）。
const BARGE_USECODE: u16 = 0x634;

/// 0 北 1 東北 2 東…順時針八個方向。
const DIRS: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];

impl GameView {
    fn moving_barge(&self) -> Option<usize> {
        self.data.as_ref().ok().and_then(|l| l.map.moving_barge())
    }

    /// 正在駕駛的話，這一拍由船處理（回 `true`）。
    pub(super) fn sail(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.moving_barge() else { return false };
        // 聖者不在船上（被傳送走、復活在別處…）就結束行進，否則會走不動。
        if self.data.as_ref().is_ok_and(|l| !l.map.riders(i).contains(&0)) {
            self.stop_barges();
            return false;
        }
        self.path.clear();
        let Some(p) = self.right.hold() else { return true };
        // 每半拍走一格：一拍跳兩格畫面會一頓一頓的。Exult 每半拍走兩格，是這裡的兩倍快。
        let pace = (self.speed_for(p) / 2).max(50);
        self.next_step = now + Duration::from_millis(pace);
        self.step_gap = pace;
        let (dx, dy) = self.mouse_offset(p);
        let dir = direction(dx, -dy);
        // 船頭只有四個方向：斜向取左右。
        let heading = [0u8, 1, 1, 1, 2, 3, 3, 3][dir % 8];
        let Ok(l) = &mut self.data else { return true };
        let col = Arc::make_mut(&mut l.col);
        let mut moved = Vec::new();
        if let Some(m) = l.map.turn_barge(i, heading, col, &l.infos) {
            col.move_objects(&m.from, &m.to, &l.infos);
            moved.push(m);
        }
        let from = l.map.npcs.first().map(|a| (a.cur.0 as i32, a.cur.1 as i32));
        if let Some(m) = l.map.step_barge(i, DIRS[dir % 8], col, &l.infos) {
            col.move_objects(&m.from, &m.to, &l.infos);
            moved.push(m);
        }
        self.barge_moved(&moved, from, cx);
        true
    }

    /// 搬動之後：重畫、重算門，聖者跟著到了新地方就啟動那裡的蛋。
    fn barge_moved(&mut self, moved: &[Moved], from: Option<(i32, i32)>, cx: &mut Context<Self>) {
        if moved.is_empty() {
            return;
        }
        self.dirty = true;
        let Ok(l) = &self.data else { return };
        self.closed_doors = l.map.closed_door_tiles(&l.infos);
        let at = l.map.npcs.first().map(|a| (a.cur.0 as i32, a.cur.1 as i32, a.tz as i32));
        if let (Some(at), Some(from)) = (at, from) {
            if (at.0, at.1) != from {
                self.hatch_eggs(at, from, cx);
            }
        }
        cx.notify();
    }

    /// usecode 開始或停止駕駛。
    pub(super) fn set_barge_moving(&mut self, pos: (u16, u16, u8), moving: bool) {
        let Ok(l) = &mut self.data else { return };
        l.map.cargo = None;
        for b in &mut l.map.barges {
            if b.pos == pos {
                b.moving = moving;
            } else if moving {
                b.moving = false;
            }
        }
        self.path.clear();
        self.status = if moving { "開始行進：按住右鍵控制方向" } else { "停下來了" }.into();
        self.dirty = true;
    }

    /// `set_barge_dir`：原地轉向。
    pub(super) fn turn_barge_at(&mut self, pos: (u16, u16, u8), dir: u8) {
        let Ok(l) = &mut self.data else { return };
        let Some(i) = l.map.barges.iter().position(|b| b.pos == pos) else { return };
        let col = Arc::make_mut(&mut l.col);
        let Some(m) = l.map.turn_barge(i, dir, col, &l.infos) else { return };
        col.move_objects(&m.from, &m.to, &l.infos);
        self.closed_doors = l.map.closed_door_tiles(&l.infos);
        self.dirty = true;
    }

    /// 進入戰鬥等情況：結束行進（Exult 同樣如此）。
    pub(super) fn stop_barges(&mut self) {
        if let Ok(l) = &mut self.data {
            l.map.barges.iter_mut().for_each(|b| b.moving = false);
            l.map.cargo = None;
        }
    }

    /// 坐上船的座位且全隊都在船上：呼叫駕駛 usecode。
    pub(super) fn board_if_seated(&mut self, seat: u16) {
        if seat != SEAT || self.moving_barge().is_some() || self.calls.iter().any(|c| c.function == BARGE_USECODE) {
            return;
        }
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let at = (a.cur.0 as i32, a.cur.1 as i32, a.tz as i32);
        if rexult_data::barge::barge_at(&l.map.barges, at).is_some_and(|i| l.map.party_aboard(i)) {
            self.calls.push(Call { function: BARGE_USECODE, at: (a.cur.0, a.cur.1, a.tz), shape: a.shape, frame: a.frame, event: 1, npc: Some(0) });
        }
    }
}
