//! 戰鬥動作：`wielded_weapon`、`drain_weapon`、`begin_strike`、`audible`、`swing_sound`、`attack`、`foes_tick`。

use super::*;

impl GameView {
    pub(super) fn wielded_weapon(&self) -> Option<u16> {
        let l = self.data.as_ref().ok()?;
        self.worn
            .iter()
            .filter(|w| self.inventory.iter().any(|i| i.shape == w.1 && combat::usable(l.shots.get(&w.1), i.quality)))
            .filter_map(|w| l.weapons.get(&w.1).map(|&dm| (dm, w.1)))
            .max()
            .map(|w| w.1)
    }

    /// 出手一次扣掉 `weapon` 的充能，用完就從身上拿掉。
    pub(super) fn drain_weapon(&mut self, weapon: u16) {
        let Ok(l) = &self.data else { return };
        let shot = l.shots.get(&weapon);
        let Some(k) = self.inventory.iter().position(|i| i.shape == weapon && combat::usable(shot, i.quality)) else { return };
        if self.inventory.get_mut(k).is_some_and(|it| combat::spend_charge(shot, it)) {
            self.inventory.remove(k);
            if !self.inventory.iter().any(|i| i.shape == weapon) {
                self.worn.retain(|w| w.1 != weapon);
            }
            fix_open(&mut self.open, &ContRef::top(Root::Inv), k);
        }
    }

    /// 出手的聲音：先用武器的，沒有才用這種怪物自己的。
    /// 第 `npc` 號朝 `to` 出手：播舉武器、揮下的動作。
    pub(super) fn begin_strike(&mut self, npc: usize, weapon: Option<u16>, to: (u16, u16), shooting: bool) {
        let Ok(l) = &mut self.data else { return };
        let style = weapon.and_then(|w| l.swing_styles.get(&w)).copied().unwrap_or(2);
        if let Some(n) = l.map.npcs.get_mut(npc).filter(|n| !n.scripted && !n.unused) {
            n.begin_strike(to, rexult_data::monsters::swing_frames(style, shooting));
        }
    }

    /// 播出手動作的下一格（跟著 script 計時器走）。
    pub(super) fn strike_tick(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &mut self.data else { return };
        if l.map.npcs.iter().all(|n| n.strike.is_empty()) {
            return;
        }
        let r = &l.renderer;
        for n in l.map.npcs.iter_mut().filter(|n| !n.strike.is_empty()) {
            n.step_strike(&|s, f| r.has_frame(s, f));
        }
        l.map.sync_npc_objects();
        self.dirty = true;
        cx.notify();
    }

    /// 出手、打中、格擋等聲音只有夠近才聽得到，免得遠處的決鬥或練習一直在背景響。
    pub(super) fn audible(&self, npc: usize) -> bool {
        let Ok(l) = &self.data else { return false };
        let (Some(a), Some(n)) = (l.map.npcs.first(), l.map.npcs.get(npc)) else { return false };
        in_earshot(n.cur, a.cur)
    }

    pub(super) fn swing_sound(&self, npc: usize, weapon: Option<u16>) -> Option<i64> {
        let l = self.data.as_ref().ok()?;
        let own = || l.map.npcs.get(npc).and_then(|n| l.monsters.get(&n.shape)).and_then(|m| m.sfx);
        weapon.and_then(|w| l.weapon_sfx.get(&w).copied()).or_else(own).map(i64::from)
    }

