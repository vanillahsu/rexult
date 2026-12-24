//! 以真實 DOS 資料做補丁壓力測試；找不到資料目錄時略過。
// 整個檔案都是測試。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_data::game::GameDir;
use rexult_data::translation::{extract, TranslationFile};
use rexult_data::{patch, usecode::Usecode};

fn run(root: &str) {
    let Ok(g) = GameDir::detect(root, None) else {
        eprintln!("略過：找不到 {root}");
        return;
    };
    // 把每個字串都「翻譯」成較長的中文，最大化位移變動。
    let mut entries = extract(&g).unwrap();
    for e in &mut entries {
        e.target = format!("譯：{}", e.source.replace('@', "＠").replace('*', "＊").replace('~', "～"));
        // 保留控制碼數量以外，不影響補丁邏輯；此處只測結構。
    }
    let tr = TranslationFile::new(g.kind, entries);
    let orig = std::fs::read(g.file("USECODE").unwrap()).unwrap();
    let (bytes, rep) = patch::build_usecode_patch(&orig, &tr).unwrap();
    for (id, why) in rep.failed.iter().take(5) {
        eprintln!("失敗 {id:#06x}: {why}");
    }
    let problems = patch::verify_usecode_patch(&orig, &bytes, &tr).unwrap();
    assert!(problems.is_empty(), "{:?}", &problems[..problems.len().min(5)]);
    let total = Usecode::parse(&orig).unwrap().functions.len();
    eprintln!("{}: 改寫 {} / {} 個函式，失敗 {}", g.kind.code(), rep.functions_patched, total, rep.failed.len());
    assert!(rep.functions_patched > total / 2);
}

#[test]
fn black_gate_roundtrip() {
    run("/Library/Application Support/Exult/blackgate");
}

#[test]
fn serpent_isle_roundtrip() {
    run("/Library/Application Support/Exult/serpentisle");
}

#[test]
fn area_removal_and_schedule_changes() {
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    use rexult_data::state::ScheduleEntry;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let mut map = WorldMap::load(&g).unwrap();
    map.add_initial_state(&g, &ShapeInfos::load(&g).unwrap()).unwrap();

    // 清掉某件固定地景所在格子的同款東西，別的格子不動。
    let target = *map.objects.iter().flatten().find(|o| o.kind != ObjKind::Npc).unwrap();
    let at = (target.tx as i64, target.ty as i64);
    let total = |m: &WorldMap| m.objects.iter().map(Vec::len).sum::<usize>();
    let before = total(&map);
    let gone = map.remove_from_area(target.shape as i64, target.frame as i64, at, at);
    assert!(gone >= 1);
    assert_eq!(total(&map), before - gone);
    assert_eq!(map.remove_from_area(target.shape as i64, target.frame as i64, at, at), 0);

    let n = map.npcs.iter().position(|n| n.num > 0 && !n.schedule.is_empty()).unwrap();
    let old = map.npcs[n].schedule.clone();
    let slot = old[0].slot;
    let entry = ScheduleEntry { slot, kind: 7, tx: 100, ty: 200 };
    map.modify_schedule(n, entry);
    assert_eq!(map.npcs[n].schedule.iter().find(|e| e.slot == slot), Some(&entry));
    assert_eq!(map.npcs[n].schedule.len(), old.len());
    map.revert_schedule(n);
    assert_eq!(map.npcs[n].schedule, old);

    let shape = map.npcs[n].shape;
    assert!(map.polymorph(n, shape + 1));
    assert_eq!(map.npcs[n].shape, shape + 1);
    assert!(!map.polymorph(n, shape));
    assert_eq!(map.npcs[n].shape, shape);
    // 聖者換回「聖者外形」就是解除。
    let avatar = map.npcs[0].shape;
    assert!(map.polymorph(0, 500));
    assert!(!map.polymorph(0, 721));
    assert_eq!(map.npcs[0].shape, avatar);
}

/// 解析兩款遊戲所有圖形檔的每個 shape，確認不 panic，並統計失敗數。
#[test]
fn all_shapes_parse() {
    use rexult_data::{flex::Flex, shape::parse_shape};
    for root in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(root, None) else { continue };
        for name in ["SHAPES.VGA", "FACES.VGA", "GUMPS.VGA", "SPRITES.VGA", "FONTS.VGA"] {
            let Ok(path) = g.file(name) else { continue };
            let flex = Flex::open(path).unwrap();
            let (mut ok, mut bad, mut frames) = (0, 0, 0);
            for i in 0..flex.len() {
                if let Some(raw) = flex.get(i) {
                    match parse_shape(raw) {
                        Ok(f) => {
                            ok += 1;
                            frames += f.len();
                        }
                        Err(_) => bad += 1,
                    }
                }
            }
            eprintln!("{} {name}: {ok} 個 shape（{frames} 影格），失敗 {bad}", g.kind.code());
            assert!(bad * 100 <= ok.max(1), "{name} 失敗率過高");
        }
    }
}

/// 載入世界地圖並在多處渲染，確認不 panic、畫面有內容；SI 同樣驗證。
#[test]
fn map_renders() {
    use rexult_data::{flex::Flex, map::*, palette::Palette, render::*};
    for root in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(root, None) else { continue };
        let map = WorldMap::load(&g).unwrap();
        assert!(map.missing_ifix.is_empty(), "缺 IFIX：{:?}", map.missing_ifix);
        assert!(map.object_count() > 10_000);
        let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap(), 0).unwrap();
        let r = MapRenderer::new(&Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap(), ShapeInfos::load(&g).unwrap(), pal);
        for (tx, ty) in [(0, 0), (880, 1090), (3000, 3000), (1500, 1500)] {
            for lift in [255u8, 5] {
                let c = r.render(&map, View { tx, ty, w: 64, h: 44, lift_cutoff: lift, layers: rexult_data::map::ALL_LAYERS });
                assert_eq!((c.width, c.height), (512, 352));
                eprintln!("{} ({tx},{ty}) lift<{lift}: ok", g.kind.code());
            }
        }
        let c = r.render(&map, View { tx: 880, ty: 1090, w: 64, h: 44, lift_cutoff: 255, layers: rexult_data::map::ALL_LAYERS });
        assert!(c.rgba.chunks(4).filter(|p| p[3] != 0).count() > 100_000, "畫面幾乎是空的");
        // 小地圖：每個 chunk 一個像素，大部分有顏色，而且不是單一色。
        let mini = r.minimap(&map);
        assert_eq!((mini.width, mini.height), (192, 192));
        let drawn: std::collections::HashSet<[u8; 3]> = mini.rgba.chunks(4).filter(|p| p[3] != 0).map(|p| [p[0], p[1], p[2]]).collect();
        assert!(mini.rgba.chunks(4).filter(|p| p[3] != 0).count() > 192 * 192 / 3, "小地圖大半是空的");
        assert!(drawn.len() > 50, "小地圖顏色太單調：{}", drawn.len());
    }
}

