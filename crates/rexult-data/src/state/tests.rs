#[cfg(test)]
mod egg_tests {
    use crate::egg::Egg;
    use crate::map::WorldMap;
    use crate::state::EggEvent;

    fn egg(tx: u16, kind: u8, criteria: u8, data1: u16, data2: u16) -> Egg {
        let area = if criteria == 7 { (0, 0, -1, -1) } else { (tx as i32, 100, tx as i32, 100) };
        Egg {
            tx,
            ty: 100,
            tz: 0,
            shape: 275,
            frame: 0,
            kind,
            criteria,
            distance: 0,
            prob: 100,
            nocturnal: false,
            once: true,
            hatched: false,
            auto_reset: false,
            data1,
            data2,
            data3: 0,
            removed: false,
            changed: false,
            area,
        }
    }

    #[test]
    fn a_removed_egg_never_fires_again() {
        let mut map = WorldMap::default();
        map.eggs.push(egg(100, 2, 1, 0, 0));
        map.eggs[0].auto_reset = true;
        map.remove_egg(0);
        assert!(map.check_eggs((3000, 100, 0), (100, 100), 12, || 1).is_empty());
        assert!(map.check_eggs((100, 100, 0), (3000, 100), 12, || 1).is_empty());
        assert_eq!(map.egg_at((100, 100, 0), map.eggs[0].shape, map.eggs[0].frame), None);
        // 按鈕蛋也叫不醒拿掉的蛋。
        let mut map = WorldMap { eggs: vec![egg(100, 10, 2, 3, 0), egg(102, 5, 7, 0, 0x500)], ..Default::default() };
        map.remove_egg(1);
        assert!(map.check_eggs((100, 100, 0), (99, 100), 12, || 1).is_empty());
    }

    #[test]
    fn script_activation_hatches_only_some_kinds() {
        let again = Egg { once: false, ..egg(102, 1, 7, 0, 5) };
        let mut map = WorldMap { eggs: vec![egg(100, 3, 7, 0x0028, 0), egg(101, 1, 7, 0, 5), again], ..Default::default() };
        let mut fire = |x| map.activate_egg((x, 100, 0), 275, 0, || 0).len();
        assert_eq!(fire(100), 0);
        assert_eq!((fire(101), fire(101)), (1, 0));
        assert_eq!((fire(102), fire(102)), (1, 1));
    }

    #[test]
    fn arriving_skips_teleport_and_jukebox_eggs() {
        // 蛋型 2 是音樂、7 是傳送、3 是音效；條件 0：靠近就觸發。
        let fresh = || WorldMap { eggs: [2, 7, 3].map(|kind| egg(100, kind, 0, 0, 0)).to_vec(), ..Default::default() };
        let hatched = |map: &WorldMap| map.eggs.iter().map(|g| g.hatched).collect::<Vec<_>>();
        let (mut walked, mut arrived) = (fresh(), fresh());
        walked.check_eggs((100, 100, 0), (99, 100), 12, || 0);
        arrived.check_eggs_arriving((100, 100, 0), (99, 100), 12, || 0);
        assert_eq!(hatched(&walked), [true, true, true]);
        assert_eq!(hatched(&arrived), [false, false, true]);
    }

    #[test]
    fn once_auto_reset_egg_does_not_rearm() {
        let mut g = egg(100, 3, 0, 0x0028, 0);
        g.once = true;
        g.auto_reset = true;
        let mut map = WorldMap { eggs: vec![g], ..Default::default() };
        assert_eq!(map.check_eggs((100, 100, 0), (99, 100), 12, || 0).len(), 1);
        assert!(map.eggs[0].hatched);
        assert!(map.eggs[0].gone());
        // 離開範圍後不可重新武裝。
        map.check_eggs((120, 120, 0), (100, 100), 12, || 0);
        assert!(map.eggs[0].hatched);
        // 再走回來也不可再次孵化。
        assert_eq!(map.check_eggs((100, 100, 0), (120, 120), 12, || 0).len(), 0);
    }

    #[test]
    fn sound_eggs_report_their_effect() {
        // 條件 0：靠近就觸發。
        let mut map = WorldMap { eggs: vec![egg(100, 3, 0, 0x0028, 0)], ..Default::default() };
        let mut events = Vec::new();
        map.hatch(0, &mut events, &mut || 0);
        assert_eq!(events, vec![EggEvent::Sfx(40)]);
    }

