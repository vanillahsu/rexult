//! 真透視的 3D 畫面（原型）：地面是斜躺的貼圖，立起來的東西是朝向鏡頭的立牌，並在地上投影。
//!
//! 不改任何圖資：地面貼圖就是原本的地形與貼地物件（[`crate::render::Part::Ground`]），立牌是
//! [`crate::render::MapRenderer::upright`] 給的物件圖。座標是世界像素（一格 8 像素，x 向東、y 向南、z 向上）。
//! 鏡頭在目標的南方上空往北下看；仰角 90° 時就是正上方俯視。

use crate::font::Canvas;
use crate::map::WorldMap;
use crate::render::{Billboard, MapRenderer, Part, View};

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

    /// 螢幕點的視線方向，已正規化成「沿前方的分量 = 1」，所以射線參數 t 就是深度。
    fn ray(&self, sx: f32, sy: f32) -> V3 {
        let (f, u) = (self.forward(), self.up());
        let k = 1.0 / self.focal();
        let (a, b) = ((sx - self.size.0 as f32 / 2.0) * k, (self.size.1 as f32 / 2.0 - sy) * k);
        [f[0] + a, f[1] + b * u[1], f[2] + b * u[2]]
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
    r.part.set(Part::All);
    let billboards = r.upright(map, ground_view);
    render(cam, &Scene { ground: &ground, origin: (tx * 8, ty * 8), billboards: &billboards, sun })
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
    pub billboards: &'a [Billboard],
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
    // 立牌與盒子用深度緩衝；地面深度是無限遠。
    let mut zbuf = vec![f32::INFINITY; (w * h) as usize];
    for b in scene.billboards {
        match b.solid {
            Some(dims) => draw_box(cam, b, dims, &mut out, &mut zbuf),
            None => draw(cam, b, &mut out, &mut zbuf),
        }
    }
    out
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

/// 地面空間的影子：每個立牌的不透明像素沿陽光方向壓到地上。
fn shadow_map(scene: &Scene) -> Vec<u8> {
    let (gw, gh) = (scene.ground.width as i32, scene.ground.height as i32);
    let mut map = vec![0u8; (gw * gh).max(0) as usize];
    if scene.sun.strength <= 0.0 {
        return map;
    }
    let (lx, ly) = (0.82 * scene.sun.len, 0.57 * scene.sun.len);
    for b in scene.billboards {
        for r in 0..b.height as i32 {
            let height = (b.z + (b.yabove - r) as f32).max(0.0);
            for c in 0..b.width as i32 {
                if b.rgba[((r as u32 * b.width + c as u32) * 4 + 3) as usize] == 0 {
                    continue;
                }
                let gx = b.x - b.xleft as f32 + c as f32 + height * lx - scene.origin.0 as f32;
                let gy = b.y + height * ly - scene.origin.1 as f32;
                let (ix, iy) = (gx.floor() as i32, gy.floor() as i32);
                if ix >= 0 && iy >= 0 && ix < gw && iy < gh {
                    map[(iy * gw + ix) as usize] = 255;
                }
            }
        }
    }
    map
}

fn draw(cam: &Camera, b: &Billboard, out: &mut Canvas, zbuf: &mut [f32]) {
    let Some((ax, ay, depth)) = cam.project([b.x, b.y, b.z]) else { return };
    let s = cam.focal() / depth;
    let (left, top) = (ax - b.xleft as f32 * s, ay - b.yabove as f32 * s);
    let (right, bottom) = (left + b.width as f32 * s, top + b.height as f32 * s);
    let (w, h) = (out.width as i32, out.height as i32);
    let (x0, x1) = ((left.floor() as i32).max(0), (right.ceil() as i32).min(w));
    let (y0, y1) = ((top.floor() as i32).max(0), (bottom.ceil() as i32).min(h));
    for sy in y0..y1 {
        let row = (((sy as f32 + 0.5 - top) / s).floor() as i32).clamp(0, b.height as i32 - 1);
        for sx in x0..x1 {
            let col = (((sx as f32 + 0.5 - left) / s).floor() as i32).clamp(0, b.width as i32 - 1);
            let from = ((row as u32 * b.width + col as u32) * 4) as usize;
            let z = &mut zbuf[(sy * w + sx) as usize];
            if b.rgba[from + 3] != 0 && depth < *z {
                *z = depth;
                let to = ((sy * w + sx) * 4) as usize;
                out.rgba[to..to + 3].copy_from_slice(&b.rgba[from..from + 3]);
            }
        }
    }
}

/// 把物件畫成真正的長方體：頂面、南面、東面各自射線求交，貼圖座標是該點的斜投影位置
/// （點 `(x, y, z)` 在原圖裡落在 `(x - z, y - z)`），所以原圖的牆面會貼回牆面上。
fn draw_box(cam: &Camera, b: &Billboard, (bw, bd, bh, faces): (f32, f32, f32, u8), out: &mut Canvas, zbuf: &mut [f32]) {
    let (x0, y0, z0) = (b.x - bw, b.y - bd, b.z);
    let (x1, y1, z1) = (b.x, b.y, b.z + bh);
    let mut rect = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y, z) in [(x0, y0, z0), (x1, y0, z0), (x0, y1, z0), (x1, y1, z0), (x0, y0, z1), (x1, y0, z1), (x0, y1, z1), (x1, y1, z1)] {
        let Some((sx, sy, _)) = cam.project([x, y, z]) else { return };
        rect = (rect.0.min(sx), rect.1.min(sy), rect.2.max(sx), rect.3.max(sy));
    }
    let (w, h) = (out.width as i32, out.height as i32);
    let (px0, px1) = ((rect.0.floor() as i32).max(0), (rect.2.ceil() as i32).min(w));
    let (py0, py1) = ((rect.1.floor() as i32).max(0), (rect.3.ceil() as i32).min(h));
    let e = cam.eye();
    for sy in py0..py1 {
        for sx in px0..px1 {
            let d = cam.ray(sx as f32 + 0.5, sy as f32 + 0.5);
            // 候選面：頂面（從上看）、南面（鏡頭在南邊）、東面（鏡頭在東邊）。
            let mut hits = [None; 3];
            if faces & 1 != 0 && d[2] < -1e-5 && e[2] > z1 {
                let t = (z1 - e[2]) / d[2];
                let (x, y) = (e[0] + t * d[0], e[1] + t * d[1]);
                if x >= x0 && x <= x1 && y >= y0 && y <= y1 {
                    hits[0] = Some((t, x, y, z1));
                }
            }
            if faces & 2 != 0 && d[1] < -1e-5 && e[1] > y1 {
                let t = (y1 - e[1]) / d[1];
                let (x, z) = (e[0] + t * d[0], e[2] + t * d[2]);
                if x >= x0 && x <= x1 && z >= z0 && z <= z1 {
                    hits[1] = Some((t, x, y1, z));
                }
            }
            if faces & 4 != 0 && d[0] < -1e-5 && e[0] > x1 {
                let t = (x1 - e[0]) / d[0];
                let (y, z) = (e[1] + t * d[1], e[2] + t * d[2]);
                if y >= y0 && y <= y1 && z >= z0 && z <= z1 {
                    hits[2] = Some((t, x1, y, z));
                }
            }
            hits.sort_by(|a, b| a.map_or(f32::MAX, |h| h.0).total_cmp(&b.map_or(f32::MAX, |h| h.0)));
            for (t, x, y, z) in hits.into_iter().flatten() {
                let (col, row) = ((b.xleft as f32 + (x - b.x) - (z - b.z)).round() as i32, (b.yabove as f32 + (y - b.y) - (z - b.z)).round() as i32);
                if col < 0 || row < 0 || col >= b.width as i32 || row >= b.height as i32 {
                    continue;
                }
                let from = ((row as u32 * b.width + col as u32) * 4) as usize;
                if b.rgba[from + 3] == 0 {
                    continue;
                }
                let zb = &mut zbuf[(sy * w + sx) as usize];
                if t < *zb {
                    *zb = t;
                    let to = ((sy * w + sx) * 4) as usize;
                    out.rgba[to..to + 3].copy_from_slice(&b.rgba[from..from + 3]);
                }
                break;
            }
        }
    }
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
    fn a_billboard_stands_over_its_shadow() {
        let ground = Canvas { width: 64, height: 64, rgba: [120u8, 160, 90, 255].repeat(64 * 64) };
        // 一根 10×20 的柱子，腳在 (30, 30)。
        let post = Billboard { x: 30.0, y: 30.0, z: 0.0, width: 10, height: 20, xleft: 5, yabove: 19, rgba: [200u8, 50, 50, 255].repeat(200), solid: None };
        let scene = Scene { ground: &ground, origin: (0, 0), billboards: std::slice::from_ref(&post), sun: Sun { len: 0.8, strength: 0.6 } };
        let shadow = shadow_map(&scene);
        // 影子落在腳的右下，不在左上。
        assert_eq!(shadow[(34 * 64 + 40) as usize], 255);
        assert_eq!(shadow[(20 * 64 + 20) as usize], 0);
        let c = Camera { target: (32.0, 32.0), pitch: 55f32.to_radians(), dist: 120.0, scale: 3.0, size: (200, 150) };
        let img = render(&c, &scene);
        assert_eq!(img.rgba.len(), 200 * 150 * 4);
        assert!(img.rgba.as_chunks::<4>().0.iter().any(|p| p[0] == 200 && p[1] == 50), "立牌有畫出來");
    }
}