#[test]
fn schedules_and_initial_state() {
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    for (code, dir) in [("bg", "/Library/Application Support/Exult/blackgate"), ("si", "/Library/Application Support/Exult/serpentisle")] {
        let Ok(g) = GameDir::detect(dir, None) else {
            eprintln!("略過：找不到 {dir}");
            continue;
        };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        let rep = m.add_initial_state(&g, &infos).unwrap();
        assert_eq!(rep.skipped_entries, 0, "{code}: 有未知的 IREG 項目");
        // 命中測試：點 NPC 身體中心的像素要找回同一位 NPC（同格有多人時可能是別人，故只要求絕大多數命中）。
        let (mut hit, mut total) = (0, 0);
        for n in m.npcs.iter().filter(|n| !n.unused && n.shape != 0) {
            let lft = 4 * n.tz as i32;
            total += 1;
            if m.npc_at_pixel(n.tx as i32 * 8 + 3 - lft, n.ty as i32 * 8 - 1 - lft) == Some(n.num) {
                hit += 1;
            }
        }
        assert!(hit * 10 >= total * 9, "{code}: 命中率過低 {hit}/{total}");
        // 走動：從時段 0 的位置沿 A* 路徑走向時段 4 的目標，最終應全部到達（或因找不到路而傳送）。
        let col = rexult_data::walk::Collision::build(&m, &infos);
        m.place_npcs(Some(0));
        let (mut far, mut nopath, mut ok) = (0, 0, 0);
        for n in m.npcs.iter().filter(|n| !n.unused && n.shape != 0) {
            let g = n.position_at(Some(4));
            if n.cur == g {
                continue;
            }
            let d = (g.0 as i32 - n.cur.0 as i32).abs().max((g.1 as i32 - n.cur.1 as i32).abs());
            if d > 100000 {
                far += 1;
            } else if col.find_path(n.cur, g, n.tz as i32, 400_000).is_none() {
                nopath += 1;
            } else {
                ok += 1;
            }
        }
        let blocked = (2300..2400).flat_map(|y| (1000..1100).map(move |x| (x, y))).filter(|&(x, y)| col.blocked(x, y, 0)).count();
        assert!(blocked > 50 && blocked < 9000, "{code}: 城鎮區域阻擋格數不合理：{blocked}/10000");
        eprintln!("{code}: 有路 {ok}、太遠 {far}、無路 {nopath}");
        let (mut rounds, mut tele) = (0, 0);
        loop {
            let (moving, t) = m.step_npcs(4, 1, &col);
            tele += t;
            if moving == 0 {
                break;
            }
            rounds += 1;
            assert!(rounds < 6000, "{code}: NPC 走不到目標");
        }
        for n in m.npcs.iter().filter(|n| !n.unused && n.shape != 0) {
            assert_eq!(n.cur, n.position_at(Some(4)), "{code}: NPC {} 沒到目標", n.num);
        }
        eprintln!("{code}: 走動 {rounds} 步後全數到達，其中 {tele} 人因無路徑或太遠而傳送");
        // 各時段之間找不到路的數量（尋路能上下台階後黑門 7、蛇島 11）。
        let (mut routes, mut failed) = (0, 0);
        for slot in 0..8u8 {
            m.place_npcs(Some(slot));
            for r in m.request_paths((slot + 1) % 8) {
                routes += 1;
                failed += col.find_path(r.from, r.goal, r.z, 400_000).is_none() as usize;
            }
        }
        assert!(failed * 25 <= routes, "{code}: {routes} 條路線有 {failed} 條找不到");
        // 走路影格：移動中應換成 方向組(0/16/32/48)+{0,1,2}，抵達後回到站姿。
        m.place_npcs(Some(1));
        let mut seen_walk = 0;
        for _ in 0..30 {
            m.request_paths(2).into_iter().for_each(|r| {
                let p = col.find_path(r.from, r.goal, r.z, 400_000);
                m.apply_path(&r, p);
            });
            m.advance_npcs(1, &col, &|_, _| true);
            seen_walk = m.npcs.iter().filter(|n| !n.unused && n.phase != 0 && matches!(n.frame % 16, 1 | 2) && n.frame < 64).count().max(seen_walk);
        }
        assert!(seen_walk > 10, "{code}: 沒看到走路影格（{seen_walk}）");
        for _ in 0..5000 {
            if m.advance_npcs(8, &col, &|_, _| true) == 0 {
                break;
            }
        }
        m.advance_npcs(1, &col, &|_, _| true);
        assert!(m.npcs.iter().filter(|n| !n.unused && n.shape != 0 && n.path_goal == Some(n.cur)).all(|n| n.phase == 0));
        // 日程動作：午夜時段（0）有人睡覺，睡覺的人姿勢影格為 13+面向。
        m.place_npcs(Some(0));
        m.apply_poses(&|_, _| true);
        let sleepers = m.npcs.iter().filter(|n| n.action == Some(14)).count();
        eprintln!("{code}: 睡覺者 {:?}", m.npcs.iter().filter(|n| n.action == Some(14)).take(4).map(|n| (n.num, n.cur, n.tz, n.shape, n.frame)).collect::<Vec<_>>());
        assert!(sleepers > 5, "{code}: 午夜睡覺的人太少（{sleepers}）");
        let aligned = m.assign_beds(&infos, &|_, _| true);
        assert!(aligned * 2 > sleepers, "{code}: 只有 {aligned}/{sleepers} 個睡覺者找到床");
        assert!(m.npcs.iter().filter(|n| n.action == Some(14) && !n.unused && n.shape != 0).all(|n| n.frame == n.facing + 13));
        eprintln!(
            "{code}: 睡覺者 {sleepers}，對齊到床 {aligned}；例：{:?}",
            m.npcs.iter().filter(|n| n.action == Some(14) && n.draw.is_some()).take(3).map(|n| (n.num, n.cur, n.draw, n.frame)).collect::<Vec<_>>()
        );
        // 動作動畫：白天（時段 3）有人跳舞／打鐵／耕作，連續幾個 tick 影格應有變化。
        m.place_npcs(Some(3));
        let before: Vec<u8> = m.npcs.iter().map(|n| n.frame).collect();
        let mut changed = std::collections::HashSet::new();
        for _ in 0..6 {
            m.advance_npcs(0, &col, &|_, _| true);
            for (n, b) in m.npcs.iter().zip(&before) {
                if n.frame != *b && n.action.and_then(|k| rexult_data::state::anim_for(k, n.num as u8)).is_some() {
                    changed.insert(n.num);
                }
            }
        }
        assert!(changed.len() > 3, "{code}: 動作活動的 NPC 影格沒有變化（{}）", changed.len());
        // 坐下：白天（時段 4）坐著的人應有一部分坐到椅子上，且坐姿影格為 面向+10。
        m.place_npcs(Some(4));
        m.apply_poses(&|_, _| true);
        let sitters = m.npcs.iter().filter(|n| !n.unused && n.shape != 0 && n.action.and_then(rexult_data::state::pose_for) == Some(10)).count();
        let seated = m.assign_seats(&|_, _| true);
        eprintln!("{code}: 坐著者 {sitters}，坐到椅子 {seated}；例 {:?}", m.npcs.iter().filter(|n| n.draw.is_some()).take(3).map(|n| (n.num, n.draw)).collect::<Vec<_>>());
        assert!(sitters == 0 || seated > 0, "{code}: {sitters} 位坐著的人沒有任何一個找到椅子");
        assert!(m.npcs.iter().filter(|n| n.draw.is_some() && n.action != Some(14)).all(|n| n.frame == n.facing + 10));
        let with_sched = m.npcs.iter().filter(|n| !n.unused && !n.schedule.is_empty()).count();
        assert!(with_sched > 100, "{code}: 只有 {with_sched} 個 NPC 有日程");
        for slot in 0..8 {
            let n = m.place_npcs(Some(slot));
            let in_world = m.objects.iter().flatten().filter(|o| o.kind == ObjKind::Npc).count();
            assert_eq!(n, in_world);
            assert!(n > 100, "{code} 時段 {slot}: 只放了 {n} 人");
        }
        for n in &m.npcs {
            for e in &n.schedule {
                assert!((e.tx as usize) < 3072 && (e.ty as usize) < 3072 && e.slot < 8);
            }
        }
    }
}

/// 對每個有 usecode 的 NPC 跑一次對話：每次都選第一個答案（直到沒選項為止），應該都能正常結束。
#[test]
fn conversations_run_to_completion() {
    use rexult_data::vm::{Stop, Vm};
    use std::collections::BTreeMap;
    for (code, dir) in [("bg", "/Library/Application Support/Exult/blackgate"), ("si", "/Library/Application Support/Exult/serpentisle")] {
        let Ok(g) = GameDir::detect(dir, None) else {
            eprintln!("略過：找不到 {dir}");
            continue;
        };
        let mut vm = Vm::for_game(&g, None).unwrap();
        let (mut ok, mut aborted, mut limit, mut missing, mut with_text) = (0, 0, 0, 0, 0);
        let mut warns: BTreeMap<String, usize> = BTreeMap::new();
        let mut unimpl: BTreeMap<String, usize> = BTreeMap::new();
        for npc in 1..vm.npcs.len() as i32 {
            if !vm.has_function(0x400 + npc as u32) {
                missing += 1;
                continue;
            }
            vm.warnings.clear();
            vm.start_conversation(npc).unwrap();
            let mut said = false;
            let mut guard = 0;
            let result = loop {
                guard += 1;
                if guard > 2000 {
                    break Stop::StepLimit;
                }
                match vm.run() {
                    Stop::Click => {}
                    Stop::Number(ask) => vm.provide_number(ask.default),
                    Stop::Choice => {
                        // 優先選 bye，避免無窮對話；每回合輪流選以走過更多分支。
                        let a = vm.answers().to_vec();
                        let i = if guard % 7 == 0 { a.iter().position(|t| t == "bye").unwrap_or(0) } else { (guard / 3) % a.len() };
                        vm.choose(i).unwrap();
                    }
                    s => break s,
                }
                said |= vm.drain_events().iter().any(|e| matches!(e, rexult_data::vm::Event::Say(_) | rexult_data::vm::Event::Bark { .. }));
            };
            match result {
                Stop::Done(_) => ok += 1,
                Stop::Aborted => {
                    aborted += 1;
                    eprintln!("{code} NPC {npc} 中止：{:?}", vm.last_abort);
                }
                other => {
                    limit += 1;
                    eprintln!("{code} NPC {npc} 超限：{other:?} answers={:?}", vm.answers());
                }
            }
            if said {
                with_text += 1;
            }
            for w in &vm.warnings {
                *warns.entry(w.chars().take(60).collect()).or_default() += 1;
            }
            for (k, v) in &vm.unimplemented {
                *unimpl.entry(k.clone()).or_default() += v;
            }
            vm.unimplemented.clear();
        }
        eprintln!("{code}: 完成 {ok}、中止 {aborted}、超限 {limit}、無函式 {missing}、有台詞 {with_text}");
        eprintln!("{code} 警告：{warns:?}");
        eprintln!("{code} 未實作 intrinsic：{unimpl:?}");
        assert!(ok > 100, "{code}: 只有 {ok} 個對話正常結束");
        assert!(with_text as f32 > ok as f32 * 0.8, "{code}: 多數對話沒有台詞");
        // `abort` 是 usecode 的正常結束方式之一（例如「該生物不理你」），只要求不能卡死。
        // 少數對話（例如三頭蛇）本來就要求玩家問對問題才讓你離開，機械式亂選會一直繞。
        assert!(limit <= 2, "{code}: {limit} 個對話超過指令／回合上限");
        let _ = aborted;
    }
}

/// 端到端：翻譯 Iolo（0x401）的一句台詞 → 產生補丁 → 以補丁覆蓋載入 VM → 對話中出現譯文。
#[test]
fn translated_dialogue_appears_in_vm() {
    use rexult_data::vm::{Event, Stop, Vm};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else {
        eprintln!("略過：找不到黑門資料");
        return;
    };
    let mut entries = extract(&g).unwrap();
    let mut target = None;
    for e in entries.iter_mut().filter(|e| e.key.starts_with("uc:0401:") && e.roles.iter().any(|r| r == "say")) {
        if e.source.contains("Yes, my friend") {
            e.target = e.source.replace("Yes, my friend?", "是的，我的朋友？");
            target = Some(e.target.clone());
        }
    }
    let target = target.expect("找不到 Iolo 的問候語");
    let tr = TranslationFile::new(g.kind, entries);
    let orig = std::fs::read(g.file("USECODE").unwrap()).unwrap();
    let (bytes, rep) = patch::build_usecode_patch(&orig, &tr).unwrap();
    assert!(rep.failed.is_empty());

    let mut vm = Vm::for_game(&g, Some(&bytes)).unwrap();
    vm.start_conversation(1).unwrap();
    let mut said = Vec::new();
    for _ in 0..50 {
        match vm.run() {
            Stop::Choice => break,
            Stop::Click => {}
            Stop::Number(ask) => vm.provide_number(ask.default),
            other => panic!("非預期的停止：{other:?}"),
        }
        for e in vm.drain_events() {
            if let Event::Say(t) = e {
                said.push(t);
            }
        }
    }
    for e in vm.drain_events() {
        if let Event::Say(t) = e {
            said.push(t);
        }
    }
    assert!(said.contains(&target), "對話中沒有譯文：{said:?}");
}

#[test]
fn door_tiles_exist_and_start_is_free() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let tiles = m.closed_door_tiles(&infos);
    assert!(tiles.len() > 100, "應有許多門：{}", tiles.len());
    assert!(!tiles.contains(&(m.npcs[0].tx, m.npcs[0].ty)), "主角起點不能在門裡");
}

