//! 以真實 DOS 資料做世界／戰鬥／劇情整合測試（自 real_data.rs 拆出）；找不到資料目錄時略過。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_data::game::GameDir;

/// 黑門的死亡 usecode：先復活附近的同伴、排定下一段；下一段把整隊搬到治療所，還沒離開 Trinsic 就重新開始。
#[test]
fn black_gate_avatar_death() {
    use rexult_data::bodies::body_of;
    use rexult_data::game::GameKind;
    use rexult_data::script::Cell;
    use rexult_data::vm::{Event, Stop, Value, Vm, WorldObj, FLAG_DEAD, FLAG_IN_PARTY};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let run = |event: i64, left_trinsic: bool| {
        let mut vm = Vm::for_game(&g, None).unwrap();
        let (shape, frame) = body_of(GameKind::BlackGate, vm.npcs[1].shape as u16).unwrap();
        vm.npcs[1].flags |= (1 << FLAG_IN_PARTY) | (1 << FLAG_DEAD);
        vm.npcs[0].pos = (900, 1100, 0);
        vm.npcs[0].props[3] = -10;
        vm.set_flag(0x57, left_trinsic);
        vm.load_objects(vec![WorldObj { shape, frame, quality: 1, pos: (901, 1100, 0), removed: false, created: false, placed: false, temporary: false }]);
        vm.start(0x60e, Value::Ptr(0), event, &[]).unwrap();
        assert!(matches!(vm.run(), Stop::Done(_)));
        (vm.drain_events(), vm.npcs[0].props[3], vm.npcs[0].props[0])
    };
    let (first, ..) = run(4, true);
    assert!(first.iter().any(|e| matches!(e, Event::Resurrect { npc: 1, .. })));
    assert!(first.iter().any(|e| matches!(e, Event::Script { ops, .. } if ops.windows(2).any(|w| w == [Cell::Int(0x55), Cell::Int(0x60e)]))));
    let (second, hp, strength) = run(2, true);
    assert!(second.iter().any(|e| matches!(e, Event::MoveParty { to: (836, 1733, 1) })));
    assert_eq!(hp, strength);
    assert!(run(2, false).0.contains(&Event::Restart));
}

/// 蛇島的死亡 usecode 把聖者搬到僧侶島。
#[test]
fn serpent_isle_avatar_death() {
    use rexult_data::vm::{Event, Stop, Value, Vm};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.npcs[0].pos = (900, 1100, 0);
    vm.npcs[0].props[3] = -10;
    vm.load_objects(Vec::new());
    vm.start(0x400, Value::Ptr(0), 7, &[]).unwrap();
    let stop = vm.run();
    assert!(matches!(stop, Stop::Done(_)), "{stop:?}");
    assert!(vm.drain_events().contains(&Event::MoveNpc { npc: 0, to: (2407, 1147, 0) }), "{:?}", vm.unimplemented);
    assert!(vm.npcs[0].props[3] > 0);
    eprintln!("DIAG si death unimplemented {:?}", vm.unimplemented);
}

/// 敵人先打醒著的人；沒有別人時才打昏倒的聖者，打到重傷為止。
#[test]
fn foes_prefer_conscious_targets() {
    use rexult_data::combat::{tick, Field};
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let monsters = rexult_data::monsters::read_monsters(&g).unwrap();
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let (closed, shots, weapons, armor, families) = (Default::default(), Default::default(), Default::default(), Default::default(), Default::default());
    let field = Field {
        col: &col,
        closed: &closed,
        shots: &shots,
        weapons: &weapons,
        armor: &armor,
        ready: &armor,
        ammo_family: &families,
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
    let (a, z) = (m.npcs[0].cur, m.npcs[0].tz);
    m.npcs.truncate(1);
    m.npcs[0].props[0] = 30;
    m.npcs[0].props[3] = 0;
    let foe = m.spawn_monster("敵".into(), 501, 0, (a.0 + 1, a.1, z), 2, &monsters[&501]);
    let friend = m.spawn_monster("友".into(), 501, 0, (a.0 + 2, a.1, z), 1, &monsters[&501]);
    for n in [foe, friend] {
        m.npcs[n].props[0] = 40;
        m.npcs[n].props[3] = 10_000;
    }
    let mut roll = |n: u32| n.saturating_sub(1).min(20);
    for _ in 0..20 {
        assert_eq!(tick(&mut m.npcs, &field, 0, &mut roll).hurt, 0);
    }
    assert!(m.npcs[friend].props[3] < 10_000);
    m.npcs[friend].unused = true;
    let hurt: i64 = (0..20).map(|_| tick(&mut m.npcs, &field, 0, &mut roll).hurt).sum();
    assert!(hurt > 0);
}

/// `set_schedule_type` 讓 NPC 停在原地，到下一次換時段才回到日程（原地等待除外）；存檔保留這個狀態。
#[test]
fn usecode_schedule_change_holds_until_next_period() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::save::{SaveData, SavedPlace};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    m.place_npcs(Some(3));
    let num = (1..m.npcs.len()).find(|&i| !m.npcs[i].unused && m.npcs[i].schedule.len() > 1 && m.npcs[i].schedule.len() < 8).unwrap();
    let slots: Vec<u8> = m.npcs[num].schedule.iter().map(|e| e.slot).collect();
    let free = (0..8u8).find(|s| !slots.contains(s)).unwrap();
    m.npcs[num].set_activity(11, &|_, _| true);
    assert!(m.npcs[num].held);
    m.request_paths(free);
    assert!(!m.npcs[num].held);
    assert!(m.npcs[num].path_goal.is_some());

    let sd = SaveData {
        npc_items: Some(Vec::new()),
        inventory_tree: Some(Vec::new()),
        worn: Some(Vec::new()),
        weather: Some((0, 0)),
        books: Some(Vec::new()),
        name: Some("A".into()),
        monsters: Some(Vec::new()),
        npc_props: Some(Vec::new()),
        npc_places: Some(vec![SavedPlace { num: 7, pos: (1, 2, 3), kind: 11, alignment: 2, held: true }]),
        ..Default::default()
    };
    let back = SaveData::from_bytes(&sd.to_bytes()).unwrap();
    assert_eq!(back.npc_places, sd.npc_places);
}

/// usecode 的淡出淡入與行程切換會變成事件。
#[test]
fn death_usecode_fades_and_changes_schedules() {
    use rexult_data::vm::{Event, Value, Vm};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let run = |f: u32, ev: i64| {
        let mut vm = Vm::for_game(&g, None).unwrap();
        vm.npcs[0].props[3] = -10;
        vm.set_flag(0x57, true);
        vm.load_objects(Vec::new());
        vm.start(f, Value::Ptr(0), ev, &[]).unwrap();
        vm.run();
        vm.drain_events()
    };
    assert!(run(0x60e, 4).iter().any(|e| matches!(e, Event::Fade { out: true, .. })));
    assert!(run(0x60e, 2).contains(&Event::Schedule { npc: 167, kind: 11 }));
    assert!(run(0x610, 2).iter().any(|e| matches!(e, Event::Fade { out: false, .. })));
    // 蛇島：死亡函式淡出，接續的 0x636 淡入。
    let Ok(si) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    for (f, ev, want) in [(0x400, 7, true), (0x636, 2, false)] {
        let mut vm = Vm::for_game(&si, None).unwrap();
        vm.npcs[0].props[3] = -10;
        vm.load_objects(Vec::new());
        vm.start(f, Value::Ptr(0), ev, &[]).unwrap();
        vm.run();
        assert!(vm.drain_events().iter().any(|e| matches!(e, Event::Fade { out, .. } if *out == want)), "{f:#x}");
    }
}

/// 點床：`nap_time`；睡覺 usecode 回復生命、淡出並快轉時間，之後排定醒來。
#[test]
fn bed_usecode_naps_heals_and_passes_time() {
    use rexult_data::vm::{Event, Stop, Value, Vm, WorldObj};
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let run = |f: u32, bed: bool| {
            let mut vm = Vm::for_game(&g, None).unwrap();
            vm.npcs[0].props[0] = 20;
            vm.npcs[0].props[3] = 3;
            vm.npcs[0].props[9] = 20; // 不餓才會回血
            vm.load_objects(vec![WorldObj { shape: 1011, frame: 0, quality: 0, pos: (901, 1100, 0), removed: false, created: false, placed: false, temporary: false }]);
            let item = if bed { Vm::obj_ref(0) } else { Value::Ptr(0) };
            vm.start(f, item, 1, &[]).unwrap();
            let stop = vm.run();
            assert!(matches!(stop, Stop::Done(_)), "{game} {f:#x} {stop:?}");
            (vm.drain_events(), vm.npcs[0].props[3])
        };
        let (bed, _) = run(1011, true);
        assert!(bed.iter().any(|e| matches!(e, Event::Nap { shape: 1011, pos: (901, 1100, 0), .. })), "{game} {bed:?}");
        let (sleep, hp) = run(0x622, false);
        assert!(hp > 3, "{game} {hp}");
        assert!(sleep.iter().any(|e| matches!(e, Event::Fade { out: true, .. })), "{game}");
        assert!(sleep.iter().any(|e| matches!(e, Event::AdvanceTime { minutes } if *minutes >= 60)), "{game} {sleep:?}");
        // 排定的後續呼叫（事件 2）：蛇島會再進 0x622 淡入，不能重睡一次；0x623 叫醒聖者。
        let later = |f: u32| {
            let mut vm = Vm::for_game(&g, None).unwrap();
            vm.load_objects(Vec::new());
            vm.start(f, Value::Ptr(0), 2, &[]).unwrap();
            vm.run();
            vm.drain_events()
        };
        if game == "serpentisle" {
            let again = later(0x622);
            assert!(again.iter().any(|e| matches!(e, Event::Fade { out: false, .. })), "{again:?}");
            assert!(!again.iter().any(|e| matches!(e, Event::AdvanceTime { .. } | Event::Script { .. })), "{again:?}");
        }
        assert!(later(0x623).contains(&Event::Schedule { npc: 0, kind: 31 }), "{game}");
    }
}

