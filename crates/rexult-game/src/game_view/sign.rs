//! `display_runes` 的告示、墓碑、路牌（原版 gump 加符文字型；版面照 Exult 的 `Sign_gump`）。

use super::*;
use rexult_data::book::paginate;
use rexult_data::font::{BitmapFont, CjkFont, TextRenderer, TextStyle};
use rexult_data::translation::sign_key;

/// 一行字：影像與（相對 gump 熱點的 x、y、寬、高），單位是原版像素。
type Line = (Arc<RenderImage>, i32, i32, u32, u32);

pub(super) struct SignArt {
    fonts: Option<Flex>,
    palette: Option<Palette>,
    /// 譯文裡的漢字原版字型畫不出來，需要時才載入系統字型。
    cjk: std::cell::OnceCell<Option<CjkFont>>,
    /// 目前這塊牌子畫好的字：`(內容, 倍率)` 相同就沿用。
    cache: Option<(SignKey, Vec<Line>)>,
    /// 目前這本書畫好的各面。
    book_cache: Option<(BookKey, Vec<Spread>)>,
    /// 牌子下方的中文說明（[`sign_key`] → 說明）。
    pub(super) captions: std::collections::HashMap<String, String>,
}

/// Exult `fontvga.cc` 的字距。
const LEADS: [i32; 11] = [-2, -1, 0, -1, 0, 0, -1, -2, -1, -1, 0];

/// 牌子放字的區域 `(x, y, 寬, 高)` 與字型編號。
fn layout(si: bool, gump: u16, serpentine: bool) -> ((i32, i32, i32, i32), usize) {
    let (wood, tomb, gold, scroll) = if si { (44, 45, 46, 49) } else { (49, 50, 51, 55) };
    let area = if gump == wood {
        (0, 4, 196, 92)
    } else if gump == tomb {
        (0, 8, 200, 112)
    } else if gump == gold {
        if si {
            (4, 4, 312, 96)
        } else {
            (0, 4, 232, 96)
        }
    } else if gump == scroll {
        (48, 30, 146, 118)
    } else {
        (0, 4, 196, 92)
    };
    let font = match (gump == gold, serpentine) {
        (true, true) => 10,
        (true, false) => 6,
        (false, true) => 8,
        (false, false) if gump == tomb => 3,
        _ => 1,
    };
    (area, font)
}

impl SignArt {
    pub(super) fn new(game: &GameDir) -> Self {
        let open = |n: &str| game.file(n).ok().and_then(|p| Flex::open(p).ok());
        let palette = open("PALETTES.FLX").and_then(|f| Palette::from_flex(&f, 0).ok());
        Self { fonts: open("FONTS.VGA"), palette, cjk: Default::default(), cache: None, book_cache: None, captions: Default::default() }
    }

    fn lines(&mut self, key: (u16, Vec<String>, bool, u32), si: bool, stale: &mut Vec<Arc<RenderImage>>) -> Vec<Line> {
        if let Some((k, v)) = &self.cache {
            if *k == key {
                return v.clone();
            }
        }
        let out = self.draw(&key, si).unwrap_or_default();
        if let Some((_, old)) = self.cache.replace((key, out.clone())) {
            stale.extend(old.into_iter().map(|(img, ..)| img));
        }
        out
    }

    pub(super) fn clear_cache(&mut self, stale: &mut Vec<Arc<RenderImage>>) {
        if let Some((_, lines)) = self.cache.take() {
            stale.extend(lines.into_iter().map(|(img, ..)| img));
        }
        if let Some((_, spreads)) = self.book_cache.take() {
            stale.extend(spreads.into_iter().flatten().map(|(img, ..)| img));
        }
    }