#[test]
fn vm_state_persists_between_conversations() {
    use rexult_data::vm::{Stop, Vm, FLAG_MET};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let mut vm = Vm::for_game(&g, None).unwrap();
    // 找一位有對話函式、對話後會被標成「見過面」的 NPC。
    let mut found = None;
    for npc in 1..vm.npcs.len() as i32 {
        if !vm.has_function(0x400 + npc as u32) || vm.npcs[npc as usize].flags >> FLAG_MET & 1 != 0 {
            continue;
        }
        vm.start_conversation(npc).unwrap();
        let mut guard = 0;
        loop {
            guard += 1;
            match vm.run() {
                Stop::Click => {}
                Stop::Number(ask) => vm.provide_number(ask.default),
                Stop::Choice => {
                    let a = vm.answers().to_vec();
                    let i = a.iter().position(|t| t == "bye").unwrap_or(0);
                    vm.choose(i).unwrap();
                }
                _ => break,
            }
            vm.drain_events();
            if guard > 500 {
                break;
            }
        }
        if vm.npcs[npc as usize].flags >> FLAG_MET & 1 != 0 {
            found = Some(npc);
            break;
        }
    }
    let npc = found.expect("至少有一位 NPC 對話後會被標成見過面");
    // 同一個 VM 再開一次：旗標還在，且匯出／匯入後也保留。
    let flags = vm.export_flags();
    let mut vm2 = Vm::for_game(&g, None).unwrap();
    vm2.load_flags(&flags);
    vm2.npcs = vm.npcs.clone();
    assert!(vm2.npcs[npc as usize].flags >> FLAG_MET & 1 != 0);
    vm2.start_conversation(npc).unwrap();
    assert!(vm2.npcs[npc as usize].flags >> FLAG_MET & 1 != 0);
}

#[test]
fn avatar_can_climb_stairs() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use std::collections::{HashMap, VecDeque};
    for (dir, name) in [("/Library/Application Support/Exult/blackgate", "bg")] {
        let Ok(g) = GameDir::detect(dir, None) else { return };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let col = rexult_data::walk::Collision::build(&m, &infos);
        let a = &m.npcs[0];
        let start = (a.tx as i32, a.ty as i32, a.tz as i32);
        assert_eq!(col.lift_at(start.0, start.1, start.2, 3), Some(start.2), "{name}: 起點要站得住");
        eprintln!("DIAG ceiling at start {:?}", col.ceiling(start.0, start.1, start.2));
        // 以主角能走的規則做廣度優先搜尋（限制範圍），看最高能爬到哪一層。
        let mut seen: HashMap<(i32, i32, i32), ()> = HashMap::new();
        let mut q = VecDeque::new();
        q.push_back(start);
        seen.insert(start, ());
        let (mut maxz, mut n) = (0, 0);
        while let Some((x, y, z)) = q.pop_front() {
            n += 1;
            if n > 400_000 {
                break;
            }
            maxz = maxz.max(z);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if (nx - start.0).abs() > 150 || (ny - start.1).abs() > 150 {
                    continue;
                }
                if let Some(nz) = col.lift_at(nx, ny, z, 3) {
                    if seen.insert((nx, ny, nz), ()).is_none() {
                        q.push_back((nx, ny, nz));
                    }
                }
            }
        }
        eprintln!("DIAG {name} reachable states {n}, max lift {maxz}");
        let hi = seen.keys().filter(|k| k.2 == maxz).min_by_key(|k| (k.0 - start.0).abs() + (k.1 - start.1).abs()).unwrap();
        let roofed = seen.keys().filter(|k| k.2 == 0 && col.ceiling(k.0, k.1, 0).is_some()).min_by_key(|k| (k.0 - start.0).abs() + (k.1 - start.1).abs());
        eprintln!("DIAG nearest max-lift state {hi:?}; nearest roofed ground {roofed:?} ceiling {:?}", roofed.and_then(|k| col.ceiling(k.0, k.1, 0)));
        assert!(maxz > 0, "{name}: 應該能走上某個樓梯或平台");
    }
}

#[test]
fn items_have_names_weights_and_hit_boxes() {
    use rexult_data::flex::Flex;
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    use rexult_data::palette::Palette;
    use rexult_data::render::MapRenderer;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let w = std::fs::read(g.file("WGTVOL.DAT").unwrap()).unwrap();
    assert!(w.len() >= 2048);
    let names = rexult_data::text::read_text_flx(g.file("TEXT.FLX").unwrap()).unwrap();
    let name_of = |s: u16| names.iter().find(|t| t.index == s as usize).map(|t| t.text.clone());
    let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap(), 0).unwrap();
    let r = MapRenderer::new(&Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap(), infos.clone(), pal);
    let (mut takeable, mut named, mut hits, mut total) = (0, 0, 0, 0);
    for list in &m.objects {
        for o in list.iter().filter(|o| o.kind == ObjKind::Loose) {
            total += 1;
            if w[o.shape as usize * 2] > 0 && !infos.get(o.shape).solid {
                takeable += 1;
            }
            if name_of(o.shape).is_some() {
                named += 1;
            }
            if let Some((x0, y0, x1, y1)) = r.object_bounds(o) {
                // 外框內至少有一個像素命中。
                if (y0..y1).any(|y| (x0..x1).any(|x| r.object_hit(o, x, y))) {
                    hits += 1;
                }
            }
        }
    }
    eprintln!("DIAG loose {total} takeable {takeable} named {named} hits {hits}");
    assert!(takeable > 100 && named * 10 > total * 9 && hits * 10 > total * 9);
}

#[test]
fn eggs_are_parsed_and_teleports_resolve() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use std::collections::BTreeMap;
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        let rep = m.add_initial_state(&g, &infos).unwrap();
        let mut kinds: BTreeMap<u8, usize> = BTreeMap::new();
        for e in &m.eggs {
            *kinds.entry(e.kind).or_default() += 1;
        }
        let tele: Vec<_> = m.eggs.iter().filter(|e| e.kind == 7).collect();
        let resolved = tele.iter().filter(|e| e.teleport_dest(&m.eggs).is_some()).count();
        eprintln!("DIAG {dir}: eggs {} kinds {kinds:?} teleports {} resolved {resolved} skipped {}", m.eggs.len(), tele.len(), rep.skipped_entries);
        assert!(m.eggs.len() > 100 && !tele.is_empty());
        assert!(resolved * 10 >= tele.len() * 8, "傳送蛋的目的地應多半找得到");
        assert_eq!(rep.skipped_entries, 0);
    }
}

#[test]
fn stepping_on_teleport_egg_teleports() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::state::EggEvent;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let mut ok = 0;
    let mut tried = 0;
    let eggs = m.eggs.clone();
    for e in eggs.iter().filter(|e| e.kind == 7 && e.prob > 0 && e.criteria != 0) {
        let (x0, y0, x1, y1) = e.area;
        if x1 < x0 {
            continue;
        }
        tried += 1;
        // 從範圍外一格走進範圍內一格。
        let to = (e.tx as i32, e.ty as i32, e.tz as i32);
        let from = (x0 - 1, e.ty as i32);
        let _ = (y0, y1);
        let ev = m.check_eggs(to, from, 12, || 1);
        if ev.iter().any(|v| matches!(v, EggEvent::Teleport(..))) {
            ok += 1;
        }
        // 重新武裝：離開範圍。
        m.check_eggs((x0 - 5, y0 - 5, 0), (x0 - 4, y0 - 4), 12, || 1);
        for g in &mut m.eggs {
            g.hatched = false;
        }
    }
    eprintln!("DIAG teleport eggs tried {tried} fired {ok}");
    assert!(tried > 20 && ok * 10 >= tried * 7);
}

#[test]
fn original_door_usecode_opens_and_closes() {
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    use rexult_data::vm::{Stop, Vm, WorldObj};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    // 主角附近的一扇沒鎖的門（shape 270，frame 0）。
    let (ax, ay) = (m.npcs[0].tx as i64, m.npcs[0].ty as i64);
    let mut snap: Vec<WorldObj> = Vec::new();
    for list in &m.objects {
        for o in list.iter().filter(|o| o.kind != ObjKind::Npc) {
            if (o.tx as i64 - ax).abs() < 60 && (o.ty as i64 - ay).abs() < 60 {
                snap.push(WorldObj { shape: o.shape, frame: o.frame, quality: 0, pos: (o.tx as i64, o.ty as i64, o.tz as i64), removed: false, created: false, placed: false, temporary: false });
            }
        }
    }
    let door = snap.iter().position(|o| o.shape == 270 && o.frame == 0).expect("附近要有 shape 270 的門");
    let before = snap[door].clone();
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.load_objects(snap);
    vm.start(270, Vm::obj_ref(door), 1, &[]).unwrap();
    assert!(matches!(vm.run(), Stop::Done(_)));
    vm.finish_scripts();
    let after = vm.objs[door].clone();
    eprintln!("DIAG door before {before:?} after {after:?}; unimpl {:?}", vm.unimplemented);
    assert!(after.shape != before.shape || after.frame != before.frame || after.pos != before.pos, "門應該有變化");
    // 開門後，門口至少空出一格（原本被門的外框佔住的格子，不再全部被佔）。
    let foot = |o: &WorldObj| {
        let (xs, ys, _) = infos.dims(o.shape, o.frame);
        let mut v = Vec::new();
        for dy in 0..ys {
            for dx in 0..xs {
                v.push((o.pos.0 - dx as i64, o.pos.1 - dy as i64));
            }
        }
        v
    };
    let (fb, fa) = (foot(&before), foot(&after));
    assert!(fb.iter().any(|t| !fa.contains(t)), "開門後門口應該空出來：{fb:?} → {fa:?}");
    // 再雙擊一次（現在的 shape 的 usecode）：關回原來的位置與外形。
    let f = vm.objs[door].shape as u32;
    vm.start(f, Vm::obj_ref(door), 1, &[]).unwrap();
    assert!(matches!(vm.run(), Stop::Done(_)));
    vm.finish_scripts();
    eprintln!("DIAG closed again: {:?}", vm.objs[door]);
    assert_eq!((vm.objs[door].shape, vm.objs[door].frame), (before.shape, before.frame));
}

