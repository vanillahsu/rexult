use super::*;
use crate::map::WorldMap;
use crate::monsters::{monster_gear, Gear};

/// 一個身上什麼都沒有的人。
fn blank() -> Npc {
    let mut map = WorldMap::default();
    map.spawn_monster(String::new(), 1, 0, (1, 1, 0), 2, &Default::default());
    let mut n = map.npcs.remove(0);
    n.props = [0; 10];
    n
}

#[test]
fn armor_is_monster_data_plus_what_is_worn() {
    let monsters = HashMap::from([(946, MonsterInfo { armor: 6, ..Default::default() })]);
    let armor = HashMap::from([(569, 3), (570, 4)]);
    assert_eq!(armor_points(&monsters, &armor, 946, &[569]), 9);
    assert_eq!(armor_points(&monsters, &armor, 721, &[569]), 3);
    // 背包裡的防具不算。
    let guard = Npc { items: vec![Item::new(569, 0, 1), Item { stowed: true, ..Item::new(570, 0, 1) }], ..blank() };
    let ready = HashMap::from([(569, 1), (570, 5)]);
    assert_eq!(gear_shapes(&guard, &ready), [569]);
}

#[test]
fn cursing_and_charming_roll_against_intelligence() {
    let mut victim = blank();
    victim.props[0] = 30;
    let all = power::CURSE | power::CHARM;
    assert_eq!(on_hit(all, 16, &victim, &mut |_| 20), [CURSED, CHARMED]);
    victim.props[2] = 30;
    assert!(on_hit(all, 16, &victim, &mut |_| 20).is_empty());
}

#[test]
fn the_unconscious_are_hurt_through_armor() {
    let mut victim = blank();
    victim.follow = true;
    victim.props[0] = 12;
    assert_eq!(through_guard(0, &victim, 18, &mut |_| 2), 3, "昏倒的擋不住");
    victim.props[3] = 5;
    assert_eq!(through_guard(0, &victim, 18, &mut |_| 2), 0);
}

#[test]
fn weapon_traits_raise_the_experience() {
    let weapons = HashMap::from([(599, 8)]);
    let flags = HashMap::from([(599, hit::SURE | hit::NO_BLOCKING)]);
    let wards = HashMap::from([(599, 0b110)]);
    let (monsters, armor, powers, explosive, shots) = Default::default();
    let victim = Npc { items: vec![Item::new(599, 0, 1)], ..blank() };
    let arms = |hit_flags, immunity| Arsenal { monsters: &monsters, weapons: &weapons, armor: &armor, immunity, powers: &powers, hit_flags, explosive: &explosive, shots: &shots };
    let none = HashMap::new();
    assert_eq!(kill_exp(&victim, &arms(&none, &none)), 4);
    assert_eq!(kill_exp(&victim, &arms(&flags, &wards)), (8 + 10 + 1 + 2) / 2);
}

#[test]
fn new_monsters_vary_a_little() {
    let info = MonsterInfo { strength: 20, dexterity: 5, combat: 20, armor: 6, ..Default::default() };
    let low = info.rolled_props(&mut |_| 0);
    assert_eq!((low[0], low[1], low[2], low[3], low[4], low[6]), (16, 1, 1, 16, 16, 0));
    let high = info.rolled_props(&mut |n| n - 1);
    assert_eq!((high[0], high[1], high[4]), (24, 9, 24));
}

#[test]
fn monsters_faint_before_they_die() {
    let mut n = blank();
    n.monster = true;
    n.props[0] = 12;
    n.props[3] = 0;
    assert!(n.knocked_out() && n.immobile() && !n.is_dying());
    n.props[3] = -4;
    assert!(!n.is_dying());
    n.props[3] = -5;
    assert!(n.is_dying());
}

