//! 通關結局（usecode `run_endgame`，流程照 Exult `BG_Game::end_game`）。
//! 黑門播 `ENDGAME.DAT` 的動畫與語音、`ENDSCORE.XMI` 的配樂。原版台詞和結局字卡的譯文放在
//! `translations/`，這裡不收；沒有譯文檔就沒有字幕、字卡整張跳過。原版播完接製作名單再離開遊戲，
//! 這裡是回到世界。
//! 蛇島的結局與片頭播 `INTRO.DAT`（時間表照 Exult `SI_Game::end_game`）；片頭只挑主要畫面，
//! 不是逐格重現。黑門的片頭是用圖形拼的，畫面在 `bg_intro`。

use super::bg_intro::{self as bg, Art};
use super::*;
use crate::clock::Instant;
use rexult_data::fli::{self, Fli};
use rexult_data::translation::VoiceCaptions;

/// FLI 一格的毫秒數（原版速度值 7）。
const FRAME_MS: u64 = 70;

/// 一段畫面。
struct Cue {
    /// 動畫編號與要播的格；`None` 是全黑。
    fli: Option<(usize, usize, usize)>,
    /// 0 代表停到玩家按掉。
    ms: u64,
    caption: &'static str,
    /// 原版文字的字卡編號；內容在字幕檔的 `段落名:card:N`。
    card: Option<u8>,
    /// `ENDGAME.DAT` 裡第幾段語音。
    speech: Option<usize>,
    /// 配樂檔裡第幾首。
    song: Option<usize>,
    /// 動畫一格幾毫秒。
    frame_ms: u64,
    /// 黑門片頭的哪一段（`bg_intro`）。
    art: Option<u8>,
}

const fn cue(fli: Option<(usize, usize, usize)>, ms: u64, caption: &'static str) -> Cue {
    Cue { fli, ms, caption, card: None, speech: None, song: None, frame_ms: FRAME_MS, art: None }
}

const WON: &[Cue] = &[
    Cue { song: Some(1), ..cue(Some((0, 0, 0)), 16_800, "") },
    cue(Some((0, 1, 149)), 10_500, ""),
    Cue { speech: Some(0), ..cue(Some((0, 150, 203)), 5_000, "") },
    Cue { speech: Some(1), song: Some(2), ..cue(Some((1, 0, 50)), 10_500, "") },
    card(0, 4_000),
    card(1, 4_000),
    Cue { speech: Some(2), ..cue(Some((2, 0, usize::MAX)), 30_000, "") },
    card(2, 10_000),
    card(3, 10_000),
    card(4, 10_000),
    cue(None, 0, "通關\n不列顛尼亞暫時安全了。\n按一下回到世界。"),
];
/// 整段重複播。
const LOOP: usize = usize::MAX;

/// 用第 `n` 段動畫的第 `from`～`to` 格，一格 `frame_ms`。
const fn scene(n: usize, from: usize, to: usize, frame_ms: u64, ms: u64, caption: &'static str) -> Cue {
    Cue { frame_ms, ..cue(Some((n, from, to)), ms, caption) }
}

/// 全黑畫面上的一張字卡。
const fn card(n: u8, ms: u64) -> Cue {
    Cue { card: Some(n), ..cue(None, ms, "") }
}

/// 字卡 `n` 的譯文；沒有譯文檔就沒有。
fn card_text<'a>(captions: &'a VoiceCaptions, show: &str, n: u8) -> Option<&'a str> {
    subtitle(captions.get(&format!("{show}:card:{n}"))?, u64::MAX)
}

