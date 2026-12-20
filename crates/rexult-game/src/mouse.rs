//! 右鍵走路的純邏輯（仿 Exult `exult.cc`／`mouse.cc`／`Game_window::start_actor_alt`）。

use crate::clock::Instant;
use std::time::Duration;

/// 兩次右鍵放開在這個間隔內算雙擊（Exult 的 `last_b3_click`）。
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

/// 放開右鍵後要做的事。
#[derive(Debug, PartialEq)]
pub enum Release<P> {
    Stop,
    /// 雙擊右鍵：尋路走到該處（Exult 預設 `allow_right_pathfind = double`）。
    Path(P),
}

/// 右鍵的按住狀態。
#[derive(Debug)]
pub struct RightMouse<P> {
    hold: Option<P>,
    last_up: Option<Instant>,
}

impl<P> Default for RightMouse<P> {
    fn default() -> Self {
        Self { hold: None, last_up: None }
    }
}

impl<P: Copy> RightMouse<P> {
    /// 按住中的滑鼠位置。
    pub fn hold(&self) -> Option<P> {
        self.hold
    }

    /// 在遊戲畫面上按下（按在 gump 上的不會呼叫）。
    pub fn down(&mut self, pos: P) {
        self.hold = Some(pos);
    }

    /// 滑鼠移動（整個視窗，移到 gump 上也算）；`released` 代表系統說已經沒有按鍵按著。
    pub fn moved(&mut self, pos: P, released: bool) {
        if released {
            self.hold = None;
        } else if self.hold.is_some() {
            self.hold = Some(pos);
        }
    }

    /// 放開右鍵（不論放在哪裡）。沒有在走路時回傳 `None`。
    pub fn up(&mut self, pos: P, now: Instant) -> Option<Release<P>> {
        self.hold.take()?;
        let double = self.last_up.is_some_and(|t| now.duration_since(t) < DOUBLE_CLICK);
        self.last_up = Some(now);
        Some(if double { Release::Path(pos) } else { Release::Stop })
    }

    /// 左鍵點擊：停止按住走路。
    pub fn clear_hold(&mut self) {
        self.hold = None;
    }

    /// 對話開始、視窗失去焦點等：忘掉按住狀態。
    pub fn clear(&mut self) {
        self.hold = None;
        self.last_up = None;
    }
}

/// 走一步的間隔（毫秒）：滑鼠離主角越遠走越快（Exult `Mouse::set_speed_cursor`）。
/// 座標是遊戲像素；`view` 是畫面大小。
pub fn step_interval(dx: f32, dy: f32, view: (f32, f32), combat: bool) -> u64 {
    const SLOW: u64 = 400;
    const MEDIUM: u64 = 200;
    const FAST: u64 = 100;
    const COMBAT: u64 = 266;
    let short = view.0.min(view.1);
    let half = (short.min(200.0).max(short / 2.0) / 2.0).max(1.0);
    let section = dx.abs().max(dy.abs()) / half;
    if section > 1.0 {
        if combat {
            COMBAT
        } else {
            FAST
        }
    } else if section < 0.4 {
        SLOW
    } else if combat {
        COMBAT
    } else if section < 0.8 {
        MEDIUM
    } else {
        FAST
    }
}

/// `POINTERS.SHP` 的手型游標（在 gump、對話框上）。
pub const CURSOR_HAND: usize = 0;
/// 等玩家點選目標時的游標（Exult 的 `greenselect`）。
pub const CURSOR_SELECT: usize = 2;

/// 走路箭頭的影格（Exult `Mouse` 的箭頭表）：`interval` 是 [`step_interval`] 的結果，決定短／中／長。
pub fn cursor_frame(dir: usize, interval: u64, combat: bool) -> usize {
    let base = match (combat, interval) {
        (false, 400..) => 8,
        (false, 200..) => 16,
        (false, _) => 24,
        (true, 400..) => 32,
        (true, _) => 40,
    };
    base + dir
}

/// 想走的方向被擋住時試順時針、逆時針的鄰向；三個都不行回傳 `None`（停下）。
pub fn choose_dir(dir: usize, blocked: impl Fn(usize) -> bool) -> Option<usize> {
    [dir, (dir + 1) % 8, (dir + 7) % 8].into_iter().find(|&d| !blocked(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_release_stops_and_double_paths() {
        let mut m = RightMouse::default();
        let t = Instant::now();
        m.down(1);
        assert_eq!(m.up(1, t), Some(Release::Stop));
        m.down(2);
        assert_eq!(m.up(2, t + Duration::from_millis(300)), Some(Release::Path(2)));
        m.down(3);
        assert_eq!(m.up(3, t + Duration::from_millis(2000)), Some(Release::Stop));
        assert_eq!(m.hold(), None);
    }

    #[test]
    fn hold_follows_mouse_and_never_sticks() {
        let mut m = RightMouse::default();
        m.moved(9, false);
        assert_eq!(m.hold(), None, "沒按下時移動不會開始走");
        m.down(1);
        m.moved(5, false);
        assert_eq!(m.hold(), Some(5));
        m.moved(6, true);
        assert_eq!(m.hold(), None);
        m.down(1);
        m.clear(); // 例如踩到蛋開始對話
        assert_eq!(m.hold(), None);
        assert_eq!(m.up(1, Instant::now()), None);
    }

    #[test]
    fn speed_grows_with_distance() {
        let v = (640.0, 400.0);
        assert_eq!(step_interval(10.0, 0.0, v, false), 400);
        assert_eq!(step_interval(60.0, 0.0, v, false), 200);
        assert_eq!(step_interval(0.0, -90.0, v, false), 100);
        assert_eq!(step_interval(300.0, 0.0, v, false), 100);
        assert_eq!(step_interval(300.0, 0.0, v, true), 266);
    }

    #[test]
    fn arrow_shows_direction_and_speed() {
        assert_eq!(cursor_frame(0, 400, false), 8);
        assert_eq!(cursor_frame(2, 200, false), 18);
        assert_eq!(cursor_frame(7, 100, false), 31);
        assert_eq!(cursor_frame(1, 400, true), 33);
        assert_eq!(cursor_frame(1, 266, true), 41);
    }

    #[test]
    fn blocked_direction_falls_back_then_stops() {
        assert_eq!(choose_dir(2, |_| false), Some(2));
        assert_eq!(choose_dir(2, |d| d == 2), Some(3));
        assert_eq!(choose_dir(0, |d| d == 0 || d == 1), Some(7));
        assert_eq!(choose_dir(2, |d| (1..=3).contains(&d)), None);
    }
}