#[test]
fn charged_weapons_run_out() {
    let wand = WeaponShot { ammo: -2, holds_charges: true, ..Default::default() };
    let mut item = Item { quality: 2, ..Item::new(553, 0, 1) };
    assert!(usable(Some(&wand), item.quality));
    assert!(!spend_charge(Some(&wand), &mut item));
    assert!(!spend_charge(Some(&wand), &mut item), "不會消失的留著");
    assert!(!usable(Some(&wand), item.quality));
    let once = WeaponShot { deplete: true, ..wand };
    item.quality = 1;
    assert!(spend_charge(Some(&once), &mut item));
    // 沒有 quality 又會消失的：用一次就沒了；一般武器不受影響。
    let single = WeaponShot { holds_charges: false, ..once };
    assert!(usable(Some(&single), 0) && spend_charge(Some(&single), &mut item));
    assert!(usable(None, 0) && !spend_charge(None, &mut item));
    let gear = [vec![Gear { shape: 553, probability: 100, quantity: 7 }]];
    let got = monster_gear(&gear, 1, &HashMap::from([(553, wand)]), &|_| false, &mut |_| 0);
    assert_eq!(got.iter().map(|i| (i.shape, i.quality)).collect::<Vec<_>>(), [(553, 7)]);
}

#[test]
fn roll_to_win_follows_exult() {
    let roll = |r: u32, a, d| roll_to_win(a, d, &mut |_| r);
    assert!(!roll(0, 100, 0), "最小的骰一定輸");
    assert!(roll(29, 0, 100), "最大的骰一定贏");
    assert!(roll(16, 16, 18));
    assert!(!roll(15, 16, 18));
}

#[test]
fn experience_grants_training() {
    let mut p = [0i64; 10];
    set_prop(&mut p, 8, 99);
    assert_eq!((level_of(p[8]), p[7]), (1, 0));
    set_prop(&mut p, 8, 450);
    assert_eq!((level_of(p[8]), p[7]), (4, 9));
    set_prop(&mut p, 4, 40);
    assert_eq!(p[4], 30);
}

#[test]
fn monsters_resist_damage() {
    let m = MonsterInfo { immune: 1 << 1, vulnerable: 1 << 2, ..Default::default() };
    assert_eq!((resisted(Some(&m), 5, 1), resisted(Some(&m), 5, 2), resisted(Some(&m), 5, 0), resisted(None, 5, 1)), (0, 10, 5, 5));
}

#[test]
fn goblins_turn_evil_inside_their_village() {
    let mut map = crate::map::WorldMap::default();
    let num = map.spawn_monster(String::new(), 354, 0, (600, 1300, 0), 0, &Default::default());
    let Some(n) = map.npcs.get_mut(num) else { return };
    assert!(hostile(n, false), "村子裡的哥布林是敵人");
    n.action = Some(14);
    assert!(!hostile(n, false), "睡著的不出手");
    n.action = None;
    n.cur = (900, 1300);
    assert!(!hostile(n, false), "村外維持原陣營");
    n.cur = (600, 1300);
    n.shape = 500;
    assert!(!hostile(n, false), "不是哥布林");
    n.shape = 354;
    assert!(hostile(n, false));
    assert!(!hostile(n, true), "聖者在地城裡就不算");
}

#[test]
fn status_flags_change_effective_stats() {
    let mut map = crate::map::WorldMap::default();
    let num = map.spawn_monster(String::new(), 1, 0, (1, 1, 0), 2, &Default::default());
    let Some(n) = map.npcs.get_mut(num) else { return };
    n.props = [10, 10, 10, 10, 10, 0, 0, 0, 0, 0];
    n.flags |= 1 << MIGHT;
    assert_eq!((effective(n, 0), effective(n, 4), effective(n, 3)), (20, 20, 10));
    n.flags |= 1 << CURSED | 1 << CHARMED;
    assert_eq!((effective(n, 0), effective(n, 4)), (17, 15));
    assert!(!hostile(n, false) && friendly(n, false), "被魅惑的敵人倒戈");
}

#[test]
fn only_launchers_need_ammo() {
    let shot = |uses, ammo| WeaponShot { uses, range: 12, ammo, speed: 4, returns: false, deplete: false, holds_charges: false };
    let shots = HashMap::from([(597, shot(3, 722)), (552, shot(2, -3))]);
    assert!(needs_ammo(&shots, 597));
    assert!(!needs_ammo(&shots, 552), "投擲物本身就是彈藥");
    assert!(!needs_ammo(&shots, 1));
}

#[test]
fn swing_timing_follows_dexterity() {
    assert_eq!((swing_ticks(30), swing_ticks(18), swing_ticks(10), swing_ticks(1)), (4, 5, 6, 28));
    assert_eq!(swing_ticks(0), swing_ticks(1));
}

