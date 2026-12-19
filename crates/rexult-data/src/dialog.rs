//! 對話畫面合成：頭像 + NPC 台詞框 + 玩家答案清單，文字用「原版點陣字型 + 漢字 TrueType」混排。
//!
//! 版面是自訂的（原版介面不是這個樣子），重點是讓翻譯後的繁體中文能以遊戲風格的點陣字顯示、
//! 自動換行，並驗證字寬與框的大小夠不夠用。

use crate::flex::Flex;
use crate::font::{BitmapFont, Canvas, CjkFont, TextRenderer, TextStyle};
use crate::game::GameDir;
use crate::palette::Palette;
use crate::shape::{parse_shape, Frame, TRANSPARENT};
use crate::Result;

/// 對話畫面需要的字型與調色盤。
pub struct GameFonts {
    pub latin: BitmapFont,
    pub cjk: Option<CjkFont>,
    pub palette: Palette,
}

impl GameFonts {
    /// `font_no`：`FONTS.VGA` 內的字型編號（0 = 一般字型）。`cjk_path` 為 `None` 時搜尋系統字型。
    pub fn load(game: &GameDir, font_no: usize, cjk_path: Option<&std::path::Path>) -> Result<Self> {
        let fonts = Flex::open(game.file("FONTS.VGA")?)?;
        let raw = fonts.get(font_no).ok_or_else(|| crate::Error::Format { what: "FONTS.VGA", detail: format!("沒有第 {font_no} 項") })?;
        let latin = BitmapFont::from_shape_bytes(raw, -1)?;
        let cjk = match cjk_path {
            Some(p) => Some(CjkFont::load(p, 0)?),
            None => CjkFont::find_system(),
        };
        let palette = Palette::from_flex(&Flex::open(game.file("PALETTES.FLX")?)?, 0)?;
        Ok(Self { latin, cjk, palette })
    }

    pub fn renderer(&self) -> TextRenderer<'_> {
        TextRenderer { latin: Some(&self.latin), cjk: self.cjk.as_ref(), palette: &self.palette }
    }
}

pub const SCREEN_W: u32 = 420;
pub const SCREEN_H: u32 = 260;

const BG: [u8; 3] = [22, 18, 14];
const PARCHMENT: [u8; 3] = [226, 208, 162];
const BORDER: [u8; 3] = [110, 80, 40];
const INK: [u8; 3] = [40, 26, 12];
const CHOICE_INK: [u8; 3] = [20, 40, 120];

fn fill(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, rgb: [u8; 3]) {
    for yy in y.max(0)..(y + h).min(c.height as i32) {
        for xx in x.max(0)..(x + w).min(c.width as i32) {
            let at = ((yy as u32 * c.width + xx as u32) * 4) as usize;
            c.rgba[at..at + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
}

fn panel(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    fill(c, x, y, w, h, BORDER);
    fill(c, x + 2, y + 2, w - 4, h - 4, PARCHMENT);
}

fn blit_canvas(dst: &mut Canvas, src: &Canvas, x: i32, y: i32) {
    for sy in 0..src.height as i32 {
        for sx in 0..src.width as i32 {
            let s = ((sy as u32 * src.width + sx as u32) * 4) as usize;
            let a = src.rgba[s + 3] as u32;
            let (dx, dy) = (x + sx, y + sy);
            if a == 0 || dx < 0 || dy < 0 || dx >= dst.width as i32 || dy >= dst.height as i32 {
                continue;
            }
            let d = ((dy as u32 * dst.width + dx as u32) * 4) as usize;
            for k in 0..3 {
                dst.rgba[d + k] = ((src.rgba[s + k] as u32 * a + dst.rgba[d + k] as u32 * (255 - a)) / 255) as u8;
            }
            dst.rgba[d + 3] = 255;
        }
    }
}

fn blit_frame(dst: &mut Canvas, f: &Frame, pal: &Palette, x: i32, y: i32) {
    if f.width == 0 {
        return;
    }
    for (i, &p) in f.pixels.iter().enumerate() {
        if p == TRANSPARENT {
            continue;
        }
        let (dx, dy) = (x + (i as u32 % f.width) as i32, y + (i as u32 / f.width) as i32);
        if dx < 0 || dy < 0 || dx >= dst.width as i32 || dy >= dst.height as i32 {
            continue;
        }
        let [r, g, b] = pal.rgb(p as u8);
        let at = ((dy as u32 * dst.width + dx as u32) * 4) as usize;
        dst.rgba[at..at + 4].copy_from_slice(&[r, g, b, 255]);
    }
}

/// 載入 `FACES.VGA` 的頭像影格。
pub fn load_face(game: &GameDir, shape: usize, frame: usize) -> Option<Frame> {
    let faces = Flex::open(game.file("FACES.VGA").ok()?).ok()?;
    let frames = parse_shape(faces.get(shape)?).ok()?;
    frames.into_iter().nth(frame).or_else(|| parse_shape(faces.get(shape)?).ok()?.into_iter().next())
}

/// 合成一張對話畫面。`npc_text` 與答案可含 `@`（引號）與 `*`，會先轉成顯示用文字。
pub fn render_dialog(fonts: &GameFonts, face: Option<&Frame>, npc_text: &str, answers: &[String], cjk_px: f32) -> Result<Canvas> {
    let r = fonts.renderer();
    let mut screen = Canvas::new(SCREEN_W, SCREEN_H);
    fill(&mut screen, 0, 0, SCREEN_W as i32, SCREEN_H as i32, BG);

    let pretty = |s: &str| s.replace('@', "\"").replace('*', "");
    let say_style = TextStyle { cjk_px, color: INK, antialias: false, cjk_for_latin: true, recolor_latin: Some(INK) };
    let ans_style = TextStyle { color: CHOICE_INK, recolor_latin: Some(CHOICE_INK), ..say_style.clone() };

    // 頭像（左上）。
    let face_w = face.map_or(0, |f| f.width as i32);
    if let Some(f) = face {
        panel(&mut screen, 6, 6, f.width as i32 + 8, f.height as i32 + 8);
        blit_frame(&mut screen, f, &fonts.palette, 10, 10);
    }
    let text_x = if face.is_some() { 6 + face_w + 8 + 6 } else { 6 };
    let text_w = SCREEN_W as i32 - text_x - 6;

    // NPC 台詞框。
    let wrapped = r.wrap(&pretty(npc_text), &say_style, text_w - 16);
    if !wrapped.trim().is_empty() {
        let c = r.render(&wrapped, &say_style)?;
        let h = (c.height as i32 + 12).min(SCREEN_H as i32 - 90).max(24);
        panel(&mut screen, text_x, 6, text_w, h);
        blit_canvas(&mut screen, &c, text_x + 8, 12);
    }

    // 答案清單（下方）。
    if !answers.is_empty() {
        let list: String = answers.iter().map(|a| format!("› {}", pretty(a))).collect::<Vec<_>>().join("\n");
        let wrapped = r.wrap(&list, &ans_style, SCREEN_W as i32 - 28);
        let c = r.render(&wrapped, &ans_style)?;
        let h = (c.height as i32 + 12).min(SCREEN_H as i32 - 100);
        let y = SCREEN_H as i32 - h - 6;
        panel(&mut screen, 6, y, SCREEN_W as i32 - 12, h);
        blit_canvas(&mut screen, &c, 14, y + 6);
    }
    Ok(screen)
}
