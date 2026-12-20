use super::*;

/// 劇情裡稱呼聖者用的是 `get_npc_name(-356)`。
#[test]
fn object_refs_compare_as_large_numbers() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    for (v, want) in [(Value::Ptr(0), 1 << 24), (Value::Array(vec![Value::Ptr(3)]), (1 << 24) + 3), (Value::Str("12".into()), 12), (Value::Array(Vec::new()), 0)] {
        vm.push(v);
        assert_eq!(vm.popi(), want);
    }
}

#[test]
fn run_schedule_restores_the_activity_at_once() {
    // run_schedule(npc 1)，接著回傳 get_schedule_type(npc 1)。
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    vm.npcs.push(NpcInfo { schedule: 3, scheduled: Some(7), ..Default::default() });
    let call = |vm: &mut Vm, name: &str| {
        let id = (0..0x400).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).expect("intrinsic");
        vm.stack.push(Value::Int(-1));
        vm.call_intrinsic(id, 1)
    };
    call(&mut vm, "run_schedule");
    assert_eq!(call(&mut vm, "get_schedule_type"), Value::Int(7));
}

#[test]
fn an_npc_on_a_usecode_path_reports_the_walking_schedule() {
    // 蛇島法庭靠這個才不會把還在走的人又排一次。
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    vm.npcs.push(NpcInfo { schedule: 15, ..Default::default() });
    let id = (0..0x400).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some("get_schedule_type")).expect("intrinsic");
    vm.stack.push(Value::Int(-1));
    assert_eq!(vm.call_intrinsic(id, 1), Value::Int(15));
    vm.npcs[1].walking = true;
    vm.stack.push(Value::Int(-1));
    assert_eq!(vm.call_intrinsic(id, 1), Value::Int(32));
}

#[test]
fn rotated_frames_still_match() {
    assert!(matches_item(&(892, 7 | 32, 1, 0), 892, 7, -359));
    assert!(!matches_item(&(892, 8 | 32, 1, 0), 892, 7, -359));
}

#[test]
fn approaching_from_far_away_starts_at_the_screen_edge() {
    // 多斯卡獵犬的哨子：遠處的 NPC 要從畫面邊緣出現，近處的照常走過來。
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo { pos: (100, 100, 0), ..Default::default() });
    vm.npcs.push(NpcInfo { pos: (900, 900, 0), ..Default::default() });
    vm.npcs.push(NpcInfo { pos: (120, 100, 0), ..Default::default() });
    assert!(vm.approach_avatar(&Value::Int(-1)));
    assert!(matches!(vm.events[..], [Event::Approach { npc: 1 }]));
    vm.events.clear();
    assert!(vm.approach_avatar(&Value::Int(-2)));
    assert!(matches!(vm.events[..], [Event::PathRun { npc: 2, .. }]));
}

#[test]
fn npcs_without_their_own_function_use_their_shape() {
    // 多斯卡獵犬（編號 269）沒有 0x400 + 269，Exult 讓它走 shape 的函式（0x36a）。
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    for _ in 0..270 {
        vm.npcs.push(NpcInfo { shape: 0x500, ..Default::default() });
    }
    assert_eq!(vm.npc_function(269), 0x500);
    // 編號小的 NPC 永遠用自己的；就算沒有那個函式也不改道。
    assert_eq!(vm.npc_function(3), 0x403);
}

#[test]
fn unreachable_walks_fail_at_once() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo::default());
    let to = (10, 20, 0);
    assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, false), Value::Int(1));
    vm.events.clear();
    vm.set_reach(Box::new(|_, _, _| false));
    assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, false), Value::Int(0));
    assert!(vm.events.is_empty() && vm.path_blocked);
    assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, true), Value::Int(0));
    assert!(matches!(vm.events[..], [Event::PathRun { always: true, .. }]), "照樣要跑失敗函式");
    // 同一段劇情改過世界（開門）之後，舊地圖不算數。
    vm.world_changed = true;
    assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, false), Value::Int(1));
    // NPC 的走位不受影響。
    assert_eq!(vm.path_run(1, to, 0x500, &Value::Int(0), 1, false), Value::Int(1));
}

#[test]
fn avatar_name_reaches_usecode() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    if vm.npcs.is_empty() {
        vm.npcs.push(NpcInfo::default());
    }
    vm.npcs[0].name = "阿凡達".into();
    assert_eq!(vm.name_of(&Value::Int(-356)).as_deref(), Some("阿凡達"));
    assert_eq!(vm.name_of(&Value::Ptr(0)).as_deref(), Some("阿凡達"), "get_avatar_ref 的回傳值");
}

fn give(vm: &mut Vm, qty: i64, shape: i64, quality: i64) {
    add_items(&mut vm.inv, qty, shape, 0, quality);
}