#[test]
fn strike_rolls_to_hit_before_damage() {
    assert_eq!(strike(HitBonus::default(), 10, 10, 30, 8, 0, &mut |_| 0), None, "最小的骰一定沒中");
    let mut max = |n: u32| n - 1;
    assert_eq!(strike(HitBonus::default(), 10, 10, 30, 8, 0, &mut max), Some(18));
    assert_eq!(strike(HitBonus::default(), 10, 10, 3, 1, 40, &mut max), Some(0), "護甲擋掉全部");
    assert_eq!((ranged_bonus(3, 8), ranged_bonus(1, 8), ranged_bonus(2, 8)), (6, -2, 2));
}

#[test]
fn lucky_sure_and_warding_follow_exult() {
    let flags = HashMap::from([(1u16, hit::LUCKY), (2, hit::LUCKY | hit::SURE)]);
    assert_eq!(hit_bonus(&flags, [Some(1), Some(2)]), HitBonus { add: 6, sure: true });
    assert_eq!(hit_bonus(&flags, [Some(9), None]), HitBonus::default());
    // 必中不擲命中：最小的骰也算打到。
    assert!(strike(HitBonus { add: 0, sure: true }, 1, 30, 10, 8, 0, &mut |_| 0).is_some());
    let immunity = HashMap::from([(759u16, 1u8 << 4)]);
    assert!(warded(&immunity, [759u16].into_iter(), 4));
    assert!(!warded(&immunity, [759u16].into_iter(), 1));
    assert!(!warded(&immunity, [638u16].into_iter(), 4));
}

#[test]
fn usecode_damage_follows_exult() {
    // 每次都擲最大值。
    let mut max = |n: u32| n - 1;
    assert_eq!(usecode_damage(30, 8, 0, 0, &mut max), 18);
    assert_eq!(usecode_damage(30, 8, 0, 5, &mut max), 13, "護甲會抵掉");
    assert_eq!(usecode_damage(30, 8, 3, 5, &mut max), 8, "閃電不看力量也不看護甲");
    assert_eq!(usecode_damage(30, 8, 4, 5, &mut max), 18, "靈體傷害無視護甲");
    assert_eq!(usecode_damage(0, 127, 0, 50, &mut max), 127);
    assert_eq!(usecode_damage(0, 1, 0, 50, &mut max), 0);
}

#[cfg(test)]
mod affliction_tests {
    use super::super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    /// 帶毒的怪物打中聖者、擲贏了就回報中毒。
    #[test]
    fn venomous_hits_are_reported() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(529, 3)]);
        let powers = HashMap::from([(529, power::POISON)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        // 出手要擲得小（< 25%），能力骰要擲最大。
        let out = tick(&mut map.npcs, &field, 0, &mut |n| if n == 30 { 29 } else { 0 });
        assert!(out.hurt > 0);
        assert_eq!(out.afflictions, vec![(0, POISONED)]);
    }

    #[test]
    fn hits_the_armour_swallows_are_reported_as_blocked() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(529, 3)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &Default::default(),
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        // 命中要擲得小，護甲擲最大。
        let out = tick(&mut map.npcs, &field, 100, &mut |n| if n == 30 { 29 } else { n.saturating_sub(1) * u32::from(n >= 100) });
        assert_eq!((out.hurt, out.blocked), (0, vec![(0, 1, true)]));
    }

    /// 麻痺對力量擲骰；麻痺的隊友和睡著的一樣不能行動。
    #[test]
    fn paralysing_hits_are_reported() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 499, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(499, 3)]);
        let powers = HashMap::from([(499, power::PARALYZE)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| if n == 30 { 29 } else { 0 });
        assert_eq!(out.afflictions, vec![(0, PARALYZED)]);
        assert!(!map.npcs[0].out_cold());
        map.npcs[0].flags |= 1 << PARALYZED;
        assert!(map.npcs[0].out_cold());
    }

    /// 中招的怪物不出手、躺著；旗標清掉後站起來。居民不受影響。
    #[test]
    fn afflicted_monsters_hold_still() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        let m = map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        map.npcs[m].flags |= 1 << ASLEEP;
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family, weapons, powers) = Default::default();
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
        assert_eq!((out.hurt, out.swings.len(), out.casters.len()), (0, 0, 0));
        assert!(map.npcs[m].immobile());
        map.npcs[m].monster = false;
        assert!(map.npcs[m].immobile(), "中了睡眠的居民也一樣");
    }

    /// 爆炸性的攻擊不直接扣血，交給爆炸處理。
    #[test]
    fn explosive_hits_are_left_to_the_blast() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 500, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family, powers) = Default::default();
        let weapons = HashMap::from([(500, 3)]);
        let explosive = HashMap::from([(500, Explosive { points: 3, kind: 1 })]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &explosive,
            party_fights: false,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
        assert_eq!(out.hurt, 0);
        assert_eq!(out.blasts, vec![Detonation { at: (100, 100, 0), weapon: 500, ammo: None, strength: 10 }]);
    }
}

