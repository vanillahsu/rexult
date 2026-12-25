//! 背包、角色紙娃娃與容器 gump 視窗的建構與排列。

use super::*;

impl GameView {
    /// 蛇島的紙娃娃：回傳依序疊好的角色與裝備圖。`worn` 是（`READY.DAT` 欄位碼, shape, frame）。
    pub(super) fn paperdoll_children(&mut self, char_shape: u16, worn: &[(u8, u16, u8)], origin: (f32, f32)) -> Vec<gpui::AnyElement> {
        use rexult_data::monsters::slot;
        use rexult_data::paperdoll::spot::LHAND;
        let Some(pd) = self.paperdoll.clone() else { return Vec::new() };
        let spots: Vec<(i32, u16, u8)> = worn.iter().filter_map(|&(sl, sh, fr)| pd_spot(sl).map(|sp| (sp, sh, fr))).collect();
        let both = worn.iter().any(|w| w.0 == slot::BOTH);
        let has_weapon = spots.iter().any(|&(sp, sh, _)| sp == LHAND && self.data.as_ref().is_ok_and(|l| l.weapons.contains_key(&sh)));
        let k = self.scale as f32;
        let (bx, by) = (origin.0 + 26.0 * k, origin.1);
        let mut out = Vec::new();
        for l in pd.layers(char_shape, &spots, both, has_weapon) {
            let art = if l.pd { self.gump_art.get_pd(l.shape, l.frame) } else { self.gump_art.get(false, l.shape, l.frame) };
            let Some((im, w, h, xl, ya)) = art else { continue };
            let (left, top) = if l.pd { (bx + l.x as f32 * k - xl, by + l.y as f32 * k - ya) } else { (bx + l.x as f32 * k - w / 2.0, by + l.y as f32 * k - h / 2.0) };
            out.push(div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))).into_any_element());
        }
        out
    }

    /// 一件放在 gump 裡的物品（以中心座標 `center`，gump 錨點座標系）。
    pub(super) fn gump_item(
        &mut self,
        id: (&'static str, usize),
        (shape, frame, qty, quality): (u16, u8, u16, u8),
        (center, anchor, hot): ((i32, i32), (f32, f32), Option<f32>),
        cx: &mut Context<Self>,
        on_left: impl Fn(&mut Self, usize, &mut Context<Self>) + 'static,
    ) -> Option<gpui::AnyElement> {
        let (im, w, h, _, _) = self.gump_art.get(false, shape, frame)?;
        let (w, h) = hot.map_or((w, h), |sz| (sz, sz));
        let k = self.scale as f32;
        let (x, y) = (anchor.0 + center.0 as f32 * k - w / 2.0, anchor.1 + center.1 as f32 * k - h / 2.0);
        let n = id.1;
        let owner = match id.0 {
            "citem" => match self.cur_win {
                Win::Cont(id) => self.open.iter().find(|o| o.id == id).map(|o| o.r.clone()),
                _ => None,
            },
            "nitem" => self.npc_view.map(|num| ContRef::top(Root::Npc(num))),
            _ => Some(ContRef::top(Root::Inv)),
        }?;
        if self.is_container(shape) && !self.locked(shape) {
            // 主背包的內容就是背包視窗那一層，拖到它上面等於放進背包。
            let b = if self.is_main_pack(&owner, n) { owner.clone() } else { owner.child(n) };
            self.bag_rects.push((self.cur_win, b, self.cur_root.0 + x, self.cur_root.1 + y, w, h));
        }
        let name = self.object_name(shape, frame, Some(quality), units(shape, qty).max(1));
        let label_at = LabelAt::Gump((self.cur_root.0 + x) as i32, (self.cur_root.1 + y) as i32);
        Some(
            div()
                .id(id)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .cursor_pointer()
                .when(hot.is_none(), |d| d.child(img(im).w(px(w)).h(px(h))))
                .when(units(shape, qty) > 1, |d| d.child(div().absolute().right_0().bottom_0().text_size(px(8.0 * k)).font_weight(FontWeight::BOLD).text_color(rgb(0xffffff)).child(qty.to_string())))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                        // 等目標時不拿東西，這件就是目標。
                        if t.talking && t.talk.read(cx).targeting() {
                            t.target_item(owner.child(n), cx);
                            cx.stop_propagation();
                            return;
                        }
                        if ev.click_count >= 2 {
                            t.rt.labels.clear();
                            t.drag = None;
                            on_left(t, n, cx);
                            // 這一下可能剛開始等目標，別讓視窗把它當成點選。
                            cx.stop_propagation();
                        } else {
                            t.status = name.clone().into();
                            t.rt.labels.clear();
                            t.add_label(label_at, name.clone());
                            t.drag = Some(Drag { src: DragSrc::Item(owner.clone(), n), shape, frame, start: ev.position, pos: ev.position, active: false, amount: None });
                            cx.notify();
                            // 別讓點擊穿到下面的世界，否則地上的東西會跟著顯示第二個名字。
                            cx.stop_propagation();
                        }
                    }),
                )
                .into_any_element(),
        )
    }

    /// 背包（主角 gump）、背包容器與世界容器的原版風格畫面。
    pub(super) fn build_gumps(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        self.gump_rects.clear();
        self.bag_rects.clear();
        self.areas.clear();
        let mut wins = self.build_gumps_inner(cx);
        let z = self.z.clone();
        let depth = |w: Win| z.iter().position(|x| *x == w).map_or(0, |p| p + 1);
        wins.sort_by_key(|w| depth(w.0));
        self.gump_rects.sort_by_key(|r| depth(r.0));
        let mut out: Vec<gpui::AnyElement> = wins.into_iter().map(|w| w.1).collect();
        out.extend(self.label_elements());
        // 拖拉中的物品跟著滑鼠。
        if let Some((shape, frame, pos)) = self.drag.as_ref().filter(|d| d.active).map(|d| (d.shape, d.frame, d.pos)) {
            if let Some((im, w, h, _, _)) = self.gump_art.get(false, shape, frame) {
                let o = self.view_bounds().origin;
                out.push(div().absolute().left(px(f32::from(pos.x - o.x) - w / 2.0)).top(px(f32::from(pos.y - o.y) - h / 2.0)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))).into_any_element());
            }
        }
        out
    }

    pub(super) fn build_gumps_inner(&mut self, cx: &mut Context<Self>) -> Vec<(Win, gpui::AnyElement)> {
        let mut out: Vec<(Win, gpui::AnyElement)> = Vec::new();
        let k = self.scale as f32;
        let muted = rgb(0x2b1a0a);
        // 世界容器（箱子、屍體…）：靠左。
        let windows: Vec<(u32, ContRef)> = self.open.iter().map(|o| (o.id, o.r.clone())).collect();
        for (id, open) in windows {
            let items: Vec<(u16, u8, u16, u8)> = self.list(&open).iter().map(|it| (it.shape, it.frame, it.quantity, it.quality)).collect();
            let cshape = self.container_shape(&open).unwrap_or(801);
            let jaw = self.is_si && cshape == JAWBONE;
            let (g, area, check) = if jaw { (JAWBONE_GUMP, (0, 0, 138, 116), (26, 97)) } else { container_gump(cshape, self.is_si) };
            let win = Win::Cont(id);
            let Some((root, xl, ya)) = self.gump_frame(g, (8.0, 8.0), win, cx) else { continue };
            let origin = (xl, ya);
            let mut kids = Vec::new();
            let visible: Vec<usize> = (0..items.len()).filter(|&n| !is_hidden(items[n].0)).collect();
            self.areas.push((win, self.cur_root.0 + origin.0, self.cur_root.1 + origin.1, area));
            // 下顎骨：牙齒畫在固定的齒位上（影格就是第幾顆），後面九顆疊在前面的上面。
            let order: Vec<usize> =
                if jaw { (0..9).chain((9..18).rev()).flat_map(|t| visible.iter().copied().filter(|&n| items[n].1 as usize == t).collect::<Vec<_>>()).collect() } else { Vec::new() };
            if jaw {
                for &n in &order {
                    let t = items[n].1 as usize;
                    let (tx, ty) = (TOOTH_X[t.min(18)], TOOTH_Y[t.min(18)]);
                    let Some((im, w, h, xl, ya)) = self.gump_art.get(true, TOOTH_GUMP, t as u8) else { continue };
                    kids.push(div().absolute().left(px(origin.0 + tx as f32 * k - xl)).top(px(origin.1 + ty as f32 * k - ya)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))).into_any_element());
                    let (shape, frame, qty, quality) = items[n];
                    let from = open.clone();
                    let center = (tx + ((w / 2.0 - xl) / k) as i32, ty + ((h / 2.0 - ya) / k) as i32);
                    if let Some(e) = self.gump_item(("citem", n), (shape, frame, qty, quality), (center, origin, Some(w.min(h))), cx, move |t, n, cx| t.use_from_container(from.clone(), n, cx)) {
                        kids.push(e);
                    }
                }
            }
            let laid = if jaw { Vec::new() } else { self.lay_out(&open, &visible, area) };
            for (pos, &n) in laid.into_iter().zip(&visible) {
                let (shape, frame, qty, quality) = items[n];
                let from = open.clone();
                if let Some(e) = self.gump_item(("citem", n), (shape, frame, qty, quality), (pos, origin, None), cx, move |t, n, cx| t.use_from_container(from.clone(), n, cx)) {
                    kids.push(e);
                }
            }
            if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                kids.push(
                    div()
                        .id("close-cont")
                        .absolute()
                        .left(px(origin.0 + check.0 as f32 * k - cxl))
                        .top(px(origin.1 + check.1 as f32 * k - cya))
                        .w(px(w))
                        .h(px(h))
                        .cursor_pointer()
                        .child(img(im).w(px(w)).h(px(h)))
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.close_win(win);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            let title = self.item_name(cshape);
            if !jaw {
                kids.push(div().absolute().left(px(origin.0 + 8.0)).top(px(origin.1 + 8.0)).text_sm().text_color(muted).child(title).into_any_element());
            }
            out.push((win, root.children(kids).into_any_element()));
        }
        // 隊友的物品視窗（左下）：他的主角 gump（穿著的放在欄位上）加一個放其餘物品的背包。
        if let Some(num) = self.npc_view {
            let (strength, nshape, items): (i64, u16, Vec<Item>) =
                self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == num)).map_or((0, 0, Vec::new()), |n| (n.props[0], n.shape, n.items.clone()));
            let load = self.data.as_ref().ok().map_or(0, |l| total_weight(&items, &l.weights)) / 10;
            let worn = self.npc_worn(&items);
            let gshape = if self.is_si {
                PAPERDOLL
            } else {
                match nshape {
                    465 => 59,
                    487 => 61,
                    488 => 62,
                    489 => 60,
                    490 => 63,
                    721 => 57,
                    989 => 58,
                    _ => 65,
                }
            };
            let (gw, gh) = if gshape == PANEL || gshape == PAPERDOLL { (133.0 * k, 144.0 * k) } else { self.gump_art.get(true, gshape, 0).map_or((133.0 * k, 136.0 * k), |a| (a.1, a.2)) };
            let gy = (self.view_h - gh - 8.0).max(8.0);
            let mut shown = std::collections::HashSet::new();
            if let Some((root, xl, ya)) = self.gump_frame(gshape, (8.0, gy), Win::Npc, cx) {
                let origin = (xl, ya);
                let mut kids = Vec::new();
                if self.is_si {
                    let wl: Vec<(u8, u16, u8)> = worn.iter().map(|&(sl, n)| (sl, items[n].shape, items[n].frame)).collect();
                    kids.extend(self.paperdoll_children(nshape, &wl, origin));
                }
                for &(sl, n) in &worn {
                    let (shape, frame, qty) = (items[n].shape, items[n].frame, items[n].quantity);
                    let (pos, hot) = if self.is_si {
                        let Some(sp) = pd_spot(sl) else { continue };
                        let (hx, hy) = rexult_data::paperdoll::HOT[sp as usize];
                        ((hx + 26, hy), Some(22.0 * k))
                    } else {
                        let Some(pos) = actor_slot_pos(sl) else { continue };
                        (pos, None)
                    };
                    shown.insert(n);
                    if let Some(e) = self.gump_item(("nitem", n), (shape, frame, qty, items[n].quality), (pos, origin, hot), cx, |t, n, cx| t.use_from_npc(n, cx)) {
                        kids.push(e);
                    }
                }
                if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                    kids.push(
                        div()
                            .id("close-npc")
                            .absolute()
                            .left(px(origin.0 + 22.0 * k - cxl))
                            .top(px(origin.1 + (if self.is_si { 133.0 } else { 124.0 }) * k - cya))
                            .w(px(w))
                            .h(px(h))
                            .cursor_pointer()
                            .child(img(im).w(px(w)).h(px(h)))
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.npc_view = None;
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                }
                // 負重／上限，和聖者的視窗一樣（黑門的圖上是「CARRYING ＿ STONES」）。
                let weight = format!("{load}/{}", strength * 2);
                kids.push(
                    div()
                        .absolute()
                        .left(px(origin.0 + if self.is_si { 33.0 } else { 28.0 } * k))
                        .top(px(origin.1 + if self.is_si { 112.0 } else { 118.0 } * k))
                        .w(px(102.0 * k))
                        .flex()
                        .justify_center()
                        .text_sm()
                        .text_color(muted)
                        .child(weight)
                        .into_any_element(),
                );
                kids.extend(self.mode_button(num, origin, cx));
                if !self.is_si {
                    kids.extend(self.halo_button(num, HALO_BG, origin, cx));
                }
                out.push((Win::Npc, root.children(kids).into_any_element()));
            }
            let rest: Vec<usize> = (0..items.len()).filter(|n| !shown.contains(n) && !is_hidden(items[*n].shape)).collect();
            let (bg, area, _) = container_gump(801, self.is_si);
            let bh = self.gump_art.get(true, bg, 0).map_or(0.0, |a| a.2);
            if let Some((root, xl, ya)) = self.gump_frame(bg, (16.0 + gw, (self.view_h - bh - 8.0).max(8.0)), Win::NpcPack, cx) {
                let origin = (xl, ya);
                let mut kids = Vec::new();
                self.areas.push((Win::NpcPack, self.cur_root.0 + origin.0, self.cur_root.1 + origin.1, area));
                for (pos, &n) in self.lay_out(&ContRef::top(Root::Npc(num)), &rest, area).into_iter().zip(rest.iter()) {
                    let (shape, frame, qty) = (items[n].shape, items[n].frame, items[n].quantity);
                    if let Some(e) = self.gump_item(("nitem", n), (shape, frame, qty, items[n].quality), (pos, origin, None), cx, |t, n, cx| t.use_from_npc(n, cx)) {
                        kids.push(e);
                    }
                }
                out.push((Win::NpcPack, root.children(kids).into_any_element()));
            }
        }
        // 狀態 gump（左下）。
        if self.show_stats {
            let sh = if self.is_si { 42 } else { 47 };
            if let Some((_, _, h, _, _)) = self.gump_art.get(true, sh, 0) {
                let origin = (8.0, self.view_h - h - 8.0);
                // 開著隊友的物品視窗時看那位隊友。
                let who = self.npc_view.unwrap_or(0);
                // 蛇島在寒冷的地方，狀態板的影格顯示受凍程度。
                let chill = self.chill_frame(who, cx);
                if let Some((root, xl, ya)) = self.gump_frame_at(sh, chill, origin, Win::Stats, cx) {
                    let (name, p, lvl) = {
                        let l = self.data.as_ref().ok();
                        let a = l.and_then(|l| l.map.npcs.iter().find(|n| n.num == who && !n.unused));
                        let p = a.map_or([0i64; 10], |a| a.props);
                        let lvl = combat::level_of(p[8]);
                        (a.map_or(String::new(), |a| a.name.clone()), p, lvl)
                    };
                    let vals = [p[0], p[1], p[2], p[4], p[6], p[3], p[5], p[8], lvl, p[7]];
                    let ys = [17.0f32, 26.0, 35.0, 46.0, 55.0, 67.0, 76.0, 86.0, 95.0, 104.0];
                    let (ox, oy) = (xl, ya);
                    let fs = 9.0 * k;
                    let mut kids =
                        vec![div().absolute().left(px(ox + 30.0 * k)).top(px(oy + 5.0 * k)).w(px(95.0 * k)).flex().justify_center().text_size(px(fs)).text_color(muted).child(name).into_any_element()];
                    for (v, y) in vals.iter().zip(ys) {
                        kids.push(
                            div().absolute().left(px(ox)).top(px(oy + y * k - 1.0)).w(px(123.0 * k)).flex().justify_end().text_size(px(fs)).text_color(muted).child(v.to_string()).into_any_element(),
                        );
                    }
                    // 底部的狀態圖示（睡眠、中毒、魅惑、飢餓、保護、詛咒、麻痺）。
                    let flags = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == who && !n.unused)).map_or(0, |a| a.flags);
                    let has = |f: u32| flags >> f & 1 != 0;
                    let atts = [(has(1), 0u8), (has(8), 1), (has(2), 2), (p[9] <= 9, 3), (has(9), 4), (has(3), 5), (has(7), 6)];
                    let mut ax = 29.0f32;
                    for (on, frame) in atts {
                        if !on {
                            continue;
                        }
                        if let Some((im, w, h, _, _)) = self.gump_art.get(true, if self.is_si { 23 } else { 28 }, frame) {
                            kids.push(div().absolute().left(px(ox + ax * k)).top(px(oy + 130.0 * k)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))).into_any_element());
                            ax += w / k + 2.0;
                        }
                    }
                    if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                        kids.push(
                            div()
                                .id("close-stats")
                                .absolute()
                                .left(px(ox + 22.0 * k - cxl))
                                .top(px(oy + 124.0 * k - cya))
                                .w(px(w))
                                .h(px(h))
                                .cursor_pointer()
                                .child(img(im).w(px(w)).h(px(h)))
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.show_stats = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    out.push((Win::Stats, root.children(kids).into_any_element()));
                }
            }
        }
        out.extend(self.cstats_window(cx));
        // 法術書 gump。
        // 沒有法術書就沒有畫面可看。
        let avatar_book = self.avatar_book().map(|i| i.circles.unwrap_or_default());
        self.show_spells &= avatar_book.is_some();
        if self.show_spells {
            let book_spells = avatar_book.unwrap_or_default();
            let (book, spells0, lp, rp) = if self.is_si { (38u16, 28u16, 39u16, 40u16) } else { (43, 33, 44, 45) };
            if let Some((_, bw, _, _, _)) = self.gump_art.get(true, book, 0) {
                let origin = (((self.view_w - bw) / 2.0).max(8.0), 8.0);
                if let Some((root, ox, oy)) = self.gump_frame(book, origin, Win::Spells, cx) {
                    let page = self.spell_page.min(8);
                    let area = (36.0f32, 28.0f32, 102.0f32, 66.0f32);
                    let dims = self.gump_art.get(true, spells0, 0).map_or((44.0, 16.0, 0.0, 0.0), |a| (a.1 / k, a.2 / k, a.3 / k, a.4 / k));
                    let (spw, sph, sxl, syb) = dims;
                    let vert = ((area.3 - 4.0 * sph) / 4.0).floor();
                    let mut kids = Vec::new();
                    for sp in 0..8usize {
                        if book_spells[page] >> sp & 1 == 0 {
                            continue;
                        }
                        let ax = if sp < 4 { area.0 + sxl + 1.0 } else { area.0 + area.2 - (spw - sxl) - 2.0 };
                        let ay = area.1 + syb + (sph + vert) * (sp % 4) as f32;
                        if let Some((im, w, h, xl, ya)) = self.gump_art.get(true, spells0 + sp as u16, page as u8) {
                            let n = page * 8 + sp;
                            kids.push(
                                div()
                                    .id(("spellbtn", n))
                                    .absolute()
                                    .left(px(ox + ax * k - xl))
                                    .top(px(oy + ay * k - ya))
                                    .w(px(w))
                                    .h(px(h))
                                    .cursor_pointer()
                                    .child(img(im).w(px(w)).h(px(h)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                                            // 與 Exult 相同：單擊把書籤放在這個法術上，雙擊才施放。
                                            if ev.click_count >= 2 {
                                                t.cast_spell(n, cx);
                                            } else {
                                                t.spell_bookmark = Some(n as u8);
                                                t.describe_spell(n);
                                                cx.notify();
                                            }
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .into_any_element(),
                            );
                        }
                    }
                    // 藥材還能放幾次（Exult `Spellbook_gump::paint`）：黑門第 0 圈不標。
                    let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
                    let ring = self.worn.iter().any(|w| w.1 == 296).then(|| self.inventory.iter().find(|i| i.shape == 296).map(|i| (i.shape, i.frame))).flatten();
                    let ring = spells::reagent_ring(kind, ring);
                    if self.is_si || page > 0 {
                        for sp in 0..8usize {
                            if book_spells[page] >> sp & 1 == 0 {
                                continue;
                            }
                            let ax = if sp < 4 { area.0 + sxl + 1.0 } else { area.0 + area.2 - (spw - sxl) - 2.0 };
                            let ay = area.1 + syb + (sph + vert) * (sp % 4) as f32;
                            let left = spells::castable(kind, &self.inventory, page * 8 + sp, ring);
                            let text = match left {
                                0 => String::new(),
                                1000.. if self.is_si => "∞".to_string(),
                                1000.. => "999".to_string(),
                                n => n.to_string(),
                            };
                            kids.push(
                                div()
                                    .absolute()
                                    .left(px(ox + (ax + 1.0) * k - 40.0 * k))
                                    .top(px(oy + (ay - 4.0) * k))
                                    .w(px(40.0 * k))
                                    .flex()
                                    .justify_end()
                                    .text_size(px(6.0 * k))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(text)
                                    .into_any_element(),
                            );
                        }
                    }
                    // 書籤（紅絲帶）：在別頁時掛在書頁邊緣，在這一頁時垂在書籤的法術上。
                    if let Some(bm) = self.spell_bookmark {
                        let (bpage, s) = (usize::from(bm / 8), usize::from(bm % 8));
                        let left = if bpage == page { s < 4 } else { bpage < page };
                        let ribbon = if self.is_si { 37u16 } else { 42 };
                        let frame = if bpage == page { 1 + (s % 4) as u8 } else { 0 };
                        if let Some((im, w, h, _, _)) = self.gump_art.get(true, ribbon, frame) {
                            let bx = if left { area.0 + spw / 2.0 } else { area.0 + area.2 - spw / 2.0 - 2.0 };
                            kids.push(
                                div()
                                    .id("spell-bookmark")
                                    .absolute()
                                    .left(px(ox + bx * k))
                                    .top(px(oy + (area.1 - 14.0) * k))
                                    .w(px(w))
                                    .h(px(h))
                                    .cursor_pointer()
                                    .child(img(im).w(px(w)).h(px(h)))
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        // 點書籤翻到它那一頁並顯示法術明細。
                                        t.spell_page = bpage;
                                        t.describe_spell(usize::from(bm));
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                    let fs = 9.0 * k;
                    kids.push(
                        div()
                            .absolute()
                            .left(px(ox + 40.0 * k))
                            .top(px(oy + 18.0 * k))
                            .w(px(44.0 * k))
                            .flex()
                            .justify_center()
                            .text_size(px(fs))
                            .text_color(muted)
                            .child(format!("第{}圈", page + 1))
                            .into_any_element(),
                    );
                    for (btn, ax, ay, d) in [(lp, 43.0f32, 25.0f32, -1i32), (rp, 137.0, 25.0, 1)] {
                        if (d < 0 && page == 0) || (d > 0 && page >= 8) {
                            continue;
                        }
                        if let Some((im, w, h, xl, ya)) = self.gump_art.get(true, btn, 0) {
                            kids.push(
                                div()
                                    .id(("page", btn as usize))
                                    .absolute()
                                    .left(px(ox + ax * k - xl))
                                    .top(px(oy + ay * k - ya))
                                    .w(px(w))
                                    .h(px(h))
                                    .cursor_pointer()
                                    .child(img(im).w(px(w)).h(px(h)))
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.spell_page = (t.spell_page as i32 + d).clamp(0, 8) as usize;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                    if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                        kids.push(
                            div()
                                .id("close-spells")
                                .absolute()
                                .left(px(ox + 23.0 * k - cxl))
                                .top(px(oy + 42.0 * k - cya))
                                .w(px(w))
                                .h(px(h))
                                .cursor_pointer()
                                .child(img(im).w(px(w)).h(px(h)))
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.show_spells = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    out.push((Win::Spells, root.children(kids).into_any_element()));
                }
            }
        }
        if !self.show_inventory {
            return out;
        }
        // 主角 gump（右側）：裝備欄位 + 重量。
        let actor_shape = if self.is_si {
            PAPERDOLL
        } else if self.female {
            58
        } else {
            57
        };
        let aw = if self.is_si { 133.0 * k } else { self.gump_art.get(true, 57, 0).map_or(260.0, |a| a.1) };
        let actor_x = self.view_w - aw - 8.0 + if self.is_si { 0.0 } else { self.gump_art.get(true, 57, 0).map_or(0.0, |a| a.3) };
        let worn_idx: Vec<(u8, usize)> = self.worn.iter().filter_map(|&(sl, sh)| self.inventory.iter().position(|i| i.shape == sh).map(|n| (sl, n))).collect();
        let (load, cap) = {
            let l = self.data.as_ref().ok();
            let load = l.map_or(0, |l| total_weight(&self.inventory, &l.weights));
            (load / 10, l.and_then(|l| l.map.npcs.first()).map_or(0, |a| a.props[0] * 2))
        };
        let mut shown_in_actor = std::collections::HashSet::new();
        if let Some((root, xl, ya)) = self.gump_frame(actor_shape, (actor_x, 8.0), Win::Actor, cx) {
            let origin = (xl, ya);
            let mut kids = Vec::new();
            if self.is_si {
                let avshape = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or(721, |a| a.shape);
                let wl: Vec<(u8, u16, u8)> = worn_idx.iter().map(|&(sl, n)| (sl, self.inventory[n].shape, self.inventory[n].frame)).collect();
                kids.extend(self.paperdoll_children(avshape, &wl, origin));
            }
            for &(sl, n) in &worn_idx {
                let (shape, frame, qty) = (self.inventory[n].shape, self.inventory[n].frame, self.inventory[n].quantity);
                let (pos, hot) = if self.is_si {
                    let Some(sp) = pd_spot(sl) else { continue };
                    let (hx, hy) = rexult_data::paperdoll::HOT[sp as usize];
                    ((hx + 26, hy), Some(22.0 * k))
                } else {
                    let Some(pos) = actor_slot_pos(sl) else { continue };
                    (pos, None)
                };
                shown_in_actor.insert(n);
                if let Some(e) = self.gump_item(("worn", n), (shape, frame, qty, self.inventory[n].quality), (pos, origin, hot), cx, |t, n, cx| t.toggle_equip(n, cx)) {
                    kids.push(e);
                }
            }
            if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                kids.push(
                    div()
                        .id("close-inv")
                        .absolute()
                        .left(px(origin.0 + 22.0 * k - cxl))
                        .top(px(origin.1 + (if self.is_si { 133.0 } else { 124.0 }) * k - cya))
                        .w(px(w))
                        .h(px(h))
                        .cursor_pointer()
                        .child(img(im).w(px(w)).h(px(h)))
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.show_inventory = false;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            kids.push(
                div()
                    .absolute()
                    .left(px(origin.0 + if self.is_si { 33.0 } else { 28.0 } * k))
                    .top(px(origin.1 + if self.is_si { 112.0 } else { 118.0 } * k))
                    .w(px(102.0 * k))
                    .flex()
                    .justify_center()
                    .text_sm()
                    .text_color(muted)
                    .child(format!("{load}/{cap}"))
                    .into_any_element(),
            );
            kids.extend(self.mode_button(0, origin, cx));
            if !self.is_si {
                kids.extend(self.halo_button(0, HALO_BG, origin, cx));
            }
            out.push((Win::Actor, root.children(kids).into_any_element()));
        }
        // 背包 gump（主角 gump 左邊）：其餘的物品。
        let rest = self.pack_list(&shown_in_actor);
        let (bg, area, check) = container_gump(801, self.is_si);
        let (bw, bxl) = self.gump_art.get(true, bg, 0).map_or((260.0, 0.0), |a| (a.1, a.3));
        let pack_x = actor_x - aw.min(260.0) * 0.0 - bw - 12.0 + bxl;
        if let Some((root, xl, ya)) = self.gump_frame(bg, (pack_x.max(8.0), 8.0), Win::Pack, cx) {
            let origin = (xl, ya);
            let mut kids = Vec::new();
            self.areas.push((Win::Pack, self.cur_root.0 + origin.0, self.cur_root.1 + origin.1, area));
            for (pos, &n) in self.lay_out(&ContRef::top(Root::Inv), &rest, area).into_iter().zip(rest.iter()) {
                let (shape, frame, qty) = (self.inventory[n].shape, self.inventory[n].frame, self.inventory[n].quantity);
                if let Some(e) = self.gump_item(("pack", n), (shape, frame, qty, self.inventory[n].quality), (pos, origin, None), cx, |t, n, cx| {
                    let Some(sh) = t.inventory.get(n).map(|i| i.shape) else { return };
                    let eq = t.data.as_ref().is_ok_and(|l| l.ready.get(&sh).is_some_and(|&s| s != 0));
                    if t.is_container(sh) {
                        t.activate_container(ContRef::top(Root::Inv), n, sh, cx)
                    } else if eq {
                        t.toggle_equip(n, cx)
                    } else {
                        t.use_item(vec![n], cx)
                    }
                }) {
                    kids.push(e);
                }
            }
            let _ = check;
            kids.push(div().absolute().left(px(origin.0 + 8.0)).top(px(origin.1 + 8.0)).text_sm().text_color(muted).child(format!("背包（{} 件）", rest.len())).into_any_element());
            out.push((Win::Pack, root.children(kids).into_any_element()));
        }
        out
    }
}
