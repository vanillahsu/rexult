//! 像素圖放大：最近鄰、Scale2x（EPX）的判斷、xBR 的判斷，三者都能直接放大任意整數倍。
//!
//! 做法是逐角判斷：來源像素的某個角若夾在一條斜邊外側，就把那個角的三角形換成鄰居的顏色。
//! 2 倍時 [`Mode::Sharp`] 的結果與 Scale2x 相同。

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 最近鄰（原始像素）。
    Pixel,
    /// Scale2x 的規則：只搬來源顏色，不混色。
    Sharp,
    /// xBR 的規則：斜邊較平順，交界處混色。只用在不透明的圖，有透明處的圖改用 [`Mode::Sharp`]。
    Smooth,
}

impl Mode {
    pub fn next(self) -> Self {
        match self {
            Mode::Pixel => Mode::Sharp,
            Mode::Sharp => Mode::Smooth,
            Mode::Smooth => Mode::Pixel,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Pixel => "原始像素",
            Mode::Sharp => "銳利放大",
            Mode::Smooth => "平滑放大",
        }
    }
}

static MODE: AtomicU8 = AtomicU8::new(0);

/// 之後 [`crate::make_image`] 用的放大方式（整個程式共用；已做好的影像要自己丟掉重做）。
pub fn set_mode(mode: Mode) {
    MODE.store(mode as u8, Ordering::Relaxed);
}

pub fn mode() -> Mode {
    match MODE.load(Ordering::Relaxed) {
        1 => Mode::Sharp,
        2 => Mode::Smooth,
        _ => Mode::Pixel,
    }
}

type Rgba = [u8; 4];

/// 邊緣以外沿用邊緣的像素。
struct Source<'a> {
    px: &'a [Rgba],
    w: i32,
    h: i32,
}

impl Source<'_> {
    fn at(&self, x: i32, y: i32) -> usize {
        (y.clamp(0, self.h - 1) * self.w + x.clamp(0, self.w - 1)) as usize
    }
}

/// xBR 用的 YUV（放大 256 倍的整數）。
fn yuv([r, g, b, _]: Rgba) -> [i32; 3] {
    let (r, g, b) = (r as i32, g as i32, b as i32);
    [77 * r + 150 * g + 29 * b, -43 * r - 85 * g + 128 * b, 128 * r - 107 * g - 21 * b]
}

fn distance(a: [i32; 3], b: [i32; 3]) -> i32 {
    (48 * (a[0] - b[0]).abs() + 7 * (a[1] - b[1]).abs() + 6 * (a[2] - b[2]).abs()) >> 8
}

/// 這個角（`sx`、`sy` 指向右下為正）要換成哪個來源像素。
fn sharp_corner(s: &Source, x: i32, y: i32, sx: i32, sy: i32) -> Option<usize> {
    let p = |dx: i32, dy: i32| s.px[s.at(x + sx * dx, y + sy * dy)];
    let (f, h) = (p(1, 0), p(0, 1));
    (f == h && p(0, -1) != h && p(-1, 0) != f).then(|| s.at(x + sx, y))
}

/// Hyllian xBR 第一層的邊緣偵測，以右下角的鄰居命名（其餘三角用鏡像）。
fn smooth_corner(s: &Source, lum: &[[i32; 3]], x: i32, y: i32, sx: i32, sy: i32) -> Option<usize> {
    let i = |dx: i32, dy: i32| s.at(x + sx * dx, y + sy * dy);
    let (e, f, h) = (i(0, 0), i(1, 0), i(0, 1));
    if s.px[e] == s.px[f] || s.px[e] == s.px[h] {
        return None;
    }
    let d = |a: usize, b: usize| distance(lum[a], lum[b]);
    let same = |a: usize, b: usize| d(a, b) < 155;
    let (b, c, dd, g, ii) = (i(0, -1), i(1, -1), i(-1, 0), i(-1, 1), i(1, 1));
    let (f4, i4, h5, i5) = (i(2, 0), i(2, 1), i(0, 2), i(1, 2));
    let across = d(e, c) + d(e, g) + d(ii, f4) + d(ii, h5) + 4 * d(h, f);
    let along = d(h, dd) + d(h, i5) + d(f, i4) + d(f, b) + 4 * d(e, ii);
    // 後面幾個條件是避免把方塊的直角磨圓。
    let keeps_corners = (!same(f, b) && !same(h, dd)) || (same(e, ii) && !same(f, i4) && !same(h, i5)) || same(e, g) || same(e, c);
    (across < along && keeps_corners).then(|| if d(e, f) <= d(e, h) { f } else { h })
}

