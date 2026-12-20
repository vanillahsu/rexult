//! 真透視的 3D 畫面（原型）：地面是斜躺的貼圖，立起來的東西是朝向鏡頭的立牌，並在地上投影。
//!
//! 不改任何圖資：地面貼圖就是原本的地形與貼地物件（[`crate::render::Part::Ground`]），立牌是
//! [`crate::render::MapRenderer::upright`] 給的物件圖。座標是世界像素（一格 8 像素，x 向東、y 向南、z 向上）。
//! 鏡頭在目標的南方上空往北下看；仰角 90° 時就是正上方俯視。

use crate::font::Canvas;
use crate::map::WorldMap;
use crate::render::{MapRenderer, Part, View};

type V3 = [f32; 3];

#[derive(Debug, Clone, Copy)]
pub struct Camera {
    /// 鏡頭看的地面點（世界像素）。
    pub target: (f32, f32),
    /// 視線與地平面的夾角（弧度）；π/2 是正上方。
    pub pitch: f32,
    /// 鏡頭到目標的距離（世界像素）。
    pub dist: f32,
    /// 目標處一個世界像素在螢幕上幾個像素。
    pub scale: f32,
    /// 輸出畫面大小。
    pub size: (u32, u32),
}

impl Camera {
    fn forward(&self) -> V3 {
        [0.0, -self.pitch.cos(), -self.pitch.sin()]
    }

    fn up(&self) -> V3 {
        [0.0, -self.pitch.sin(), self.pitch.cos()]
    }

    fn eye(&self) -> V3 {
        let f = self.forward();
        [self.target.0 - f[0] * self.dist, self.target.1 - f[1] * self.dist, -f[2] * self.dist]
    }

    fn focal(&self) -> f32 {
        self.scale * self.dist
    }

    /// 世界點 → `(螢幕 x, 螢幕 y, 深度)`；在鏡頭後面時 `None`。
    pub fn project(&self, p: V3) -> Option<(f32, f32, f32)> {
        let (e, f, u) = (self.eye(), self.forward(), self.up());
        let v = [p[0] - e[0], p[1] - e[1], p[2] - e[2]];
        let depth = dot(v, f);
        if depth <= 1.0 {
            return None;
        }
        let k = self.focal() / depth;
        Some((self.size.0 as f32 / 2.0 + v[0] * k, self.size.1 as f32 / 2.0 - dot(v, u) * k, depth))
    }

    /// 螢幕點 → 地面（z = 0）上的 `(x, y, 光線長度)`；指到天上時 `None`。
    pub fn ground_at(&self, sx: f32, sy: f32) -> Option<(f32, f32, f32)> {
        let (e, f, u) = (self.eye(), self.forward(), self.up());
        let k = 1.0 / self.focal();
        let (a, b) = ((sx - self.size.0 as f32 / 2.0) * k, (self.size.1 as f32 / 2.0 - sy) * k);
        // 右向量固定是 (1, 0, 0)。
        let d = [f[0] + a, f[1] + b * u[1], f[2] + b * u[2]];
        if d[2] >= -1e-4 {
            return None;
        }
        let t = -e[2] / d[2];
        Some((e[0] + t * d[0], e[1] + t * d[1], t))
    }
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// 畫一張 3D 畫面：`view` 只決定隱藏屋頂（`lift_cutoff`）與顯示哪些層；範圍由鏡頭看得到的地面決定。
///
/// 做法是「深度圖重投影」：地面照原樣當斜躺的貼圖；立起來的東西先用原本的斜 45° 畫法畫成一張圖，
/// 同時記下每個像素的離地高度 `h`。原圖裡高度 `h` 的點 `(x, y, h)` 畫在 `(x - h, y - h)`，所以
/// 圖上 `(u, v)` 的像素就在 3D 的 `(u + h, v + h, h)`，每個像素各自重新投影到透視鏡頭上。
pub fn render_world(r: &MapRenderer, map: &WorldMap, view: View, cam: &Camera, sun: Sun) -> Canvas {
    // 螢幕四角與邊緣打到地面的範圍（指到天上就當作很遠）。
    let (w, h) = (cam.size.0 as f32, cam.size.1 as f32);
    let far = cam.dist * 3.0;
    let (mut x0, mut y0, mut x1, mut y1) = (cam.target.0 - 40.0, cam.target.1 - 40.0, cam.target.0 + 40.0, cam.target.1 + 40.0);
    for (sx, sy) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h), (w / 2.0, 0.0), (w / 2.0, h)] {
        let (x, y) = cam.ground_at(sx, sy).map_or((cam.target.0 + (sx - w / 2.0).signum() * far, cam.target.1 - far), |g| (g.0, g.1));
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    let (tx, ty) = ((x0 / 8.0).floor() as i32 - 2, (y0 / 8.0).floor() as i32 - 2);
    let ground_view = View { tx, ty, w: ((x1 - x0) / 8.0).ceil() as i32 + 5, h: ((y1 - y0) / 8.0).ceil() as i32 + 5, ..view };
    r.part.set(Part::Ground);
    let ground = r.render(map, ground_view);
    // 立起來的東西往左上偏移最多 `LIFT` 像素，圖要多畫那一圈。
    const LIFT: f32 = 72.0;
    let (ux, uy) = (((x0 - LIFT) / 8.0).floor() as i32 - 2, ((y0 - LIFT) / 8.0).floor() as i32 - 2);
    let upright_view = View { tx: ux, ty: uy, w: ((x1 - x0 + LIFT) / 8.0).ceil() as i32 + 6, h: ((y1 - y0 + LIFT) / 8.0).ceil() as i32 + 6, ..view };
    r.part.set(Part::Upright);
    let wanted = r.want_height.replace(true);
    let upright = r.render(map, upright_view);
    r.want_height.set(wanted);
    r.part.set(Part::All);
    let height = r.height.borrow();
    render(cam, &Scene { ground: &ground, origin: (tx * 8, ty * 8), upright: &upright, height: &height, upright_origin: (ux * 8, uy * 8), sun })
}