    /// 主角攻擊 NPC `num`：距離 2 格內才打得到；命中看敏捷，傷害看力量；打死就倒下並掉出隨身物品。
    pub(super) fn attack(&mut self, num: usize, cx: &mut Context<Self>) {
        // 命中一顆、傷害三顆。
        let dice: [u32; 4] = [(); 4].map(|_| self.rand(1 << 16));
        let arm = self.weapon_reach();
        let wielded = self.wielded_weapon();
        // 弓弩：有箭就貼身也射（Exult）；沒箭了空手打。
        let bow = wielded.is_some_and(|w| self.data.as_ref().is_ok_and(|l| combat::needs_ammo(&l.shots, w)));
        let dry = bow && arm.as_ref().is_some_and(|r| r.ammo.is_none());
        let wielded = wielded.filter(|_| !dry);
        let bow = bow && !dry;
        let sound = self.swing_sound(0, wielded);
        // 箭和彈藥的能力：消耗掉之前先記下外形。
        let ammo = arm.as_ref().and_then(|r| r.ammo).and_then(|k| self.inventory.get(k)).map(|i| i.shape);
        let power_dice: [u32; 6] = [(); 6].map(|_| self.rand(30));
        // 揮空也有出手聲，要在判定命中之前排進去。
        let wand = wielded.is_some_and(|w| self.data.as_ref().is_ok_and(|l| l.shots.get(&w).is_some_and(|s| s.uses == 3 && s.ammo == -2)));
        let shooting = wand || arm.as_ref().is_some_and(|r| r.thrown.is_some() || r.ammo.is_some());
        let swing_wait = sounds::swing_delay(self.strike_len(wielded, shooting), shooting);
        let Ok(l) = &mut self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let (apos, az, str_, skill, intelligence) = (a.cur, a.tz, combat::effective(a, 0), combat::effective(a, 4), combat::effective(a, 2));
        let Some(Reach { range: reach, ammo: spend, thrown }) = arm else { return };
        let Some(t) = l.map.npcs.iter_mut().find(|n| n.num == num && !n.unused) else { return };
        let d = rexult_data::map::dist(t.cur, apos);
        if d > reach {
            self.status = format!("{}太遠了", t.name).into();
            cx.notify();
            return;
        }
        let note = if dry { "（彈藥用完，空手打）" } else { "" };
        // 飛出去的一擊：隔得遠，或是用弓弩。
        let loosed = d > 2 || bow || wand;
        // 隔著牆或關著的門打不到；這裡就擋下，箭和投擲物不會消耗。
        let closed = &self.closed_doors;
        if d > 1 && !l.col.clear_line((apos.0 as i32, apos.1 as i32), (t.cur.0 as i32, t.cur.1 as i32), az as i32, &|x, y| closed.contains(&(x as u16, y as u16))) {
            self.status = format!("打不到{}，中間有東西擋著", t.name).into();
            cx.notify();
            return;
        }
        let (aim, shooting) = (t.cur, wand || thrown.is_some() || spend.is_some());
        let style = wielded.and_then(|w| l.swing_styles.get(&w)).copied().unwrap_or(2);
        if let Some(me) = l.map.npcs.first_mut() {
            me.begin_strike(aim, rexult_data::monsters::swing_frames(style, shooting));
        }
        let Some(t) = l.map.npcs.iter_mut().find(|n| n.num == num && !n.unused) else { return };
        // 飛行物的畫面等這段借用結束再放出去。
        let mut flight = None;
        if loosed {
            let mut removed = Vec::new();
            let comes_back = wielded.and_then(|w| l.shots.get(&w)).is_some_and(|s| s.returns);
            flight = wielded.map(|w| (t.cur, w, comes_back));
            if let (Some(k), None) = (thrown.filter(|_| !comes_back), spend) {
                // 投擲：丟出一件，落在目標腳邊。
                let (shape, frame) = (self.inventory[k].shape, self.inventory[k].frame);
                if self.inventory[k].quantity > 1 {
                    self.inventory[k].quantity -= 1;
                } else {
                    self.inventory.remove(k);
                    self.worn.retain(|w| w.1 != shape);
                    removed.push(k);
                }
                // 會爆炸的投擲物不會落地（Exult 投射物爆掉）。
                if !l.explosives.contains_key(&shape) {
                    let (x, y, z) = (t.cur.0, t.cur.1, t.tz);
                    l.map.objects[(y as usize / 16) * 192 + x as usize / 16].push(rexult_data::map::FixedObject {
                        kind: rexult_data::map::ObjKind::Loose,
                        tx: x,
                        ty: y,
                        tz: z,
                        shape,
                        frame,
                        quality: 0,
                        temporary: false,
                    });
                }
            }
            if let Some(k) = spend {
                if self.inventory[k].quantity > 1 {
                    self.inventory[k].quantity -= 1;
                } else {
                    self.inventory.remove(k);
                    removed.push(k);
                }
            }
            for k in removed {
                fix_open(&mut self.open, &ContRef::top(Root::Inv), k);
            }
        }
        // 爆炸性的武器和箭：不管準不準都在目標那裡炸開。彈藥和投擲物要真的射出去才算。
        let at = (t.cur.0, t.cur.1, t.tz);
        let ammo_shot = ammo.filter(|_| loosed);
        // 會丟的爆炸物貼身時拿在手上打，不引爆。
        let throwable = wielded.and_then(|w| l.shots.get(&w)).is_some_and(|s| (1..=2).contains(&s.uses));
        let arrival = flight.and_then(|(aim, weapon, comes_back)| self.shoot(0, aim, weapon, ammo, comes_back));
        // 飛出去的當下就出手，聲音不等動作做完。
        if let Some(num) = sound {
            self.sounds.push(if arrival.is_some() { 1 } else { swing_wait }, num, sounds::SWING);
        }
        if let Some(w) = wielded {
            self.drain_weapon(w);
        }
        if let Some(weapon) = wielded.filter(|_| !throwable || (thrown.is_some() && d > 2)) {
            if self.detonate(combat::Detonation { at, weapon, ammo: ammo_shot, strength: str_ }) {
                self.provoke(num, cx);
                self.dirty = true;
                cx.notify();
                return;
            }
        }
        let Ok(l) = &mut self.data else { return };
        let Some(t) = l.map.npcs.iter_mut().find(|n| n.num == num && !n.unused) else { return };
        let weapon = wielded.and_then(|w| l.weapons.get(&w)).copied().unwrap_or(1) as i64 + if d > 1 || bow { ammo.and_then(|a| l.ammo_damage.get(&a)).map_or(0, |&w| i64::from(w)) } else { 0 };
        let guard = combat::gear_shapes(t, &l.ready);
        let prot = combat::armor_points(&l.monsters, &l.armor, t.shape, &guard);
        let bonus = if d > 1 || bow { wielded.and_then(|w| l.shots.get(&w)).map_or(0, |s| combat::ranged_bonus(s.uses, d)) } else { 0 };
        let mut rolls = dice.into_iter();
        let Some(dealt) = combat::strike(combat::hit_bonus(&l.hit_flags, [wielded, ammo.filter(|_| d > 1 || bow)]), skill + bonus, combat::defence_of(t), str_, weapon, prot, &mut |n| {
            rolls.next().unwrap_or(0) % n.max(1)
        }) else {
            self.status = format!("沒打中{}{note}", t.name).into();
            cx.notify();
            return;
        };
        let powers = [wielded, ammo].into_iter().flatten().filter_map(|s| l.powers.get(&s)).fold(0, |a, &b| a | b);
        let harmless = powers & rexult_data::monsters::power::NO_DAMAGE != 0;
        let mut spare = power_dice[5];
        let dealt = combat::through_guard(dealt, t, str_, &mut |n| std::mem::take(&mut spare) % n.max(1));
        let kind = [ammo.filter(|_| d > 1 || bow), wielded].into_iter().flatten().find_map(|s| l.damage_types.get(&s)).copied().unwrap_or(0);
        let info = l.monsters.get(&t.shape);
        let warded = combat::warded(&l.immunity, guard.iter().copied(), kind);
        // 怪物天生免疫的沒有回饋；穿的防具免疫、護甲吃掉的才有。
        let block = if harmless {
            None
        } else if warded {
            Some(false)
        } else {
            (dealt == 0).then_some(true)
        };
        let dmg = if harmless || warded { 0 } else { combat::resisted(info, dealt, kind) };
        let weak = dmg > 0 && combat::weak_to(info, kind);
        let alive = t.props[3] > 0;
        t.lose_health(dmg);
        if weak {
            // 怪物的編號就是索引。
            self.rt.seared.insert(t.num);
        }
        let arms = combat::Arsenal {
            monsters: &l.monsters,
            weapons: &l.weapons,
            armor: &l.armor,
            immunity: &l.immunity,
            powers: &l.powers,
            hit_flags: &l.hit_flags,
            explosive: &l.explosives,
            shots: &l.shots,
        };
        let earned = if alive && t.props[3] <= 0 { combat::kill_exp(t, &arms) } else { 0 };
        let mut dice = power_dice.into_iter();
        // 護甲全擋掉的那一下，武器的附帶能力也不生效。
        let flags = if dmg > 0 || harmless && !warded { combat::on_hit(powers, intelligence, t, &mut |_| dice.next().unwrap_or(0)) } else { Vec::new() };
        let index = t.num;
        let name = t.name.clone();
        self.status = format!("打中{name}，傷害 {dmg}（剩 {}）{note}", t.props[3].max(0)).into();
        let dead = t.is_dying();
        if earned > 0 {
            if let Some(a) = l.map.npcs.first_mut() {
                combat::gain_exp(a, earned);
                self.status = format!("打倒{name}，得到 {earned} 經驗值").into();
            }
        }
        if powers & rexult_data::monsters::power::MAGEBANE != 0 && (dmg > 0 || harmless && !warded) {
            self.magebane(index, cx);
        }
        if let Some(weapon) = wielded {
            self.weapon_hit(index, Some(0), weapon, cx);
        }
        self.ammo_hit(index, ammo.filter(|_| d > 1 || bow), harmless);
        self.wounded(index, dmg, kind);
        let wait = self.impact_wait(wielded, shooting, arrival);
        if let Some(absorbed) = block {
            self.blocked(index, wait, absorbed);
        } else if let Some(num) = wielded.and_then(|w| self.hit_sound(w, loosed)) {
            self.queue_hit(num, wait);
        }
        // 打中了才會還手、呼救（Exult `fight_back`）；打死的話由旁觀者喊。
        if dead {
            self.provoke(num, cx);
            self.bury(num, cx);
        } else {
            for flag in flags {
                // 傷害訊息留著，接在後面。
                let so_far = self.status.clone();
                self.hit_affliction(index, flag, cx);
                if self.status != so_far {
                    self.status = format!("{so_far}；{}", self.status).into();
                }
            }
            self.provoke(num, cx);
        }
        self.dirty = true;
        cx.notify();
    }

