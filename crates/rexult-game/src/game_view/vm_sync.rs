//! `WorldMap` 與 `Vm` 之間的雙向同步層：`push_items` / `pull_items` / `push_props` / `pull_props` / `sync_party` / `apply_usecode`。

use super::*;

impl GameView {
    pub(super) fn push_items(&mut self, cx: &mut Context<Self>) -> std::collections::HashMap<usize, Vec<rexult_data::vm::ItemEntry>> {
        let mut conts = std::collections::HashMap::new();
        let Ok(l) = &self.data else { return conts };
        let (inv, inv_paths) = flatten(&self.inventory);
        let mut npcs = Vec::new();
        let mut npc_lists = Vec::new();
        // 怪物也算：有的法術清的是牠們身上的東西。剛召喚出來、`equip_spawned` 還沒收的不能蓋掉。
        for (n, npc) in l.map.npcs.iter().enumerate().skip(1).filter(|(n, _)| !self.rt.conjured.contains(n)) {
            let (list, paths) = flatten(&npc.items);
            npcs.push((n, paths));
            npc_lists.push((n, list));
        }
        let mut cont_paths = std::collections::HashMap::new();
        for (k, &(ci, j, kind)) in self.session.iter().flat_map(|s| s.map.iter().enumerate()) {
            if kind == rexult_data::map::ObjKind::Npc {
                continue;
            }
            let Some(o) = l.map.objects.get(ci).and_then(|v| v.get(j)) else { continue };
            if let Some(items) = l.map.contents.get(&(o.tx, o.ty, o.tz, o.shape)) {
                let (list, paths) = flatten(items);
                conts.insert(k, list);
                cont_paths.insert(k, paths);
            }
        }
        let mut owned = std::collections::HashSet::new();
        owned.extend(owned_entries(&self.inventory, &inv_paths).into_iter().map(|at| (Ok(0), at)));
        for (n, paths) in &npcs {
            if let Some(npc) = l.map.npcs.get(*n) {
                owned.extend(owned_entries(&npc.items, paths).into_iter().map(|at| (Ok(*n), at)));
            }
        }
        for (&k, paths) in &cont_paths {
            let items = self.session.as_ref().and_then(|s| s.map.get(k)).and_then(|&(ci, j, _)| l.map.objects.get(ci)?.get(j)).and_then(|o| l.map.contents.get(&(o.tx, o.ty, o.tz, o.shape)));
            if let Some(items) = items {
                owned.extend(owned_entries(items, paths).into_iter().map(|at| (Err(k), at)));
            }
        }
        let born_female: std::collections::HashSet<usize> = l.map.npcs.iter().enumerate().filter(|(_, n)| n.female).map(|(i, _)| i).collect();
        let book = self.avatar_book().and_then(|i| i.circles).unwrap_or_default();
        self.rt.pushed = Some(Pushed { inv: inv_paths, npcs, conts: cont_paths, book });
        let worn = self.worn_by_all();
        let stones = self.data.as_ref().map_or_else(|_| Vec::new(), |l| l.map.virtue_stones.clone());
        let facts = self.data.as_ref().ok().map(|l| rexult_data::vm::WorldFacts {
            col: l.col.clone(),
            infos: l.shared_infos.clone(),
            weapons: l.shared_weapons.clone(),
            armor: l.shared_armor.clone(),
            immunity: l.immunity.clone(),
            weights: l.shared_weights.clone(),
            monsters: l.monsters.clone(),
        });
        // 先登記怪物，下面的清單才放得進去。
        self.sync_monsters(cx);
        self.talk.update(cx, |t, _| {
            t.set_item_owners(owned, born_female);
            if let Some(facts) = facts {
                t.set_facts(facts);
                t.seed_marks(&stones);
            }
            t.set_inventory(inv);
            t.set_worn(worn);
            t.set_npc_items(npc_lists);
            t.set_book(book);
        });
        conts
    }