    fn draw(&self, (gump, text, serpentine, scale): &(u16, Vec<String>, bool, u32), si: bool) -> Option<Vec<Line>> {
        let ((ax, ay, aw, ah), font_no) = layout(si, *gump, *serpentine);
        let palette = self.palette.as_ref()?;
        let font = BitmapFont::from_shape_bytes(self.fonts.as_ref()?.get(font_no)?, LEADS[font_no]).ok()?;
        let (hi, lo) = font.extents();
        let height = hi + lo;
        let space = (ah - text.len() as i32 * height) / (text.len() as i32 + 1);
        let mut y = ay;
        let mut out = Vec::new();
        for line in text {
            y += space;
            if line.is_empty() {
                continue;
            }
            let canvas = if font.covers(line) {
                font.draw_line(line, palette)
            } else {
                let cjk = self.cjk.get_or_init(CjkFont::find_system).as_ref();
                let style = TextStyle { cjk_px: height.clamp(10, 16) as f32, color: [40, 26, 12], ..Default::default() };
                TextRenderer { latin: Some(&font), cjk, palette }.render(line, &style).ok()?
            };
            let (w, h) = (canvas.width, canvas.height);
            let image = make_image(&canvas.rgba, w, h, *scale)?;
            out.push((image, ax + (aw - w as i32) / 2, y + (height - h as i32) / 2, w, h));
            y += height;
        }
        Some(out)
    }
}

/// 一面書（左右兩欄）或一面卷軸上畫好的字；座標與大小是放大後的畫面像素。
type Spread = Vec<Line>;

/// `(卷軸, 蛇形, 內容, 倍率)`。
type SignKey = (u16, Vec<String>, bool, u32);
type BookKey = (bool, bool, String, u32);

impl SignArt {
    /// 書與卷軸的所有頁面（版面照 Exult 的 `Book_gump`／`Scroll_gump`）。
    pub(super) fn book(&mut self, key: BookKey, si: bool, stale: &mut Vec<Arc<RenderImage>>) -> &[Spread] {
        if self.book_cache.as_ref().is_none_or(|(k, _)| *k != key) {
            let pages = self.draw_book(&key, si).unwrap_or_default();
            if let Some((_, old)) = self.book_cache.replace((key, pages)) {
                stale.extend(old.into_iter().flatten().map(|(img, ..)| img));
            }
        }
        self.book_cache.as_ref().map_or(&[], |(_, v)| v)
    }

    fn draw_book(&self, (scroll, serpentine, text, scale): &(bool, bool, String, u32), si: bool) -> Option<Vec<Spread>> {
        let columns: &[(i32, i32, i32, i32)] = if *scroll { &[(51, 31, 142, 118)] } else { &[(35, 8, 125, 130), (173, 8, 125, 130)] };
        let &(_, _, width, height) = columns.first()?;
        let font_no = if *serpentine { 8 } else { 4 };
        let palette = self.palette.as_ref()?;
        let font = BitmapFont::from_shape_bytes(self.fonts.as_ref()?.get(font_no)?, LEADS[font_no]).ok()?;
        let text = text.replace('@', "\"");
        let cjk = if font.covers(&text.replace(['~', '*'], " ")) { None } else { self.cjk.get_or_init(CjkFont::find_system).as_ref() };
        let k = *scale as i32;
        let (hi, lo) = font.extents();
        // 漢字直接用畫面解析度畫（先畫原版大小再放大會糊掉）；英文用原版點陣字放大。
        let (line_height, width) = if cjk.is_some() { (13, width * k) } else { (hi + lo + 1, width) };
        let style = TextStyle { cjk_px: (12 * k) as f32, color: [40, 26, 12], ..Default::default() };
        let renderer = TextRenderer { latin: if cjk.is_some() { None } else { Some(&font) }, cjk, palette };
        let wrap = |s: &str| renderer.wrap(s, &style, width).lines().map(str::to_string).collect();
        let pages = paginate(&text, (height / line_height).max(1) as usize, columns.len(), *scroll, si, &wrap);
        pages
            .chunks(columns.len())
            .map(|spread| {
                let mut out = Vec::new();
                for (page, &(x, y, ..)) in spread.iter().zip(columns) {
                    for (i, line) in page.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
                        let (canvas, zoom) = if cjk.is_some() { (renderer.render(line, &style).ok()?, 1) } else { (font.draw_line(line, palette), *scale) };
                        let image = make_image(&canvas.rgba, canvas.width, canvas.height, zoom)?;
                        out.push((image, x * k, (y + i as i32 * line_height) * k, canvas.width * zoom, canvas.height * zoom));
                    }
                }
                Some(out)
            })
            .collect()
    }
}

