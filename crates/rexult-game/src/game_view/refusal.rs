//! 放下或拖動做不到時的回饋：游標閃一下、有些附失敗聲（Exult `drag.cc`、`Mouse::flash_shape`）。

use crate::clock::Instant;
use std::time::Duration;

use gpui_kit::Context;

use super::GameView;

/// 游標閃多久。
const FLASH: Duration = Duration::from_millis(600);

/// 做不到的種類。
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Refusal {
    /// 放不下去：紅叉加失敗聲。
    No,
    /// 伸手拿不到：紅叉，沒有聲音。
    Unreachable,
    TooHeavy,
    OutOfRange,
    WontFit,
    /// 太高。
    Blocked,
}

impl Refusal {
    /// `POINTERS.SHP` 的影格（Exult `Mouse_shapes`）。
    fn frame(self) -> usize {
        match self {
            Refusal::No | Refusal::Unreachable => 1,
            Refusal::TooHeavy => 3,
            Refusal::OutOfRange => 4,
            Refusal::WontFit => 6,
            Refusal::Blocked => 49,
        }
    }

    fn sounds(self) -> bool {
        matches!(self, Refusal::No | Refusal::TooHeavy | Refusal::Blocked)
    }
}

impl GameView {
    pub(super) fn refuse(&mut self, kind: Refusal, why: impl Into<gpui_kit::SharedString>, cx: &mut Context<Self>) {
        self.status = why.into();
        self.flash = Some((kind.frame(), Instant::now() + FLASH));
        if kind.sounds() {
            // 黑門 76 號；蛇島同一個聲音是 43 號（Exult `bgconv`）。
            self.music.sfx(if self.is_si { 43 } else { 76 });
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLASH).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    /// 還在閃的游標影格。
    pub(super) fn flashing(&self) -> Option<usize> {
        self.flash.filter(|f| Instant::now() < f.1).map(|f| f.0)
    }

    /// 放下了（黑門 74 號、蛇島 134 號）。
    pub(super) fn dropped_sound(&mut self) {
        self.music.sfx(if self.is_si { 134 } else { 74 });
    }
}