    /// 執行後：把 VM 改過的清單套回（要在世界物件變更之前，容器的鍵還是舊的）。
    /// 回傳被拿掉、還沒有新主人的法術書內容。
    pub(super) fn pull_items(&mut self, objs: &[rexult_data::vm::WorldObj], cx: &mut Context<Self>) -> Vec<Extra> {
        let mut pool = Vec::new();
        // 被拿掉的世界容器：（`pool` 的第幾個, 它的內容在哪）。
        let mut emptied = Vec::new();
        let Some(pushed) = self.rt.pushed.take() else { return pool };
        // usecode 可能拿走了開著的袋子或它前面的東西：記下是哪種容器，套回後對不上就關掉。
        let shapes: Vec<(u32, u16)> = self.open.iter().filter(|o| !o.r.path.is_empty()).filter_map(|o| self.container_shape(&o.r).map(|s| (o.id, s))).collect();
        let inv = self.talk.read(cx).inventory();
        let book = self.talk.read(cx).book();
        let lifted = self.talk.update(cx, |t, _| t.take_lifted());
        let (conts, npc_items) = self.talk.update(cx, |t, _| t.take_items());
        let Ok(l) = &mut self.data else { return pool };
        // 世界裡被拿掉的東西身上的法術與 quality 先收下。
        for (k, _) in objs.iter().enumerate().filter(|(_, o)| o.removed) {
            let Some(&(ci, j, kind)) = self.session.as_ref().and_then(|s| s.map.get(k)) else { continue };
            if kind == rexult_data::map::ObjKind::Npc {
                continue; // 沒有對應世界物件的項目
            }
            let Some(old) = l.map.objects.get(ci).and_then(|v| v.get(j)) else { continue };
            let circles = if old.shape == BOOK_SHAPE { l.map.books.remove(&(old.tx, old.ty, old.tz, old.shape)) } else { None };
            let extra = Extra { shape: old.shape, quality: stored_quality(l.infos.get(old.shape).class, old.shape, old.quality), circles, ..Default::default() };
            let key = (old.tx, old.ty, old.tz, old.shape);
            let holds = l.map.contents.get(&key).is_some_and(|v| !v.is_empty());
            if holds {
                emptied.push((pool.len(), key));
            }
            if holds || !extra.is_empty() {
                pool.push(extra);
            }
        }
        // 背包、NPC、容器的清單一起套回（東西可能在任兩份之間移動）。
        enum Home {
            Inv,
            Npc(usize),
            Cont(ContainerKey),
        }
        let mut homes = Vec::new();
        let mut lists = Vec::new();
        if let Some(flat) = inv {
            homes.push(Home::Inv);
            lists.push(Synced { items: std::mem::take(&mut self.inventory), flat, paths: pushed.inv });
        }
        for (n, paths) in pushed.npcs {
            if let (Some(npc), Some(flat)) = (l.map.npcs.get_mut(n), npc_items.get(n)) {
                homes.push(Home::Npc(n));
                lists.push(Synced { items: std::mem::take(&mut npc.items), flat: flat.clone(), paths });
            }
        }
        let mut cont_paths = pushed.conts;
        for (k, flat) in conts {
            let key = match self.session.as_ref().and_then(|s| s.map.get(k)) {
                Some(&(ci, j, _)) => l.map.objects.get(ci).and_then(|v| v.get(j)).map(|o| (o.tx, o.ty, o.tz, o.shape)),
                // 這次才生出來的容器（還不在世界清單裡）：用它要放的位置認。
                None => objs.get(k).filter(|o| o.created && o.placed && !o.removed).map(|o| {
                    let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
                    (x, y, o.pos.2.clamp(0, 255) as u8, o.shape)
                }),
            };
            let Some(key) = key else { continue };
            homes.push(Home::Cont(key));
            lists.push(Synced { items: l.map.contents.remove(&key).unwrap_or_default(), flat, paths: cont_paths.remove(&k).unwrap_or_default() });
        }
        // 拿到地上的袋子和法術書，內容跟著走（要趁原清單還沒改）。
        for (k, owner, at) in lifted {
            let Some(o) = objs.get(k).filter(|o| o.placed && !o.removed) else { continue };
            let key = |k: usize| {
                let &(ci, j, _) = self.session.as_ref()?.map.get(k)?;
                l.map.objects.get(ci)?.get(j).map(|o| (o.tx, o.ty, o.tz, o.shape))
            };
            let from = homes.iter().position(|h| match (h, owner) {
                (Home::Inv, Ok(0)) => true,
                (Home::Npc(a), Ok(b)) => *a == b,
                (Home::Cont(a), Err(b)) => key(b) == Some(*a),
                _ => false,
            });
            let Some(item) = from.and_then(|h| lists.get(h)).and_then(|s| items::node(&s.items, s.paths.get(at)?)) else { continue };
            let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
            let to = (x, y, o.pos.2.clamp(0, 255) as u8, o.shape);
            if !item.children.is_empty() {
                l.map.contents.insert(to, item.children.clone());
            }
            if let Some(circles) = item.circles {
                l.map.books.insert(to, circles);
            }
        }
        for (i, key) in emptied {
            if let Some(e) = pool.get_mut(i) {
                e.from = homes.iter().position(|h| matches!(h, Home::Cont(k) if *k == key));
            }
        }
        apply_lists(&mut lists, &mut pool);
        // 能疊的是數量類（3）；鑰匙的那個欄位是編號，不能拆。
        let stackable = |s: u16| l.infos.get(s).class == 3 || s == KEY_SHAPE;
        for list in &mut lists {
            split_unstackable(&mut list.items, &stackable);
        }
        for (home, list) in homes.into_iter().zip(lists) {
            match home {
                Home::Inv => {
                    follow_reshaped(&mut self.worn, &self.inventory, &list.items);
                    self.inventory = list.items;
                }
                Home::Npc(n) => l.map.npcs[n].items = list.items,
                Home::Cont(key) => {
                    if list.items.is_empty() {
                        l.map.contents.remove(&key);
                    } else {
                        l.map.contents.insert(key, list.items);
                    }
                }
            }
        }
        for (id, shape) in shapes {
            if self.open.iter().find(|o| o.id == id).and_then(|o| self.container_shape(&o.r)) != Some(shape) {
                self.open.retain(|o| o.id != id);
            }
        }
        // 法術書內容只在 usecode 真的改過時寫回（它可能剛給了一本新的並把法術加進去）。
        if let Some(book) = book.filter(|b| *b != pushed.book) {
            if let Some(it) = self.avatar_book_mut() {
                it.circles = Some(book);
            }
        }
        pool
    }