#[test]
fn item_quality_is_visible_to_usecode() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo::default());
    give(&mut vm, 1, 641, 255);
    give(&mut vm, 1, 810, 10);
    give(&mut vm, 1, 810, 0);
    give(&mut vm, 30, 644, -359);
    // 給鑰匙時指定的 quality 就是它的編號。
    assert_eq!(vm.inv[0], (641, 0, 255, 0));
    assert_eq!(vm.count_of(&[Ok(0)], 810, -359, -359), 2);
    assert_eq!(vm.count_of(&[Ok(0)], 810, -359, 10), 1);
    assert_eq!(vm.count_of(&[Ok(0)], 641, -359, 255), 1);
    assert_eq!(vm.count_of(&[Ok(0)], 641, -359, 1), 0);
    assert!(!vm.remove_of(&[Ok(0)], 1, 810, -359, 11));

    // find_object 回傳單一物品；改它的 quality 會寫回清單。
    let found = vm.find_object(&Value::Int(-357), 810, 10, -359);
    let i = vm.obj_of(&found).expect("找得到水桶");
    assert_eq!(vm.objs[i].quality, 10);
    vm.entry_of(i).unwrap().3 = 12;
    assert_eq!(vm.inv[1], (810, 0, 1, 12));
    assert_eq!(vm.find_object(&Value::Int(-357), 810, 10, -359), Value::Int(0));
    assert!(vm.remove_of(&[Ok(0)], 1, 810, -359, 12));
    assert_eq!(vm.count_of(&[Ok(0)], 810, -359, -359), 1);

    // -357 是全隊：隊友身上的也數得到、拿得走；指定隊友就只看他。
    vm.npcs.push(NpcInfo { flags: 1 << FLAG_IN_PARTY, items: vec![(644, 0, 20, 0)], ..NpcInfo::default() });
    let party = vm.owners_of(&Value::Int(-357));
    assert_eq!(vm.count_of(&party, 644, -359, -359), 50);
    assert_eq!(vm.count_of(&[Ok(1)], 644, -359, -359), 20);
    assert!(vm.remove_of(&party, 40, 644, -359, -359));
    assert_eq!((vm.inv.iter().find(|i| i.0 == 644).unwrap().2, vm.npcs[1].items[0].2), (0, 10));
}

#[test]
fn spells_are_added_once() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    assert!(vm.set_spell(9, true));
    assert!(!vm.set_spell(9, true));
    assert_eq!(vm.book[1], 2);
    assert!(vm.set_spell(9, false));
    assert!(!vm.set_spell(72, true));
}

/// 袋中袋：VM 在攤平清單上數、拿、加，項目位置不能跑掉，套回後仍在原本的袋子裡。
#[test]
fn inventory_intrinsics_work_through_bags() {
    use crate::items::{flatten, reconcile};
    use crate::state::Item;
    let bag = |shape, children| Item { children, ..Item::new(shape, 0, 1) };
    let mut tree = vec![Item::new(644, 0, 5), bag(802, vec![Item::new(641, 0, 253), bag(801, vec![Item::new(760, 0, 1)])])];
    let (flat, paths) = flatten(&tree);
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.inv = flat;
    assert_eq!(vm.count_of(&[Ok(0)], 641, -359, -359), 1, "鑰匙算一件，不是 253 件");
    assert_eq!(vm.count_of(&[Ok(0)], 760, -359, -359), 1, "袋中袋裡的也數得到");
    assert!(vm.remove_of(&[Ok(0)], 2, 644, -359, -359));
    assert!(vm.remove_of(&[Ok(0)], 1, 760, -359, -359));
    add_items(&mut vm.inv, 3, 700, 0, -359);
    vm.finish_items();
    reconcile(&mut tree, &vm.inv, &paths);
    assert_eq!(tree, vec![Item::new(644, 0, 3), bag(802, vec![Item::new(641, 0, 253), bag(801, Vec::new())]), Item::new(700, 0, 3)]);
}

/// 組一個只有一個函式的 usecode：`data` 為字串資料區，`code` 為位元組碼。
fn one_function(id: u16, data: &[u8], args: u16, vars: u16, code: &[u8]) -> Vec<u8> {
    let mut body = (data.len() as u16).to_le_bytes().to_vec();
    body.extend_from_slice(data);
    body.extend_from_slice(&args.to_le_bytes());
    body.extend_from_slice(&vars.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(code);
    let mut out = id.to_le_bytes().to_vec();
    out.extend_from_slice(&(body.len() as u16).to_le_bytes());
    out.extend(body);
    out
}

#[test]
fn click_results_carry_the_position() {
    let vm = Vm::new(GameKind::BlackGate, &[]);
    for item in [Value::Int(0), Value::Ptr(3)] {
        assert_eq!(vm.pos_of(&click_result(item, (10, 20, 1))), Some((10, 20, 1)));
    }
    assert_eq!(vm.pos_of(&Value::Array(vec![Value::Int(10), Value::Int(20), Value::Int(1)])), Some((10, 20, 1)));
}

#[test]
fn music_repeats_only_when_asked() {
    // play_music(曲號, 物件)：豎琴是 58，只播一次；帶第 8 位元的才重複。
    for (value, want) in [(58u16, (58, false)), (0x100 | 31, (31, true)), (0xff, (255, false))] {
        let [lo, hi] = value.to_le_bytes();
        let uc = one_function(0x500, b"\0", 0, 0, &[0x1f, 0, 0, 0x1f, lo, hi, 0x39, 0x2e, 0, 2, 0x25]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        assert!(vm.start(0x500, Value::Undef, 1, &[]).is_ok());
        vm.run();
        assert_eq!(vm.music, Some(want));
    }
}

#[test]
fn container_items_report_what_exult_reports() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    let mut call = |name: &str, args: &[i64]| {
        let id = (0..1024).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap();
        args.iter().rev().for_each(|&a| vm.pushi(a));
        let r = vm.call_intrinsic(id, args.len());
        (r, vm.inv.iter().filter(|i| i.0 == 419).map(|i| i.2).sum::<u16>())
    };
    // 加成功＝放不下 0 件；不能回傳非零，否則傳送風暴會再發一份。
    assert_eq!(call("add_cont_items", &[-356, 2, 419, -359, -359]), (Value::Int(0), 2));
    assert_eq!(call("add_party_items", &[1, 419, -359, -359]), (Value::Array(vec![Value::Ptr(0)]), 3));
    assert_eq!(call("remove_cont_items", &[-356, 5, 419, -359, -359]), (Value::Int(3), 0));
    assert_eq!(call("remove_cont_items", &[-356, 1, 419, -359, -359]), (Value::Int(0), 0));
    call("add_cont_items", &[-356, 4, 419, -359, -359]);
    assert_eq!(call("remove_party_items", &[5, 419, -359, -359]), (Value::Int(0), 4));
    assert_eq!(call("remove_party_items", &[-359, 419, -359, -359]), (Value::Int(1), 0));
}

#[test]
fn a_key_given_to_someone_with_the_key_ring_joins_the_ring() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    assert!(!vm.merge_key(Ok(0), 1, 641, 0, 63), "沒有鑰匙環就照常拿著");
    add_items(&mut vm.inv, 1, 485, 0, 0);
    assert!(!vm.merge_key(Ok(0), 1, 641, 22, 63), "火、冰、黑岩鑰匙不上環");
    assert!(vm.merge_key(Ok(0), 1, 641, 0, 63));
    assert!(vm.keyring.contains(&63));
    assert!(!vm.merge_key(Ok(0), 1, 641, 0, 63), "已經在環上的鑰匙留成實體");
    assert!(!vm.merge_key(Ok(0), 1, 623, 0, 64), "只有鑰匙");
}

