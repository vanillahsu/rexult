//! 遊戲用的時鐘。平常就是系統時間；測試與重播可以切到「虛擬時間」，只靠 [`advance`] 前進，
//! 這樣「按住某個鍵 0.15 秒」「淡出 1 秒」這類靠時間的邏輯每次跑都得到同樣的結果。

use std::ops::{Add, Sub};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

static VIRTUAL: AtomicBool = AtomicBool::new(false);
static OFFSET_US: AtomicU64 = AtomicU64::new(0);
static BASE: OnceLock<std::time::Instant> = OnceLock::new();

/// 一個時間點；用法和 `std::time::Instant` 一樣，但看的是這裡的時鐘。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instant(std::time::Instant);

impl Instant {
    pub fn now() -> Self {
        if VIRTUAL.load(Ordering::Relaxed) {
            let base = *BASE.get_or_init(std::time::Instant::now);
            Self(base + Duration::from_micros(OFFSET_US.load(Ordering::Relaxed)))
        } else {
            Self(std::time::Instant::now())
        }
    }

    pub fn duration_since(&self, earlier: Instant) -> Duration {
        self.0.saturating_duration_since(earlier.0)
    }

    pub fn elapsed(&self) -> Duration {
        Self::now().0.saturating_duration_since(self.0)
    }
}

impl Add<Duration> for Instant {
    type Output = Instant;
    fn add(self, d: Duration) -> Instant {
        Instant(self.0 + d)
    }
}

impl Sub<Instant> for Instant {
    type Output = Duration;
    fn sub(self, other: Instant) -> Duration {
        self.0.saturating_duration_since(other.0)
    }
}

/// 改用虛擬時間（從 0 開始，只有 [`advance`] 會讓它前進）。
#[cfg(test)]
pub fn use_virtual() {
    BASE.get_or_init(std::time::Instant::now);
    OFFSET_US.store(0, Ordering::Relaxed);
    VIRTUAL.store(true, Ordering::Relaxed);
}

/// 虛擬時間往前走。
#[cfg(test)]
pub fn advance(d: Duration) {
    OFFSET_US.fetch_add(d.as_micros() as u64, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_time_only_moves_when_told() {
        use_virtual();
        let t = Instant::now();
        assert_eq!(t.elapsed(), Duration::ZERO);
        advance(Duration::from_millis(150));
        assert_eq!(t.elapsed(), Duration::from_millis(150));
        assert_eq!(Instant::now() - t, Duration::from_millis(150));
        assert!(t + Duration::from_millis(200) > Instant::now());
    }
}
