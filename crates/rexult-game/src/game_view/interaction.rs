//! 點擊、目標選取、名稱標籤、物件互動與使用（`on_click`、`click_object`、`run_object`、`call_on_item`）。

use super::*;

impl GameView {
    pub(super) fn view_bounds(&self) -> Bounds<Pixels> {
        if f32::from(self.img_bounds.size.width) > 100.0 {
            self.img_bounds
        } else {
            self.surface_bounds
        }
    }

    pub(super) fn world_px(&self, pos: Point<Pixels>) -> (i32, i32) {
        let b = self.view_bounds();
        let wx = self.view_origin.0 as f32 * 8.0 + f32::from(pos.x - b.origin.x) / self.scale as f32;
        let wy = self.view_origin.1 as f32 * 8.0 + f32::from(pos.y - b.origin.y) / self.scale as f32;
        (wx.floor() as i32, wy.floor() as i32)
    }

    /// 游標下的人物：和 Exult 的 `find_object` 一樣只看不透明像素，被前面的物件擋住就點不到。
    pub(super) fn person_at(&self, wx: i32, wy: i32) -> Option<usize> {
        let l = self.data.as_ref().ok()?;
        let (n, (z, y, x)) = l.map.npc_hit(wx, wy, self.lift_cutoff, &|o| l.renderer.object_hit(o, wx, wy))?;
        let hidden = rexult_data::map::chunks_near(x.into(), y.into(), 16).into_iter().any(|ci| {
            l.map.objects[ci].iter().any(|o| {
                let nearer = o.tz > z || (o.tz == z && rexult_data::map::delta(x.into(), o.tx.into()) + rexult_data::map::delta(y.into(), o.ty.into()) > 0);
                // 貼在地上的扁平東西（地毯、血跡）不算擋住。
                let stands = o.tz > z || l.infos.get(o.shape).height > 0;
                o.kind != rexult_data::map::ObjKind::Npc && o.tz < self.lift_cutoff && nearer && stands && l.renderer.object_hit(o, wx, wy)
            })
        });
        (!hidden).then_some(n)
    }

    /// 規劃主角走到同一層樓 `goal` 的路徑；找不到回傳 false。
    pub(super) fn walk_to(&mut self, goal: (u16, u16)) -> bool {
        let Ok(l) = &self.data else { return false };
        let z = l.map.npcs.first().map_or(0, |a| a.tz as i32);
        self.walk_to_level(goal, z, 120_000)
    }

    /// 同 [`Self::walk_to`]，但終點在高度 `goal_z` 那一層（經樓梯上下樓）。
    pub(super) fn walk_to_level(&mut self, goal: (u16, u16), goal_z: i32, budget: usize) -> bool {
        let Ok(l) = &self.data else { return false };
        let Some(a) = l.map.npcs.first() else { return false };
        let avoid = l.map.door_path_blocks(&l.infos, (a.cur.0, a.cur.1, a.tz), 64);
        match l.col.find_path_avoiding(a.cur, goal, a.tz as i32, goal_z, budget, &avoid) {
            Some(mut p) => {
                p.reverse();
                self.path = p;
                self.path_floor = goal_z;
                self.path_ms = PATH_STEP_MS;
                self.blocked_tries = 0;
                true
            }
            None => false,
        }
    }

    /// 點到的是別層樓的地板（從樓下點二樓，或反過來）就走樓梯過去；不是或走不到回傳 false。
    pub(super) fn walk_to_other_floor(&mut self, wx: i32, wy: i32) -> bool {
        let Ok(l) = &self.data else { return false };
        let tz = l.map.npcs.first().map_or(0, |a| a.tz as i32);
        // 屋裡看不到被藏起來的樓層。
        let Some((x, y, z)) = l.col.floor_under(wx, wy, i32::from(self.lift_cutoff).min(15)) else { return false };
        if z.div_euclid(5) == tz.div_euclid(5) {
            return false;
        }
        // 找不到樓梯（多半是屋頂、樹頂）要快點放棄。
        let found = self.walk_to_level((rexult_data::map::wrap(x), rexult_data::map::wrap(y)), z, 40_000);
        if found {
            self.status = format!("走向 ({x},{y})").into();
        }
        found
    }

