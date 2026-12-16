//! 受傷閃紅（Exult `Actor::reduce_health`）：聖者重傷時整個畫面閃紅，其他情形人物紅框。

use std::collections::HashMap;

use super::GameView;

/// 傷害種類 3：閃電、毒、挨餓、寒凍共用同一個值（Exult `Damage_type`）。
const LIGHTNING: u8 = 3;
/// 特效每 200ms 一拍：整片閃紅大約 100ms，紅框大約 200～400ms。
const SCREEN_TICKS: u32 = 1;
const OUTLINE_TICKS: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flash {
    Screen,
    Outline,
}

/// `old`／`max`：受傷前的生命與上限。
fn hurt_flash(avatar: bool, lost: i64, old: i64, max: i64, kind: u8) -> Flash {
    if avatar && (lost >= max / 3 || old < max / 4 || kind == LIGHTNING) {
        Flash::Screen
    } else {
        Flash::Outline
    }
}

#[derive(Default)]
pub(super) struct Hurt {
    screen: u32,
    /// 這次閃紅畫出來過了沒：沒畫過之前不倒數，免得還沒看到就結束。
    painted: bool,
    outlined: HashMap<usize, u32>,
}

impl Hurt {
    pub(super) fn idle(&self) -> bool {
        self.screen == 0 && self.outlined.is_empty()
    }

    pub(super) fn tick(&mut self) {
        if self.painted {
            self.screen = self.screen.saturating_sub(1);
        }
        self.outlined.retain(|_, left| {
            *left = left.saturating_sub(1);
            *left > 0
        });
    }

    pub(super) fn screen(&self) -> bool {
        self.screen > 0
    }

    pub(super) fn drawn(&mut self) {
        self.painted = true;
    }

    fn start_screen(&mut self) {
        (self.screen, self.painted) = (SCREEN_TICKS, false);
    }
}

impl GameView {
    /// 第 `npc` 號人剛扣了 `lost` 點。
    pub(super) fn flash_hurt(&mut self, npc: usize, lost: i64, kind: u8) {
        let Some(n) = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(npc)) else { return };
        match hurt_flash(npc == 0, lost, n.props[3] + lost, n.props[0], kind) {
            Flash::Screen => self.hurt.start_screen(),
            Flash::Outline => {
                self.hurt.outlined.insert(npc, OUTLINE_TICKS);
            }
        }
        self.dirty = true;
    }

    /// 要畫紅框的人所在的格子。
    pub(super) fn outlined_tiles(&self) -> Vec<(u16, u16)> {
        let Ok(l) = &self.data else { return Vec::new() };
        self.hurt.outlined.keys().filter_map(|&i| l.map.npcs.get(i)).map(|n| n.display_pos()).map(|p| (p.0, p.1)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_red_screen_lasts_until_it_has_been_drawn() {
        let mut h = Hurt::default();
        h.start_screen();
        h.tick();
        assert!(h.screen());
        h.drawn();
        h.tick();
        assert!(h.idle());
    }

    #[test]
    fn only_a_badly_hurt_avatar_turns_the_screen_red() {
        assert_eq!(hurt_flash(true, 2, 30, 30, 0), Flash::Outline);
        assert_eq!(hurt_flash(true, 10, 30, 30, 0), Flash::Screen);
        assert_eq!(hurt_flash(true, 1, 6, 30, 0), Flash::Screen);
        assert_eq!(hurt_flash(true, 1, 30, 30, LIGHTNING), Flash::Screen);
        assert_eq!(hurt_flash(false, 20, 6, 30, LIGHTNING), Flash::Outline);
    }
}