/// 閒逛、顧店、踱步的 NPC 會在自己的範圍內走動；站立的不動；換時段仍回日程。
#[test]
fn loitering_npcs_move_within_their_area() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    m.place_npcs(Some(3));
    let col = rexult_data::walk::Collision::build(&m, &infos);
    m.settle_heights(&col);
    let closed = m.closed_door_tiles(&infos);
    let has = |_: u16, _: u8| true;
    let mut seed = 7u32;
    let mut rand = move |n: u32| {
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        (seed >> 16) % n.max(1)
    };
    let within = |a: (u16, u16), c: (u16, u16)| (c.0 as i32 - a.0 as i32).abs().max((c.1 as i32 - a.1 as i32).abs()) <= 20;
    // 觀察點取人最多的地方。
    let avatar = (1..m.npcs.len()).map(|i| m.npcs[i].cur).max_by_key(|&a| m.npcs.iter().skip(1).filter(|n| !n.unused && within(a, n.cur)).count()).unwrap();
    let near = |c: (u16, u16)| within(avatar, c);
    let picked: Vec<usize> = (1..m.npcs.len()).filter(|&i| !m.npcs[i].unused && near(m.npcs[i].cur)).collect();
    assert!(picked.len() >= 3);
    for (kind, reach) in [(11u8, 16i32), (7, 7), (4, 7), (25, 48), (1, 32), (10, 0)] {
        let mut world = WorldMap::load(&g).unwrap();
        world.add_initial_state(&g, &infos).unwrap();
        world.place_npcs(Some(3));
        world.settle_heights(&col);
        let start: Vec<(u16, u16)> = picked.iter().map(|&i| world.npcs[i].cur).collect();
        for &i in &picked {
            world.npcs[i].set_activity(kind, &has);
        }
        let mut moved = 0;
        for _ in 0..400 {
            world.roam_npcs(&col, &closed, avatar, &mut rand);
            world.advance_npcs(1, &col, &has);
            assert_heights(&world, &col);
            for (k, &i) in picked.iter().enumerate() {
                let c = world.npcs[i].cur;
                let d = (c.0 as i32 - start[k].0 as i32).abs().max((c.1 as i32 - start[k].1 as i32).abs());
                moved = moved.max(d);
                assert!(d <= reach, "kind {kind} npc {i} went {d}");
            }
        }
        assert_eq!(moved > 0, kind != 10, "kind {kind} moved {moved}");
    }
    // 換時段：新日程不同就回去；目的地和活動都沒變就繼續走。
    let slot_of = |n: &rexult_data::state::Npc, s: u8| n.entry_at(Some(s)).map(|e| ((e.tx, e.ty), e.kind));
    let i = (1..m.npcs.len()).find(|&i| !m.npcs[i].unused && m.npcs[i].schedule.len() > 1 && slot_of(&m.npcs[i], 3).is_some_and(|(_, k)| k == 11 || k == 7)).unwrap();
    let mut world = WorldMap::load(&g).unwrap();
    world.add_initial_state(&g, &infos).unwrap();
    world.place_npcs(Some(3));
    world.settle_heights(&col);
    let at = world.npcs[i].cur;
    for _ in 0..40 {
        world.roam_npcs(&col, &closed, at, &mut rand);
        world.advance_npcs(1, &col, &has);
    }
    assert!(world.npcs[i].roam.is_some());
    let now = slot_of(&world.npcs[i], 3);
    if let Some(same) = (4..8u8).find(|&s| slot_of(&world.npcs[i], s) == now) {
        world.request_paths(same);
        assert!(world.npcs[i].roam.is_some());
    }
    let other = (0..8u8).find(|&s| slot_of(&world.npcs[i], s) != now).unwrap();
    world.request_paths(other);
    let (goal, kind) = slot_of(&world.npcs[i], other).unwrap();
    assert!(world.npcs[i].roam.is_none());
    assert_eq!((world.npcs[i].path_goal, world.npcs[i].action), (Some(goal), Some(kind)));
}

/// 巡邏的 NPC 依序走訪路徑標記。
#[test]
fn patrolling_npcs_follow_path_marks() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        assert!(m.path_marks.len() > 20, "{game} {}", m.path_marks.len());
        m.place_npcs(Some(4));
        let col = rexult_data::walk::Collision::build(&m, &infos);
        m.settle_heights(&col);
        let closed = Default::default();
        let has = |_: u16, _: u8| true;
        let mut seed = 7u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 16) % n.max(1)
        };
        let guards: Vec<usize> = (1..m.npcs.len()).filter(|&i| !m.npcs[i].unused && m.npcs[i].action == Some(29)).collect();
        let mut report = Vec::new();
        for &i in &guards {
            let mut seen = std::collections::BTreeSet::new();
            let at = m.npcs[i].cur;
            let mut moved = false;
            for _ in 0..600 {
                moved |= m.npcs[i].cur != at;
                m.roam_npcs(&col, &closed, at, &mut rand);
                m.advance_npcs(1, &col, &has);
                assert_heights(&m, &col);
                let n = &m.npcs[i];
                seen.extend(m.path_marks.iter().filter(|p| p.pos.2 / 5 == n.tz / 5 && (p.pos.0 as i32 - n.cur.0 as i32).abs().max((p.pos.1 as i32 - n.cur.1 as i32).abs()) < 2).map(|p| p.num));
            }
            report.push((i, m.npcs[i].name.clone(), seen.len()));
            // 每位守衛都要動（走路線或閒逛）。
            assert!(moved, "{game} {i} {}", m.npcs[i].name);
        }
        eprintln!("DIAG {game} patrol {report:?}");
        let good: &[&str] =
            if game == "blackgate" { &["Jesse", "Stuart", "Amber", "Trent", "Paul", "Meryl", "Dustin", "Brion"] } else { &["Yelinda", "Password", "Jail_01", "D_Cantra", "Metal_man", "Hench1"] };
        for name in good {
            assert!(report.iter().any(|(_, n, seen)| n == name && *seen >= 2), "{game} {name} {report:?}");
        }
    }
}

/// 走在路上的 NPC，高度永遠是腳下那格站得住的高度（和尋路的假設一致）。
fn assert_heights(m: &rexult_data::map::WorldMap, col: &rexult_data::walk::Collision) {
    // 原始資料擺放的起點可能本身就被擋著（坐在家具上等），離開前不算。
    for n in m.npcs.iter().filter(|n| !n.unused && n.shape != 0 && !n.path.is_empty() && n.draw.is_none() && n.cur != (n.tx, n.ty)) {
        assert_eq!(col.lift_at(n.cur.0 as i32, n.cur.1 as i32, n.tz as i32, 3), Some(n.tz as i32), "{} 在 {:?}", n.name, n.cur);
    }
}

/// 「走過來講話」：走到聖者身邊才開口，開過一次就不再重複，行程重設後可以再來。
#[test]
fn talk_schedule_approaches_once() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    m.place_npcs(Some(3));
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let closed = m.closed_door_tiles(&infos);
    let has = |_: u16, _: u8| true;
    let mut rand = |_: u32| 0;
    let at = m.npcs[0].cur;
    let z = m.npcs[0].tz as i32;
    // 找聖者附近一個走得到、8 格以上的位置放 NPC。
    let from = (-14i32..=14)
        .flat_map(|dy| (-14i32..=14).map(move |dx| (dx, dy)))
        .filter(|(dx, dy)| dx.abs().max(dy.abs()) >= 8)
        .map(|(dx, dy)| ((at.0 as i32 + dx) as u16, (at.1 as i32 + dy) as u16))
        .find(|&p| col.lift_at(p.0 as i32, p.1 as i32, z, 3) == Some(z) && col.find_path(p, at, z, 4_000).is_some_and(|path| path.iter().all(|t| !closed.contains(t))))
        .unwrap();
    let i = 1;
    let n = &mut m.npcs[i];
    (n.cur, n.tz, n.unused) = (from, z as u8, false);
    n.set_activity(3, &has);
    let mut wanted = None;
    for _ in 0..200 {
        wanted = m.roam_npcs(&col, &closed, at, &mut rand).filter(|&w| w == i);
        if wanted.is_some() {
            break;
        }
        m.advance_npcs(1, &col, &has);
    }
    assert_eq!(wanted, Some(i), "從 {from:?} 走到 {:?}", m.npcs[i].cur);
    let c = m.npcs[i].cur;
    assert!((c.0 as i32 - at.0 as i32).abs().max((c.1 as i32 - at.1 as i32).abs()) <= 5);
    m.mark_talked(i);
    assert_ne!(m.roam_npcs(&col, &closed, at, &mut rand), Some(i));
    m.npcs[i].set_activity(3, &has);
    assert_eq!(m.roam_npcs(&col, &closed, at, &mut rand), Some(i));
    // 玩家先開口（走動狀態可能還沒建立）也算講過。
    m.npcs[i].set_activity(3, &has);
    m.mark_talked(i);
    assert_eq!(m.roam_npcs(&col, &closed, at, &mut rand).filter(|&w| w == i), None);
}

/// 跳舞的 NPC 停在定點時，動作影格會持續變化。
#[test]
fn dancers_keep_animating_between_moves() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    m.place_npcs(Some(3));
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let has = |_: u16, _: u8| true;
    // 編號 % 3 == 1 的 NPC 是「甩手」兩格交替。
    let i = 4;
    m.npcs[i].unused = false;
    m.npcs[i].set_activity(4, &has);
    let mut frames = std::collections::BTreeSet::new();
    let mut rand = |_: u32| 0;
    let at = m.npcs[i].cur;
    for _ in 0..20 {
        m.roam_npcs(&col, &Default::default(), at, &mut rand);
        m.advance_npcs(1, &col, &has);
        let n = &m.npcs[i];
        if n.path.is_empty() {
            frames.insert(n.frame % 16);
        }
    }
    assert!(frames.contains(&14) && frames.contains(&15), "{frames:?}");
}

