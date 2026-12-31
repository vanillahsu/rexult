//! 中毒、睡著與麻痺（Exult `Npc_poison_timer`／`Npc_sleep_timer`／`Npc_flag_timer`）。旗標以 usecode 虛擬機的為準，
//! 這裡管隊伍與怪物的持續時間與傷害；居民只在劇情或法術給了會描邊的狀態時才管。

use super::*;
use rexult_data::items::strip;

pub(super) use combat::{ASLEEP, PARALYZED, POISONED};

/// 物件旗標：隱形、防護（武器能力無效）。
const INVISIBLE: u32 = 0;
const PROTECTION: u32 = 9;

/// 到期就解除的旗標和持續的 tick 數（最短, 幅度）：隱形與防護 60～80 秒，其餘 60～120 秒（Exult）。
/// Exult `Obj_flags::no_spell_casting`。
const NO_SPELL_CASTING: u32 = 31;
/// 法力被打掉時喊的話（Exult `first_magebane_struck`）。
const MAGEBANE_STRUCK: (usize, usize) = (0x9b, 0x9d);

const SPELLS: [(u32, u32, u32); 5] = [(INVISIBLE, 240, 80), (PROTECTION, 240, 80), (combat::MIGHT, 240, 240), (combat::CURSED, 240, 240), (combat::CHARMED, 240, 240)];

/// 居民要跟著虛擬機同步的狀態。日程上的睡覺不用旗標，不受影響。
const RESIDENT: u64 = 1 << ASLEEP | 1 << combat::CHARMED | 1 << combat::CURSED | 1 << PARALYZED | 1 << POISONED | 1 << PROTECTION;

/// 黑門裡睡著就不自動醒的人（Exult `Bg_dont_wake`：Horace 與 Penumbra）。
fn never_wakes(si: bool, num: usize, schedule: u8) -> bool {
    const SLEEP: u8 = 14;
    !si && schedule == SLEEP && matches!(num, 141 | 150)
}

/// 居民身上要計時的狀態。資料裡本來就有的（`innate`）不會自己解除（Exult 載入時不替它們
/// 啟動計時器）；解掉之後再中就照常計時。
fn expiring(now: u64, innate: &mut u64) -> u64 {
    *innate &= now;
    now & !*innate
}

/// 從原版載入的 NPC 資料計算居民自帶的狀態旗標（以 NPC 編號為鍵）。
pub(super) fn compute_innate(npcs: &[rexult_data::state::Npc], base: usize) -> std::collections::HashMap<usize, u64> {
    npcs.iter().enumerate().filter(|&(i, n)| !n.unused && !timed(i, n, base)).map(|(_, n)| (n.num, n.flags & RESIDENT)).filter(|&(_, f)| f != 0).collect()
}

/// 各人的狀態計時。
#[derive(Default)]
pub(super) struct Ailments {
    left: std::collections::HashMap<usize, Ailment>,
    /// 原版資料裡居民就有的狀態（以 NPC 編號）；`None` 表示尚未從 `Loaded::base_innate` 複製。
    innate: Option<std::collections::HashMap<usize, u64>>,
}

/// 一直都有期限的人：聖者、隊友和怪物。
fn timed(i: usize, n: &rexult_data::state::Npc, base: usize) -> bool {
    if i < base {
        i == 0 || n.follow
    } else {
        n.monster
    }
}

/// 沼澤靴（Exult `shape_info.txt` 的 `frame_powers`）。
fn swamp_boots(si: bool, shape: u16, frame: u8) -> bool {
    if si {
        shape == 587 && frame == 6
    } else {
        shape == 588
    }
}

/// 一位隊員身上還剩多久（單位是 250ms 的 tick）。
#[derive(Default)]
pub(super) struct Ailment {
    sleep_left: u32,
    poison_left: u32,
    poison_wait: u32,
    paralysis_left: u32,
    /// [`SPELLS`] 各自剩多久。
    spell_left: [u32; SPELLS.len()],
    /// 因睡著或麻痺而躺下了。
    down: bool,
}

