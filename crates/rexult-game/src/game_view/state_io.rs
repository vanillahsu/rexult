//! 存檔與讀檔：`save_game`、`capture_state`、`load_game`、`apply_save`。

use super::*;

impl GameView {
    pub(super) fn save_game(&mut self, cx: &mut Context<Self>) {
        if self.choosing {
            return;
        }
        // 劇情播到一半的狀態（排著的 script、替身）不在存檔裡。
        // 觀看畫面（水晶球等）的收尾靠場上的臨時角色，存了讀回來會卡住。
        if self.frozen(cx) || self.rt.camera.is_some() || !self.walks.is_empty() {
            self.status = "劇情進行中，不能存檔".into();
            cx.notify();
            return;
        }
        if self.rt.dying.is_some() || self.napping.is_some() {
            self.status = "現在不能存檔".into();
            cx.notify();
            return;
        }
        if self.talking || self.session.is_some() {
            self.status = "對話或物件動作進行中，不能存檔".into();
            cx.notify();
            return;
        }
        let Some(sd) = self.capture_state(cx) else {
            self.status = "存檔失敗：usecode 沒載入".into();
            cx.notify();
            return;
        };
        let r = write_save_atomic(&self.save_path, &sd.to_bytes());
        self.status = match r {
            Ok(()) => format!("已存檔 → {}", self.save_path.display()).into(),
            Err(e) => format!("存檔失敗：{e}").into(),
        };
        cx.notify();
    }

