//! 出手聲與打中聲跟著動作走（Exult `start_strike`、`attack_target`）：
//! 揮到一半（射擊是整套做完）出手聲，整套做完打中聲。

use rexult_data::monsters::swing_frames;

use super::GameView;

/// 排著隊的聲音：（還剩幾拍, 音效編號, 種類）。
#[derive(Default)]
pub(super) struct Queued(Vec<(u32, i64, u8)>);

/// 同一拍只播一個，數字大的優先。
pub(super) const SWING: u8 = 0;
pub(super) const HIT: u8 = 1;
pub(super) const BLOCKED: u8 = 2;

impl Queued {
    pub(super) fn push(&mut self, ticks: u32, num: i64, rank: u8) {
        self.0.push((ticks.max(1), num, rank));
    }

    /// 走一拍，回傳這一拍要播的那一個。
    fn advance(&mut self) -> Option<i64> {
        self.0.iter_mut().for_each(|s| s.0 = s.0.saturating_sub(1));
        let due = self.0.iter().filter(|s| s.0 == 0);
        // 同種的取先排的。
        let pick = due.rev().max_by_key(|s| s.2).map(|s| s.1);
        self.0.retain(|s| s.0 > 0);
        pick
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

/// 出手聲等幾拍。
pub(super) fn swing_delay(len: u32, shooting: bool) -> u32 {
    if shooting {
        len
    } else {
        len / 2
    }
}

/// 飛行物幾拍聲音之後到：它每 100ms 走 `speed` 格，聲音一拍是 200ms。
pub(super) fn arrival_ticks(distance: i32, speed: u8) -> u32 {
    distance.unsigned_abs().div_ceil(u32::from(speed.max(1))).div_ceil(2)
}

impl GameView {
    /// 打中（或被擋下）的聲音等幾拍：射出去的等飛到（Exult），其餘等出手動作做完。
    pub(super) fn impact_wait(&self, weapon: Option<u16>, shooting: bool, arrival: Option<u32>) -> u32 {
        arrival.unwrap_or_else(|| self.strike_len(weapon, shooting))
    }

    /// 這把武器的出手動作有幾格。
    pub(super) fn strike_len(&self, weapon: Option<u16>, shooting: bool) -> u32 {
        let style = weapon.and_then(|w| self.data.as_ref().ok().and_then(|l| l.swing_styles.get(&w).copied())).unwrap_or(2);
        swing_frames(style, shooting).len() as u32
    }

    pub(super) fn queue_swing(&mut self, num: i64, weapon: Option<u16>, shooting: bool) {
        let len = self.strike_len(weapon, shooting);
        self.sounds.push(swing_delay(len, shooting), num, SWING);
    }

    pub(super) fn queue_hit(&mut self, num: i64, wait: u32) {
        self.sounds.push(wait, num, HIT);
    }

    pub(super) fn sound_tick(&mut self) {
        if let Some(num) = self.sounds.advance() {
            self.music.swing(num);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missile_is_heard_when_it_arrives() {
        assert_eq!([arrival_ticks(8, 4), arrival_ticks(9, 4), arrival_ticks(20, 2), arrival_ticks(-6, 1)], [1, 2, 5, 3]);
    }

    #[test]
    fn sounds_wait_for_the_swing_and_hits_win_a_tie() {
        let mut q = Queued::default();
        q.push(2, 10, SWING);
        q.push(4, 11, SWING);
        q.push(4, 20, HIT);
        let heard: Vec<_> = (0..5).map(|_| q.advance()).collect();
        assert_eq!(heard, [None, Some(10), None, Some(20), None]);
    }
}
