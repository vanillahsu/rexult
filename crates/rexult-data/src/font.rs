//! 文字繪製：原版點陣字型（FONTS.VGA，字元碼 = 影格編號）＋ TrueType 漢字混排。
//!
//! 原版字型沒有漢字，所以含中文的行會逐字分流：Latin-1 範圍且原版字型有字形者用點陣字，
//! 其餘交給 TrueType（透過 `fontdue` 光柵化，預設二值化以保持像素風格）。
//! 輸出為 RGBA 點陣，可直接顯示或轉成遊戲用的索引色影格。

use crate::shape::{Frame, TRANSPARENT};
use crate::{fmt_err, Result};
use std::path::Path;

/// 原版點陣字型：FONTS.VGA 的一個項目。
pub struct BitmapFont {
    frames: Vec<Frame>,
    /// 字距調整（Exult 的 `hor_lead`，常為負值）。
    pub hor_lead: i32,
}

impl BitmapFont {
    pub fn from_shape_bytes(raw: &[u8], hor_lead: i32) -> Result<Self> {
        Ok(Self { frames: crate::shape::parse_shape(raw)?, hor_lead })
    }

    /// 每個字元都有字形（漢字等就沒有）。
    pub fn covers(&self, text: &str) -> bool {
        text.chars().all(|c| self.has(c))
    }

    /// 整套字型基線以上、以下的最大高度（Exult 的 `highest`／`lowest`）。
    pub fn extents(&self) -> (i32, i32) {
        self.frames.iter().filter(|f| !f.is_empty()).fold((0, 0), |(hi, lo), f| (hi.max(f.yabove + 1), lo.max(f.height as i32 - f.yabove - 1)))
    }

    /// 只用點陣字畫一行；畫布高度是整套字型的高度，字距與 Exult 相同。
    pub fn draw_line(&self, text: &str, palette: &crate::palette::Palette) -> Canvas {
        let (hi, lo) = self.extents();
        let glyphs: Vec<&Frame> = text.chars().filter_map(|c| u8::try_from(c as u32).ok().and_then(|b| self.glyph(b))).collect();
        let width: i32 = glyphs.iter().map(|f| f.width as i32 + self.hor_lead).sum();
        let mut canvas = Canvas::new((width - self.hor_lead).max(1) as u32, (hi + lo).max(1) as u32);
        let mut x = 0;
        for f in glyphs {
            for (i, &p) in f.pixels.iter().enumerate() {
                if p != TRANSPARENT {
                    canvas.blend(x + (i as u32 % f.width) as i32, hi - (f.yabove + 1) + (i as u32 / f.width) as i32, palette.rgb(p as u8), 255);
                }
            }
            x += f.width as i32 + self.hor_lead;
        }
        canvas
    }

    fn glyph(&self, code: u8) -> Option<&Frame> {
        self.frames.get(code as usize)
    }

    fn has(&self, c: char) -> bool {
        u8::try_from(c as u32).ok().and_then(|b| self.glyph(b)).is_some_and(|f| c == ' ' || !f.is_empty())
    }

    /// 基線以上的高度（取 `A` 的 yabove）。
    fn ascent(&self) -> i32 {
        self.glyph(b'A').map_or(0, |f| f.yabove + 1)
    }
}

/// TrueType/TTC 字型，用來補原版沒有的漢字。
pub struct CjkFont {
    font: fontdue::Font,
}

impl CjkFont {
    pub fn load(path: impl AsRef<Path>, collection_index: u32) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings { collection_index, ..Default::default() }).map_err(|e| crate::Error::Format { what: "字型", detail: e.to_string() })?;
        Ok(Self { font })
    }

    /// 依序嘗試常見的系統繁中字型；找不到回傳 `None`（請改用 [`CjkFont::load`] 指定路徑）。
    pub fn find_system() -> Option<Self> {
        const CANDIDATES: &[(&str, u32)] = &[
            ("/System/Library/Fonts/STHeiti Medium.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
            ("/System/Library/Fonts/Supplemental/Songti.ttc", 0),
            ("C:\\Windows\\Fonts\\msjh.ttc", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 0),
        ];
        CANDIDATES.iter().find_map(|(p, i)| Self::load(p, *i).ok())
    }

    fn has(&self, c: char) -> bool {
        self.font.lookup_glyph_index(c) != 0
    }
}