    /// 目前遊戲狀態（存檔內容）。
    pub(super) fn capture_state(&mut self, cx: &mut Context<Self>) -> Option<rexult_data::save::SaveData> {
        use rexult_data::save::SaveData;
        if let Ok(l) = &mut self.data {
            l.map.put_down_carried();
        }
        let (gflags, mut npc_flags) = self.talk.update(cx, |t, _| t.export_state())?;
        let monster_extra: Vec<rexult_data::save::SavedMonsterExtra> = if let Ok(l) = &self.data {
            let extras = l
                .map
                .npcs
                .iter()
                .skip(l.base_npcs)
                .filter(|n| !n.unused && n.action != Some(guards::ARREST))
                .map(|n| rexult_data::save::SavedMonsterExtra { flags: npc_flags.get(n.num).copied().unwrap_or(n.flags), original_shape: l.map.polymorphed.get(&n.num).copied(), props: n.props })
                .collect();
            npc_flags.truncate(l.base_npcs);
            extras
        } else {
            Vec::new()
        };
        let Ok(l) = &self.data else { return None };
        let a = l.map.npcs.first()?;
        let mut sd = SaveData {
            clock: self.clock,
            avatar: (a.cur.0, a.cur.1, a.tz),
            facing: a.facing,
            inventory: self.inventory.iter().map(|i| (i.shape, i.frame, i.quantity)).collect(),
            inventory_tree: Some(self.inventory.clone()),
            gflags,
            npc_flags,
            worn: Some(self.worn.clone()),
            keyring: Some(self.talk.read(cx).keyring()),
            polymorphs: Some(l.map.polymorphed.iter().filter(|(&i, _)| i < l.base_npcs).filter_map(|(&i, &original)| l.map.npcs.get(i).map(|n| (n.num as u16, original, n.shape))).collect()),
            saved_pos: self.talk.read(cx).saved_pos(),
            marks: Some(self.talk.read(cx).marks()),
            barges: self.data.as_ref().ok().map(|l| l.map.barges.clone()),
            tasks: Some(self.saved_tasks()),
            weather: Some(self.weather),
            spell_bookmark: self.spell_bookmark,
            protected: l.map.npcs.iter().find(|n| n.protected && !n.unused).map(|n| n.num as u16),
            notebook: Some(self.notebook.notes.clone()),
            statics: Some(self.talk.read(cx).statics()),
            fires: (!self.rt.fires.is_empty()).then(|| self.rt.fires.clone()),
            monster_extra: (!monster_extra.is_empty()).then_some(monster_extra),
            attack_modes: Some(l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num as u16, self.talk.read(cx).attack_mode(n.num))).filter(|m| m.1 != 0).collect()),
            female: self.female,
            name: l.map.npcs.first().map(|a| a.name.clone()),
            npc_items: Some(l.map.npcs.iter().take(l.base_npcs).filter(|n| n.num > 0).map(|n| (n.num as u16, n.items.clone())).collect()),
            monsters: Some(
                l.map
                    .npcs
                    .iter()
                    .skip(l.base_npcs)
                    // 盤問中的衛兵是臨時的（Exult 同樣不存）。
                    .filter(|n| !n.unused && n.action != Some(guards::ARREST))
                    .map(|n| rexult_data::save::SavedMonster {
                        shape: n.shape,
                        frame: n.frame,
                        pos: (n.cur.0, n.cur.1, n.tz),
                        alignment: n.alignment,
                        hp: n.props[3] as i32,
                        items: n.items.clone(),
                        activity: n.schedule_type,
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        sd.npc_props = Some(l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num as u16, n.props)).collect());
        sd.npc_schedules = Some(l.map.rescheduled.keys().filter_map(|&i| l.map.npcs.get(i).map(|n| (n.num as u16, n.schedule.clone()))).collect());
        let talk = self.talk.read(cx);
        sd.world = Some(rexult_data::save::WorldState {
            eggs: Vec::new(),
            stowed: l
                .map
                .npcs
                .iter()
                .take(l.base_npcs)
                .filter(|n| n.num > 0)
                .flat_map(|n| n.items.iter().enumerate().filter(|(_, i)| i.stowed).filter_map(|(k, _)| Some((n.num as u16, u16::try_from(k).ok()?))))
                .collect(),
            day: self.day,
            timers: talk.timers(),
            ids: talk.npc_ids(l.base_npcs),
            owned: Vec::new(),
            egg_data: Vec::new(),
            foes: l
                .map
                .npcs
                .iter()
                .take(l.base_npcs)
                .filter(|n| n.num > 0 && !n.unused)
                // 怪物讀檔後編號會變，只記原版的人（含聖者）。
                .filter_map(|n| Some((n.num as u16, u16::try_from(n.opponent.filter(|&t| t < l.base_npcs)?).ok()?)))
                .collect(),
            light: self.light,
            ambient: self.ambient,
            combat: self.combat,
            music: self.music.current.and_then(|t| u16::try_from(t).ok()).map(|t| (t, self.music.repeat)),
        });
        sd.npc_places = Some(
            l.map
                .npcs
                .iter()
                .take(l.base_npcs)
                .filter(|n| n.num > 0)
                .map(|n| rexult_data::save::SavedPlace { num: n.num as u16, pos: (n.cur.0, n.cur.1, n.tz), kind: n.action.unwrap_or(n.schedule_type), alignment: n.alignment, held: n.held })
                .collect(),
        );
        sd.capture_world(&l.map);
        Some(sd)
    }

    /// 讀取存檔並還原世界。
    pub(super) fn load_game(&mut self, cx: &mut Context<Self>) {
        use rexult_data::save::SaveData;
        let sd = match std::fs::read(&self.save_path).map_err(|e| e.to_string()).and_then(|b| SaveData::from_bytes(&b).map_err(|e| e.to_string())) {
            Ok(sd) => sd,
            Err(e) => {
                self.status = format!("讀檔失敗：{e}").into();
                cx.notify();
                return;
            }
        };
        self.apply_save(sd, cx);
        self.status = "已讀檔".into();
        cx.notify();
    }