impl GameView {
    /// 打開中的書或卷軸；點一下翻頁，最後一頁再點就收起來。
    pub(super) fn book_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.talking {
            return None;
        }
        let book = self.talk.read(cx).open_book()?.clone();
        // gumps.vga 的書與卷軸。
        let gump = match (self.is_si, book.scroll) {
            (false, false) => 32,
            (false, true) => 55,
            (true, false) => 27,
            (true, true) => 49,
        };
        let (base, bw, bh, bxl, bya) = self.gump_art.get(true, gump, 0)?;
        let pages = self.sign_art.book((book.scroll, book.serpentine, book.text, self.scale), self.is_si, &mut self.stale_images);
        let count = pages.len();
        let lines = pages.get(book.page).cloned().unwrap_or_default();
        self.talk.update(cx, |t, _| t.set_spreads(count));
        let origin = ((self.view_w - bw) / 2.0 + bxl, (self.view_h - bh) / 2.0 + bya);
        Some(
            div()
                .id("book")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .on_click(cx.listener(|t, _, _, cx| {
                    t.talk.update(cx, |talk, cx| talk.dismiss_sign(cx));
                    cx.notify();
                }))
                .child(div().absolute().left(px(origin.0 - bxl)).top(px(origin.1 - bya)).w(px(bw)).h(px(bh)).child(img(base).w(px(bw)).h(px(bh))))
                .children(lines.into_iter().map(|(image, x, y, w, h)| {
                    let (w, h) = (w as f32, h as f32);
                    div().absolute().left(px(origin.0 + x as f32)).top(px(origin.1 + y as f32)).w(px(w)).h(px(h)).child(img(image).w(px(w)).h(px(h)))
                }))
                .into_any_element(),
        )
    }

    pub(super) fn sign_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.talking {
            return None;
        }
        let (gump, text, serpentine) = self.talk.read(cx).sign()?.clone();
        let k = self.scale as f32;
        let (base, bw, bh, bxl, bya) = self.gump_art.get(true, gump, 0)?;
        let caption = self.sign_art.captions.get(&sign_key(&text)).cloned();
        let lines = self.sign_art.lines((gump, text, serpentine, self.scale), self.is_si, &mut self.stale_images);
        // gump 放在畫面中央；`origin` 是它的熱點。
        let origin = ((self.view_w - bw) / 2.0 + bxl, (self.view_h - bh) / 2.0 + bya);
        Some(
            div()
                .id("sign")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                // 點任何地方就收起來。
                .on_click(cx.listener(|t, _, _, cx| {
                    t.talk.update(cx, |talk, cx| talk.dismiss_sign(cx));
                    cx.notify();
                }))
                .child(div().absolute().left(px(origin.0 - bxl)).top(px(origin.1 - bya)).w(px(bw)).h(px(bh)).child(img(base).w(px(bw)).h(px(bh))))
                .children(lines.into_iter().map(|(image, x, y, w, h)| {
                    let (w, h) = (w as f32 * k, h as f32 * k);
                    div().absolute().left(px(origin.0 + x as f32 * k)).top(px(origin.1 + y as f32 * k)).w(px(w)).h(px(h)).child(img(image).w(px(w)).h(px(h)))
                }))
                .children(caption.map(|c| {
                    // 牌子太高時往上貼，避免說明掉出畫面。
                    let top = (origin.1 - bya + bh + 6.0 * k).min(self.view_h - 16.0 * k - 24.0);
                    div().absolute().left_0().right_0().top(px(top)).flex().justify_center().child(
                        div()
                            .px_4()
                            .py_2()
                            .max_w(px(self.view_w * 0.8))
                            .bg(rgb(0xe8dab0))
                            .border_2()
                            .border_color(rgb(0x6b4a1c))
                            .rounded_md()
                            .text_color(rgb(0x2b1a0a))
                            .text_size(px(8.0 * k))
                            .child(c),
                    )
                }))
                .into_any_element(),
        )
    }
}