#[derive(Debug, Clone)]
pub struct TextStyle {
    /// 漢字像素高度（遊戲內建議 12 或 16）。
    pub cjk_px: f32,
    pub color: [u8; 3],
    /// `true` 時用 TrueType 光柵化的灰階做 alpha 混合；`false` 為二值化（像素風）。
    pub antialias: bool,
    /// 即使是 Latin 字元也用 TrueType 畫（整行風格一致）。
    pub cjk_for_latin: bool,
    /// 為原版字形重新上色（`None` 則沿用字型內建調色盤顏色）。
    pub recolor_latin: Option<[u8; 3]>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self { cjk_px: 16.0, color: [255, 255, 255], antialias: false, cjk_for_latin: false, recolor_latin: None }
    }
}

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, rgba: vec![0; (width * height * 4) as usize] }
    }

    fn blend(&mut self, x: i32, y: i32, rgb: [u8; 3], alpha: u8) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || alpha == 0 {
            return;
        }
        let px = &mut self.rgba[((y as u32 * self.width + x as u32) * 4) as usize..][..4];
        let a = alpha as u32;
        for k in 0..3 {
            px[k] = ((rgb[k] as u32 * a + px[k] as u32 * (255 - a)) / 255) as u8;
        }
        px[3] = px[3].max(alpha);
    }
}

pub struct TextRenderer<'a> {
    pub latin: Option<&'a BitmapFont>,
    pub cjk: Option<&'a CjkFont>,
    /// 取原版調色盤顏色用。
    pub palette: &'a crate::palette::Palette,
}

enum Glyph {
    Bitmap(u8),
    Cjk(char),
    Blank(i32),
}