/// 農夫走到作物旁邊割它；礦工敲礦石，礦石會裂開。
#[test]
fn farmers_and_miners_change_what_they_work_on() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let has = |_: u16, _: u8| true;
    for (kind, shapes) in [(6u8, &[423u16][..]), (8, &[915, 916, 645, 760][..])] {
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        m.place_npcs(Some(2));
        let col = rexult_data::walk::Collision::build(&m, &infos);
        // 農夫用日程裡的那一位；礦工的日程附近沒有礦，搬到一塊礦石旁邊。
        let i = m.npcs.iter().position(|n| !n.unused && n.action == Some(6)).unwrap();
        if kind == 8 {
            let (ore, spot) = m
                .objects
                .iter()
                .flatten()
                .filter(|o| matches!(o.shape, 915 | 916) && o.frame < 3)
                .find_map(|ore| {
                    (-6i32..=6)
                        .flat_map(|d| [(d, 3), (d, -3), (3, d), (-3, d)])
                        .map(|(dx, dy)| ((ore.tx as i32 + dx) as u16, (ore.ty as i32 + dy) as u16))
                        .find(|&p| col.lift_at(p.0 as i32, p.1 as i32, ore.tz as i32, 3) == Some(ore.tz as i32) && col.find_path(p, (ore.tx, ore.ty), ore.tz as i32, 2_000).is_some())
                        .map(|p| (*ore, p))
                })
                .unwrap();
            (m.npcs[i].cur, m.npcs[i].tz) = (spot, ore.tz);
        }
        m.npcs[i].set_activity(kind, &has);
        let count = |m: &WorldMap| {
            let mut v: Vec<(u16, u16, u16, u8)> = m.objects.iter().flatten().filter(|o| shapes.contains(&o.shape)).map(|o| (o.tx, o.ty, o.shape, o.frame)).collect();
            v.sort_unstable();
            v
        };
        let before = count(&m);
        let at = m.npcs[i].cur;
        let mut seed = 0x9e37_79b9_u64;
        let mut rand = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as u32
        };
        // 農夫割過的作物會有一些重新發芽（影格組內從 3 回到 0）。
        let mut regrown = false;
        let mut last = count(&m);
        for tick in 0..3000 {
            m.roam_npcs(&col, &Default::default(), at, &mut rand);
            m.advance_npcs(1, &col, &has);
            if kind == 6 && tick % 10 == 0 {
                let now = count(&m);
                regrown |= last.iter().zip(&now).any(|(a, b)| a.3 % 4 == 3 && b.3 % 4 != 3);
                last = now;
            }
        }
        assert!(kind != 6 || regrown, "作物沒有長回來");
        let after = count(&m);
        let changed = before.iter().filter(|t| !after.contains(t)).count();
        assert!(changed > 0, "kind {kind}: {} 在 {:?} 沒改變任何東西", m.npcs[i].name, m.npcs[i].cur);
        eprintln!("kind {kind}: 改變 {changed} 個");
    }
}

/// 跟隨的 NPC 走向聖者，怕生的躲開，吃草的停下來低頭。
#[test]
fn hounds_follow_shy_npcs_flee_and_grazers_eat() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    m.place_npcs(Some(3));
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let has = |_: u16, _: u8| true;
    let at = m.npcs[0].cur;
    let z = m.npcs[0].tz as i32;
    let dist = |p: (u16, u16)| (p.0 as i32 - at.0 as i32).abs().max((p.1 as i32 - at.1 as i32).abs());
    // 聖者附近走得到、指定距離的一格。
    let spot = |lo: i32, hi: i32| {
        (-hi..=hi)
            .flat_map(|dy| (-hi..=hi).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| ((at.0 as i32 + dx) as u16, (at.1 as i32 + dy) as u16))
            .find(|&p| dist(p) >= lo && col.lift_at(p.0 as i32, p.1 as i32, z, 3) == Some(z) && col.find_path(at, p, z, 4_000).is_some())
            .unwrap()
    };
    let mut seed = 0x2545_f491_u64;
    let mut rand = |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as u32
    };
    let i = 1;
    let mut run = |m: &mut WorldMap, kind: u8, from: (u16, u16), ticks: usize| {
        let n = &mut m.npcs[i];
        (n.cur, n.tz, n.unused) = (from, z as u8, false);
        n.set_activity(kind, &has);
        let mut frames = std::collections::BTreeSet::new();
        for _ in 0..ticks {
            m.roam_npcs(&col, &Default::default(), at, &mut rand);
            m.advance_npcs(1, &col, &has);
            frames.insert(m.npcs[i].frame % 16);
        }
        (m.npcs[i].cur, frames)
    };
    let from = spot(8, 12);
    let (end, _) = run(&mut m, 9, from, 100);
    assert!(dist(end) <= 3, "跟隨：{from:?} → {end:?}");
    let from = spot(2, 3);
    let (end, _) = run(&mut m, 20, from, 60);
    assert!(dist(end) > dist(from) + 2, "怕生：{from:?} → {end:?}，聖者在 {at:?}");
    let (_, frames) = run(&mut m, 17, spot(6, 10), 300);
    assert!(frames.contains(&14) && frames.contains(&15), "吃草：{frames:?}");
}

/// 怕生的 NPC 換時段後照樣走到日程地點：聖者在附近（但沒近到要躲）不能打斷。
#[test]
fn shy_npcs_still_reach_their_schedule_spot() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let has = |_: u16, _: u8| true;
    let (i, slot) = m.npcs.iter().enumerate().find_map(|(i, n)| (!n.unused).then(|| n.schedule.iter().find(|e| e.kind == 20).map(|e| (i, e.slot))).flatten()).unwrap();
    m.place_npcs(Some((slot + 7) % 8));
    let reqs = m.request_paths(slot);
    let req = reqs.iter().find(|r| r.idx == i).expect("換時段要移動");
    let goal = req.goal;
    // 聖者在目的地另一側 20 格外：在活動範圍內，但整條路都沒近到要躲（路從東南邊過來）。
    let at = (goal.0 - 20, goal.1 - 20);
    let path = col.find_path(req.from, goal, req.z, 400_000);
    assert!(path.is_some(), "{} 沒有路", m.npcs[i].name);
    let mut rand = |_: u32| 0;
    // 路徑在背景算好之前先跑幾個 tick。
    for _ in 0..5 {
        m.roam_npcs(&col, &Default::default(), at, &mut rand);
    }
    m.apply_path(req, path);
    for _ in 0..1500 {
        if m.npcs[i].cur == goal {
            break;
        }
        m.roam_npcs(&col, &Default::default(), at, &mut rand);
        m.advance_npcs(1, &col, &has);
    }
    assert_eq!(m.npcs[i].cur, goal, "{}", m.npcs[i].name);
}

/// 沒有日程表的 NPC 照 `npc.dat` 的行程：換時段也不變，有日程表的仍照表。
#[test]
fn npcs_without_a_schedule_keep_their_own_activity() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let elsi = m.npcs.iter().position(|n| n.name == "Elsi").unwrap();
    for slot in 0..8 {
        m.place_npcs(Some(slot));
        assert_eq!(m.npcs[elsi].action, Some(17));
        m.request_paths((slot + 1) % 8);
        assert_eq!(m.npcs[elsi].action, Some(17));
        for n in m.npcs.iter().filter(|n| !n.schedule.is_empty() && !n.unused && n.shape != 0 && n.num > 0 && !n.follow) {
            assert_eq!(n.action, n.entry_at(Some((slot + 1) % 8)).map(|e| e.kind), "{}", n.name);
        }
    }
    // 被帶到別處後，換時段不會自己走回 `npc.dat` 的位置。
    m.npcs[elsi].cur.0 += 30;
    for slot in 0..8 {
        assert!(m.request_paths(slot).iter().all(|r| r.idx != elsi));
    }
}

/// 日程地點在樓上的 NPC 放到可站的高度；站在家具上的（周圍地面站得住）維持原高度。
#[test]
fn schedule_spots_on_other_floors_get_a_standable_height() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let i = m.npcs.iter().position(|n| n.name == "Guard5").unwrap();
    m.place_npcs(Some(2));
    let before = m.npcs.iter().map(|n| n.tz).collect::<Vec<_>>();
    m.settle_heights(&col);
    assert_eq!(m.npcs[i].tz, 7);
    let moved: Vec<_> = m.npcs.iter().zip(&before).filter(|(n, b)| n.tz != **b).collect();
    assert!(!moved.is_empty() && moved.len() <= 10, "只該動到少數人：{}", moved.len());
    for (n, _) in moved {
        assert!(n.draw.is_none() && n.action.and_then(rexult_data::state::pose_for).is_none(), "{}", n.name);
        assert_eq!(col.lift_at(n.cur.0 as i32, n.cur.1 as i32, n.tz as i32, 3), Some(n.tz as i32), "{}", n.name);
    }
}

/// 顧店的 NPC 在聖者附近時偶爾要求執行「靠近」usecode；離遠了不會。usecode 本身會講話。
#[test]
fn shopkeepers_bark_when_the_avatar_is_near() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::vm::{Event, Stop, Value, Vm};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    m.place_npcs(Some(3));
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let has = |_: u16, _: u8| true;
    let i = m.npcs.iter().position(|n| !n.unused && n.action == Some(7)).unwrap();
    let at = m.npcs[i].cur;
    let mut seed = 0x1234_5678_u64;
    let mut rand = |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as u32
    };
    let mut count = |m: &mut WorldMap, near: (u16, u16)| {
        let mut c = 0;
        for _ in 0..600 {
            m.roam_npcs(&col, &Default::default(), near, &mut rand);
            m.advance_npcs(1, &col, &has);
            c += usize::from(m.barkers.contains(&i));
        }
        c
    };
    let near = count(&mut m, at);
    eprintln!("BARKS {near} / 600");
    assert!(near > 3, "{}", m.npcs[i].name);
    let far = (m.npcs[i].cur.0 + 30, m.npcs[i].cur.1);
    assert_eq!(count(&mut m, far), 0);
    // 全部 NPC 的事件 0：沒有當掉的，而且確實有人講話。
    let mut vm = Vm::for_game(&g, None).unwrap();
    let mut barks = 0;
    for npc in 1..vm.npcs.len() as i32 {
        let id = 0x400 + npc as u32;
        if !vm.has_function(id) {
            continue;
        }
        vm.start(id, Value::Ptr(npc), 0, &[]).unwrap();
        for _ in 0..50 {
            if !matches!(vm.run(), Stop::Click) {
                break;
            }
        }
        barks += vm.drain_events().iter().filter(|e| matches!(e, Event::Bark { .. })).count();
    }
    assert!(barks > 100, "{barks}");
}

