//! 蛇島的寒冷（Exult `Actor::check_temperature`）：聖者身上有 `freeze` 旗標時，
//! 隊伍裡穿得不夠的人每個遊戲分鐘更冷一點，冷到一定程度開始掉血。

use super::*;
use rexult_data::monsters::slot;

/// 聖者身上的「這裡很冷」旗標（`Obj_flags::freeze`），全隊共用。
const FREEZE: u32 = 37;
/// 行程「原地等待」：沒跟著走的人不管。
const WAIT: u8 = 15;
const MAX_TEMPERATURE: i64 = 63;
/// 體溫到這裡就不再自然回血。
const NO_MENDING: i64 = 50;
/// `freezing_damage`：喊痛、閃紅，不流血。
const DAMAGE_KIND: u8 = 3;

/// `TEXT.FLX` 0x400 起的喊話（Exult `items.h`）：依體溫每 10 度一組。
const CHILL: [(usize, usize); 7] = [(0x9e, 0xa0), (0xa1, 0xa3), (0xa4, 0xa6), (0xa7, 0xa9), (0xb6, 0xb8), (0xb9, 0xbb), (0xbc, 0xbd)];
/// 在冷的地方穿暖了：30 度以下、30 度以上。
const WARMING_IN_COLD: [(usize, usize); 2] = [(0xaa, 0xb0), (0xb1, 0xb5)];
/// 離開冷的地方。
const WARMING_UP: [(usize, usize); 2] = [(0xbe, 0xc1), (0xc2, 0xc5)];

/// 天生不怕冷的隊員（Exult 蛇島 `shape_info.txt` 的 `actor_flags`）。
pub(super) fn cold_immune(shape: u16) -> bool {
    matches!(shape, 214 | 354 | 478 | 658 | 691 | 725 | 734 | 744 | 747 | 862 | 867 | 945)
}

/// 一件衣物擋多少寒（蛇島 `shape_info.txt` 的 `warmth_data`）。
fn garment(shape: u16, frame: u8) -> i64 {
    match (shape, frame & 31) {
        (383 | 541 | 666 | 686 | 836, _) | (542, 0..=1 | 3..) => 5,
        (542, 2) => 15,
        (1004, 0) => 10,
        (1004, 1 | 4) => 35,
        (1004, 2) => -8,
        (1004, 3) => 20,
        (1013 | 574, _) => 10,
        (227, 0) => 30,
        (227, 1..=4) => 70,
        (587, 0 | 4) => 85,
        (587, 1) => 65,
        (587, 2) => 50,
        (587, 3) => 95,
        (587, 5) => 75,
        (587, 6) => 80,
        (419, _) => -9,
        (569, _) => 20,
        (570, _) => -8,
        (571 | 575 | 576 | 580, _) => -5,
        (573, _) => -10,
        (579, 0) => 7,
        (579, _) => 20,
        (677, _) => 4,
        _ => 0,
    }
}

/// 身上的保暖度；100 以上才不會越來越冷。`worn` 是（穿戴欄位, shape, frame）。
fn warmth(worn: impl Iterator<Item = (u8, u16, u8)>) -> i64 {
    -75 + worn.filter(|w| matches!(w.0, slot::HEAD | slot::CLOAK | slot::FEET | slot::TORSO | slot::GLOVES | slot::LEGS)).map(|w| garment(w.1, w.2)).sum::<i64>()
}

/// 過了一分鐘的新體溫，以及這時可能喊的那一組話。`cold`：保暖度（在冷的地方）。
fn change(temperature: i64, cold: Option<i64>) -> (i64, Option<(usize, usize)>) {
    let pick = |t: i64, pair: [(usize, usize); 2]| pair[usize::from(t >= 30)];
    match cold {
        None if temperature <= 0 => (0, None),
        None => {
            let t = (temperature - 5).max(0);
            (t, Some(pick(t, WARMING_UP)))
        }
        Some(warmth) if warmth >= 100 => {
            if temperature <= 0 {
                return (0, None);
            }
            let t = (temperature - 1 - (warmth - 100) / 10).max(0);
            (t, Some(pick(t, WARMING_IN_COLD)))
        }
        Some(warmth) => {
            let t = (temperature + 1 + (100 - warmth) / 20).min(MAX_TEMPERATURE);
            (t, CHILL.get((t / 10) as usize).copied())
        }
    }
}

