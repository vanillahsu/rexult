//! 通關結局（usecode `run_endgame`，流程照 Exult `BG_Game::end_game`）。
//! 黑門播 `ENDGAME.DAT` 的動畫與語音、`ENDSCORE.XMI` 的配樂；字幕和結語是自己寫的中文摘要，
//! 不收原版文字。原版播完接製作名單再離開遊戲，這裡是回到世界。
//! 蛇島的原版結局是另一套素材，這裡只顯示結語。

use super::*;
use rexult_data::fli::{self, Fli};
use std::time::Instant;

/// FLI 一格的毫秒數（原版速度值 7）。
const FRAME_MS: u64 = 70;

/// 一段畫面。
struct Cue {
    /// 動畫編號與要播的格；`None` 是全黑。
    fli: Option<(usize, usize, usize)>,
    /// 0 代表停到玩家按掉。
    ms: u64,
    caption: &'static str,
    /// `ENDGAME.DAT` 裡第幾段語音。
    speech: Option<usize>,
    /// `ENDSCORE.XMI` 裡第幾首。
    song: Option<usize>,
}

const fn cue(fli: Option<(usize, usize, usize)>, ms: u64, caption: &'static str) -> Cue {
    Cue { fli, ms, caption, speech: None, song: None }
}

const WON: &[Cue] = &[
    Cue { song: Some(1), ..cue(Some((0, 0, 0)), 16_800, "") },
    cue(Some((0, 1, 149)), 10_500, ""),
    Cue { speech: Some(0), ..cue(Some((0, 150, 203)), 5_000, "") },
    Cue { speech: Some(1), song: Some(2), ..cue(Some((1, 0, 50)), 10_500, "") },
    cue(None, 4_000, ""),
    cue(None, 4_000, ""),
    Cue { speech: Some(2), ..cue(Some((2, 0, usize::MAX)), 30_000, "") },
    cue(None, 10_000, ""),
    cue(None, 10_000, ""),
    cue(None, 10_000, ""),
    cue(None, 0, "通關\n不列顛尼亞暫時安全了。\n按一下回到世界。"),
];
const WON_SERPENT: &[Cue] = &[cue(None, 0, "通關\n蛇之島的故事到此告一段落。\n按一下回到世界。")];
const LOST: &[Cue] = &[cue(None, 0, "守護者降臨，不列顛尼亞淪陷。\n按一下回到世界。")];

/// 目前貼上畫面的那一格：（動畫, 格, 倍率）。
type Shown = ((usize, usize, u32), std::sync::Arc<gpui::RenderImage>);

pub(super) struct Ending {
    cues: &'static [Cue],
    at: usize,
    since: Instant,
    started: bool,
    flis: Vec<Fli>,
    voices: Vec<Vec<u8>>,
    score: Vec<u8>,
    /// 結束後要接回去的曲子。
    resume: Option<usize>,
    shown: Option<Shown>,
}

