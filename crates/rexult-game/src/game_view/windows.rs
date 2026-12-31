//! 視窗疊序、縮放模式、暫停判斷與 gump 外框（`gump_frame`、`raise`、`close_win`、`open_window`）。

use super::*;

impl GameView {
    /// 在畫面上畫出一個 gump：背景圖加一組絕對定位的子元素；`origin` 是 gump 錨點在畫面上的位置。
    pub(super) fn gump_frame(&mut self, shape: u16, origin: (f32, f32), win: Win, cx: &mut Context<Self>) -> Option<(gpui::Stateful<gpui::Div>, f32, f32)> {
        self.gump_frame_at(shape, 0, origin, win, cx)
    }

    /// 同 [`Self::gump_frame`]，背景用第 `frame` 個影格（沒有就用第一個）。
    pub(super) fn gump_frame_at(&mut self, shape: u16, frame: u8, origin: (f32, f32), win: Win, cx: &mut Context<Self>) -> Option<(gpui::Stateful<gpui::Div>, f32, f32)> {
        let k = self.scale as f32;
        let art = match shape {
            PANEL => None,
            PAPERDOLL => self.gump_art.get_pd(123, 0),
            _ => self.gump_art.get(true, shape, frame).or_else(|| self.gump_art.get(true, shape, 0)),
        };
        if art.is_none() && shape != PANEL {
            return self.gump_frame(PANEL, origin, win, cx);
        }
        let (w, h, xl, ya) = art.as_ref().map_or((133.0 * k, 136.0 * k, 0.0, 0.0), |a| (a.1, a.2, a.3, a.4));
        // 拖動過的位移；至少留一角在畫面裡。
        let off = self.win_off.get(&win).copied().unwrap_or_default();
        let x = (origin.0 - xl + off.0).clamp(40.0 - w, self.view_w - 40.0);
        let y = (origin.1 - ya + off.1).clamp(0.0, self.view_h - 30.0);
        // 超出畫面的部分不記，往回拖才會馬上跟著動。
        if off != (0.0, 0.0) {
            self.win_off.insert(win, (x - (origin.0 - xl), y - (origin.1 - ya)));
        }
        self.cur_win = win;
        self.cur_root = (x, y);
        self.gump_rects.push((win, x, y, w, h));
        let root = div()
            .id(("gump", win.num()))
            .occlude()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                    if t.talking && t.talk.read(cx).targeting() {
                        t.target_window(win, cx);
                        return;
                    }
                    // 雙擊可能剛開了新視窗，不能再把舊的拉到上面。
                    if ev.click_count < 2 {
                        t.raise(win);
                        if t.drag.is_none() {
                            let off = t.win_off.get(&win).copied().unwrap_or_default();
                            t.win_drag = Some((win, ev.position, off));
                        }
                        cx.notify();
                    }
                }),
            )
            // 與 Exult 相同：右鍵點視窗就關掉它。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |t, _, _, cx| {
                    t.close_win(win);
                    cx.notify();
                }),
            );
        let root = match art {
            Some(a) => root.child(img(a.0).w(px(w)).h(px(h))),
            None => root.bg(rgb(0x7a4f24)).border_2().border_color(rgb(0x3b2410)),
        };
        Some((root, xl, ya))
    }

    pub(super) fn raise(&mut self, win: Win) {
        self.z.retain(|w| *w != win);
        self.z.push(win);
    }

    pub(super) fn close_win(&mut self, win: Win) {
        match win {
            Win::Actor | Win::Pack => self.show_inventory = false,
            Win::Npc | Win::NpcPack => self.npc_view = None,
            Win::Stats => self.show_stats = false,
            Win::Spells => self.show_spells = false,
            Win::CStats => self.show_cstats = false,
            Win::Cont(id) => {
                self.open.retain(|o| o.id != id);
                self.win_off.remove(&win);
            }
        }
        self.drag = None;
    }

    /// 換下一種像素放大方式，做好的影像都丟掉重做。
    pub(super) fn cycle_scaling(&mut self, cx: &mut Context<Self>) {
        use rexult_ui::scale;
        let mode = scale::mode().next();
        scale::set_mode(mode);
        self.gump_art.drain_cache(&mut self.stale_images);
        self.cursor_art.drain_cache(&mut self.stale_images);
        self.sign_art.clear_cache(&mut self.stale_images);
        self.drop_area_art();
        let dropped = self.talk.update(cx, |t, _| t.refresh_images());
        self.stale_images.extend(dropped);
        self.status = format!("畫質：{}", mode.name()).into();
        self.save_prefs();
        self.dirty = true;
        cx.notify();
    }

    /// Shift-F3：整張地圖縮成 192×192 的圖存檔（Exult `write_minimap`）。
    pub(super) fn write_minimap(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let c = l.renderer.minimap(&l.map);
        self.status = viewport::save_screenshot(&c, "minimap").replace("截圖", "小地圖").into();
        cx.notify();
    }

    /// 把顯示偏好寫進 `prefs.txt`。
    pub(super) fn save_prefs(&self) {
        let (music_vol, sfx_vol, voice_vol) = self.music.volumes();
        let scale_mode = rexult_ui::scale::mode() as u8;
        crate::prefs::Prefs {
            gamma: self.gamma,
            zoom: self.zoom,
            face_stats: self.face_stats,
            exult_palette: self.exult_palette,
            fullscreen: self.fullscreen,
            music_vol,
            sfx_vol,
            voice_vol,
            scale_mode,
            muted: self.music.muted,
            hd2d: self.hd2d,
            hd2d_dof: self.hd2d_dof,
        }
        .save();
    }

    /// Cmd 加減：放大縮小畫面（Exult `increase_scaleval`），範圍由視窗大小與 2–8 倍決定。
    pub(super) fn change_zoom(&mut self, up: bool, cx: &mut Context<Self>) {
        self.zoom = (self.zoom + if up { 1 } else { -1 }).clamp(-6, 6);
        self.status = format!("倍率調整：{:+}", self.zoom).into();
        self.save_prefs();
        cx.notify();
    }

    /// Alt 加減：調亮度（Exult `change_gamma`，每次 0.1，範圍 0.4–2.5）。
    pub(super) fn change_gamma(&mut self, up: bool, cx: &mut Context<Self>) {
        self.gamma = (self.gamma + if up { 0.1 } else { -0.1 }).clamp(0.4, 2.5);
        self.status = format!("亮度：{:.1}", self.gamma).into();
        self.save_prefs();
        self.dirty = true;
        cx.notify();
    }

    /// Esc、施法時：全部關掉。
    pub(super) fn close_all(&mut self) {
        self.cheats.close();
        self.show_inventory = false;
        self.npc_view = None;
        self.show_stats = false;
        self.show_cstats = false;
        self.pick = None;
        self.show_spells = false;
        self.show_notes = false;
        self.show_guide = false;
        self.show_help = false;
        self.map_view_pin = None;
        self.close_saves();
        self.open.clear();
        self.drag = None;
        self.win_drag = None;
    }

    /// 開著任何視窗（Exult 的 gump 會暫停遊戲），或戰鬥中按了暫停。劇情進行中不停。
    /// 有劇情正在進行（昏迷、睡覺、對話、排隊的呼叫、會結束的 script、走到定點的回呼）。
    pub(super) fn story_running(&self) -> bool {
        self.rt.dying.is_some() || self.napping.is_some() || self.session.is_some() || !self.calls.is_empty() || !self.walks.is_empty() || self.scripts.iter().any(|r| self.story_script(r))
    }

    pub(super) fn paused(&self) -> bool {
        if self.confirm_quit {
            return true;
        }
        let story = self.story_running();
        let gump = self.cheats.showing()
            || self.saves_open()
            || self.show_inventory
            || self.npc_view.is_some()
            || self.show_stats
            || self.show_cstats
            || self.show_spells
            || self.show_notes
            || self.show_guide
            || self.show_help
            || self.map_view_pin.is_some()
            || self.split.is_some()
            || !self.open.is_empty();
        !story && (gump || self.combat && self.combat_paused)
    }

    /// 開一個容器視窗；已經開著就拉到最上面。
    pub(super) fn open_window(&mut self, r: ContRef) {
        let id = match self.open.iter().find(|o| o.r == r) {
            Some(o) => o.id,
            None => {
                self.next_win += 1;
                let id = self.next_win;
                let step = (self.open.len() % 8) as f32 * 28.0;
                self.win_off.insert(Win::Cont(id), (step, step));
                self.open.push(OpenCont { id, r });
                id
            }
        };
        self.raise(Win::Cont(id));
    }
}
