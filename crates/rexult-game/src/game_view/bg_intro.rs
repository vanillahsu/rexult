//! 黑門片頭的畫面（Exult `BG_Game::play_intro`）：`ENDSHAPE.FLX` 的圖疊在 320×200 上，
//! 調色盤取自 `INTROPAL.DAT`。畫面上的英文字本身就是圖。簡化版：沒有雜訊畫面、縮放、
//! 拍螢幕的手、嘴型對白和那幾段音效（音效在 Exult 自己的資料裡）。

use rexult_data::flex::Flex;
use rexult_data::palette::Palette;
use rexult_data::shape::{parse_shape, Frame, TRANSPARENT};

pub(super) const WIDTH: i32 = 320;
pub(super) const HEIGHT: i32 = 200;
/// 畫面多久更新一次。
pub(super) const STEP_MS: u64 = 80;

/// 各段。
pub(super) const PRESENTS: u8 = 0;
pub(super) const BUTTERFLY: u8 = 1;
pub(super) const APPEAR: u8 = 2;
pub(super) const SPEAK: u8 = 3;
pub(super) const DESK: u8 = 4;
pub(super) const MOONGATE: u8 = 5;

/// 蝴蝶的飛行路線（Exult `scene_butterfly`）。
const PATH_X: [i16; 96] = [
    6, 18, 30, 41, 52, 62, 70, 78, 86, 95, 104, 113, 122, 132, 139, 146, 151, 155, 157, 158, 157, 155, 151, 146, 139, 132, 124, 116, 108, 102, 96, 93, 93, 93, 95, 99, 109, 111, 118, 125, 132, 140,
    148, 157, 164, 171, 178, 184, 190, 196, 203, 211, 219, 228, 237, 246, 254, 259, 262, 264, 265, 265, 263, 260, 256, 251, 245, 239, 232, 226, 219, 212, 208, 206, 206, 209, 212, 216, 220, 224, 227,
    234, 231, 232, 233, 233, 233, 233, 234, 236, 239, 243, 247, 250, 258, 265,
];
const PATH_Y: [i16; 96] = [
    155, 153, 151, 150, 149, 148, 148, 148, 148, 149, 150, 150, 150, 149, 147, 142, 137, 131, 125, 118, 110, 103, 98, 94, 92, 91, 91, 91, 92, 95, 99, 104, 110, 117, 123, 127, 131, 134, 135, 135, 135,
    135, 135, 134, 132, 129, 127, 123, 119, 115, 112, 109, 104, 102, 101, 102, 109, 109, 114, 119, 125, 131, 138, 144, 149, 152, 156, 158, 159, 159, 158, 155, 150, 144, 137, 130, 124, 118, 112, 105,
    99, 93, 86, 80, 73, 66, 59, 53, 47, 42, 38, 35, 32, 29, 26, 25,
];

/// 一個圖層：（shape, 影格, 錨點 x, y）。
type Layer = (usize, usize, i32, i32);