/// 體溫分五級（Exult `Actor::get_temperature_zone`），就是狀態板的影格。
fn zone(temperature: i64) -> u8 {
    match temperature {
        ..15 => 1,
        15..25 => 2,
        25..40 => 3,
        40..50 => 4,
        _ => 5,
    }
}

impl GameView {
    /// 狀態板要用哪個影格：聖者身上沒有「這裡很冷」旗標就是平常的。
    pub(super) fn chill_frame(&self, who: usize, cx: &gpui::App) -> u8 {
        let talk = self.talk.read(cx);
        if self.is_si && talk.npc_flag(0, FREEZE) {
            zone(talk.temperature(who))
        } else {
            0
        }
    }

    /// 冷到不能自然回血。
    pub(super) fn freezing(&self, num: usize, shape: u16, cx: &Context<Self>) -> bool {
        self.is_si && !cold_immune(shape) && self.talk.read(cx).temperature(num) >= NO_MENDING
    }

    /// 過了一個遊戲分鐘。
    pub(super) fn cold_tick(&mut self, cx: &mut Context<Self>) {
        if !self.is_si {
            return;
        }
        let freeze = self.talk.read(cx).npc_flag(0, FREEZE);
        let Ok(l) = &self.data else { return };
        let party: Vec<(usize, usize, u16, u8, i64)> = l
            .map
            .npcs
            .iter()
            .take(l.base_npcs)
            .enumerate()
            .filter(|&(i, n)| !n.unused && n.shape != 0 && (i == 0 || n.follow) && !n.is_dying())
            .map(|(i, n)| {
                let worn = if i == 0 {
                    warmth(self.worn.iter().filter_map(|w| self.inventory.iter().find(|it| it.shape == w.1).map(|it| (w.0, it.shape, it.frame))))
                } else {
                    warmth(self.npc_worn(&n.items).into_iter().filter_map(|(sl, at)| n.items.get(at).map(|it| (sl, it.shape, it.frame))))
                };
                (i, n.num, n.shape, n.schedule_type, worn)
            })
            .collect();
        for (i, num, shape, schedule, worn) in party {
            if freeze && (cold_immune(shape) || schedule == WAIT) {
                continue;
            }
            let before = self.talk.read(cx).temperature(num);
            let (after, lines) = change(before, freeze.then_some(worn));
            if after != before {
                self.talk.update(cx, |t, _| t.set_temperature(num, after));
            }
            // Exult：三次裡出聲一次，掉血也只在出聲的那次。
            let Some(lines) = lines.filter(|_| self.rand(3) == 0) else { continue };
            self.shout(i, lines);
            let lost = match (freeze && worn < 100, after / 10) {
                (true, 5) => 1,
                (true, 6) => 1 + i64::from(self.rand(3)),
                _ => continue,
            };
            let Ok(l) = &mut self.data else { return };
            let Some(n) = l.map.npcs.get_mut(i).filter(|n| !n.invulnerable) else { continue };
            n.props[3] -= lost;
            let dying = n.is_dying();
            self.dirty = true;
            self.wounded(i, lost, DAMAGE_KIND);
            // 聖者的死亡由 `check_avatar_death` 處理。
            if dying && i != 0 {
                self.bury(i, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn temperature_zones_follow_exult() {
        let zones = [0, 14, 15, 24, 25, 39, 40, 49, 50, 63].map(super::zone);
        assert_eq!(zones, [1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
    }

    // 不能 `use super::*`：gpui 的 `test` 巨集會蓋掉內建的。
    use super::{change, slot, warmth, CHILL, WARMING_IN_COLD, WARMING_UP};

    #[test]
    fn clothes_keep_the_cold_out() {
        assert_eq!(warmth(std::iter::empty()), -75);
        let dressed = [(slot::CLOAK, 227, 1), (slot::TORSO, 569, 0), (slot::FEET, 587, 0), (slot::BELT, 587, 3)];
        assert_eq!(warmth(dressed.into_iter()), -75 + 70 + 20 + 85, "腰帶上的不算");
    }

    #[test]
    fn temperature_rises_in_the_cold_and_falls_outside() {
        assert_eq!(change(0, Some(-75)), (9, Some(CHILL[0])));
        assert_eq!(change(60, Some(-75)), (63, Some(CHILL[6])), "最高 63");
        assert_eq!(change(40, Some(120)), (37, Some(WARMING_IN_COLD[1])));
        assert_eq!(change(0, Some(100)), (0, None));
        assert_eq!(change(12, None), (7, Some(WARMING_UP[0])));
        assert_eq!(change(0, None), (0, None));
    }
}
