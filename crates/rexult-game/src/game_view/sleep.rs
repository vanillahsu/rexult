//! 睡床：usecode 的 `nap_time` 讓聖者躺到床上，再跑睡覺 usecode（淡出、回復、時間快轉、醒來）。

use std::sync::Arc;

use rexult_data::walk::Collision;

use super::{scripts::Call, GameView, Loaded};
use gpui_kit::Context;

/// Exult `SleepUsecode`。
const SLEEP_USECODE: u16 = 0x622;
/// 劇情都結束了還沒被叫醒就自己起床（tick 數）。
const STUCK_TICKS: u16 = 40;

pub(super) struct Nap {
    /// 上床前站的位置。
    from: (u16, u16, u8),
    /// 睡的那張床的被單，起床時鋪回去。
    bed: (u16, u16, u8, u16),
    idle: u16,
}

/// 聖者走不走得到床邊（Exult 要走到床旁才躺下）。
fn reachable(l: &Loaded, shape: u16, frame: u8, (x, y, z): (u16, u16, u8)) -> bool {
    let Some(a) = l.map.npcs.first() else { return false };
    if (a.tz / 5) != (z / 5) {
        return false;
    }
    let (xs, ys, _) = l.infos.dims(shape, frame);
    // 床的錨點在 +x、+y 端；取佔地外圍一圈。
    let (x1, y1) = (x as i32 + 1, y as i32 + 1);
    let (x0, y0) = (x as i32 - xs.max(1), y as i32 - ys.max(1));
    let (ax, ay) = (rexult_data::map::unwrap_near(a.cur.0.into(), x1), rexult_data::map::unwrap_near(a.cur.1.into(), y1));
    if (x0..=x1).contains(&ax) && (y0..=y1).contains(&ay) {
        return true;
    }
    (y0..=y1)
        .flat_map(|ty| (x0..=x1).map(move |tx| (tx, ty)))
        .filter(|&(tx, ty)| tx == x0 || tx == x1 || ty == y0 || ty == y1)
        .any(|(tx, ty)| l.col.find_path(a.cur, (rexult_data::map::wrap(tx), rexult_data::map::wrap(ty)), a.tz as i32, 4_000).is_some())
}

impl GameView {
    /// usecode 的 `nap_time(bed)`。
    pub(super) fn lie_down(&mut self, shape: u16, frame: u8, (x, y, z): (i64, i64, i64)) {
        if self.napping.is_some() || self.rt.dying.is_some() {
            return;
        }
        let at = (x.clamp(0, 3071) as u16, y.clamp(0, 3071) as u16, z.clamp(0, 15) as u8);
        let Ok(l) = &mut self.data else { return };
        let top = at.2 + l.infos.dims(shape, frame).2.max(1) as u8;
        let taken = l.map.npcs.iter().skip(1).any(|n| !n.unused && n.draw == Some((at.0, at.1, top)));
        if taken {
            self.status = "床上已經有人了".into();
            return;
        }
        if !reachable(l, shape, frame, at) {
            self.status = "走不到那張床".into();
            return;
        }
        let r = &l.renderer;
        let Some(a) = l.map.npcs.first_mut() else { return };
        // 與 NPC 睡覺相同：696、363 朝西，其餘朝北。
        let want = if shape == 696 || shape == 363 { 32 } else { 0 };
        let face = [want, 0, 16, 32, 48].into_iter().find(|&f| r.has_frame(a.shape, f + 13)).unwrap_or(want);
        let from = (a.cur.0, a.cur.1, a.tz);
        a.cur = (at.0, at.1);
        a.tz = top;
        a.facing = face;
        if r.has_frame(a.shape, face + 13) {
            a.frame = face + 13;
        }
        a.draw = Some((at.0, at.1, top));
        l.map.sync_npc_objects();
        self.path.clear();
        let bed = (at.0, at.1, at.2, shape);
        l.map.rumple_bed(bed);
        self.napping = Some(Nap { from, bed, idle: 0 });
        self.calls.push(Call { function: SLEEP_USECODE, at, shape, frame, event: 1, npc: None });
        self.dirty = true;
    }

    /// 起床，回到上床前的位置。
    pub(super) fn get_up(&mut self) {
        let Some(nap) = self.napping.take() else { return };
        let Ok(l) = &mut self.data else { return };
        l.map.tidy_bed(nap.bed);
        let r = &l.renderer;
        let Some(a) = l.map.npcs.first_mut() else { return };
        a.cur = (nap.from.0, nap.from.1);
        a.tz = nap.from.2;
        a.draw = None;
        a.stand(&|s, f| r.has_frame(s, f));
        l.map.sync_npc_objects();
        self.dirty = true;
    }

    /// 每個 tick：睡覺 usecode 沒把人叫醒時的保底。
    pub(super) fn watch_nap(&mut self) {
        let busy = !self.calls.is_empty() || self.session.is_some() || self.scripts.iter().any(|r| self.story_script(r));
        let Some(nap) = &mut self.napping else { return };
        nap.idle = if busy { 0 } else { nap.idle + 1 };
        if nap.idle >= STUCK_TICKS {
            self.get_up();
        }
    }

    /// usecode 的 `advance_time`：時鐘快轉（Exult 取整到 15 分鐘），NPC 直接到新時段的位置。
    pub(super) fn pass_time(&mut self, minutes: i64, cx: &mut Context<Self>) {
        let m = (minutes.clamp(0, 14 * 24 * 60) as u32 + 7) / 15 * 15;
        self.advance_clock(m, cx);
        self.weather.1 = self.weather.1.saturating_sub(m);
        if self.weather.1 == 0 {
            self.weather.0 = 0;
        }
        let slot = (self.clock / 180) as u8;
        let hour = (self.clock / 60) as u8;
        if let Ok(l) = &mut self.data {
            if slot != self.slot || hour != self.hour {
                self.slot = slot;
                self.hour = hour;
                for req in l.map.request_paths(slot) {
                    l.map.apply_path(&req, None);
                }
                let r = &l.renderer;
                l.map.apply_poses(&|s, f| r.has_frame(s, f));
                l.map.sync_npc_objects();
                l.col = Arc::new(Collision::build(&l.map, &l.infos));
                l.map.settle_heights(&l.col);
            }
        }
        self.status = format!("時間過了：現在 {:02}:{:02}", self.clock / 60, self.clock % 60).into();
        self.dirty = true;
        cx.notify();
    }
}