impl GameView {
    pub(super) fn status_tick(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let base = l.base_npcs;
        let talk = self.talk.read(cx);
        let held = |num| [ASLEEP, combat::CHARMED, combat::CURSED, PARALYZED, POISONED, PROTECTION].into_iter().filter(|&f| talk.npc_flag(num, f)).fold(0u64, |a, f| a | 1 << f);
        let innate = self.rt.ailments.innate.get_or_insert_with(|| l.base_innate.clone());
        // （NPC 索引, 編號, 是居民的話要計時的狀態）
        let members: Vec<(usize, usize, Option<u64>)> = l
            .map
            .npcs
            .iter()
            .enumerate()
            .filter(|&(_, n)| !n.unused)
            .filter_map(|(i, n)| {
                if timed(i, n, base) {
                    return Some((i, n.num, None));
                }
                let now = held(n.num);
                // 剛好了、還躺著的也要走一趟才爬得起來。
                let down = self.rt.ailments.left.get(&n.num).is_some_and(|a| a.down);
                (i < base && ((now | n.flags & RESIDENT) != 0 || down)).then(|| {
                    let mut ticking = expiring(now, innate.entry(n.num).or_default());
                    if never_wakes(self.is_si, n.num, n.schedule_type) {
                        ticking &= !(1 << ASLEEP);
                    }
                    (i, n.num, Some(ticking))
                })
            })
            .collect();
        // 離隊或移除的不留記錄（編號會被新孵出的怪物重用）。
        self.rt.trod.retain(|num, _| members.iter().any(|m| m.1 == *num && m.2.is_none()));
        for &(i, num, _) in members.iter().filter(|m| m.2.is_none()) {
            self.swamp_step(i, num, cx);
        }
        for (i, num, resident) in members {
            let talk = self.talk.read(cx);
            let (asleep, poisoned) = (talk.npc_flag(num, ASLEEP), talk.npc_flag(num, POISONED));
            let paralyzed = talk.npc_flag(num, PARALYZED);
            let spells = SPELLS.map(|s| talk.npc_flag(num, s.0));
            // 怪物自己施的隱形只記在遊戲這邊。
            let own_invisible = self.rt.specials.get(&i).is_some_and(|s| s.invisible_left > 0);
            let mode = talk.attack_mode(num);
            let mut roll = |n: u32| self.rand(n);
            // Exult：60–120 秒。
            let paralysis = 240 + roll(240);
            let (sleep, first_hurt, poison) = (20 + roll(20), 40 + roll(40), 240 + roll(480));
            let (next_hurt, bite) = (40 + roll(40), roll(3) as i64);
            let lasts = SPELLS.map(|s| s.1 + roll(s.2));
            let Ok(l) = &mut self.data else { return };
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            if resident.is_none() {
                n.attack_mode = mode;
            }
            // 狀態視窗讀的是 NPC 身上的旗標。
            let bits = (asleep as u64) << ASLEEP | (poisoned as u64) << POISONED | (paralyzed as u64) << PARALYZED;
            let mut mask = 1u64 << ASLEEP | 1 << POISONED | 1 << PARALYZED;
            let mut bits = bits;
            for (&(flag, ..), &on) in SPELLS.iter().zip(&spells) {
                mask |= 1 << flag;
                bits |= u64::from(on || flag == INVISIBLE && own_invisible) << flag;
            }
            if resident.is_some() {
                mask = RESIDENT;
                bits &= RESIDENT;
            }
            let was_hidden = n.flags >> INVISIBLE & 1 != 0;
            n.flags = n.flags & !mask | bits;
            let hidden_changed = was_hidden != (n.flags >> INVISIBLE & 1 != 0);
            // 中過招的怪物好了就站起來。
            let rise = !asleep && !paralyzed && self.rt.ailments.left.get_mut(&num).is_some_and(|a| std::mem::take(&mut a.down));
            // 在床上睡覺的不叫起來。
            const SLEEP: u8 = 14;
            if rise && (i >= l.base_npcs || resident.is_some() && n.schedule_type != SLEEP) {
                let r = &l.renderer;
                n.stand(&|s, f| r.has_frame(s, f));
                l.map.sync_npc_objects();
                self.dirty = true;
            }
            if hidden_changed {
                l.map.sync_npc_objects();
                self.dirty = true;
            }
            // 居民只有要計時的那幾種往下走。
            let runs = |flag: u32, on: bool| on && resident.is_none_or(|r| r >> flag & 1 != 0);
            let (asleep, poisoned, paralyzed) = (runs(ASLEEP, asleep), runs(POISONED, poisoned), runs(PARALYZED, paralyzed));
            let mut spells = spells;
            for (&(flag, ..), on) in SPELLS.iter().zip(&mut spells) {
                *on = runs(flag, *on);
            }
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            if !asleep && !poisoned && !paralyzed && !spells.contains(&true) {
                self.rt.ailments.left.remove(&num);
                continue;
            }
            let a = self.rt.ailments.left.entry(num).or_default();
            a.down |= asleep || paralyzed;
            // 隊伍和怪物的躺姿由世界的腳步處理；居民在這裡倒下。
            if resident.is_some() && (asleep || paralyzed) {
                let (r, was) = (&l.renderer, n.frame);
                n.lie_down(&|s, f| r.has_frame(s, f));
                if n.frame != was {
                    l.map.sync_npc_objects();
                    self.dirty = true;
                }
            }
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            let (mut woke, mut cured, mut died) = (false, false, false);
            let mut bitten = 0;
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
                        n.lose_health(bite);
                        bitten = bite;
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
            let mut spent = Vec::new();
            for (((&(flag, ..), &on), &time), left) in SPELLS.iter().zip(&spells).zip(&lasts).zip(&mut a.spell_left) {
                if !on {
                    *left = 0;
                } else if *left == 0 {
                    *left = time;
                } else {
                    *left -= 1;
                    if *left == 0 {
                        spent.push(flag);
                    }
                }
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
            for &flag in &spent {
                n.flags &= !(1 << flag);
            }
            for flag in spent {
                self.talk.update(cx, |t, _| t.clear_npc_flag(num, flag));
                if flag == INVISIBLE {
                    if let Ok(l) = &mut self.data {
                        l.map.sync_npc_objects();
                    }
                    self.dirty = true;
                }
            }
            if woke {
                if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.get_mut(i)) {
                    n.flags &= !(1 << ASLEEP);
                }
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
            // Exult `poison_damage`（3）：會喊痛，不流血。
            self.wounded(i, bitten, 3);
            if died {
                self.bury(i, cx);
            }
        }
    }

    /// 走上沼澤就中毒，除非穿著沼澤靴（Exult `Actor::step`）。
    fn swamp_step(&mut self, i: usize, num: usize, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.get(i) else { return };
        let at = n.cur;
        // 只在走到別格時判定：讀檔或解毒後站著不動不會再中，一下跳很遠的是傳送（Exult 不算踩到）。
        let walked = self.rt.trod.insert(num, at).is_some_and(|was| was != at && (rexult_data::map::dist(was, at) as u16) <= 4);
        if !walked || n.tz != 0 || !l.map.swamp(&l.infos, at) {
            return;
        }
        // 聖者看穿戴欄，隊友看腳上那一格。
        let booted = if i == 0 {
            // 蛇島的靴子靠影格分種類：檢查所有與穿戴外形相符的背包物品。
            self.worn.iter().any(|w| self.inventory.iter().any(|it| it.shape == w.1 && swamp_boots(self.is_si, it.shape, it.frame)))
        } else {
            self.npc_worn(&n.items).iter().filter_map(|&(_, k)| n.items.get(k)).any(|it| swamp_boots(self.is_si, it.shape, it.frame))
        };
        if !booted && self.afflict(i, POISONED, cx) && i == 0 {
            self.status = "你踩進沼澤，中毒了".into();
            cx.notify();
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
            combat::CURSED => "被詛咒了",
            combat::CHARMED => "被魅惑了",
            _ => "睡著了",
        };
        self.status = format!("{name}{what}").into();
        cx.notify();
    }

    /// 剋法師的武器打中 `i`（Exult `magebane`）：法力歸零、身上的法杖之類消失，
    /// 掉了東西的人從此不能施法。有保護的不受影響。
    pub(super) fn magebane(&mut self, i: usize, cx: &mut Context<Self>) {
        let Ok(l) = &mut self.data else { return };
        let Some(n) = l.map.npcs.get_mut(i).filter(|n| !n.unused) else { return };
        let (num, monster) = (n.num, i >= l.base_npcs);
        if self.talk.read(cx).npc_flag(num, PROTECTION) {
            return;
        }
        n.props[5] = 0;
        let lost = if i == 0 {
            let lost = strip(&mut self.inventory, &l.spell_items);
            self.worn.retain(|w| !l.spell_items.contains(&w.1));
            lost
        } else {
            strip(&mut n.items, &l.spell_items)
        };
        self.dirty = true;
        if lost == 0 {
            return;
        }
        if i == 0 {
            self.close_all();
        } else {
            self.open.retain(|o| !matches!(o.r.root, Root::Npc(n) if n == num));
        }
        if monster {
            self.sync_monsters(cx);
        }
        self.talk.update(cx, |t, _| t.set_npc_flag(num, NO_SPELL_CASTING));
        if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.get_mut(i)) {
            n.flags |= 1 << NO_SPELL_CASTING;
        }
        self.shout(i, MAGEBANE_STRUCK);
    }