    /// usecode 在等目標（`click_on_item`）：把這次點擊換成物件或地面座標回覆給 VM。
    pub(super) fn resolve_target(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.status = "".into();
        let (wx, wy) = self.world_px(pos);
        // 人物和一般點擊用同一套判定：貼在地上的地板、血跡不會擋住人。
        if let Some(n) = self.person_at(wx, wy) {
            self.talk.update(cx, |t, _| t.provide_npc_target(n));
            self.after_target(cx);
            return;
        }
        let Ok(l) = &self.data else { return };
        // 和一般點擊同一套優先順序：高的、可移動的、有 usecode 的優先。
        let mut hit: Option<(usize, PickKey)> = None;
        let has_uc = |s: u16| self.talk.read(cx).has_usecode(s);
        if let Some(sess) = &self.session {
            for (k, &(ci, j, kind)) in sess.map.iter().enumerate() {
                if kind == rexult_data::map::ObjKind::Npc {
                    continue;
                }
                let Some(o) = l.map.objects.get(ci).and_then(|v| v.get(j)) else { continue };
                let key = pick_key(o, has_uc(o.shape));
                if o.tz < self.lift_cutoff && l.renderer.object_hit(o, wx, wy) && hit.is_none_or(|(_, best)| key > best) {
                    hit = Some((k, key));
                }
            }
        }
        let ground = (!hit.is_some()).then_some((i64::from(rexult_data::map::wrap(wx.div_euclid(8))), i64::from(rexult_data::map::wrap(wy.div_euclid(8))), 0));
        self.talk.update(cx, |t, _| t.provide_target(hit.map(|h| h.0), ground));
        self.after_target(cx);
    }

    /// 等目標時點了視窗裡的一件物品（`item` 的路徑最後一格就是它）。
    pub(super) fn target_item(&mut self, item: ContRef, cx: &mut Context<Self>) {
        let found = self.rt.pushed.as_ref().and_then(|p| {
            let at = |paths: &[Vec<usize>]| paths.iter().position(|q| *q == item.path);
            match item.root {
                Root::Inv => at(&p.inv).map(|i| (Ok(0), i)),
                Root::Npc(num) => {
                    let index = self.data.as_ref().ok()?.map.npcs.iter().position(|n| n.num == num)?;
                    let paths = &p.npcs.iter().find(|(n, _)| *n == index)?.1;
                    at(paths).map(|i| (Ok(index), i))
                }
                Root::World(key) => {
                    let l = self.data.as_ref().ok()?;
                    let map = &self.session.as_ref()?.map;
                    let k = map
                        .iter()
                        .position(|&(ci, j, kind)| kind != rexult_data::map::ObjKind::Npc && l.map.objects.get(ci).and_then(|v| v.get(j)).is_some_and(|o| (o.tx, o.ty, o.tz, o.shape) == key))?;
                    at(p.conts.get(&k)?).map(|i| (Err(k), i))
                }
            }
        });
        let Some((owner, i)) = found else {
            self.status = "這件東西不能當目標".into();
            cx.notify();
            return;
        };
        self.talk.update(cx, |t, _| t.provide_item_target(owner, i));
        self.after_target(cx);
    }

    /// 等目標時點到視窗：人物視窗就是指那個人（Exult 點紙娃娃等於點他本人）。
    pub(super) fn target_window(&mut self, win: Win, cx: &mut Context<Self>) {
        let who = match win {
            Win::Actor => Some(0),
            Win::Npc => self.npc_view,
            _ => None,
        };
        if let Some(num) = who {
            self.status = "".into();
            self.talk.update(cx, |t, _| t.provide_npc_target(num));
            self.after_target(cx);
        } else {
            self.status = "請點物品、人像或地圖上的目標（Esc 取消）".into();
            cx.notify();
        }
    }

    pub(super) fn after_target(&mut self, cx: &mut Context<Self>) {
        if !self.talk.read(cx).active() {
            self.talking = false;
            self.finish_object(cx);
        }
        cx.notify();
    }

