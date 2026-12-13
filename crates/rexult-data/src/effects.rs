//! `SPRITES.VGA` 的畫面特效（爆炸、法術光、傳送煙霧…）的播放狀態，語意同 Exult `Sprites_effect`。

/// `reps` 的特殊值：順著播一次、一直循環、倒著播一次。
const ONCE: i64 = -1;
const LOOP: i64 = -2;
const REVERSE: i64 = -3;
/// 一直循環的特效最多播幾格（Exult 是飄出畫面才停）。
const LOOP_LIMIT: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sprite {
    /// `SPRITES.VGA` 裡的 shape 編號（`shape` 時是 `SHAPES.VGA`）。
    pub num: u16,
    /// 畫的是物件外形（飛行物）而不是特效圖。
    pub shape: bool,
    /// 所在的 tile（x, y, lift）。
    pub at: (i32, i32, i32),
    /// 跟著哪個 NPC 走。
    pub follow: Option<usize>,
    /// 相對錨點的像素位移，以及每格再移動多少。
    pub off: (i32, i32),
    pub delta: (i32, i32),
    pub frame: i64,
    pub reps: i64,
    pub age: u32,
}

impl Sprite {
    /// 在 `at` 原地播一次的特效。
    pub fn once(num: u16, at: (i32, i32, i32)) -> Self {
        Sprite { num, shape: false, at, follow: None, off: (0, 0), delta: (0, 0), frame: 0, reps: ONCE, age: 0 }
    }

    /// 換下一格；回傳還要不要繼續畫。`frames` 是這個 shape 的影格數。
    pub fn advance(&mut self, frames: i64) -> bool {
        self.age += 1;
        let next = match self.reps {
            ONCE if self.frame >= frames - 1 => return false,
            ONCE => self.frame + 1,
            LOOP if self.age > LOOP_LIMIT => return false,
            LOOP => (self.frame + 1) % frames.max(1),
            REVERSE if self.frame <= 0 => return false,
            REVERSE => self.frame - 1,
            n if n <= 0 => return false,
            _ => {
                self.reps -= 1;
                (self.frame + 1) % frames.max(1)
            }
        };
        self.frame = next;
        self.off.0 += self.delta.0;
        self.off.1 += self.delta.1;
        true
    }

    /// 影格熱點在世界像素座標裡的位置。
    pub fn pixel(&self) -> (i32, i32) {
        let lift = self.at.2 / 2;
        ((self.at.0 - lift) * 8 + self.off.0, (self.at.1 - lift) * 8 + self.off.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite(frame: i64, reps: i64) -> Sprite {
        Sprite { num: 0, shape: false, at: (10, 10, 0), follow: None, off: (0, 0), delta: (2, -1), frame, reps, age: 0 }
    }

    fn frames_seen(mut s: Sprite, frames: i64) -> Vec<i64> {
        let mut seen = vec![s.frame];
        while s.advance(frames) && seen.len() < 200 {
            seen.push(s.frame);
        }
        seen
    }

    #[test]
    fn plays_like_exult() {
        assert_eq!(frames_seen(sprite(0, ONCE), 4), [0, 1, 2, 3]);
        assert_eq!(frames_seen(sprite(3, REVERSE), 4), [3, 2, 1, 0]);
        assert_eq!(frames_seen(sprite(0, 5), 3), [0, 1, 2, 0, 1, 2]);
        assert_eq!(frames_seen(sprite(0, 0), 3), [0]);
        assert_eq!(frames_seen(sprite(0, LOOP), 3).len(), LOOP_LIMIT as usize + 1);
        let mut s = sprite(0, ONCE);
        s.advance(4);
        assert_eq!(s.pixel(), (82, 79));
    }
}
