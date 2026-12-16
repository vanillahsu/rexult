//! 受傷閃紅（Exult `Actor::reduce_health`）：聖者重傷時整個畫面閃紅，其他情形人物紅框；
//! 中毒、魅惑等狀態另外描各自的顏色（Exult `Actor::paint`）。

use std::collections::HashMap;

use rexult_data::combat::{CHARMED, CURSED, PARALYZED, POISONED};
use rexult_data::render::Edge;

use super::GameView;

const PROTECTION: u32 = 9;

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

/// 這個人要描什麼顏色的邊（`hit`：剛挨打，蓋過狀態）。
fn edge(flags: u64, hit: bool) -> Option<Edge> {
    let has = |f: u32| flags >> f & 1 != 0;
    [(hit, Edge::Hit), (has(CHARMED), Edge::Charmed), (has(PARALYZED), Edge::Paralyzed), (has(PROTECTION), Edge::Protected), (has(CURSED), Edge::Cursed), (has(POISONED), Edge::Poisoned)]
        .into_iter()
        .find(|e| e.0)
        .map(|e| e.1)
}

#[derive(Default)]
pub(super) struct Hurt {
    screen: u32,
    /// 這次閃紅畫出來過了沒：沒畫過之前不倒數，免得還沒看到就結束。
    painted: bool,
    outlined: HashMap<usize, u32>,
    /// 上次看到要描邊的人（用來發現狀態變了、需要重畫）。
    shown: Vec<(usize, Edge)>,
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

    pub(super) fn outline(&mut self, npc: usize) {
        self.outlined.insert(npc, OUTLINE_TICKS);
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
            Flash::Outline => self.hurt.outline(npc),
        }
        self.dirty = true;
    }

    /// 要描邊的人與顏色。
    fn edges(&self) -> Vec<(usize, Edge)> {
        let Ok(l) = &self.data else { return Vec::new() };
        l.map.npcs.iter().enumerate().filter(|(_, n)| !n.unused && n.shape != 0).filter_map(|(i, n)| Some((i, edge(n.flags, self.hurt.outlined.contains_key(&i))?))).collect()
    }

    /// 要描邊的人所在的格子。
    pub(super) fn outlined_tiles(&self) -> Vec<(u16, u16, Edge)> {
        let Ok(l) = &self.data else { return Vec::new() };
        self.edges().into_iter().filter_map(|(i, e)| l.map.npcs.get(i).map(|n| n.display_pos()).map(|p| (p.0, p.1, e))).collect()
    }

    /// 中毒、解毒之類沒有計時器：和上次不同就重畫。
    pub(super) fn watch_edges(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let now = self.edges();
        if now != self.hurt.shown {
            self.hurt.shown = now;
            self.dirty = true;
            cx.notify();
        }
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
    fn a_hit_shows_over_any_state_and_charm_over_poison() {
        let flags = |f: &[u32]| f.iter().fold(0u64, |a, &f| a | 1 << f);
        assert_eq!(edge(0, false), None);
        assert_eq!(edge(flags(&[POISONED]), false), Some(Edge::Poisoned));
        assert_eq!(edge(flags(&[POISONED, CURSED]), false), Some(Edge::Cursed));
        assert_eq!(edge(flags(&[CURSED, PROTECTION]), false), Some(Edge::Protected));
        assert_eq!(edge(flags(&[PROTECTION, PARALYZED]), false), Some(Edge::Paralyzed));
        assert_eq!(edge(flags(&[PARALYZED, CHARMED]), false), Some(Edge::Charmed));
        assert_eq!(edge(flags(&[CHARMED]), true), Some(Edge::Hit));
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