    #[test]
    fn egg_monsters_go_back_to_wandering_after_a_fight() {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 500, 0, (10, 10, 0), 0, &info);
        let m = map.spawn_monster(String::new(), 500, 0, (100, 100, 0), 2, &info);
        map.npcs[m].set_activity(12, &|_, _| true);
        // 戰鬥接手時清掉行程。
        map.npcs[m].action = None;
        let col = crate::walk::Collision::open();
        let none = Default::default();
        map.roam_npcs(&col, &none, (105, 100), &mut |_| 0);
        assert_eq!(map.npcs[m].action, None, "聖者還在旁邊");
        map.roam_npcs(&col, &none, (130, 100), &mut |_| 0);
        assert_eq!(map.npcs[m].action, Some(12));
    }

    #[test]
    fn monsters_left_far_behind_are_removed() {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        let near = map.spawn_monster(String::new(), 500, 0, (150, 100, 0), 2, &info);
        let far = map.spawn_monster(String::new(), 500, 0, (100, 100, 0), 2, &info);
        // 同一個 chunk 內走動不清。
        assert!(map.cull_monsters(0, (160, 100), (161, 100)).is_empty());
        assert_eq!(map.cull_monsters(0, (161, 100), (176, 100)), vec![far]);
        assert!(!map.npcs[near].unused && map.npcs[far].unused);
        assert_eq!(map.npcs.len(), 2);
    }

    #[test]
    fn eggs_under_things_fire_when_something_is_put_there() {
        let mut lamp = egg(100, 5, 6, 0, 0x500);
        lamp.once = false;
        lamp.auto_reset = true;
        let mut map = WorldMap { eggs: vec![egg(100, 5, 6, 0, 0x501), lamp], ..Default::default() };
        // 走過去不算；放東西上去才算，一次性的只算一次。
        assert!(map.check_eggs((100, 100, 0), (99, 100), 12, || 1).is_empty());
        assert!(map.check_eggs_under((100, 100, 4), 12, || 1).is_empty(), "太高");
        assert_eq!(map.check_eggs_under((100, 100, 1), 12, || 1).len(), 2);
        assert_eq!(map.check_eggs_under((100, 100, 0), 12, || 1).len(), 1);
    }

    #[test]
    fn button_eggs_fire_the_eggs_wired_to_them() {
        // 按鈕（距離 3）→ 範圍內的外部按鈕 → 再遠一點的 usecode 蛋；太遠的與非外部的不動。
        let eggs = vec![egg(100, 10, 2, 3, 0), egg(103, 10, 7, 2, 0), egg(105, 5, 7, 0, 0x500), egg(110, 5, 7, 0, 0x501), egg(102, 2, 1, 7, 0)];
        let mut map = WorldMap { eggs, ..Default::default() };
        let events = map.check_eggs((100, 100, 0), (99, 100), 12, || 1);
        assert!(matches!(events.as_slice(), [EggEvent::Usecode { fun: 0x500, .. }]), "{events:?}");
        assert_eq!(map.eggs.iter().map(|e| e.hatched).collect::<Vec<_>>(), [true, true, true, false, false]);
    }
}

#[cfg(test)]
mod walk_frame_tests {
    use crate::monsters::MonsterInfo;
    use crate::state::*;

    #[test]
    fn a_tournament_fighter_is_beaten_without_losing_health() {
        let mut n = walker(1);
        (n.props[3], n.flags) = (5, 1 << TOURNAMENT);
        assert!(!n.lose_health(3));
        assert!(n.lose_health(2), "該倒下的那一擊交給劇情");
        assert_eq!((n.props[3], n.beaten), (2, true));
        n.flags = 0;
        assert!(!n.lose_health(2));
        assert_eq!(n.props[3], 0);
    }

    #[test]
    fn a_strike_turns_toward_the_target_and_ends_standing() {
        let mut n = walker(1);
        n.cur = (100, 100);
        n.shape = 5;
        n.begin_strike((90, 101), &[3, 5, 6, 0]);
        assert_eq!(n.facing, 32, "目標在西邊");
        let has = |_: u16, _: u8| true;
        let mut seen = Vec::new();
        while n.step_strike(&has) {
            seen.push(n.frame);
        }
        seen.push(n.frame);
        assert_eq!(seen, [35, 37, 38, 32]);
        assert!(n.strike.is_empty());
        // 沒有這個影格的外形直接跳過。
        n.begin_strike((100, 90), &[3, 4]);
        assert!(!n.step_strike(&|_, f| f == 4));
        assert_eq!(n.frame, 4);
    }