/// 這次要播的畫面：沒有內容的字卡不播，免得停在全黑畫面。
fn playable(cues: &'static [Cue], captions: &VoiceCaptions, show: &str) -> Vec<&'static Cue> {
    cues.iter().filter(|c| c.card.is_none_or(|n| card_text(captions, show, n).is_some())).collect()
}

const fn voiced(speech: usize, c: Cue) -> Cue {
    Cue { speech: Some(speech), ..c }
}

// 字幕只描述畫面，不翻譯原版台詞。
const WON_SERPENT: &[Cue] = &[
    Cue { song: Some(0), ..scene(9, 0, LOOP, 75, 6_350, "") },
    scene(10, 0, 87, 95, 8_350, "大地之蛇現身"),
    voiced(7, scene(10, 88, 155, 95, 6_470, "失衡的力量歸於平衡")),
    voiced(8, scene(9, 0, LOOP, 75, 10_300, "各個世界免於毀滅")),
    scene(9, 0, LOOP, 75, 8_330, "杜普雷的犧牲沒有白費"),
    voiced(9, scene(11, 0, LOOP, 75, 7_900, "大蛇向聖者道別")),
    voiced(10, scene(11, 0, LOOP, 75, 1_200, "")),
    scene(13, 0, LOOP, 75, 6_500, "守護者找上門來"),
    voiced(11, scene(13, 0, LOOP, 75, 7_100, "他不甘心計畫再次落空")),
    voiced(12, scene(12, 0, LOOP, 75, 7_750, "聖者獨自漂浮在虛空中")),
    voiced(13, scene(13, 0, 59, 75, 4_500, "一隻巨手伸了過來")),
    voiced(14, scene(13, 60, 120, 75, 7_000, "新的恩怨就此開始")),
    cue(None, 0, "通關\n蛇島的故事到此告一段落。\n按一下回到世界。"),
];

/// 蛇島片頭：城堡、謁見廳、啟航、穿過蛇柱。
const SERPENT_INTRO: &[Cue] = &[
    Cue { song: Some(0), ..scene(0, 0, 0, 100, 3_000, "") },
    voiced(0, scene(1, 0, 2, 200, 6_000, "不列顛王的城堡")),
    voiced(1, scene(2, 0, 25, 120, 3_500, "")),
    voiced(2, scene(2, 26, 55, 120, 7_500, "")),
    voiced(3, scene(2, 56, 80, 120, 3_200, "")),
    voiced(4, scene(3, 0, 60, 100, 6_500, "")),
    voiced(5, scene(4, 0, LOOP, 100, 19_500, "守護者現身")),
    voiced(6, scene(5, 0, 60, 120, 7_500, "啟航，前往蛇島")),
    scene(6, 0, 60, 120, 7_300, ""),
    scene(7, 0, 60, 100, 6_100, ""),
];
const fn art(scene: u8, ms: u64) -> Cue {
    Cue { art: Some(scene), ..cue(None, ms, "") }
}

/// 黑門片頭：不列顛王呈獻、蝴蝶、守護者現身、電腦桌前、月之門。
const BLACK_INTRO: &[Cue] = &[
    art(bg::PRESENTS, 4_000),
    Cue { song: Some(0), ..art(bg::BUTTERFLY, 13_000) },
    Cue { song: Some(2), ..art(bg::APPEAR, 7_500) },
    Cue { speech: Some(0), ..art(bg::SPEAK, 47_500) },
    Cue { song: Some(1), ..art(bg::DESK, 7_000) },
    art(bg::MOONGATE, 17_000),
];
const LOST: &[Cue] = &[cue(None, 0, "守護者降臨，不列顛尼亞淪陷。\n按一下回到世界。")];

/// 目前貼上畫面的那一格：（動畫, 格, 倍率）。
type Shown = ((usize, usize, u32), std::sync::Arc<gpui::RenderImage>);

pub(super) struct Ending {
    cues: Vec<&'static Cue>,
    at: usize,
    since: Instant,
    started: bool,
    /// 依動畫在檔案裡的順序；解不開的留空位。
    flis: Vec<Option<Fli>>,
    voices: Vec<Vec<u8>>,
    score: Vec<u8>,
    /// 一首一個檔案的配樂（黑門片頭）；空的就用 `score` 裡的第幾首。
    songs: Vec<Vec<u8>>,
    /// 結束後要接回去的曲子。
    resume: Option<usize>,
    shown: Option<Shown>,
    art: Option<Art>,
    /// 從開場或主選單播的（片頭、重看結局）：播完回主選單。
    from_menu: bool,
    /// 字幕檔裡的段落名。
    show: &'static str,
    /// 正在（或剛剛）念的語音與開始時間。
    voice: Option<(usize, Instant)>,
    /// 作弊鍵看的：看完不算通關。
    cheat: bool,
    /// 是否為勝利結局（敗北結局關閉時不顯示通關訊息）。
    won: bool,
}

impl GameView {
    pub(super) fn begin_ending(&mut self, won: bool, cx: &mut Context<Self>) {
        let (cues, data, score): (_, &str, &str) = match (won, self.is_si) {
            (false, _) => (LOST, "", ""),
            (true, true) => (WON_SERPENT, "INTRO.DAT", "R_SEND.XMI"),
            (true, false) => (WON, "ENDGAME.DAT", "ENDSCORE.XMI"),
        };
        self.begin_show(cues, data, score, cx);
        if let Some(e) = &mut self.ending {
            e.won = won;
        }
        if won {
            // 主選單從此多一個「看結局」。
            self.set_front_flag("endgame");
        }
    }

    /// Exult 的 `show_endgame` 作弊（Ctrl-Alt-E）：直接看勝利結局，播完回到遊戲；不解鎖主選單的「看結局」。
    pub(super) fn cheat_ending(&mut self, cx: &mut Context<Self>) {
        let (cues, data, score): (_, &str, &str) = if self.is_si { (WON_SERPENT, "INTRO.DAT", "R_SEND.XMI") } else { (WON, "ENDGAME.DAT", "ENDSCORE.XMI") };
        self.begin_show(cues, data, score, cx);
        if let Some(e) = &mut self.ending {
            e.cheat = true;
        }
    }

    /// 主選單的「看結局」。
    pub(super) fn replay_ending(&mut self, cx: &mut Context<Self>) {
        self.begin_ending(true, cx);
        if let Some(e) = &mut self.ending {
            e.from_menu = true;
        }
    }

    /// 片頭：啟動時和主選單的「看片頭」。
    pub(super) fn begin_intro(&mut self, cx: &mut Context<Self>) {
        if self.is_si {
            self.begin_show(SERPENT_INTRO, "INTRO.DAT", "R_SINTRO.XMI", cx);
        } else {
            let art = Art::new(self.static_file("ENDSHAPE.FLX"), self.static_file("INTROPAL.DAT"));
            // 守護者的語音是整個檔案一段。
            let (voice, score) = (self.static_file("INTROSND.DAT"), self.static_file("INTRORDM.DAT"));
            // INTRORDM.DAT 是 FLEX，每一首一個項目。
            let score = rexult_data::flex::Flex::from_bytes(score).ok();
            self.begin_show(BLACK_INTRO, "", "", cx);
            if let Some(e) = &mut self.ending {
                e.art = art;
                e.voices = vec![voice];
                e.songs = score.map(|f| f.raw_entries().map(|s| s.map(<[u8]>::to_vec).unwrap_or_default()).collect()).unwrap_or_default();
            }
        }
        if let Some(e) = &mut self.ending {
            e.from_menu = true;
            e.show = "intro";
        }
    }

    /// 遊戲資料夾裡的檔案（不分大小寫）；沒有就是空的。
    pub(super) fn static_file(&self, name: &str) -> Vec<u8> {
        let path = std::fs::read_dir(&self.static_dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))));
        path.and_then(|p| std::fs::read(p).ok()).unwrap_or_default()
    }

    fn begin_show(&mut self, cues: &'static [Cue], data: &str, score: &str, cx: &mut Context<Self>) {
        let data = self.static_file(data);
        let sections = fli::sections(&data);
        let mut flis: Vec<Option<Fli>> = sections.iter().filter(|s| &s.0 == b"FLIC").map(|s| Fli::parse(s.1)).collect();
        // 沒帶調色盤的動畫沿用前一段的。
        let mut last = None;
        for fli in flis.iter_mut().flatten() {
            match last {
                Some(palette) if fli.palette == [[0; 3]; 256] => fli.palette = palette,
                _ => last = Some(fli.palette),
            }
        }
        let voices = sections.iter().filter(|s| &s.0 == b"VOCF").map(|s| s.1.to_vec()).collect();
        let score = self.static_file(score);
        let resume = self.music.current;
        self.music.stop();
        self.music.hush();
        // 片頭沒有字卡，所以段落名固定用結局的就好。
        let cues = playable(cues, &self.voice_captions, "endgame");
        self.ending = Some(Ending {
            cues,
            at: 0,
            since: Instant::now(),
            started: false,
            flis,
            voices,
            score,
            songs: Vec::new(),
            resume,
            shown: None,
            art: None,
            from_menu: false,
            show: "endgame",
            voice: None,
            cheat: false,
            won: false,
        });
        cx.notify();
    }

    /// 玩家按掉：開場和選單播的整段結束（同 Exult）；遊戲裡的結局先跳到最後一段，再按一次結束。
    pub(super) fn skip_ending(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &mut self.ending else { return };
        self.music.hush();
        if e.from_menu {
            self.ending = None;
            self.open_menu(cx);
        } else if e.at + 1 < e.cues.len() {
            (e.at, e.since, e.started) = (e.cues.len() - 1, Instant::now(), false);
        } else {
            let (resume, cheat, won) = (e.resume, e.cheat, e.won);
            self.ending = None;
            self.music.stop();
            if let Some(t) = resume {
                self.music.play(t as i64, true);
            }
            self.status = if cheat {
                "結局看完了"
            } else if won {
                "遊戲通關；要從頭再玩請重新開啟程式"
            } else {
                "已回到遊戲世界"
            }
            .into();
        }
        cx.notify();
    }

    /// 時間到了換下一段，並放這段的配樂與語音。繪製和 tick 都會呼叫：視窗被遮住時不重畫。
    pub(super) fn step_ending(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &mut self.ending else { return };
        let Some(mut cue) = e.cues.get(e.at).copied() else { return };
        if cue.ms > 0 && e.since.elapsed().as_millis() as u64 >= cue.ms {
            let Some(next) = e.cues.get(e.at + 1).copied() else {
                // 片頭沒有停住的最後一格，播完直接進選單。
                if e.from_menu {
                    self.skip_ending(cx);
                }
                return;
            };
            (e.at, e.since, e.started, cue) = (e.at + 1, Instant::now(), false, next);
            cx.notify();
        }
        if !std::mem::replace(&mut e.started, true) {
            if let Some(n) = cue.song {
                match e.songs.get(n) {
                    Some(song) => self.music.play_score(song, 0),
                    None => self.music.play_score(&e.score, n),
                }
            }
            if let Some(v) = cue.speech.and_then(|n| e.voices.get(n)) {
                self.music.speak_voc(v);
            }
            // 字幕跟著語音走，語音可能跨到下一段畫面；換到全黑的字卡就收掉。
            if let Some(n) = cue.speech {
                e.voice = Some((n, Instant::now()));
            } else if cue.fli.is_none() && cue.art.is_none() {
                e.voice = None;
            }
        }
    }

    pub(super) fn ending_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.step_ending(cx);
        let e = self.ending.as_mut()?;
        let cue = e.cues.get(e.at).copied()?;
        // 放得下的最大整數倍。
        let scale = ((self.view_w / 320.0).min(self.view_h / 200.0).floor() as u32).max(1);
        let k = scale as f32;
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
            if let Some(fli) = e.flis.get(n).and_then(Option::as_ref) {
                let step = (e.since.elapsed().as_millis() as u64 / cue.frame_ms.max(1)) as usize;
                // 尾格給 `usize::MAX` 的整段循環播放。
                let frame = if to == LOOP { step % fli.frames.len().max(1) } else { (from + step).min(to).min(fli.frames.len().saturating_sub(1)) };
                let key = (n, frame, scale);
                if e.shown.as_ref().is_none_or(|s| s.0 != key) {
                    if let Some(image) = fli.rgba(frame).and_then(|px| rexult_ui::make_image(&px, fli.width as u32, fli.height as u32, scale)) {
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
        if let (Some(scene), Some(art)) = (cue.art, e.art.as_mut()) {
            let tick = e.since.elapsed().as_millis() as u64 / bg::STEP_MS;
            let key = (100 + usize::from(scene), tick as usize, scale);
            if e.shown.as_ref().is_none_or(|s| s.0 != key) {
                let px = art.compose(scene, tick * bg::STEP_MS);
                if let Some(image) = rexult_ui::make_image(&px, bg::WIDTH as u32, bg::HEIGHT as u32, scale) {
                    if let Some((_, old)) = e.shown.replace((key, image)) {
                        cx.drop_image(old, Some(window));
                    }
                }
            }
            if let Some((_, image)) = &e.shown {
                layer = layer.child(div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).child(img(image.clone()).w(px(w)).h(px(h))));
            }
        }
        let spoken = e.voice.and_then(|(n, since)| subtitle(self.voice_captions.get(&format!("{}:{n}", e.show))?, since.elapsed().as_millis() as u64));
        let card = cue.card.and_then(|n| card_text(&self.voice_captions, e.show, n));
        let caption = spoken.or(card).unwrap_or(cue.caption);
        if !caption.is_empty() {
            let text =
                div().flex().flex_col().items_center().px_2().bg(gpui::rgba(0x000000aa)).text_color(rgb(0xf0e0b0)).text_size(px(9.0 * k)).children(caption.lines().map(|l| div().child(l.to_string())));
            let area = div().absolute().left(px(0.0)).right(px(0.0)).flex().justify_center();
            // 有畫面時字幕貼著畫面下緣，全黑時置中。
            let area = if cue.fli.is_some() || cue.art.is_some() { area.bottom(px(self.view_h - top - h + 4.0 * k)) } else { area.top(px(self.view_h / 2.0 - 20.0 * k)) };
            layer = layer.child(area.child(text));
        }
        if cue.fli.is_some() || cue.ms > 0 || e.voice.is_some() {
            window.request_animation_frame();
        }
        Some(layer.into_any_element())
    }
}