    /// 讓 usecode 看得到、打得到蛋孵出的怪物。
    pub(super) fn sync_monsters(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let base = l.base_npcs;
        let monsters: Vec<rexult_data::vm::MonsterState> = l
            .map
            .npcs
            .iter()
            .skip(base)
            .map(|n| rexult_data::vm::MonsterState {
                shape: n.shape,
                alignment: n.alignment,
                // Exult 對 usecode 回報盤問中的衛兵在戰鬥行程。
                schedule: match n.action.unwrap_or(n.schedule_type) {
                    guards::ARREST => 0,
                    k => k,
                },
                pos: (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64),
                props: n.props,
                gone: n.unused,
            })
            .collect();
        self.talk.update(cx, |t, _| t.sync_monsters(base, &monsters));
    }

    pub(super) fn push_props(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let props: Vec<(usize, [i64; 10])> = l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num, n.props)).collect();
        let frames: Vec<u8> = l.map.npcs.iter().map(|n| n.frame).collect();
        self.talk.update(cx, |t, _| t.set_frames(&frames));
        let Ok(l) = &self.data else { return };
        let slot = self.slot;
        let scheduled: Vec<(usize, u8)> = l.map.npcs.iter().take(l.base_npcs).filter(|n| n.num > 0 && !n.follow).filter_map(|n| Some((n.num, n.kind_at(Some(slot))?))).collect();
        self.talk.update(cx, |t, _| t.set_scheduled(&scheduled));
        let walking: Vec<usize> = self.walks.iter().map(|w| w.npc).collect();
        self.talk.update(cx, |t, _| t.set_walking(&walking));
        let Ok(l) = &self.data else { return };
        let combat = self.combat;
        let now: Vec<(usize, u8, u8)> = l
            .map
            .npcs
            .iter()
            .take(l.base_npcs)
            .filter(|n| n.num > 0)
            .map(|n| {
                (
                    n.num,
                    if n.follow {
                        if combat {
                            0
                        } else {
                            31
                        }
                    } else {
                        n.action.unwrap_or(n.schedule_type)
                    },
                    n.alignment,
                )
            })
            .collect();
        let scene = rexult_data::vm::Scene {
            indoors: self.lift_cutoff != 255,
            gumps: !self.open.is_empty() || self.show_inventory,
            music: self.music.current.map_or(-1, |t| t as i64),
            busy_npcs: self.scripts.iter().filter_map(|r| r.npc()).collect(),
            busy_at: self.scripts.iter().filter_map(|r| r.object_at()).collect(),
            barges: self.data.as_ref().map_or_else(|_| Vec::new(), |l| l.map.barges.clone()),
            in_dungeon: self.avatar_in_dungeon(),
            owned: self.data.as_ref().map_or_else(|_| Default::default(), |l| l.map.owned.clone()),
        };
        self.sync_monsters(cx);
        let Ok(l) = &self.data else { return };
        let shapes: Vec<(usize, u16, bool)> = l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num, n.shape, l.map.polymorphed.contains_key(&n.num))).collect();
        self.talk.update(cx, |t, _| {
            t.set_shapes(&shapes);
            t.set_scene(scene);
            t.set_props(&props);
            t.set_schedules(&now);
            t.set_in_combat(combat);
        });
    }

    /// 執行後：把 VM 改過的屬性（生命、法力…）寫回；生命歸零的 NPC 倒下。
    pub(super) fn pull_props(&mut self, cx: &mut Context<Self>) {
        if let Some(female) = self.talk.update(cx, |t, _| t.take_sex_change()) {
            self.female = female;
            // 換身體中（變形）外形由劇情管。
            if let Ok(l) = &mut self.data {
                if let Some(a) = l.map.npcs.first_mut().filter(|a| matches!(a.shape, 721 | 989)) {
                    a.shape = if female { 989 } else { 721 };
                }
            }
        }
        let vp = self.talk.read(cx).props();
        let Ok(l) = &mut self.data else { return };
        let mut died = Vec::new();
        for n in l.map.npcs.iter_mut() {
            let Some(&p) = vp.get(n.num) else { continue };
            if p != n.props {
                n.props = p;
                if n.num != 0 && !n.unused && n.is_dying() {
                    died.push(n.num);
                }
            }
        }
        // 先讓 VM 知道，隊伍名單才不含死者；屍體等物品套回後再做。
        for &n in &died {
            self.talk.update(cx, |t, _| t.set_npc_flag(n, 4));
        }
        self.rt.deaths.extend(died);
    }

    /// 依 usecode 的隊伍旗標更新哪些 NPC 跟隨主角。
    pub(super) fn sync_party(&mut self, cx: &mut Context<Self>) {
        let party = self.talk.read(cx).party();
        let Ok(l) = &mut self.data else { return };
        for n in l.map.npcs.iter_mut().skip(1) {
            let f = party.contains(&{ n.num });
            // 入隊就不記仇了，免得隊友回頭打聖者。
            if f && !n.follow {
                (n.opponent, n.picked) = (None, None);
                // 入隊就不再是原地等待（Exult 改排跟隨 31）。
                n.schedule_type = 31;
            }
            if n.follow && !f {
                n.path.clear();
                n.path_goal = None;
                n.held = false;
                // 劇情在他離隊時另外指定的活動（例如原地等）照做，否則下次換時段回日程。
                n.action = (n.schedule_type != 31).then_some(n.schedule_type);
            }
            n.follow = f;
        }
    }

    /// usecode 給剛生出來的怪物的東西（勇者試煉的狼身上的鑰匙）接在牠自帶的裝備後面，改過的數值也補上。
    pub(super) fn equip_spawned(&mut self, cx: &mut Context<Self>) {
        let props = self.talk.read(cx).props();
        for num in std::mem::take(&mut self.rt.conjured) {
            let mut given = [Synced { items: Vec::new(), flat: self.talk.read(cx).npc_items(num), paths: Vec::new() }];
            apply_lists(&mut given, &mut Vec::new());
            let Ok(l) = &mut self.data else { return };
            if let (Some(n), [list]) = (l.map.npcs.get_mut(num), given) {
                n.items.extend(list.items);
                if let Some(&p) = props.get(num) {
                    n.props = p;
                }
            }
        }
    }

    pub(super) fn finish_object(&mut self, cx: &mut Context<Self>) {
        self.apply_usecode(cx);
        self.settle_deaths(cx);
    }

    pub(super) fn apply_usecode(&mut self, cx: &mut Context<Self>) {
        self.record_flags(cx);
        if let Some((t, rep)) = self.talk.update(cx, |t, _| t.take_music()) {
            self.music.play(t, rep);
        }
        if let Some(w) = self.talk.update(cx, |t, _| t.take_weather()) {
            self.weather = (w.clamp(0, 6) as u8, 15);
            self.dirty = true;
        }
        let w = self.weather.0 as i64;
        self.talk.update(cx, |t, _| t.put_weather(w));
        self.pull_props(cx);
        self.sync_party(cx);
        let mut scripts = self.talk.update(cx, |t, _| t.take_scripts());
        // 背包裡的物品沒有世界物件可播：趁快照還在先跑完（用掉、換影格）。
        if let Some(k) = self.session.as_ref().and_then(|s| s.inv.as_ref()).map(|i| i.2) {
            scripts.retain(|e| match e {
                rexult_data::vm::Event::Script { target: rexult_data::vm::ScriptTarget::Obj(i), ops, .. } if *i == k => {
                    // 它要說的話浮在聖者頭上。
                    for pair in ops.windows(2) {
                        if let [rexult_data::script::Cell::Int(0x52), rexult_data::script::Cell::Str(text)] = pair {
                            self.add_label(LabelAt::Npc(0), text.trim_matches(['@', ' ']).to_string());
                        }
                    }
                    self.talk.update(cx, |t, _| t.finish_script(k, ops.clone()));
                    false
                }
                _ => true,
            });
        }
        let objs = if self.session.is_some() { self.talk.update(cx, |t, _| t.take_world()) } else { Vec::new() };
        let mut extras = self.pull_items(&objs, cx);
        use rexult_data::map::FixedObject;
        let Some(sess) = self.session.take() else {
            // 純對話：沒有物件快照，只有 NPC 的 script。
            self.queue_scripts(scripts, &[], &[], false);
            self.equip_spawned(cx);
            return;
        };
        if let Some((root, path, k)) = sess.inv {
            // 清單裡的物品被用掉（removed）就少一件；否則同步它的影格。VM 可能已改過清單，位置不對就依 shape 找。
            if let (Some(o), Some(&(shape, frame, _))) = (objs.get(k), sess.inv_item.as_ref()) {
                let same = |i: &Item| i.shape == shape && i.frame == frame;
                let mine = root == Root::Inv;
                let items = self.list(&ContRef::top(root)).to_vec();
                let found = if node(&items, &path).is_some_and(same) { Some(path) } else { flatten(&items).1.into_iter().find(|p| node(&items, p).is_some_and(same)) };
                if let Some((&last, parent)) = found.as_deref().and_then(<[usize]>::split_last) {
                    let keeps_count = self.data.as_ref().is_ok_and(|l| l.infos.get(shape).class == 3) || shape == KEY_SHAPE;
                    let mut reshaped = None;
                    let mut gone = false;
                    if let Some(list) = self.list_of(&ContRef { root, path: parent.to_vec() }) {
                        if !o.removed {
                            // 只寫回這件物件本身被改過的欄位：usecode 可能另外經背包清單改了它。
                            let before = &sess.base[k];
                            if o.shape != before.shape {
                                let was = list[last].shape;
                                // 穿戴記錄指的是該外形的第一件。
                                if mine && parent.is_empty() && list.iter().position(|i| i.shape == was) == Some(last) {
                                    reshaped = Some((was, o.shape));
                                }
                                list[last].shape = o.shape;
                            }
                            if o.frame != before.frame {
                                list[last].frame = o.frame;
                            }
                            if !keeps_count && o.quality != before.quality {
                                list[last].quality = o.quality;
                            }
                        } else if units(shape, list[last].quantity) > 1 {
                            list[last].quantity -= 1;
                        } else {
                            list.remove(last);
                            gone = true;
                        }
                    }
                    if let Some((was, now)) = reshaped {
                        self.worn.iter_mut().filter(|w| w.1 == was).for_each(|w| w.1 = now);
                    }
                    if gone {
                        fix_open(&mut self.open, &ContRef { root, path: parent.to_vec() }, last);
                        if root == Root::Inv && parent.is_empty() {
                            self.worn.retain(|w| self.inventory.iter().any(|i| i.shape == w.1));
                        }
                    }
                    self.dirty |= !mine;
                }
            }
        }
        let Ok(l) = &mut self.data else { return };
        let mut remove: Vec<(usize, usize)> = Vec::new();
        let mut add: Vec<(usize, FixedObject)> = Vec::new();
        let mut col_from: Vec<FixedObject> = Vec::new();
        let mut col_to: Vec<FixedObject> = Vec::new();
        // 換了 shape 或位置的容器，內容物要跟著走。
        let mut moved: Vec<(ContainerKey, ContainerKey)> = Vec::new();
        let chunk_of = |x: u16, y: u16| (y as usize / 16) * 192 + x as usize / 16;
        for (k, o) in objs.iter().enumerate() {
            if k < sess.base.len() {
                let (ci, i, kind) = sess.map[k];
                if kind == rexult_data::map::ObjKind::Npc {
                    // 蛋這類沒有對應世界物件的項目：usecode 改了它的 quality（常拿來數次數）
                    // 或把它移除，要記到蛋上，下次觸發才接得上（魔法 gremlin 的蛋靠這個停下來）。
                    let b = &sess.base[k];
                    if o.quality != b.quality || o.removed {
                        let at = (b.pos.0, b.pos.1, b.pos.2);
                        let found =
                            l.map.eggs.iter().position(|g| (g.tx as i64, g.ty as i64, g.tz as i64, g.shape, g.frame) == (at.0, at.1, at.2, b.shape, b.frame) && g.data1 & 0xff == u16::from(b.quality));
                        if let Some(n) = found {
                            if o.removed {
                                l.map.remove_egg(n);
                                self.rt.traps.retain(|t| t.egg != n);
                            } else if let Some(g) = l.map.eggs.get_mut(n) {
                                g.changed = true;
                                g.data1 = (g.data1 & !0xff) | u16::from(o.quality);
                            }
                        }
                    }
                    continue;
                }
                if *o == sess.base[k] {
                    continue;
                }
                if o.removed {
                    remove.push((ci, i));
                    continue;
                }
                let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
                let new = FixedObject { kind, tx: x, ty: y, tz: o.pos.2.clamp(0, 255) as u8, shape: o.shape, frame: o.frame, quality: o.quality, temporary: o.temporary };
                if let Some(old) = l.map.objects[ci].get(i) {
                    moved.push(((old.tx, old.ty, old.tz, old.shape), (new.tx, new.ty, new.tz, new.shape)));
                }
                if chunk_of(x, y) == ci {
                    if let Some(old) = l.map.objects[ci].get(i).copied() {
                        col_from.push(old);
                        col_to.push(new);
                    }
                    l.map.objects[ci][i] = new;
                } else {
                    remove.push((ci, i));
                    add.push((chunk_of(x, y), new));
                }
            } else if o.created && o.placed && !o.removed {
                let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
                add.push((
                    chunk_of(x, y),
                    FixedObject { kind: rexult_data::map::ObjKind::Loose, tx: x, ty: y, tz: o.pos.2.clamp(0, 255) as u8, shape: o.shape, frame: o.frame, quality: o.quality, temporary: o.temporary },
                ));
            }
        }
        l.map.rekey_contents(&moved);
        scripts::retarget(&mut self.scripts, &mut self.calls, &mut self.item_calls, &moved);
        for o in &mut self.open {
            if let Root::World(key) = &mut o.r.root {
                if let Some(&(_, to)) = moved.iter().find(|m| m.0 == *key) {
                    *key = to;
                }
            }
        }
        // 劇情把開著的箱子鎖上了：關掉視窗。
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        self.open.retain(|o| !matches!(o.r.root, Root::World(k) if items::is_locked(kind, k.3)));
        remove.sort_unstable_by(|a, b| b.cmp(a));
        remove.dedup();
        for (ci, i) in remove {
            col_from.push(l.map.objects[ci].remove(i));
        }
        for (ci, o) in add {
            // 東西從清單移到地上：把法術與 quality 帶過去。
            let mut o = o;
            if let Some(k) = extras.iter().position(|e| e.shape == o.shape) {
                let e = extras.remove(k);
                if o.quality == 0 {
                    o.quality = e.quality;
                }
                if let Some(c) = e.circles {
                    l.map.books.entry((o.tx, o.ty, o.tz, o.shape)).or_insert(c);
                }
            }
            col_to.push(o);
            l.map.objects[ci].push(o);
        }
        // 世界變了：重算會擋路的東西（增量更新碰撞表，不必整張重建）。
        self.closed_doors = l.map.closed_door_tiles(&l.infos);
        if !col_from.is_empty() || !col_to.is_empty() {
            Arc::make_mut(&mut l.col).move_objects(&col_from, &col_to, &l.infos);
        }
        // 物件變更套用完才收 script：對象用世界裡的位置認。
        self.queue_scripts(scripts, &objs, &sess.map, sess.chained);
        self.equip_spawned(cx);
        self.dirty = true;
        cx.notify();
    }
}