#[test]
fn an_item_in_a_list_can_be_the_target() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo { pos: (5, 6, 0), ..Default::default() });
    add_items(&mut vm.inv, 1, 955, 1, 0);
    add_items(&mut vm.inv, 1, 623, 0, 0);
    vm.awaiting_target = true;
    vm.stack.push(Value::Int(0));
    vm.provide_item_target(Ok(0), 9);
    assert!(vm.awaiting_target, "沒有那一件就繼續等");
    vm.provide_item_target(Ok(0), 1);
    assert!(!vm.awaiting_target);
    let i = vm.objs.len() - 1;
    assert_eq!((vm.objs[i].shape, vm.objs[i].pos), (623, (5, 6, 0)));
    assert_eq!(vm.transient.get(&i), Some(&(Ok(0), 1)));
}

#[test]
fn a_carried_item_keeps_its_identity() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    add_items(&mut vm.inv, 1, 607, 3, 0);
    add_items(&mut vm.inv, 1, 607, 4, 0);
    let first = vm.items_of(Ok(0), 607, 3, -359);
    assert_eq!(vm.items_of(Ok(0), 607, 3, -359), first);
    assert_ne!(vm.items_of(Ok(0), 607, 4, -359), first);
    // 被呼叫的那件（`item`）和在清單裡查到的是同一件。
    vm.load_objects(vec![WorldObj { shape: 607, frame: 4, quality: 0, pos: (0, 0, 0), removed: false, created: false, placed: false, temporary: false }]);
    vm.transient.clear();
    vm.held = Some(0);
    vm.held_at = Some(1);
    assert_eq!(vm.items_of(Ok(0), 607, 4, -359), vec![Vm::obj_ref(0)]);
    assert_eq!(vm.carried(0), Some(ScriptTarget::Carried { owner: Ok(0), shape: 607, frame: 4, quality: 0 }));
    // 排了計時器之後才改 quality 的（火把記剩多久）：照改過的認。
    vm.events.push(Event::Script { target: ScriptTarget::Obj(0), ops: Vec::new(), delay: 20 });
    vm.objs[0].quality = 42;
    let later = ScriptTarget::Carried { owner: Ok(0), shape: 607, frame: 4, quality: 42 };
    assert!(matches!(vm.drain_events().first(), Some(Event::Script { target, .. }) if *target == later));
    vm.objs[0].quality = 0;
    let other = vm.items_of(Ok(0), 607, 3, -359);
    let other = other.first().and_then(|v| vm.obj_of(v));
    assert_eq!(other.and_then(|i| vm.carried(i)), Some(ScriptTarget::Carried { owner: Ok(0), shape: 607, frame: 3, quality: 0 }));
}

#[test]
fn readied_items_are_checked_by_spot() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo::default());
    add_items(&mut vm.inv, 1, 955, 1, 0);
    add_items(&mut vm.inv, 1, 623, 0, 0);
    vm.worn.insert(0, vec![(crate::monsters::slot::NECK, 955, 1), (crate::monsters::slot::BOTH, 623, 0)]);
    // 黑門的欄位編號：1 = 慣用手、2 = 副手、0x16 = 護身符。
    assert_eq!(vm.readied(0, 1, 623, -359), Some((623, 0)));
    assert_eq!(vm.readied(0, 2, 623, -359), None);
    assert_eq!(vm.readied(0, 0x16, 955, 1), Some((955, 1)));
    assert_eq!(vm.readied(0, 0x16, 955, 0), None);
    // 同一次執行裡被拿走就不算穿著了。
    vm.inv.retain(|i| i.0 != 955);
    assert_eq!(vm.readied(0, 0x16, 955, 1), None);
}