/// 鐵匠走完一輪打鐵：劍胚燒紅、移到鐵砧、敲打、淬火；換行程後爐火熄滅。
#[test]
fn blacksmiths_work_the_forge() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut base = WorldMap::load(&g).unwrap();
        base.add_initial_state(&g, &infos).unwrap();
        let smiths: Vec<(usize, u8)> = base.npcs.iter().enumerate().filter(|(_, n)| !n.unused).filter_map(|(i, n)| n.schedule.iter().find(|e| e.kind == 13).map(|e| (i, e.slot))).collect();
        assert!(!smiths.is_empty());
        for (i, slot) in smiths {
            let mut m = WorldMap::load(&g).unwrap();
            m.add_initial_state(&g, &infos).unwrap();
            m.place_npcs(Some(slot));
            let col = rexult_data::walk::Collision::build(&m, &infos);
            m.settle_heights(&col);
            let closed = m.closed_door_tiles(&infos);
            let has = |_: u16, _: u8| true;
            let at = m.npcs[i].cur;
            let mut rand = |n: u32| n.saturating_sub(1) / 2;
            let shape = |m: &WorldMap, s: u16| {
                m.objects
                    .iter()
                    .flatten()
                    .filter(|o| o.shape == s && (o.tx as i32 - at.0 as i32).abs().max((o.ty as i32 - at.1 as i32).abs()) <= 24)
                    .map(|o| (o.tx, o.ty, o.tz, o.frame))
                    .collect::<Vec<_>>()
            };
            let (mut hot, mut spots, mut quenched) = (false, std::collections::BTreeSet::new(), 0);
            let mut was_hot = false;
            // 爐子和鐵砧的頂面（劍胚要被放上去的高度），以及一開始就在附近的劍胚。
            let top = |m: &WorldMap, s: u16, h: i32| {
                let o = m.objects.iter().flatten().filter(|o| o.shape == s).min_by_key(|o| (o.tx as i32 - at.0 as i32).abs().max((o.ty as i32 - at.1 as i32).abs())).unwrap();
                (o.tx, o.ty, (o.tz as i32 + h) as u8)
            };
            let (fire, anvil) = (top(&m, 739, m.forge_tops[0].2), top(&m, 991, m.forge_tops[1].2));
            let over = |b: (u16, u16, u8), o: (u16, u16, u8)| b.2 == o.2 && b.0.abs_diff(o.0) <= 4 && b.1.abs_diff(o.1) <= 4;
            let start: Vec<_> = shape(&m, 668).iter().map(|b| (b.0, b.1, b.2)).collect();
            for _ in 0..800 {
                m.roam_npcs(&col, &closed, at, &mut rand);
                m.advance_npcs(1, &col, &has);
                assert_heights(&m, &col);
                // 附近可能原本就有別的劍胚，看全部。
                let blanks = shape(&m, 668);
                for b in blanks.iter().map(|b| (b.0, b.1, b.2)).filter(|b| !start.contains(b)) {
                    if over(b, fire) {
                        spots.insert("爐");
                    }
                    if over(b, anvil) {
                        spots.insert("砧");
                    }
                }
                let frame = blanks.iter().map(|b| b.3).max().unwrap_or(0);
                hot |= frame == 4;
                was_hot |= frame > 0;
                if was_hot && frame == 0 {
                    quenched += 1;
                    was_hot = false;
                }
            }
            let name = m.npcs[i].name.clone();
            assert!(hot && spots.len() == 2 && quenched >= 2, "{game} {name} 燒紅 {hot} 位置 {spots:?} 淬火 {quenched}");
            // 換到別的行程：爐火熄滅。
            for o in m.objects.iter_mut().flatten().filter(|o| o.shape == 739) {
                o.frame = 3;
            }
            let Some(other) = (0..8).find(|&s| m.npcs[i].entry_at(Some(s)).is_some_and(|e| e.kind != 13)) else { continue };
            m.request_paths(other);
            assert!(shape(&m, 739).iter().any(|o| o.3 == 0), "{game} {name}");
        }
    }
}

#[test]
fn ship_parts_stand_in_the_world() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let mut map = WorldMap::load(&g).unwrap();
    map.add_initial_state(&g, &ShapeInfos::load(&g).unwrap()).unwrap();
    // 船的零件是世界裡的物件，不是收在船「裡面」。
    assert!(!map.barges.is_empty());
    assert!(!map.contents.keys().any(|k| k.3 == 961));
    let deck = map.objects.iter().flatten().filter(|o| o.shape == 840).count();
    assert!(deck > 10, "{deck}");
}

#[test]
fn original_carpet_usecode_starts_flying() {
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    use rexult_data::vm::{Event, Scene, Stop, Vm, WorldObj};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    // 飛毯：零件全是 shape 840 的那一艘。
    let carpet = m.barges.iter().position(|b| m.objects.iter().flatten().any(|o| o.shape == 840 && b.contains(o.tx as i32, o.ty as i32))).unwrap();
    let b = m.barges[carpet];
    let snap: Vec<WorldObj> = m
        .objects
        .iter()
        .flatten()
        .filter(|o| o.kind != ObjKind::Npc && b.contains(o.tx as i32, o.ty as i32))
        .map(|o| WorldObj { shape: o.shape, frame: o.frame, quality: 0, pos: (o.tx as i64, o.ty as i64, o.tz as i64), removed: false, created: false, placed: false, temporary: false })
        .collect();
    let part = snap.iter().position(|o| o.shape == 840).unwrap();
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.load_objects(snap);
    vm.scene = Scene { barges: m.barges.clone(), ..Scene::default() };
    let at = (b.pos.0 as i64 - 2, b.pos.1 as i64 - 2, b.pos.2 as i64);
    vm.npcs = vec![rexult_data::vm::NpcInfo { shape: 721, pos: at, ..Default::default() }];
    let run = |vm: &mut Vm, id: u32, item: rexult_data::vm::Value| {
        vm.start(id, item, 1, &[]).unwrap();
        let mut events = Vec::new();
        for _ in 0..20 {
            let stop = vm.run();
            events.extend(vm.drain_events());
            if !matches!(stop, Stop::Click) {
                break;
            }
        }
        events
    };
    // 雙擊飛毯：聖者坐上座位。
    let mut events = run(&mut vm, 840, Vm::obj_ref(part));
    let seated = events.iter().find_map(|e| if let Event::Sit { at, .. } = e { Some(*at) } else { None }).unwrap();
    // 全隊坐定後由遊戲呼叫駕駛 usecode（0x634），它才讓飛毯起飛。
    vm.npcs[0].pos = seated;
    events.extend(run(&mut vm, 0x634, rexult_data::vm::Value::Ptr(0)));
    eprintln!("DIAG carpet {b:?} events {events:?}; unimpl {:?}", vm.unimplemented);
    assert!(events.contains(&Event::BargeMove { pos: b.pos, moving: true }));
}

#[test]
fn ships_sail_and_turn_with_their_parts() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::walk::Collision;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let mut col = Collision::build(&m, &infos);
    let total = |m: &WorldMap| m.objects.iter().map(Vec::len).sum::<usize>();
    let before = total(&m);
    let (mut sailed, mut turned, mut quarter) = (0, 0, 0);
    for i in 0..m.barges.len() {
        for d in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
            let b = m.barges[i];
            let Some(moved) = m.step_barge(i, d, &col, &infos) else { continue };
            col.move_objects(&moved.from, &moved.to, &infos);
            sailed += 1;
            assert_eq!((m.barges[i].pos.0 as i32, m.barges[i].pos.1 as i32), (b.pos.0 as i32 + d.0, b.pos.1 as i32 + d.1));
            assert!(moved.from.iter().zip(&moved.to).all(|(a, b)| (b.tx as i32, b.ty as i32) == (a.tx as i32 + d.0, a.ty as i32 + d.1)));
            break;
        }
        // 掉頭再掉回來：東西回到原位。
        let dir = m.barges[i].dir;
        let parts = |m: &WorldMap| {
            let mut v: Vec<_> = m.objects.iter().flatten().filter(|o| m.barges[i].contains(o.tx as i32, o.ty as i32)).map(|o| (o.tx, o.ty, o.shape, o.frame)).collect();
            v.sort_unstable();
            v
        };
        let was = parts(&m);
        if m.turn_barge(i, dir + 2, &col, &infos).is_some() {
            assert!(m.turn_barge(i, dir, &col, &infos).is_some());
            turned += 1;
            assert_eq!(parts(&m), was, "船 {i} 掉頭");
        }
        // 右轉再左轉（擋住就略過）。
        col = Collision::build(&m, &infos);
        let was = parts(&m);
        if let Some(a) = m.turn_barge(i, dir + 1, &col, &infos) {
            col.move_objects(&a.from, &a.to, &infos);
            if let Some(b) = m.turn_barge(i, dir, &col, &infos) {
                col.move_objects(&b.from, &b.to, &infos);
                quarter += 1;
                assert_eq!(parts(&m), was, "船 {i} 轉 90 度");
            }
        }
        // 就地更新的碰撞表要和重建的一樣。
        let fresh = Collision::build(&m, &infos);
        let (x0, y0, x1, y1) = m.barges[i].footprint();
        for y in y0 - 8..=y1 + 8 {
            for x in x0 - 8..=x1 + 8 {
                for z in 0..6 {
                    assert_eq!(col.object_within(x, y, z, z + 1), fresh.object_within(x, y, z, z + 1), "船 {i} ({x},{y},{z})");
                }
            }
        }
    }
    eprintln!("DIAG barges {} sailed {sailed} turned {turned} quarter {quarter}", m.barges.len());
    assert_eq!(total(&m), before);
    assert!(sailed > 0 && turned > 0 && quarter > 0);
    // 不管周圍地形（空白碰撞表）：每艘船右轉一圈、再左轉回來，零件和影格都要復原。
    let open = Collision::empty();
    for i in 0..m.barges.len() {
        let dir = m.barges[i].dir;
        let everything = |m: &WorldMap| {
            let mut v: Vec<_> = m.objects.iter().flatten().map(|o| (o.tx, o.ty, o.tz, o.shape, o.frame)).collect();
            v.sort_unstable();
            v
        };
        m.barges[i].moving = true;
        let was = everything(&m);
        for turn in [1, 0] {
            assert!(m.turn_barge(i, dir + turn, &open, &infos).is_some());
        }
        m.barges[i].moving = false;
        let now = everything(&m);
        assert!(now == was, "船 {i} 右轉再左轉");
    }
}

#[test]
fn path_marks_stay_invisible_even_when_created_at_runtime() {
    use rexult_data::{flex::Flex, map::*, palette::Palette, render::*};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let mut map = WorldMap::load(&g).unwrap();
    let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap(), 0).unwrap();
    let r = MapRenderer::new(&Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap(), ShapeInfos::load(&g).unwrap(), pal);
    let view = View { tx: 560, ty: 2560, w: 40, h: 25, lift_cutoff: 255, layers: ALL_LAYERS };
    let before = r.render(&map, view).rgba;
    // 劇情 usecode 當場生出的標記（SI 的火環）。
    let mark = FixedObject { kind: ObjKind::Loose, tx: 580, ty: 2572, tz: 0, shape: PATH_MARK_SHAPE, frame: 0, quality: 0, temporary: false };
    map.objects[mark.ty as usize / 16 * CHUNKS_PER_SIDE + mark.tx as usize / 16].push(mark);
    assert!(r.render(&map, view).rgba == before);
    assert!((0..16).all(|dy| (0..16).all(|dx| !r.object_hit(&mark, mark.tx as i32 * 8 + dx - 8, mark.ty as i32 * 8 + dy - 8))));
}