/// 第 `scene` 段開始後 `ms` 毫秒的畫面：調色盤編號和由下到上的圖層。
fn layers(scene: u8, ms: u64) -> (usize, Vec<Layer>) {
    let t = ms as i32;
    let (cx, cy) = (WIDTH / 2, HEIGHT / 2);
    match scene {
        PRESENTS => (3, vec![(0x11, 0, 0, 0)]),
        BUTTERFLY => {
            let mut v = vec![(0x12, 0, 0, 0), (0x0d, 0, 160, 50)];
            if t >= 4_000 {
                let i = (((t - 4_000) / 70) as usize).min(PATH_X.len() - 1);
                // 翅膀來回拍。
                let flap = [0, 1, 2, 3, 2, 1][(t / 80) as usize % 6];
                v.push((0x0e, flap, i32::from(PATH_X[i]), i32::from(PATH_Y[i])));
            }
            (4, v)
        }
        APPEAR => {
            // 兩次閃現之後現身。
            let v = match t {
                600..2_000 => {
                    let i = 8 - (t - 600) / 80;
                    vec![(0x21, 1 + i.unsigned_abs() as usize, cx - 53, cy - 68)]
                }
                3_000..4_500 => {
                    let i = 9 - (t - 3_000) / 80;
                    vec![(0x22, 9usize.saturating_sub(i.unsigned_abs() as usize), cx, cy - 45)]
                }
                5_500.. => vec![(0x23, 0, cx, cy), (0x23, (1 + (t - 5_500) / 70).min(15) as usize, cx, cy)],
                _ => Vec::new(),
            };
            (2, v)
        }
        SPEAK => {
            let mouth = [1, 3, 2, 4, 1, 5, 2, 3][(t / 160) as usize % 8];
            // 大約每四秒眨一次眼。
            let eyes = if t % 4_000 < 160 { 2 } else { 4 };
            (2, vec![(0x1e, 0, cx, cy), (0x20, 0, cx, cy - 12), (0x1f, 0, cx, cy - 49), (0x1e, mouth, cx, cy), (0x20, eyes, cx, cy - 12)])
        }
        DESK => {
            let mut v: Vec<Layer> = [0x07, 0x09, 0x08, 0x0a].map(|s| (s, 0, cx, cy)).to_vec();
            if t >= 3_500 {
                v.push((0x15, 0, cx, cy + 50));
            }
            (1, v)
        }
        _ => {
            let mut v: Vec<Layer> = [0x02, 0x03, 0x04, 0x05].map(|s| (s, 0, cx + 1, cy + 1)).to_vec();
            if t < 4_000 {
                return (5, vec![(0x19, 0, cx, cy + 50)]);
            }
            // 樹叢往兩邊分開。
            let i = (50 - (t - 4_000) / 80 * 2).max(-170);
            v.push((0x00, 0, cx + i, -((i - 60) / 4)));
            v.push((0x01, 0, cx - i, -((i - 60) / 4)));
            if i <= -100 {
                v.push((0x1c, 0, cx, cy + 50));
            } else if i < 40 {
                v.push((0x1a, 0, cx, cy + 50));
            }
            (5, v)
        }
    }
}

pub(super) struct Art {
    shapes: Flex,
    palettes: Flex,
    cache: std::collections::HashMap<usize, Vec<Frame>>,
}

impl Art {
    pub(super) fn new(shapes: Vec<u8>, palettes: Vec<u8>) -> Option<Self> {
        Some(Self { shapes: Flex::from_bytes(shapes).ok()?, palettes: Flex::from_bytes(palettes).ok()?, cache: Default::default() })
    }

    /// 合成一格，回傳 RGBA。缺的圖層略過。
    pub(super) fn compose(&mut self, scene: u8, ms: u64) -> Vec<u8> {
        let (palette, layers) = layers(scene, ms);
        let palette = Palette::from_flex(&self.palettes, palette).unwrap_or(Palette([[0; 3]; 256]));
        let mut out: Vec<u8> = std::iter::repeat_n([0, 0, 0, 255], (WIDTH * HEIGHT) as usize).flatten().collect();
        for (shape, frame, x, y) in layers {
            let frames = self.cache.entry(shape).or_insert_with(|| self.shapes.get(shape).and_then(|raw| parse_shape(raw).ok()).unwrap_or_default());
            let Some(f) = frames.get(frame) else { continue };
            blit(&mut out, f, x - f.xleft, y - f.yabove, &palette);
        }
        out
    }
}

fn blit(out: &mut [u8], f: &Frame, left: i32, top: i32, palette: &Palette) {
    if f.width == 0 {
        return;
    }
    for (row, line) in f.pixels.chunks(f.width as usize).enumerate() {
        let y = top + row as i32;
        if !(0..HEIGHT).contains(&y) {
            continue;
        }
        for (col, &p) in line.iter().enumerate() {
            let x = left + col as i32;
            if p == TRANSPARENT || !(0..WIDTH).contains(&x) {
                continue;
            }
            let [r, g, b] = palette.rgb(p as u8);
            let at = (y * WIDTH + x) as usize * 4;
            if let Some(px) = out.get_mut(at..at + 4) {
                px.copy_from_slice(&[r, g, b, 255]);
            }
        }
    }
}