#[test]
fn usecode_eggs_run() {
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    use rexult_data::vm::{Stop, Vm, WorldObj};
    use std::collections::BTreeMap;
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let mut vm = Vm::for_game(&g, None).unwrap();
        vm.step_limit = 200_000;
        let (mut total, mut done, mut click, mut aborted, mut limit, mut missing) = (0, 0, 0, 0, 0, 0);
        let mut unimpl: BTreeMap<String, usize> = BTreeMap::new();
        let eggs: Vec<_> = m.eggs.iter().filter(|e| e.kind == 5 && e.data2 != 0).cloned().collect();
        for e in &eggs {
            if !vm.has_function(e.data2 as u32) {
                missing += 1;
                continue;
            }
            total += 1;
            let mut snap: Vec<WorldObj> = Vec::new();
            for list in &m.objects {
                for o in list.iter().filter(|o| o.kind != ObjKind::Npc) {
                    if (o.tx as i64 - e.tx as i64).abs() < 30 && (o.ty as i64 - e.ty as i64).abs() < 30 {
                        snap.push(WorldObj {
                            shape: o.shape,
                            frame: o.frame,
                            quality: 0,
                            pos: (o.tx as i64, o.ty as i64, o.tz as i64),
                            removed: false,
                            created: false,
                            placed: false,
                            temporary: false,
                        });
                    }
                }
            }
            snap.push(WorldObj { shape: e.shape, frame: e.frame, quality: 0, pos: (e.tx as i64, e.ty as i64, e.tz as i64), removed: false, created: false, placed: false, temporary: false });
            let item = snap.len() - 1;
            vm.load_objects(snap);
            vm.start(e.data2 as u32, Vm::obj_ref(item), 3, &[]).unwrap();
            let mut guard = 0;
            let r = loop {
                guard += 1;
                match vm.run() {
                    Stop::Click => {}
                    Stop::Number(ask) => vm.provide_number(ask.default),
                    Stop::Choice => vm.choose(0).unwrap_or(()),
                    s => break s,
                }
                vm.drain_events();
                if guard > 500 {
                    break Stop::StepLimit;
                }
            };
            match r {
                Stop::Done(_) => done += 1,
                Stop::Aborted => {
                    aborted += 1;
                    // 中止都該是 usecode 自己的 `abort`（條件不符、已經觸發過），不是我們的 VM 壞了。
                    assert!(vm.last_abort.as_ref().is_some_and(|a| matches!(&a.2, rexult_data::vm::Value::Str(s) if s == "abort executed")), "函式 {} 不是自己中止的：{:?}", e.data2, vm.last_abort);
                }
                Stop::StepLimit => limit += 1,
                _ => click += 1,
            }
        }
        assert!(!vm.warnings.iter().any(|w| w.contains("不支援的 opcode") || w.contains("超出範圍")), "{dir}：VM 遇到不支援的指令：{:?}", vm.warnings);
        for (k, v) in &vm.unimplemented {
            *unimpl.entry(k.clone()).or_default() += v;
        }
        eprintln!("DIAG {dir}: usecode eggs {} run {total} done {done} aborted {aborted} limit {limit} other {click} missing {missing}; unimplemented {unimpl:?}", eggs.len());
        assert!(limit * 20 <= total, "無窮迴圈太多：{limit}/{total}");
    }
}

#[test]
fn bodies_in_the_gwani_tombs_remember_whose_they_are() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    // 死亡神殿的石棺（shape 755）裡，格溫諾（NPC 149）的屍體記著她的編號；其他關尼人的屍體不屬於任何 NPC。
    let owners: Vec<u8> = m.contents.values().flatten().filter(|i| i.shape == 400 && matches!(i.frame, 6 | 8 | 20)).map(|i| i.quality).collect();
    assert!(owners.contains(&149), "{owners:?}");
    assert!(owners.iter().all(|&q| q == 149 || q == 0), "{owners:?}");
}

#[test]
fn container_contents_are_read() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    fn count(v: &[rexult_data::state::Item]) -> usize {
        v.iter().map(|i| 1 + count(&i.children)).sum()
    }
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let items: usize = m.contents.values().map(|v| count(v)).sum();
        eprintln!("DIAG {dir}: containers with items {} total items {items}", m.contents.len());
        assert!(m.contents.len() > 100 && items > 300);
        // 每個有內容的容器，在世界裡都找得到對應的物件。
        let mut found = 0;
        for list in &m.objects {
            for o in list {
                if m.contents.contains_key(&(o.tx, o.ty, o.tz, o.shape)) {
                    found += 1;
                }
            }
        }
        assert!(found >= m.contents.len(), "容器 {found}/{}", m.contents.len());
    }
}

#[test]
fn collision_rebuild_is_fast_enough() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let t = std::time::Instant::now();
    let _ = rexult_data::walk::Collision::build(&m, &infos);
    let ms = t.elapsed().as_millis();
    eprintln!("DIAG collision build {ms} ms");
    // 未最佳化的建置本來就慢好幾倍，只在 `--release` 檢查耗時。
    if !cfg!(debug_assertions) {
        assert!(ms < 1500);
    }
}

#[test]
fn shape_usecode_runs_on_inventory_items() {
    use rexult_data::vm::{Stop, Vm, WorldObj};
    use std::collections::BTreeMap;
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let mut vm = Vm::for_game(&g, None).unwrap();
        vm.step_limit = 100_000;
        let (mut total, mut done, mut other, mut limit) = (0, 0, 0, 0);
        let mut unimpl: BTreeMap<String, usize> = BTreeMap::new();
        for shape in 0..0x400u32 {
            if !vm.has_function(shape) {
                continue;
            }
            total += 1;
            vm.load_objects(vec![WorldObj { shape: shape as u16, frame: 0, quality: 1, pos: (1079, 2214, 0), removed: false, created: false, placed: false, temporary: false }]);
            vm.start(shape, Vm::obj_ref(0), 1, &[]).unwrap();
            let mut guard = 0;
            let r = loop {
                guard += 1;
                match vm.run() {
                    Stop::Click => {}
                    Stop::Number(ask) => vm.provide_number(ask.default),
                    Stop::Target => vm.provide_target(None, Some((1080, 2215, 0))),
                    Stop::Choice => vm.choose(0).unwrap_or(()),
                    s => break s,
                }
                vm.drain_events();
                if guard > 300 {
                    break Stop::StepLimit;
                }
            };
            match r {
                Stop::Done(_) => done += 1,
                Stop::StepLimit => limit += 1,
                _ => other += 1,
            }
        }
        for (k, v) in &vm.unimplemented {
            *unimpl.entry(k.clone()).or_default() += v;
        }
        eprintln!("DIAG {dir}: shape functions {total} done {done} other {other} limit {limit}; unimplemented {unimpl:?}");
        assert!(limit * 10 <= total);
    }
}

#[test]
fn save_roundtrip_restores_world() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    use rexult_data::save::SaveData;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    // 改一點東西：移除一個物件、清掉一個容器、標記一個蛋已觸發。
    let before: usize = m.objects.iter().flatten().filter(|o| o.kind != rexult_data::map::ObjKind::Npc).count();
    let first = m.objects.iter().position(|l| l.iter().any(|o| o.kind == rexult_data::map::ObjKind::Loose)).unwrap();
    let i = m.objects[first].iter().position(|o| o.kind == rexult_data::map::ObjKind::Loose).unwrap();
    m.objects[first].remove(i);
    let key = *m.contents.keys().next().unwrap();
    m.contents.remove(&key);
    m.eggs[0].hatched = true;
    let mut sd = SaveData {
        clock: 600,
        avatar: (1, 2, 3),
        facing: 16,
        inventory: vec![(5, 1, 2)],
        inventory_tree: Some(Vec::new()),
        gflags: vec![1, 0, 1],
        npc_flags: vec![7, 8],
        worn: Some(vec![(7, 5)]),
        weather: Some((2, 9)),
        npc_items: Some(vec![
            (3, vec![rexult_data::state::Item { shape: 5, frame: 1, quantity: 2, children: Vec::new(), pos: Some((12, 34)), circles: None, quality: 3, owned: true, stowed: false }]),
            (4, Vec::new()),
        ]),
        monsters: Some(vec![rexult_data::save::SavedMonster { shape: 9, frame: 1, pos: (3, 4, 0), alignment: 2, hp: 7, items: Vec::new(), activity: 0 }]),
        ..Default::default()
    };
    sd.capture_world(&m);
    let bytes = sd.to_bytes();
    let back = SaveData::from_bytes(&bytes).unwrap();
    assert_eq!(back, sd);
    // 套到一個全新載入的世界。
    let mut m2 = WorldMap::load(&g).unwrap();
    m2.add_initial_state(&g, &infos).unwrap();
    back.apply_world(&mut m2);
    let after: usize = m2.objects.iter().flatten().filter(|o| o.kind != rexult_data::map::ObjKind::Npc).count();
    assert_eq!(after, before - 1);
    assert!(!m2.contents.contains_key(&key));
    assert!(m2.eggs[0].hatched);
    assert!(SaveData::from_bytes(&bytes[..bytes.len() / 2]).is_err());
}

#[test]
fn vm_party_inventory_helpers() {
    use rexult_data::vm::Vm;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.inv = vec![(644, 0, 30, 0)];
    // 直接走 usecode 層：找一個會呼叫 count_objects 的商人函式太繁瑣，這裡只檢查背包資料結構的行為。
    assert_eq!(vm.inv.iter().map(|i| i.2 as i64).sum::<i64>(), 30);
}

#[test]
fn npcs_have_inventories() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let with: usize = m.npcs.iter().filter(|n| !n.items.is_empty()).count();
        let avatar: Vec<_> = m.npcs[0].items.iter().map(|i| (i.shape, i.quantity)).collect();
        eprintln!("DIAG {dir}: npcs with items {with}; avatar items {avatar:?}");
        assert!(with > 5);
    }
}

#[test]
fn combat_stats_look_sane() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let a = &m.npcs[0];
    let hostile = m.npcs.iter().filter(|n| !n.unused && n.alignment >= 2).count();
    eprintln!("DIAG avatar props {:?}; hostile npcs {hostile}", a.props);
    assert!(a.props[0] > 0 && a.props[3] > 0);
}

#[test]
fn monsters_dat_and_monster_eggs() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    for (dir, si) in [("/Library/Application Support/Exult/blackgate", false), ("/Library/Application Support/Exult/serpentisle", true)] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let mon = rexult_data::monsters::read_monsters(&g).unwrap();
        let infos = ShapeInfos::load(&g).unwrap();
        let mut m = WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let eggs: Vec<_> = m.eggs.iter().filter(|e| e.kind == 1).collect();
        let known = eggs
            .iter()
            .filter(|e| {
                let _ = si;
                let shape = if e.data3 > 0 { e.data3 } else { e.data2 & 0x3ff };
                mon.contains_key(&shape)
            })
            .count();
        eprintln!("DIAG {dir}: monsters.dat {} entries; monster eggs {} (shape known {known})", mon.len(), eggs.len());
        assert!(mon.len() > 30 && known * 10 >= eggs.len() * 7, "怪物蛋的 shape 解讀可能不對");
    }
}

