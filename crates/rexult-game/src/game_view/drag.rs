//! 容器存取、穿戴與物品拖放（`open_bag`、`drag_move`、`drag_end`、`drop_spot`、`drop_drag`）。

use super::*;

impl GameView {
    pub(super) fn locked(&self, shape: u16) -> bool {
        items::is_locked(if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate }, shape)
    }

    pub(super) fn is_container(&self, shape: u16) -> bool {
        self.data.as_ref().is_ok_and(|l| l.infos.get(shape).class == 6)
    }

    /// 背包視窗列出的東西：`shown`（已穿在主角身上的）、隱藏物件與主背包本身除外。
    pub(super) fn pack_list(&self, shown: &std::collections::HashSet<usize>) -> Vec<usize> {
        let top = ContRef::top(Root::Inv);
        (0..self.inventory.len()).filter(|&n| !shown.contains(&n) && !is_hidden(self.inventory[n].shape) && !self.is_main_pack(&top, n)).collect()
    }

    /// 工具列上的背包件數。
    pub(super) fn pack_count(&self) -> usize {
        let worn = self.worn.iter().filter_map(|&(_, sh)| self.inventory.iter().position(|i| i.shape == sh)).collect();
        self.pack_list(&worn).len()
    }

    /// 主角或隊友身上第一個背包（801）：它的內容在開局時已提到最上層。
    pub(super) fn is_main_pack(&self, r: &ContRef, n: usize) -> bool {
        r.path.is_empty() && !matches!(r.root, Root::World(_)) && self.list(r).iter().position(|i| i.shape == 801) == Some(n) && self.list(r)[n].children.is_empty()
    }

    pub(super) fn list(&self, r: &ContRef) -> &[Item] {
        let root: &[Item] = match (&r.root, &self.data) {
            (Root::Inv, _) => &self.inventory,
            (Root::Npc(n), Ok(l)) => l.map.npcs.iter().find(|x| x.num == *n).map_or(&[][..], |x| &x.items),
            (Root::World(k), Ok(l)) => l.map.contents.get(k).map_or(&[][..], |v| v),
            _ => &[],
        };
        items::list(root, &r.path).unwrap_or(&[])
    }

    pub(super) fn list_of(&mut self, r: &ContRef) -> Option<&mut Vec<Item>> {
        let root = match (&r.root, &mut self.data) {
            (Root::Inv, _) => &mut self.inventory,
            (Root::Npc(n), Ok(l)) => &mut l.map.npcs.iter_mut().find(|x| x.num == *n)?.items,
            (Root::World(k), Ok(l)) => l.map.contents.entry(*k).or_default(),
            _ => return None,
        };
        list_mut(root, &r.path)
    }

    /// 清單 `r` 本身是哪個容器（背包與 NPC 身上的最上層不是容器）。
    pub(super) fn container_shape(&self, r: &ContRef) -> Option<u16> {
        match r.path.split_last() {
            Some((&n, parent)) => self.list(&ContRef { root: r.root, path: parent.to_vec() }).get(n).map(|i| i.shape),
            None => match r.root {
                Root::World(k) => Some(k.3),
                _ => None,
            },
        }
    }

    /// 從清單拿走第 `n` 件；開著的袋子路徑跟著調整。
    pub(super) fn take_item(&mut self, r: &ContRef, n: usize) -> Option<Item> {
        let list = self.list_of(r)?;
        if n >= list.len() {
            return None;
        }
        let it = list.remove(n);
        fix_open(&mut self.open, r, n);
        if r.root == Root::Inv && r.path.is_empty() && !self.inventory.iter().any(|i| i.shape == it.shape) {
            self.worn.retain(|w| w.1 != it.shape);
        }
        if let (Root::World(k), Ok(l)) = (&r.root, &mut self.data) {
            if l.map.contents.get(k).is_some_and(|v| v.is_empty()) {
                l.map.contents.remove(k);
            }
        }
        Some(it)
    }

    pub(super) fn open_bag(&mut self, r: ContRef, cx: &mut Context<Self>) {
        if let Some((&n, parent)) = r.path.split_last() {
            if self.is_main_pack(&ContRef { root: r.root, path: parent.to_vec() }, n) {
                self.status = "背包裡的東西就在背包視窗".into();
                cx.notify();
                return;
            }
        }
        if let Some(shape) = self.container_shape(&r) {
            let name = self.item_name(shape);
            if self.locked(shape) {
                self.status = format!("{name}鎖住了").into();
                cx.notify();
                return;
            }
            self.status = if self.list(&r).is_empty() { format!("{name}是空的").into() } else { format!("打開了{name}").into() };
            self.open_window(r);
        }
        cx.notify();
    }

    /// 雙擊清單 `list` 裡的容器：一般的打開；身上上鎖的跑 usecode（黑門的封盒靠這個拆封），
    /// 其他上鎖的由 [`Self::open_bag`] 提示。
    pub(super) fn activate_container(&mut self, list: ContRef, n: usize, shape: u16, cx: &mut Context<Self>) {
        if self.locked(shape) && list.root == Root::Inv && self.talk.read(cx).has_usecode(shape) {
            let mut path = list.path;
            path.push(n);
            self.use_item(path, cx);
        } else {
            self.open_bag(list.child(n), cx);
        }
    }

    /// 雙擊開著的容器或隊友包裡第 `n` 件：袋子就打開，有 usecode 的就地使用；其餘沒有反應，拿東西要用拖的
    /// （Exult `Gump_manager::double_clicked` 只呼叫 `activate`）。
    pub(super) fn use_from_container(&mut self, open: ContRef, n: usize, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        let Some((shape, frame)) = self.list(&open).get(n).map(|i| (i.shape, i.frame)) else { return };
        if self.is_container(shape) {
            self.activate_container(open, n, shape, cx);
        } else if self.talk.read(cx).has_usecode(shape) {
            let mut path = open.path;
            path.push(n);
            self.use_item_event(open.root, path, 1, cx);
        } else {
            self.status = format!("{}沒有反應", self.object_name(shape, frame, None, 1)).into();
            cx.notify();
        }
    }

    /// 雙擊隊友的穿戴畫面或背包裡第 `n` 件。
    pub(super) fn use_from_npc(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(num) = self.npc_view else { return };
        self.use_from_container(ContRef::top(Root::Npc(num)), n, cx);
    }

    /// 隊友的物品裡哪些「穿著」：玩家沒收起來的東西裡，每個欄位取第一件符合 `READY.DAT` 的。
    pub(super) fn npc_worn(&self, items: &[Item]) -> Vec<(u8, usize)> {
        self.data.as_ref().map(|l| rexult_data::monsters::worn_slots(items, &l.ready)).unwrap_or_default()
    }

    /// 讓隊友穿上清單中第 `at` 件：同欄位的其他東西收起來。不能穿的就留在包裡。
    pub(super) fn npc_wear(&mut self, num: usize, at: usize) {
        use rexult_data::monsters::slot::{clashes, NONE};
        let Ok(l) = &mut self.data else { return };
        let Some(n) = l.map.npcs.iter_mut().find(|n| n.num == num) else { return };
        let Some(sl) = n.items.get(at).map(|i| l.ready.get(&i.shape).copied().unwrap_or(NONE)) else { return };
        for (k, it) in n.items.iter_mut().enumerate() {
            let other = l.ready.get(&it.shape).copied().unwrap_or(NONE);
            if k == at {
                it.stowed = sl == NONE;
            } else if sl != NONE && other != NONE && clashes(sl, other) {
                it.stowed = true;
            }
        }
        self.dirty = true;
    }

    /// 主角與各 NPC 身上穿戴的東西 `(欄位碼, shape, frame)`，給 usecode 查。
    pub(super) fn worn_by_all(&self) -> std::collections::HashMap<usize, Vec<(u8, u16, u8)>> {
        let mut out = std::collections::HashMap::new();
        out.insert(0, self.worn.iter().filter_map(|&(sl, shape)| self.inventory.iter().find(|i| i.shape == shape).map(|i| (sl, shape, i.frame))).collect());
        if let Ok(l) = &self.data {
            for (n, npc) in l.map.npcs.iter().enumerate().take(l.base_npcs).skip(1) {
                out.insert(n, self.npc_worn(&npc.items).into_iter().map(|(sl, i)| (sl, npc.items[i].shape, npc.items[i].frame)).collect());
            }
        }
        out
    }

    pub(super) fn drag_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((win, start, off)) = self.win_drag {
            let new = (off.0 + f32::from(pos.x - start.x), off.1 + f32::from(pos.y - start.y));
            if self.win_off.get(&win).copied().unwrap_or_default() != new {
                self.win_off.insert(win, new);
                cx.notify();
            }
        }
        // 牆、門、大型家具（重量 0）一開始就拖不動（Exult `Dragging_info::start`）。
        let moved = |d: &Drag| {
            let (dx, dy) = (f32::from(pos.x - d.start.x), f32::from(pos.y - d.start.y));
            !d.active && dx * dx + dy * dy > 36.0
        };
        // 搆不到的東西一開始就拿不起來（Exult `Dragging_info::start`）。
        let far = self.drag.as_ref().filter(|d| moved(d)).is_some_and(|d| match &d.src {
            DragSrc::World(ci, i) => {
                let at = self.data.as_ref().ok().and_then(|l| l.map.objects.get(*ci)?.get(*i).map(|o| (o.tx, o.ty, o.tz)));
                at.is_some_and(|at| !self.reaches(d.shape, d.frame, at, 5))
            }
            DragSrc::Item(r, _) => !self.reaches_root(r.root),
        });
        if far {
            self.drag = None;
            self.status = "搆不到".into();
            cx.notify();
            return;
        }
        if let Some((shape, frame)) = self.drag.as_ref().filter(|d| moved(d) && matches!(d.src, DragSrc::World(..))).map(|d| (d.shape, d.frame)) {
            if !self.cheats.hack_mover && self.immovable(shape) {
                self.refuse_drag(shape, frame, cx);
                return;
            }
        }
        let Some(d) = &mut self.drag else { return };
        d.active |= moved(d);
        d.pos = pos;
        if d.active {
            cx.notify();
        }
    }

    /// 重量 0 代表搬不動。
    pub(super) fn immovable(&self, shape: u16) -> bool {
        self.data.as_ref().is_ok_and(|l| l.weights.get(usize::from(shape)).copied().unwrap_or(0) == 0)
    }

    pub(super) fn refuse_drag(&mut self, shape: u16, frame: u8, cx: &mut Context<Self>) {
        self.drag = None;
        let name = self.object_name(shape, frame, None, 1);
        self.refuse(refusal::Refusal::TooHeavy, format!("{name}拿不起來"), cx);
    }

    pub(super) fn drag_end(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.win_drag = None;
        let Some(d) = self.drag.take() else { return };
        if d.active && !self.talking {
            self.drop_drag(d, pos, cx);
        }
        cx.notify();
    }

    /// 拖拉落點上的世界容器（箱子、袋子…）。
    /// 主角伸手拿不拿得到這個位置的東西（最遠 `max` 格，牆和關著的門擋住）。
    pub(super) fn reaches(&self, shape: u16, frame: u8, at: (u16, u16, u8), max: i32) -> bool {
        if self.cheats.hack_mover {
            return true;
        }
        let Ok(l) = &self.data else { return false };
        let Some(a) = l.map.npcs.first() else { return false };
        let closed = &self.closed_doors;
        let from = (a.cur.0.into(), a.cur.1.into(), a.tz.into());
        l.col.can_reach(from, l.infos.dims(shape, frame), (at.0.into(), at.1.into(), at.2.into()), max, &|x, y| closed.contains(&(rexult_data::map::wrap(x), rexult_data::map::wrap(y))))
    }

    /// 開著的清單（背包、隊友、世界裡的容器）現在搆不搆得著。
    pub(super) fn reaches_root(&self, root: Root) -> bool {
        match root {
            Root::Inv => true,
            Root::Npc(num) => {
                let at = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == num)).map(|n| (n.shape, n.cur, n.tz));
                at.is_some_and(|(shape, cur, tz)| self.reaches(shape, 0, (cur.0, cur.1, tz), 5))
            }
            Root::World((x, y, z, shape)) => self.reaches(shape, 0, (x, y, z), 5),
        }
    }

    /// 世界像素 `(wx, wy)` 上點得到的物件（不透明像素），偏好有 usecode 的、可移動的、最上層的。
    pub(super) fn object_under(&self, (wx, wy): (i32, i32), skip: Option<(usize, usize)>, cx: &Context<Self>) -> Option<(usize, usize)> {
        use rexult_data::map::ObjKind;
        let (ax, ay) = self.avatar()?;
        let l = self.data.as_ref().ok()?;
        let mut best: Option<(PickKey, usize, usize)> = None;
        for ci in rexult_data::map::chunks_near(ax.into(), ay.into(), 16) {
            for (i, o) in l.map.objects[ci].iter().enumerate() {
                if o.kind != ObjKind::Npc && skip != Some((ci, i)) && o.tz < self.lift_cutoff && l.renderer.object_hit(o, wx, wy) {
                    let key = pick_key(o, self.talk.read(cx).has_usecode(o.shape));
                    if best.is_none_or(|(k, _, _)| key > k) {
                        best = Some((key, ci, i));
                    }
                }
            }
        }
        best.map(|(_, ci, i)| (ci, i))
    }

    /// 拖到地圖上的東西會落在哪裡（Exult `Dragging_info::drop_on_map`）：游標下有同種的一疊就併進去，
    /// 有別的東西就放到它上面，否則從原本的高度往上找放得下的地方。
    pub(super) fn drop_spot(&self, item: &Item, d: &Drag, (wx, wy): (i32, i32), cx: &Context<Self>) -> Result<Spot, &'static str> {
        use rexult_data::map::{wrap, ObjKind};
        let Ok(l) = &self.data else { return Err("那裡放不下") };
        let Some(a) = l.map.npcs.first() else { return Err("那裡放不下") };
        let (ax, ay, az) = (i32::from(a.cur.0), i32::from(a.cur.1), i32::from(a.tz));
        let skip = match &d.src {
            DragSrc::World(ci, i) => Some((*ci, *i)),
            DragSrc::Item(..) => None,
        };
        let found = self.object_under((wx, wy), skip, cx).and_then(|(ci, i)| l.map.objects[ci].get(i).copied());
        // 看不見的高度不能放。
        let max = (az + 5).min(i32::from(self.lift_cutoff) - 1);
        let size = l.infos.dims(item.shape, item.frame);
        // 抬高的東西畫面位置往左上偏，格子要照高度換算。
        let tile = |lift: i32| ((wx + 4 * lift).div_euclid(8), (wy + 4 * lift).div_euclid(8));
        let fall = |lift: i32| {
            let (tx, ty) = tile(lift);
            l.col.drop_lift(size, (tx, ty), lift).filter(|&z| z > 0 || !l.col.is_water(tx, ty)).map(|z| (tx, ty, z))
        };
        let pile = found.filter(|o| o.kind == ObjKind::Loose && o.shape == item.shape && l.infos.get(o.shape).class == 3 && u16::from(o.quality & 0x7f) + item.quantity <= stacks::MAX_STACK);
        let spot = if let Some(o) = pile {
            Some((i32::from(o.tx), i32::from(o.ty), i32::from(o.tz)))
        } else {
            let on_top = match found {
                Some(o) => {
                    let top = i32::from(o.tz) + l.infos.dims(o.shape, o.frame).2;
                    if top > max {
                        return Err("放不上去");
                    }
                    fall(top)
                }
                None => None,
            };
            let start = match &d.src {
                DragSrc::World(ci, i) => l.map.objects[*ci].get(*i).map_or(az, |o| i32::from(o.tz)),
                DragSrc::Item(..) => az,
            };
            on_top.or_else(|| (start..=max).find_map(fall))
        };
        let Some((tx, ty, z)) = spot else { return Err("那裡放不下") };
        if rexult_data::map::delta(ax, tx).abs().max(rexult_data::map::delta(ay, ty).abs()) > 5 {
            return Err("太遠了，放不到那裡");
        }
        let at = (wrap(tx), wrap(ty), z.clamp(0, 15) as u8);
        // 落點比人低時，從人的高度看過去也算（東西會掉下去）。
        let reach = |lift: u8| self.reaches(item.shape, item.frame, (at.0, at.1, lift), 5);
        if !reach(at.2) && !(i32::from(at.2) < az && reach(a.tz)) {
            return Err("搆不到那裡");
        }
        Ok(Spot { at, merge: pile.is_some() })
    }

    /// 把拖拉的物品放到 `pos`：主角 gump（穿戴）、背包、容器或袋子、隊友，或世界地面。
    pub(super) fn drop_drag(&mut self, d: Drag, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.avatar_down() {
            cx.notify();
            return;
        }
        use rexult_data::map::ObjKind;
        use rexult_data::monsters::slot::NONE;
        let b = self.view_bounds();
        let (rx, ry) = (f32::from(pos.x - b.origin.x), f32::from(pos.y - b.origin.y));
        let inside = |x: f32, y: f32, w: f32, h: f32| rx >= x && rx < x + w && ry >= y && ry < y + h;
        // 最上層蓋住落點的視窗。
        let over = self.gump_rects.iter().rev().find(|r| inside(r.1, r.2, r.3, r.4)).map(|r| r.0);
        // 落在那個視窗裡的袋子圖示上（自己除外）。
        let own = match &d.src {
            DragSrc::Item(r, n) => Some(r.child(*n)),
            DragSrc::World(..) => None,
        };
        let bag = self.bag_rects.iter().rev().find(|r| Some(r.0) == over && Some(&r.1) != own.as_ref() && inside(r.2, r.3, r.4, r.5)).map(|r| r.1.clone());
        let name = self.object_name(d.shape, d.frame, None, 1);
        let Ok(l) = &self.data else { return };
        let Some(av) = l.map.npcs.first() else { return };
        let (ax, ay) = (av.cur.0 as i32, av.cur.1 as i32);
        let cap = av.props[0] * 2 * 10;
        let equippable = l.ready.get(&d.shape).is_some_and(|&s| s != NONE);
        // 來源物品（含內容物）。
        let (item, src_key) = match &d.src {
            DragSrc::Item(r, n) => {
                let Some(it) = self.list(r).get(*n).filter(|i| i.shape == d.shape) else { return };
                (it.clone(), None)
            }
            DragSrc::World(ci, i) => {
                let Some(o) = l.map.objects.get(*ci).and_then(|v| v.get(*i)).copied().filter(|o| o.shape == d.shape && o.kind == ObjKind::Loose) else { return };
                if !self.cheats.hack_mover && l.weights.get(o.shape as usize).copied().unwrap_or(0) == 0 {
                    self.refuse(refusal::Refusal::TooHeavy, format!("{name}拿不起來"), cx);
                    return;
                }
                if rexult_data::map::delta(ax, o.tx.into()).abs().max(rexult_data::map::delta(ay, o.ty.into()).abs()) > 5 {
                    self.refuse(refusal::Refusal::Unreachable, format!("{name}太遠了"), cx);
                    return;
                }
                let key = (o.tx, o.ty, o.tz, o.shape);
                let mut it = Item::new(o.shape, o.frame, carried(l.infos.get(o.shape).class, o.shape, o.quality));
                it.children = l.map.contents.get(&key).cloned().unwrap_or_default();
                it.circles = l.map.books.get(&key).copied();
                it.quality = stored_quality(l.infos.get(o.shape).class, o.shape, o.quality);
                it.owned = l.map.owned.contains(&key);
                (it, Some(key))
            }
        };
        let name = self.object_name(item.shape, item.frame, Some(item.quality), 1);
        // 目的地：某份清單，或地面（`None`）。
        let inv_top = ContRef::top(Root::Inv);
        let (wx, wy) = self.world_px(pos);
        let onto_bag = bag.is_some();
        let dest: Option<ContRef> = if let Some(b) = bag {
            Some(b)
        } else {
            match over {
                Some(Win::Actor | Win::Pack) => Some(inv_top.clone()),
                Some(Win::Cont(id)) => match self.open.iter().find(|o| o.id == id) {
                    Some(o) => Some(o.r.clone()),
                    None => return,
                },
                Some(Win::Npc | Win::NpcPack) => match self.npc_view {
                    Some(n) => Some(ContRef::top(Root::Npc(n))),
                    None => return,
                },
                Some(Win::Stats | Win::Spells | Win::CStats) => return,
                None => match self.person_at(wx, wy) {
                    // 和原版一樣：拖到主角身上就是收進背包。
                    Some(0) if matches!(&d.src, DragSrc::Item(r, _) if r.root == Root::Inv) => return,
                    Some(0) => Some(inv_top.clone()),
                    // 只有隊友收下。
                    Some(num) => {
                        let Some(n) = l.map.npcs.iter().find(|x| x.num == num) else { return };
                        if !n.follow {
                            self.refuse(refusal::Refusal::No, format!("{}不想要{name}", n.name), cx);
                            return;
                        }
                        if rexult_data::map::delta(ax, n.cur.0.into()).abs().max(rexult_data::map::delta(ay, n.cur.1.into()).abs()) > 5 {
                            self.refuse(refusal::Refusal::OutOfRange, format!("{}太遠了", n.name), cx);
                            return;
                        }
                        Some(ContRef::top(Root::Npc(num)))
                    }
                    // 地圖上的箱子、桌子：放在它上面（Exult `Container_game_object::drop` 只收身上的容器）。
                    None => None,
                },
            }
        };
        // 放進容器或交給人之前也要搆得到。
        if let Some(to) = &dest {
            let same = matches!(&d.src, DragSrc::Item(r, _) if r.root == to.root);
            if !same && !self.reaches_root(to.root) {
                self.refuse(refusal::Refusal::OutOfRange, "搆不到", cx);
                return;
            }
        }
        // 地面落點：格子、高度、併進去的那一疊。
        let mut ground = None;
        if dest.is_none() {
            match self.drop_spot(&item, &d, (wx, wy), cx) {
                Ok(spot) => ground = Some(spot),
                Err(why) => {
                    // 「太高」與一般的放不下在原版是不同的游標。
                    let kind = match why {
                        "放不上去" => refusal::Refusal::Blocked,
                        "太遠了，放不到那裡" => refusal::Refusal::OutOfRange,
                        _ => refusal::Refusal::No,
                    };
                    self.refuse(kind, why, cx);
                    return;
                }
            }
        }
        // 拿走一疊：先問要幾個（放回原來那份清單不用問），重量和容量照要拿的份量算。
        let stacked = l.infos.get(item.shape).class == 3 && item.quantity > 1;
        let moves = !matches!((&d.src, &dest), (DragSrc::Item(from, _), Some(to)) if from == to);
        if stacked && moves && d.amount.is_none() {
            let max = i64::from(item.quantity);
            self.split = Some(stacks::Split { drag: d, pos, value: max, max });
            cx.notify();
            return;
        }
        let (si, ammo) = (self.is_si, l.ammo_family.contains_key(&item.shape));
        let mut item = item;
        item.stowed = false;
        // 只拿一部分：剩下的留在原地。
        let left = d.amount.filter(|_| stacked && moves).map_or(0, |n| item.quantity.saturating_sub(n));
        if left > 0 {
            item.quantity -= left;
            item.frame = stacks::stack_frame(si, item.shape, item.frame, item.quantity, ammo);
        }
        if let Some(to) = &dest {
            match &d.src {
                // 原地放下：只處理穿脫。
                DragSrc::Item(from, n) if from == to => {
                    // 在同一個視窗裡挪位置。
                    if let Some(at) = over.filter(|_| !onto_bag).and_then(|w| self.gump_spot(w, pos, d.shape, d.frame)) {
                        if let Some(it) = self.list_of(from).and_then(|v| v.get_mut(*n)) {
                            it.pos = Some(at);
                            self.dirty = true;
                            self.dropped_sound();
                        }
                    }
                    if let (Root::Npc(num), true) = (&from.root, from.path.is_empty()) {
                        let worn = self.npc_worn(self.list(from)).iter().any(|w| w.1 == *n);
                        if over == Some(Win::Npc) && !worn {
                            self.npc_wear(*num, *n);
                            // 紙娃娃沒有擺放區，上面挪位置那段不會出聲。
                            if self.npc_worn(self.list(from)).iter().any(|w| w.1 == *n) {
                                self.dropped_sound();
                            }
                        } else if over == Some(Win::NpcPack) && worn {
                            if let Some(it) = self.list_of(from).and_then(|v| v.get_mut(*n)) {
                                it.stowed = true;
                                self.dirty = true;
                            }
                        }
                    }
                    if *from == inv_top {
                        let worn = self.worn.iter().any(|w| w.1 == d.shape);
                        if (over == Some(Win::Pack) && worn) || (over == Some(Win::Actor) && equippable && !worn) {
                            self.toggle_equip(*n, cx);
                            if !worn && self.worn.iter().any(|w| w.1 == d.shape) {
                                self.dropped_sound();
                            }
                        }
                    }
                    return;
                }
                DragSrc::Item(from, n) if from.root == to.root && to.path.starts_with(&from.child(*n).path) => {
                    self.refuse(refusal::Refusal::No, format!("{name}不能放進自己裡面"), cx);
                    return;
                }
                _ => {}
            }
            if src_key.is_some_and(|k| to.root == Root::World(k)) {
                self.refuse(refusal::Refusal::No, format!("{name}不能放進自己裡面"), cx);
                return;
            }
            // 放進容器：同種容器不能互裝、體積要放得下。
            if let Some(shape) = self.container_shape(to) {
                if !can_put(shape, self.list(to), item.shape, &l.volumes) {
                    self.refuse(refusal::Refusal::WontFit, format!("{}放不下{name}", self.item_name(shape)), cx);
                    return;
                }
            }
            if let Root::Npc(num) = to.root {
                let theirs = matches!(&d.src, DragSrc::Item(r, _) if r.root == to.root);
                let full = l.map.npcs.iter().find(|x| x.num == num).is_some_and(|n| total_weight(&n.items, &l.weights) + items::weight(&item, &l.weights) > n.props[0] * 2 * 10);
                if !theirs && full {
                    self.refuse(refusal::Refusal::TooHeavy, "太重了，拿不動", cx);
                    return;
                }
            }
            let from_inv = matches!(&d.src, DragSrc::Item(r, _) if r.root == Root::Inv);
            if to.root == Root::Inv && !from_inv && total_weight(&self.inventory, &l.weights) + items::weight(&item, &l.weights) > cap {
                self.refuse(refusal::Refusal::TooHeavy, "太重了，拿不動", cx);
                return;
            }
            // 放進背包（穿到身上的不算）：體積要放得下。
            let loose = matches!(&d.src, DragSrc::Item(r, _) if *r == inv_top);
            if *to == inv_top && !loose && !(over == Some(Win::Actor) && equippable) {
                let worn: Vec<u16> = self.worn.iter().map(|w| w.1).collect();
                if !items::pack_has_room(&self.inventory, &worn, item.shape, l.infos.get(item.shape).class == 3, &l.volumes) {
                    self.refuse(refusal::Refusal::WontFit, format!("背包放不下{name}"), cx);
                    return;
                }
            }
        }
        // 放在容器視窗裡的哪一點；丟到袋子圖示上的由畫面排。
        let spot = over.filter(|w| !onto_bag && matches!(w, Win::Pack | Win::NpcPack | Win::Cont(_))).and_then(|w| self.gump_spot(w, pos, item.shape, item.frame));
        item.pos = spot;
        // 拿別人的東西（Exult `Dragging_info::drop`）：從地上收走或搬超過兩格、從世界裡的容器拿出來。
        let stolen = item.owned
            && match (&d.src, &dest) {
                (DragSrc::World(..), Some(_)) => true,
                (DragSrc::World(..), None) => src_key.zip(ground).is_some_and(|((x, y, ..), spot)| rexult_data::map::dist((x, y), (spot.at.0, spot.at.1)) > 2),
                (DragSrc::Item(from, _), to) => matches!(from.root, Root::World(_)) && to.as_ref().is_none_or(|t| t.root != from.root),
            };
        // 取出來源。
        let mut dest = dest;
        // 放下後要回頭找黑劍。
        let mut bounce = false;
        // 放下或拿起的地面位置。
        let mut touched = Vec::new();
        match &d.src {
            DragSrc::Item(from, n) if left > 0 => {
                let Some(rest) = self.list_of(from).and_then(|v| v.get_mut(*n)) else { return };
                rest.quantity = left;
                rest.frame = stacks::stack_frame(si, rest.shape, rest.frame, left, ammo);
            }
            DragSrc::World(ci, i) if left > 0 => {
                let Ok(l) = &mut self.data else { return };
                let Some(rest) = l.map.objects[*ci].get_mut(*i) else { return };
                rest.quality = left.min(127) as u8;
                rest.frame = stacks::stack_frame(si, rest.shape, rest.frame, left, ammo);
                touched.push((rest.tx, rest.ty, rest.tz));
                self.dirty = true;
            }
            DragSrc::Item(from, n) => {
                // 脫下的 usecode 可能挪動背包或開對話：那就放棄這次拖放，免得按舊索引拿錯東西。
                let held = self.list(from).get(*n).map(|i| i.shape);
                // 黑劍離手的事件要在放下之後才發，它看到自己不在聖者身上會飛回來。
                if self.is_si && d.shape == readied::BLACK_SWORD && self.forget_readied(from, *n) {
                    bounce = true;
                } else {
                    self.unready_before(from, *n, cx);
                }
                if self.session.is_some() || self.talking || self.list(from).get(*n).map(|i| i.shape) != held {
                    return;
                }
                if self.take_item(from, *n).is_none() {
                    return;
                }
                // 拿走之後同一份清單後面的索引會前移。
                if let Some(to) = &mut dest {
                    if to.root == from.root {
                        match items::path_after_remove(&to.path, &from.path, *n) {
                            Some(p) => to.path = p,
                            None => return,
                        }
                    }
                }
            }
            DragSrc::World(ci, i) => {
                let Ok(l) = &mut self.data else { return };
                let gone = l.map.objects[*ci].remove(*i);
                std::sync::Arc::make_mut(&mut l.col).move_objects(&[gone], &[], &l.infos);
                touched.push((gone.tx, gone.ty, gone.tz));
                l.map.books.remove(&(gone.tx, gone.ty, gone.tz, gone.shape));
                l.map.owned.remove(&(gone.tx, gone.ty, gone.tz, gone.shape));
                if let Some(k) = src_key {
                    l.map.contents.remove(&k);
                    self.open.retain(|o| o.r.root != Root::World(k));
                }
                self.dirty = true;
            }
        }
        // 放回聖者身上的不用握回手裡。
        let to_me = dest.as_ref() == Some(&inv_top);
        // 放到目標。
        match dest {
            Some(to) => {
                let who = match (&to.root, to.path.is_empty()) {
                    (Root::Inv, true) => format!("放進背包：{name}"),
                    (Root::Npc(num), true) => {
                        let n = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|x| x.num == *num)).map(|x| x.name.clone()).unwrap_or_default();
                        format!("把{name}交給了{n}")
                    }
                    _ => format!("放進容器：{name}"),
                };
                let is_inv = to == inv_top;
                let stack = self.data.as_ref().is_ok_and(|l| l.infos.get(item.shape).class == 3);
                // 放到隊友的背包上是收著，放到他身上的格子是穿上。
                item.stowed = matches!(to.root, Root::Npc(_)) && over == Some(Win::NpcPack);
                // 蛇島：鑰匙放進帶著鑰匙環的容器，直接併進環（Exult `add_quantity` 的 `Add2keyring`）。
                if self.is_si && item.shape == rexult_data::state::KEY_SHAPE && !(21..=23).contains(&item.frame) && item.quantity > 0 {
                    let ringed = self.list_of(&to).is_some_and(|list| stacks::holds_ring(list));
                    let quality = item.quantity;
                    let merged = ringed && self.talk.update(cx, |t, _| t.add_to_keyring(quality));
                    if merged {
                        self.status = format!("{name}併進了鑰匙環").into();
                        self.dirty = true;
                        cx.notify();
                        return;
                    }
                }
                let Some(list) = self.list_of(&to) else { return };
                // 併進去的那一疊可能不在清單最後面，穿上時要指到它。
                let at = match if stack { stacks::merge_into(list, item, si, ammo) } else { Err(item) } {
                    Ok(at) => at,
                    Err(item) => {
                        list.push(item);
                        list.len() - 1
                    }
                };
                self.status = who.into();
                if let (Root::Npc(num), true, Some(Win::Npc)) = (&to.root, to.path.is_empty(), over) {
                    self.npc_wear(*num, at);
                }
                if over == Some(Win::Actor) && is_inv && equippable && !self.worn.iter().any(|w| w.1 == d.shape) {
                    self.toggle_equip(at, cx);
                }
                if bounce {
                    let mut path = to.path.clone();
                    path.push(at);
                    self.use_item_event(to.root, path, readied::UNREADIED, cx);
                }
            }
            None => {
                let Some(Spot { at: (tx, ty, tz), merge }) = ground else { return };
                if let Ok(l) = &mut self.data {
                    // 放在同一種的一疊上就併進去。
                    let pile = merge.then(|| {
                        l.map.objects[(ty as usize / 16) * 192 + tx as usize / 16]
                            .iter_mut()
                            .find(|o| o.kind == ObjKind::Loose && (o.tx, o.ty, o.tz, o.shape) == (tx, ty, tz, item.shape) && u16::from(o.quality & 0x7f) + item.quantity <= stacks::MAX_STACK)
                    });
                    match pile.flatten() {
                        Some(o) => {
                            let total = u16::from(o.quality & 0x7f).max(1) + item.quantity;
                            o.quality = total.min(127) as u8;
                            o.frame = stacks::stack_frame(si, o.shape, o.frame, total, ammo);
                        }
                        None => {
                            let ci = (ty as usize / 16) * 192 + tx as usize / 16;
                            let before = l.map.objects[ci].len();
                            place_on_ground(&mut l.map, &l.infos, item, tx, ty, tz);
                            if let Some(added) = l.map.objects[ci].get(before..) {
                                if !added.is_empty() {
                                    std::sync::Arc::make_mut(&mut l.col).move_objects(&[], added, &l.infos);
                                }
                            }
                        }
                    }
                    touched.push((tx, ty, tz));
                    self.dirty = true;
                    self.status = format!("放下了{name}").into();
                }
            }
        }
        self.dropped_sound();
        if stolen {
            self.theft(cx);
        }
        for at in touched {
            self.eggs_under(at, cx);
        }
        if let Some(Spot { at, .. }) = ground.filter(|_| bounce) {
            let call = scripts::Call { function: readied::BLACK_SWORD, at, shape: readied::BLACK_SWORD, frame: d.frame, event: readied::UNREADIED, npc: None };
            self.run_call(call, cx);
        }
        if bounce && !to_me {
            self.take_back_sword(cx);
        }
        cx.notify();
    }
}
