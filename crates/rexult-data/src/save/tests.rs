mod schedule_tests {
    use crate::save::*;
    use crate::state::ScheduleEntry;

    /// 地上和容器裡別人的東西讀檔後還是別人的。
    #[test]
    fn keeps_who_owns_what() {
        let mut map = WorldMap::default();
        map.owned.insert((10, 20, 1, 377));
        map.contents.insert((30, 40, 0, 802), vec![Item { owned: true, ..Item::new(377, 0, 1) }]);
        let mut data = SaveData { worn: Some(Vec::new()), monsters: Some(Vec::new()), world: Some(WorldState::default()), ..Default::default() };
        data.capture_world(&map);
        // 世界段接在好幾個可有可無的段落後面，全部要有才寫得出去。
        data.weather = Some((0, 0));
        data.npc_items = Some(Vec::new());
        data.inventory_tree = Some(Vec::new());
        data.name = Some(String::new());
        data.npc_props = Some(Vec::new());
        data.npc_places = Some(Vec::new());
        data.npc_schedules = Some(Vec::new());
        data.keyring = Some(Vec::new());
        data.polymorphs = Some(Vec::new());
        data.marks = Some(Vec::new());
        data.barges = Some(Vec::new());
        data.tasks = Some(Tasks::default());
        data.attack_modes = Some(Vec::new());
        let back = SaveData::from_bytes(&data.to_bytes()).unwrap_or_default();
        let mut fresh = WorldMap::default();
        back.apply_world(&mut fresh);
        assert_eq!(fresh.owned, map.owned);
        assert!(fresh.contents.values().flatten().all(|i| i.owned) && !fresh.contents.is_empty());
    }

    #[test]
    fn keeps_temporary_objects_temporary() {
        let at = |temporary| FixedObject { kind: ObjKind::Loose, tx: 7, ty: 8, tz: 0, shape: 895, frame: 1, quality: 0, temporary };
        let data = SaveData { objects: vec![at(true), at(false)], ..Default::default() };
        let back = SaveData::from_bytes(&data.to_bytes()).ok();
        assert_eq!(back.map(|b| b.objects), Some(data.objects));
    }

    #[test]
    fn keeps_story_state() {
        let world = WorldState {
            day: 3,
            timers: vec![(2, 75), (9, 1)],
            ids: vec![(0, 0, 0), (12, 7, -3)],
            owned: vec![(10, 20, 1, 377)],
            light: 40,
            ambient: true,
            combat: true,
            music: Some((12, true)),
            eggs: vec![(3, 2, 5)],
            stowed: vec![(1, 0), (4, 7)],
            foes: vec![(12, 0)],
            egg_data: vec![(3, 0x0203, 3)],
        };
        let data = SaveData {
            worn: Some(Vec::new()),
            monsters: Some(Vec::new()),
            weather: Some((0, 0)),
            npc_items: Some(Vec::new()),
            inventory_tree: Some(Vec::new()),
            books: Some(Vec::new()),
            name: Some(String::new()),
            npc_props: Some(Vec::new()),
            npc_places: Some(Vec::new()),
            npc_schedules: Some(Vec::new()),
            keyring: Some(Vec::new()),
            polymorphs: Some(Vec::new()),
            marks: Some(Vec::new()),
            barges: Some(Vec::new()),
            tasks: Some(Tasks::default()),
            attack_modes: Some(Vec::new()),
            world: Some(world.clone()),
            ..Default::default()
        };
        assert_eq!(SaveData::from_bytes(&data.to_bytes()).ok().and_then(|b| b.world), Some(world.clone()));
        // 舊版的世界段結尾少了「對手」「收起的東西」，更舊的連「改過的蛋」也沒有，照樣讀得回來。
        let none = SaveData { world: Some(WorldState { eggs: Vec::new(), stowed: Vec::new(), foes: Vec::new(), egg_data: Vec::new(), ..world.clone() }), ..data.clone() };
        for missing in [4, 8, 12, 16] {
            let mut bytes = none.to_bytes_v1();
            bytes.truncate(bytes.len() - missing);
            assert_eq!(SaveData::from_bytes(&bytes).ok().and_then(|b| b.world), none.world);
        }
        // 沒有這一段的舊存檔照樣讀得回來。
        let old = SaveData { world: None, ..data };
        assert_eq!(SaveData::from_bytes(&old.to_bytes()).ok().map(|b| b.world), Some(None));
    }

    #[test]
    fn notebook_round_trips() {
        let notes = vec![
            crate::notebook::Note { day: 3, hour: 13, minute: 5, at: (100, 200), flag: Some(27), text: "磨坊的線索".into() },
            crate::notebook::Note { day: 4, hour: 0, minute: 0, at: (1, 2), flag: None, text: "line1\nline2".into() },
        ];
        let saved = SaveData { notebook: Some(notes.clone()), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&saved.to_bytes()).ok().and_then(|b| b.notebook), Some(notes));
        assert_eq!(SaveData::from_bytes(&SaveData::default().to_bytes()).ok().and_then(|b| b.notebook), None);
    }

    #[test]
    fn the_halo_round_trips() {
        let marked = SaveData { protected: Some(3), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&marked.to_bytes()).ok().and_then(|b| b.protected), Some(3));
        assert_eq!(SaveData::from_bytes(&SaveData::default().to_bytes()).ok().and_then(|b| b.protected), None);
    }

    #[test]
    fn spell_bookmark_round_trips() {
        let marked = SaveData { spell_bookmark: Some(42), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&marked.to_bytes()).ok().and_then(|b| b.spell_bookmark), Some(42));
        assert_eq!(SaveData::from_bytes(&SaveData::default().to_bytes()).ok().and_then(|b| b.spell_bookmark), None);
        let bad = SaveData { spell_bookmark: Some(200), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&bad.to_bytes()).ok().and_then(|b| b.spell_bookmark), None);
    }

    #[test]
    fn keeps_replaced_schedules() {
        let data = SaveData {
            inventory_tree: Some(Vec::new()),
            npc_items: Some(Vec::new()),
            books: Some(Vec::new()),
            name: Some(String::new()),
            monsters: Some(Vec::new()),
            worn: Some(Vec::new()),
            weather: Some((0, 0)),
            attack_modes: Some(vec![(3, 7)]),
            npc_props: Some(Vec::new()),
            npc_places: Some(Vec::new()),
            npc_schedules: Some(vec![(2, vec![ScheduleEntry { slot: 0, kind: 10, tx: 607, ty: 2611 }])]),
            ..Default::default()
        };
        let back = SaveData::from_bytes(&data.to_bytes()).ok();
        assert_eq!(back.and_then(|b| b.npc_schedules), data.npc_schedules);
        // 鑰匙圈接在最後面；沒有它的舊存檔照樣讀得回來。
        let keyed = SaveData { keyring: Some(vec![3, 250]), ..data };
        assert_eq!(SaveData::from_bytes(&keyed.to_bytes()).ok().and_then(|b| b.keyring), Some(vec![3, 250]));
        let more = SaveData { polymorphs: Some(vec![(28, 500, 658)]), saved_pos: Some((719, 2608, 1)), ..keyed };
        let back = SaveData::from_bytes(&more.to_bytes()).ok();
        assert_eq!(back.map(|b| (b.polymorphs, b.saved_pos)), Some((more.polymorphs.clone(), more.saved_pos)));
        let marked = SaveData { saved_pos: None, marks: Some(vec![(3, (10, 20, 0))]), ..more };
        let back = SaveData::from_bytes(&marked.to_bytes()).ok();
        assert_eq!(back.map(|b| (b.saved_pos, b.marks)), Some((None, marked.marks.clone())));
        let script = SavedScript {
            target: SavedTarget::Obj { pos: (1, 2, 3), shape: 675 },
            wait: 4,
            ip: 1,
            no_halt: true,
            must_finish: false,
            ops: vec![crate::script::Cell::Int(-2), crate::script::Cell::Str("喂".into())],
        };
        let call = SavedCall { function: 0x634, at: (5, 6, 0), shape: 721, frame: 1, event: 1, npc: Some(0) };
        let timer = SavedScript { target: SavedTarget::Carried { owner: SavedOwner::Npc(3), shape: 607, frame: 4, quality: 0 }, ..script.clone() };
        let held = SavedScript { target: SavedTarget::Carried { owner: SavedOwner::Container { pos: (4, 5, 6), shape: 800 }, shape: 607, frame: 3, quality: 9 }, ..script.clone() };
        let busy = SaveData { barges: Some(Vec::new()), tasks: Some(Tasks { scripts: vec![script, timer, held], calls: vec![call] }), ..marked.clone() };
        let back = SaveData::from_bytes(&busy.to_bytes()).ok();
        assert_eq!(back.and_then(|b| b.tasks), busy.tasks);
        // 怪物行程接在最後；沒有那一段的舊存檔當成 0。
        let wolf = SavedMonster { shape: 537, frame: 2, pos: (3, 4, 0), alignment: 2, hp: 9, items: Vec::new(), activity: 12 };
        let armed = SaveData { monsters: Some(vec![wolf.clone()]), ..busy };
        let back = SaveData::from_bytes(&armed.to_bytes()).ok();
        assert_eq!(back.and_then(|b| b.attack_modes), Some(vec![(3, 7)]));
        let bytes_v1 = SaveData { attack_modes: None, ..armed }.to_bytes_v1();
        let back = SaveData::from_bytes(&bytes_v1).ok();
        assert_eq!(back.and_then(|b| b.monsters), Some(vec![wolf.clone()]));
        let old = SaveData::from_bytes(&bytes_v1[..bytes_v1.len() - 5]).ok();
        assert_eq!(old.and_then(|b| b.monsters), Some(vec![SavedMonster { activity: 0, ..wolf }]));
    }

    #[test]
    fn tlv_v2_sections_are_independent_and_skip_unknown() {
        let world = WorldState { day: 5, eggs: vec![(0, 3, 7)], egg_data: vec![(0, 0x0102, 1)], ..Default::default() };
        // 只設定 world 與 female，其餘 Optional 全為 None，在 RXSV2 仍必須完整保留。
        let sparse = SaveData { female: true, world: Some(world.clone()), ..Default::default() };
        let mut bytes = sparse.to_bytes();
        assert!(bytes.starts_with(b"RXSV2"));
        // 在結尾加上不認識的區段，讀檔必須安全略過。
        bytes.extend(0x9999u16.to_le_bytes());
        bytes.extend(3u32.to_le_bytes());
        bytes.extend([1u8, 2, 3]);
        let back = SaveData::from_bytes(&bytes).ok();
        assert_eq!(back.as_ref().map(|b| (b.female, &b.world)), Some((true, &Some(world))));
        // 確認 apply_world 也會還原 world.eggs 的 criteria 與 distance。
        let mut map = WorldMap::default();
        map.eggs.push(crate::egg::Egg {
            tx: 0,
            ty: 0,
            tz: 0,
            shape: 0,
            frame: 0,
            kind: 6,
            criteria: 0,
            distance: 0,
            prob: 0,
            nocturnal: false,
            once: false,
            hatched: false,
            auto_reset: false,
            data1: 0,
            data2: 0,
            data3: 0,
            area: (0, 0, 0, 0),
            removed: false,
            changed: false,
        });
        if let Some(b) = back {
            b.apply_world(&mut map);
        }
        assert_eq!((map.eggs[0].criteria, map.eggs[0].distance, map.eggs[0].data1), (3, 7, 0x0102));
    }

    #[test]
    fn apply_world_restores_modified_eggs_from_baseline() {
        let orig = crate::egg::Egg {
            tx: 10,
            ty: 20,
            tz: 0,
            shape: 275,
            frame: 0,
            kind: 5,
            criteria: 1,
            distance: 3,
            prob: 100,
            nocturnal: false,
            once: true,
            hatched: false,
            auto_reset: false,
            data1: 0x0400,
            data2: 0,
            data3: 0,
            area: (7, 17, 13, 23),
            removed: false,
            changed: false,
        };
        let mut map = WorldMap { eggs: vec![orig.clone()], base_eggs: vec![orig.clone()], ..Default::default() };
        // Simulate a script mutating and removing the egg after an earlier save.
        map.eggs[0].criteria = 7;
        map.eggs[0].distance = 12;
        map.eggs[0].data1 = 0x0999;
        map.eggs[0].once = false;
        map.eggs[0].removed = true;
        map.eggs[0].changed = true;
        map.eggs[0].hatched = true;
        let old_save = SaveData { world: Some(WorldState::default()), eggs_hatched: vec![false], ..Default::default() };
        old_save.apply_world(&mut map);
        let e = &map.eggs[0];
        assert_eq!((e.criteria, e.distance, e.data1, e.once, e.removed, e.changed, e.hatched), (1, 3, 0x0400, true, false, false, false));
    }

    #[test]
    fn fires_round_trip() {
        let fires = vec![(895, (100, 200), 420), (561, (300, 400), 40_000)];
        let sd = SaveData { fires: Some(fires.clone()), ..Default::default() };
        let bytes = sd.to_bytes();
        assert!(bytes.starts_with(b"RXSV2"));
        let back = SaveData::from_bytes(&bytes).ok();
        assert_eq!(back.and_then(|b| b.fires), Some(fires));
    }

    #[test]
    fn monster_extra_round_trip() {
        let extras = vec![
            SavedMonsterExtra { flags: (1 << 1) | (1 << 7), original_shape: Some(500), props: [12, 15, 10, 45, 8, 9, 10, 11, 12, 13] },
            SavedMonsterExtra { flags: 0, original_shape: None, props: [20, 10, 5, -3, 14, 0, 0, 0, 0, 0] },
        ];
        let sd = SaveData { monster_extra: Some(extras.clone()), ..Default::default() };
        let bytes = sd.to_bytes();
        assert!(bytes.starts_with(b"RXSV2"));
        let back = SaveData::from_bytes(&bytes).ok();
        assert_eq!(back.and_then(|b| b.monster_extra), Some(extras));
    }

    #[test]
    fn vm_statics_round_trip() {
        use crate::vm::Value;
        let global = vec![Value::Undef, Value::Int(-42), Value::Str("hello".into()), Value::Array(vec![Value::Int(1), Value::Ptr(3)])];
        let by_fn = vec![(0x401u32, vec![Value::Int(99), Value::Str("世界".into())])];
        let sd = SaveData { statics: Some((global.clone(), by_fn.clone())), ..Default::default() };
        let back = SaveData::from_bytes(&sd.to_bytes()).unwrap();
        assert_eq!(back.statics, Some((global, by_fn)));
    }
}