/// 把 `w`×`h` 的 RGBA 放大 `k` 倍，結果一定是 `w*k`×`h*k`。
pub fn upscale(rgba: &[u8], w: u32, h: u32, k: u32, mode: Mode) -> Vec<u8> {
    let (wu, hu, ku) = (w as usize, h as usize, k as usize);
    let (px, _) = rgba.as_chunks::<4>();
    if px.len() < wu * hu || k == 0 || w == 0 || h == 0 {
        return vec![0; wu * hu * ku * ku * 4];
    }
    let src = Source { px, w: w as i32, h: h as i32 };
    let mut out = vec![[0u8; 4]; wu * hu * ku * ku];
    let mode = match mode {
        Mode::Smooth if px.iter().any(|p| p[3] != 255) => Mode::Sharp,
        m => m,
    };
    let lum: Vec<[i32; 3]> = if mode == Mode::Smooth { px.iter().map(|&p| yuv(p)).collect() } else { Vec::new() };
    // 每個輸出子像素距離各角的遠近決定被換掉多少（0..=256）。
    let corners: [(i32, i32); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];
    let cover: Vec<Vec<(usize, u32)>> = corners
        .iter()
        .map(|&(sx, sy)| {
            (0..ku * ku)
                .filter_map(|n| {
                    let (i, j) = ((n % ku) as f32, (n / ku) as f32);
                    let kf = k as f32;
                    let u = if sx > 0 { 1.0 - (i + 0.5) / kf } else { (i + 0.5) / kf };
                    let v = if sy > 0 { 1.0 - (j + 0.5) / kf } else { (j + 0.5) / kf };
                    let amount = match mode {
                        Mode::Sharp if u + v <= 0.5 + 1e-3 => 1.0,
                        Mode::Smooth => ((0.5 - (u + v)) * kf + 0.5).clamp(0.0, 1.0),
                        _ => 0.0,
                    };
                    (amount > 0.0).then_some((n, (amount * 256.0) as u32))
                })
                .collect()
        })
        .collect();
    let row = wu * ku;
    for y in 0..hu {
        for x in 0..wu {
            let e = px[y * wu + x];
            let base = y * ku * row + x * ku;
            for j in 0..ku {
                out[base + j * row..][..ku].fill(e);
            }
            if mode == Mode::Pixel {
                continue;
            }
            let (x, y) = (x as i32, y as i32);
            // 上下左右都同色的像素不會有斜邊。
            if [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|&(dx, dy)| src.px[src.at(x + dx, y + dy)] == e) {
                continue;
            }
            for (&(sx, sy), cover) in corners.iter().zip(&cover) {
                let other = match mode {
                    Mode::Sharp => sharp_corner(&src, x, y, sx, sy),
                    _ => smooth_corner(&src, &lum, x, y, sx, sy),
                };
                let Some(other) = other else { continue };
                let c = src.px[other];
                for &(n, a) in cover {
                    let d = &mut out[base + (n / ku) * row + n % ku];
                    if a >= 256 {
                        *d = c;
                    } else {
                        for (to, from) in d.iter_mut().zip(c) {
                            *to = ((*to as u32 * (256 - a) + from as u32 * a) >> 8) as u8;
                        }
                    }
                }
            }
        }
    }
    out.into_flattened()
}

#[cfg(test)]
mod tests {
    use super::{upscale, Mode};

    const W: [u8; 4] = [255, 255, 255, 255];
    const B: [u8; 4] = [0, 0, 0, 255];
    const CLEAR: [u8; 4] = [9, 9, 9, 0];

    fn image(rows: &[&str]) -> (Vec<u8>, u32, u32) {
        let px = rows.iter().flat_map(|r| r.chars()).flat_map(|c| match c {
            '#' => B,
            ' ' => CLEAR,
            _ => W,
        });
        (px.collect(), rows[0].len() as u32, rows.len() as u32)
    }

    fn pixel(out: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [out[i], out[i + 1], out[i + 2], out[i + 3]]
    }

    #[test]
    fn size_is_exact_and_flat_areas_stay() {
        let (src, w, h) = image(&["...", "..."]);
        for mode in [Mode::Pixel, Mode::Sharp, Mode::Smooth] {
            for k in 1..=8 {
                let out = upscale(&src, w, h, k, mode);
                assert_eq!(out.len(), (w * h * k * k * 4) as usize);
                assert!(out.chunks(4).all(|p| p == W));
            }
        }
    }

    #[test]
    fn diagonal_steps_get_filled() {
        let (src, w, h) = image(&["#..", "##.", "###"]);
        // 中央是黑的、右上方是白的：它的右上角要變白。
        let out = upscale(&src, w, h, 2, Mode::Sharp);
        assert_eq!(pixel(&out, 6, 3, 2), W);
        assert_eq!(pixel(&out, 6, 2, 2), B);
        assert_eq!(pixel(&out, 6, 3, 3), B);
        // 只搬原有的顏色。
        assert!(out.chunks(4).all(|p| p == W || p == B));
        let smooth = upscale(&src, w, h, 4, Mode::Smooth);
        assert_ne!(smooth, upscale(&src, w, h, 4, Mode::Pixel));
    }

    #[test]
    fn straight_edges_stay_straight() {
        let (src, w, h) = image(&["##..", "##..", "##..", "##.."]);
        for mode in [Mode::Sharp, Mode::Smooth] {
            assert_eq!(upscale(&src, w, h, 4, mode), upscale(&src, w, h, 4, Mode::Pixel), "{mode:?}");
        }
    }

    #[test]
    fn transparent_pixels_never_blend() {
        let (src, w, h) = image(&["#  ", "## ", "###"]);
        let out = upscale(&src, w, h, 3, Mode::Smooth);
        assert!(out.chunks(4).all(|p| p == B || p == CLEAR));
    }
}