#[test]
fn created_objects_take_the_given_spot_and_monsters_are_npcs() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    vm.facts = Some(WorldFacts {
        col: Arc::new(Collision::empty()),
        infos: Arc::new(ShapeInfos::default()),
        weapons: Arc::default(),
        armor: Arc::default(),
        immunity: Arc::default(),
        weights: Arc::default(),
        monsters: Arc::new([(495, crate::monsters::MonsterInfo { strength: 7, ..Default::default() })].into()),
    });
    vm.create_object(318, Some((10, 20, 0)), Some(3), true);
    assert!(vm.objs.first().is_some_and(|o| o.placed && o.pos == (10, 20, 0) && o.frame == 3));
    // 有怪物資料的 shape 生出 NPC：鏡頭、行程、變形才有對象。
    let cat = vm.create_object(495, Some((2967, 32, 0)), None, true);
    assert_eq!(vm.npc_of(&cat), Some(1));
    assert!(vm.npcs.get(1).is_some_and(|n| n.shape == 495 && n.schedule == 15 && n.pos == (2967, 32, 0)));
    assert!(matches!(vm.events.last(), Some(Event::Spawn { npc: 1, shape: 495, at: Some((2967, 32, 0)), .. })));
    // 數值上下浮動，生命等於力量；沒寫的最少是 1。
    let p = vm.npcs[1].props;
    assert!((1..=13).contains(&p[0]) && p[3] == p[0]);
    assert_eq!((p[1], p[2], p[4]), (1, 1, 1));
    assert_eq!(vm.objs.len(), 1);
}

#[test]
fn map_queries_use_the_facts_from_the_game() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo::default());
    let at = |x: i64, y: i64, z: i64| Value::Array(vec![Value::Int(x), Value::Int(y), Value::Int(z)]);
    assert!(!vm.is_water(&at(5, 5, 0)) && vm.is_not_blocked(&at(5, 5, 0), 1, 0), "沒給地圖：沒有水、放得下");
    let mut col = Collision::empty();
    col.add_water(5, 5);
    col.add_solid(10, 10, 0, 2);
    vm.facts = Some(WorldFacts {
        col: Arc::new(col),
        infos: Arc::new(ShapeInfos::default()),
        weapons: Arc::new([(623, 5)].into()),
        armor: Arc::default(),
        immunity: Arc::default(),
        weights: Arc::default(),
        monsters: Arc::default(),
    });
    assert!(vm.is_water(&at(5, 5, 0)));
    assert!(!vm.is_water(&at(6, 5, 0)));
    assert!(vm.is_not_blocked(&at(5, 5, 0), 1, 0), "水面不擋");
    assert!(!vm.is_not_blocked(&at(10, 10, 0), 1, 0), "有東西");
    assert!(vm.is_not_blocked(&at(10, 10, 2), 1, 0), "疊在那東西上面");
    assert!(!vm.is_not_blocked(&at(20, 20, 2), 1, 0), "懸空");
    vm.npcs[0].pos = (30, 30, 0);
    assert!(!vm.is_not_blocked(&at(30, 30, 0), 1, 0), "有人站著");

    // 手上拿的武器；火把（不在武器表）不算。
    use crate::monsters::slot;
    vm.worn.insert(0, vec![(slot::LHAND, 595, 0)]);
    assert_eq!(vm.weapon_of(0), 0);
    vm.worn.insert(0, vec![(slot::NECK, 955, 0), (slot::BOTH, 623, 0)]);
    assert_eq!(vm.weapon_of(0), 623);
}

#[test]
fn npc_nearby_needs_to_be_on_screen_and_able_to_act() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    let at = |x: i64, flags: u64| NpcInfo { pos: (x, 100, 0), flags, ..Default::default() };
    vm.npcs.extend([at(100, 0), at(102, 0), at(400, 0), at(101, 1 << 1)]);
    let id = (0..256).find(|&i| GameKind::BlackGate.intrinsic_name(i) == Some("npc_nearby")).unwrap_or(0);
    let mut near = |n: i32| {
        vm.stack.push(Value::Ptr(n));
        vm.call_intrinsic(id, 1).int()
    };
    assert_eq!((near(1), near(2), near(3)), (1, 0, 0));
}

#[test]
fn remove_from_area_marks_only_what_lies_on_the_ground() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo { pos: (12, 12, 0), ..Default::default() });
    add_items(&mut vm.inv, 1, 700, 0, 0);
    let obj = |shape: u16, x: i64| WorldObj { shape, frame: 0, quality: 0, pos: (x, 12, 0), removed: false, created: false, placed: false, temporary: false };
    vm.load_objects(vec![obj(700, 12), obj(700, 90), obj(701, 12)]);
    let carried = vm.items_of(Ok(0), 700, -359, -359);
    assert_eq!(carried.len(), 1);
    let corner = |v: i64| Value::Array(vec![Value::Int(v), Value::Int(v)]);
    vm.remove_from_area(700, 0, &corner(10), &corner(20));
    assert_eq!(vm.objs.iter().map(|o| o.removed).collect::<Vec<_>>(), vec![true, false, false, false]);
    assert_eq!(vm.drain_events(), vec![Event::RemoveArea { shape: 700, frame: 0, from: (10, 10), to: (20, 20) }]);
}

#[test]
fn a_spell_can_delete_a_thing_or_aim_at_it() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    let field = WorldObj { shape: 895, frame: 0, quality: 0, pos: (40, 50, 1), removed: false, created: false, placed: false, temporary: false };
    vm.load_objects(vec![field]);
    let thing = Value::Ptr(OBJ_BASE);
    let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
    vm.stack.push(thing);
    vm.call_intrinsic(id("set_last_created"), 1);
    vm.stack.push(Value::Int(-358));
    vm.call_intrinsic(id("update_last_created"), 1);
    assert!(vm.objs[0].removed);

    // 放好之後的 -358（蛇島 0x998 放不下時）不能把它刪掉。
    vm.objs[0].removed = false;
    vm.stack.push(Value::Ptr(OBJ_BASE));
    vm.call_intrinsic(id("set_last_created"), 1);
    vm.stack.push(Value::Array(vec![Value::Int(41), Value::Int(50), Value::Int(1)]));
    vm.call_intrinsic(id("update_last_created"), 1);
    vm.stack.push(Value::Int(-358));
    vm.call_intrinsic(id("update_last_created"), 1);
    assert!(!vm.objs[0].removed);
}