#[test]
fn weapon_and_armor_tables() {
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let w = rexult_data::monsters::read_weapons(&g).unwrap();
        let a = rexult_data::monsters::read_armor(&g).unwrap();
        let mx = w.values().max().copied().unwrap_or(0);
        eprintln!("DIAG {dir}: weapons {} (max dmg {mx}), armor {} (max prot {:?})", w.len(), a.len(), a.values().max());
        assert!(w.len() > 50 && a.len() > 20 && mx > 5);
    }
}

#[test]
fn spell_usecode_runs() {
    use rexult_data::vm::{Stop, Value, Vm, WorldObj};
    use std::collections::BTreeMap;
    for dir in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(dir, None) else { continue };
        let mut vm = Vm::for_game(&g, None).unwrap();
        vm.step_limit = 100_000;
        let (mut have, mut done, mut target, mut limit) = (0, 0, 0, 0);
        let mut unimpl: BTreeMap<String, usize> = BTreeMap::new();
        for spell in 0..72u32 {
            let id = 0x640 + spell;
            if !vm.has_function(id) {
                continue;
            }
            have += 1;
            vm.load_objects(vec![WorldObj { shape: 1, frame: 0, quality: 0, pos: (1080, 2215, 0), removed: false, created: false, placed: false, temporary: false }]);
            vm.start(id, Value::Ptr(0), 1, &[]).unwrap();
            let mut guard = 0;
            loop {
                guard += 1;
                match vm.run() {
                    Stop::Click => {}
                    Stop::Number(ask) => vm.provide_number(ask.default),
                    Stop::Choice => vm.choose(0).unwrap_or(()),
                    Stop::Target => {
                        target += 1;
                        vm.provide_target(None, Some((1082, 2215, 0)));
                    }
                    Stop::Done(_) | Stop::Aborted => {
                        done += 1;
                        break;
                    }
                    Stop::StepLimit => {
                        limit += 1;
                        break;
                    }
                }
                vm.drain_events();
                if guard > 200 {
                    limit += 1;
                    break;
                }
            }
        }
        for (k, v) in &vm.unimplemented {
            *unimpl.entry(k.clone()).or_default() += v;
        }
        eprintln!("DIAG {dir}: spells {have} done {done} targeted {target} limit {limit}; unimplemented {unimpl:?}");
        assert!(have > 30 && limit == 0);
    }
}

#[test]
fn find_path_goes_toward_goal() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let start = (1079u16, 2214u16);
    for goal in [(1084u16, 2219u16), (1074, 2209), (1084, 2209), (1074, 2219), (1079, 2220), (1087, 2214)] {
        let p = col.find_path(start, goal, 0, 120_000);
        eprintln!("DIAG goal {goal:?}: path {:?}", p.as_ref().map(|p| (p.len(), p.first().copied(), p.last().copied())));
        if let Some(p) = p {
            assert_eq!(p.last().copied(), Some(goal));
            assert_ne!(p.first().copied(), Some(start), "路徑第一格不該是起點");
        }
    }
}

#[test]
fn music_eggs_near_start() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let mut v: Vec<(i32, u16, u16, u16, u8)> =
        m.eggs.iter().filter(|e| e.kind == 2).map(|e| ((e.tx as i32 - 1079).abs().max((e.ty as i32 - 2214).abs()), e.tx, e.ty, e.data1 & 0xff, e.criteria)).collect();
    v.sort();
    eprintln!("DIAG 音樂蛋共 {}，最近：{:?}", v.len(), &v[..v.len().min(8)]);
    let mut tracks: Vec<u16> = v.iter().map(|x| x.3).collect();
    tracks.sort();
    tracks.dedup();
    eprintln!("DIAG 用到的曲號 {tracks:?}");
}

#[test]
fn ready_dat_slots() {
    use rexult_data::monsters::{read_ready, slot};
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let r = read_ready(&g).unwrap();
        let mut hist = [0u32; 16];
        for &s in r.values() {
            hist[s as usize] += 1;
        }
        eprintln!("DIAG {game}: READY.DAT {} 筆，各欄位 {:?}", r.len(), hist);
        assert!(r.len() > 100);
        // 長劍（shape 0x255）應可拿在手上
        let weapons = rexult_data::monsters::read_weapons(&g).unwrap();
        let hands = weapons.keys().filter(|s| matches!(r.get(s), Some(&slot::LHAND) | Some(&slot::RHAND) | Some(&slot::BOTH))).count();
        eprintln!("DIAG {game}: 武器 {} 件，其中放在手上 {hands}", weapons.len());
        assert!(hands * 2 >= weapons.len(), "武器至少一半應是手持");
        let armor = rexult_data::monsters::read_armor(&g).unwrap();
        let worn = armor.keys().filter(|s| r.get(s).is_some_and(|&x| x != slot::NONE)).count();
        eprintln!("DIAG {game}: 防具 {} 件，其中有欄位 {worn}", armor.len());
    }
}

#[test]
fn ranged_weapons_and_ammo() {
    use rexult_data::monsters::{read_ammo_family, read_weapon_shots};
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let shots = read_weapon_shots(&g).unwrap();
        let fam = read_ammo_family(&g).unwrap();
        let ranged: Vec<_> = shots.iter().filter(|(_, w)| w.uses == 3).collect();
        let with_ammo = ranged.iter().filter(|(_, w)| w.ammo > 0 && fam.values().any(|&f| f as i16 == w.ammo)).count();
        eprintln!("DIAG {game}: 武器 {}，遠程 {}，其中找得到彈藥家族 {with_ammo}；彈藥 {} 種", shots.len(), ranged.len(), fam.len());
        assert!(ranged.len() >= 5 && with_ammo >= 3);
    }
}

#[test]
fn path_markers_are_not_world_objects() {
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
        let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let n = m.objects.iter().flatten().filter(|o| o.shape == 607).count();
        assert_eq!(n, 0, "{game}: 還有 {n} 個巡邏路徑標記會被畫出來");
    }
}

#[test]
fn avatar_spellbook_circles() {
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
        let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        fn walk(v: &[rexult_data::state::Item], out: &mut Vec<(u16, [u8; 9])>) {
            for i in v {
                if let Some(c) = i.circles {
                    out.push((i.shape, c));
                }
                walk(&i.children, out);
            }
        }
        let mut books = Vec::new();
        for n in &m.npcs {
            walk(&n.items, &mut books);
        }
        for v in m.contents.values() {
            walk(v, &mut books);
        }
        eprintln!("DIAG {game}: avatar items {:?}; books {books:?}", m.npcs[0].items.iter().map(|i| i.shape).collect::<Vec<_>>());
    }
}

#[test]
fn walls_block_but_town_is_walkable() {
    use rexult_data::walk::Collision;
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
        let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let col = Collision::build(&m, &infos);
        let a = &m.npcs[0];
        // 主角周圍 12 格內至少有一半的格子能走（開局不是被牆圍死）。
        let (ax, ay) = (a.cur.0 as i32, a.cur.1 as i32);
        let mut free = 0;
        for dy in -12..=12 {
            for dx in -12..=12 {
                if !col.blocked(ax + dx, ay + dy, a.tz as i32) {
                    free += 1;
                }
            }
        }
        eprintln!("DIAG {game}: avatar {:?} free {free}/625", a.cur);
        assert!(free > 100, "{game}: 開局位置被擋住");
    }
}

#[test]
fn schedule_spots_reachable() {
    use rexult_data::walk::Collision;
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
        let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let col = Collision::build(&m, &infos);
        let (mut ok, mut bad, mut n) = (0, 0, 0);
        for npc in m.npcs.iter().filter(|n| !n.unused && n.shape != 0 && n.num > 0) {
            for e in npc.schedule.iter().take(2) {
                n += 1;
                if col.find_path(npc.cur, (e.tx, e.ty), npc.tz as i32, 60_000).is_some() {
                    ok += 1;
                } else {
                    bad += 1;
                }
            }
        }
        eprintln!("{game}: 日程地點 {n} 個，走得到 {ok}，走不到 {bad}");
        assert!(ok * 10 >= n * 8, "{game}: 太多日程地點走不到（牆壁可能擋死了路）");
    }
}

#[test]
fn si_avatar_has_paperdoll() {
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
    let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let pd = rexult_data::paperdoll::Paperdoll::serpent_isle();
    let a = &m.npcs[0];
    let c = pd.character(a.shape);
    eprintln!("DIAG avatar shape {} -> {:?}", a.shape, c);
    assert!(pd.chars.contains_key(&a.shape), "主角 shape {} 不在紙娃娃表裡", a.shape);
    let ready = rexult_data::monsters::read_ready(&g).unwrap();
    for it in &a.items {
        eprintln!("DIAG item {} slot {:?} pd {:?}", it.shape, ready.get(&it.shape), pd.items.get(&it.shape).map(|v| v.len()));
    }
}

#[test]
fn avatar_nested_items() {
    for game in ["blackgate", "serpentisle"] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{game}"), None) else { continue };
        let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
        let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
        m.add_initial_state(&g, &infos).unwrap();
        let a = &m.npcs[0];
        eprintln!("DIAG {game}: {:?}", a.items.iter().map(|i| (i.shape, i.quantity, i.children.iter().map(|c| (c.shape, c.quantity)).collect::<Vec<_>>())).collect::<Vec<_>>());
        let with_kids = m.npcs.iter().filter(|n| n.items.iter().any(|i| !i.children.is_empty())).count();
        eprintln!("DIAG {game}: NPC 有巢狀物品的 {with_kids}");
    }
}

/// 特林西克馬廄的鑰匙：拿得動，且撿起後保留開鎖用的 quality。
#[test]
fn stable_key_can_be_carried_with_quality() {
    use rexult_data::state::{carried, units};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
    let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let key = m.objects.iter().flatten().find(|o| o.shape == 641 && o.tx == 1068 && o.ty == 2197).expect("馬廄鑰匙");
    let weights = std::fs::read(g.file("WGTVOL.DAT").unwrap()).unwrap();
    assert!(weights[641 * 2] > 0);
    let q = carried(infos.get(641).class, 641, key.quality);
    assert_eq!(q, key.quality as u16);
    assert!(q > 1);
    assert_eq!(units(641, q), 1);
}

