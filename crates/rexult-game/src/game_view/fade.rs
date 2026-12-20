//! usecode 的 `fade_palette`：世界畫面淡出、淡入（Exult `Palette::fade`，每個 cycle 20 ms）。

use crate::clock::Instant;
use std::time::Duration;

/// 淡出後多久沒有任何劇情在進行就自動淡入（以日程 tick 計），免得畫面一直黑著。
const STUCK_TICKS: u16 = 20;

pub(super) struct Fade {
    out: bool,
    from: f32,
    start: Instant,
    duration: Duration,
    idle: u16,
}

impl Default for Fade {
    fn default() -> Self {
        Self { out: false, from: 0.0, start: Instant::now(), duration: Duration::ZERO, idle: 0 }
    }
}

impl Fade {
    pub(super) fn set(&mut self, out: bool, cycles: i64) {
        self.from = self.level();
        self.out = out;
        self.start = Instant::now();
        self.duration = Duration::from_millis(cycles.clamp(0, 200) as u64 * 20);
        self.idle = 0;
    }

    /// 黑幕的不透明度（0 全亮、1 全黑）。
    pub(super) fn level(&self) -> f32 {
        let to = if self.out { 1.0 } else { 0.0 };
        let done = if self.duration.is_zero() { 1.0 } else { (self.start.elapsed().as_secs_f32() / self.duration.as_secs_f32()).min(1.0) };
        self.from + (to - self.from) * done
    }

    pub(super) fn animating(&self) -> bool {
        self.start.elapsed() < self.duration
    }

    /// 每個 tick 呼叫；`busy` 表示還有 usecode 或 script 要跑。回傳是否改了狀態。
    pub(super) fn watch(&mut self, busy: bool) -> bool {
        if !self.out || busy {
            self.idle = 0;
            return false;
        }
        self.idle += 1;
        if self.idle < STUCK_TICKS {
            return false;
        }
        self.set(false, 36);
        true
    }
}