#[test]
fn using_a_powder_keg_sets_it_off() {
    use rexult_data::vm::{Event, Vm, WorldObj};
    for name in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{name}"), None) else { continue };
        let mut vm = Vm::for_game(&g, None).unwrap();
        vm.load_objects(vec![WorldObj { shape: 704, frame: 0, quality: 0, pos: (100, 200, 0), removed: false, created: false, placed: true, temporary: false }]);
        vm.start(0x2c0, Vm::obj_ref(0), 1, &[]).unwrap();
        vm.run();
        let events = vm.drain_events();
        assert!(events.iter().any(|e| matches!(e, Event::Explode { at: (100, 200, 0) })), "{name}: {events:?}");
    }
}

/// 出手音效的編號都在該款 `ADLIBSFX.DAT` 的範圍內，打鬥時會回報出手。
#[test]
fn weapons_and_monsters_have_attack_sounds() {
    use rexult_data::combat::{tick, Field};
    use rexult_data::map::{ShapeInfos, WorldMap};
    for name in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{name}"), None) else { continue };
        let count = rexult_data::flex::Flex::open(g.file("ADLIBSFX.DAT").unwrap()).unwrap().len() as u16;
        let sounds = rexult_data::monsters::read_weapon_sfx(&g).unwrap();
        let monsters = rexult_data::monsters::read_monsters(&g).unwrap();
        let own: Vec<u16> = monsters.values().filter_map(|m| m.sfx).collect();
        assert!(sounds.len() > 20 && own.len() > 5, "{name}: {} {}", sounds.len(), own.len());
        assert!(sounds.values().chain(&own).all(|&s| s < count), "{name}: {sounds:?} {own:?}");

        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let col = rexult_data::walk::Collision::build(&m, &infos);
        let weapons = rexult_data::monsters::read_weapons(&g).unwrap();
        let (closed, shots, armor, families) = (Default::default(), Default::default(), Default::default(), Default::default());
        let field = Field {
            col: &col,
            closed: &closed,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &families,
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
        let (a, z) = (m.npcs[0].cur, m.npcs[0].tz);
        m.npcs.truncate(1);
        // 要挑夠壯的：剩不到 3 點生命的小動物會直接逃。
        let info = monsters.iter().filter(|(_, i)| i.strength >= 3).min_by_key(|(&shape, _)| shape).map(|(_, &i)| i).unwrap();
        let foe = m.spawn_monster("敵".into(), 501, 0, (a.0 + 1, a.1, z), 2, &info);
        let mut roll = |_: u32| 0;
        let out = tick(&mut m.npcs, &field, 0, &mut roll);
        assert_eq!(out.swings.first().map(|s| s.npc), Some(foe), "{name}");
    }
}

#[test]
fn weapon_and_ammo_powers() {
    use rexult_data::monsters::{power, read_powers};
    let base = "/Library/Application Support/Exult";
    for (dir, shape, bit) in [("blackgate", 529, power::POISON), ("blackgate", 568, power::SLEEP), ("serpentisle", 568, power::SLEEP | power::NO_DAMAGE)] {
        let Ok(game) = GameDir::detect(format!("{base}/{dir}"), None) else { continue };
        assert_eq!(read_powers(&game).unwrap().get(&shape), Some(&bit), "{dir} {shape}");
    }
}

#[test]
fn monster_immunities() {
    use rexult_data::combat::{ASLEEP, PARALYZED, POISONED};
    let Ok(bg) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let monsters = rexult_data::monsters::read_monsters(&bg).unwrap();
    let safe = |s: u16| monsters.get(&s).map(|m| [ASLEEP, PARALYZED, POISONED].map(|f| m.immune_flags >> f & 1 != 0));
    // 骷髏三樣都不怕；毒蛇不怕睡眠與毒。
    assert_eq!(safe(528), Some([true, true, true]));
    assert_eq!(safe(529), Some([true, false, true]));
}

#[test]
fn burst_arrows_and_kegs_explode() {
    use rexult_data::monsters::read_explosives;
    let Ok(bg) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let e = read_explosives(&bg).unwrap();
    assert!(e.contains_key(&554) && e.contains_key(&704));
    assert_eq!(e.get(&704).map(|x| (x.points, x.kind)), Some((40, 1)));
    assert!(!e.contains_key(&529), "毒蛇的牙不會爆炸");
}

#[test]
fn weapon_and_armor_flags_load() {
    use rexult_data::monsters::{read_armor_immunity, read_hit_flags};
    for dir in ["blackgate", "serpentisle"] {
        let Ok(game) = GameDir::detect(format!("/Library/Application Support/Exult/{dir}"), None) else { continue };
        let hits = read_hit_flags(&game).unwrap();
        let immune = read_armor_immunity(&game).unwrap();
        println!("{dir} hits {hits:?} immune {immune:?}");
        assert!(!hits.is_empty(), "{dir}");
    }
}

/// 黑門地圖的四邊都是海：船往東開出去要從西邊回來。
#[test]
fn black_gate_ship_sails_across_the_seam() {
    use rexult_data::barge::Barge;
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::walk::Collision;

    let Ok(game) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&game).unwrap();
    let mut map = WorldMap::load(&game).unwrap();
    map.add_initial_state(&game, &infos).unwrap();
    let mut col = Collision::build(&map, &infos);
    let i = map.barges.len();
    map.barges.push(Barge { pos: (3069, 1500, 0), xtiles: 4, ytiles: 4, dir: 1, moving: true });
    for _ in 0..4 {
        let moved = map.step_barge(i, (1, 0), &col, &infos).unwrap();
        col.move_objects(&moved.from, &moved.to, &infos);
    }
    assert_eq!(map.barges[i].pos, (1, 1500, 0));
}

#[test]
fn silver_seed_lever_sits_on_its_pedestal() {
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let mut map = WorldMap::load(&g).unwrap();
    map.add_initial_state(&g, &ShapeInfos::load(&g).unwrap()).unwrap();
    let levers = |m: &WorldMap| -> Vec<(u16, u16, u8)> {
        m.objects.iter().flatten().filter(|o| o.shape == 787 && o.kind != ObjKind::Npc && o.tx.abs_diff(2936) <= 5 && o.ty.abs_diff(2726) <= 5).map(|o| (o.tx, o.ty, o.tz)).collect()
    };
    assert_eq!(levers(&map), [(2937, 2727, 2)]);
    // 舊存檔裡還在原位的，讀進來再修一次；重複做不會多搬。
    for o in map.objects.iter_mut().flatten().filter(|o| o.shape == 787 && (o.tx, o.ty, o.tz) == (2937, 2727, 2)) {
        (o.tx, o.ty, o.tz) = (2936, 2726, 0);
    }
    map.fix_silver_seed_lever();
    map.fix_silver_seed_lever();
    assert_eq!(levers(&map), [(2937, 2727, 2)]);
}

/// 聖者與一般人都有出手用的影格（3 備戰、4 舉、5 伸、6 揮）。
#[test]
fn people_have_swing_frames() {
    use rexult_data::flex::Flex;
    use rexult_data::map::ShapeInfos;
    use rexult_data::render::MapRenderer;
    for name in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{name}"), None) else { continue };
        let pal = rexult_data::palette::Palette::from_flex(&Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap(), 0).unwrap();
        let r = MapRenderer::new(&Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap(), ShapeInfos::load(&g).unwrap(), pal);
        let styles = rexult_data::monsters::read_swing_styles(&g).unwrap();
        assert!(styles.len() > 20, "{name}");
        // 聖者外形；四個方向的這四格都要畫得出來。
        for face in [0u8, 16, 32, 48] {
            for f in [3u8, 4, 5, 6] {
                assert!(r.has_frame(721, face + f), "{name}: 聖者缺 {} 格", face + f);
            }
        }
    }
}

/// 黑門的武器 782：腳本拿 `click_on_item` 的座標放效果，要落在被打中的人身上。
#[test]
fn weapon_usecode_places_its_effects_on_the_victim() -> Result<(), Box<dyn std::error::Error>> {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::vm::{Value, Vm};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return Ok(()) };
    let infos = ShapeInfos::load(&g)?;
    let mut m = WorldMap::load(&g)?;
    m.add_initial_state(&g, &infos)?;
    let table = rexult_data::monsters::read_weapon_usecode(&g)?;
    let (Some(&function), Some(victim)) = (table.get(&782), m.npcs.get(1)) else { return Err("缺武器或人物".into()) };
    let at = (i64::from(victim.cur.0), i64::from(victim.cur.1), i64::from(victim.tz));
    let mut vm = Vm::for_game(&g, None)?;
    vm.load_npcs(&m.npcs);
    vm.start(u32::from(function), Value::Ptr(1), 4, &[])?;
    vm.run();
    let made: Vec<_> = vm.objs.iter().filter(|o| o.created).map(|o| o.pos).collect();
    assert_eq!(made, vec![at, at]);
    Ok(())
}

/// 受傷閃紅用的第 8 個調色盤，兩款遊戲都偏紅。
#[test]
fn the_hurt_palette_is_red() -> Result<(), Box<dyn std::error::Error>> {
    use rexult_data::flex::Flex;
    use rexult_data::palette::Palette;
    for dir in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{dir}"), None) else { return Ok(()) };
        let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX")?)?, 8)?;
        let sum = |k: usize| pal.0.iter().map(|c| u32::from(c[k])).sum::<u32>();
        assert!(sum(0) > 2 * sum(1) && sum(0) > 2 * sum(2), "{dir}: {} {} {}", sum(0), sum(1), sum(2));
    }
    Ok(())
}

/// 衛兵抓人時的三個牢房都要認得出來，快照才找得到牢外的沒收箱。
#[test]
fn arrest_usecode_names_the_jails() {
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let vm = rexult_data::vm::Vm::for_game(&g, None).unwrap();
    let far = vm.teleport_targets(0x625);
    for jail in [(992, 1568), (1063, 2520), (2353, 1850)] {
        assert!(far.contains(&jail), "{far:?}");
    }
}