/// 陽光：影子從物件腳下往右下（東南）延伸。
#[derive(Debug, Clone, Copy)]
pub struct Sun {
    /// 影子長度 = 高度 × `len`。
    pub len: f32,
    /// 影子最深的程度（0 = 沒影子）。
    pub strength: f32,
}

pub struct Scene<'a> {
    /// 地面貼圖，左上角在世界像素 `origin`，一個像素對一個世界像素。
    pub ground: &'a Canvas,
    pub origin: (i32, i32),
    /// 立起來的東西以斜 45° 畫成的圖（透明處 alpha = 0），左上角在 `upright_origin`。
    pub upright: &'a Canvas,
    /// 與 `upright` 同大，每像素離地高度。
    pub height: &'a [u8],
    pub upright_origin: (i32, i32),
    pub sun: Sun,
}

const SKY: [f32; 3] = [18.0, 22.0, 36.0];

pub fn render(cam: &Camera, scene: &Scene) -> Canvas {
    let (w, h) = cam.size;
    let mut out = Canvas { width: w, height: h, rgba: vec![255; (w * h * 4) as usize] };
    if w == 0 || h == 0 {
        return out;
    }
    let shadow = shadow_map(scene);
    let (gw, gh) = (scene.ground.width as i32, scene.ground.height as i32);
    for sy in 0..h {
        for sx in 0..w {
            let at = ((sy * w + sx) * 4) as usize;
            let mut color = SKY;
            if let Some((x, y, t)) = cam.ground_at(sx as f32 + 0.5, sy as f32 + 0.5) {
                let (u, v) = (x - scene.origin.0 as f32 - 0.5, y - scene.origin.1 as f32 - 0.5);
                if let Some(rgb) = sample(scene.ground, u, v) {
                    let (ix, iy) = (u.round() as i32, v.round() as i32);
                    let dark = if ix >= 0 && iy >= 0 && ix < gw && iy < gh { f32::from(shadow[(iy * gw + ix) as usize]) / 255.0 } else { 0.0 };
                    let lit = 1.0 - scene.sun.strength * dark;
                    // 遠處慢慢融進背景色。
                    let fog = ((t - cam.dist * 1.6) / (cam.dist * 2.0)).clamp(0.0, 0.7);
                    color = [0, 1, 2].map(|c| rgb[c] * lit * (1.0 - fog) + SKY[c] * fog);
                }
            }
            out.rgba[at..at + 3].copy_from_slice(&color.map(|c| c.clamp(0.0, 255.0) as u8));
        }
    }
    // 深度緩衝；地面深度是無限遠。每個立起來的像素重新投影，畫成一小塊。
    let mut zbuf = vec![f32::INFINITY; (w * h) as usize];
    let up = scene.upright;
    for (i, px) in up.rgba.as_chunks::<4>().0.iter().enumerate() {
        if px[3] == 0 {
            continue;
        }
        let height = f32::from(*scene.height.get(i).unwrap_or(&0));
        let (u, v) = ((i as u32 % up.width) as f32, (i as u32 / up.width) as f32);
        let p = [scene.upright_origin.0 as f32 + u + height, scene.upright_origin.1 as f32 + v + height, height];
        let Some((sx, sy, depth)) = cam.project(p) else { continue };
        let s = cam.focal() / depth;
        // 多蓋一圈：相鄰物件高度不同時重投影會裂開，多出的邊用深度測試蓋住細縫。
        let r = s * 0.5 + 1.5;
        let (xa, xb) = (((sx - r).floor() as i32).max(0), ((sx + r).ceil() as i32).min(w as i32));
        let (ya, yb) = (((sy - r).floor() as i32).max(0), ((sy + r).ceil() as i32).min(h as i32));
        for y in ya..yb {
            for x in xa..xb {
                let z = &mut zbuf[(y as u32 * w + x as u32) as usize];
                if depth < *z {
                    *z = depth;
                    let at = ((y as u32 * w + x as u32) * 4) as usize;
                    out.rgba[at..at + 3].copy_from_slice(&px[..3]);
                }
            }
        }
    }
    close_cracks(&mut out, &mut zbuf);
    out
}