    fn walker(num: usize) -> Npc {
        let mut map = WorldMap::default();
        map.spawn_monster(String::new(), 721, 0, (10, 10, 0), 0, &MonsterInfo::default());
        let mut n = map.npcs.swap_remove(map.npcs.len() - 1);
        n.num = num;
        n
    }

    fn frames(n: &mut Npc, steps: usize) -> Vec<u8> {
        (0..steps)
            .map(|_| {
                n.walk_frame(0, -1, &|_, _| true);
                n.frame
            })
            .collect()
    }

    #[test]
    fn waiting_npcs_stay_until_a_script_moves_them() {
        let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..Default::default() };
        let mut n = walker(1);
        (n.monster, n.cur, n.tx, n.ty, n.schedule_type) = (false, (10, 10), 10, 10, WAIT);
        n.schedule = vec![ScheduleEntry { slot: 4, kind: 11, tx: 40, ty: 40 }];
        map.npcs.push(n);
        map.keep_waiting();
        assert!(map.request_paths(4).is_empty());
        if let Some(n) = map.npcs.first_mut() {
            n.set_activity(11, &|_, _| true);
        }
        assert_eq!(map.request_paths(4).len(), 1);
    }

    #[test]
    fn patrollers_on_seek_paths_engage_enemies() {
        let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..Default::default() };
        let (mut guard, mut foe) = (walker(1), walker(2));
        (guard.monster, guard.alignment, guard.action, guard.cur) = (false, 1, Some(29), (10, 10));
        (foe.alignment, foe.cur) = (2, (14, 10));
        let mut patrol = crate::patrol::Patrol::default();
        patrol.seek = true;
        guard.roam = Some(Roam { center: guard.cur, home: None, pause: 0, patrol, talked: false, work: None, swinging: false, grown: 0, forge: Forge::default(), bowing: false, steal_wait: 0 });
        map.npcs.extend([guard, foe]);
        let col = crate::walk::Collision::empty();
        map.seek_foes(&col, &Default::default());
        assert_eq!(map.npcs.first().and_then(|n| n.opponent), Some(1));
        // 邪惡的巡邏者也一樣會找善良的對象；中立的誰都不打。
        for (mine, theirs, hit) in [(2, 1, true), (3, 1, true), (0, 1, false), (1, 1, false)] {
            (map.npcs[0].alignment, map.npcs[0].opponent, map.npcs[1].alignment) = (mine, None, theirs);
            map.seek_foes(&col, &Default::default());
            assert_eq!(map.npcs[0].opponent.is_some(), hit, "{mine} vs {theirs}");
        }
    }

    #[test]
    fn diagonal_steps_face_like_exult() {
        let mut n = walker(0);
        for (dx, dy, facing) in [(0, -1, 0), (1, -1, 0), (1, 0, 48), (1, 1, 48), (0, 1, 16), (-1, 1, 16), (-1, 0, 32), (-1, -1, 32)] {
            n.walk_frame(dx, dy, &|_, _| true);
            assert_eq!(n.facing, facing, "({dx}, {dy})");
        }
    }

    #[test]
    fn the_avatar_strides_and_others_pass_through_standing() {
        assert_eq!(frames(&mut walker(0), 6), [1, 2, 1, 2, 1, 2]);
        let mut npc = walker(3);
        assert_eq!(frames(&mut npc, 6), [1, 0, 2, 0, 1, 0]);
        npc.stand(&|_, _| true);
        assert_eq!(frames(&mut npc, 1), [1], "停下後第一步就跨出去");
    }
}

#[cfg(test)]
mod bed_tests {
    use crate::map::ShapeInfos;
    use crate::monsters::MonsterInfo;
    use crate::state::*;

    fn sheet(m: &WorldMap) -> u8 {
        m.objects.iter().flatten().find(|o| o.shape == 696 && o.frame >= 3).map_or(0, |o| o.frame)
    }

