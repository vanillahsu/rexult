//! 打鬥的回饋：喊叫、血跡、命中聲與戰鬥音樂（Exult `combat.cc`、`Actor::reduce_health`）。

use std::collections::{HashMap, HashSet};

use gpui_kit::Context;
use rexult_data::combat::{mode, GOBLINS};
use rexult_data::map::{FixedObject, ObjKind};

use super::GameView;

/// `TEXT.FLX` 0x400 起的喊話（Exult `items.h`）。
const OUCH: (usize, usize) = (0x29, 0x2c);
const TO_BATTLE: (usize, usize) = (0x39, 0x3b);
const TAUNT: (usize, usize) = (0x53, 0x59);
const SCREAM: (usize, usize) = (0x37, 0x37);
const FLEEING: (usize, usize) = (0x48, 0x52);
/// 蛇島哥布林自己的一套。
const GOBLIN_OUCH: (usize, usize) = (0xcc, 0xcc);
const GOBLIN_TO_BATTLE: (usize, usize) = (0xda, 0xda);
const GOBLIN_TAUNT: (usize, usize) = (0xcd, 0xce);
const GOBLIN_SCREAM: (usize, usize) = (0xd4, 0xd4);
const GOBLIN_FLEEING: (usize, usize) = (0xd5, 0xd9);

const BLOOD: u16 = 912;

#[derive(Default)]
pub(super) struct Gore {
    /// 流血中的人 → 還剩幾拍（每拍 250ms）。
    bleeding: HashMap<usize, u32>,
    /// 這一仗喊過開戰、喊過逃命的人。
    yelled: HashSet<usize>,
    fled: HashSet<usize>,
    /// 這一仗打了幾拍、有沒有敵人死掉。
    length: u32,
    slain: bool,
}

/// 打鬥中要換上的曲子。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Song {
    Danger,
    Attacked,
}