#[test]
fn sex_is_set_not_added_and_others_things_are_not_takeable() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    vm.npcs.push(NpcInfo::default());
    // 天生是女的：查到女的，設兩次男的結果還是男的。
    vm.born_female.insert(1);
    assert!(vm.is_female(1));
    vm.set_female(1, false);
    vm.set_female(1, false);
    assert!(!vm.is_female(1));
    vm.set_female(1, true);
    assert!(vm.is_female(1) && vm.npcs[1].flags >> FLAG_SEX_CHANGED & 1 == 0);
    vm.set_female(0, true);
    assert!(vm.is_female(0) && vm.female);
    add_items(&mut vm.inv, 1, 700, 0, 0);
    add_items(&mut vm.inv, 1, 701, 0, 0);
    vm.carried_owned.insert((Ok(0), 1));
    let mine = vm.items_of(Ok(0), 700, -359, -359);
    let theirs = vm.items_of(Ok(0), 701, -359, -359);
    assert_eq!(vm.derived_flag(&mine[0], 11), Some(true));
    assert_eq!(vm.derived_flag(&theirs[0], 11), Some(false));
}

#[test]
fn piles_keep_their_count_when_put_into_containers() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    vm.npcs.push(NpcInfo::default());
    vm.stacks.insert(644);
    let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
    let give = |vm: &mut Vm, item: Value| {
        vm.stack.push(item);
        vm.call_intrinsic(id("set_last_created"), 1);
        vm.stack.push(Value::Int(-1));
        vm.call_intrinsic(id("give_last_created"), 1);
    };
    // 地上的一堆（數量在 quality）、和帶 quality 的單件。
    vm.objs.push(WorldObj { shape: 644, frame: 0, quality: 37, pos: (1, 1, 0), removed: false, created: false, placed: false, temporary: false });
    vm.objs.push(WorldObj { shape: 700, frame: 0, quality: 12, pos: (1, 1, 0), removed: false, created: false, placed: false, temporary: false });
    give(&mut vm, Value::Ptr(OBJ_BASE));
    give(&mut vm, Value::Ptr(OBJ_BASE + 1));
    assert_eq!(vm.npcs[1].items.iter().map(|i| (i.0, i.2, i.3)).collect::<Vec<_>>(), [(644, 37, 0), (700, 1, 12)]);
    // 放好之後就忘掉（Exult 取出堆疊）：之後不能再動到它。
    assert!(vm.last_created.is_none());
    // 劇情現做一堆再給人（獎賞、找零）。
    vm.stack.push(Value::Int(644));
    vm.call_intrinsic(id("create_new_object"), 1);
    let made = Value::Ptr(OBJ_BASE + 2);
    vm.stack.push(Value::Int(80));
    vm.stack.push(made);
    vm.call_intrinsic(id("set_item_quantity"), 2);
    vm.stack.push(Value::Int(-1));
    vm.call_intrinsic(id("give_last_created"), 1);
    assert_eq!(vm.npcs[1].items[0].2, 37 + 80);
}

#[test]
fn giving_a_carried_item_away_takes_it_from_the_owner() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    vm.npcs.push(NpcInfo::default());
    add_items(&mut vm.inv, 1, 700, 0, 0);
    let held = vm.items_of(Ok(0), 700, -359, -359);
    let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
    vm.stack.push(held[0].clone());
    vm.call_intrinsic(id("set_last_created"), 1);
    vm.stack.push(Value::Int(-1));
    vm.call_intrinsic(id("give_last_created"), 1);
    assert_eq!(vm.inv[0].2, 0, "身上沒有了");
    assert_eq!(vm.npcs[1].items.iter().map(|i| (i.0, i.2)).collect::<Vec<_>>(), [(700, 1)]);
}

#[test]
fn a_spell_can_knock_things_out_of_someones_hands() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    add_items(&mut vm.inv, 1, 700, 0, 0);
    let held = vm.items_of(Ok(0), 700, -359, -359);
    let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
    vm.stack.push(held[0].clone());
    vm.call_intrinsic(id("set_last_created"), 1);
    vm.stack.push(Value::Array(vec![Value::Int(41), Value::Int(50), Value::Int(1)]));
    vm.call_intrinsic(id("update_last_created"), 1);
    assert_eq!(vm.inv[0].2, 0, "身上沒有了");
    let o = &vm.objs[0];
    assert!(o.created && o.placed && !o.removed && o.pos == (41, 50, 1));
    assert_eq!(vm.take_lifted(), vec![(0, Ok(0), 0)]);
}

