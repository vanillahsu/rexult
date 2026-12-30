//! 開場之後、進遊戲之前的畫面：主選單、角色創建、製作名單（Exult `Game::show_menu`、
//! `new_game`、`TextScroller`）。圖形、字型和文字都在執行時讀 `MAINSHP.FLX`。

use super::*;
use crate::clock::Instant;
use rexult_data::flex::Flex;
use rexult_data::palette::Palette;
use rexult_data::shape::{parse_shape, Frame, TRANSPARENT};
use std::collections::HashMap;

const W: i32 = 320;
const H: i32 = 200;

/// `MAINSHP.FLX` 的項目。
const TITLE: usize = 0x02;
const INTRO_ITEM: usize = 0x04;
const NEW_GAME_ITEM: usize = 0x05;
const CREDITS_ITEM: usize = 0x06;
const RETURN_ITEM: usize = 0x07;
const JOURNEY_ITEM: usize = 0x08;
const MENU_FONT: usize = 0x09;
const SEX_LABEL: usize = 0x0a;
const SEX_VALUE: usize = 0x0b;
const NAME_LABEL: usize = 0x0c;
const CREDITS_TEXT: usize = 0x0e;
const QUOTES_TEXT: usize = 0x10;
const QUOTES_ITEM: usize = 0x11;
const ENDGAME_ITEM: usize = 0x12;
const SCROLL_PICTURES: usize = 0x14;
/// 蛇島的「頭像」標籤。
const PORTRAIT_LABEL: usize = 0x19;

/// 選單第一項的高度，之後每項往下 [`ITEM_STEP`]。
const MENU_TOP: i32 = 120;
const ITEM_STEP: i32 = 10;
/// 捲動字幕每格像素的毫秒數。
const SCROLL_MS: u64 = 120;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Choice {
    Intro,
    NewGame,
    Journey,
    Credits,
    Quotes,
    Endgame,
    /// 回到挑遊戲的畫面。
    Return,
}

impl Choice {
    fn shape(self) -> usize {
        match self {
            Choice::Intro => INTRO_ITEM,
            Choice::NewGame => NEW_GAME_ITEM,
            Choice::Journey => JOURNEY_ITEM,
            Choice::Credits => CREDITS_ITEM,
            Choice::Quotes => QUOTES_ITEM,
            Choice::Endgame => ENDGAME_ITEM,
            Choice::Return => RETURN_ITEM,
        }
    }
}

/// 選單的項目：名言要看完過製作名單、結局要通關過才出現（同原版）。
fn choices(quotes: bool, endgame: bool, can_leave: bool) -> Vec<Choice> {
    let mut v = vec![Choice::Intro, Choice::NewGame, Choice::Journey, Choice::Credits];
    v.extend(quotes.then_some(Choice::Quotes));
    v.extend(endgame.then_some(Choice::Endgame));
    v.extend(can_leave.then_some(Choice::Return));
    v
}

#[derive(Clone, Default)]
pub(super) enum Screen {
    #[default]
    Menu,
    NewGame,
    Scroll {
        lines: Arc<Vec<Line>>,
        since: Instant,
        credits: bool,
    },
}