/// Exult：隊伍不在戰鬥模式時，附近有敵人只放危險曲（`Combat_schedule::danger_music`）；
/// 進了戰鬥模式（`start_battle`）或隊伍挨打了才換交戰曲。`None` = 照舊。
fn fight_song(starting: bool, danger: bool, fighting: bool, hit: bool) -> Option<Song> {
    match (fighting || hit, starting) {
        (true, _) if starting || danger => Some(Song::Attacked),
        (false, true) => Some(Song::Danger),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(super) enum Cry {
    Ouch,
    Charge,
    Flee,
}

impl GameView {
    /// 戰鬥曲目：參數是黑門的編號（Exult `bgconvsong`：蛇島少 9）。
    pub(super) fn combat_song(&mut self, track: i64, repeat: bool) {
        self.music.play(self.combat_track(track), repeat);
    }

    pub(super) fn combat_track(&self, track: i64) -> i64 {
        if self.is_si {
            track - 9
        } else {
            track
        }
    }

    fn goblin(&self, npc: usize) -> bool {
        self.is_si && self.data.as_ref().is_ok_and(|l| l.map.npcs.get(npc).is_some_and(|n| GOBLINS.contains(&n.shape)))
    }

    /// 這個人喊一聲（不會叫的生物、睡著或死掉的除外）。
    fn cry(&mut self, npc: usize, cry: Cry) {
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.get(npc).filter(|n| !n.unused && !n.knocked_out()) else { return };
        if l.monsters.get(&n.shape).is_some_and(|m| m.cant_yell) {
            return;
        }
        let goblin = self.goblin(npc);
        let lines = match cry {
            Cry::Ouch => [OUCH, GOBLIN_OUCH],
            // 開戰時先喊衝，之後是叫陣。
            Cry::Charge if self.gore.yelled.insert(npc) => {
                if self.rand(2) == 0 {
                    return;
                }
                [TO_BATTLE, GOBLIN_TO_BATTLE]
            }
            Cry::Charge => {
                if self.rand(20) != 0 {
                    return;
                }
                [TAUNT, GOBLIN_TAUNT]
            }
            Cry::Flee => {
                if !self.gore.fled.insert(npc) || self.rand(3) == 0 {
                    return;
                }
                if self.rand(4) == 0 {
                    [FLEEING, GOBLIN_FLEEING]
                } else {
                    [SCREAM, GOBLIN_SCREAM]
                }
            }
        };
        self.shout(npc, lines[usize::from(goblin)]);
    }

    /// 一輪打鬥裡出手與逃跑的人出聲。
    pub(super) fn battle_cries(&mut self, attackers: &[usize], fled: &[usize]) {
        for &i in attackers {
            self.cry(i, Cry::Charge);
        }
        for &i in fled {
            self.cry(i, Cry::Flee);
        }
    }

    /// 第 `npc` 號人剛被扣了 `lost` 點：重傷時喊痛，一般傷害可能開始流血。
    pub(super) fn wounded(&mut self, npc: usize, lost: i64, kind: u8) {
        if lost <= 0 {
            return;
        }
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.get(npc).filter(|n| !n.unused) else { return };
        // 無敵的人不受傷（Exult 在這之前就返回）。
        if n.invulnerable {
            return;
        }
        let (half, health) = (n.props[0] / 2, n.props[3]);
        let bloodless = l.monsters.get(&n.shape).is_some_and(|m| m.cant_bleed);
        if health + lost >= half && health < half && self.rand(2) == 0 {
            self.cry(npc, Cry::Ouch);
        }
        self.flash_hurt(npc, lost, kind);
        let Ok(l) = &self.data else { return };
        if l.map.npcs.get(npc).is_none() {
            return;
        }
        if kind == 0 && !bloodless && i64::from(self.rand(10)) < lost {
            // 1 到 3 分鐘。
            let ticks = 240 + self.rand(480);
            self.gore.bleeding.insert(npc, ticks);
            self.bleed(npc);
        }
    }

    /// 腳下滴一灘血；已經有的就變大。
    fn bleed(&mut self, npc: usize) {
        let flip = if self.rand(2) == 0 { 32 } else { 0 };
        let small = self.rand(2) as u8;
        let Ok(l) = &mut self.data else { return };
        let Some(n) = l.map.npcs.get(npc) else { return };
        let ((x, y), z) = (n.cur, n.tz);
        let Some(list) = l.map.objects.get_mut((y as usize / 16) * 192 + x as usize / 16) else { return };
        match list.iter_mut().find(|o| o.shape == BLOOD && (o.tx, o.ty, o.tz) == (x, y, z) && o.frame & 31 <= 3) {
            Some(o) if o.frame & 31 < 3 => o.frame = ((o.frame & 31) + 1) | flip,
            Some(_) => return,
            None => list.push(FixedObject { kind: ObjKind::Loose, tx: x, ty: y, tz: z, shape: BLOOD, frame: small | flip, quality: 0, temporary: true }),
        }
        self.dirty = true;
    }

    /// 每拍：流血的人邊走邊滴。
    pub(super) fn drip(&mut self) {
        let Ok(l) = &self.data else { return };
        self.gore.bleeding.retain(|&i, left| {
            *left = left.saturating_sub(1);
            *left > 0 && l.map.npcs.get(i).is_some_and(|n| !n.unused && n.props[3] < n.props[0])
        });
        let mut due: Vec<usize> = self.gore.bleeding.iter().filter(|&(_, &left)| left % 3 == 0).map(|(&i, _)| i).collect();
        due.sort_unstable();
        for i in due {
            self.bleed(i);
        }
    }

    /// 武器打中的聲音（沒有傷害的武器不出聲）。
    pub(super) fn hit_sound(&self, weapon: u16, ranged: bool) -> Option<i64> {
        let l = self.data.as_ref().ok()?;
        l.weapons.get(&weapon).filter(|&&w| w > 0)?;
        // Exult `play_hit_sfx`：黑門的 1、37、4 號；蛇島是 `bgconv` 換過的編號。
        let (bg, si) = match (ranged, weapon) {
            (true, _) => (1, 80),
            (false, 604) => (37, 95),
            _ => (4, 125),
        };
        Some(if self.is_si { si } else { bg })
    }

    /// 一輪打鬥的音樂：敵人逼近或開打時換曲；打完了放勝利曲，敵人跑掉（沒人死）放餘悸曲。
    /// `hit`：這一輪隊伍有人挨打。
    pub(super) fn battle_music(&mut self, engaged: bool, hit: bool, cx: &mut Context<Self>) {
        if engaged {
            let starting = self.rt.battle == 0;
            if starting {
                (self.gore.length, self.gore.slain) = (0, false);
            }
            // 看實際在放的曲子：中途被音樂蛋或劇情換掉的就不管它（Exult 同樣如此）。
            let danger = self.music.current.is_some_and(|t| i64::try_from(t) == Ok(self.combat_track(10)));
            if let Some(song) = fight_song(starting, danger, self.combat, hit) {
                // 開打時兩首交戰曲隨機挑；危險曲中途挨打固定換第一首。
                let track = match song {
                    Song::Danger => 10,
                    Song::Attacked if starting && self.rand(2) != 0 => 12,
                    Song::Attacked => 11,
                };
                self.combat_song(track, true);
            }
            self.rt.battle = 24;
        } else if self.rt.battle > 0 {
            self.rt.battle -= 1;
            if self.rt.battle == 0 {
                self.battle_over(cx);
            }
        } else if self.music.current.is_some_and(|t| [10, 11, 12].iter().any(|&s| i64::try_from(t) == Ok(self.combat_track(s)))) {
            // 打鬥沒有我們在算，曲子卻還是交戰曲（劇情或蛋放的、存檔讀回來的）：和 Exult `danger_music` 一樣，
            // 附近沒有敵人了就換成「脫離危險」那首，不要一直放下去。
            self.combat_song(18, false);
        } else if self.music.current.is_some_and(|t| [9, 15, 16, 17, 18].iter().any(|&s| i64::try_from(t) == Ok(self.combat_track(s)))) && !self.music.muted && !self.music.is_playing() {
            // 收尾的曲子（勝利、脫離危險）只放一遍：放完回到主角附近的區域音樂。
            self.play_area_music();
        }
        if self.rt.battle > 0 {
            self.gore.length += 1;
        }
    }

    fn battle_over(&mut self, cx: &mut Context<Self>) {
        let secs = self.gore.length / 4;
        let track = if !self.gore.slain {
            18
        } else if secs > 15 && self.rand(60) < secs {
            9
        } else {
            15
        };
        self.combat_song(track, false);
        self.rt.battle = 0;
        self.gore.yelled.clear();
        self.gore.fled.clear();
        cx.notify();
    }

    /// 有敵人死了：場上沒有敵人就馬上收場（Exult `monster_died`）。
    pub(super) fn foe_died(&mut self, cx: &mut Context<Self>) {
        if self.rt.battle == 0 {
            return;
        }
        self.gore.slain = true;
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let fighting = l.map.npcs.iter().skip(1).any(|n| {
            !n.unused
                && !n.follow
                && n.alignment >= 2
                && !n.knocked_out()
                && (n.props[3] >= 3 || n.attack_mode == mode::BERSERK)
                && n.attack_mode != mode::FLEE
                && rexult_data::map::dist(n.cur, a.cur) <= 20
        });
        if !fighting {
            self.battle_over(cx);
        }
    }

    pub(super) fn forget_gore(&mut self) {
        self.gore = Gore::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn danger_music_until_the_party_fights_or_is_hit() {
        assert_eq!(fight_song(true, false, false, false), Some(Song::Danger));
        assert_eq!(fight_song(true, false, true, false), Some(Song::Attacked));
        assert_eq!(fight_song(true, false, false, true), Some(Song::Attacked));
        assert_eq!(fight_song(false, true, false, false), None);
        assert_eq!(fight_song(false, true, false, true), Some(Song::Attacked));
        assert_eq!(fight_song(false, true, true, false), Some(Song::Attacked));
        // 已經是交戰曲就不重換。
        assert_eq!(fight_song(false, false, true, true), None);
    }
}