#[test]
fn a_big_pile_comes_out_a_hundred_at_a_time() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    let mut infos = ShapeInfos::default();
    infos.0.resize_with(1024, Default::default);
    infos.0[644].class = 3;
    vm.facts = Some(WorldFacts {
        col: Arc::new(Collision::empty()),
        infos: Arc::new(infos),
        weapons: Arc::default(),
        armor: Arc::default(),
        immunity: Arc::default(),
        weights: Arc::default(),
        monsters: Arc::default(),
    });
    add_items(&mut vm.inv, 300, 644, 0, 0);
    let held = vm.items_of(Ok(0), 644, -359, -359);
    let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
    vm.stack.push(held[0].clone());
    vm.call_intrinsic(id("set_last_created"), 1);
    vm.stack.push(Value::Array(vec![Value::Int(41), Value::Int(50), Value::Int(1)]));
    vm.call_intrinsic(id("update_last_created"), 1);
    assert_eq!(vm.inv[0].2, 0);
    assert_eq!(vm.objs.iter().map(|o| o.quality).collect::<Vec<_>>(), vec![100, 100, 100], "一個都不能少");
}

#[test]
fn the_sailor_is_remembered_not_flagged() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo::default());
    let id = |name| (0..512).find(|&i| GameKind::BlackGate.intrinsic_name(i) == Some(name)).unwrap_or(0);
    let sails = WorldObj { shape: 251, frame: 5, quality: 14, pos: (10, 10, 5), removed: false, created: false, placed: false, temporary: false };
    vm.objs.push(sails.clone());
    vm.stack.push(Value::Int(20));
    vm.stack.push(Vm::obj_ref(0));
    vm.call_intrinsic(id("set_item_flag"), 2);
    // 下一次執行：船帆排在別的位置。
    vm.objs = vec![WorldObj { shape: 700, ..sails.clone() }, sails];
    assert_eq!(vm.sailor_ref(), Vm::obj_ref(1));
}

#[test]
fn scripted_combat_hurts_and_aims() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo { props: [30, 0, 0, 30, 0, 0, 0, 0, 0, 0], ..Default::default() });
    vm.npcs.push(NpcInfo { props: [30, 0, 0, 200, 0, 0, 0, 0, 0, 0], ..Default::default() });
    let (avatar, other) = (Value::Ptr(0), Value::Ptr(1));
    assert!(!vm.set_to_attack(&avatar, &other, 547), "不知道是不是武器就不瞄準");
    vm.facts = Some(WorldFacts {
        col: Arc::new(Collision::empty()),
        infos: Arc::new(ShapeInfos::default()),
        weapons: Arc::new([(547, 10)].into()),
        armor: Arc::default(),
        immunity: Arc::default(),
        weights: Arc::default(),
        monsters: Arc::default(),
    });
    assert!(vm.set_to_attack(&avatar, &other, 547));
    let tile = Value::Array(vec![Value::Int(0), Value::Int(40), Value::Int(50), Value::Int(0)]);
    assert!(vm.set_to_attack(&avatar, &tile, 547));
    vm.load_objects(vec![WorldObj { shape: 431, frame: 0, quality: 0, pos: (60, 70, 5), removed: false, created: false, placed: false, temporary: false }]);
    assert!(vm.set_to_attack(&avatar, &Value::Ptr(OBJ_BASE), 547));
    assert!(vm.attack_object(&avatar, &other, 547));
    // 力量 30 → 1..10，加武器 1..10。
    let hp = vm.npcs[1].props[3];
    assert!((180..=198).contains(&hp), "{hp}");
    assert_eq!(
        vm.drain_events(),
        vec![
            Event::SetToAttack { npc: 0, aim: Aim::Npc(1), weapon: 547 },
            Event::SetToAttack { npc: 0, aim: Aim::Tile(40, 50), weapon: 547 },
            Event::SetToAttack { npc: 0, aim: Aim::Object { at: (60, 70, 5), shape: 431 }, weapon: 547 },
            Event::Wounded { npc: 1, lost: 200 - hp, kind: 0 },
            Event::Bolt { from: (0, 0, 3), to: (0, 0), weapon: 547, missile: None },
        ]
    );
}

#[test]
fn book_mode_collects_text_into_one_book() {
    let uc = one_function(0x500, b"A~B\0", 0, 0, &[0x1c, 0, 0, 0x33, 0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
    vm.open_book(&Value::Int(0));
    assert_eq!(vm.run(), Stop::Click);
    assert_eq!(vm.drain_events(), vec![Event::Book { scroll: false, serpentine: false, text: "A~B".into() }]);
    assert!(matches!(vm.run(), Stop::Done(_)));
}

#[test]
fn clone_adds_a_friendly_copy() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo { shape: 721, ..Default::default() });
    vm.npcs.push(NpcInfo { shape: 500, alignment: 2, ..Default::default() });
    let copy = vm.clone_npc(&Value::Ptr(1));
    assert_eq!(copy, Value::Ptr(2));
    assert_eq!((vm.npcs[2].shape, vm.npcs[2].alignment), (500, 1));
}