/// 旅店的服務生：有人用餐時，會把食物端到客人桌上（沒有盤子就先擺一個）。
#[test]
fn waiters_set_plates_and_serve_food_to_diners() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let has = |_: u16, _: u8| true;
        // 找一個時段，同一家店裡有服務生（23）和用餐的客人（26）。
        let probe = |slot: u8| {
            let mut m = WorldMap::load(&g).unwrap();
            m.add_initial_state(&g, &infos).unwrap();
            m.place_npcs(Some(slot));
            let waiters: Vec<usize> = (1..m.npcs.len()).filter(|&i| !m.npcs[i].unused && m.npcs[i].entry_at(Some(slot)).is_some_and(|e| e.kind == 23)).collect();
            let diners: Vec<usize> = (1..m.npcs.len()).filter(|&i| !m.npcs[i].unused && m.npcs[i].entry_at(Some(slot)).is_some_and(|e| e.kind == 26)).collect();
            let pair = waiters.iter().find_map(|&w| diners.iter().find(|&&d| rexult_data::map::dist(m.npcs[w].cur, m.npcs[d].cur) <= 20).map(|&d| (w, d)));
            pair.map(|(w, _)| (slot, w))
        };
        let Some((slot, waiter)) = (0..8u8).find_map(probe) else { continue };
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        m.place_npcs(Some(slot));
        let col = rexult_data::walk::Collision::build(&m, &infos);
        m.settle_heights(&col);
        let closed = m.closed_door_tiles(&infos);
        for i in 1..m.npcs.len() {
            let kind = m.npcs[i].entry_at(Some(slot)).map(|e| e.kind).filter(|k| matches!(k, 23 | 26));
            if let Some(kind) = kind {
                m.npcs[i].set_activity(kind, &has);
            }
        }
        m.assign_seats(&has);
        // 開局桌上已經擺好食物；先清掉客人旁邊的，模擬他們吃完了。
        let seats: Vec<(u16, u16)> = m.npcs.iter().filter(|n| n.action == Some(26)).map(|n| n.cur).collect();
        for list in m.objects.iter_mut() {
            list.retain(|o| !(matches!(o.shape, 377 | 717) && seats.iter().any(|&s| rexult_data::map::dist((o.tx, o.ty), s) <= 3)));
        }
        let at = m.npcs[waiter].cur;
        let mut seed = 11u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 16) % n.max(1)
        };
        let count = |m: &WorldMap, shape: u16| m.objects.iter().flatten().filter(|o| o.shape == shape && o.temporary).count();
        let (mut plates, mut foods) = (0, 0);
        for _ in 0..3000 {
            m.roam_npcs(&col, &closed, at, &mut rand);
            m.advance_npcs(1, &col, &has);
            plates = plates.max(count(&m, 717));
            foods = foods.max(count(&m, 377));
        }
        eprintln!("{}: 時段 {slot} 服務生 {waiter}：盤子 {plates}、食物 {foods}", g.kind.code());
        assert!(foods > 0, "{}", g.kind.code());
    }
}

/// 辦公的人坐在桌前，隔一陣子站起來走去桌邊整理文具，再回來坐下。
#[test]
fn clerks_leave_their_desk_and_sit_back_down() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let has = |_: u16, _: u8| true;
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        m.place_npcs(Some(3));
        let col = rexult_data::walk::Collision::build(&m, &infos);
        m.settle_heights(&col);
        let closed = m.closed_door_tiles(&infos);
        // 每位有辦公日程的人都先排成辦公。
        let clerks: Vec<usize> = (1..m.npcs.len()).filter(|&i| !m.npcs[i].unused && m.npcs[i].schedule.iter().any(|e| e.kind == 30)).collect();
        for &i in &clerks {
            let at = m.npcs[i].schedule.iter().find(|e| e.kind == 30).map(|e| (e.tx, e.ty));
            if let Some(at) = at {
                m.npcs[i].cur = at;
            }
            m.npcs[i].set_activity(30, &has);
        }
        m.settle_heights(&col);
        m.assign_seats(&has);
        let seated: Vec<usize> = clerks.iter().copied().filter(|&i| m.npcs[i].draw.is_some()).collect();
        let Some(&at) = seated.first().map(|&i| &m.npcs[i].cur) else { continue };
        let mut seed = 5u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 16) % n.max(1)
        };
        let (mut stood, mut sat_again) = (false, false);
        let mut up = std::collections::HashSet::new();
        for _ in 0..4000 {
            m.roam_npcs(&col, &closed, at, &mut rand);
            m.advance_npcs(1, &col, &has);
            m.assign_seats(&has);
            for &i in &seated {
                if m.npcs[i].draw.is_none() {
                    stood = true;
                    up.insert(i);
                } else if up.contains(&i) {
                    sat_again = true;
                }
            }
        }
        eprintln!("{}: 辦公的 {} 位（坐著 {}），站起來過：{stood}，坐回去：{sat_again}", g.kind.code(), clerks.len(), seated.len());
        assert!(stood && sat_again, "{}", g.kind.code());
    }
}

/// 錄製重播：同一份腳本在同一份資料上跑兩次，每個檢查點的雜湊都一樣；也和 `tests/golden` 裡存的基準一樣。
/// 改了模擬規則、行為真的不同時會在這裡失敗；確定是有意的改動，就用 `REXULT_BLESS=1 cargo test` 重新取得基準。
#[test]
fn replays_are_deterministic_and_match_the_golden_traces() {
    use rexult_data::replay::{compare, render, run, Script};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut names: Vec<String> = std::fs::read_dir(root.join("replay")).unwrap().filter_map(|e| e.ok()?.path().file_stem()?.to_str().map(String::from)).collect();
    names.sort();
    for (idx, name) in names.into_iter().enumerate() {
        let dir = match name.split('_').next() {
            Some("bg") => "/Library/Application Support/Exult/blackgate",
            _ => "/Library/Application Support/Exult/serpentisle",
        };
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let game = name.as_str();
        let script = Script::parse(&std::fs::read_to_string(root.join(format!("replay/{game}.txt"))).unwrap()).unwrap();
        let first = run(&g, &script).unwrap();
        // 確定性只驗第一份（其餘由基準比對間接保證，省時間）。
        if idx == 0 {
            assert_eq!(first, run(&g, &script).unwrap(), "{game}：同一份腳本跑兩次結果不同（有非確定的來源）");
        }
        assert!(first.windows(2).any(|w| w[0].1 != w[1].1), "{game}：世界完全沒動");
        let golden = root.join(format!("golden/{game}.txt"));
        if std::env::var_os("REXULT_BLESS").is_some() {
            std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
            std::fs::write(&golden, render(&first)).unwrap();
        }
        match std::fs::read_to_string(&golden) {
            Ok(want) => assert_eq!(compare(&first, &want), None, "{game}：和基準不同"),
            Err(_) => panic!("{game}：沒有基準（tests/golden/{game}.txt），用 REXULT_BLESS=1 產生"),
        }
    }
}

#[test]
#[ignore = "量效能用：cargo test --release -p rexult-data --test real_data zz_timing -- --ignored --nocapture"]
fn zz_timing() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use std::time::Instant;
    for (dir, at) in [("/Library/Application Support/Exult/blackgate", (939u16, 1154u16)), ("/Library/Application Support/Exult/serpentisle", (132, 48))] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        m.place_npcs(Some(3));
        let col = rexult_data::walk::Collision::build(&m, &infos);
        m.settle_heights(&col);
        let closed = m.closed_door_tiles(&infos);
        let has = |_: u16, _: u8| true;
        let mut s = 7u64;
        let mut rand = move |n: u32| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % u64::from(n.max(1))) as u32
        };
        let (mut a, mut b, mut c) = (0.0, 0.0, 0.0);
        let mut worst = [0.0f64; 3];
        let n = 2000;
        for _ in 0..n {
            let t = Instant::now();
            m.roam_npcs(&col, &closed, at, &mut rand);
            let x = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            m.advance_npcs(1, &col, &has);
            let y = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            m.assign_furniture(&infos, &has);
            let z = t.elapsed().as_secs_f64() * 1e3;
            (a, b, c) = (a + x, b + y, c + z);
            worst = [worst[0].max(x), worst[1].max(y), worst[2].max(z)];
        }
        let f = n as f64;
        eprintln!("TIMING {}: roam {:.3}ms (最差 {:.2}) advance {:.3}ms (最差 {:.2}) furniture {:.3}ms (最差 {:.2})", g.kind.code(), a / f, worst[0], b / f, worst[1], c / f, worst[2]);
    }
}

/// 重播的 `hurt`、`activity`、`doors` 指令各自真的會改變世界：加上指令的雜湊要和沒有指令的不同，
/// 而且在指令之前的檢查點兩者必須一樣。
#[test]
fn replay_commands_change_the_world() {
    use rexult_data::replay::{run, Script};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let base = "seed 13\nslot 6\navatar 896 1363\nticks 400\nevery 100\n";
    let plain = run(&g, &Script::parse(base).unwrap()).unwrap();
    for cmd in ["hurt 8", "activity 10", "doors open"] {
        let with = run(&g, &Script::parse(&format!("{base}at 150 {cmd}\n")).unwrap()).unwrap();
        assert_eq!(plain[0], with[0], "{cmd}：指令之前不該有差別");
        assert_ne!(plain.last(), with.last(), "{cmd}：沒有改變世界");
    }
}

/// 手上拿東西：真實資料裡有不少人穿著畫得出來的武器；這些武器在人物站著時要真的算得出手上的位置。
#[test]
fn armed_npcs_have_a_drawable_weapon_in_hand() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let ready = rexult_data::monsters::read_ready(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        m.hold_weapons(&ready, None);
        let armed: Vec<_> = m.npcs.iter().skip(1).filter(|n| !n.unused && n.in_hand.is_some()).collect();
        let drawable = armed.iter().filter(|n| n.in_hand.is_some_and(|w| infos.2.held_at(n.shape, 0, w).is_some())).count();
        eprintln!("{}: 手持武器 {} 人，站著時畫得出來 {} 人", g.kind.code(), armed.len(), drawable);
        assert!(armed.len() > 50 && drawable > 20, "{}", g.kind.code());
    }
}

/// 決鬥場有箭靶（735）或劍術假人（860）的地方，決鬥的人會有一部分改去練習：出手、箭靶的影格會變。
#[test]
fn duellists_practise_on_targets() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for (dir, at, slot) in [("/Library/Application Support/Exult/blackgate", (406u16, 2508u16), 4u8), ("/Library/Application Support/Exult/serpentisle", (982, 2690), 3)] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        m.place_npcs(Some(slot));
        let col = rexult_data::walk::Collision::build(&m, &infos);
        m.settle_heights(&col);
        let closed = m.closed_door_tiles(&infos);
        let has = |_: u16, _: u8| true;
        let targets = |m: &WorldMap, shape: u16| m.objects.iter().flatten().filter(|o| o.shape == shape && (o.tx as i32 - at.0 as i32).abs() <= 40 && (o.ty as i32 - at.1 as i32).abs() <= 40).count();
        let (bows, dummies) = (targets(&m, 735), targets(&m, 860));
        let mut s = 21u64;
        let mut rand = move |n: u32| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % u64::from(n.max(1))) as u32
        };
        let (mut shots, mut cuts, mut hit_frames) = (0, 0, std::collections::HashSet::new());
        for _ in 0..4000 {
            m.roam_npcs(&col, &closed, at, &mut rand);
            for sw in std::mem::take(&mut m.practice_swings) {
                if sw.shooting {
                    shots += 1;
                } else {
                    cuts += 1;
                }
            }
            for o in m.objects.iter().flatten().filter(|o| o.shape == 735) {
                hit_frames.insert(o.frame);
            }
            m.advance_npcs(1, &col, &has);
        }
        eprintln!("{}: 箭靶 {bows}、假人 {dummies}；射箭 {shots} 次、揮劍 {cuts} 次；箭靶出現過的影格 {} 種", g.kind.code(), hit_frames.len());
        if bows + dummies > 0 {
            assert!(shots + cuts > 0, "{}：附近有靶子卻沒人練習", g.kind.code());
        }
        if bows > 0 {
            assert!(shots > 0 && hit_frames.len() > 1, "{}：有箭靶卻沒人射", g.kind.code());
        }
    }
}