/// 製作名單的一行：要印的圖，以及（`|` 分開的）幾段文字。
#[derive(Debug, PartialEq)]
pub(super) struct Line {
    picture: Option<usize>,
    /// 每段的對齊方式與內容。
    parts: Vec<(Align, Vec<u8>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Align {
    Indent,
    /// 靠右貼齊中線。
    BeforeCenter,
    Center,
    /// 從中線往右。
    AfterCenter,
}

/// `TextScroller` 的排版記號：`\C` `\L` `\R` 對齊、`\Pn` 插圖、`|` 同一行接下一段、`#x` 原樣輸出 x。
fn parse_line(raw: &[u8]) -> Line {
    let mut line = Line { picture: None, parts: Vec::new() };
    let (mut align, mut text) = (Align::Indent, Vec::new());
    let mut i = 0;
    while let Some(&c) = raw.get(i) {
        match (c, raw.get(i + 1)) {
            (b'\\', Some(b'P')) => {
                line.picture = raw.get(i + 2).filter(|d| d.is_ascii_digit()).map(|d| usize::from(d - b'0'));
                i += 3;
                continue;
            }
            (b'\\', Some(b'C')) => align = Align::Center,
            (b'\\', Some(b'L')) => align = Align::AfterCenter,
            (b'\\', Some(b'R')) => align = Align::BeforeCenter,
            (b'|', _) => {
                line.parts.push((align, std::mem::take(&mut text)));
                i += 1;
                continue;
            }
            (b'#', Some(&next)) => {
                if next != b'S' {
                    text.push(next);
                }
            }
            _ => {
                text.push(c);
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    if !text.is_empty() {
        line.parts.push((align, text));
    }
    line
}

/// 畫面素材。
pub(super) struct Art {
    main: Option<Flex>,
    faces: Vec<Frame>,
    /// 選單畫面的調色盤；黑門的頭像另用遊戲本身的調色盤。
    menu: Option<Palette>,
    face: Option<Palette>,
    cache: HashMap<usize, Vec<Frame>>,
}

impl Art {
    fn new(main: Vec<u8>, faces: Vec<u8>, menu: Option<Palette>, face: Option<Palette>) -> Self {
        let faces = Flex::from_bytes(faces).ok().and_then(|f| f.get(0).and_then(|d| parse_shape(d).ok())).unwrap_or_default();
        Self { main: Flex::from_bytes(main).ok(), faces, menu, face, cache: HashMap::new() }
    }

    fn frames(&mut self, entry: usize) -> &[Frame] {
        let main = &self.main;
        self.cache.entry(entry).or_insert_with(|| main.as_ref().and_then(|f| f.get(entry)).and_then(|d| parse_shape(d).ok()).unwrap_or_default())
    }

    fn size(&mut self, entry: usize, frame: usize) -> (i32, i32) {
        self.frames(entry).get(frame).map_or((0, 0), |f| (f.width as i32, f.height as i32))
    }

    /// 把影格的錨點放在 (x, y)。
    fn paint(&mut self, canvas: &mut [u8], entry: usize, frame: usize, x: i32, y: i32) {
        let Some(pal) = self.menu.clone() else { return };
        if let Some(f) = self.frames(entry).get(frame) {
            blit(canvas, f, &pal, x, y);
        }
    }

    fn text_width(&mut self, text: &[u8]) -> i32 {
        let font = self.frames(MENU_FONT);
        text.iter().filter_map(|&c| font.get(usize::from(c))).map(|f| f.width as i32 + 1).sum::<i32>().saturating_sub(1)
    }

    /// 用原版選單字型畫一段；`y` 是行的頂端。
    fn text(&mut self, canvas: &mut [u8], text: &[u8], mut x: i32, y: i32) {
        let Some(pal) = self.menu.clone() else { return };
        let font = self.frames(MENU_FONT);
        let ascent = font.iter().map(|f| f.yabove + 1).max().unwrap_or(0);
        for f in text.iter().filter_map(|&c| font.get(usize::from(c))) {
            blit(canvas, f, &pal, x + f.xleft, y + ascent - 1);
            x += f.width as i32 + 1;
        }
    }

    fn line_height(&mut self) -> i32 {
        self.frames(MENU_FONT).iter().map(|f| f.height as i32).max().unwrap_or(8)
    }
}

fn blit(canvas: &mut [u8], f: &Frame, pal: &Palette, x: i32, y: i32) {
    if f.width == 0 {
        return;
    }
    let (left, top) = (x - f.xleft, y - f.yabove);
    for (i, &p) in f.pixels.iter().enumerate() {
        if p == TRANSPARENT {
            continue;
        }
        let (px, py) = (left + (i as u32 % f.width) as i32, top + (i as u32 / f.width) as i32);
        if (0..W).contains(&px) && (0..H).contains(&py) {
            let at = (py * W + px) as usize * 4;
            if let Some(dst) = canvas.get_mut(at..at + 3) {
                dst.copy_from_slice(&pal.rgb(p as u8));
            }
        }
    }
}

fn black() -> Vec<u8> {
    [0, 0, 0, 255].repeat((W * H) as usize)
}

/// 主選單背景的標題圖，裁掉下面的空白；挑遊戲的畫面用。回傳影像與顯示的寬高。
pub(crate) fn title_picture(game: &rexult_data::game::GameDir, scale: u32) -> Option<(Arc<gpui::RenderImage>, f32, f32)> {
    let read = |name: &str| game.file(name).ok().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    let main = read("MAINSHP.FLX");
    let (file, entry) = if game.kind == GameKind::SerpentIsle { (main.clone(), 26) } else { (read("INTROPAL.DAT"), 6) };
    let palette = Flex::from_bytes(file).ok().and_then(|f| Palette::from_flex(&f, entry).ok());
    let mut canvas = black();
    Art::new(main, Vec::new(), palette, None).paint(&mut canvas, TITLE, 0, 0, 0);
    let row = W as usize * 4;
    let rows: Vec<usize> = canvas.chunks(row).enumerate().filter(|(_, r)| r.chunks(4).any(|p| p.iter().take(3).any(|&c| c > 40))).map(|(y, _)| y).collect();
    let (top, bottom) = (*rows.first()?, *rows.last()? + 1);
    let cut = canvas.get(top * row..bottom * row)?;
    let height = (bottom - top) as u32;
    let image = rexult_ui::make_image(cut, W as u32, height, scale)?;
    Some((image, (W as u32 * scale) as f32, (height * scale) as f32))
}

#[derive(Default)]
pub(super) struct Front {
    pub(super) screen: Screen,
    selected: usize,
    pub(super) can_leave: bool,
    /// 按了「踏上旅途」但還沒有任何存檔。
    notice: bool,
    art: Option<Art>,
    shown: Option<(u64, Arc<gpui::RenderImage>)>,
}

/// 一塊可以點的區域（原版座標）。
#[derive(Clone, Copy)]
struct Area {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl GameView {
    /// 存檔旁邊的記號檔（看完製作名單、通關）。
    fn front_flag(&self, name: &str) -> std::path::PathBuf {
        let stem = self.save_path.file_stem().and_then(|s| s.to_str()).unwrap_or("save");
        self.save_path.with_file_name(format!("{stem}-{name}.flg"))
    }

    pub(super) fn set_front_flag(&self, name: &str) {
        let path = self.front_flag(name);
        // 寫不進去只是少一個選單項目。
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, []);
    }

    fn menu_choices(&self) -> Vec<Choice> {
        choices(self.front_flag("quotes").exists(), self.front_flag("endgame").exists(), self.front.can_leave)
    }

    fn art(&mut self) -> &mut Art {
        if self.front.art.is_none() {
            let main = self.static_file("MAINSHP.FLX");
            let palettes = self.static_file("PALETTES.FLX");
            let game_palette = Flex::from_bytes(palettes).ok().and_then(|f| Palette::from_flex(&f, 0).ok());
            let (menu_file, entry) = if self.is_si { (main.clone(), 26) } else { (self.static_file("INTROPAL.DAT"), 6) };
            let menu = Flex::from_bytes(menu_file).ok().and_then(|f| Palette::from_flex(&f, entry).ok());
            let face = if self.is_si { menu.clone() } else { game_palette };
            self.front.art = Some(Art::new(main, self.static_file("FACES.VGA"), menu, face));
        }
        let (main, faces) = (Vec::new(), Vec::new());
        self.front.art.get_or_insert_with(|| Art::new(main, faces, None, None))
    }

    /// 放選單這幾個畫面的配樂。
    fn front_music(&mut self, credits: bool, quotes: bool) {
        let (file, entry) = match (self.is_si, credits, quotes) {
            (false, false, false) => ("INTRORDM.DAT", 3),
            (false, true, _) => ("INTRORDM.DAT", 4),
            (false, false, true) => ("INTRORDM.DAT", 5),
            (true, false, _) => ("MAINSHP.FLX", 28),
            (true, true, _) => ("MAINSHP.FLX", 30),
        };
        let song = Flex::from_bytes(self.static_file(file)).ok().and_then(|f| f.get(entry).map(<[u8]>::to_vec));
        match song {
            Some(song) => self.music.play_theme(&song),
            None => self.music.stop(),
        }
    }

    /// 回到主選單。
    pub(super) fn open_menu(&mut self, cx: &mut Context<Self>) {
        self.choosing = true;
        self.front.screen = Screen::Menu;
        self.front.notice = false;
        // 原版一進選單停在「踏上旅途」。
        self.front.selected = 2;
        self.name_focused = false;
        self.front_music(false, false);
        cx.notify();
    }

    fn open_new_game(&mut self, cx: &mut Context<Self>) {
        self.front.screen = Screen::NewGame;
        self.name_focused = false;
        cx.notify();
    }

    fn open_scroll(&mut self, credits: bool, cx: &mut Context<Self>) {
        let entry = if credits { CREDITS_TEXT } else { QUOTES_TEXT };
        let text = self.art().main.as_ref().and_then(|f| f.get(entry).map(<[u8]>::to_vec)).unwrap_or_default();
        let lines = text.split(|&c| c == b'\n').map(|l| parse_line(l.strip_suffix(b"\r").unwrap_or(l))).collect();
        self.front.screen = Screen::Scroll { lines: Arc::new(lines), since: Instant::now(), credits };
        self.front_music(credits, !credits);
        cx.notify();
    }

    /// 遊戲資料裡有任何一欄存檔才開讀檔面板。
    fn journey_onward(&mut self, cx: &mut Context<Self>) {
        if self.has_saves() {
            self.front.notice = false;
            self.toggle_saves(cx);
        } else {
            self.front.notice = true;
            cx.notify();
        }
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.front.notice = false;
        match choice {
            Choice::Intro => self.begin_intro(cx),
            Choice::NewGame => self.open_new_game(cx),
            Choice::Journey => self.journey_onward(cx),
            Choice::Credits => self.open_scroll(true, cx),
            Choice::Quotes => self.open_scroll(false, cx),
            Choice::Endgame => self.replay_ending(cx),
            Choice::Return => {
                self.cursor_art.hide_system(false);
                self.music.stop();
                cx.emit(LeaveGame);
            }
        }
    }

    /// 主選單和製作名單的按鍵；角色創建的按鍵留給名字輸入框。
    pub(super) fn front_key(&mut self, key: &str, cx: &mut Context<Self>) {
        if key == "f9" {
            self.load_game(cx);
            return;
        }
        match self.front.screen {
            Screen::Menu => {
                let choices = self.menu_choices();
                match key {
                    "up" => self.front.selected = (self.front.selected + choices.len() - 1) % choices.len(),
                    "down" | "tab" => self.front.selected = (self.front.selected + 1) % choices.len(),
                    "enter" | "space" => {
                        if let Some(&c) = choices.get(self.front.selected) {
                            self.choose(c, cx);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            }
            Screen::NewGame => {
                if key == "escape" {
                    self.open_menu(cx);
                }
            }
            Screen::Scroll { .. } => {
                if matches!(key, "escape" | "space" | "enter") {
                    self.open_menu(cx);
                }
            }
        }
    }

    pub(super) fn front_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        // 放得下的最大整數倍。
        let k = ((self.view_w / W as f32).min(self.view_h / H as f32).floor() as u32).max(1);
        let choices = self.menu_choices();
        self.front.selected = self.front.selected.min(choices.len() - 1);
        let (selected, female, is_si) = (self.front.selected, self.female, self.is_si);
        let screen = self.front.screen.clone();
        // 畫面沒變就沿用上一張。
        let key = match &screen {
            Screen::Menu => (selected as u64) << 8 | choices.len() as u64,
            Screen::NewGame => 1 << 32 | u64::from(female),
            Screen::Scroll { since, .. } => (2 << 32) | (since.elapsed().as_millis() as u64 / SCROLL_MS),
        } | u64::from(k) << 48;
        let mut areas: Vec<(&'static str, usize, Area)> = Vec::new();
        let art = self.art();
        let mut canvas = black();
        // 名單最後一行捲出畫面了沒。
        let mut finished = false;
        match &screen {
            Screen::Menu => {
                art.paint(&mut canvas, TITLE, 0, 0, 0);
                for (i, c) in choices.iter().enumerate() {
                    let y = MENU_TOP + i as i32 * ITEM_STEP;
                    let frame = usize::from(i == selected);
                    let (w, h) = art.size(c.shape(), frame);
                    art.paint(&mut canvas, c.shape(), frame, W / 2 - w / 2, y);
                    areas.push(("menu", i, Area { x: W / 2 - w / 2, y, w, h: h.max(ITEM_STEP) }));
                }
            }
            Screen::NewGame => {
                art.paint(&mut canvas, TITLE, 0, 0, 0);
                art.paint(&mut canvas, NAME_LABEL, 0, 10, 120);
                if is_si {
                    art.paint(&mut canvas, PORTRAIT_LABEL, 0, 10, 135);
                } else {
                    art.paint(&mut canvas, SEX_LABEL, 0, 10, 135);
                    art.paint(&mut canvas, SEX_VALUE, usize::from(female), 60, 135);
                }
                // 黑門：男、女；蛇島：同一種膚色的女、男（聖者外形是白人金髮那一組）。
                let face = usize::from(female != is_si);
                let (x, y) = if is_si { (300, 160) } else { (290, 171) };
                if let (Some(f), Some(pal)) = (art.faces.get(face), art.face.as_ref()) {
                    blit(&mut canvas, f, pal, x, y);
                    areas.push(("sex", 0, Area { x: x - f.xleft, y: y - f.yabove, w: f.width as i32, h: f.height as i32 }));
                }
                areas.push(("sex", 1, Area { x: 10, y: 133, w: 130, h: 12 }));
                art.paint(&mut canvas, JOURNEY_ITEM, 0, 10, 180);
                art.paint(&mut canvas, RETURN_ITEM, 0, 170, 180);
                areas.push(("start", 0, Area { x: 10, y: 178, w: 130, h: 14 }));
                areas.push(("return", 0, Area { x: 170, y: 178, w: 130, h: 14 }));
            }
            Screen::Scroll { lines, since, .. } => {
                let mut y = H - (since.elapsed().as_millis() as u64 / SCROLL_MS) as i32;
                let line_height = art.line_height() + 2;
                for line in lines.iter() {
                    if let Some(n) = line.picture {
                        let (w, h) = art.size(SCROLL_PICTURES, n);
                        if y + h > 0 && y < H {
                            art.paint(&mut canvas, SCROLL_PICTURES, n, W / 2 - w / 2, y);
                        }
                        y += h + 2;
                        if line.parts.is_empty() {
                            continue;
                        }
                    }
                    if y > -line_height && y < H {
                        for (align, text) in &line.parts {
                            let width = art.text_width(text);
                            let x = match align {
                                Align::Indent => 10,
                                Align::BeforeCenter => W / 2 - width,
                                Align::Center => W / 2 - width / 2,
                                Align::AfterCenter => W / 2,
                            };
                            art.text(&mut canvas, text, x, y);
                        }
                    }
                    y += line_height;
                }
                areas.push(("return", 1, Area { x: 0, y: 0, w: W, h: H }));
                finished = y <= 0;
            }
        }
        match screen {
            Screen::Scroll { credits, .. } if finished => {
                if credits {
                    self.set_front_flag("quotes");
                }
                self.open_menu(cx);
            }
            Screen::Scroll { .. } => window.request_animation_frame(),
            _ => {}
        }
        if self.front.shown.as_ref().is_none_or(|s| s.0 != key) {
            if let Some(image) = rexult_ui::make_image(&canvas, W as u32, H as u32, k) {
                if let Some((_, old)) = self.front.shown.replace((key, image)) {
                    cx.drop_image(old, Some(window));
                }
            }
        }

        let k = k as f32;
        let (w, h) = (W as f32 * k, H as f32 * k);
        let (left, top) = (((self.view_w - w) / 2.0).floor(), ((self.view_h - h) / 2.0).floor());
        let at = |a: Area| div().absolute().left(px(left + a.x as f32 * k)).top(px(top + a.y as f32 * k)).w(px(a.w as f32 * k)).h(px(a.h as f32 * k));
        let mut layer = div().id("front").occlude().absolute().top_0().bottom_0().left_0().right_0().bg(rgb(0x000000));
        if let Some((_, image)) = &self.front.shown {
            layer = layer.child(div().absolute().left(px(left)).top(px(top)).child(img(image.clone()).w(px(w)).h(px(h))));
        }
        for (kind, n, area) in areas {
            let spot = at(area).id((kind, n)).cursor_pointer();
            let choice = choices.get(n).copied();
            layer = layer.child(match kind {
                "menu" => spot
                    .on_mouse_move(cx.listener(move |t, _, _, cx| {
                        if std::mem::replace(&mut t.front.selected, n) != n {
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        if let Some(c) = choice {
                            t.choose(c, cx);
                        }
                    })),
                "sex" => spot.on_click(cx.listener(|t, _, _, cx| {
                    let female = !t.female;
                    t.set_gender(female, cx);
                })),
                "start" => spot.on_click(cx.listener(|t, _, _, cx| {
                    let female = t.female;
                    t.start_game(female, cx);
                })),
                _ => spot.on_click(cx.listener(|t, _, _, cx| t.open_menu(cx))),
            });
        }
        match screen {
            Screen::NewGame => {
                let field = at(Area { x: 56, y: 116, w: 150, h: 14 }).flex().items_center().text_color(rgb(0xf0e0b0)).border_b_1().border_color(rgb(0x6b4a1c));
                layer = layer.child(field.child(Input::new(&self.name_input).appearance(false)));
            }
            Screen::Menu if self.front.notice || self.status.starts_with("讀檔失敗") => {
                let note = div().absolute().left(px(left)).w(px(w)).top(px(top + 178.0 * k)).flex().justify_center().text_color(rgb(0xf0e0b0)).text_size(px(9.0 * k));
                let text = if self.front.notice { "要先開始新遊戲。".into() } else { self.status.clone() };
                layer = layer.child(note.child(text));
            }
            _ => {}
        }
        layer.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{choices, parse_line, Align, Choice, Line};

    #[test]
    fn quotes_and_endgame_appear_only_once_earned() {
        assert_eq!(choices(false, false, false), [Choice::Intro, Choice::NewGame, Choice::Journey, Choice::Credits]);
        assert_eq!(choices(true, true, true)[4..], [Choice::Quotes, Choice::Endgame, Choice::Return]);
    }

    #[test]
    fn scroller_markup_is_split_into_aligned_parts() {
        assert_eq!(parse_line(br"\Rleft|\Lright"), Line { picture: None, parts: vec![(Align::BeforeCenter, b"left".to_vec()), (Align::AfterCenter, b"right".to_vec())] });
        assert_eq!(parse_line(br"\C##one#S!"), Line { picture: None, parts: vec![(Align::Center, b"#one!".to_vec())] });
        assert_eq!(parse_line(br"\P1"), Line { picture: Some(1), parts: Vec::new() });
        assert_eq!(parse_line(b""), Line { picture: None, parts: Vec::new() });
    }
}