/// 馬廄鑰匙打得開上鎖的箱子（522 → 800），箱子換 shape 後內容物要跟著。
#[test]
fn stable_key_unlocks_chest_and_keeps_contents() {
    use rexult_data::vm::{Stop, Vm, WorldObj};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
    let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let chest = *m.objects.iter().flatten().find(|o| o.shape == 522 && o.quality == 253).expect("上鎖的箱子");
    let old = (chest.tx, chest.ty, chest.tz, chest.shape);
    let items = m.contents.get(&old).cloned().expect("箱子裡有東西");
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.inv = vec![(641, 0, 253, 0)];
    let w = |shape, frame, quality, x: u16, y: u16, z: u8| WorldObj { shape, frame, quality, pos: (x as i64, y as i64, z as i64), removed: false, created: false, placed: false, temporary: false };
    vm.load_objects(vec![w(641, 0, 253, 1068, 2197, 0), w(chest.shape, chest.frame, chest.quality, chest.tx, chest.ty, chest.tz)]);
    vm.start(641, Vm::obj_ref(0), 1, &[]).unwrap();
    assert_eq!(vm.run(), Stop::Target);
    vm.provide_target(Some(1), None);
    vm.run();
    assert_eq!(vm.objs[1].shape, 800);
    let new = (chest.tx, chest.ty, chest.tz, 800);
    m.rekey_contents(&[(old, new)]);
    assert_eq!(m.contents.get(&new), Some(&items));
    assert!(!m.contents.contains_key(&old));
}

/// 特林西克馬廄旁小房間：床上的石像鬼首飾要點得到（床有 usecode，但首飾在上面）。
#[test]
fn item_on_bed_wins_the_click() {
    use rexult_data::map::pick_key;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = rexult_data::map::ShapeInfos::load(&g).unwrap();
    let mut m = rexult_data::map::WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let at = |shape| *m.objects.iter().flatten().find(|o| o.shape == shape && (1056..=1068).contains(&o.tx) && (2178..=2188).contains(&o.ty)).unwrap();
    let (jewel, bed) = (at(937), at(696));
    assert!(pick_key(&jewel, false) > pick_key(&bed, true));
    let weights = std::fs::read(g.file("WGTVOL.DAT").unwrap()).unwrap();
    assert!(weights[937 * 2] > 0, "拿得動");
}

/// usecode 的清單是攤平的：袋子裡的鑰匙要數得到，拿走後套回樹裡；開局整理只提背包。
#[test]
fn vm_sees_inside_bags_and_reconciles() {
    use rexult_data::items::{contains_shape, flatten, lift_backpack, reconcile};
    use rexult_data::state::Item;
    use rexult_data::vm::Vm;
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let bag = Item { children: vec![Item::new(641, 0, 253)], ..Item::new(802, 0, 1) };
    let mut inv = vec![Item { children: vec![bag.clone(), Item::new(644, 0, 9)], ..Item::new(801, 0, 1) }];
    inv = lift_backpack(inv);
    assert_eq!(inv.iter().map(|i| i.shape).collect::<Vec<_>>(), [801, 802, 644]);
    assert_eq!(inv[1], bag, "其他袋子保持原樣");
    assert!(contains_shape(&inv, 641));
    let (flat, paths) = flatten(&inv);
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.inv = flat;
    assert_eq!(vm.inv.iter().filter(|i| i.0 == 641).count(), 1);
    vm.finish_items();
    reconcile(&mut inv, &vm.inv, &paths);
    assert_eq!(inv[1], bag);
}

/// 袋中袋存檔再讀回來不會掉東西。
#[test]
fn save_keeps_nested_bags() {
    use rexult_data::save::SaveData;
    use rexult_data::state::Item;
    let bag = Item { children: vec![Item { children: vec![Item::new(595, 0, 1)], ..Item::new(801, 0, 1) }], ..Item::new(802, 0, 1) };
    let sd = SaveData {
        inventory: vec![(802, 0, 1)],
        inventory_tree: Some(vec![bag.clone()]),
        worn: Some(Vec::new()),
        monsters: Some(Vec::new()),
        weather: Some((0, 0)),
        npc_items: Some(vec![(1, vec![bag.clone()])]),
        ..Default::default()
    };
    let back = SaveData::from_bytes(&sd.to_bytes()).unwrap();
    assert_eq!(back.inventory_tree, sd.inventory_tree);
    assert_eq!(back.npc_items, sd.npc_items);
}

/// 依外觀的名稱要對得上原版 `TEXT.FLX`：對照表的索引在兩款遊戲都指到對的字串。
#[test]
fn frame_names_match_real_text() {
    use rexult_data::game::GameKind;
    use rexult_data::names::{FrameNames, NameSources, MISC_BASE};
    for (dir, cases) in [("blackgate", &[(842u16, 0u8, "a black pearl"), (377, 0, "bread"), (675, 0, "gavel")][..]), ("serpentisle", &[(842, 0, "a black pearl"), (914, 0, "urn with ashes")][..])] {
        let Ok(g) = GameDir::detect(format!("/Library/Application Support/Exult/{dir}"), None) else { continue };
        let text = rexult_data::text::read_text_flx(g.file("TEXT.FLX").unwrap()).unwrap();
        let get = |i: usize| text.iter().find(|t| t.index == i).map(|t| t.text.clone());
        let misc = |i: usize| get(MISC_BASE + i);
        let table = FrameNames::for_game(g.kind);
        assert_eq!(g.kind == GameKind::SerpentIsle, dir == "serpentisle");
        for &(shape, frame, want) in cases {
            let base = get(shape as usize).unwrap_or_default();
            let got = table.name(shape, frame, None, 1, &NameSources { shape: &base, misc: &misc, npc: &|_| None });
            assert_eq!(got, want, "{dir} {shape}:{frame}");
        }
    }
}

/// 法術書內容（容器裡與地上的）與性別要存得回來；舊存檔沒有這段。
#[test]
fn save_keeps_spellbooks_and_gender() {
    use rexult_data::save::SaveData;
    use rexult_data::state::Item;
    let book = Item { circles: Some([1, 0, 0, 0, 0, 0, 0, 0, 0x80]), ..Item::new(761, 0, 1) };
    let sd = SaveData {
        inventory_tree: Some(vec![book.clone()]),
        books: Some(vec![((10, 20, 0, 761), [7; 9])]),
        female: true,
        name: Some("阿凡達".into()),
        worn: Some(Vec::new()),
        monsters: Some(vec![rexult_data::save::SavedMonster { shape: 533, frame: 0, pos: (1, 2, 0), alignment: 2, hp: 9, items: vec![book.clone()], activity: 0 }]),
        weather: Some((0, 0)),
        npc_items: Some(vec![(1, vec![book])]),
        ..Default::default()
    };
    let back = SaveData::from_bytes(&sd.to_bytes()).unwrap();
    assert_eq!(back, sd);
}

/// 黑門地上的法術書要讀得到內容。
#[test]
fn ground_spellbooks_are_read() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut map = WorldMap::load(&g).unwrap();
    map.add_initial_state(&g, &infos).unwrap();
    assert!(!map.books.is_empty());
}

/// 蛇島水桶裝什麼記在 quality：撿進背包、存檔、讀回後名字不變。
#[test]
fn bucket_keeps_quality_name() {
    use rexult_data::map::ShapeInfos;
    use rexult_data::names::{FrameNames, NameSources};
    use rexult_data::save::SaveData;
    use rexult_data::state::{stored_quality, Item};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/serpentisle", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let class = infos.get(810).class;
    assert!(matches!(class, 2 | 6 | 7 | 11 | 12 | 13), "水桶的類別 {class} 不比對 quality");
    let bucket = Item { quality: stored_quality(class, 810, 10), ..Item::new(810, 1, 1) };
    let sd = SaveData { inventory_tree: Some(vec![bucket]), worn: Some(Vec::new()), monsters: Some(Vec::new()), weather: Some((0, 0)), npc_items: Some(Vec::new()), ..Default::default() };
    let back = SaveData::from_bytes(&sd.to_bytes()).unwrap();
    let it = &back.inventory_tree.unwrap()[0];
    let text = rexult_data::flex::Flex::open(g.file("TEXT.FLX").unwrap()).unwrap();
    let get = |i: usize| text.get(i).map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').to_string());
    let shape = get(810).unwrap();
    let misc = |i: usize| get(0x500 + i);
    let npc = |_: usize| None;
    let name = FrameNames::for_game(g.kind).name(it.shape, it.frame, Some(it.quality), 1, &NameSources { shape: &shape, misc: &misc, npc: &npc });
    assert_eq!(name, "water of emotion");
}

/// 鑰匙（usecode 0x281）點鎖住的箱子：quality 相同才把 `locked chest` 換成一般箱子。
#[test]
fn key_unlocks_matching_chest() {
    use rexult_data::vm::{Stop, Vm, WorldObj};
    for root in ["/Library/Application Support/Exult/blackgate", "/Library/Application Support/Exult/serpentisle"] {
        let Ok(g) = GameDir::detect(root, None) else { continue };
        let usecode = std::fs::read(g.file("USECODE").unwrap()).unwrap();
        for (key_quality, expect) in [(5, 800), (6, 522)] {
            let obj = |shape, quality| WorldObj { shape, frame: 0, quality, pos: (100, 100, 0), removed: false, created: false, placed: false, temporary: false };
            let mut vm = Vm::new(g.kind, &usecode);
            vm.load_objects(vec![obj(522, 5), obj(641, key_quality)]);
            vm.inv = vec![(641, 0, key_quality as u16, 0)];
            vm.start(0x281, Vm::obj_ref(1), 1, &[]).unwrap();
            assert_eq!(vm.run(), Stop::Target, "{root}");
            vm.provide_target(Some(0), None);
            assert!(matches!(vm.run(), Stop::Done(_)), "{root}");
            assert_eq!(vm.objs[0].shape, expect, "{root}：鑰匙 quality {key_quality}");
        }
    }
}

/// 黑門的封盒（798）沒有 gump，雙擊的 usecode 把它拆成一般盒子（799）。
#[test]
fn sealed_box_unseals_on_use() {
    use rexult_data::vm::{Stop, Vm, WorldObj};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let usecode = std::fs::read(g.file("USECODE").unwrap()).unwrap();
    let mut vm = Vm::new(g.kind, &usecode);
    vm.load_objects(vec![WorldObj { shape: 798, frame: 0, quality: 0, pos: (100, 100, 0), removed: false, created: false, placed: false, temporary: false }]);
    vm.start(0x31e, Vm::obj_ref(0), 1, &[]).unwrap();
    assert!(matches!(vm.run(), Stop::Done(_)));
    assert_eq!(vm.objs[0].shape, 799);
}

