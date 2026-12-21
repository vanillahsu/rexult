//! 隊伍的頭像列與蛇島的戰鬥數值視窗（Exult `Face_stats`、`CombatStats_gump`）。

use super::*;

/// 頭像列的樣子：關、靠左直排、靠下橫排（Exult 還有更多種，這裡取最常用的兩種）。
use crate::prefs::FACE_MODES;
/// 戰鬥數值視窗的座標（Exult `CombatStats_gump`）：欄位起點、欄距、各列的 y。
const COL_X: f32 = 110.0;
const COL_DX: f32 = 29.0;
const ROW_Y: [f32; 7] = [15.0, 29.0, 42.0, 73.0, 87.0, 93.0, 106.0];
/// 戰鬥數值視窗的關閉鈕位置。
const CSTATS_CHECK: (f32, f32) = (23.0, 83.0);
/// 蛇島戰鬥數值視窗的 `GUMPS.VGA` 底圖：一位隊員是 58，每多一位加一。
const CSTATS_SHAPE: u16 = 58;

impl GameView {
    /// 聖者與在隊上的人（編號），最多 `max` 位。
    pub(super) fn party_nums(&self, max: usize) -> Vec<usize> {
        let Ok(l) = &self.data else { return Vec::new() };
        let mut out = vec![0];
        out.extend(l.map.npcs.iter().take(l.base_npcs).filter(|n| n.num > 0 && n.follow && !n.unused).map(|n| n.num));
        out.truncate(max);
        out
    }

    /// `R`：頭像列換下一種樣子。
    pub(super) fn cycle_face_stats(&mut self, cx: &mut Context<Self>) {
        self.face_stats = (self.face_stats + 1) % FACE_MODES;
        self.save_prefs();
        self.status = match self.face_stats {
            0 => "隊伍頭像：關",
            1 => "隊伍頭像：上方靠左",
            2 => "隊伍頭像：上方置中",
            3 => "隊伍頭像：上方靠右",
            _ => "隊伍頭像：左側直排",
        }
        .into();
        cx.notify();
    }

    /// 光環鈕（`GUMPS.VGA` 7，按下去是第二個影格）：戴上之後隊友優先打圍攻這個人的敵人；隊上只有一個人戴得到。
    pub(super) fn halo_button(&mut self, num: usize, (ax, ay): (f32, f32), (ox, oy): (f32, f32), cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let k = self.scale as f32;
        let on = self.data.as_ref().ok()?.map.npcs.iter().find(|n| n.num == num && !n.unused)?.protected;
        let (im, w, h, xl, ya) = self.gump_art.get(true, 7, u8::from(on))?;
        let button = div()
            .id(("halo", num * 16 + self.cur_win.num()))
            .absolute()
            .left(px(ox + ax * k - xl))
            .top(px(oy + ay * k - ya))
            .w(px(w))
            .h(px(h))
            .cursor_pointer()
            .child(img(im).w(px(w)).h(px(h)))
            .on_click(cx.listener(move |t, _, _, cx| {
                t.set_halo(num, !on);
                t.status = if on { "光環：取消" } else { "光環：隊友會優先保護他" }.into();
                cx.notify();
            }));
        Some(button.into_any_element())
    }

    /// 戴上或拿下光環；戴上時別人的要拿掉（Exult `Halo_button::activate`）。
    pub(super) fn set_halo(&mut self, num: usize, on: bool) {
        let Ok(l) = &mut self.data else { return };
        for n in l.map.npcs.iter_mut() {
            n.protected = on && n.num == num && !n.unused;
        }
    }

    /// `L`（蛇島）：戰鬥數值視窗開關。
    pub(super) fn toggle_cstats(&mut self, cx: &mut Context<Self>) {
        if self.is_si {
            self.show_cstats = !self.show_cstats;
            cx.notify();
        }
    }

