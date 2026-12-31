//! 遊戲內嵌對話圖層（仿 Exult `Conversation`）：固定 320×200 透明圖層，等比例縮放置中疊在遊戲畫面上。

use super::{CloseTalk, Line, State, TalkView};
use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rexult_data::game::GameKind;

/// Exult 對話圖層的固定解析度與一行字的高度（font 0）。
const LAYER_W: f32 = 320.0;
const LAYER_H: f32 = 200.0;
const LINE_H: f32 = 9.0;

/// 直接疊在畫面上的字（原版對話沒有底）：四周描一圈黑邊，什麼背景上都看得清楚。
fn outlined(text: impl Into<SharedString>, color: Rgba) -> Div {
    let text: SharedString = text.into();
    let mut d = div().relative();
    for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        d = d.child(div().absolute().top(px(dy)).left(px(dx)).w_full().text_color(rgb(0x000000)).child(text.clone()));
    }
    d.child(div().text_color(color).child(text))
}

impl TalkView {
    /// 遊戲內對話畫面的大小（由外層在繪製時告知）。
    pub fn set_area_size(&mut self, width: f32, height: f32) {
        self.area_width = width;
        self.area_height = height;
    }

    /// 遊戲內的對話畫面（仿 Exult `Conversation`）：固定 320×200 的透明圖層，等比例縮放置中蓋在遊戲畫面上；
    /// 臉與台詞的位置、間隔照 `set_face_rect`／`show_avatar_choices` 的公式算。
    pub(super) fn render_compact(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.sign.is_some() || self.reading.is_some() || self.picture.is_some() {
            return div().into_any_element();
        }
        // 原版對話沒有底也沒有框：白字疊在畫面上，選項用淡金色，大張的臉用紅字。
        let ink = rgb(0xffffff);
        let keyword = rgb(0xffe27a);
        let red = rgb(0xff4040);
        let state = self.state.clone();
        let advance_on_click = matches!(state, State::Click);
        // 主角的臉只在選話時出現（Exult 的 `choices_active`）；平時畫出來會壓在說話的 NPC 臉上。
        let choosing = matches!(state, State::Choice(_));
        // 一張臉一格；沒有臉時（告示、書…）只有一段字。
        type Slot = (usize, Option<(i64, i64)>, Vec<(bool, String)>);
        let slots: Vec<Slot> = if self.faces_on.slots.is_empty() {
            let lines = self.log[self.page_start.min(self.log.len())..]
                .iter()
                .filter_map(|l| match l {
                    Line::Npc(t) => Some((false, t.clone())),
                    Line::Note(t) => Some((true, t.clone())),
                    Line::Avatar(_) => None,
                })
                .collect();
            vec![(0, None, lines)]
        } else {
            self.faces_on.slots.iter().map(|f| (f.slot, Some((f.shape, f.frame)), f.lines.clone())).collect()
        };
        // 圖層 320×200 等比例放進畫面並置中。
        let (aw, ah) = (self.area_width, self.area_height);
        let known = aw > 0.0 && ah > 0.0;
        let k = if known { (aw / LAYER_W).min(ah / LAYER_H) } else { 3.0 };
        let (ox, oy) = if known { ((aw - LAYER_W * k) / 2.0, (ah - LAYER_H * k) / 2.0) } else { (0.0, 0.0) };
        let font = LINE_H * 0.95 * k;
        // 圖層座標 → 畫面像素。
        let rect = |x: f32, y: f32, w: f32| div().absolute().left(px(ox + x * k)).top(px(oy + y * k)).w(px(w * k));
        let text_style = |d: Div| d.text_size(px(font)).line_height(px(LINE_H * k));
        let img_scale = if self.compact { 2.0 } else { 3.0 };
        let mut out: Vec<gpui::AnyElement> = Vec::new();
        // 每一格臉的位置（圖層座標）：臉 (x, y, w, h)、台詞框 (x, y, w, h)。
        let mut placed: Vec<([f32; 4], [f32; 4])> = Vec::new();
        for (idx, (slot, face, lines)) in slots.into_iter().enumerate() {
            let im = match face {
                Some(key) if self.face_frame == Some(key) && self.face_step.is_some() => self.face.clone(),
                Some(key) => {
                    if !self.face_cache.contains_key(&key) {
                        let im = self.face_image(key.0, key.1);
                        self.face_cache.insert(key, im);
                    }
                    self.face_cache.get(&key).cloned().flatten()
                }
                None => None,
            };
            let (fw, fh) = im.as_ref().map_or((32.0, 32.0), |i| {
                let z = i.size(0);
                (i32::from(z.width) as f32 / img_scale, i32::from(z.height) as f32 / img_scale)
            });
            let large = fw >= 119.0;
            // 前一格（Exult 的 `prev`）：槽號相鄰才算。
            let prev = if slot > 0 && idx > 0 { placed.get(idx - 1).copied() } else { None };
            let (fx, extra_w) = if large { ((LAYER_W - fw) / 2.0, 0.0) } else { (8.0, 4.0) };
            let (fy, extra_h) = if fh >= 142.0 {
                ((LAYER_H - fh) / 2.0, 0.0)
            } else if let Some((pf, pt)) = prev {
                let y = (pt[1] + pt[3]).max(pf[1] + pf[3]) + 2.0 * LINE_H;
                (if y + fh > LAYER_H - 1.0 { LAYER_H - fh - 1.0 } else { y }, 4.0)
            } else {
                (1.0, 4.0)
            };
            let face_rect = [fx, fy, fw + extra_w, fh + extra_h];
            let text_rect = if large {
                [LAYER_W / 5.0, 3.0 * (LAYER_H / 4.0), LAYER_W - 2.0 * (LAYER_W / 5.0), LAYER_H - 3.0 * (LAYER_H / 4.0) - 4.0]
            } else {
                [face_rect[0] + face_rect[2] + 3.0, face_rect[1] + 3.0, LAYER_W - face_rect[0] - face_rect[2] - 6.0, 4.0 * LINE_H]
            };
            placed.push((face_rect, [text_rect[0], text_rect[1], text_rect[2], 4.0 * LINE_H]));
            if let Some(im) = im {
                out.push(div().absolute().left(px(ox + fx * k)).top(px(oy + fy * k)).child(img(im).w(px(fw * k)).h(px(fh * k))).into_any_element());
            }
            let color = if large { red } else { ink };
            let speech = text_style(rect(text_rect[0], text_rect[1], text_rect[2]))
                .id(("npc-speech", idx))
                .flex()
                .flex_col()
                .when(large, |d| d.text_center())
                .children(lines.into_iter().map(|(note, t)| outlined(if note { format!("（{t}）") } else { t }, color)))
                .when(advance_on_click, |d| {
                    d.cursor_pointer().on_click(cx.listener(|t, _, _, cx| {
                        t.advance();
                        cx.notify();
                    }))
                });
            out.push(speech.into_any_element());
        }
        let choices: gpui::AnyElement = match state {
            State::Idle => div().into_any_element(),
            State::Click => div()
                .id("continue")
                .cursor_pointer()
                .child(outlined("▶ 繼續（點一下）", keyword))
                .on_click(cx.listener(|t, _, _, cx| {
                    t.advance();
                    cx.notify();
                }))
                .into_any_element(),
            // 遊戲畫面另外畫原版的拉桿（見 `GameView`）。
            State::Number(..) => outlined("拉動拉桿選數字，按打勾或 Enter 確定", ink).into_any_element(),
            State::Target => h_flex()
                .gap_2()
                .child(outlined("請在畫面上點選目標…", ink))
                .child(div().id("cancel-target").cursor_pointer().child(outlined("［取消］", keyword)).on_click(cx.listener(|t, _, _, cx| {
                    t.provide_target(None, None);
                    cx.notify();
                })))
                .into_any_element(),
            State::Choice(answers) => h_flex()
                .gap_x(px(4.0 * k))
                .flex_wrap()
                .children(answers.into_iter().enumerate().map(|(i, a)| {
                    div().id(("ans", i)).cursor_pointer().hover(|d| d.underline()).child(outlined(format!("○ {a}"), keyword)).on_click(cx.listener(move |t, _, _, cx| {
                        t.choose(i);
                        cx.notify();
                    }))
                }))
                .into_any_element(),
            State::Finished(_) => div().id("leave").cursor_pointer().child(outlined("▶ 離開對話", keyword)).on_click(cx.listener(|_, _, _, cx| cx.emit(CloseTalk))).into_any_element(),
        };
        // 主角的臉與選項（`show_avatar_choices`）：蛇島在左下；黑門接在最後一張 NPC 臉的下面。
        let avatar = self.avatar_face.clone();
        let (aw_px, ah_px) = avatar.as_ref().map_or((0.0, 0.0), |i| {
            let z = i.size(0);
            (i32::from(z.width) as f32 / img_scale, i32::from(z.height) as f32 / img_scale)
        });
        let serpent = self.game.kind == GameKind::SerpentIsle;
        let last = placed.last().copied();
        let (mut mx, my) = if serpent {
            (8.0, LAYER_H - 2.0 - ah_px)
        } else {
            let x = last.map_or(16.0, |(pf, _)| pf[0] + pf[2] + 4.0);
            let y = match last {
                Some((pf, pt)) => (pt[1] + pt[3]).max(pf[1] + pf[3]) + LINE_H,
                None => LAYER_H - ah_px - 3.0 * LINE_H,
            };
            (x, y)
        };
        mx = mx.min(LAYER_W - aw_px);
        if let Some(im) = avatar.filter(|_| choosing) {
            out.push(div().absolute().left(px(ox + mx * k)).top(px(oy + my * k)).child(img(im).w(px(aw_px * k)).h(px(ah_px * k))).into_any_element());
        }
        let (tx, ty) = (mx + aw_px + if aw_px > 0.0 { 8.0 } else { 0.0 }, my + 4.0);
        out.push(text_style(rect(tx, ty, LAYER_W - tx - 16.0)).child(choices).into_any_element());
        div().size_full().relative().children(out).into_any_element()
    }
}