    pub(super) fn on_click(&mut self, pos: Point<Pixels>, clicks: usize, cx: &mut Context<Self>) {
        // 視線離體時不能走動或操作。
        if self.avatar_down() || self.rt.wizard_eye > 0 {
            return;
        }
        self.mouse_pos = pos;
        self.drag = None;
        if self.choosing {
            return;
        }
        if self.talking {
            if self.talk.read(cx).targeting() {
                self.resolve_target(pos, cx);
            }
            return;
        }
        // 劇情正帶著聖者走（騎士試煉的帶路）：點地面會把路徑改掉，劇情就當他走不到。
        if self.led() {
            return;
        }
        match self.pick.take() {
            Some(keys::Pick::Target) => return self.on_click(pos, 2, cx),
            Some(keys::Pick::Keys) => return self.try_keys_at(pos, cx),
            None => {}
        }
        let (wx, wy) = self.world_px(pos);
        self.right.clear_hold();
        let npc = self.person_at(wx, wy);
        // 劇情定住時只能看名字，不能動手（Exult `double_clicked` 直接返回）。
        if clicks >= 2 && self.frozen(cx) {
            return;
        }
        if let Some(n) = npc {
            if clicks < 2 {
                // 與 Exult 相同：新的一次點擊先清掉畫面上其他的名字，只留這一個。
                self.rt.labels.clear();
                self.label_npc(n, cx);
            } else {
                self.rt.labels.clear();
            }
        }
        let Ok(l) = &self.data else { return };
        if npc == Some(0) {
            // 與 Exult 相同：雙擊聖者打開身上的裝備與背包。
            let name = l.map.npcs.first().map_or_else(String::new, |a| a.name.clone());
            if clicks >= 2 {
                self.path.clear();
                self.show_inventory = true;
                self.status = format!("{name}的物品").into();
            } else {
                self.status = format!("{name}（雙擊打開物品欄）").into();
            }
        } else if let Some(n) = npc {
            let Some(target) = l.map.npcs.iter().find(|x| x.num == n) else { return };
            let name = target.name.clone();
            // 與 Exult 相同：已經開著物品視窗、或在戰鬥模式時，雙擊隊友是看他的物品；否則是對話。
            if clicks >= 2 && (self.pickpocket || target.follow && (self.show_inventory || self.combat)) {
                self.npc_view = Some(n);
                self.status = format!("{name}的物品").into();
                cx.notify();
                return;
            }
            // 戰鬥中雙擊昏倒的敵人是補刀。
            if clicks >= 2 && target.knocked_out() && (target.follow || !self.combat || self.combat_paused) {
                self.status = format!("{name}昏迷中").into();
                cx.notify();
                return;
            }
            if clicks >= 2 && self.combat && !self.combat_paused {
                self.path.clear();
                // Exult `set_target`：之後自動追著這個對象打。
                self.rt.auto.target = Some(n);
                self.rt.auto.finish = target.knocked_out().then_some(n);
                // 雙擊只是指定對象；出手一樣照敏捷的節奏，還沒到就由自動戰鬥接手。
                self.swing_at(n, cx);
                return;
            }
            if clicks >= 2 {
                // 與 Exult 相同：不論距離立刻對話，不必先走到他身邊。
                if !target.ignores_talk() {
                    self.path.clear();
                    self.talk_with(n, false, cx);
                }
            } else {
                self.status = format!("{name}（雙擊對話）").into();
            }
        } else {
            self.click_object((wx, wy), clicks, cx);
            cx.notify();
            return;
        }
        cx.notify();
    }

    /// 物品名稱：譯文優先，其次原文，都沒有就顯示編號。
    pub(super) fn item_name(&self, shape: u16) -> String {
        self.counted_name(shape, 1)
    }

    /// 帶數量的名稱（「5 金幣」），不分外觀。
    pub(super) fn counted_name(&self, shape: u16, quantity: u16) -> String {
        self.shape_text(shape).map_or_else(|| format!("物品 {shape}"), |n| display_name(&n, quantity))
    }

    /// shape 的原始名稱（譯文優先）。
    pub(super) fn shape_text(&self, shape: u16) -> Option<String> {
        let raw = self.name_override.get(&(shape as usize)).filter(|n| !n.is_empty()).or_else(|| self.data.as_ref().ok().and_then(|l| l.names.get(shape as usize)).filter(|n| !n.is_empty()));
        raw.cloned()
    }