#[cfg(test)]
mod mode_tests {
    use super::super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    /// 聖者、近的壯敵人、遠的弱敵人。
    fn scene() -> WorldMap {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        for (x, alignment, strength) in [(100, 0, 20), (102, 3, 30), (105, 3, 5)] {
            map.spawn_monster(String::new(), 529, 0, (x, 100, 0), alignment, &info);
            if let Some(n) = map.npcs.last_mut() {
                n.props[0] = strength;
                n.props[3] = strength;
            }
        }
        map
    }

    #[test]
    fn the_avatar_picks_by_attack_mode() {
        let mut map = scene();
        let mut pick = |m: u8, current: Option<usize>| {
            map.npcs[0].attack_mode = m;
            avatar_target(&map.npcs, current, false, &mut |_| 0)
        };
        assert_eq!(pick(mode::NEAREST, None), Some(1));
        assert_eq!(pick(mode::WEAKEST, None), Some(2));
        assert_eq!(pick(mode::STRONGEST, None), Some(1));
        assert_eq!(pick(mode::MANUAL, None), None, "手動不自己找");
        assert_eq!(pick(mode::MANUAL, Some(2)), Some(2), "指定的照打");
    }

    #[test]
    fn a_fleeing_companion_backs_away_instead_of_fighting() {
        let mut map = scene();
        let n = &mut map.npcs[0];
        (n.follow, n.monster) = (false, false);
        let mut friend = map.npcs[0].clone();
        (friend.follow, friend.attack_mode, friend.cur) = (true, mode::FLEE, (101, 100));
        map.npcs.push(friend);
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family, weapons, powers) = Default::default();
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: true,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
        assert!(out.busy.contains(&3), "不會被拉回去跟隨");
        let friend = &map.npcs[3];
        assert!(friend.path.first().is_some_and(|&to| distance(to, (102, 100)) > 1), "離對手更遠");
        assert_eq!(map.npcs[1].props[3], 30, "沒有動手");
    }

    #[test]
    fn a_bow_shoots_point_blank_and_is_dropped_without_arrows() {
        let fight = |arrows: u16| {
            let mut map = scene();
            (map.npcs[0].follow, map.npcs[0].monster) = (false, false);
            let archer = &mut map.npcs[1];
            (archer.cur, archer.monster) = ((101, 100), false);
            archer.items = vec![Item::new(597, 0, 1), Item::new(599, 0, 1)];
            if arrows > 0 {
                archer.items.push(Item::new(722, 0, arrows));
            }
            let (col, none) = (Collision::open(), Default::default());
            let (armor, family, powers) = Default::default();
            let shots = HashMap::from([(597, WeaponShot { uses: 3, range: 12, ammo: 722, speed: 4, returns: false, deplete: false, holds_charges: false })]);
            let weapons = HashMap::from([(597, 9), (599, 5)]);
            let field = Field {
                col: &col,
                closed: &none,
                shots: &shots,
                weapons: &weapons,
                armor: &armor,
                ready: &armor,
                ammo_family: &family,
                ammo_damage: &Default::default(),
                monsters: &Default::default(),
                damage_types: &Default::default(),
                hit_flags: &Default::default(),
                immunity: &Default::default(),
                avatar_worn: &[],
                powers: &powers,
                explosive: &Default::default(),
                party_fights: true,
                in_dungeon: false,
            };
            let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
            let swing = out.swings.iter().find(|s| s.npc == 1).map(|s| (s.weapon, s.shooting));
            let left = map.npcs[1].items.iter().filter(|i| i.shape == 722).map(|i| i.quantity).sum::<u16>();
            (swing, out.bolts.len(), left)
        };
        assert_eq!(fight(3), (Some((Some(597), true)), 1, 2), "貼身照射");
        assert_eq!(fight(0), (Some((Some(599), false)), 0, 0), "沒箭改用劍");
    }
}