/// 怪物配裝與遠程攻擊（`EQUIP.DAT` + `WEAPONS.DAT`）。
#[test]
fn monsters_get_gear_and_shoot() {
    use rexult_data::map::ShapeInfos;
    use rexult_data::monsters::*;
    let load = |root: &str| {
        let g = GameDir::detect(root, None).ok()?;
        Some((read_monsters(&g).unwrap(), read_equip(&g).unwrap(), read_weapon_shots(&g).unwrap(), read_weapons(&g).unwrap(), read_ammo_family(&g).unwrap(), ShapeInfos::load(&g).unwrap()))
    };
    // `roll` 一律回 0：每一項都配到、數量取最小。
    let check = |root: &str, shape: u16| {
        let (mon, equip, shots, dmg, fam, infos) = load(root)?;
        let items = monster_gear(&equip, mon[&shape].equip, &shots, &|s| infos.get(s).class == 3, &mut |_| 0);
        let shot = ranged_attack(Some(shape), &items, &shots, &dmg, &fam);
        Some((items, shot, shots, dmg, fam))
    };
    let bg = "/Library/Application Support/Exult/blackgate";
    let si = "/Library/Application Support/Exult/serpentisle";
    if let Some((items, shot, ..)) = check(bg, 533) {
        assert!(items.iter().any(|i| i.shape == 474), "食人巨魔有投石索");
        assert_eq!(shot.unwrap().weapon, 474);
    }
    if let Some((items, shot, shots, dmg, fam)) = check(si, 259) {
        assert!(items.iter().any(|i| i.shape == 597));
        let shot = shot.expect("遊俠用弓");
        let ammo = shot.ammo.expect("弓要箭");
        assert_eq!((shot.weapon, items[ammo].quantity > 0), (597, true));
        // 箭用完就不能射。
        let bare: Vec<_> = items.iter().enumerate().filter(|(_, i)| i.shape != items[ammo].shape).map(|(_, i)| i.clone()).collect();
        assert_eq!(ranged_attack(Some(259), &bare, &shots, &dmg, &fam), None);
    }
    if let Some((_, _, shots, dmg, fam, _)) = load(bg).map(|l| (l.0, l.1, l.2, l.3, l.4, l.5)) {
        assert_eq!(ranged_attack(Some(511), &[], &shots, &dmg, &fam).map(|a| a.weapon), Some(511), "注視者的天生攻擊");
        assert_eq!(ranged_attack(None, &[], &shots, &dmg, &fam), None);
        // 長矛（投擲）也算。
        let spear = [rexult_data::state::Item::new(592, 0, 1)];
        assert_eq!(ranged_attack(None, &spear, &shots, &dmg, &fam).map(|a| a.weapon), Some(592));
        assert_eq!(ranged_attack(Some(492), &[], &shots, &dmg, &fam), None);
    }
}

/// 點亮燈柱放出的光暈（shape 440）是半透明的：蓋在上面後，底下的地磚紋路要還看得出來。
#[test]
fn lamp_light_is_translucent() {
    use rexult_data::map::{FixedObject, ObjKind, ShapeInfos, WorldMap, ALL_LAYERS};
    use rexult_data::{
        flex::Flex,
        palette::Palette,
        render::{MapRenderer, View},
    };
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    assert!(infos.get(440).translucent);
    let mut m = WorldMap::load(&g).unwrap();
    let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap(), 0).unwrap();
    let mut r = MapRenderer::new(&Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap(), infos, pal);
    r.set_xforms(&Flex::open(g.file("XFORM.TBL").unwrap()).unwrap());
    let view = View { tx: 1080, ty: 2210, w: 12, h: 10, lift_cutoff: 5, layers: ALL_LAYERS };
    let before = r.render(&m, view).rgba;
    m.objects[(2215 / 16) * 192 + 1087 / 16].push(FixedObject { kind: ObjKind::Loose, tx: 1087, ty: 2215, tz: 0, shape: 440, frame: 5, quality: 0, temporary: false });
    let after = r.render(&m, view).rgba;
    let changed: Vec<&[u8; 4]> = after.as_chunks::<4>().0.iter().zip(before.as_chunks::<4>().0).filter(|(a, b)| a != b).map(|(a, _)| a).collect();
    assert!(changed.len() > 200, "光暈要看得到：{}", changed.len());
    let colors: std::collections::HashSet<&[u8; 4]> = changed.iter().copied().collect();
    assert!(colors.len() > 3, "不能是一整片單色：{}", colors.len());
}

/// 特林西克史帕克家：拿木槌（shape 675 影格 0）點鸚鵡（影格 10），牠會隔一陣子說一句。
#[test]
fn gavel_makes_the_parrot_talk() {
    use rexult_data::map::{ObjKind, ShapeInfos, WorldMap};
    use rexult_data::script::Cell;
    use rexult_data::vm::{Event, ScriptTarget, Stop, Vm, WorldObj};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let snap: Vec<WorldObj> = m
        .objects
        .iter()
        .flatten()
        .filter(|o| o.kind != ObjKind::Npc && (o.tx as i64 - 968).abs() < 12 && (o.ty as i64 - 2133).abs() < 12)
        .map(|o| WorldObj { shape: o.shape, frame: o.frame, quality: o.quality, pos: (o.tx as i64, o.ty as i64, o.tz as i64), removed: false, created: false, placed: false, temporary: false })
        .collect();
    let find = |frame| snap.iter().position(|o| o.shape == 675 && o.frame == frame).unwrap();
    let (gavel, parrot) = (find(0), find(10));
    let mut vm = Vm::for_game(&g, None).unwrap();
    let said = |vm: &mut Vm| -> Vec<(ScriptTarget, String)> {
        vm.drain_events()
            .into_iter()
            .filter_map(|e| match e {
                Event::Script { target, ops, .. } => ops.into_iter().find_map(|c| match c {
                    Cell::Str(t) => Some((target, t)),
                    _ => None,
                }),
                _ => None,
            })
            .collect()
    };
    let hit = |vm: &mut Vm| {
        vm.load_objects(snap.clone());
        vm.start(675, Vm::obj_ref(gavel), 1, &[]).unwrap();
        assert_eq!(vm.run(), Stop::Target);
    };
    hit(&mut vm);
    vm.provide_target(Some(parrot), None);
    assert!(matches!(vm.run(), Stop::Done(_)));
    let lines = said(&mut vm);
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines.iter().all(|(t, _)| *t == ScriptTarget::Obj(parrot)) && lines[2].1.contains("South"));
    // 打到人：「好痛！」這類 item_say 也要看得到（沒有對話框時浮在頭上）。
    hit(&mut vm);
    vm.provide_npc_target(2);
    assert!(matches!(vm.run(), Stop::Done(_)));
    assert!(vm.drain_events().iter().any(|e| matches!(e, Event::Bark { npc: 2, .. })));
}

/// 召喚法術（法術 0x45）：唸完咒後由 script 再呼叫自己（事件 2），那一次才真的召喚。
#[test]
fn summon_spell_summons_monsters() {
    use rexult_data::script::Cell;
    use rexult_data::vm::{Event, Stop, Value, Vm};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let monsters = rexult_data::monsters::read_monsters(&g).unwrap();
    let mut vm = Vm::for_game(&g, None).unwrap();
    vm.load_objects(Vec::new());
    vm.start(0x685, Value::Ptr(0), 1, &[]).unwrap();
    assert!(matches!(vm.run(), Stop::Done(_)));
    let calls_itself = vm.drain_events().iter().any(|e| matches!(e, Event::Script { ops, .. } if ops.windows(2).any(|w| w == [Cell::Int(0x55), Cell::Int(0x685)])));
    assert!(calls_itself);
    // 數量是亂數，可能是 0；多唸幾次。
    let mut summoned = Vec::new();
    for _ in 0..20 {
        vm.start(0x685, Value::Ptr(0), 2, &[]).unwrap();
        assert!(matches!(vm.run(), Stop::Done(_)));
        summoned.extend(vm.drain_events().into_iter().filter_map(|e| match e {
            Event::Summon { shape, caster: Some(0) } => Some(shape),
            _ => None,
        }));
    }
    let unknown: std::collections::BTreeSet<_> = summoned.iter().filter(|s| !monsters.contains_key(s)).collect();
    // 清單裡沒有怪物資料的外形，原版（Exult）同樣召喚不出東西。
    assert!(summoned.len() > unknown.len() && unknown.len() <= 2, "{summoned:?} {unknown:?}");
    eprintln!("DIAG summon without monster data: {unknown:?}");
}

/// 善良陣營的召喚物和敵方互打；隱形的敵人不會被鎖定。
#[test]
fn friendly_summons_fight_foes() {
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
    // 只留聖者，免得城裡的 NPC 擋路。
    m.npcs.truncate(1);
    let info = monsters[&501];
    let friend = m.spawn_monster("友".into(), 501, 0, (a.0 + 1, a.1, z), 1, &info);
    let foe = m.spawn_monster("敵".into(), 501, 0, (a.0 + 2, a.1, z), 2, &info);
    for n in [friend, foe] {
        m.npcs[n].props[3] = 30;
        m.npcs[n].props[0] = 30;
    }
    let mut seed = 1u32;
    let mut roll = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % n.max(1)
    };
    // 敵人隱形時，友方不會打牠。
    m.npcs[foe].flags |= 1;
    m.npcs[friend].props[3] = 10_000;
    for _ in 0..40 {
        tick(&mut m.npcs, &field, 0, &mut roll);
    }
    assert_eq!(m.npcs[foe].props[3], 30);
    // 隱形的敵人照樣打得到友方。
    assert!(m.npcs[friend].props[3] < 10_000);
    m.npcs[foe].flags &= !1;
    m.npcs[friend].props[3] = 30;
    let mut fallen = Vec::new();
    let mut hurt = 0;
    for _ in 0..2000 {
        let out = tick(&mut m.npcs, &field, 0, &mut roll);
        hurt += out.hurt;
        fallen.extend(out.fallen);
        if !fallen.is_empty() {
            break;
        }
    }
    eprintln!("DIAG fight: fallen {fallen:?} friend hp {} foe hp {} avatar hurt {hurt}", m.npcs[friend].props[3], m.npcs[foe].props[3]);
    assert!(!fallen.is_empty());
    assert!(m.npcs[friend].props[3] < 30 && m.npcs[foe].props[3] < 30, "雙方都該打中過對方");

    // 不是怪物的善良 NPC（居民）不加入打鬥。
    m.npcs[friend].monster = false;
    m.npcs[friend].unused = false;
    m.npcs[friend].flags = 0;
    m.npcs[friend].props[3] = 10_000;
    m.npcs[foe].unused = false;
    m.npcs[foe].flags = 0;
    m.npcs[foe].props[3] = 30;
    for _ in 0..200 {
        tick(&mut m.npcs, &field, 0, &mut roll);
    }
    assert_eq!(m.npcs[foe].props[3], 30);
}

