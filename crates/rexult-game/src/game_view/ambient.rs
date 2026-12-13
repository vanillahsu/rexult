//! 附近物件的環境音。和 Exult 不同：同時只播最近的一個聲源。

use super::GameView;
use rexult_data::game::GameKind;

/// 聽得到的距離（格）。
const REACH: u16 = 16;
/// 世界 tick 與動畫一格的長度（毫秒）。
const TICK_MS: u32 = 250;
const FRAME_MS: u32 = 100;

impl GameView {
    /// 每個世界 tick：換到最近的聲源，隨距離調音量；附近沒有就停。
    pub(super) fn ambient_tick(&mut self) {
        self.ambient_wait = self.ambient_wait.saturating_sub(1);
        let game = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let Some((x, y)) = self.avatar() else { return };
        let Ok(l) = &self.data else { return };
        let chunks = |v: u16| (v.saturating_sub(REACH) / 16)..=((v + REACH) / 16).min(191);
        let nearest = chunks(y)
            .flat_map(|cy| chunks(x).map(move |cx| usize::from(cy) * 192 + usize::from(cx)))
            .filter_map(|c| l.map.objects.get(c))
            .flatten()
            .filter_map(|o| {
                let d = o.tx.abs_diff(x).max(o.ty.abs_diff(y));
                let a = rexult_data::ambient::of(game, o.shape).filter(|a| a.frame.is_none_or(|f| f == o.frame))?;
                (d <= REACH).then_some((d, a, o.shape))
            })
            .min_by_key(|&(d, ..)| d);
        let Some((d, a, shape)) = nearest else {
            self.music.hush_ambient();
            return;
        };
        let animated = l.infos.get(shape).animated;
        let cycle = (0..32u8).rev().find(|&f| l.renderer.has_frame(shape, f)).map_or(1, |f| u32::from(f) + 1);
        // 表裡的音量百分比是配 Exult 的數位音效包用的；原版音色本身已有大小之分，這裡只依距離衰減。
        let volume = 1.0 - f32::from(d) / f32::from(REACH + 1);
        // 最近的聲源換了種類：舊的不必等它播完。
        if self.ambient_source != a.sfx {
            self.ambient_source = a.sfx;
            self.ambient_wait = 0;
            self.music.hush_ambient();
        }
        if self.music.ambient_busy(volume) || self.ambient_wait > 0 || self.rand(100) >= u32::from(a.chance) {
            return;
        }
        // 有動畫的物件每輪動畫出聲一次（Exult `Frame_animator`）；沒動畫的接著播。
        if animated && !a.looping() {
            self.ambient_wait = (cycle * FRAME_MS).div_ceil(TICK_MS).min(255) as u8;
        }
        let num = a.pick(self.ambient_turn, self.rand(1000));
        self.ambient_turn = self.ambient_turn.wrapping_add(1);
        self.music.ambient(i64::from(num), a.looping());
    }
}