    pub(super) fn misc_text(&self, i: usize) -> Option<String> {
        let raw = self.name_override.get(&(MISC_BASE + i)).filter(|n| !n.is_empty()).or_else(|| self.data.as_ref().ok().and_then(|l| l.misc_names.get(i)).filter(|n| !n.is_empty()));
        raw.cloned()
    }

    /// 依外觀區分的名稱（黑珍珠、麵包…）；`quality` 不知道時給 `None`。
    pub(super) fn object_name(&self, shape: u16, frame: u8, quality: Option<u8>, quantity: u16) -> String {
        let Ok(l) = &self.data else { return self.counted_name(shape, quantity) };
        // 與 Exult 相同：只有帶品質欄位的類別才拿品質來比對。
        let quality = quality.filter(|_| matches!(l.infos.get(shape).class, 2 | 6 | 7 | 11 | 12 | 13));
        let text = self.shape_text(shape).unwrap_or_else(|| format!("物品 {shape}"));
        let misc = |i: usize| self.misc_text(i);
        let npc = |num: usize| l.map.npcs.iter().find(|n| n.num == num && !n.unused && !n.name.is_empty()).map(|n| n.name.clone());
        l.frame_names.name(shape, frame, quality, quantity, &NameSources { shape: &text, misc: &misc, npc: &npc })
    }

    pub(crate) fn add_label(&mut self, at: LabelAt, text: String) {
        if text.is_empty() {
            return;
        }
        self.rt.labels.retain(|l| l.at != at);
        self.rt.labels.push(Label { text, at, age: 0 });
    }

    /// NPC 的名字：認識了才叫名字，否則是他的種類（守衛、女人…）；聖者一律是「聖者」。
    pub(super) fn label_npc(&mut self, num: usize, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.iter().find(|n| n.num == num) else { return };
        let met = num != 0 && (n.flags >> rexult_data::vm::FLAG_MET & 1 != 0 || self.talk.read(cx).npc_met(num));
        let text = if num == 0 {
            // 與 Exult 相同：點自己顯示雜項名稱裡的「yourself」。
            let i = if self.is_si { 0x4e } else { 0x42 };
            self.misc_text(i).unwrap_or_else(|| self.item_name(n.shape))
        } else if met && !n.name.is_empty() {
            n.name.clone()
        } else {
            self.item_name(n.shape)
        };
        self.add_label(LabelAt::Npc(num), text);
    }