#[test]
fn monsters_can_be_found_and_hurt() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo { shape: 721, pos: (10, 10, 0), ..Default::default() });
    let rat = |gone| MonsterState { shape: 523, alignment: 2, schedule: 0, pos: (12, 10, 0), props: [8, 0, 0, 8, 0, 0, 0, 0, 0, 0], gone };
    vm.sync_monsters(1, &[rat(false)]);
    assert_eq!(vm.find_near((10, 10, 0), 523, 5, true, false), vec![Value::Ptr(1)]);
    vm.damage(1, 0, 3, 0);
    assert!(vm.npcs[1].props[3] < 8);
    assert!(vm.events.iter().any(|e| matches!(e, Event::Wounded { npc: 1, lost: 1.., kind: 0 })));
    // `reduce_health` 一樣要回報，遊戲才喊得出痛。
    vm.events.clear();
    let id = (0..0x200).find(|&i| GameKind::BlackGate.intrinsic_name(i) == Some("reduce_health")).unwrap_or_default();
    // 引數由後往前推。
    for v in [Value::Int(0), Value::Int(1), Value::Ptr(1)] {
        vm.stack.push(v);
    }
    vm.call_intrinsic(id, 3);
    assert!(vm.events.iter().any(|e| matches!(e, Event::Wounded { npc: 1, lost: 1, .. })));
    // 傷害是 0 的回報給遊戲播格擋聲。
    vm.damage(1, 0, 0, 0);
    assert!(vm.events.iter().any(|e| matches!(e, Event::Blocked { npc: 1, absorbed: true })));
    // 怪物很多時，代號仍不能指到怪物。
    assert_eq!(vm.npc_of(&Value::Int(-1)), None);
    // 死掉之後搜尋不到。
    vm.sync_monsters(1, &[rat(true)]);
    assert!(vm.find_near((10, 10, 0), 523, 5, true, false).is_empty() && vm.dead(1));
}

#[test]
fn find_nearby_takes_the_first_shape_of_an_array() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo { shape: 721, pos: (10, 10, 0), ..Default::default() });
    let rat = MonsterState { shape: 523, alignment: 2, schedule: 0, pos: (12, 10, 0), props: [8, 0, 0, 8, 0, 0, 0, 0, 0, 0], gone: false };
    vm.sync_monsters(1, &[rat]);
    let id = (0..0x200).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some("find_nearby")).unwrap_or_default();
    // 引數由後往前推：遮罩、距離、shape、中心。Exult 把陣列形式的 shape 當第一項（銀種子的 0x760 就這樣呼叫）。
    for shape in [Value::Array(vec![Value::Int(523)]), Value::Int(523)] {
        for v in [Value::Int(0), Value::Int(5), shape, Value::Ptr(0)] {
            vm.stack.push(v);
        }
        assert_eq!(vm.call_intrinsic(id, 4), Value::Array(vec![Value::Ptr(1)]));
    }
    for v in [Value::Int(0), Value::Int(5), Value::Array(vec![Value::Int(999)]), Value::Ptr(0)] {
        vm.stack.push(v);
    }
    assert_eq!(vm.call_intrinsic(id, 4), Value::Array(vec![]), "別的 shape 找不到");
}

#[test]
fn maps_projectiles_and_orrery() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo { shape: 721, pos: (10, 10, 0), ..Default::default() });
    vm.npcs.push(NpcInfo { shape: 500, pos: (15, 10, 0), props: [10, 0, 0, 200, 0, 0, 0, 0, 0, 0], ..Default::default() });
    // 往東飛，打到第一個 NPC 就停。
    vm.fire_projectile(&Value::Ptr(0), 2, 5, (597, 722));
    assert!(vm.npcs[1].props[3] < 200);
    let lost = 200 - vm.npcs[1].props[3];
    assert_eq!(vm.drain_events(), vec![Event::Wounded { npc: 1, lost, kind: 0 }, Event::Bolt { from: (10, 10, 3), to: (15, 10), weapon: 597, missile: Some(722) }]);
    // 沒指定外形的直射照樣傷人，只是看不到。
    let before = vm.npcs[1].props[3];
    vm.fire_projectile(&Value::Ptr(0), 2, 5, (597, -1));
    assert!(vm.npcs[1].props[3] < before && matches!(vm.drain_events()[..], [Event::Wounded { npc: 1, .. }]));
    // 沒有六分儀：地圖不標位置。
    vm.show_map(0);
    vm.show_map(9);
    assert_eq!(vm.drain_events(), vec![Event::Picture(Picture::Sprite { shape: 22, locate: false })]);
    // 天象儀：舊行星拿掉、太陽（影格 8 以上）留著，再排 8 顆。
    let obj = |shape, frame, x| WorldObj { shape, frame, quality: 0, pos: (x, 50, 2), removed: false, created: false, placed: true, temporary: false };
    vm.objs = vec![obj(765, 0, 50), obj(988, 3, 52), obj(988, 8, 53)];
    vm.set_orrery(&Value::Array(vec![Value::Int(50), Value::Int(50), Value::Int(2)]), 0);
    assert!(vm.objs[1].removed && !vm.objs[2].removed);
    assert_eq!(vm.objs.len(), 11);
    assert_eq!(vm.objs[3].pos, (52, 47, 2));
}

#[test]
fn signs_spell_out_once_the_avatar_can_read() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    let text = Value::Array(vec![Value::Str("(e".into()), Value::Str("go|in".into())]);
    vm.show_sign(49, &text);
    vm.npcs[0].flags |= 1 << FLAG_READ;
    vm.show_sign(49, &text);
    let sign = |lines: [&str; 2], serpentine| Event::Sign { gump: 46, lines: lines.map(String::from).to_vec(), serpentine };
    assert_eq!(vm.drain_events(), vec![sign(["(e", "go|in"], true), sign(["THE", "GO IN"], false)]);
    assert_eq!(vm.run(), Stop::Click);
}

#[test]
fn number_from_the_slider_reaches_the_script() {
    // 參數由後往前推：預設 35、每格 1、最大 70、最小 1；蛇島的 `input_numeric_value` 是 0x13。
    let code = [0x1f, 35, 0, 0x1f, 1, 0, 0x1f, 70, 0, 0x1f, 1, 0, 0x38, 0x13, 0, 4, 0x2d];
    let uc = one_function(0x500, b"", 0, 0, &code);
    for (picked, got) in [(37, 37), (99, 70), (-3, 1)] {
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
        assert_eq!(vm.run(), Stop::Number(NumberAsk { min: 1, max: 70, step: 1, default: 35 }));
        vm.provide_number(picked);
        assert_eq!(vm.run(), Stop::Done(Value::Int(got)));
    }
}