    /// 把存檔內容套到目前的世界。
    pub(super) fn apply_save(&mut self, sd: rexult_data::save::SaveData, cx: &mut Context<Self>) {
        // 從主選單直接讀檔時先留存初始世界作為「重新開始」的起點，並保留存檔的角色性別與名字。
        if self.opening.is_none() {
            if self.choosing {
                self.opening_needs_setup = true;
            }
            self.opening = self.capture_state(cx).map(|mut s| {
                s.tasks = None;
                if self.choosing {
                    s.female = sd.female;
                    s.name.clone_from(&sd.name);
                }
                s
            });
        }
        self.rt = WorldRuntime::default();
        self.fainted = false;
        self.fade = Default::default();
        self.get_up();
        self.guards_wanted = false;
        self.theft = Default::default();
        self.moves.clear();
        self.runs.clear();
        self.walks.clear();
        self.effects.clear();
        self.restart = false;
        // 讀得到存檔才丟掉正在播的 script；NPC 解除控制。
        self.scripts.clear();
        self.calls.clear();
        self.item_calls.clear();
        self.rt.specials.clear();
        self.rt.fires.clear();
        self.rt.auto = Default::default();
        self.mark_scripted();
        let Ok(l) = &mut self.data else { return };
        sd.apply_world(&mut l.map);
        if self.is_si {
            l.map.fix_silver_seed_lever();
        }
        for &(egg, criteria, distance) in sd.world.iter().flat_map(|w| &w.eggs) {
            if let Some(g) = l.map.eggs.get_mut(egg as usize) {
                g.set(criteria, distance, &l.infos);
            }
        }
        l.map.npcs.truncate(l.base_npcs);
        self.rt.pending_attacks.clear();
        l.map.cargo = None;
        match &sd.barges {
            Some(barges) => l.map.barges = barges.clone(),
            // 舊存檔沒記船：至少不要停在行進中。
            None => l.map.barges.iter_mut().for_each(|b| b.moving = false),
        }
        (self.light, self.ambient, self.rt.time_stop, self.rt.camera) = (0, false, 0, None);
        self.cache_center = None;
        self.rt.wizard_eye = 0;
        self.opened_doors.clear();
        self.rt.telekinesis = None;
        l.map.npcs.iter_mut().for_each(|n| n.opponent = None);
        l.map.restore_shapes();
        for &(num, original, now) in sd.polymorphs.iter().flatten() {
            let i = num as usize;
            if let Some(n) = l.map.npcs.get_mut(i) {
                n.shape = original;
                l.map.polymorph(i, now);
            }
        }
        l.map.restore_schedules();
        for (num, list) in sd.npc_schedules.iter().flatten() {
            l.map.reschedule(*num as usize, list.clone());
        }
        let mut roamers = Vec::new();
        let mut monster_flags = Vec::new();
        for (idx, m) in sd.monsters.iter().flatten().enumerate() {
            let info = l.monsters.get(&m.shape).copied().unwrap_or_default();
            let name = l.names.get(m.shape as usize).map(|n| display_name(n, 1)).unwrap_or_default();
            let n = l.map.spawn_monster(name, m.shape, m.frame, m.pos, m.alignment, &info);
            l.map.npcs[n].props[3] = m.hp as i64;
            l.map.npcs[n].items = m.items.clone();
            let extra = sd.monster_extra.as_ref().and_then(|v| v.get(idx));
            if let Some(ex) = extra {
                l.map.npcs[n].props = ex.props;
                l.map.npcs[n].flags = ex.flags;
                if let Some(orig) = ex.original_shape {
                    l.map.polymorphed.insert(n, orig);
                }
                monster_flags.push(ex.flags);
            } else {
                monster_flags.push(l.map.npcs[n].flags);
            }
            roamers.push((n, m.activity));
        }
        self.clock = sd.clock % 1440;
        self.slot = (self.clock / 180) as u8;
        self.hour = (self.clock / 60) as u8;
        restore_base_npcs(&mut l.map.npcs[..l.base_npcs], &l.base_npcs_state, &sd.npc_flags);
        l.map.place_npcs(Some(self.slot));
        // 要放在 `place_npcs` 之後：它會清掉沒有日程表的 NPC 的行程。
        for (n, activity) in roamers {
            let r = &l.renderer;
            if let Some(n) = l.map.npcs.get_mut(n) {
                n.schedule_type = activity;
                if rexult_data::state::moves_about(activity) {
                    n.set_activity(activity, &|s, f| r.has_frame(s, f));
                }
            }
        }
        if let Some(a) = l.map.npcs.first_mut() {
            a.cur = (sd.avatar.0, sd.avatar.1);
            a.tz = sd.avatar.2;
            a.facing = sd.facing;
            let r = &l.renderer;
            a.stand(&|s, f| r.has_frame(s, f));
        }
        for p in sd.npc_places.iter().flatten() {
            let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == p.num as usize) else { continue };
            n.alignment = p.alignment;
            // 隊友照存檔時的位置站著，不回日程位置再走一趟（走的途中可能爬到別的高度）；
            // 同步還原 schedule_type = 31，讓後續 settle_heights 仍認定為隊友（只往下找高度）。
            if p.kind == 31 && !p.held {
                n.cur = (p.pos.0, p.pos.1);
                n.tz = p.pos.2;
                n.schedule_type = 31;
                n.path.clear();
                n.path_goal = None;
            }
            if p.held {
                n.cur = (p.pos.0, p.pos.1);
                n.tz = p.pos.2;
                n.schedule_type = p.kind;
                n.action = Some(p.kind);
                n.hold();
            }
        }
        // 打到一半的人留在原地接著打，不回日程上的位置。
        for &(num, foe) in sd.world.iter().flat_map(|w| &w.foes) {
            let place = sd.npc_places.iter().flatten().find(|p| p.num == num);
            if let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == usize::from(num)) {
                n.opponent = Some(foe.into());
                if let Some(p) = place {
                    (n.cur, n.tz) = ((p.pos.0, p.pos.1), p.pos.2);
                    n.path.clear();
                    n.path_goal = None;
                }
            }
        }
        let r = &l.renderer;
        l.map.apply_poses(&|s, f| r.has_frame(s, f));
        l.map.sync_npc_objects();
        l.col = Arc::new(l.col.rebuild_solid(&l.map, &l.infos));
        // 還在做存檔時那件事的人（行程沒變）站回存檔時的位置，不要被日程資料的高度丟到別處
        // （日程表的座標沒有可靠的高度，蛇島小屋裡的兩位同伴會被放到屋頂）。腳下站不住的格子不採用。
        for p in sd.npc_places.iter().flatten() {
            let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == p.num as usize) else { continue };
            let (x, y, z) = (i32::from(p.pos.0), i32::from(p.pos.1), i32::from(p.pos.2));
            if n.unused || n.monster || n.held || p.kind != n.action.unwrap_or(n.schedule_type) || (n.cur, n.tz) == ((p.pos.0, p.pos.1), p.pos.2) {
                continue;
            }
            if l.col.lift_at(x, y, z, 3) == Some(z) {
                n.cur = (p.pos.0, p.pos.1);
                n.tz = p.pos.2;
                n.path.clear();
                n.path_goal = None;
            }
        }
        l.map.settle_heights(&l.col);
        self.closed_doors = l.map.closed_door_tiles(&l.infos);
        self.inventory = sd.inventory_tree.clone().unwrap_or_else(|| sd.inventory.iter().map(|&(s, f, q)| Item::new(s, f, q)).collect());
        self.was_worn.clear();
        self.worn_seen = None;
        match &sd.worn {
            Some(w) => {
                self.worn = w.clone();
            }
            None => self.auto_equip(),
        }
        self.weather = sd.weather.unwrap_or((0, 0));
        self.spell_bookmark = sd.spell_bookmark;
        if let Ok(l) = &mut self.data {
            for n in l.map.npcs.iter_mut() {
                n.protected = sd.protected.is_some_and(|p| usize::from(p) == n.num) && !n.unused;
            }
        }
        self.notebook.notes = sd.notebook.clone().unwrap_or_default();
        self.notes_new = false;
        self.spell_page = self.spell_bookmark.map_or(0, |b| usize::from(b / 8));
        let modes = sd.attack_modes.clone().unwrap_or_default();
        let count = match &self.data {
            Ok(l) => l.base_npcs,
            Err(_) => 0,
        };
        for num in 0..count {
            let mode = modes.iter().find(|m| usize::from(m.0) == num).map_or(0, |m| m.1);
            self.set_mode(num, mode, cx);
        }
        // 舊存檔沒有這些：燈是暗的、第 0 天、戰鬥和音樂照舊。
        let world = sd.world.clone().unwrap_or_default();
        self.day = world.day;
        if sd.world.is_some() {
            (self.light, self.ambient, self.combat) = (world.light, world.ambient, world.combat);
            // 存檔時正在放交戰曲（危險、挨打）的話，讀回來沒有戰鬥也沒有人會把它關掉：改放主角附近的曲子。
            let fighting = |track: u16| (10..=12).any(|t| i64::from(track) == if self.is_si { t - 9 } else { t });
            match world.music {
                Some((track, _)) if fighting(track) => self.play_area_music(),
                Some((track, repeat)) => self.music.play(i64::from(track), repeat),
                None => self.music.play(255, false),
            }
        }
        // 要在 `push_props` 之前寫回，usecode 虛擬機才拿得到。
        if let (Some(props), Ok(l)) = (&sd.npc_props, &mut self.data) {
            for &(num, p) in props {
                if let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == num as usize) {
                    n.props = p;
                }
            }
        }
        if let (Some(ni), Ok(l)) = (&sd.npc_items, &mut self.data) {
            for (num, items) in ni {
                if let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == *num as usize) {
                    n.items = items.clone();
                }
            }
        }
        if let (Some(world), Ok(l)) = (&sd.world, &mut self.data) {
            for &(num, at) in &world.stowed {
                if let Some(it) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == usize::from(num)).and_then(|n| n.items.get_mut(usize::from(at))) {
                    it.stowed = true;
                }
            }
        }
        self.path.clear();
        self.pending_eggs.clear();
        self.session = None;
        self.talking = false;
        self.split = None;
        self.rt = WorldRuntime::default();
        if let Some(fires) = &sd.fires {
            self.rt.fires.clone_from(fires);
        }
        self.walks.clear();
        self.moves.clear();
        self.runs.clear();
        self.forget_gore();
        self.hurt = Default::default();
        self.sounds.clear();
        self.music.hush_ambient();
        self.errands = Default::default();
        self.ending = None;
        self.close_all();
        self.win_off.clear();
        let base = match &self.data {
            Ok(l) => l.base_npcs,
            Err(_) => return,
        };
        let entombed = self.data.as_ref().map(|l| l.map.entombed_owners()).unwrap_or_default();
        self.talk.update(cx, |t, _| {
            t.reset_interaction();
            t.forget_monsters(base);
            if sd.monster_extra.is_some() && !monster_flags.is_empty() {
                let mut all_flags = sd.npc_flags.clone();
                if all_flags.len() < base {
                    all_flags.resize(base, 0);
                }
                all_flags.extend(monster_flags);
                t.import_state(&sd.gflags, &all_flags);
            } else {
                // 舊存檔沒有 monster_extra：只取前 base 個，避免殘留的怪物旗標套到重編後的怪物上。
                let keep = sd.npc_flags.len().min(base);
                t.import_state(&sd.gflags, &sd.npc_flags[..keep]);
            }
            // 屍體還躺在石棺裡的人，舊存檔裡沒標死亡：補上。
            entombed.iter().for_each(|&n| t.set_npc_flag(n, 4));
            t.set_keyring(sd.keyring.as_deref().unwrap_or_default());
            t.set_saved_pos(sd.saved_pos);
            // 舊存檔沒有記號：沿用原版資料裡的。
            if let Some(marks) = &sd.marks {
                t.set_marks(marks);
            }
            t.restore_story(&world.timers, &world.ids);
            let empty_statics = rexult_data::vm::SavedStatics::default();
            t.restore_statics(sd.statics.as_ref().unwrap_or(&empty_statics));
            // 定身中不能存檔，帶著這個旗標的只有舊版存的檔（當時沒照做）：清掉才走得動。
            t.clear_npc_flag(0, DONT_MOVE);
        });
        if let Ok(l) = &mut self.data {
            l.map.duel_swings.clear();
            l.map.practice.clear();
            l.map.breakoff.clear();
            l.map.bell_calls.clear();
            l.map.waiters.clear();
            l.map.meals.clear();
            l.map.desks.clear();
            l.map.eats.clear();
            for (i, n) in l.map.npcs.iter_mut().enumerate().take(base).skip(1) {
                let Some(&flags) = sd.npc_flags.get(i) else { continue };
                // 和目前不同的，就是遊戲中死掉（或存檔後才死掉）的人。
                if (flags & (1 << 4) != 0) != (n.flags & (1 << 4) != 0) {
                    n.unused = flags & (1 << 4) != 0;
                    n.flags ^= 1 << 4;
                }
            }
            l.map.sync_npc_objects();
        }
        self.restore_tasks(sd.tasks.as_ref());
        self.drag = None;
        if std::mem::take(&mut self.choosing) {
            self.play_area_music();
        }
        if sd.books.is_none() {
            if let (Some(c), Some(it)) = (self.default_book, self.avatar_book_mut()) {
                it.circles.get_or_insert(c);
            }
        }
        self.tell_day(cx);
        self.set_gender(sd.female, cx);
        if let Some(name) = &sd.name {
            self.set_name(name, cx);
        }
        self.push_props(cx);
        self.sync_party(cx);
        self.dirty = true;
        cx.notify();
    }
}