/// 補細縫：沒有立起來像素的點，如果左右（或上下）幾格內兩邊都有，就用比較近的那一邊填上。
/// 相鄰物件高度不同時重投影會裂出一條縫（例如屋頂的每片之間），地面會從縫裡透出來。
fn close_cracks(out: &mut Canvas, zbuf: &mut [f32]) {
    const REACH: i32 = 7;
    let (w, h) = (out.width as i32, out.height as i32);
    let src = zbuf.to_vec();
    let rgba = out.rgba.clone();
    for y in 0..h {
        for x in 0..w {
            let at = (y * w + x) as usize;
            if src[at].is_finite() {
                continue;
            }
            let mut best: Option<(f32, usize)> = None;
            for (dx, dy) in [(1, 0), (0, 1)] {
                let find = |sign: i32| {
                    (1..=REACH).find_map(|k| {
                        (x + sign * k * dx >= 0 && x + sign * k * dx < w && y + sign * k * dy >= 0 && y + sign * k * dy < h)
                            .then(|| (y + sign * k * dy) * w + x + sign * k * dx)
                            .filter(|&i| src[i as usize].is_finite())
                    })
                };
                if let (Some(a), Some(b)) = (find(-1), find(1)) {
                    let near = if src[a as usize] < src[b as usize] { a } else { b } as usize;
                    if best.is_none_or(|(d, _)| src[near] < d) {
                        best = Some((src[near], near));
                    }
                }
            }
            if let Some((d, from)) = best {
                zbuf[at] = d;
                out.rgba[at * 4..at * 4 + 3].copy_from_slice(&rgba[from * 4..from * 4 + 3]);
            }
        }
    }
}

/// 雙線性取樣；超出貼圖或沒畫到的地方回 `None`。
fn sample(c: &Canvas, u: f32, v: f32) -> Option<[f32; 3]> {
    let (w, h) = (c.width as i32, c.height as i32);
    let (x0, y0) = (u.floor() as i32, v.floor() as i32);
    if x0 < -1 || y0 < -1 || x0 >= w || y0 >= h {
        return None;
    }
    let (fx, fy) = (u - x0 as f32, v - y0 as f32);
    let mut acc = [0.0f32; 3];
    let mut weight = 0.0;
    for (dx, dy, wt) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
        let (x, y) = ((x0 + dx).clamp(0, w - 1), (y0 + dy).clamp(0, h - 1));
        let i = ((y * w + x) * 4) as usize;
        if c.rgba[i + 3] == 0 {
            continue;
        }
        for k in 0..3 {
            acc[k] += f32::from(c.rgba[i + k]) * wt;
        }
        weight += wt;
    }
    (weight > 0.01).then(|| acc.map(|a| a / weight))
}