    /// 浮在畫面上的名稱。
    pub(super) fn label_elements(&self) -> Vec<gpui::AnyElement> {
        let Ok(l) = &self.data else { return Vec::new() };
        let k = self.scale as f32;
        let to_screen = |wx: i32, wy: i32| {
            let beside = |w: i32, origin: i32| unwrap_px(w, origin * 8) - origin * 8;
            (beside(wx, self.view_origin.0) as f32 * k, beside(wy, self.view_origin.1) as f32 * k)
        };
        let mut out = Vec::new();
        for label in &self.rt.labels {
            let (x, y) = match label.at {
                LabelAt::Gump(x, y) => (x as f32, y as f32),
                LabelAt::World(wx, wy) => to_screen(wx, wy),
                LabelAt::Npc(num) => {
                    let Some(n) = l.map.npcs.iter().find(|n| n.num == num && !n.unused) else { continue };
                    let (tx, ty, _) = n.display_pos();
                    let ci = (ty as usize / 16) * 192 + tx as usize / 16;
                    let found = l.map.objects.get(ci).and_then(|v| v.iter().filter(|o| o.kind == rexult_data::map::ObjKind::Npc && o.tx == tx && o.ty == ty).find_map(|o| l.renderer.object_bounds(o)));
                    let Some((x0, y0, _, _)) = found else { continue };
                    to_screen(x0, y0)
                }
            };
            // 黑邊黃字，任何底色都看得清楚。
            for (dx, dy, color) in [(-1.0, 0.0, 0x000000), (1.0, 0.0, 0x000000), (0.0, -1.0, 0x000000), (0.0, 1.0, 0x000000), (0.0, 0.0, 0xffe070)] {
                out.push(
                    div()
                        .absolute()
                        .left(px(x.max(0.0) + dx))
                        .top(px(y.max(0.0) + dy))
                        .whitespace_nowrap()
                        .text_size(px(8.0 * k))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(color))
                        .child(label.text.clone())
                        .into_any_element(),
                );
            }
        }
        out
    }

    /// 點到世界物件：單擊顯示名稱；雙擊執行該 shape 的 usecode（沒有的話，拿得動的就撿起來）。
    pub(super) fn click_object(&mut self, (wx, wy): (i32, i32), clicks: usize, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        let Some((ax, ay)) = self.avatar() else { return };
        let Ok(l) = &self.data else { return };
        let has_uc = |shape: u16| self.talk.read(cx).has_usecode(shape);
        let Some((ci, i)) = self.object_under((wx, wy), None, cx) else {
            // 點到空地：走過去（比 Exult 只認右鍵直覺）。
            self.walk_to_pixel(wx, wy);
            return;
        };
        let o = l.map.objects[ci][i];
        // 點到屋頂、樓板這類高處又沒有互動的東西：當成點到它底下的地面（高度會讓畫面位置偏移），走過去。
        let az = l.map.npcs.first().map_or(0, |a| a.tz);
        if o.tz > az + 2 && o.kind != ObjKind::Loose && !has_uc(o.shape) && l.infos.get(o.shape).class != 6 {
            if !self.walk_to_other_floor(wx, wy) {
                let (tx, ty) = ((wx + 4 * o.tz as i32).div_euclid(8), (wy + 4 * o.tz as i32).div_euclid(8));
                self.walk_to_near(tx, ty, 2);
            }
            return;
        }
        let uc = has_uc(o.shape);
        let quantity = if o.kind == ObjKind::Loose && l.infos.get(o.shape).class == 3 { (o.quality & 0x7f) as u16 } else { 1 };
        let name = self.object_name(o.shape, o.frame, Some(o.quality), quantity);
        if clicks < 2 {
            self.rt.labels.clear();
            if let Some((x0, y0, _, _)) = l.renderer.object_bounds(&o) {
                self.add_label(LabelAt::World(x0, y0), name.clone());
            }
        } else {
            self.rt.labels.clear();
        }
        let Ok(l) = &self.data else { return };
        // 固定又沒有互動的景物：顯示名稱，並走向游標底下的地面。山洞口整個被岩壁蓋住
        // （Exult 用右鍵走路不管點到什麼），只顯示名稱的話就進不去也出不來。
        if o.kind != ObjKind::Loose && !uc && l.infos.get(o.shape).class != 6 {
            if !self.frozen(cx) {
                self.walk_to_pixel(wx, wy);
            }
            self.status = name.into();
            return;
        }
        if clicks < 2 {
            self.status = name.into();
            if o.kind == ObjKind::Loose {
                let mp = self.mouse_pos;
                self.drag = Some(Drag { src: DragSrc::World(ci, i), shape: o.shape, frame: o.frame, start: mp, pos: mp, active: false, amount: None });
            }
            return;
        }
        if self.start_bash(o, &name, cx) {
            return;
        }
        let dist = rexult_data::map::dist((o.tx, o.ty), (ax, ay));
        let locked = self.locked(o.shape);
        let usable = uc || self.data.as_ref().is_ok_and(|l| l.infos.get(o.shape).class == 6);
        if usable && dist <= 6 && !self.reaches(o.shape, o.frame, (o.tx, o.ty, o.tz), 6) {
            self.status = format!("中間有東西擋著，搆不到{name}").into();
            cx.notify();
            return;
        }
        if locked && !uc {
            self.status = format!("{name}鎖住了").into();
            return;
        }
        let Ok(l) = &self.data else { return };
        let scripted = uc && items::forces_usecode(if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate }, o.shape, o.quality);
        if l.infos.get(o.shape).class == 6 && !locked && !scripted {
            if dist > 4 {
                self.status = format!("{name}太遠了，走近一點").into();
            } else {
                let key = (o.tx, o.ty, o.tz, o.shape);
                let empty = l.map.contents.get(&key).is_none_or(|v| v.is_empty());
                self.open_window(ContRef::top(Root::World(key)));
                self.status = if empty { format!("{name}是空的").into() } else { format!("打開了{name}").into() };
            }
            return;
        }
        if uc {
            if dist > 6 {
                self.status = format!("{name}太遠了，走近一點").into();
            } else {
                self.run_object(ci, i, cx);
            }
            return;
        }
        // 沒有用途的東西雙擊不會有事（Exult `Game_object::activate` 只跑 usecode）；撿起要用拖的。
        self.status = format!("{name}沒有反應").into();
        cx.notify();
    }

    /// 對 `objects[ci][i]` 執行它的 usecode：把附近的物件做成快照交給 VM，結束後把差異套回世界。
    pub(super) fn run_object(&mut self, ci: usize, i: usize, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        use rexult_data::vm::WorldObj;
        if let Ok(l) = &mut self.data {
            let o = l.map.objects[ci][i];
            // 搖櫃檯的鈴：顧店或服務生的人會過來（Exult 的增強功能）。
            if o.shape == rexult_data::bell::BELL_SHAPE && o.frame == rexult_data::bell::BELL_FRAME {
                l.map.ring_bell((o.tx, o.ty, o.tz));
            }
        }
        let Ok(l) = &self.data else { return };
        let item = l.map.objects[ci][i];
        let (ix, iy) = (item.tx as i32, item.ty as i32);
        let mut map = Vec::new();
        let mut base = Vec::new();
        let mut item_idx = 0;
        {
            for cj in rexult_data::map::chunks_near(ix, iy, SNAPSHOT) {
                for (j, o) in l.map.objects[cj].iter().enumerate() {
                    if o.kind == ObjKind::Npc || rexult_data::map::delta(ix, o.tx.into()).abs() > SNAPSHOT || rexult_data::map::delta(iy, o.ty.into()).abs() > SNAPSHOT {
                        continue;
                    }
                    if (cj, j) == (ci, i) {
                        item_idx = base.len();
                    }
                    map.push((cj, j, o.kind));
                    base.push(WorldObj {
                        shape: o.shape,
                        frame: o.frame,
                        quality: o.quality,
                        pos: (o.tx as i64, o.ty as i64, o.tz as i64),
                        removed: false,
                        created: false,
                        placed: false,
                        temporary: o.temporary,
                    });
                }
            }
        }
        let npc_pos: Vec<(usize, (i64, i64, i64))> = l.map.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| (n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64))).collect();
        let hour = (self.clock / 60) as i64;
        let shape = item.shape;
        self.session = Some(ObjSession { inv: None, inv_item: None, map, base: base.clone(), chained: self.from_script });
        let conts = self.push_items(cx);
        self.push_props(cx);
        if let Some(reach) = self.reach_check() {
            self.talk.update(cx, |t, _| t.set_reach(reach));
        }
        let minute = i64::from(self.clock % 60);
        self.talk.update(cx, |t, _| {
            t.set_minute(minute);
            t.start_object((item_idx, shape as u32, 1), base, &npc_pos, hour, conts);
        });
        if self.talk.read(cx).active() {
            self.talking = true; // 物件說了話（告示、書…）：顯示對話框，結束時再套用變更
            if self.talk.read(cx).targeting() {
                self.status = "請在地圖上點選目標（Esc 取消）".into();
            }
        } else {
            self.finish_object(cx);
        }
        cx.notify();
    }

    /// 使用背包第 `n` 件（吃、喝、讀…）：它當作主角腳下的物件執行 usecode；用掉就從背包移除。
    pub(super) fn use_item(&mut self, path: Vec<usize>, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        if node(&self.inventory, &path).is_some_and(|i| i.shape == 761) {
            self.open_spellbook(cx);
            return;
        }
        self.use_item_event(Root::Inv, path, 1, cx);
    }

    /// 對清單 `root` 裡 `path` 那件執行它的 usecode，事件是 `event`。
    pub(super) fn use_item_event(&mut self, root: Root, path: Vec<usize>, event: i64, cx: &mut Context<Self>) {
        self.call_on_item(root, path, None, event, cx);
    }

    /// 以清單裡的那件物品當 `item` 執行函式 `function`（`None` 是它自己外形的 usecode）。
    pub(super) fn call_on_item(&mut self, root: Root, path: Vec<usize>, function: Option<u16>, event: i64, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        use rexult_data::vm::WorldObj;
        if self.talking || self.session.is_some() {
            return;
        }
        let Some((&n, parent)) = path.split_last() else { return };
        let list = ContRef { root, path: parent.to_vec() };
        let Some((shape, frame, qty, item_quality)) = self.list(&list).get(n).map(|i| (i.shape, i.frame, i.quantity, i.quality)) else { return };
        if function.is_none() && !self.talk.read(cx).has_usecode(shape) {
            self.status = format!("{}不能這樣用", self.object_name(shape, frame, None, 1)).into();
            cx.notify();
            return;
        }
        let at_in_list = rexult_data::items::flatten(self.list(&ContRef::top(root))).1.iter().position(|p| *p == path);
        let Some((ax, ay)) = self.avatar() else { return };
        let Ok(l) = &self.data else { return };
        let az = l.map.npcs.first().map_or(0, |a| a.tz);
        let (ix, iy) = (ax as i32, ay as i32);
        let mut map = Vec::new();
        let mut base = Vec::new();
        {
            for cj in rexult_data::map::chunks_near(ix, iy, SNAPSHOT) {
                for (j, o) in l.map.objects[cj].iter().enumerate() {
                    if o.kind == ObjKind::Npc || rexult_data::map::delta(ix, o.tx.into()).abs() > SNAPSHOT || rexult_data::map::delta(iy, o.ty.into()).abs() > SNAPSHOT {
                        continue;
                    }
                    map.push((cj, j, o.kind));
                    base.push(WorldObj {
                        shape: o.shape,
                        frame: o.frame,
                        quality: o.quality,
                        pos: (o.tx as i64, o.ty as i64, o.tz as i64),
                        removed: false,
                        created: false,
                        placed: false,
                        temporary: o.temporary,
                    });
                }
            }
        }
        // 物品在誰身上，位置就算在那裡。
        let mut at = (ax as i64, ay as i64, az as i64);
        let owner = match root {
            Root::Inv => None,
            Root::Npc(num) => {
                let Some((index, n)) = l.map.npcs.iter().enumerate().find(|(_, n)| n.num == num) else { return };
                at = (n.cur.0.into(), n.cur.1.into(), n.tz.into());
                Some(Ok(index))
            }
            Root::World(key) => {
                let found = map.iter().position(|&(cj, j, _)| l.map.objects[cj].get(j).is_some_and(|o| (o.tx, o.ty, o.tz, o.shape) == key));
                let Some(k) = found else {
                    // 計時器自己呼叫的就安靜放棄。
                    if function.is_none() {
                        self.status = "太遠了".into();
                        cx.notify();
                    }
                    return;
                };
                at = (key.0.into(), key.1.into(), key.2.into());
                Some(Err(k))
            }
        };
        let item_idx = base.len();
        map.push((0, 0, ObjKind::Npc));
        let keeps_count = l.infos.get(shape).class == 3 || shape == KEY_SHAPE;
        base.push(WorldObj { shape, frame, quality: if keeps_count { qty.min(255) as u8 } else { item_quality }, pos: at, removed: false, created: false, placed: false, temporary: false });
        let npc_pos: Vec<(usize, (i64, i64, i64))> = l.map.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| (n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64))).collect();
        let hour = (self.clock / 60) as i64;
        self.session = Some(ObjSession { inv: Some((root, path, item_idx)), inv_item: Some((shape, frame, qty)), map, base: base.clone(), chained: self.from_script });
        let conts = self.push_items(cx);
        self.push_props(cx);
        self.talk.update(cx, |t, _| {
            t.set_held(item_idx, owner, at_in_list);
            t.set_minute(i64::from(self.clock % 60));
            t.start_object((item_idx, function.unwrap_or(shape).into(), event), base, &npc_pos, hour, conts);
        });
        if self.talk.read(cx).active() {
            self.talking = true;
            if self.talk.read(cx).targeting() {
                self.status = "請在地圖上點選目標（Esc 取消）".into();
            }
        } else {
            self.finish_object(cx);
        }
        cx.notify();
    }

    /// usecode 蛋啟動：以蛋當 item 執行函式 `fun`（事件 3 = egg_proximity）。
    pub(super) fn run_egg(&mut self, fun: u16, pos: (u16, u16, u8), shape: u16, frame: u8, cx: &mut Context<Self>) {
        self.run_function(fun, pos, (shape, frame), 3, Caller::Egg, cx);
    }
}