/// 原子寫入存檔：先驗證並輪替有效備份，再寫同目錄暫存檔並 `rename` 取代主檔。
fn write_save_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    rotate_backup(path)?;
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// 讀檔時先還原各基礎 NPC 的 `(follow, schedule_type)`，若已在隊伍旗標中則同步設 `follow = true` 與 `schedule_type = 31`。
fn restore_base_npcs(npcs: &mut [rexult_data::state::Npc], base: &[(bool, u8)], npc_flags: &[u64]) {
    for (i, (n, &(follow, schedule_type))) in npcs.iter_mut().zip(base).enumerate() {
        let in_party = i > 0 && npc_flags.get(i).is_some_and(|&f| f >> rexult_data::vm::FLAG_IN_PARTY & 1 != 0);
        if in_party {
            n.follow = true;
            n.schedule_type = 31;
        } else {
            n.follow = follow && npc_flags.get(i).is_none();
            n.schedule_type = schedule_type;
        }
    }
}

/// 覆寫存檔前先保留上一份**可正常解析**的備份（`<path>.bak`），避免壞檔蓋掉好備份。
fn rotate_backup(path: &std::path::Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let existing = std::fs::read(path)?;
    if rexult_data::save::SaveData::from_bytes(&existing).is_err() {
        return Ok(());
    }
    let mut bak = path.as_os_str().to_os_string();
    bak.push(".bak");
    std::fs::copy(path, std::path::PathBuf::from(bak))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{rotate_backup, write_save_atomic};
    use rexult_data::save::SaveData;

    #[test]
    fn rotate_backup_preserves_valid_save_and_skips_corrupt() {
        let dir = std::env::temp_dir().join(format!("rexult-save-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let save = dir.join("si.sav");
        let bak = dir.join("si.sav.bak");
        let good = SaveData::default().to_bytes();
        assert!(write_save_atomic(&save, &good).is_ok());
        assert!(!bak.exists());
        // 第二次寫入時，既有的有效存檔會備份至 .bak。
        let good2 = SaveData { female: true, ..Default::default() }.to_bytes();
        assert!(write_save_atomic(&save, &good2).is_ok());
        assert_eq!(std::fs::read(&bak).ok().as_deref(), Some(good.as_slice()));
        // 若主檔損毀，輪替備份不可用壞檔覆蓋既有的好備份。
        let _ = std::fs::write(&save, b"truncated-corrupt");
        assert!(rotate_backup(&save).is_ok());
        assert_eq!(std::fs::read(&bak).ok().as_deref(), Some(good.as_slice()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_base_npcs_keeps_companion_schedule_31_across_repeated_loads() {
        let mut map = rexult_data::map::WorldMap::default();
        let info = rexult_data::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (0, 0, 0), 0, &info);
        map.spawn_monster(String::new(), 400, 0, (1, 1, 0), 0, &info);
        map.npcs[1].follow = false;
        map.npcs[1].schedule_type = 15;
        let base = vec![(false, 0), (false, 15)];
        let flags = vec![0u64, 1 << rexult_data::vm::FLAG_IN_PARTY];
        super::restore_base_npcs(&mut map.npcs, &base, &flags);
        assert!(map.npcs[1].follow);
        assert_eq!(map.npcs[1].schedule_type, 31);
        // 模擬第二次連續讀同一份檔。
        super::restore_base_npcs(&mut map.npcs, &base, &flags);
        assert!(map.npcs[1].follow);
        assert_eq!(map.npcs[1].schedule_type, 31);
    }

    #[gpui_kit::test]
    fn spawned_monster_flags_survive_capture_apply_sync_capture(cx: &mut gpui_kit::TestAppContext) {
        let dir = "/Library/Application Support/Exult/blackgate";
        let Ok(game) = rexult_data::game::GameDir::detect(dir, None) else { return };
        crate::audio::SILENT.store(true, std::sync::atomic::Ordering::Relaxed);
        crate::clock::use_virtual();
        cx.update(gpui_kit::init);
        let (view, vcx) = cx.add_window_view(|window, cx| super::GameView::new(&game, window, cx));
        let flag = 8u32; // POISONED
        let saved_bytes = view.update(vcx, |t, cx| {
            t.ending = None;
            t.start_game(false, cx);
            let m = {
                let Ok(l) = &mut t.data else { return None };
                let info = l.monsters.get(&500).copied().unwrap_or_default();
                let pos = (l.map.npcs[0].cur.0, l.map.npcs[0].cur.1, l.map.npcs[0].tz);
                l.map.spawn_monster("test".into(), 500, 0, pos, 2, &info)
            };
            t.push_items(cx);
            t.talk.update(cx, |tv, _| tv.set_npc_flag(m, flag));
            if let Ok(l) = &mut t.data {
                l.map.npcs[m].flags |= 1 << flag;
            }
            let sd = t.capture_state(cx)?;
            let ex = sd.monster_extra.as_ref()?.last()?;
            assert!(ex.flags & (1 << flag) != 0, "expected flag before save, got {:#x}", ex.flags);
            Some(sd.to_bytes())
        });
        let Some(bytes) = saved_bytes else {
            panic!("failed to capture initial save");
        };
        let sd = SaveData::from_bytes(&bytes).expect("parse save");
        let after_flags = view.update(vcx, |t, cx| {
            t.apply_save(sd, cx);
            t.push_items(cx);
            let sd2 = t.capture_state(cx).expect("capture after reload");
            sd2.monster_extra.expect("monster_extra after reload").last().expect("last monster").flags
        });
        assert!(after_flags & (1 << flag) != 0, "expected monster flag {flag} to survive apply_save + sync_monsters + capture_state, got {after_flags:#x}");
    }

    #[gpui_kit::test]
    fn legacy_save_without_monster_extra_ignores_extra_npc_flags(cx: &mut gpui_kit::TestAppContext) {
        let dir = "/Library/Application Support/Exult/blackgate";
        let Ok(game) = rexult_data::game::GameDir::detect(dir, None) else { return };
        crate::audio::SILENT.store(true, std::sync::atomic::Ordering::Relaxed);
        crate::clock::use_virtual();
        cx.update(gpui_kit::init);
        let (view, vcx) = cx.add_window_view(|window, cx| super::GameView::new(&game, window, cx));
        let flag = 8u32; // POISONED
        let after_flags = view.update(vcx, |t, cx| {
            t.ending = None;
            t.start_game(false, cx);
            let (base, m) = {
                let Ok(l) = &mut t.data else { panic!("no data") };
                let info = l.monsters.get(&500).copied().unwrap_or_default();
                let pos = (l.map.npcs[0].cur.0, l.map.npcs[0].cur.1, l.map.npcs[0].tz);
                let m = l.map.spawn_monster("legacy".into(), 500, 0, pos, 2, &info);
                (l.base_npcs, m)
            };
            let mut sd = t.capture_state(cx).expect("capture legacy save");
            // 模擬 0fa7c3b 之前的存檔：沒有 monster_extra，但 npc_flags 長度超過 base。
            sd.monster_extra = None;
            if sd.npc_flags.len() <= m {
                sd.npc_flags.resize(m + 1, 0);
            }
            assert!(sd.npc_flags.len() > base);
            sd.npc_flags[m] |= 1 << flag;
            t.apply_save(sd, cx);
            t.push_items(cx);
            let sd2 = t.capture_state(cx).expect("capture after reload");
            sd2.monster_extra.expect("monster_extra after reload").last().expect("last monster").flags
        });
        assert!(after_flags & (1 << flag) == 0, "legacy save without monster_extra must not leak extra npc_flags onto monsters, got {after_flags:#x}");
    }
}