#[cfg(test)]
mod duel_tests {
    use super::super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    /// 兩個互相指定的決鬥者：揮了很多下、誰也沒受傷、不算開戰；對方不在決鬥日程就是真打。
    fn bout(second_duels: bool) -> (Vec<i64>, usize, bool, Option<u8>) {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 1, &info);
        map.spawn_monster(String::new(), 529, 0, (102, 100, 0), 1, &info);
        for n in &mut map.npcs {
            n.props[0] = 30;
            n.props[3] = 30;
        }
        (map.npcs[1].action, map.npcs[1].opponent) = (Some(27), Some(2));
        (map.npcs[2].action, map.npcs[2].opponent) = (second_duels.then_some(27), Some(1));
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(529, 6)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &Default::default(),
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let (mut swings, mut engaged) = (0, false);
        for _ in 0..60 {
            let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
            swings += out.swings.iter().filter(|s| s.duel).count();
            engaged |= out.engaged;
        }
        (map.npcs.iter().map(|n| n.props[3]).collect(), swings, engaged, map.npcs[1].action)
    }

    #[test]
    fn duellists_only_play_fight() {
        let (hp, swings, engaged, action) = bout(true);
        assert_eq!(hp, vec![30, 30, 30]);
        assert!(swings >= 4, "{swings}");
        assert!(!engaged, "切磋不放戰鬥音樂");
        assert_eq!(action, Some(27), "日程沒被打斷");
    }

    #[test]
    fn a_duellist_whose_foe_is_not_duelling_fights_for_real() {
        let (hp, swings, ..) = bout(false);
        assert_eq!(swings, 0);
        assert!(hp[1] < 30 || hp[2] < 30, "{hp:?}");
    }

    fn target_with(avatar_hp: i64, ally_hp: i64, ally_at: (u16, u16), ally_is_good_monster: bool) -> Option<usize> {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (105, 100, 0), 0, &info); // 0: avatar
        map.spawn_monster(String::new(), 500, 0, (100, 100, 0), 2, &info); // 1: enemy
        map.spawn_monster(String::new(), 501, 0, (ally_at.0, ally_at.1, 0), if ally_is_good_monster { GOOD } else { 0 }, &info); // 2: ally
        map.npcs[0].props[0] = 30;
        map.npcs[0].props[3] = avatar_hp;
        map.npcs[1].props[0] = 30;
        map.npcs[1].props[3] = 30;
        map.npcs[2].props[0] = 30;
        map.npcs[2].props[3] = ally_hp;
        map.npcs[2].follow = !ally_is_good_monster;
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::new();
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &Default::default(),
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let _ = tick(&mut map.npcs, &field, 0, &mut |_| 0);
        map.npcs[1].picked
    }

    #[test]
    fn awake_avatar_beats_closer_unconscious_companion_and_good_monster() {
        assert_eq!(target_with(20, 0, (101, 100), false), Some(0));
        assert_eq!(target_with(20, 0, (101, 100), true), Some(0));
    }

    #[test]
    fn all_unconscious_picks_nearest_friendly() {
        assert_eq!(target_with(0, 0, (101, 100), false), Some(2));
        assert_eq!(target_with(0, 0, (101, 100), true), Some(2));
        assert_eq!(target_with(0, 0, (110, 100), false), Some(0));
    }

    #[test]
    fn invisible_avatar_allows_targeting_unconscious_ally() {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (101, 100, 0), 0, &info); // 0: avatar (closer, invisible)
        map.spawn_monster(String::new(), 500, 0, (100, 100, 0), 2, &info); // 1: enemy
        map.spawn_monster(String::new(), 501, 0, (105, 100, 0), 0, &info); // 2: ally (farther, knocked out)
        map.npcs[0].flags |= INVISIBLE;
        map.npcs[0].props[0] = 30;
        map.npcs[0].props[3] = 20;
        map.npcs[1].props[0] = 30;
        map.npcs[1].props[3] = 30;
        map.npcs[2].props[0] = 30;
        map.npcs[2].props[3] = 0;
        map.npcs[2].follow = true;
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::new();
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &Default::default(),
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let _ = tick(&mut map.npcs, &field, 0, &mut |_| 0);
        assert_eq!(map.npcs[1].picked, Some(2));
    }
}