/// 烘焙與實驗室跑一陣子之後的畫面（目視檢查用）：
/// `REXULT_SHOTS=<資料夾> cargo test -p rexult-data --test real_data zz_workshops -- --ignored --nocapture`
#[test]
#[ignore = "目視檢查用，輸出 PNG"]
fn zz_workshops() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::{
        flex::Flex,
        palette::Palette,
        render::{MapRenderer, View},
    };
    let Some(out) = std::env::var_os("REXULT_SHOTS").map(std::path::PathBuf::from) else { return };
    for (code, dir) in [("bg", "/Library/Application Support/Exult/blackgate"), ("si", "/Library/Application Support/Exult/serpentisle")] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        for (kind, name) in [(18u8, "bake"), (21u8, "lab"), (13, "smith"), (19, "sew"), (6, "farm"), (26, "inn"), (23, "waiter"), (30, "desk")] {
            for slot in 0..8u8 {
                let mut m = WorldMap::load(&g).unwrap();
                m.add_initial_state(&g, &infos).unwrap();
                m.place_npcs(Some(slot));
                // 附近有器具（烤爐或坩堝）的那一位。
                let gear: &[u16] = match kind {
                    18 => &[831, 664],
                    21 => &[995],
                    _ => &[],
                };
                let Some(who) = m.npcs.iter().position(|n| {
                    !n.unused
                        && n.action == Some(kind)
                        && (gear.is_empty()
                            || rexult_data::map::chunks_near(i32::from(n.cur.0), i32::from(n.cur.1), 12)
                                .any(|c| m.objects[c].iter().any(|o| gear.contains(&o.shape) && rexult_data::map::dist((o.tx, o.ty), n.cur) < 12)))
                }) else {
                    continue;
                };
                let at = m.npcs[who].cur;
                let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap(), 0).unwrap();
                let r = MapRenderer::new(&Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap(), infos.clone(), pal);
                m.table_dims = [633, 890, 1003, 1018, 1000, 283, 407, 971, 847, 964, 333].into_iter().map(|s| (s, infos.dims(s, 0))).collect();
                m.potion_frames = r.shape_frames(340).clamp(2, 255) as u8;
                let col = rexult_data::walk::Collision::build(&m, &infos);
                m.settle_heights(&col);
                let closed = m.closed_door_tiles(&infos);
                let mut s = 11u64;
                let mut rand = move |n: u32| {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    (s % u64::from(n.max(1))) as u32
                };
                for tick in 1..=2400 {
                    m.roam_npcs(&col, &closed, at, &mut rand);
                    m.advance_npcs(1, &col, &|s, f| r.has_frame(s, f));
                    m.apply_poses(&|s, f| r.has_frame(s, f));
                    if tick % 600 != 0 {
                        continue;
                    }
                    let made: Vec<_> = m.objects.iter().flatten().filter(|o| o.temporary && matches!(o.shape, 658 | 863 | 377 | 340)).map(|o| (o.shape, o.frame)).collect();
                    let me = m.npcs[who].cur;
                    eprintln!("{code} {name} tick {tick}: 工人在 {me:?}（外形 {} 影格 {}），暫時物件 {made:?}", m.npcs[who].shape, m.npcs[who].frame);
                    if tick == 1200 && kind == 23 {
                        let tz = m.npcs[who].tz;
                        let mut here: Vec<_> = rexult_data::map::chunks_near(i32::from(me.0), i32::from(me.1), 2)
                            .flat_map(|c| m.objects[c].iter())
                            .filter(|o| rexult_data::map::dist((o.tx, o.ty), me) <= 1)
                            .map(|o| (o.shape, o.frame, o.tx, o.ty, o.tz))
                            .collect();
                        here.sort();
                        eprintln!("  服務生 tz={tz} 腳邊：{here:?}");
                    }
                    if tick == 600 {
                        let mut near: Vec<_> = rexult_data::map::chunks_near(i32::from(me.0), i32::from(me.1), 20)
                            .flat_map(|c| m.objects[c].iter())
                            .filter(|o| rexult_data::map::dist((o.tx, o.ty), me) <= 14 && matches!(o.shape, 633 | 890 | 1003 | 1018 | 831 | 664 | 863 | 658 | 377 | 995 | 642 | 971))
                            .map(|o| (o.shape, o.frame, o.tx, o.ty, o.tz, o.temporary))
                            .collect();
                        near.sort();
                        eprintln!("  附近的器具：{near:?}");
                    }
                    let (tx, ty) = (i32::from(me.0) - 16, i32::from(me.1) - 11);
                    let lift = col.ceiling(i32::from(me.0), i32::from(me.1), i32::from(m.npcs[who].tz)).map_or(255, |c| c.clamp(1, 255) as u8);
                    let c = r.render(&m, View { tx, ty, w: 32, h: 22, lift_cutoff: lift, layers: rexult_data::map::ALL_LAYERS });
                    let path = out.join(format!("{code}_{name}_{tick}.png"));
                    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), c.width * 2, c.height * 2);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    let mut big = Vec::new();
                    for y in 0..c.height as usize * 2 {
                        for x in 0..c.width as usize * 2 {
                            let i = ((y / 2) * c.width as usize + x / 2) * 4;
                            big.extend_from_slice(&c.rgba[i..i + 4]);
                        }
                    }
                    enc.write_header().unwrap().write_image_data(&big).unwrap();
                }
                break;
            }
        }
    }
}

/// 長時間模擬（目視／數字檢查用）：跑好幾天，看物件總數與暫時物件有沒有一路長大、有沒有 NPC 卡死不動。
/// `cargo test --release -p rexult-data --test real_data zz_soak -- --ignored --nocapture`
#[test]
#[ignore = "長時間模擬，印出數字"]
fn zz_soak() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for (code, dir, at) in [("bg", "/Library/Application Support/Exult/blackgate", (939u16, 1154u16)), ("si", "/Library/Application Support/Exult/serpentisle", (2374, 1893))] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        m.place_npcs(Some(3));
        let col = rexult_data::walk::Collision::build(&m, &infos);
        m.settle_heights(&col);
        let closed = m.closed_door_tiles(&infos);
        let mut s = 99u64;
        let mut rand = move |n: u32| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % u64::from(n.max(1))) as u32
        };
        if let Some(a) = m.npcs.first_mut() {
            a.cur = at;
        }
        let mut last: Vec<((u16, u16), u32)> = m.npcs.iter().map(|n| (n.cur, 0)).collect();
        let mut stuck_max = vec![0u32; m.npcs.len()];
        for tick in 1..=72_000u32 {
            if tick % 3000 == 0 {
                m.step_npcs(((tick / 3000) % 8) as u8, 0, &col);
            }
            m.roam_npcs(&col, &closed, at, &mut rand);
            m.advance_npcs(1, &col, &|_, _| true);
            m.assign_furniture(&infos, &|_, _| true);
            for (i, n) in m.npcs.iter().enumerate() {
                let Some(l) = last.get_mut(i) else { continue };
                if n.cur == l.0 {
                    l.1 += 1;
                    if n.path_goal.is_some_and(|g| g != n.cur) && !n.path.is_empty() && rexult_data::map::dist(n.cur, at) <= 40 {
                        stuck_max[i] = stuck_max[i].max(l.1);
                    }
                } else {
                    *l = (n.cur, 0);
                }
            }
            if tick % 12_000 == 0 {
                let all: usize = m.objects.iter().map(Vec::len).sum();
                let temp: usize = m.objects.iter().flatten().filter(|o| o.temporary).count();
                eprintln!("{code} tick {tick}: 物件 {all}（暫時 {temp}）");
            }
        }
        let mut worst: Vec<(u32, usize, (u16, u16))> = stuck_max.iter().enumerate().filter(|(_, &v)| v > 600).map(|(i, &v)| (v, i, m.npcs[i].cur)).collect();
        worst.sort_by(|a, b| b.cmp(a));
        for w in worst.iter().take(5) {
            let n = &m.npcs[w.1];
            eprintln!("  #{} 外形 {} 日程 {:?} 位置 {:?} 目標 {:?} 路徑 {} 步 腳本 {}", w.1, n.shape, n.action, n.cur, n.path_goal, n.path.len(), n.scripted);
        }
        eprintln!("{code}: 聖者 40 格內有路要走卻原地超過 600 個 tick 的 NPC {} 位，最久的：{:?}", worst.len(), &worst[..worst.len().min(8)]);
    }
}