/// 語音播到第 `ms` 毫秒時的字幕；還沒到第一句或已經收掉就沒有。
fn subtitle(lines: &[(u64, String)], ms: u64) -> Option<&str> {
    lines.iter().take_while(|l| l.0 <= ms).last().map(|l| l.1.as_str()).filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{playable, subtitle, VoiceCaptions, BLACK_INTRO, LOST, SERPENT_INTRO, WON, WON_SERPENT};

    #[test]
    fn subtitles_follow_the_speech_clock() {
        let lines = [(250, "一".to_string()), (900, "二".to_string()), (2000, String::new())];
        assert_eq!(subtitle(&lines, 0), None);
        assert_eq!(subtitle(&lines, 250), Some("一"));
        assert_eq!(subtitle(&lines, 1999), Some("二"));
        assert_eq!(subtitle(&lines, 2000), None);
    }

    #[test]
    fn every_ending_stops_at_a_screen_the_player_closes() {
        for cues in [WON, WON_SERPENT, LOST] {
            assert_eq!(cues.last().map(|c| c.ms), Some(0));
            assert!(cues.iter().rev().skip(1).all(|c| c.ms > 0));
        }
    }

    #[test]
    fn cards_play_only_with_a_translation() {
        let mut captions = VoiceCaptions::new();
        let without = playable(WON, &captions, "endgame").len();
        assert_eq!(without, WON.iter().filter(|c| c.card.is_none()).count());
        captions.insert("endgame:card:0".into(), vec![(0, "字卡".into())]);
        assert_eq!(playable(WON, &captions, "endgame").len(), without + 1);
    }

    #[test]
    fn intros_run_to_the_menu_on_their_own() {
        for cues in [SERPENT_INTRO, BLACK_INTRO] {
            assert!(cues.iter().all(|c| c.ms > 0));
        }
    }
}