impl GameView {
    pub(super) fn begin_ending(&mut self, won: bool, cx: &mut Context<Self>) {
        let cues = match (won, self.is_si) {
            (false, _) => LOST,
            (true, true) => WON_SERPENT,
            (true, false) => WON,
        };
        let read = |name: &str| {
            let path = std::fs::read_dir(&self.static_dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))?;
            std::fs::read(path).ok()
        };
        let data = if cues.len() > 1 { read("ENDGAME.DAT").unwrap_or_default() } else { Vec::new() };
        let sections = fli::sections(&data);
        let flis = sections.iter().filter(|s| &s.0 == b"FLIC").filter_map(|s| Fli::parse(s.1)).collect();
        let voices = sections.iter().filter(|s| &s.0 == b"VOCF").map(|s| s.1.to_vec()).collect();
        let score = if cues.len() > 1 { read("ENDSCORE.XMI").unwrap_or_default() } else { Vec::new() };
        let resume = self.music.current;
        self.music.stop();
        self.music.hush();
        self.ending = Some(Ending { cues, at: 0, since: Instant::now(), started: false, flis, voices, score, resume, shown: None });
        cx.notify();
    }

    /// 玩家按掉：先跳到最後一段，再按一次結束。
    pub(super) fn skip_ending(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &mut self.ending else { return };
        self.music.hush();
        if e.at + 1 < e.cues.len() {
            (e.at, e.since, e.started) = (e.cues.len() - 1, Instant::now(), false);
        } else {
            let resume = e.resume;
            self.ending = None;
            self.music.stop();
            if let Some(t) = resume {
                self.music.play(t as i64, true);
            }
            self.status = "遊戲通關；要從頭再玩可以按「重新開始」".into();
        }
        cx.notify();
    }

    /// 時間到了換下一段，並放這段的配樂與語音。繪製和 tick 都會呼叫：視窗被遮住時不重畫。
    pub(super) fn step_ending(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &mut self.ending else { return };
        let Some(mut cue) = e.cues.get(e.at) else { return };
        if cue.ms > 0 && e.since.elapsed().as_millis() as u64 >= cue.ms {
            let Some(next) = e.cues.get(e.at + 1) else { return };
            (e.at, e.since, e.started, cue) = (e.at + 1, Instant::now(), false, next);
            cx.notify();
        }
        if !std::mem::replace(&mut e.started, true) {
            if let Some(n) = cue.song {
                self.music.play_score(&e.score, n);
            }
            if let Some(v) = cue.speech.and_then(|n| e.voices.get(n)) {
                self.music.speak_voc(v);
            }
        }
    }

    pub(super) fn ending_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.step_ending(cx);
        let e = self.ending.as_mut()?;
        let cue = e.cues.get(e.at)?;
        let k = self.scale as f32;
        let (w, h) = (320.0 * k, 200.0 * k);
        let (left, top) = ((self.view_w - w) / 2.0, (self.view_h - h) / 2.0);
        let mut layer = div().id("ending").occlude().absolute().top_0().left_0().right_0().bottom_0().bg(rgb(0x000000)).on_mouse_down(
            MouseButton::Left,
            cx.listener(|t, _, _, cx| {
                cx.stop_propagation();
                t.skip_ending(cx);
            }),
        );
        if let Some((n, from, to)) = cue.fli {
            if let Some(fli) = e.flis.get(n) {
                let step = (e.since.elapsed().as_millis() as u64 / FRAME_MS) as usize;
                // 尾格給 `usize::MAX` 的整段循環播放。
                let frame = if to == usize::MAX { step % fli.frames.len().max(1) } else { (from + step).min(to).min(fli.frames.len().saturating_sub(1)) };
                let key = (n, frame, self.scale);
                if e.shown.as_ref().is_none_or(|s| s.0 != key) {
                    if let Some(image) = fli.rgba(frame).and_then(|px| rexult_ui::make_image(&px, fli.width as u32, fli.height as u32, self.scale)) {
                        if let Some((_, old)) = e.shown.replace((key, image)) {
                            cx.drop_image(old, Some(window));
                        }
                    }
                }
                if let Some((_, image)) = &e.shown {
                    layer = layer.child(div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).child(img(image.clone()).w(px(w)).h(px(h))));
                }
            }
        }
        if !cue.caption.is_empty() {
            let text = div().flex().flex_col().items_center().text_color(rgb(0xf0e0b0)).text_size(px(9.0 * k)).children(cue.caption.lines().map(|l| div().child(l)));
            let area = div().absolute().left(px(0.0)).right(px(0.0)).flex().justify_center();
            // 有動畫時字幕放在畫面下方，全黑時置中。
            let area = if cue.fli.is_some() { area.top(px(top + h - 44.0 * k)) } else { area.top(px(self.view_h / 2.0 - 20.0 * k)) };
            layer = layer.child(area.child(text));
        }
        window.request_animation_frame();
        Some(layer.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{LOST, WON, WON_SERPENT};

    #[test]
    fn every_ending_stops_at_a_screen_the_player_closes() {
        for cues in [WON, WON_SERPENT, LOST] {
            assert_eq!(cues.last().map(|c| c.ms), Some(0));
            assert!(cues.iter().rev().skip(1).all(|c| c.ms > 0));
        }
    }
}
