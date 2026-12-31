//! `GameView` 的 gpui `Render` 實作：畫面合成、鍵鼠輸入綁定、對話疊層與游標。

use super::*;

impl Render for GameView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !window.is_window_active() {
            self.right.clear();
            self.key_walk = None;
        }
        if let Some((out, cycles)) = self.talk.update(cx, |t, _| t.take_fade()) {
            self.fade.set(out, cycles);
        }
        if self.fade.animating() {
            window.request_animation_frame();
        }
        self.play_speech(cx);
        let dark = self.fade.level();
        let cursor = self.cursor_overlay(window.is_window_active(), cx);
        if let Err(e) = &self.data {
            return div().p_4().child(format!("載入遊戲資料失敗：{e}")).into_any_element();
        }
        {
            // 依視窗大小決定畫面倍率與大小（全螢幕時放大）。
            let vp = window.viewport_size();
            let hud_pad = if self.show_hud { 96.0 } else { 26.0 };
            let (aw, ah) = ((f32::from(vp.width) - 26.0).max(480.0), (f32::from(vp.height) - hud_pad).max(320.0));
            let (scale, vw, vh) = viewport(aw, ah, self.zoom);
            if scale != self.scale || vw != self.view_w || vh != self.view_h {
                self.scale = scale;
                self.view_w = vw;
                self.view_h = vh;
                self.gump_art.set_scale(scale, &mut self.stale_images);
                self.dirty = true;
            }
        }
        if self.dirty || self.image.is_none() {
            self.render_view();
        }
        if let Some(old) = self.stale.take() {
            cx.drop_image(old, Some(window));
        }
        for old in self.stale_images.drain(..) {
            cx.drop_image(old, Some(window));
        }
        let talk_stale = self.talk.update(cx, |t, _| t.take_stale_images());
        for old in talk_stale {
            cx.drop_image(old, Some(window));
        }
        let naming = self.choosing && self.ending.is_none() && matches!(self.front.screen, front::Screen::NewGame);
        if naming && !self.name_focused {
            self.name_focused = true;
            self.name_input.update(cx, |s, cx| s.focus(window, cx));
        }
        // NPC 清單的搜尋框：打開時清空並取得焦點。
        let searching = self.cheats.npcs;
        if searching && !std::mem::replace(&mut self.search_focused, true) {
            self.cheat_search.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        }
        self.search_focused &= searching;
        if !self.talking && !naming && !searching && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let talking = self.talking;
        // 對話時收起視窗；等目標時留著，才點得到人像（Exult 也是）。
        let gumps_ui = if talking && !self.talk.read(cx).targeting() { Vec::new() } else { self.build_gumps(cx) };
        let clock = format!("{:02}:{:02}", self.clock / 60, self.clock % 60);

        v_flex()
            .size_full()
            .bg(rgb(theme::BG_WORLD))
            .when(self.show_hud, |root| {
                root.child(
                    h_flex()
                        .px_3()
                        .py_1()
                        .gap_2()
                        .items_center()
                        .bg(rgb(theme::HUD_BG))
                        .border_b_1()
                        .border_color(rgb(theme::HUD_BORDER))
                        // 開場畫面沒有工具列（留著位置，進遊戲時畫面大小不變）。
                        .when(self.choosing, |d| d.invisible())
                        .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(theme::HUD_TEXT)).child(clock))
                        .child(div().text_xs().text_color(rgb(theme::HUD_MUTED)).child(self.hp_text()))
                        .child(div().text_xs().text_color(rgb(0xd6c39c)).child(self.status.clone()))
                        .child(div().flex_1())
                        .child(theme::wood_btn("inv", format!("背包 {}", self.pack_count()), self.show_inventory).on_click(cx.listener(|t, _, _, cx| {
                            t.show_inventory = !t.show_inventory;
                            cx.notify();
                        })))
                        .child(theme::wood_btn("spells", "法術", self.show_spells).on_click(cx.listener(|t, _, _, cx| t.toggle_spells(cx))))
                        .child(theme::wood_btn("stats", "狀態", self.show_stats).on_click(cx.listener(|t, _, _, cx| {
                            t.show_stats = !t.show_stats;
                            cx.notify();
                        })))
                        .child(theme::wood_btn("notes", if self.notes_new { "筆記＊" } else { "筆記" }, self.show_notes).on_click(cx.listener(|t, _, _, cx| t.toggle_notes(cx))))
                        .child(theme::wood_btn("guide", "攻略", self.show_guide).on_click(cx.listener(|t, _, _, cx| t.toggle_guide(cx))))
                        .child(theme::wood_btn("combat", if self.combat { "戰鬥中" } else { "戰鬥" }, self.combat).on_click(cx.listener(|t, _, _, cx| {
                            t.combat = !t.combat;
                            t.combat_paused = false;
                            if t.combat {
                                t.rt.chat_with = None;
                                t.stop_barges();
                            }
                            cx.notify();
                        })))
                        .child(theme::wood_btn("saves", "存檔", self.saves.is_open()).on_click(cx.listener(|t, _, _, cx| t.toggle_saves(cx))))
                        .child(theme::wood_btn("help", "設定", self.show_help).on_click(cx.listener(|t, _, _, cx| {
                            if !t.talking {
                                t.show_help = !t.show_help;
                                cx.notify();
                            }
                        }))),
                )
            })
            .child(
                div()
                    .on_children_prepainted({
                        let e = cx.entity();
                        move |bs, _, cx| {
                            if let Some(b) = bs.iter().find(|b| f32::from(b.size.width) > 100.0) {
                                let b = *b;
                                e.update(cx, |t, _| t.img_bounds = b);
                            }
                        }
                    })
                    .id("game-surface")
                    .key_context("Game")
                    .on_action(cx.listener(|t, _: &Quit, _, cx| {
                        t.confirm_quit = true;
                        cx.notify();
                    }))
                    .track_focus(&self.focus)
                    .relative()
                    .mx_auto()
                    .w(px(self.view_w))
                    .h(px(self.view_h))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(theme::HUD_BORDER))
                    .bg(rgb(0x000000))
                    .when_some(self.image.clone(), |d, im| d.child(img(im).w(px(self.view_w)).h(px(self.view_h))))
                    .when(dark > 0.0, |d| d.child(div().absolute().top_0().left_0().w(px(self.view_w)).h(px(self.view_h)).bg(gpui::black().opacity(dark))))
                    .child({
                        let e = cx.entity();
                        {
                            let e2 = e.clone();
                            canvas(
                                move |b, _, cx| e.update(cx, |t, _| t.pre_bounds = b),
                                move |b, _, window, cx| {
                                    e2.update(cx, |t, _| t.surface_bounds = b);
                                    let (em, eu, rm, ru) = (e2.clone(), e2.clone(), e2.clone(), e2.clone());
                                    let (cm, cl) = (e2.clone(), e2.clone());
                                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            cm.update(cx, |t, cx| t.cursor_moved(Some(ev.position), cx));
                                        }
                                    });
                                    window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            cl.update(cx, |t, cx| t.cursor_moved(None, cx));
                                        }
                                    });
                                    window.on_mouse_event(move |ev: &MouseMoveEvent, _, _, cx| em.update(cx, |t, cx| t.drag_move(ev.position, cx)));
                                    // 右鍵走路看整個視窗的事件：移到 gump 上照走，放開一定收得到。
                                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            rm.update(cx, |t, _| {
                                                t.right.moved(ev.position, ev.pressed_button.is_none());
                                                match (ev.pressed_button, &mut t.left_walk) {
                                                    (Some(MouseButton::Left), Some(w)) => w.0 = ev.position,
                                                    (_, w) => *w = None,
                                                }
                                            });
                                        }
                                    });
                                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Right {
                                            ru.update(cx, |t, cx| t.right_up(ev.position, cx));
                                        }
                                    });
                                    window.on_mouse_event(move |ev: &MouseUpEvent, _, _, cx| {
                                        if ev.button == MouseButton::Left {
                                            eu.update(cx, |t, cx| {
                                                t.drag_end(ev.position, cx);
                                                // 按住走路時放開就停；只是點一下的照原路走到點上。
                                                if t.left_walk.take().is_some_and(|(_, at)| at.elapsed() >= LEFT_HOLD) {
                                                    t.path.clear();
                                                }
                                            });
                                        }
                                    });
                                },
                            )
                            .absolute()
                            .size_full()
                        }
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|t, ev: &MouseDownEvent, _, cx| {
                            t.shift_down = ev.modifiers.shift;
                            t.on_click(ev.position, ev.click_count, cx);
                            // 點在地面上（沒拿起東西、也不是對話）才算按住走路。
                            t.left_walk = (t.drag.is_none() && !t.talking && !t.path.is_empty()).then_some((ev.position, Instant::now()));
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, cx.listener(|t, ev: &MouseDownEvent, _, cx| t.right_down(ev.position, cx)))
                    .on_key_up(cx.listener(|t, ev: &KeyUpEvent, _, _| {
                        if arrow(ev.keystroke.key.as_str()).is_some_and(|d| t.key_walk == Some(d)) {
                            t.key_walk = None;
                        }
                    }))
                    .on_key_down(cx.listener(|t, ev: &KeyDownEvent, window, cx| {
                        let k = ev.keystroke.key.as_str();
                        if t.confirm_quit {
                            match k {
                                "y" | "enter" => {
                                    t.quitting = true;
                                    cx.quit();
                                }
                                "n" | "escape" => {
                                    t.confirm_quit = false;
                                    cx.notify();
                                }
                                _ => {}
                            }
                            return;
                        }
                        // Exult：Alt-Q／Alt-X 離開。
                        if matches!(k, "q" | "x") && (ev.keystroke.modifiers.platform || ev.keystroke.modifiers.alt) {
                            t.confirm_quit = true;
                            cx.notify();
                            return;
                        }
                        if t.split.is_some() {
                            match k {
                                "escape" => t.finish_split(false, cx),
                                "enter" => t.finish_split(true, cx),
                                "left" => {
                                    if let Some(s) = &mut t.split {
                                        s.value = (s.value - 1).max(1);
                                        cx.notify();
                                    }
                                }
                                "right" => {
                                    if let Some(s) = &mut t.split {
                                        s.value = (s.value + 1).min(s.max);
                                        cx.notify();
                                    }
                                }
                                _ => {}
                            }
                            return;
                        }
                        if t.ending.is_some() {
                            if matches!(k, "escape" | "space" | "enter") {
                                t.skip_ending(cx);
                            }
                            return;
                        }
                        // 開場畫面的按鍵不往下傳（不然取名打 f 會切全螢幕）。
                        if t.choosing {
                            if t.map_view_pin.is_some() {
                                if k == "escape" || k == "m" {
                                    t.map_view_pin = None;
                                    cx.notify();
                                }
                                return;
                            }
                            if t.saves_open() {
                                if matches!(k, "escape" | "f9") {
                                    t.close_saves();
                                    cx.notify();
                                }
                                if k == "f9" {
                                    t.load_game(cx);
                                }
                            } else {
                                t.front_key(k, cx);
                            }
                            return;
                        }
                        // 要在全螢幕鍵之前：NPC 搜尋框裡打 f 不能切全螢幕。
                        if t.cheats.showing() {
                            t.cheat_key(k, cx);
                            return;
                        }
                        // 模態面板開啟時攔截按鍵，避免 O 誤觸月亮之球或 Esc 關不掉面板。
                        if t.map_view_pin.is_some() {
                            if k == "escape" || k == "m" {
                                t.map_view_pin = None;
                                cx.notify();
                            }
                            return;
                        }
                        if t.saves_open() {
                            if k == "escape" || k == "o" || k == "s" {
                                t.close_saves();
                                cx.notify();
                            }
                            return;
                        }
                        if t.show_guide {
                            if k == "escape" || k == "g" {
                                t.show_guide = false;
                                cx.notify();
                            }
                            return;
                        }
                        if t.show_notes {
                            if k == "escape" || k == "n" {
                                t.show_notes = false;
                                cx.notify();
                            }
                            return;
                        }
                        if t.show_help && !t.talking {
                            if k == "escape" || k == "h" {
                                t.show_help = false;
                                cx.notify();
                            }
                            return;
                        }
                        let m = &ev.keystroke.modifiers;
                        // F4 在 macOS 被系統佔走，所以另外接 Cmd-Ctrl-F（macOS 的全螢幕慣例）。
                        if k == "f4" || (k == "enter" && m.alt) || (k == "f" && m.platform && m.control) {
                            t.fullscreen = !window.is_fullscreen();
                            t.save_prefs();
                            // 延後到本次按鍵事件處理結束再切全螢幕，避免 macOS 在 keyDown 內同步重入。
                            window.defer(cx, |w, _| w.toggle_fullscreen());
                            return;
                        }
                        if t.talking {
                            if !t.talk.read(cx).targeting() && t.talk.update(cx, |v, cx| v.key(k, cx)) {
                                return;
                            }
                            if k == "escape" {
                                if t.talk.read(cx).targeting() {
                                    t.talk.update(cx, |v, _| v.provide_target(None, None));
                                }
                                t.talking = false;
                                t.finish_object(cx);
                                cx.notify();
                            }
                            return;
                        }
                        if t.rt.wizard_eye > 0 {
                            match k {
                                "left" => t.move_eye(-4, 0, cx),
                                "right" => t.move_eye(4, 0, cx),
                                "up" => t.move_eye(0, -4, cx),
                                "down" => t.move_eye(0, 4, cx),
                                "escape" => t.end_wizard_eye(cx),
                                _ => {}
                            }
                            return;
                        }
                        match k {
                            // Exult：Alt 加方向鍵把畫面捲 16 格，Home 回到聖者身上。
                            "left" | "right" | "up" | "down" if ev.keystroke.modifiers.alt => {
                                if let Some((dx, dy)) = arrow(k) {
                                    t.move_eye(dx * 16, dy * 16, cx);
                                }
                            }
                            "home" if t.rt.wizard_eye == 0 => {
                                t.rt.camera = None;
                                t.dirty = true;
                                cx.notify();
                            }
                            "left" | "right" | "up" | "down" => {
                                // 系統的按鍵重複不用：步速固定，由 `avatar_tick` 接手。
                                if let Some(d) = arrow(k).filter(|_| !ev.is_held) {
                                    t.path.clear();
                                    t.key_slow = ev.keystroke.modifiers.shift;
                                    t.walk_key(d, cx);
                                    t.key_walk = Some(d);
                                    t.next_step = Instant::now() + Duration::from_millis(KEY_HOLD_MS);
                                }
                            }
                            "space" if t.combat => {
                                t.combat_paused = !t.combat_paused;
                                t.status = if t.combat_paused { "戰鬥暫停（空白鍵繼續）" } else { "戰鬥繼續" }.into();
                                cx.notify();
                            }
                            "space" | "enter" => t.talk_nearby(cx),
                            "escape" => {
                                t.close_all();
                                cx.notify();
                            }
                            "s" if ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt => t.save_game(cx),
                            "r" if ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt => t.load_game(cx),
                            // 作弊鍵（Exult 預設）：和作弊選單同一組動作。
                            "g" if ev.keystroke.modifiers.alt => t.cheat("1", cx),
                            "h" if ev.keystroke.modifiers.alt && !ev.keystroke.modifiers.control => t.cheat("2", cx),
                            "i" if ev.keystroke.modifiers.alt => t.cheat("3", cx),
                            "h" if ev.keystroke.modifiers.control && ev.keystroke.modifiers.alt => t.cheat("4", cx),
                            "l" if ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt => t.cheat("5", cx),
                            // Exult：Ctrl-Alt-P 扒竊、Ctrl-Alt-S 截圖。
                            "p" if ev.keystroke.modifiers.control && ev.keystroke.modifiers.alt => {
                                t.pickpocket = !t.pickpocket;
                                t.status = if t.pickpocket { "扒竊：開（雙擊任何人看他的物品）" } else { "扒竊：關" }.into();
                                cx.notify();
                            }
                            "s" if ev.keystroke.modifiers.control && ev.keystroke.modifiers.alt => {
                                t.screenshot = true;
                                t.dirty = true;
                                cx.notify();
                            }
                            "e" if ev.keystroke.modifiers.control && ev.keystroke.modifiers.alt => t.cheat_ending(cx),
                            // Exult：加減倍率（mac 沒有小鍵盤，用 Cmd 加減）。
                            "+" | "=" | "-" | "_" if ev.keystroke.modifiers.platform => t.change_zoom(matches!(k, "+" | "="), cx),
                            // Exult：Alt 加減亮度。
                            "+" | "=" | "-" | "_" if ev.keystroke.modifiers.alt && !ev.keystroke.modifiers.control => t.change_gamma(matches!(k, "+" | "="), cx),
                            // 日夜與天氣用 Exult 的調色盤（預設關）。
                            "d" if ev.keystroke.modifiers.control && ev.keystroke.modifiers.alt => {
                                t.hd2d = (t.hd2d + 1) % 3;
                                t.status = format!("HD-2D 氛圍模式：{}", hd2d::Hd2dMode::label(t.hd2d)).into();
                                t.save_prefs();
                                t.dirty = true;
                                cx.notify();
                            }
                            "l" if ev.keystroke.modifiers.control && ev.keystroke.modifiers.alt => {
                                t.exult_palette = !t.exult_palette;
                                t.status = if t.exult_palette { "日夜調色盤：Exult" } else { "日夜調色盤：簡化色調" }.into();
                                t.save_prefs();
                                t.dirty = true;
                                cx.notify();
                            }
                            // Exult：Ctrl-G 換性別。
                            "g" if ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt => t.set_gender(!t.female, cx),
                            "m" if ev.keystroke.modifiers.control && ev.keystroke.modifiers.alt => t.cheat("8", cx),
                            "m" if ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt => t.cheat("6", cx),
                            "t" if ev.keystroke.modifiers.control => t.cheat("7", cx),
                            "f3" if ev.keystroke.modifiers.shift => t.write_minimap(cx),
                            "f3" => t.cheat("8", cx),
                            "h" if ev.keystroke.modifiers.control => t.toggle_cheats(cx),
                            "f2" => t.toggle_cheats(cx),
                            "v" if ev.keystroke.modifiers.shift => {
                                let m = !t.music.muted;
                                t.music.set_muted(m);
                                t.save_prefs();
                                cx.notify();
                            }
                            "k" if ev.keystroke.modifiers.alt => t.start_pick(keys::Pick::Keys, cx),
                            _ if ev.keystroke.modifiers.control || ev.keystroke.modifiers.alt || ev.keystroke.modifiers.platform => {}
                            "w" => t.use_carried(keys::watch(t.is_si), cx),
                            "x" => t.use_carried(keys::SEXTANT, cx),
                            "g" => t.use_carried(keys::ABACUS, cx),
                            "p" => t.use_carried(keys::LOCKPICK, cx),
                            "m" => t.use_carried(keys::MAP, cx),
                            "o" if !t.is_si => t.use_carried(keys::ORB, cx),
                            "j" if t.is_si => t.use_carried(keys::JAWBONE, cx),
                            "l" if t.is_si => t.toggle_cstats(cx),
                            "f" => t.use_food(cx),
                            "k" if t.is_si => t.use_carried(keys::KEYRING, cx),
                            "k" => t.start_pick(keys::Pick::Keys, cx),
                            "t" => t.start_pick(keys::Pick::Target, cx),
                            "b" => t.toggle_spells(cx),
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" => t.show_member(k.parse::<usize>().map_or(0, |n| n - 1), cx),
                            "s" => t.toggle_saves(cx),
                            "n" => t.toggle_notes(cx),
                            "f5" => t.save_game(cx),
                            "f9" => t.load_game(cx),
                            "v" => t.cycle_scaling(cx),
                            "tab" => {
                                t.show_hud = !t.show_hud;
                                t.dirty = true;
                                cx.notify();
                            }
                            "h" => {
                                t.show_help = !t.show_help;
                                cx.notify();
                            }
                            "z" => {
                                t.show_stats = !t.show_stats;
                                cx.notify();
                            }
                            "r" => t.cycle_face_stats(cx),
                            "c" => {
                                t.combat = !t.combat;
                                t.combat_paused = false;
                                if t.combat {
                                    t.rt.chat_with = None;
                                    t.stop_barges();
                                }
                                cx.notify();
                            }
                            "i" => {
                                t.show_inventory = !t.show_inventory;
                                cx.notify();
                            }
                            _ => {}
                        }
                    }))
                    .children(self.face_stats_ui(cx))
                    .children((!talking).then(|| self.help_ui(cx)).flatten())
                    .children(gumps_ui)
                    .children(self.slider_ui(cx))
                    .children(self.sign_ui(cx))
                    .children(self.book_ui(cx))
                    .children(self.picture_ui(cx))
                    .children(self.ending_ui(window, cx))
                    .children((self.choosing && self.ending.is_none()).then(|| self.front_ui(window, cx)))
                    .children(self.saves_panel(cx))
                    .children(self.cheat_ui(cx))
                    .children(self.world_map_ui(cx))
                    .children(self.notes_ui(cx))
                    .children(self.guide_ui(cx))
                    .when(self.confirm_quit, |d| {
                        d.child(
                            div().id("quit-overlay").occlude().absolute().top_0().bottom_0().left_0().right_0().flex().items_center().justify_center().bg(gpui::rgba(0x00000099)).child(
                                v_flex()
                                    .gap_3()
                                    .p_5()
                                    .items_center()
                                    .bg(rgb(0xe8dab0))
                                    .border_2()
                                    .border_color(rgb(0x6b4a1c))
                                    .rounded_md()
                                    .text_color(rgb(0x2b1a0a))
                                    .child(div().text_xl().font_weight(FontWeight::BOLD).child("要離開遊戲嗎？"))
                                    .child(
                                        h_flex()
                                            .gap_6()
                                            .child(div().id("quit-yes").cursor_pointer().text_color(rgb(0x1b3fa6)).font_weight(FontWeight::BOLD).child("是（Y）").on_click(cx.listener(
                                                |t, _, _, cx| {
                                                    t.quitting = true;
                                                    cx.quit();
                                                },
                                            )))
                                            .child(div().id("quit-no").cursor_pointer().text_color(rgb(0x1b3fa6)).font_weight(FontWeight::BOLD).child("否（N）").on_click(cx.listener(
                                                |t, _, _, cx| {
                                                    t.confirm_quit = false;
                                                    cx.notify();
                                                },
                                            ))),
                                    ),
                            ),
                        )
                    })
                    .when(talking && !self.talk.read(cx).targeting(), |d| {
                        let size = self.view_bounds().size;
                        let (width, height) = (f32::from(size.width), f32::from(size.height));
                        self.talk.update(cx, |t, _| t.set_area_size(width, height));
                        d.child(div().absolute().top_0().bottom_0().left_0().right_0().child(self.talk.clone()))
                    })
                    .children(cursor),
            )
            .into_any_element()
    }
}