    /// 睡著把床單睡亂（影格加一變偶數），起床換日程時鋪回去；床上還有別人就不鋪。
    #[test]
    fn a_sleeper_rumples_the_bed_and_makes_it_on_waking() {
        let mut m = WorldMap { bed_shapes: vec![696], bed_spread: (3, 16), objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        let ci = (100 / 16) * 192 + 100 / 16;
        let obj = |shape, frame| FixedObject { kind: ObjKind::Fixed, tx: 100, ty: 100, tz: 0, shape, frame, quality: 0, temporary: false };
        m.objects[ci].push(obj(696, 0));
        m.objects[ci].push(obj(696, 5));
        let who = m.spawn_monster(String::new(), 721, 0, (98, 100, 0), 0, &MonsterInfo::default());
        m.npcs[who].action = Some(14);
        assert_eq!(m.assign_beds(&ShapeInfos::default(), &|_, _| true), 1);
        assert_eq!(sheet(&m), 6, "躺上去：奇數的鋪好影格變成偶數");
        assert_eq!(m.npcs[who].bed, Some((100, 100, 0, 696)));
        m.make_bed(who, (100, 100, 0, 696));
        assert_eq!(sheet(&m), 5, "起床：鋪回去");
        m.make_bed(who, (100, 100, 0, 696));
        assert_eq!(sheet(&m), 5, "鋪好的不會再動");
    }
}

#[cfg(test)]
mod hall_tests {
    use crate::state::*;

    fn put(objects: &mut [Vec<FixedObject>], shape: u16, frame: u8, at: (u16, u16)) {
        objects[chunk_index(at.0, at.1)].push(FixedObject { kind: ObjKind::Fixed, tx: at.0, ty: at.1, tz: 0, shape, frame, quality: 0, temporary: false });
    }

    /// 直放的講台（697）站東西側、橫放的（776）站南北側，影格 % 6 偶數取小邊；17 格外的不算。
    #[test]
    fn the_preacher_stands_beside_the_nearest_podium() {
        let mut objects = vec![Vec::new(); 192 * 192];
        put(&mut objects, 697, 1, (100, 100));
        put(&mut objects, 776, 2, (105, 100));
        put(&mut objects, 697, 0, (140, 100));
        assert_eq!(podium_stand(&objects, &[697], (101, 100)), Some(((101, 100), (100, 100))));
        assert_eq!(podium_stand(&objects, &[697, 776], (106, 100)), Some(((105, 99), (105, 100))));
        assert_eq!(podium_stand(&objects, &[697], (115, 100)), Some(((101, 100), (100, 100))), "17 格內");
        assert_eq!(podium_stand(&objects, &[697], (118, 100)), None);
        assert_eq!(podium_stand(&objects, &[], (100, 100)), None);
    }

    /// 旅店用餐的人只吃 2 格內的食物（377），一次一份，最近的先吃。
    #[test]
    fn a_diner_eats_the_nearest_food_within_two_tiles() {
        let mut objects = vec![Vec::new(); 192 * 192];
        put(&mut objects, 377, 0, (52, 50));
        put(&mut objects, 377, 0, (51, 50));
        put(&mut objects, 377, 0, (55, 50));
        put(&mut objects, 400, 0, (50, 51));
        assert!(eat_food(&mut objects, (50, 50)));
        assert!(eat_food(&mut objects, (50, 50)));
        assert!(!eat_food(&mut objects, (50, 50)), "剩下的在 5 格外");
        let left: Vec<_> = objects.iter().flatten().map(|o| (o.shape, o.tx)).collect();
        assert_eq!(left.len(), 2);
        assert!(left.contains(&(377, 55)) && left.contains(&(400, 50)));
    }
}

#[cfg(test)]
mod duel_pairing_tests {
    use crate::monsters::MonsterInfo;
    use crate::state::*;

    fn duelist(m: &mut WorldMap, at: (u16, u16, u8)) -> usize {
        let i = m.spawn_monster(String::new(), 721, 0, at, 1, &MonsterInfo::default());
        m.npcs[i].action = Some(27);
        i
    }

    /// 分開的決鬥者各自走到原位附近 12 格內的另一處，不是呆站在原地。
    #[test]
    fn parted_duellists_walk_off_to_a_nearby_spot() {
        let mut m = WorldMap::default();
        let (a, b) = (duelist(&mut m, (100, 100, 0)), duelist(&mut m, (105, 100, 0)));
        m.seek_duelists(&mut |_| 2);
        for _ in 0..8 {
            m.duel_swung(a, 20);
        }
        assert_eq!(m.breakoff.len(), 2, "兩個都要走開");
        let mut seed = 1u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        m.walk_off(&crate::walk::Collision::open(), &Default::default(), &mut rand);
        assert!(m.breakoff.is_empty());
        for i in [a, b] {
            let goal = m.npcs[i].path_goal.expect("有目的地");
            assert!(crate::map::dist(goal, m.npcs[i].cur) <= 12 + 12 && goal != m.npcs[i].cur, "{goal:?}");
        }
    }

