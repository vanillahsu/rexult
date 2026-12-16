//! 打鬥的回饋：喊叫、血跡、命中聲與戰鬥音樂（Exult `combat.cc`、`Actor::reduce_health`）。

use std::collections::{HashMap, HashSet};

use gpui_kit::Context;
use rexult_data::combat::mode;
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
/// Exult `shape_info.txt` 的 goblin 欄。
const GOBLINS: [u16; 5] = [354, 478, 691, 725, 744];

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

#[derive(Clone, Copy)]
pub(super) enum Cry {
    Ouch,
    Charge,
    Flee,
}

impl GameView {
    /// 戰鬥曲目：參數是黑門的編號（Exult `bgconvsong`：蛇島少 9）。
    pub(super) fn combat_song(&mut self, track: i64, repeat: bool) {
        let track = if self.is_si { track - 9 } else { track };
        self.music.play(track, repeat);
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
        let (half, health) = (n.props[0] / 2, n.props[3]);
        let bloodless = l.monsters.get(&n.shape).is_some_and(|m| m.cant_bleed);
        if health + lost >= half && health < half && self.rand(2) == 0 {
            self.cry(npc, Cry::Ouch);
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

    /// 一輪打鬥的音樂：剛開打換戰鬥曲；打完了放勝利曲，敵人跑掉（沒人死）放餘悸曲。
    pub(super) fn battle_music(&mut self, engaged: bool, cx: &mut Context<Self>) {
        if engaged {
            if self.battle == 0 {
                let t = if self.rand(2) == 0 { 11 } else { 12 };
                self.combat_song(t, true);
                (self.gore.length, self.gore.slain) = (0, false);
            }
            self.battle = 24;
        } else if self.battle > 0 {
            self.battle -= 1;
            if self.battle == 0 {
                self.battle_over(cx);
            }
        }
        if self.battle > 0 {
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
        self.battle = 0;
        self.gore.yelled.clear();
        self.gore.fled.clear();
        cx.notify();
    }

    /// 有敵人死了：場上沒有敵人就馬上收場（Exult `monster_died`）。
    pub(super) fn foe_died(&mut self, cx: &mut Context<Self>) {
        if self.battle == 0 {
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