    /// 人物 `num` 頭像要畫的 `FACES.VGA` 外形與影格。聖者的影格看性別（黑門 0 男 1 女，蛇島相反）。
    fn face_of(&self, num: usize) -> (u16, u8) {
        if num == 0 {
            let female_frame = u8::from(!self.is_si);
            (0, if self.female { female_frame } else { 1 - female_frame })
        } else {
            (num as u16, 0)
        }
    }

    /// 狀態圖示（`GUMPS.VGA` 的 statatts）的影格：睡眠、中毒、魅惑、飢餓、保護、詛咒、麻痺。
    pub(super) fn badge_frames(&self, who: usize) -> Vec<u8> {
        let Some(a) = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == who && !n.unused)) else { return Vec::new() };
        let has = |f: u32| a.flags >> f & 1 != 0;
        [(has(1), 0u8), (has(8), 1), (has(2), 2), (a.props[9] <= 9, 3), (has(9), 4), (has(3), 5), (has(7), 6)].into_iter().filter(|b| b.0).map(|b| b.1).collect()
    }

    /// 一格頭像：臉、生命與法力的橫條、狀態圖示。
    fn face_cell(&mut self, num: usize, (x, y): (f32, f32), cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let k = self.scale as f32;
        let (shape, frame) = self.face_of(num);
        let (hp, hp_max, mp, mp_max) = {
            let n = self.data.as_ref().ok()?.map.npcs.iter().find(|n| n.num == num && !n.unused)?;
            (n.props[3], n.props[0], n.props[5], n.props[6])
        };
        let face = self.gump_art.get_face(shape, frame);
        let (cw, ch) = (40.0 * k, 35.0 * k);
        let bar = |value: i64, max: i64, color: u32, top: f32| {
            let w = if max > 0 { (value.clamp(0, max) as f32 / max as f32) * cw } else { 0.0 };
            div().absolute().left(px(0.0)).top(px(top)).w(px(cw)).h(px(3.0 * k)).bg(rgb(0x202020)).child(div().w(px(w)).h(px(3.0 * k)).bg(rgb(color)))
        };
        let mut cell = div()
            .id(("face-cell", num))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(cw))
            .h(px(ch + 8.0 * k))
            .cursor_pointer()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, _: &MouseDownEvent, _, cx| {
                    if num == 0 {
                        t.show_inventory = !t.show_inventory;
                    } else {
                        t.npc_view = (t.npc_view != Some(num)).then_some(num);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(div().absolute().left(px(0.0)).top(px(0.0)).w(px(cw)).h(px(ch)).bg(rgb(0x101010)));
        if let Some((im, _, _, _, _)) = face {
            cell = cell.child(div().absolute().left(px(0.0)).top(px(0.0)).w(px(cw)).h(px(ch)).child(img(im).w(px(cw)).h(px(ch)).object_fit(gpui::ObjectFit::Contain)));
        }
        cell = cell.child(bar(hp, hp_max, 0xd02020, ch + 1.0 * k));
        if mp_max > 0 {
            cell = cell.child(bar(mp, mp_max, 0x3050e0, ch + 5.0 * k));
        }
        let mut bx = 0.0;
        for f in self.badge_frames(num) {
            if let Some((im, w, h, _, _)) = self.gump_art.get(true, if self.is_si { 23 } else { 28 }, f) {
                cell = cell.child(div().absolute().left(px(bx)).top(px(ch - h)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))));
                bx += w;
            }
        }
        Some(cell.into_any_element())
    }

    /// 隊伍頭像列（開著才畫）。
    pub(super) fn face_stats_ui(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        if self.face_stats == 0 || self.data.is_err() || self.choosing || self.ending.is_some() {
            return Vec::new();
        }
        let k = self.scale as f32;
        let (cw, chh) = (40.0 * k + 4.0 * k, 35.0 * k + 12.0 * k);
        let nums = self.party_nums(8);
        let count = nums.len();
        let mut out = Vec::new();
        for (i, num) in nums.into_iter().enumerate() {
            // Exult 的四種排法：上方靠左、上方置中、上方靠右（由右往左排）、左側直排（垂直置中）。
            let total = count as f32;
            let at = match self.face_stats {
                1 => (4.0 * k + i as f32 * cw, 2.0 * k),
                2 => ((self.view_w - total * cw) / 2.0 + i as f32 * cw, 2.0 * k),
                3 => (self.view_w - (i as f32 + 1.0) * cw - 4.0 * k, 2.0 * k),
                _ => (4.0 * k, (self.view_h - total * chh) / 2.0 + i as f32 * chh),
            };
            out.extend(self.face_cell(num, at, cx));
        }
        out
    }

    /// 戰鬥數值視窗（蛇島）：各隊員的臉、戰鬥模式、戰鬥技能與生命，以及聖者的魔法點數與法力。
    pub(super) fn cstats_window(&mut self, cx: &mut Context<Self>) -> Option<(Win, gpui::AnyElement)> {
        if !self.show_cstats || !self.is_si {
            return None;
        }
        let k = self.scale as f32;
        let nums = self.party_nums(6);
        let shape = CSTATS_SHAPE + nums.len().saturating_sub(1) as u16;
        let (_, _, h, _, _) = self.gump_art.get(true, shape, 0)?;
        let (root, ox, oy) = self.gump_frame(shape, (8.0, (self.view_h - h - 8.0).max(8.0)), Win::CStats, cx)?;
        let muted = rgb(0x2b1a0a);
        let fs = 9.0 * k;
        let num_at = |text: String, x: f32, y: f32| {
            div().absolute().left(px(ox + x * k)).top(px(oy + y * k - 1.0)).w(px(26.0 * k)).flex().justify_center().text_size(px(fs)).text_color(muted).child(text).into_any_element()
        };
        let mut kids = Vec::new();
        for (i, &num) in nums.iter().enumerate() {
            let (combat, health, mode) = {
                let n = self.data.as_ref().ok()?.map.npcs.iter().find(|n| n.num == num && !n.unused)?;
                (n.props[4], n.props[3], n.attack_mode)
            };
            let col = COL_X + i as f32 * COL_DX;
            let (fs_shape, fs_frame) = self.face_of(num);
            if let Some((im, w, h, _, _)) = self.gump_art.get_face(fs_shape, fs_frame) {
                let (fw, fh) = (26.0 * k, 26.0 * k);
                let _ = (w, h);
                kids.push(
                    div()
                        .absolute()
                        .left(px(ox + (col - 13.0) * k))
                        .top(px(oy + ROW_Y[0] * k))
                        .w(px(fw))
                        .h(px(fh))
                        .child(img(im).w(px(fw)).h(px(fh)).object_fit(gpui::ObjectFit::Contain))
                        .into_any_element(),
                );
            }
            kids.push(num_at(combat.to_string(), col - 1.0, ROW_Y[1]));
            kids.push(num_at(health.to_string(), col - 1.0, ROW_Y[2]));
            let _ = mode;
            kids.extend(self.mode_button_xy(num, (col + 1.0, ROW_Y[3]), (ox, oy), cx));
            kids.extend(self.halo_button(num, (col, ROW_Y[4]), (ox, oy), cx));
        }
        if let Some(a) = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()) {
            let (magic, mana) = (a.props[6], a.props[5]);
            kids.push(num_at(magic.to_string(), COL_X - 1.0, ROW_Y[5]));
            kids.push(num_at(mana.to_string(), COL_X - 1.0, ROW_Y[6]));
        }
        if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
            kids.push(
                div()
                    .id("close-cstats")
                    .absolute()
                    .left(px(ox + CSTATS_CHECK.0 * k - cxl))
                    .top(px(oy + CSTATS_CHECK.1 * k - cya))
                    .w(px(w))
                    .h(px(h))
                    .cursor_pointer()
                    .child(img(im).w(px(w)).h(px(h)))
                    .on_click(cx.listener(|t, _, _, cx| {
                        t.show_cstats = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        Some((Win::CStats, root.children(kids).into_any_element()))
    }
}