    /// 力場、沼澤或武器讓 NPC `i` 中毒、睡著或麻痺；回傳有沒有生效（生效的力場會消失）。
    pub(super) fn afflict(&mut self, i: usize, flag: u32, cx: &mut Context<Self>) -> bool {
        let Ok(l) = &self.data else { return false };
        let Some(n) = l.map.npcs.get(i).filter(|n| !n.unused) else { return false };
        // 有些怪物天生不怕（`MONSTERS.DAT`）。
        if l.monsters.get(&n.shape).is_some_and(|m| m.immune_flags >> flag & 1 != 0) {
            return false;
        }
        let (num, monster) = (n.num, i >= l.base_npcs);
        // 旗標存在 usecode 虛擬機裡，剛孵出的怪物要先登記。
        if monster {
            self.sync_monsters(cx);
        }
        if self.talk.read(cx).npc_flag(num, flag) {
            return false;
        }
        self.talk.update(cx, |t, _| t.set_npc_flag(num, flag));
        let done = self.talk.read(cx).npc_flag(num, flag);
        // 戰鬥在下一次 `status_tick` 之前就要看得到。
        if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.get_mut(i)).filter(|_| done) {
            n.flags |= 1 << flag;
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::expiring;

    #[test]
    fn states_a_resident_started_with_do_not_wear_off() {
        let mut innate = 0b0100;
        assert_eq!(expiring(0b0110, &mut innate), 0b0010, "後來才中的要計時");
        assert_eq!(expiring(0, &mut innate), 0);
        assert_eq!(expiring(0b0100, &mut innate), 0b0100, "解掉之後再中照常計時");
    }

    #[test]
    fn loaded_temporary_status_still_expires_using_base_innate() {
        let mut map = rexult_data::map::WorldMap::default();
        let info = rexult_data::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 1, 0, (0, 0, 0), 0, &info);
        map.spawn_monster(String::new(), 400, 0, (1, 1, 0), 0, &info);
        map.npcs[1].num = 5;
        map.npcs[1].monster = false;
        map.npcs[1].flags = 1 << super::PROTECTION;
        let base_innate = super::compute_innate(&map.npcs, map.npcs.len());
        // 模擬存檔前中了暫時中毒，直接從主選單讀檔後以 base_innate 重建：
        let mut innate_map = base_innate;
        let now = (1 << super::PROTECTION) | (1 << super::POISONED);
        let ticking = expiring(now, innate_map.entry(5).or_default());
        assert_eq!(ticking, 1 << super::POISONED, "讀檔帶入的暫時中毒仍必須會到期");
    }
}