    /// 24 格內還沒有對手的決鬥者兩兩配對；滿 8 招分開、歇一陣子；換了日程對手就放掉。
    #[test]
    fn duellists_pair_up_spar_eight_times_and_part() {
        let mut m = WorldMap::default();
        let (a, b, c) = (duelist(&mut m, (100, 100, 0)), duelist(&mut m, (105, 100, 0)), duelist(&mut m, (400, 100, 0)));
        m.seek_duelists(&mut |_| 2);
        assert_eq!((m.npcs[a].opponent, m.npcs[b].opponent, m.npcs[c].opponent), (Some(b), Some(a), None));
        for _ in 0..7 {
            m.duel_swung(a, 40);
        }
        assert_eq!(m.npcs[a].opponent, Some(b), "7 招還在打");
        m.duel_swung(a, 40);
        assert_eq!((m.npcs[a].opponent, m.npcs[b].opponent), (None, None), "第 8 招兩個一起分開");
        assert!(m.duel_swings.is_empty());
        // 剛分開時還在休息（pause = 40），不能立刻重新配對。
        m.seek_duelists(&mut |_| 2);
        assert_eq!((m.npcs[a].opponent, m.npcs[b].opponent), (None, None), "休息期間不重新配對");
        for i in [a, b] {
            if let Some(roam) = &mut m.npcs[i].roam {
                roam.pause = 0;
            }
        }
        // 休息結束後重新配對；一個換了日程，另一個的對手就放掉。
        m.seek_duelists(&mut |_| 2);
        assert_eq!(m.npcs[a].opponent, Some(b));
        m.npcs[a].action = Some(11);
        m.seek_duelists(&mut |_| 2);
        assert_eq!((m.npcs[a].opponent.is_some(), m.npcs[b].opponent), (true, None), "離開日程的人由換日程那一步放掉；留下的馬上放掉");
    }
}

#[cfg(test)]
mod hold_tests {
    use crate::monsters::MonsterInfo;
    use crate::state::*;

    /// 施法影格蓋過手上的東西；工具蓋過身上的武器；沒事的人手上是空的。
    #[test]
    fn casting_tools_and_weapons_take_turns_in_hand() {
        let mut m = WorldMap::default();
        let ready = HashMap::from([(602u16, crate::monsters::slot::LHAND)]);
        let who = m.spawn_monster(String::new(), 721, 0, (100, 100, 0), 1, &MonsterInfo::default());
        m.npcs[who].num = 5;
        m.npcs[who].items.push(Item::new(602, 0, 1));
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(602), "身上的劍");
        m.npcs[who].action = Some(8);
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(624), "礦工的鎬");
        m.npcs[who].cast = 2;
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(CASTING_SHAPE), "施法影格");
        (m.npcs[who].cast, m.npcs[who].action) = (1, None);
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(602), "剛開始施法還沒顯示");
    }
}

#[cfg(test)]
mod thief_tests {
    use crate::state::*;

    /// 小偷（日程 22）在聖者附近閒晃，貼上去就下手；下手後要等一陣子才再偷。
    #[test]
    fn a_thief_walks_up_to_the_avatar_and_steals_then_waits() {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        let thief = map.spawn_monster(String::new(), 721, 0, (108, 100, 0), 2, &info);
        map.npcs[thief].action = Some(22);
        let col = crate::walk::Collision::open();
        let none = Default::default();
        // 固定回傳 1：隨機的三分之一「不下手」不會發生。
        let mut stolen = 0;
        let mut first = None;
        for tick in 0..400 {
            map.roam_npcs(&col, &none, (100, 100), &mut |_| 1);
            // 沒有路徑計算器：路徑一設好就直接走到。
            let n = &mut map.npcs[thief];
            if let Some(g) = n.path_goal.filter(|_| !n.path.is_empty()) {
                n.cur = g;
                n.path.clear();
            }
            let hits = std::mem::take(&mut map.thefts);
            if !hits.is_empty() {
                first.get_or_insert(tick);
                stolen += hits.len();
                assert_eq!(hits, vec![thief]);
                assert!(crate::map::dist(map.npcs[thief].cur, (100, 100)) <= 1, "貼著聖者才下手");
            }
        }
        assert!(stolen >= 1, "下手過");
        // 等待期間（至少 32 個 tick）不會連續下手。
        assert!(stolen <= 400 / 32 + 1, "偷了 {stolen} 次");
    }
}