impl TextRenderer<'_> {
    fn pick(&self, c: char, style: &TextStyle) -> Glyph {
        let cjk_ok = self.cjk.is_some_and(|f| f.has(c));
        if let Some(l) = self.latin {
            if !(style.cjk_for_latin && cjk_ok) && l.has(c) {
                return Glyph::Bitmap(c as u32 as u8);
            }
        }
        if cjk_ok {
            return Glyph::Cjk(c);
        }
        Glyph::Blank(if c == ' ' { 4 } else { 6 })
    }

    fn advance(&self, g: &Glyph, style: &TextStyle) -> i32 {
        match g {
            Glyph::Bitmap(b) => self.latin.and_then(|l| l.glyph(*b).map(|f| f.width as i32 + l.hor_lead)).unwrap_or(0),
            Glyph::Cjk(c) => self.cjk.map_or(0, |f| f.font.metrics(*c, style.cjk_px).advance_width.round() as i32),
            Glyph::Blank(w) => *w,
        }
    }

    /// 一行文字的像素寬度。
    pub fn text_width(&self, text: &str, style: &TextStyle) -> i32 {
        text.chars().map(|c| self.advance(&self.pick(c, style), style)).sum()
    }

    /// 自動換行：Latin 在空白處斷詞，漢字可在任意字之間斷行（行首不放標點）。原有的 `\n` 保留。
    pub fn wrap(&self, text: &str, style: &TextStyle, max_width: i32) -> String {
        const NO_LINE_START: &str = "，。、；：！？）」』】》〉,.;:!?)]}";
        let is_wide = |c: char| (c as u32) >= 0x2e80;
        let mut out = String::new();
        for (li, para) in text.split('\n').enumerate() {
            if li > 0 {
                out.push('\n');
            }
            // 切成不可分割的片段：連續非空白 Latin 字元為一個詞，漢字各自一個。
            let mut tokens: Vec<String> = Vec::new();
            let mut word = String::new();
            for c in para.chars() {
                if c == ' ' {
                    if !word.is_empty() {
                        tokens.push(std::mem::take(&mut word));
                    }
                    tokens.push(" ".into());
                } else if is_wide(c) {
                    if !word.is_empty() {
                        tokens.push(std::mem::take(&mut word));
                    }
                    tokens.push(c.to_string());
                } else {
                    word.push(c);
                }
            }
            if !word.is_empty() {
                tokens.push(word);
            }
            let mut line = String::new();
            let mut w = 0;
            for t in tokens {
                let tw = self.text_width(&t, style);
                let sticks = t.chars().next().is_some_and(|c| NO_LINE_START.contains(c));
                if w + tw > max_width && !line.is_empty() && !sticks && t != " " {
                    out.push_str(line.trim_end());
                    out.push('\n');
                    line.clear();
                    w = 0;
                }
                if line.is_empty() && t == " " {
                    continue;
                }
                line.push_str(&t);
                w += tw;
            }
            out.push_str(line.trim_end());
        }
        out
    }

    /// 繪製多行文字（以 `\n` 分行）。
    pub fn render(&self, text: &str, style: &TextStyle) -> Result<Canvas> {
        if self.latin.is_none() && self.cjk.is_none() {
            return fmt_err("文字", "沒有任何可用字型");
        }
        let lines: Vec<Vec<Glyph>> = text.split('\n').map(|l| l.chars().map(|c| self.pick(c, style)).collect()).collect();

        // 第一遍：量測行寬與基線／下緣。
        let latin_asc = self.latin.map_or(0, BitmapFont::ascent);
        let (cjk_asc, cjk_desc) = self.cjk.and_then(|f| f.font.horizontal_line_metrics(style.cjk_px)).map_or((0, 0), |m| (m.ascent.round() as i32, (-m.descent).round().max(0.0) as i32));
        let uses_cjk = lines.iter().flatten().any(|g| matches!(g, Glyph::Cjk(_)));
        let uses_bmp = lines.iter().flatten().any(|g| matches!(g, Glyph::Bitmap(_)));
        let ascent = match (uses_cjk, uses_bmp) {
            (true, true) => latin_asc.max(cjk_asc),
            (true, false) => cjk_asc,
            _ => latin_asc.max(1),
        };
        let descent = if uses_cjk { cjk_desc.max(2) } else { 3 };
        let line_h = ascent + descent + 1;

        let advance = |g: &Glyph| -> i32 { self.advance(g, style) };
        let width = lines.iter().map(|l| l.iter().map(advance).sum::<i32>()).max().unwrap_or(0).max(1);
        let mut canvas = Canvas::new(width as u32, (line_h * lines.len() as i32).max(1) as u32);

        for (row, line) in lines.iter().enumerate() {
            let base = row as i32 * line_h + ascent;
            let mut x = 0;
            for g in line {
                match g {
                    Glyph::Bitmap(b) => {
                        if let Some(f) = self.latin.and_then(|l| l.glyph(*b)) {
                            let top = base - (f.yabove + 1);
                            for (i, &p) in f.pixels.iter().enumerate() {
                                if p != TRANSPARENT {
                                    let rgb = style.recolor_latin.unwrap_or_else(|| self.palette.rgb(p as u8));
                                    canvas.blend(x + (i as u32 % f.width) as i32, top + (i as u32 / f.width) as i32, rgb, 255);
                                }
                            }
                        }
                    }
                    Glyph::Cjk(c) => {
                        if let Some(cjk) = self.cjk {
                            let (m, bmp) = cjk.font.rasterize(*c, style.cjk_px);
                            let top = base - (m.ymin + m.height as i32);
                            for (i, &a) in bmp.iter().enumerate() {
                                let a = if style.antialias {
                                    a
                                } else if a >= 128 {
                                    255
                                } else {
                                    0
                                };
                                canvas.blend(x + m.xmin + (i % m.width.max(1)) as i32, top + (i / m.width.max(1)) as i32, style.color, a);
                            }
                        }
                    }
                    Glyph::Blank(_) => {}
                }
                x += advance(g);
            }
        }
        Ok(canvas)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Palette;

    #[test]
    fn blank_only_without_fonts_errors() {
        let pal = Palette([[0; 3]; 256]);
        let r = TextRenderer { latin: None, cjk: None, palette: &pal };
        assert!(r.render("x", &TextStyle::default()).is_err());
    }
}