#[test]
fn say_splits_on_tilde_and_star() {
    // "A~~B" → 兩段台詞（連續兩個 ~ 視為一次換段）。
    let uc = one_function(0x500, b"A~~B\0", 0, 0, &[0x1c, 0, 0, 0x33, 0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
    assert_eq!(vm.run(), Stop::Click);
    assert_eq!(vm.drain_events(), vec![Event::Say("A".into())]);
    assert_eq!(vm.run(), Stop::Click);
    assert_eq!(vm.drain_events(), vec![Event::Say("B".into())]);
    assert_eq!(vm.run(), Stop::Done(Value::Int(0)));
}

#[test]
fn arithmetic_and_return() {
    // pushi 7; pushi 5; sub; pushi 3; mul; retv  → (7-5)*3 = 6
    let uc = one_function(0x500, b"\0", 0, 0, &[0x1f, 7, 0, 0x1f, 5, 0, 0x0a, 0x1f, 3, 0, 0x0c, 0x2d]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
    assert_eq!(vm.run(), Stop::Done(Value::Int(6)));
}

#[test]
fn division_by_zero_does_not_panic() {
    let uc = one_function(0x500, b"\0", 0, 0, &[0x1f, 7, 0, 0x1f, 0, 0, 0x0b, 0x2d]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
    assert!(matches!(vm.run(), Stop::Done(Value::Int(_))));
}

#[test]
fn jump_out_of_range_aborts() {
    let uc = one_function(0x500, b"\0", 0, 0, &[0x06, 0x7f, 0x00]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
    assert_eq!(vm.run(), Stop::Aborted);
    assert!(!vm.warnings.is_empty());
}

#[test]
fn infinite_loop_hits_step_limit() {
    // jmp -3（跳回自己）
    let uc = one_function(0x500, b"\0", 0, 0, &[0x06, 0xfd, 0xff]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.step_limit = 1000;
    vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
    assert_eq!(vm.run(), Stop::StepLimit);
}

#[test]
fn value_semantics_match_exult() {
    assert!(values_eq(&Value::Int(0), &Value::Undef));
    assert!(values_eq(&Value::Int(5), &Value::Array(vec![Value::Int(5), Value::Int(9)])));
    assert!(!values_eq(&Value::Str("a".into()), &Value::Int(0)));
    assert_eq!(op_add(Value::Str("a".into()), Value::Int(3)), Value::Str("a3".into()));
    assert_eq!(atoi("12abc"), 12);
    assert!(Value::Array(vec![]).is_false());
    assert!(Value::Str(String::new()).is_true());
}

#[test]
fn some_flags_are_worked_out_when_asked() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.npcs.push(NpcInfo { shape: 721, ..Default::default() });
    vm.female = true;
    vm.objs.push(WorldObj { shape: 377, frame: 0, quality: 0, pos: (5, 6, 0), removed: false, created: false, placed: false, temporary: false });
    let (avatar, food) = (Value::Ptr(0), Vm::obj_ref(0));
    assert_eq!(vm.derived_flag(&food, FLAG_OKAY_TO_TAKE), Some(true));
    vm.scene.owned.insert((5, 6, 0, 377));
    assert_eq!(vm.derived_flag(&food, FLAG_OKAY_TO_TAKE), Some(false));
    vm.scene.in_dungeon = true;
    assert_eq!(vm.derived_flag(&avatar, FLAG_IN_DUNGEON), Some(true));
    assert_eq!(vm.derived_flag(&food, FLAG_IN_DUNGEON), Some(false));
    assert_eq!(vm.derived_flag(&avatar, FLAG_OKAY_TO_TAKE), None);
}

/// 筆記本靠這份清單：只有「設起來」的旗標會記，熄掉或讀檔還原都不算。
#[test]
fn only_flags_switched_on_are_reported_for_the_notebook() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::BlackGate, &uc);
    vm.set_flag(27, true);
    vm.set_flag(30, false);
    vm.load_flags(&[1, 1, 1]);
    assert_eq!(vm.flags_set, vec![27]);
}

/// `begin_casting_mode`：預設用施法影格 859，帶第二個引數就用指定的外形；找不到的人不產生事件。
#[test]
fn begin_casting_mode_reports_the_caster_and_the_frames_to_show() {
    let uc = one_function(0x500, b"", 0, 0, &[0x32]);
    let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
    vm.npcs.push(NpcInfo::default());
    vm.npcs.push(NpcInfo::default());
    let id = (0..0x400).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some("begin_casting_mode")).expect("intrinsic");
    // 呼叫慣例：引數從最後一個開始推進堆疊（`parms[0]` 是最後推進的）。
    vm.stack.push(Value::Int(-1));
    vm.call_intrinsic(id, 1);
    vm.stack.push(Value::Int(700));
    vm.stack.push(Value::Int(-1));
    vm.call_intrinsic(id, 2);
    vm.stack.push(Value::Int(-99));
    vm.call_intrinsic(id, 1);
    let casts: Vec<(usize, u16)> = vm.events.iter().filter_map(|e| if let Event::BeginCasting { npc, shape } = e { Some((*npc, *shape)) } else { None }).collect();
    assert_eq!(casts, vec![(1, 859), (1, 700)]);
}