/// 讀檔後隊友會不會跑到屋頂上：隊友先回日程位置，再照遊戲裡的跟隨規則走向聖者。
/// `cargo test --release -p rexult-data --test real_data zz_party_roof -- --ignored --nocapture`
#[test]
#[ignore = "診斷：印出隊友高度異常的情形"]
fn zz_party_roof() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for (code, dir) in [("bg", "/Library/Application Support/Exult/blackgate"), ("si", "/Library/Application Support/Exult/serpentisle")] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let col = rexult_data::walk::Collision::build(&m, &infos);
        let mut spots: Vec<(u16, u16)> = Vec::new();
        for slot in 0..8u8 {
            m.place_npcs(Some(slot));
            for n in m.npcs.iter().skip(1).filter(|n| n.num > 0 && !n.unused && n.tz == 0 && col.lift_at(n.cur.0 as i32, n.cur.1 as i32, 0, 3) == Some(0)) {
                spots.push(n.cur);
            }
        }
        spots.sort_unstable();
        spots.dedup();
        let step = (spots.len() / 300).max(1);
        let (mut bad_place, mut bad_walk, mut total) = (0, 0, 0);
        for &at in spots.iter().step_by(step) {
            for slot in [1u8, 3, 5] {
                m.place_npcs(Some(slot));
                let m2 = &mut m;
                let mates: Vec<usize> = (1..4).filter(|&i| m2.npcs.get(i).is_some_and(|n| n.num > 0 && !n.unused)).collect();
                for &i in &mates {
                    m2.npcs[i].follow = true;
                }
                m2.npcs[0].cur = at;
                m2.npcs[0].tz = 0;
                total += 1;
                for &i in &mates {
                    let n = &m2.npcs[i];
                    if col.lift_at(n.cur.0 as i32, n.cur.1 as i32, n.tz as i32, 3) != Some(n.tz as i32) {
                        bad_place += 1;
                        if bad_place <= 6 {
                            eprintln!(
                                "{code}: #{i} num {} 外形 {} 位置 {:?} tz {} lift_at {:?} 日程數 {}",
                                n.num,
                                n.shape,
                                n.cur,
                                n.tz,
                                col.lift_at(n.cur.0 as i32, n.cur.1 as i32, n.tz as i32, 3),
                                n.schedule.len()
                            );
                        }
                    }
                }
                for _ in 0..600 {
                    for &i in &mates {
                        let n = &mut m2.npcs[i];
                        let d = rexult_data::map::dist(n.cur, at);
                        if d > 24 {
                            n.cur = at;
                            n.tz = 0;
                            n.path.clear();
                            n.path_goal = None;
                        } else if d > 7 || n.tz > 2 {
                            let stale = n.path_goal.is_none_or(|g| rexult_data::map::dist(g, at) > 1) || n.path.is_empty();
                            if stale {
                                match col.find_path_to(n.cur, at, n.tz as i32, 0, 20_000) {
                                    Some(mut p) if p.len() > 1 => {
                                        p.reverse();
                                        p.remove(0);
                                        n.path_goal = p.first().copied();
                                        n.path = p;
                                    }
                                    _ => {
                                        n.path.clear();
                                        n.path_goal = None;
                                    }
                                }
                            }
                        } else if d <= 6 {
                            n.path.clear();
                            n.path_goal = None;
                        }
                    }
                    m2.advance_npcs(1, &col, &|_, _| true);
                }
                for &i in &mates {
                    let n = &m2.npcs[i];
                    if n.tz > 2 {
                        bad_walk += 1;
                        if bad_walk <= 12 {
                            eprintln!("{code}: 化身 {at:?} 時段 {slot}：隊友 #{i} 停在 {:?} 高度 {}", n.cur, n.tz);
                        }
                    }
                }
            }
        }
        eprintln!("{code}: 取樣 {total} 組；回日程位置後腳下站不住 {bad_place} 人次；走完 600 tick 高度 > 2 的 {bad_walk} 人次");
    }
}

/// 唯讀地看使用者的存檔：聖者與隊友存在哪、高度多少。
#[test]
#[ignore = "診斷：讀使用者存檔（只讀不寫）"]
fn zz_read_saves() {
    use rexult_data::save::SaveData;
    let home = std::env::var("HOME").unwrap_or_default();
    for name in ["bg", "si", "si.sav.bak-before-orb-fix"] {
        let file = if name.contains('.') { name.to_string() } else { format!("{name}.sav") };
        let Ok(bytes) = std::fs::read(format!("{home}/Library/Application Support/rexult/{file}")) else { continue };
        let Ok(sd) = SaveData::from_bytes(&bytes) else { continue };
        eprintln!("{name}: 聖者 {:?} 時鐘 {}", sd.avatar, sd.clock);
        for p in sd.npc_places.iter().flatten().filter(|p| rexult_data::map::dist((p.pos.0, p.pos.1), (sd.avatar.0, sd.avatar.1)) < 40) {
            eprintln!("  #{} 位置 {:?} 行程 {} held {}", p.num, p.pos, p.kind, p.held);
        }
    }
}

/// 讀檔時隊友腳下站不住（高度跑到屋頂之類）要拉回能站的高度；一般居民不受影響。
#[test]
fn settle_heights_brings_party_members_down() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let at = (939u16, 1154u16);
    let (i, ok) = (1usize, col.lift_at(at.0 as i32, at.1 as i32, 0, 3) == Some(0));
    if !ok {
        return;
    }
    m.npcs[i].cur = at;
    m.npcs[i].tz = 2;
    m.npcs[i].held = true;
    m.npcs[i].schedule_type = 31;
    m.npcs[i].path.clear();
    m.npcs[i].path_goal = None;
    m.settle_heights(&col);
    assert_eq!(col.lift_at(at.0 as i32, at.1 as i32, m.npcs[i].tz as i32, 3), Some(m.npcs[i].tz as i32), "隊友被放回能站的高度");
    assert!(m.npcs[i].tz < 5, "隊友不在屋頂高度：{}", m.npcs[i].tz);
}

/// 照使用者存檔的聖者位置模擬讀檔後隊友怎麼走（只讀存檔）。
#[test]
#[ignore = "診斷：讀使用者存檔（只讀不寫）"]
fn zz_load_party() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::save::SaveData;
    let home = std::env::var("HOME").unwrap_or_default();
    for (name, dir) in [("bg", "/Library/Application Support/Exult/blackgate"), ("si", "/Library/Application Support/Exult/serpentisle")] {
        let Ok(bytes) = std::fs::read(format!("{home}/Library/Application Support/rexult/{name}.sav")) else { continue };
        let Ok(sd) = SaveData::from_bytes(&bytes) else { continue };
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        sd.apply_world(&mut m);
        let slot = ((sd.clock % 1440) / 180) as u8;
        m.place_npcs(Some(slot));
        m.npcs[0].cur = (sd.avatar.0, sd.avatar.1);
        m.npcs[0].tz = sd.avatar.2;
        let mates: Vec<usize> = sd.npc_places.iter().flatten().filter(|p| p.kind == 31 || (name == "si" && p.num <= 2)).map(|p| p.num as usize).collect();
        eprintln!("{name}: 隊友 {mates:?} 聖者 {:?}", sd.avatar);
        for &i in &mates {
            let n = &m.npcs[i];
            eprintln!("  placed #{i}: {:?} tz {} home_z {}", n.cur, n.tz, n.home_z);
        }
        let col = rexult_data::walk::Collision::build(&m, &infos);
        for &i in &mates {
            m.npcs[i].follow = true;
        }
        let (at, az) = ((sd.avatar.0, sd.avatar.1), sd.avatar.2);
        for t in 0..400 {
            for &i in &mates {
                let n = &mut m.npcs[i];
                let d = rexult_data::map::dist(n.cur, at);
                if d > 24 {
                    n.cur = at;
                    n.tz = az;
                    n.path.clear();
                    n.path_goal = None;
                } else if d > 7 || n.tz.abs_diff(az) > 2 {
                    let stale = n.path_goal.is_none_or(|g| rexult_data::map::dist(g, at) > 1) || n.path.is_empty();
                    if stale {
                        match col.find_path_to(n.cur, at, n.tz as i32, az as i32, 20_000) {
                            Some(mut p) if p.len() > 1 => {
                                p.reverse();
                                p.remove(0);
                                n.path_goal = p.first().copied();
                                n.path = p;
                            }
                            _ => {
                                n.path.clear();
                                n.path_goal = None;
                            }
                        }
                    }
                } else if d <= 6 {
                    n.path.clear();
                    n.path_goal = None;
                }
            }
            m.advance_npcs(1, &col, &|_, _| true);
            if t % 100 == 99 {
                for &i in &mates {
                    eprintln!("  t{t} #{i}: {:?} tz {}", m.npcs[i].cur, m.npcs[i].tz);
                }
            }
        }
    }
}

/// 診斷：蛇島存檔的旗標與同伴的日程（只讀）。
#[test]
#[ignore = "診斷：讀使用者存檔（只讀不寫）"]
fn zz_si_flags() {
    use rexult_data::save::SaveData;
    let home = std::env::var("HOME").unwrap_or_default();
    let Ok(bytes) = std::fs::read(format!("{home}/Library/Application Support/rexult/si.sav.roof-bug")) else { return };
    let Ok(sd) = SaveData::from_bytes(&bytes) else { return };
    let set: Vec<usize> = (0..sd.gflags.len()).filter(|&i| sd.gflags[i] != 0).collect();
    eprintln!("旗標 {} 個：{:x?}", set.len(), set.iter().filter(|&&f| (0x30..0xc0).contains(&f) || (0x1c0..0x1e0).contains(&f)).collect::<Vec<_>>());
    for n in 1..4 {
        eprintln!("NPC {n}: 旗標 {:#x}", sd.npc_flags.get(n).copied().unwrap_or(0));
    }
    for (n, sch) in sd.npc_schedules.iter().flatten().filter(|(n, _)| *n < 4) {
        eprintln!("日程 #{n}: {sch:?}");
    }
    eprintln!("蛋 2110 hatched = {:?}，共 {} 顆", sd.eggs_hatched.get(2110), sd.eggs_hatched.len());
    eprintln!("存檔時的音樂：{:?}", sd.world.as_ref().and_then(|w| w.music));
    eprintln!("party? 日程表總共改過 {} 人", sd.npc_schedules.as_ref().map_or(0, Vec::len));
}

/// 診斷：蛇島試煉終點附近的蛋。
#[test]
#[ignore = "診斷"]
fn zz_trial_eggs() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    for (i, e) in m.eggs.iter().enumerate().filter(|(_, e)| (e.tx as i32 - 809).abs() <= 12 && (e.ty as i32 - 2233).abs() <= 12) {
        eprintln!("蛋 {i}: ({},{},{}) 種類 {} 條件 {} 距離 {} 範圍 {:?} 一次 {} 資料 {} {} {}", e.tx, e.ty, e.tz, e.kind, e.criteria, e.distance, e.area, e.once, e.data1, e.data2, e.data3);
    }
}

/// 診斷：蛇島試煉終點蛋的函式在新遊戲狀態下做什麼。
#[test]
#[ignore = "診斷"]
fn zz_trial_egg_run() {
    use rexult_data::vm::{Stop, Vm, WorldObj};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.step_limit = 200_000;
    vm.set_flag(0x18, true);
    let obj = WorldObj { shape: 275, frame: 7, quality: 2, pos: (809, 2233, 0), removed: false, created: false, placed: false, temporary: false };
    vm.load_objects(vec![obj]);
    vm.start(2018, Vm::obj_ref(0), 3, &[]).unwrap();
    for _ in 0..200 {
        match vm.run() {
            Stop::Click => {}
            Stop::Number(ask) => vm.provide_number(ask.default),
            Stop::Choice => vm.choose(0).unwrap_or(()),
            s => {
                eprintln!("結束：{s:?} 中止原因 {:?}", vm.last_abort);
                break;
            }
        }
        for e in vm.drain_events() {
            eprintln!("事件 {e:?}");
        }
    }
    for e in vm.drain_events() {
        eprintln!("事件 {e:?}");
    }
    eprintln!("旗標 0x4a = {}", vm.flag(0x4a));
}