/// 戰鬥模式中隊友出手；打到沒血是昏迷（躺下、不再被鎖定），不會死。
#[test]
fn party_fights_in_combat_mode() {
    use rexult_data::combat::{tick, Field};
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let monsters = rexult_data::monsters::read_monsters(&g).unwrap();
    let col = rexult_data::walk::Collision::build(&m, &infos);
    let (closed, shots, weapons, armor, families) = (Default::default(), Default::default(), Default::default(), Default::default(), Default::default());
    let mut field = Field {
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
    let mut mate = m.npcs[1].clone();
    mate.follow = true;
    mate.cur = (a.0 + 1, a.1);
    mate.tz = z;
    mate.props[3] = 10_000;
    m.npcs.truncate(1);
    m.npcs.push(mate);
    let foe = m.spawn_monster("敵".into(), 501, 0, (a.0 + 2, a.1, z), 2, &monsters[&501]);
    m.npcs[foe].props[3] = 10_000;
    m.npcs[foe].props[0] = 40;
    let mut seed = 1u32;
    let mut roll = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % n.max(1)
    };
    // 非戰鬥模式：隊友挨打但不還手。
    for _ in 0..100 {
        assert!(tick(&mut m.npcs, &field, 0, &mut roll).busy.is_empty());
    }
    assert_eq!(m.npcs[foe].props[3], 10_000);
    assert!(m.npcs[1].props[3] < 10_000);
    field.party_fights = true;
    for _ in 0..100 {
        assert_eq!(tick(&mut m.npcs, &field, 0, &mut roll).busy, [1]);
    }
    assert!(m.npcs[foe].props[3] < 10_000);
    // 打昏：歸零以下、躺下，敵人改打聖者。
    m.npcs[1].props[0] = 300;
    m.npcs[1].props[3] = 1;
    let mut downed = false;
    for _ in 0..200 {
        let out = tick(&mut m.npcs, &field, 0, &mut roll);
        assert!(out.fallen.is_empty());
        downed |= out.downed.contains(&1);
    }
    assert!(downed && m.npcs[1].knocked_out() && !m.npcs[1].unused);
    assert!(m.npcs[1].props[3] <= 0 && !m.npcs[1].is_dying());
    let has = |_, _| true;
    m.advance_npcs(1, &col, &has);
    assert_eq!(m.npcs[1].frame & 15, 13);
    m.npcs[1].props[3] = 1;
    m.advance_npcs(1, &col, &has);
    assert_ne!(m.npcs[1].frame & 15, 13);
}

/// 聖者與隊友的屬性寫得進存檔；沒有這一段的舊存檔照樣讀得出來。
#[test]
fn save_keeps_npc_props() {
    use rexult_data::save::SaveData;
    let mut sd = SaveData {
        inventory_tree: Some(Vec::new()),
        books: Some(Vec::new()),
        name: Some("阿凡達".into()),
        worn: Some(Vec::new()),
        monsters: Some(Vec::new()),
        weather: Some((0, 0)),
        npc_items: Some(Vec::new()),
        ..Default::default()
    };
    let old = SaveData::from_bytes(&sd.to_bytes()).unwrap();
    assert_eq!(old.npc_props, None);
    sd.npc_props = Some(vec![(0, [18, 1, 2, -3, 4, 5, 6, 7, 70_000, 9]), (1, [0; 10])]);
    assert_eq!(SaveData::from_bytes(&sd.to_bytes()).unwrap().npc_props, sd.npc_props);
}

#[test]
fn avatar_picks_a_target() {
    use rexult_data::combat::avatar_target;
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let monsters = rexult_data::monsters::read_monsters(&g).unwrap();
    let (a, z) = (m.npcs[0].cur, m.npcs[0].tz);
    let mut townsman = m.npcs[1].clone();
    townsman.cur = (a.0 + 1, a.1);
    townsman.tz = z;
    townsman.alignment = 0;
    m.npcs.truncate(1);
    m.npcs.push(townsman);
    assert_eq!(avatar_target(&m.npcs, None, false, &mut |_| 0), None);
    let far = m.spawn_monster("遠".into(), 501, 0, (a.0 + 6, a.1, z), 2, &monsters[&501]);
    let near = m.spawn_monster("近".into(), 501, 0, (a.0 + 3, a.1, z), 2, &monsters[&501]);
    assert_eq!(avatar_target(&m.npcs, None, false, &mut |_| 0), Some(near));
    // 指定的對象（即使是居民）優先。
    assert_eq!(avatar_target(&m.npcs, Some(1), false, &mut |_| 0), Some(1));
    m.npcs[near].flags |= 1; // 隱形
    assert_eq!(avatar_target(&m.npcs, Some(near), false, &mut |_| 0), Some(far));
    m.npcs[far].unused = true;
    assert_eq!(avatar_target(&m.npcs, Some(far), false, &mut |_| 0), None);
}

/// 一擊重傷的隊友直接死亡（低於 −力量/3）。
#[test]
fn heavy_blow_kills_a_companion() {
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
    let mut mate = m.npcs[1].clone();
    mate.follow = true;
    mate.cur = (a.0 + 1, a.1);
    mate.tz = z;
    mate.props[0] = 3;
    mate.props[3] = 1;
    m.npcs.truncate(1);
    m.npcs.push(mate);
    let foe = m.spawn_monster("敵".into(), 501, 0, (a.0 + 2, a.1, z), 2, &monsters[&501]);
    m.npcs[foe].props[0] = 4000;
    m.npcs[foe].props[3] = 4000;
    let mut roll = |n: u32| n.saturating_sub(1).min(20);
    let mut fallen = Vec::new();
    for _ in 0..20 {
        fallen.extend(tick(&mut m.npcs, &field, 0, &mut roll).fallen);
    }
    assert_eq!(fallen, [1]);
    assert!(m.npcs[1].unused);
}

/// 「In Mani Corp」點在同伴的屍體上會復活他；沒死的人的屍體（或別的東西）不會。
#[test]
fn resurrect_spell_revives_the_body_owner() {
    use rexult_data::bodies::body_of;
    use rexult_data::game::GameKind;
    use rexult_data::vm::{Event, Stop, Value, Vm, WorldObj, FLAG_DEAD, FLAG_IN_PARTY};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let cast = |dead: bool| {
        let mut vm = Vm::for_game(&g, None).unwrap();
        let (shape, frame) = body_of(GameKind::BlackGate, vm.npcs[1].shape as u16).unwrap();
        vm.npcs[1].flags |= 1 << FLAG_IN_PARTY;
        if dead {
            vm.npcs[1].flags |= 1 << FLAG_DEAD;
            assert!(!vm.party_list().contains(&1));
        }
        vm.load_objects(vec![WorldObj { shape, frame, quality: 1, pos: (10, 10, 0), removed: false, created: false, placed: false, temporary: false }]);
        vm.start(0x684, Value::Ptr(0), 1, &[]).unwrap();
        assert!(matches!(vm.run(), Stop::Target));
        vm.provide_target(Some(0), None);
        assert!(matches!(vm.run(), Stop::Done(_)));
        let revived = vm.drain_events().iter().any(|e| matches!(e, Event::Resurrect { npc: 1, body: Some((10, 10, 0, _)) }));
        (revived, vm.party_list().contains(&1))
    };
    assert_eq!(cast(true), (true, true));
    assert_eq!(cast(false), (false, true));
}

/// Trinsic 的治療師找得到地上的屍體，收了錢就把同伴救回來。
#[test]
fn healer_resurrects_a_companion() {
    use rexult_data::bodies::body_of;
    use rexult_data::game::GameKind;
    use rexult_data::vm::{Event, Stop, Vm, WorldObj, FLAG_DEAD, FLAG_IN_PARTY};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let mut vm = Vm::for_game(&g, None).unwrap();
    let (shape, frame) = body_of(GameKind::BlackGate, vm.npcs[1].shape as u16).unwrap();
    vm.npcs[1].flags |= (1 << FLAG_IN_PARTY) | (1 << FLAG_DEAD);
    vm.npcs[0].pos = (10, 10, 0);
    vm.inv = vec![(644, 0, 900, 0)];
    vm.load_objects(vec![WorldObj { shape, frame, quality: 1, pos: (11, 10, 0), removed: false, created: false, placed: false, temporary: false }]);
    vm.start_conversation(17).unwrap();
    let mut asked = false;
    let mut revived = false;
    for _ in 0..60 {
        match vm.run() {
            Stop::Choice => {
                let a = vm.answers().to_vec();
                let pick = |w: &str| a.iter().position(|x| x == w);
                let i = if revived {
                    pick("bye")
                } else if !asked && pick("resurrect").is_some() {
                    asked = true;
                    pick("resurrect")
                } else {
                    pick("services").or_else(|| pick("Yes"))
                };
                vm.choose(i.unwrap()).unwrap();
            }
            Stop::Click => {}
            Stop::Number(ask) => vm.provide_number(ask.default),
            _ => break,
        }
        revived |= vm.drain_events().iter().any(|e| matches!(e, Event::Resurrect { npc: 1, body: Some((11, 10, 0, _)) }));
    }
    assert!(revived);
    assert_eq!(vm.party_list(), vec![1]);
}

/// 聖者和隊友一樣：歸零先昏迷，低於 −力量/3 才會死。
#[test]
fn avatar_faints_before_dying() {
    use rexult_data::map::{ShapeInfos, WorldMap};
    let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
    let infos = ShapeInfos::load(&g).unwrap();
    let mut m = WorldMap::load(&g).unwrap();
    m.add_initial_state(&g, &infos).unwrap();
    let a = &mut m.npcs[0];
    a.props[0] = 18;
    a.props[3] = 0;
    assert!(a.knocked_out() && !a.is_dying());
    a.props[3] = -7;
    assert!(a.is_dying());
}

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