/// 地面空間的影子：每個立起來的像素沿陽光方向壓到地上。
fn shadow_map(scene: &Scene) -> Vec<u8> {
    let (gw, gh) = (scene.ground.width as i32, scene.ground.height as i32);
    let mut map = vec![0u8; (gw * gh).max(0) as usize];
    if scene.sun.strength <= 0.0 {
        return map;
    }
    let (lx, ly) = (0.82 * scene.sun.len, 0.57 * scene.sun.len);
    let up = scene.upright;
    for (i, px) in up.rgba.as_chunks::<4>().0.iter().enumerate() {
        let height = f32::from(*scene.height.get(i).unwrap_or(&0));
        if px[3] == 0 || height <= 0.0 {
            continue;
        }
        let (u, v) = ((i as u32 % up.width) as f32, (i as u32 / up.width) as f32);
        let gx = scene.upright_origin.0 as f32 + u + height * (1.0 + lx) - scene.origin.0 as f32;
        let gy = scene.upright_origin.1 as f32 + v + height * (1.0 + ly) - scene.origin.1 as f32;
        let (ix, iy) = (gx.floor() as i32, gy.floor() as i32);
        if ix >= 0 && iy >= 0 && ix < gw && iy < gh {
            map[(iy * gw + ix) as usize] = 255;
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(pitch_deg: f32) -> Camera {
        Camera { target: (100.0, 200.0), pitch: pitch_deg.to_radians(), dist: 300.0, scale: 3.0, size: (640, 400) }
    }

    #[test]
    fn the_target_is_at_the_center_of_the_screen() {
        for deg in [40.0, 55.0, 90.0] {
            let c = cam(deg);
            let (x, y, _) = c.project([100.0, 200.0, 0.0]).unwrap_or_default();
            assert!((x - 320.0).abs() < 0.01 && (y - 200.0).abs() < 0.01, "{deg}: {x},{y}");
        }
    }

    #[test]
    fn looking_straight_down_keeps_the_flat_scale() {
        let c = cam(90.0);
        let (x, y, _) = c.project([110.0, 210.0, 0.0]).unwrap_or_default();
        assert!((x - 350.0).abs() < 0.01 && (y - 230.0).abs() < 0.01, "{x},{y}");
    }

    #[test]
    fn ground_points_round_trip_through_the_screen() {
        let c = cam(55.0);
        for p in [(100.0, 200.0), (130.0, 180.0), (60.0, 240.0)] {
            let (sx, sy, _) = c.project([p.0, p.1, 0.0]).unwrap_or_default();
            let (x, y, _) = c.ground_at(sx, sy).unwrap_or_default();
            assert!((x - p.0).abs() < 0.05 && (y - p.1).abs() < 0.05, "{p:?} → {x},{y}");
        }
    }

    #[test]
    fn farther_ground_looks_smaller_when_tilted() {
        let c = cam(55.0);
        let near = c.project([100.0, 230.0, 0.0]).unwrap_or_default();
        let far = c.project([100.0, 170.0, 0.0]).unwrap_or_default();
        assert!(near.2 < far.2, "南邊（近）深度小");
        let (a, b) = (c.project([100.0, 230.0, 0.0]).unwrap_or_default(), c.project([108.0, 230.0, 0.0]).unwrap_or_default());
        let (d, e) = (c.project([100.0, 170.0, 0.0]).unwrap_or_default(), c.project([108.0, 170.0, 0.0]).unwrap_or_default());
        assert!(b.0 - a.0 > e.0 - d.0, "近處一格比遠處寬");
    }

    #[test]
    fn a_tall_pixel_is_drawn_above_the_ground_and_shades_it() {
        let ground = Canvas { width: 64, height: 64, rgba: [120u8, 160, 90, 255].repeat(64 * 64) };
        // 立起來的圖：一根 4 寬 10 高的柱子，南面（高度 = 離腳底的列數），腳在圖的 (20, 30)。
        let mut upright = Canvas { width: 64, height: 64, rgba: vec![0; 64 * 64 * 4] };
        let mut height = vec![0u8; 64 * 64];
        for v in 20..31 {
            for u in 20..24 {
                let at = (v * 64 + u) as usize;
                upright.rgba[at * 4..at * 4 + 4].copy_from_slice(&[200, 50, 50, 255]);
                height[at] = (30 - v) as u8;
            }
        }
        let scene = Scene { ground: &ground, origin: (0, 0), upright: &upright, height: &height, upright_origin: (0, 0), sun: Sun { len: 0.8, strength: 0.6 } };
        let shadow = shadow_map(&scene);
        // 柱子頂端（高 10）的影子落在腳的右下。
        assert!(shadow.contains(&255), "有影子");
        assert_eq!(shadow[(5 * 64 + 5) as usize], 0, "左上沒有影子");
        let c = Camera { target: (32.0, 40.0), pitch: 55f32.to_radians(), dist: 120.0, scale: 3.0, size: (200, 150) };
        let img = render(&c, &scene);
        assert_eq!(img.rgba.len(), 200 * 150 * 4);
        assert!(img.rgba.as_chunks::<4>().0.iter().any(|p| p[0] == 200 && p[1] == 50), "柱子有畫出來");
    }

    #[test]
    fn a_flat_pixel_lands_where_the_top_down_view_puts_it() {
        let ground = Canvas { width: 8, height: 8, rgba: [0u8, 0, 0, 255].repeat(64) };
        let mut upright = Canvas { width: 64, height: 64, rgba: vec![0; 64 * 64 * 4] };
        let at = (30 * 64 + 40) as usize;
        upright.rgba[at * 4..at * 4 + 4].copy_from_slice(&[9, 9, 9, 255]);
        let height = vec![0u8; 64 * 64];
        let scene = Scene { ground: &ground, origin: (0, 0), upright: &upright, height: &height, upright_origin: (0, 0), sun: Sun { len: 0.8, strength: 0.0 } };
        let c = Camera { target: (32.0, 32.0), pitch: 90f32.to_radians(), dist: 100.0, scale: 3.0, size: (192, 192) };
        let img = render(&c, &scene);
        // 世界 (40, 30) → 螢幕 (96 + 8×3, 96 − 2×3) = (120, 90)。
        let p = &img.rgba[((90 * 192 + 120) * 4) as usize..][..3];
        assert_eq!(p, [9, 9, 9]);
    }
}
