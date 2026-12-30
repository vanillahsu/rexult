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

const CORNERS: [(i32, i32); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];

fn build_cover(ku: usize, mode: Mode) -> [Vec<(usize, u32)>; 4] {
    let kf = ku as f32;
    CORNERS.map(|(sx, sy)| {
        (0..ku * ku)
            .filter_map(|n| {
                let (i, j) = ((n % ku) as f32, (n / ku) as f32);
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
}

fn with_cover<R>(ku: usize, mode: Mode, f: impl FnOnce(&[Vec<(usize, u32)>; 4]) -> R) -> R {
    use std::cell::RefCell;
    type Cache = Vec<((usize, Mode), [Vec<(usize, u32)>; 4])>;
    thread_local! {
        static COVER_CACHE: RefCell<Cache> = const { RefCell::new(Vec::new()) };
    }
    COVER_CACHE.with(|cell| {
        if let Ok(mut cache) = cell.try_borrow_mut() {
            if let Some((_, cover)) = cache.iter().find(|((ck, cm), _)| *ck == ku && *cm == mode) {
                return f(cover);
            }
            cache.push(((ku, mode), build_cover(ku, mode)));
            if let Some((_, cover)) = cache.last() {
                return f(cover);
            }
        }
        let cover = build_cover(ku, mode);
        f(&cover)
    })
}

/// 把 `w`×`h` 的 RGBA 放大 `k` 倍，結果一定是 `w*k`×`h*k`。
pub fn upscale(rgba: &[u8], w: u32, h: u32, k: u32, mode: Mode) -> Vec<u8> {
    let mut out = Vec::new();
    upscale_impl_into(rgba, w, h, k, mode, false, false, &mut out);
    out
}

/// 同 [`upscale`]，但直接輸出 gpui 需要的 BGRA（省去放大後再掃描一次交換 R/B）。
/// `opaque` 為真時略過 `Mode::Smooth` 的全圖透明度檢查。
pub(crate) fn upscale_bgra(rgba: &[u8], w: u32, h: u32, k: u32, mode: Mode, opaque: bool) -> Vec<u8> {
    let mut out = Vec::new();
    upscale_bgra_into(rgba, w, h, k, mode, opaque, &mut out);
    out
}

/// 同 [`upscale_bgra`]，但把結果寫入呼叫端提供的 `out` 緩衝區以重複使用記憶體、避免每幀配置。
pub fn upscale_bgra_into(rgba: &[u8], w: u32, h: u32, k: u32, mode: Mode, opaque: bool, out: &mut Vec<u8>) {
    upscale_impl_into(rgba, w, h, k, mode, true, opaque, out);
}

#[inline]
fn maybe_swap(p: Rgba, swap_rb: bool) -> Rgba {
    if swap_rb {
        [p[2], p[1], p[0], p[3]]
    } else {
        p
    }
}

#[allow(clippy::too_many_arguments)]
fn upscale_impl_into(rgba: &[u8], w: u32, h: u32, k: u32, mode: Mode, swap_rb: bool, opaque: bool, out: &mut Vec<u8>) {
    let (wu, hu, ku) = (w as usize, h as usize, k as usize);
    let (px, _) = rgba.as_chunks::<4>();
    let total_px = wu * hu * ku * ku;
    let total_bytes = total_px * 4;
    out.clear();
    if px.len() < wu * hu || k == 0 || w == 0 || h == 0 {
        out.resize(total_bytes, 0);
        return;
    }
    out.resize(total_bytes, 0);
    let (out_px, _) = out.as_chunks_mut::<4>();
    let row = wu * ku;
    if mode == Mode::Pixel {
        if ku == 1 {
            if swap_rb {
                for (dst, &src) in out_px.iter_mut().zip(px.iter().take(wu * hu)) {
                    *dst = [src[2], src[1], src[0], src[3]];
                }
            } else {
                out_px.copy_from_slice(&px[..wu * hu]);
            }
        } else {
            for y in 0..hu {
                let src_row = &px[y * wu..(y + 1) * wu];
                let first = y * ku * row;
                let dst_first = &mut out_px[first..first + row];
                for (x, &p) in src_row.iter().enumerate() {
                    let e = maybe_swap(p, swap_rb);
                    dst_first[x * ku..(x + 1) * ku].fill(e);
                }
                for j in 1..ku {
                    let dst_start = first + j * row;
                    out_px.copy_within(first..first + row, dst_start);
                }
            }
        }
        return;
    }
    let src = Source { px, w: w as i32, h: h as i32 };
    let mode = match mode {
        Mode::Smooth if !opaque && px.iter().any(|p| p[3] != 255) => Mode::Sharp,
        m => m,
    };
    let lum: Vec<[i32; 3]> = if mode == Mode::Smooth { px.iter().map(|&p| yuv(p)).collect() } else { Vec::new() };
    let render_band = |dst: &mut [Rgba], y0: usize, y1: usize, cover: &[Vec<(usize, u32)>; 4]| {
        for y in y0..y1 {
            let local_y = y - y0;
            for x in 0..wu {
                let e = px[y * wu + x];
                let e_out = maybe_swap(e, swap_rb);
                let base = local_y * ku * row + x * ku;
                for j in 0..ku {
                    dst[base + j * row..][..ku].fill(e_out);
                }
                let (xi, yi) = (x as i32, y as i32);
                // 上下左右都同色的像素不會有斜邊。
                if [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|&(dx, dy)| src.px[src.at(xi + dx, yi + dy)] == e) {
                    continue;
                }
                for (&(sx, sy), cover) in CORNERS.iter().zip(cover.iter()) {
                    let other = match mode {
                        Mode::Sharp => sharp_corner(&src, xi, yi, sx, sy),
                        _ => smooth_corner(&src, &lum, xi, yi, sx, sy),
                    };
                    let Some(other) = other else { continue };
                    let c = maybe_swap(src.px[other], swap_rb);
                    for &(n, a) in cover {
                        let d = &mut dst[base + (n / ku) * row + n % ku];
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
    };
    with_cover(ku, mode, |cover| {
        let threads = if wu * hu >= 32_768 { std::thread::available_parallelism().map_or(1, |n| n.get().min(8)) } else { 1 };
        if threads <= 1 {
            render_band(out_px, 0, hu, cover);
        } else {
            let band_rows = hu.div_ceil(threads);
            let band_px = band_rows * ku * row;
            std::thread::scope(|s| {
                for (b, chunk) in out_px.chunks_mut(band_px).enumerate() {
                    let y0 = b * band_rows;
                    let y1 = (y0 + band_rows).min(hu);
                    s.spawn(move || render_band(chunk, y0, y1, cover));
                }
            });
        }
    });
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

    #[test]
    fn bgra_matches_swapped_rgba() {
        let r = [200, 10, 40, 255];
        let g = [10, 210, 30, 255];
        let b = [20, 30, 240, 255];
        let src: Vec<u8> = [r, g, b, r, r, g, b, g, b, r, g, b].into_iter().flatten().collect();
        for mode in [Mode::Pixel, Mode::Sharp, Mode::Smooth] {
            for k in [1, 2, 3] {
                let mut expected = upscale(&src, 4, 3, k, mode);
                for px in expected.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
                assert_eq!(super::upscale_bgra(&src, 4, 3, k, mode, true), expected, "{mode:?} k={k} opaque");
                assert_eq!(super::upscale_bgra(&src, 4, 3, k, mode, false), expected, "{mode:?} k={k}");
            }
        }
    }

    #[test]
    fn upscale_bgra_into_matches_and_reuses_capacity() {
        let r = [200, 10, 40, 255];
        let g = [10, 210, 30, 255];
        let b = [20, 30, 240, 255];
        let src: Vec<u8> = [r, g, b, r, r, g, b, g, b, r, g, b].into_iter().flatten().collect();
        let mut buf = Vec::with_capacity(4 * 3 * 3 * 3 * 4);
        let initial_cap = buf.capacity();
        let initial_ptr = buf.as_ptr();
        for mode in [Mode::Pixel, Mode::Sharp, Mode::Smooth] {
            for k in [1, 2, 3] {
                for opaque in [true, false] {
                    super::upscale_bgra_into(&src, 4, 3, k, mode, opaque, &mut buf);
                    assert_eq!(buf, super::upscale_bgra(&src, 4, 3, k, mode, opaque), "{mode:?} k={k} opaque={opaque}");
                    assert_eq!(buf.capacity(), initial_cap, "capacity changed for {mode:?} k={k} opaque={opaque}");
                    assert_eq!(buf.as_ptr(), initial_ptr, "buffer reallocated for {mode:?} k={k} opaque={opaque}");
                }
            }
        }
        // 邊界情況（尺寸為 0 或資料不足）也應保留容量。
        super::upscale_bgra_into(&src, 0, 3, 2, Mode::Pixel, true, &mut buf);
        assert!(buf.is_empty());
        assert_eq!(buf.capacity(), initial_cap);
        super::upscale_bgra_into(&src[..4], 4, 3, 2, Mode::Pixel, true, &mut buf);
        assert_eq!(buf.len(), 4 * 3 * 2 * 2 * 4);
        assert!(buf.iter().all(|&v| v == 0));
        assert_eq!(buf.capacity(), initial_cap);
    }
}
