//! 中毒、睡著與麻痺（Exult `Npc_poison_timer`／`Npc_sleep_timer`／`Npc_flag_timer`）。旗標以 usecode 虛擬機的為準，
//! 這裡只管隊伍成員的持續時間與傷害。

use super::*;

pub(super) use combat::{ASLEEP, PARALYZED, POISONED};

/// 物件旗標：防護（武器能力無效）。
const PROTECTION: u32 = 9;

/// 一位隊員身上還剩多久（單位是 250ms 的 tick）。
#[derive(Default)]
pub(super) struct Ailment {
    sleep_left: u32,
    poison_left: u32,
    poison_wait: u32,
    paralysis_left: u32,
}

impl GameView {
    pub(super) fn status_tick(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let members: Vec<(usize, usize)> = l.map.npcs.iter().enumerate().take(l.base_npcs).filter(|(i, n)| (*i == 0 || n.follow) && !n.unused).map(|(i, n)| (i, n.num)).collect();
        for (i, num) in members {
            let talk = self.talk.read(cx);
            let (asleep, poisoned) = (talk.npc_flag(num, ASLEEP), talk.npc_flag(num, POISONED));
            let paralyzed = talk.npc_flag(num, PARALYZED);
            let mut roll = |n: u32| self.rand(n);
            // Exult：60–120 秒。
            let paralysis = 240 + roll(240);
            let (sleep, first_hurt, poison) = (20 + roll(20), 40 + roll(40), 240 + roll(480));
            let (next_hurt, bite) = (40 + roll(40), roll(3) as i64);
            let Ok(l) = &mut self.data else { return };
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            // 狀態視窗讀的是 NPC 身上的旗標。
            let bits = (asleep as u64) << ASLEEP | (poisoned as u64) << POISONED | (paralyzed as u64) << PARALYZED;
            n.flags = n.flags & !(1 << ASLEEP | 1 << POISONED | 1 << PARALYZED) | bits;
            if !asleep && !poisoned && !paralyzed {
                self.ailments.remove(&num);
                continue;
            }
            let a = self.ailments.entry(num).or_default();
            let (mut woke, mut cured, mut died) = (false, false, false);
            if asleep {
                if a.sleep_left == 0 {
                    a.sleep_left = sleep;
                } else {
                    a.sleep_left -= 1;
                    // 被打昏的人不會自己醒。
                    woke = a.sleep_left == 0 && n.props[3] > 0;
                    // 時間到了但還昏迷著：下一個 tick 再看。
                    if a.sleep_left == 0 && !woke {
                        a.sleep_left = 1;
                    }
                }
            } else {
                a.sleep_left = 0;
            }
            if poisoned {
                if a.poison_left == 0 {
                    (a.poison_left, a.poison_wait) = (poison, first_hurt);
                } else {
                    a.poison_left -= 1;
                    cured = a.poison_left == 0;
                    a.poison_wait = a.poison_wait.saturating_sub(1);
                    if a.poison_wait == 0 && !cured {
                        a.poison_wait = next_hurt;
                        n.props[3] -= bite;
                        died = i != 0 && n.is_dying();
                        if i == 0 && bite > 0 {
                            self.status = if n.props[3] <= 0 { "你昏倒了".into() } else { format!("毒性發作（剩 {}）", n.props[3]).into() };
                            cx.notify();
                        }
                    }
                }
            } else {
                a.poison_left = 0;
            }
            let mut freed = false;
            if !paralyzed {
                a.paralysis_left = 0;
            } else if a.paralysis_left == 0 {
                a.paralysis_left = paralysis;
            } else {
                a.paralysis_left -= 1;
                freed = a.paralysis_left == 0;
            }
            if freed {
                n.flags &= !(1 << PARALYZED);
                self.talk.update(cx, |t, _| t.clear_npc_flag(num, PARALYZED));
            }
            if woke {
                n.flags &= !(1 << ASLEEP);
                self.talk.update(cx, |t, _| t.clear_npc_flag(num, ASLEEP));
            }
            if cured {
                if let Ok(l) = &mut self.data {
                    if let Some(n) = l.map.npcs.get_mut(i) {
                        n.flags &= !(1 << POISONED);
                    }
                }
                self.talk.update(cx, |t, _| t.clear_npc_flag(num, POISONED));
            }
            if died {
                self.bury(i, cx);
            }
        }
    }

    /// 被帶能力的武器打中（有防護的人不受影響）。
    pub(super) fn hit_affliction(&mut self, i: usize, flag: u32, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.get(i).filter(|n| !n.unused) else { return };
        let (num, name) = (n.num, if i == 0 { "你".to_string() } else { n.name.clone() });
        if self.talk.read(cx).npc_flag(num, PROTECTION) || !self.afflict(i, flag, cx) {
            return;
        }
        let what = match flag {
            POISONED => "中毒了",
            PARALYZED => "麻痺了",
            _ => "睡著了",
        };
        self.status = format!("{name}{what}").into();
        cx.notify();
    }

    /// 力場讓 NPC `i` 中毒或睡著；回傳有沒有生效（生效的力場會消失）。
    pub(super) fn afflict(&mut self, i: usize, flag: u32, cx: &mut Context<Self>) -> bool {
        let Ok(l) = &self.data else { return false };
        // 只有隊伍成員有持續時間；怪物中了也不會好，所以不對它們生效。
        let Some(num) = l.map.npcs.get(i).filter(|n| (i == 0 || n.follow) && i < l.base_npcs).map(|n| n.num) else { return false };
        if self.talk.read(cx).npc_flag(num, flag) {
            return false;
        }
        self.talk.update(cx, |t, _| t.set_npc_flag(num, flag));
        self.talk.read(cx).npc_flag(num, flag)
    }
}