    /// 敵我雙方的戰鬥。每個世界 tick 呼叫一次。
    pub(super) fn foes_tick(&mut self, cx: &mut Context<Self>) {
        let in_dungeon = self.avatar_in_dungeon();
        let worn = self.worn_shapes();
        let rng = &mut self.rng;
        let Ok(l) = &mut self.data else { return };
        let col = l.col.clone();
        let field = combat::Field {
            col: &col,
            closed: &self.closed_doors,
            shots: &l.shots,
            weapons: &l.weapons,
            armor: &l.armor,
            ready: &l.ready,
            ammo_family: &l.ammo_family,
            ammo_damage: &l.ammo_damage,
            powers: &l.powers,
            explosive: &l.explosives,
            party_fights: self.combat,
            in_dungeon,
            monsters: &l.monsters,
            damage_types: &l.damage_types,
            hit_flags: &l.hit_flags,
            immunity: &l.immunity,
            avatar_worn: &worn,
        };
        let prot = combat::armor_of(&l.armor, worn.iter().copied());
        let out = combat::tick(&mut l.map.npcs, &field, prot, &mut |n| {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % n.max(1) as u64) as u32
        });
        // 先放出飛行物：打中聲要知道幾拍後飛到（出手的人 → 等幾拍）。
        let mut arrivals = std::collections::HashMap::new();
        for b in &out.bolts {
            let returns = self.data.as_ref().ok().and_then(|l| l.shots.get(&b.weapon)).is_some_and(|s| s.returns);
            if let Some(wait) = self.shoot(b.shooter, b.to, b.weapon, b.ammo, returns) {
                arrivals.insert(b.shooter, wait);
            }
        }
        for s in &out.swings {
            self.begin_strike(s.npc, s.weapon, s.to, s.shooting);
            if self.audible(s.npc) {
                if let Some(num) = self.swing_sound(s.npc, s.weapon) {
                    if arrivals.contains_key(&s.npc) {
                        self.sounds.push(1, num, sounds::SWING);
                    } else {
                        self.queue_swing(num, s.weapon, s.shooting);
                    }
                }
            }
        }
        for &(victim, attacker, weapon, ranged) in &out.struck {
            if self.audible(victim) {
                if let Some(num) = self.hit_sound(weapon, ranged) {
                    let shooting = out.swings.iter().any(|s| s.npc == attacker && s.shooting);
                    let wait = self.impact_wait(Some(weapon), shooting, arrivals.get(&attacker).copied());
                    self.queue_hit(num, wait);
                }
            }
        }
        for &(victim, attacker, absorbed) in &out.blocked {
            let swing = out.swings.iter().find(|s| s.npc == attacker);
            let wait = self.impact_wait(swing.and_then(|s| s.weapon), swing.is_some_and(|s| s.shooting), arrivals.get(&attacker).copied());
            self.blocked(victim, wait, absorbed);
        }
        let ours = |i: usize| i == 0 || self.data.as_ref().is_ok_and(|l| l.map.npcs.get(i).is_some_and(|n| n.follow));
        let hit = out.wounds.iter().any(|&(victim, ..)| ours(victim)) || out.struck.iter().any(|&(victim, ..)| ours(victim));
        self.battle_music(out.engaged, hit, cx);
        let attackers: Vec<usize> = out.swings.iter().filter(|s| !s.duel).map(|s| s.npc).collect();
        for s in out.swings.iter().filter(|s| s.duel) {
            let pause = 30 + self.rand(40) as u8;
            if let Ok(l) = &mut self.data {
                l.map.duel_swung(s.npc, pause);
            }
        }
        self.battle_cries(&attackers, &out.fled);
        self.rt.seared.extend(out.seared.iter().copied());
        for &(victim, attacker, weapon, _) in &out.struck {
            self.weapon_hit(victim, Some(attacker), weapon, cx);
        }
        if out.hurt > 0 {
            if let Some(a) = self.data.as_mut().ok().and_then(|l| l.map.npcs.first_mut()) {
                a.lose_health(out.hurt);
                self.status = if a.props[3] <= 0 { "你昏倒了".into() } else { format!("你受到 {} 點傷害（剩 {}）", out.hurt, a.props[3]).into() };
            }
        }
        for &(victim, lost, kind) in &out.wounds {
            self.wounded(victim, lost, kind);
        }
        for d in out.blasts {
            self.detonate(d);
        }
        for i in out.drained {
            self.magebane(i, cx);
        }
        for (i, flag) in out.afflictions {
            self.hit_affliction(i, flag, cx);
        }
        for n in out.fallen {
            self.bury(n, cx);
        }
        for n in out.downed {
            if let Some(m) = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(n)) {
                self.status = format!("{}昏倒了", m.name).into();
                self.dirty = true;
            }
        }
        self.party_busy = out.busy;
        for i in out.casters {
            self.use_ability(i);
        }
    }
}
