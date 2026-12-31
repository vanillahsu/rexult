//! HD-2D 氛圍模式（可切換）：在原作斜 45° 像素畫面上疊加：
//! 1. 依時段變化的角色腳底接觸陰影與方向性投影（Contact & Directional Shadow）
//! 2. 真正的彩色動態點光源（火把、燈籠、壁爐、營火隨時間微幅閃爍）
//! 3. 半解析度可分離方框模糊泛光（Emissive Bloom）
//! 4. 破曉／黃昏金光色調與夜晚冷藍對比
//! 5. 微縮景深移軸模糊（Tilt-Shift DoF，中央清晰、上下邊緣輕柔失焦）
//! 6. 夜間螢火蟲與地城餘燼微粒
//! 7. 電影感柔和暗角（Vignette）

use rexult_data::font::Canvas;
use rexult_data::game::GameKind;
use rexult_data::light::brightness;
use rexult_data::map::{chunks_near, delta, ObjKind, ShapeInfos, WorldMap};

/// 遮蔽網格在視窗四周保留的邊界格數（避免畫面邊緣的光源或牆壁被裁切）。
const OCC_PAD: isize = 4;

/// HD-2D 氛圍強度預設（對應 `prefs.hd2d`：`0=關, 1=柔和, 2=濃郁`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hd2dMode {
    /// 柔和模式：保留完全銳利像素（無移軸模糊），輕量光暈、暗角與動態光源。
    Soft,
    /// 濃郁模式：完整 HD-2D 氛圍（含移軸景深、較強 Bloom、冷暖色溫對比與螢火蟲）。
    Full,
}

impl Hd2dMode {
    pub(super) fn from_pref(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Soft),
            2 => Some(Self::Full),
            _ => None,
        }
    }

    pub(super) fn label(v: u8) -> &'static str {
        match v {
            1 => "柔和",
            2 => "濃郁",
            _ => "關",
        }
    }
}

/// HD-2D 環境參數。
#[derive(Debug, Clone, Copy)]
pub(super) struct Hd2dEnv {
    /// 強度模式。
    pub mode: Hd2dMode,
    /// 夜色強度（0.0 白天 – 1.0 深夜／地城）。
    pub night: f32,
    /// 遊戲時間（分鐘，0..1440）。
    pub clock: i32,
    /// 是否位於地城（地城不套用日出日落金光，粒子改為餘燼／微塵）。
    pub dungeon: bool,
    /// 動畫相位。
    pub phase: u32,
    /// 是否已套用 Exult 原版調色盤（`true` 時溫和調降額外冷暖色溫偏移，避免重複疊加）。
    pub using_pal: bool,
    /// 是否啟用移軸景深模糊（僅 `Hd2dMode::Full` 生效）。
    pub dof: bool,
}

/// 螢幕座標上的動態光源。
#[derive(Debug, Clone, Copy)]
pub(super) struct LightPoint {
    pub x: f32,
    pub y: f32,
    /// 影響半徑（世界像素）。
    pub radius: f32,
    /// 光源強度（約 0.2–1.2）。
    pub intensity: f32,
    /// 光色 RGB（0.0–1.0）。
    pub color: [f32; 3],
    /// 閃爍相位種子。
    pub seed: u32,
}

/// 螢幕座標上的人物腳底位置（用來畫接觸陰影）。
#[derive(Debug, Clone, Copy)]
pub(super) struct ActorShadow {
    pub x: f32,
    pub y: f32,
}

/// 依遊戲物件與隊伍隨身物品收集畫面內的動態光源，並同步建立輕量 2D 遮蔽網格。
pub(super) fn collect_lights_into(map: &WorldMap, infos: &ShapeInfos, kind: GameKind, view_origin: (i32, i32), (w, h): (u32, u32), lift_cutoff: u8, scratch: &mut Hd2dScratch) {
    let out = &mut scratch.lights;
    out.clear();
    let gw = (w as usize).div_ceil(8) + (OCC_PAD as usize) * 2;
    let gh = (h as usize).div_ceil(8) + (OCC_PAD as usize) * 2;
    scratch.occ_w = gw;
    scratch.occ_h = gh;
    scratch.occ_grid.clear();
    scratch.occ_grid.resize(gw * gh, 0);
    let occ_grid = &mut scratch.occ_grid;

    let (slide_x, slide_y) = (scratch.slide.0 as f32, scratch.slide.1 as f32);
    let (wf, hf) = (w as f32, h as f32);
    let to_screen = |tx: u16, ty: u16, tz: u8| -> (f32, f32) {
        let lft = 4 * i32::from(tz);
        let dx = delta(view_origin.0, i32::from(tx));
        let dy = delta(view_origin.1, i32::from(ty));
        let sx = dx * 8 + 4 - lft;
        let sy = dy * 8 + 4 - lft;
        (sx as f32, sy as f32)
    };
    let push_light = |out: &mut Vec<LightPoint>, x: f32, y: f32, b: u8, color: [f32; 3], seed: u32| {
        if out.len() >= 48 {
            return;
        }
        let radius = 26.0 + f32::from(b) * 14.0;
        if x < -radius || y < -radius || x > wf + radius || y > hf + radius {
            return;
        }
        let intensity = (0.35 + f32::from(b) * 0.14).min(1.25);
        out.push(LightPoint { x, y, radius, intensity, color, seed });
    };
    // 主角與隊友手上拿的火把／燈（聖者自身與航行中乘客固定中央不套捲動偏移，其餘隊友與世界對齊）。
    for &(tx, ty, tz, b, is_avatar) in &scratch.party_lights {
        if b > 0 {
            let (sx, sy) = to_screen(tx, ty, tz);
            let (ox, oy) = if is_avatar || map.rides_tile(i32::from(tx), i32::from(ty)) { (0.0, 0.0) } else { (slide_x, slide_y) };
            push_light(out, sx + ox, sy + oy, b, [1.0, 0.72, 0.36], u32::from(tx) ^ (u32::from(ty) << 8));
        }
    }
    // 視窗附近地面／牆上的發光物件與遮蔽物（單次掃描 chunk）。
    let center_tx = view_origin.0 + (w / 16) as i32;
    let center_ty = view_origin.1 + (h / 16) as i32;
    let range = (w.max(h) / 16 + 10) as i32;
    let (gwi, ghi) = (gw as isize, gh as isize);
    for ci in chunks_near(center_tx, center_ty, range) {
        let Some(list) = map.objects.get(ci) else { continue };
        for o in list {
            if o.kind == ObjKind::Npc || o.tz >= lift_cutoff {
                continue;
            }
            // 標記不透光的實心牆壁／高大物件至 2D 遮蔽網格。
            let info = infos.get(o.shape);
            let blocks = (info.occludes || (info.solid && info.height >= 2)) && !info.translucent && info.class != rexult_data::barge::CLASS && !info.door;
            if blocks {
                let (xs, ys, _) = infos.dims(o.shape, o.frame);
                let lft_tiles = i32::from(o.tz) / 2;
                let base_gx = (delta(view_origin.0, i32::from(o.tx)) - lft_tiles) as isize + OCC_PAD;
                let base_gy = (delta(view_origin.1, i32::from(o.ty)) - lft_tiles) as isize + OCC_PAD;
                for dy in 0..ys.max(1) as isize {
                    let gy = base_gy - dy;
                    if gy < 0 || gy >= ghi {
                        continue;
                    }
                    let row = gy as usize * gw;
                    for dx in 0..xs.max(1) as isize {
                        let gx = base_gx - dx;
                        if gx >= 0 && gx < gwi {
                            occ_grid[row + gx as usize] = 1;
                        }
                    }
                }
            }
            if out.len() >= 48 {
                continue;
            }
            let b = brightness(kind, o.shape, o.frame);
            if b == 0 {
                continue;
            }
            // 魔法類光源偏青藍，火焰／燈籠偏暖橘。
            let color = match o.shape {
                198 | 526 | 825 | 796 | 998 => [0.55, 0.80, 1.0],
                _ => [1.0, 0.68, 0.32],
            };
            let (sx, sy) = to_screen(o.tx, o.ty, o.tz);
            let (ox, oy) = if map.rides(o) { (0.0, 0.0) } else { (slide_x, slide_y) };
            let seed = (u32::from(o.tx).wrapping_mul(73856093)) ^ (u32::from(o.ty).wrapping_mul(19349663)) ^ u32::from(o.shape);
            push_light(out, sx + ox, sy + oy, b, color, seed);
        }
    }
}

/// 收集畫面內可見的 NPC 腳底座標（重用輸出緩衝區；若戶外視角且角色在屋頂下則略過以免陰影畫在屋頂上）。
pub(super) fn collect_shadows_into(map: &WorldMap, col: &rexult_data::walk::Collision, view_origin: (i32, i32), (w, h): (u32, u32), lift_cutoff: u8, slide: (i32, i32), out: &mut Vec<ActorShadow>) {
    out.clear();
    let (wf, hf) = (w as f32, h as f32);
    for n in &map.npcs {
        if n.unused || n.shape == 0 || n.tz >= lift_cutoff || (n.num == 0 && map.hide_avatar) || (n.num != 0 && !n.follow && n.flags & 1 != 0) {
            continue;
        }
        let (tx, ty, tz) = n.display_pos();
        if lift_cutoff == 255 && col.ceiling(i32::from(tx), i32::from(ty), i32::from(tz)).is_some() {
            continue;
        }
        let lft = 4 * i32::from(tz);
        let dx = delta(view_origin.0, i32::from(tx));
        let dy = delta(view_origin.1, i32::from(ty));
        let (ox, oy) = if n.num == 0 || map.rides_tile(i32::from(tx), i32::from(ty)) { (0, 0) } else { slide };
        let sx = (dx * 8 + 5 - lft + ox) as f32;
        let sy = (dy * 8 + 6 - lft + oy) as f32;
        if sx >= -16.0 && sx <= wf + 16.0 && sy >= -16.0 && sy <= hf + 16.0 {
            out.push(ActorShadow { x: sx, y: sy });
        }
    }
}

/// 依遊戲時間（分鐘）計算方向性投影偏移與長度 `(dx, dy, len_scale)`。
fn shadow_offset(clock: i32, dungeon: bool) -> (f32, f32, f32) {
    if dungeon {
        return (0.0, 0.0, 1.0);
    }
    let m = clock.rem_euclid(1440) as f32;
    if !(300.0..=1200.0).contains(&m) {
        return (0.5, 0.5, 1.0);
    }
    // 05:00 (-1.0) → 12:30 (0.0) → 20:00 (+1.0)
    let t = (m - 750.0) / 450.0;
    let dx = t * 5.0;
    let dy = 0.8 + t.abs() * 1.6;
    let len_scale = 1.0 + t.abs() * 0.45;
    (dx, dy, len_scale)
}

/// 依遊戲時間（分鐘）計算晨曦／黃昏金光強度（0.0–1.0）。
fn golden_hour(clock: i32, dungeon: bool) -> f32 {
    if dungeon {
        return 0.0;
    }
    let m = clock.rem_euclid(1440) as f32;
    let dawn = (1.0 - ((m - 390.0).abs() / 90.0)).max(0.0); // 06:30 ± 1.5h
    let dusk = (1.0 - ((m - 1110.0).abs() / 90.0)).max(0.0); // 18:30 ± 1.5h
    dawn.max(dusk)
}

/// 可重用的 HD-2D 暫存緩衝區（穩態每幀零 Heap 配置）。
#[derive(Default)]
pub(super) struct Hd2dScratch {
    pub(super) party_lights: Vec<(u16, u16, u8, u8, bool)>,
    pub(super) worn_slots: Vec<u8>,
    pub(super) lights: Vec<LightPoint>,
    pub(super) shadows: Vec<ActorShadow>,
    occ_grid: Vec<u8>,
    occ_w: usize,
    occ_h: usize,
    /// 平滑捲動位移（像素），用來對齊世界光源、遮蔽網格與陰影。
    pub(super) slide: (i32, i32),
    vis_grid: Vec<f32>,
    light_buf: Vec<f32>,
    bloom: Vec<[f32; 3]>,
    tmp: Vec<[f32; 3]>,
    top_band: Vec<u8>,
    bot_band: Vec<u8>,
}

/// 套用 HD-2D 氛圍後處理（直接使用 `scratch` 內收集的光源、陰影與遮蔽網格，穩態零配置）。
pub(super) fn apply_scratch(c: &mut Canvas, env: Hd2dEnv, scratch: &mut Hd2dScratch) {
    let Hd2dScratch { lights, shadows, occ_grid, occ_w, occ_h, slide, vis_grid, light_buf, bloom, tmp, top_band, bot_band, .. } = scratch;
    apply_inner(c, lights, shadows, occ_grid, *occ_w, *occ_h, *slide, env, vis_grid, light_buf, bloom, tmp, top_band, bot_band);
}

/// 套用 HD-2D 氛圍後處理（測試便利包裝；正式渲染請用 [`apply_scratch`] 重用所有緩衝區）。
#[cfg(test)]
pub(super) fn apply(c: &mut Canvas, lights: &[LightPoint], shadows: &[ActorShadow], env: Hd2dEnv) {
    let mut scratch = Hd2dScratch::default();
    apply_with(c, lights, shadows, env, &mut scratch);
}

/// 套用 HD-2D 氛圍後處理（外部傳入光源與陰影，重用 `scratch` 的中間緩衝區與遮蔽網格）。
#[cfg(test)]
pub(super) fn apply_with(c: &mut Canvas, lights: &[LightPoint], shadows: &[ActorShadow], env: Hd2dEnv, scratch: &mut Hd2dScratch) {
    apply_inner(
        c,
        lights,
        shadows,
        &scratch.occ_grid,
        scratch.occ_w,
        scratch.occ_h,
        scratch.slide,
        env,
        &mut scratch.vis_grid,
        &mut scratch.light_buf,
        &mut scratch.bloom,
        &mut scratch.tmp,
        &mut scratch.top_band,
        &mut scratch.bot_band,
    );
}

/// 套用 HD-2D 氛圍後處理（接觸陰影與方向性投影 → 2D 軟遮蔽動態點光源 → 半解析度 Bloom → 晨昏/藍夜色溫 → 微縮景深移軸 → 粒子 → 暗角）。
#[allow(clippy::too_many_arguments)]
fn apply_inner(
    c: &mut Canvas,
    lights: &[LightPoint],
    shadows: &[ActorShadow],
    occ_grid: &[u8],
    occ_w: usize,
    occ_h: usize,
    slide: (i32, i32),
    env: Hd2dEnv,
    vis_grid: &mut Vec<f32>,
    light_buf: &mut Vec<f32>,
    bloom: &mut Vec<[f32; 3]>,
    tmp: &mut Vec<[f32; 3]>,
    top_band: &mut Vec<u8>,
    bot_band: &mut Vec<u8>,
) {
    let (w, h) = (c.width as usize, c.height as usize);
    if w < 4 || h < 4 || c.rgba.len() < w * h * 4 {
        return;
    }
    let Hd2dEnv { mode, night, clock, dungeon, phase, using_pal, dof } = env;
    let is_full = mode == Hd2dMode::Full;
    let k = if is_full { 1.0f32 } else { 0.65f32 };

    // 1. 接觸陰影 + 依時段變化的方向性投影。
    let (sdx, sdy, slen) = shadow_offset(clock, dungeon);
    let cast_alpha = if dungeon { 0.14 } else { 0.18 + (1.0 - night) * 0.12 };
    for s in shadows {
        // 較長的方向性地面投影。
        if sdx.abs() > 0.25 {
            let (cx, cy) = (s.x + sdx, s.y + sdy);
            let (rx, ry) = (6.0 * slen, 2.8f32);
            let x0 = (cx - rx).floor().max(0.0) as usize;
            let x1 = (cx + rx).ceil().min((w - 1) as f32) as usize;
            let y0 = (cy - ry).floor().max(0.0) as usize;
            let y1 = (cy + ry).ceil().min((h - 1) as f32) as usize;
            for y in y0..=y1 {
                let ny = (y as f32 - cy) / ry;
                for x in x0..=x1 {
                    let nx = (x as f32 - cx) / rx;
                    let d2 = nx * nx + ny * ny;
                    if d2 < 1.0 {
                        let dark = 1.0 - (1.0 - d2) * cast_alpha;
                        let i = (y * w + x) * 4;
                        c.rgba[i] = (c.rgba[i] as f32 * dark) as u8;
                        c.rgba[i + 1] = (c.rgba[i + 1] as f32 * dark) as u8;
                        c.rgba[i + 2] = (c.rgba[i + 2] as f32 * dark) as u8;
                    }
                }
            }
        }
        // 角色腳底緊貼地面的核心接觸陰影。
        let (cx, cy) = (s.x, s.y);
        let (rx, ry) = (6.5f32, 3.2f32);
        let x0 = (cx - rx).floor().max(0.0) as usize;
        let x1 = (cx + rx).ceil().min((w - 1) as f32) as usize;
        let y0 = (cy - ry).floor().max(0.0) as usize;
        let y1 = (cy + ry).ceil().min((h - 1) as f32) as usize;
        for y in y0..=y1 {
            let ny = (y as f32 - cy) / ry;
            for x in x0..=x1 {
                let nx = (x as f32 - cx) / rx;
                let d2 = nx * nx + ny * ny;
                if d2 < 1.0 {
                    let dark = 1.0 - (1.0 - d2) * 0.28;
                    let i = (y * w + x) * 4;
                    c.rgba[i] = (c.rgba[i] as f32 * dark) as u8;
                    c.rgba[i + 1] = (c.rgba[i + 1] as f32 * dark) as u8;
                    c.rgba[i + 2] = (c.rgba[i + 2] as f32 * dark) as u8;
                }
            }
        }
    }

    // 2. 動態彩色點光源（夜晚與室內效果更明顯，白天仍保留微弱暖光；搭配輕量 2D 網格軟遮蔽）。
    let light_scale = (0.28 + night * 0.95) * k;
    let time = phase as f32 * 0.17;
    if !lights.is_empty() {
        let len = w * h * 3;
        light_buf.clear();
        light_buf.resize(len, 0.0);
        let has_occ = occ_w > 0 && occ_h > 0 && occ_grid.len() >= occ_w * occ_h;
        let (owi, ohi) = (occ_w as isize, occ_h as isize);
        for l in lights {
            let flicker = 1.0 + 0.08 * (time + (l.seed % 97) as f32 * 0.37).sin() + 0.04 * (time * 2.3 + (l.seed % 53) as f32).cos();
            let r = l.radius * (0.96 + 0.04 * flicker);
            let r2 = r * r;
            let strength = l.intensity * light_scale * flicker;
            let x0 = (l.x - r).floor().max(0.0) as usize;
            let x1 = (l.x + r).ceil().min((w - 1) as f32) as usize;
            let y0 = (l.y - r).floor().max(0.0) as usize;
            let y1 = (l.y + r).ceil().min((h - 1) as f32) as usize;
            if has_occ {
                // 以 tile 解析度計算此光源的可見度網格，繪製時再做雙線性內插形成柔和半影。
                let gx0 = (((x0 as f32 - 4.0) * 0.125).floor() as isize + OCC_PAD).clamp(0, owi - 1);
                let gx1 = (((x1 as f32 - 4.0) * 0.125).ceil() as isize + OCC_PAD).clamp(gx0, owi - 1);
                let gy0 = (((y0 as f32 - 4.0) * 0.125).floor() as isize + OCC_PAD).clamp(0, ohi - 1);
                let gy1 = (((y1 as f32 - 4.0) * 0.125).ceil() as isize + OCC_PAD).clamp(gy0, ohi - 1);
                let lgx = ((l.x - 4.0) * 0.125).round() as isize + OCC_PAD;
                let lgy = ((l.y - 4.0) * 0.125).round() as isize + OCC_PAD;
                let vw = (gx1 - gx0 + 1) as usize;
                let vh = (gy1 - gy0 + 1) as usize;
                vis_grid.clear();
                vis_grid.resize(vw * vh, 1.0);
                for gy in gy0..=gy1 {
                    let vrow = (gy - gy0) as usize * vw;
                    let ady = gy - lgy;
                    for gx in gx0..=gx1 {
                        let adx = gx - lgx;
                        let steps = adx.abs().max(ady.abs());
                        if steps < 2 {
                            continue;
                        }
                        let mut vis = 1.0f32;
                        let inv = 1.0 / steps as f32;
                        for s in 1..steps {
                            let t = s as f32 * inv;
                            let sx = (lgx as f32 + adx as f32 * t).round() as isize;
                            let sy = (lgy as f32 + ady as f32 * t).round() as isize;
                            if sx >= 0 && sy >= 0 && sx < owi && sy < ohi && occ_grid[sy as usize * occ_w + sx as usize] != 0 {
                                vis *= 0.45;
                                if vis <= 0.22 {
                                    vis = 0.22;
                                    break;
                                }
                            }
                        }
                        vis_grid[vrow + (gx - gx0) as usize] = vis;
                    }
                }
                let max_vx = vw.saturating_sub(1);
                let max_vy = vh.saturating_sub(1);
                for y in y0..=y1 {
                    let dy = y as f32 - l.y;
                    let dy2 = dy * dy;
                    let fy = ((y as f32 - slide.1 as f32 - 4.0) * 0.125 + OCC_PAD as f32 - gy0 as f32).clamp(0.0, max_vy as f32);
                    let iy = fy as usize;
                    let iy1 = (iy + 1).min(max_vy);
                    let ty = fy - iy as f32;
                    let vrow0 = iy * vw;
                    let vrow1 = iy1 * vw;
                    for x in x0..=x1 {
                        let dx = x as f32 - l.x;
                        let d2 = dx * dx + dy2;
                        if d2 >= r2 {
                            continue;
                        }
                        let fx = ((x as f32 - slide.0 as f32 - 4.0) * 0.125 + OCC_PAD as f32 - gx0 as f32).clamp(0.0, max_vx as f32);
                        let ix = fx as usize;
                        let ix1 = (ix + 1).min(max_vx);
                        let tx = fx - ix as f32;
                        let v00 = vis_grid[vrow0 + ix];
                        let v10 = vis_grid[vrow0 + ix1];
                        let v01 = vis_grid[vrow1 + ix];
                        let v11 = vis_grid[vrow1 + ix1];
                        let top = v00 + (v10 - v00) * tx;
                        let bot = v01 + (v11 - v01) * tx;
                        let vis = top + (bot - top) * ty;
                        // 平滑二次衰減（比線性更自然、核心更暖）。
                        let fall = 1.0 - d2 / r2;
                        let att = fall * fall * strength * vis;
                        let idx = (y * w + x) * 3;
                        light_buf[idx] += l.color[0] * att;
                        light_buf[idx + 1] += l.color[1] * att;
                        light_buf[idx + 2] += l.color[2] * att;
                    }
                }
            } else {
                for y in y0..=y1 {
                    let dy = y as f32 - l.y;
                    let dy2 = dy * dy;
                    for x in x0..=x1 {
                        let dx = x as f32 - l.x;
                        let d2 = dx * dx + dy2;
                        if d2 >= r2 {
                            continue;
                        }
                        // 平滑二次衰減（比線性更自然、核心更暖）。
                        let fall = 1.0 - d2 / r2;
                        let att = fall * fall * strength;
                        let idx = (y * w + x) * 3;
                        light_buf[idx] += l.color[0] * att;
                        light_buf[idx + 1] += l.color[1] * att;
                        light_buf[idx + 2] += l.color[2] * att;
                    }
                }
            }
        }
        for (p, px) in c.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let idx = p * 3;
            let lr = light_buf[idx].min(1.6);
            let lg = light_buf[idx + 1].min(1.6);
            let lb = light_buf[idx + 2].min(1.6);
            if lr > 0.001 || lg > 0.001 || lb > 0.001 {
                // 混合照亮底色與少量加色光暈，讓深色環境也能自然看到暖橘邊光。
                px[0] = ((px[0] as f32) * (1.0 + lr * 0.85) + lr * 38.0).clamp(0.0, 255.0) as u8;
                px[1] = ((px[1] as f32) * (1.0 + lg * 0.85) + lg * 26.0).clamp(0.0, 255.0) as u8;
                px[2] = ((px[2] as f32) * (1.0 + lb * 0.85) + lb * 16.0).clamp(0.0, 255.0) as u8;
            }
        }
    }

    // 3. 半解析度可分離方框模糊 Bloom（O(w*h) 滑動視窗）。
    let (bw, bh) = ((w / 2).max(1), (h / 2).max(1));
    let blen = bw * bh;
    bloom.clear();
    bloom.resize(blen, [0.0; 3]);
    tmp.clear();
    tmp.resize(blen, [0.0; 3]);
    for by in 0..bh {
        let sy = (by * 2).min(h - 1);
        for bx in 0..bw {
            let sx = (bx * 2).min(w - 1);
            let i = (sy * w + sx) * 4;
            let (r, g, b) = (c.rgba[i] as f32, c.rgba[i + 1] as f32, c.rgba[i + 2] as f32);
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            if luma > 165.0 {
                let excess = ((luma - 165.0) / 90.0).min(1.0);
                bloom[by * bw + bx] = [r * excess, g * excess, b * excess];
            }
        }
    }
    const RAD: isize = 3;
    let norm = 1.0 / (RAD * 2 + 1) as f32;
    let (bwi, bhi) = (bw as isize, bh as isize);
    // 水平滑動視窗模糊。
    for by in 0..bh {
        let row = by * bw;
        let mut acc = [0.0f32; 3];
        for dx in -RAD..=RAD {
            let s = bloom[row + dx.clamp(0, bwi - 1) as usize];
            acc[0] += s[0];
            acc[1] += s[1];
            acc[2] += s[2];
        }
        tmp[row] = [acc[0] * norm, acc[1] * norm, acc[2] * norm];
        for bx in 1..bw {
            let out_x = (bx as isize - 1 - RAD).clamp(0, bwi - 1) as usize;
            let in_x = (bx as isize + RAD).clamp(0, bwi - 1) as usize;
            let so = bloom[row + out_x];
            let si = bloom[row + in_x];
            acc[0] += si[0] - so[0];
            acc[1] += si[1] - so[1];
            acc[2] += si[2] - so[2];
            tmp[row + bx] = [acc[0] * norm, acc[1] * norm, acc[2] * norm];
        }
    }
    // 垂直滑動視窗模糊。
    for bx in 0..bw {
        let mut acc = [0.0f32; 3];
        for dy in -RAD..=RAD {
            let s = tmp[dy.clamp(0, bhi - 1) as usize * bw + bx];
            acc[0] += s[0];
            acc[1] += s[1];
            acc[2] += s[2];
        }
        bloom[bx] = [acc[0] * norm, acc[1] * norm, acc[2] * norm];
        for by in 1..bh {
            let out_y = (by as isize - 1 - RAD).clamp(0, bhi - 1) as usize;
            let in_y = (by as isize + RAD).clamp(0, bhi - 1) as usize;
            let so = tmp[out_y * bw + bx];
            let si = tmp[in_y * bw + bx];
            acc[0] += si[0] - so[0];
            acc[1] += si[1] - so[1];
            acc[2] += si[2] - so[2];
            bloom[by * bw + bx] = [acc[0] * norm, acc[1] * norm, acc[2] * norm];
        }
    }

    // 4. 合成 Bloom + 晨昏金光 / 藍夜冷暖對比 + 電影感暗角（Vignette）。
    // 使用 Exult 原版調色盤時溫和縮放色溫偏移，避免與原版藍夜／晨昏調色盤重複疊加。
    let grade_k = if using_pal { 0.35f32 } else { 1.0f32 };
    let bloom_k = (0.34 + night * 0.28) * k;
    let cool_k = (night * 0.16).min(0.16) * k * grade_k;
    let gold = golden_hour(clock, dungeon) * 0.16 * k * grade_k;
    let (inv_w, inv_h) = (2.0 / w as f32, 2.0 / h as f32);
    for y in 0..h {
        let ny = y as f32 * inv_h - 1.0;
        let by = (y / 2).min(bh - 1);
        for x in 0..w {
            let nx = x as f32 * inv_w - 1.0;
            let bx = (x / 2).min(bw - 1);
            let bl = bloom[by * bw + bx];
            // 柔和暗角（邊緣壓暗，讓中心焦點更立體）。
            let r2 = nx * nx * 0.78 + ny * ny * 0.96;
            let vig = (1.0 - r2 * (0.20 + night * 0.18) * k).clamp(0.50, 1.0);
            let i = (y * w + x) * 4;
            let r = (c.rgba[i] as f32 * (1.0 - cool_k * 0.55 + gold * 0.85) + bl[0] * bloom_k) * vig;
            let g = (c.rgba[i + 1] as f32 * (1.0 - cool_k * 0.25 + gold * 0.32) + bl[1] * bloom_k) * vig;
            let b = (c.rgba[i + 2] as f32 * (1.0 + cool_k * 0.35 - gold * 0.45) + bl[2] * bloom_k) * vig;
            c.rgba[i] = r.clamp(0.0, 255.0) as u8;
            c.rgba[i + 1] = g.clamp(0.0, 255.0) as u8;
            c.rgba[i + 2] = b.clamp(0.0, 255.0) as u8;
        }
    }

    // 5. 微縮景深移軸模糊（Tilt-Shift DoF）：僅濃郁模式啟用，中央 56% 保持銳利，且只複製上下邊帶。
    if is_full && dof && h >= 16 {
        let band = 0.22f32;
        let row_bytes = w * 4;
        let top_rows = ((h as f32 * band).ceil() as usize + 2).min(h);
        let bot_start = (h as f32 * (1.0 - band)).floor().max(0.0) as usize;
        let bot_copy_start = bot_start.saturating_sub(1);

        top_band.clear();
        top_band.extend_from_slice(&c.rgba[..top_rows * row_bytes]);
        bot_band.clear();
        bot_band.extend_from_slice(&c.rgba[bot_copy_start * row_bytes..]);

        let blur_band = |dst: &mut [u8], src: &[u8], y_start: usize, y_end: usize, src_origin: usize| {
            for y in y_start..y_end {
                let yf = y as f32 / (h - 1) as f32;
                let edge = if yf < band {
                    (band - yf) / band
                } else if yf > 1.0 - band {
                    (yf - (1.0 - band)) / band
                } else {
                    0.0
                };
                if edge <= 0.01 {
                    continue;
                }
                let mix = (edge * edge * 0.62).min(0.62);
                let inv_mix = 1.0 - mix;
                let sy = y - src_origin;
                let y_up = y.saturating_sub(1) - src_origin;
                let y_dn = (y + 1).min(h - 1) - src_origin;
                let d_row = y * row_bytes;
                let row_c = sy * row_bytes;
                let row_u = y_up * row_bytes;
                let row_d = y_dn * row_bytes;
                for x in 0..w {
                    let xl = x.saturating_sub(1) * 4;
                    let xc = x * 4;
                    let xr = (x + 1).min(w - 1) * 4;
                    for ch in 0..3 {
                        let center = src[row_c + xc + ch] as f32;
                        let blur = (src[row_u + xc + ch] as f32 + src[row_d + xc + ch] as f32 + src[row_c + xl + ch] as f32 + src[row_c + xr + ch] as f32) * 0.25;
                        dst[d_row + xc + ch] = (center * inv_mix + blur * mix).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        };
        let top_end = ((h as f32 * band).ceil() as usize).min(h);
        blur_band(&mut c.rgba, top_band, 0, top_end, 0);
        blur_band(&mut c.rgba, bot_band, bot_start, h, bot_copy_start);
    }

    // 6. 夜間螢火蟲與地城餘燼微粒。
    if night > 0.2 || dungeon {
        let count = ((w * h) / 6500).clamp(8, 28);
        let t = phase as f32 * if dungeon { 0.08 } else { 0.12 };
        let level = (if dungeon { night.max(0.45) * 0.72 } else { night }) * k;
        let tint: [f32; 3] = if dungeon { [255.0, 150.0, 75.0] } else { [255.0, 225.0, 115.0] };
        for k in 0..count {
            let seed = (k as u32).wrapping_mul(0x9E3779B9);
            let base_x = ((seed >> 8) as f32 / (u32::MAX >> 8) as f32) * w as f32;
            let base_y = ((seed.rotate_left(13) >> 8) as f32 / (u32::MAX >> 8) as f32) * h as f32;
            let drift_x = (t * 0.8 + k as f32 * 1.7).sin() * 14.0;
            let drift_y = (t * 0.6 + k as f32 * 2.3).cos() * 10.0;
            let pulse = (0.35 + 0.65 * ((t * 1.5 + k as f32 * 3.1).sin() * 0.5 + 0.5)) * level;
            let px = (base_x + drift_x).round() as i32;
            let py = (base_y + drift_y).round() as i32;
            for &(dx, dy, a) in &[(0, 0, 1.0f32), (1, 0, 0.35), (-1, 0, 0.35), (0, 1, 0.35), (0, -1, 0.35)] {
                let (qx, qy) = (px + dx, py + dy);
                if qx >= 0 && qy >= 0 && (qx as usize) < w && (qy as usize) < h {
                    let i = (qy as usize * w + qx as usize) * 4;
                    let w_k = pulse * a;
                    c.rgba[i] = (c.rgba[i] as f32 + tint[0] * w_k * 0.7).clamp(0.0, 255.0) as u8;
                    c.rgba[i + 1] = (c.rgba[i + 1] as f32 + tint[1] * w_k * 0.7).clamp(0.0, 255.0) as u8;
                    c.rgba[i + 2] = (c.rgba[i + 2] as f32 + tint[2] * w_k * 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_adds_warm_light_and_vignette() {
        let mut c = Canvas { width: 64, height: 64, rgba: vec![40; 64 * 64 * 4] };
        let lights = [LightPoint { x: 32.0, y: 32.0, radius: 24.0, intensity: 1.0, color: [1.0, 0.68, 0.32], seed: 1 }];
        let shadows = [ActorShadow { x: 20.0, y: 20.0 }];
        apply(&mut c, &lights, &shadows, Hd2dEnv { mode: Hd2dMode::Full, night: 0.8, clock: 22 * 60, dungeon: false, phase: 10, using_pal: false, dof: true });
        let center_r = c.rgba[(32 * 64 + 32) * 4];
        let corner_r = c.rgba[0];
        assert!(center_r > 80, "center should be warmly lit: {center_r}");
        assert!(corner_r < 40, "corner should be darkened by vignette: {corner_r}");
    }

    #[test]
    fn using_pal_softens_cool_and_golden_grading() {
        let base = vec![120u8; 32 * 32 * 4];
        let mut no_pal = Canvas { width: 32, height: 32, rgba: base.clone() };
        let mut with_pal = Canvas { width: 32, height: 32, rgba: base };
        // Dusk golden hour (18:30).
        apply(&mut no_pal, &[], &[], Hd2dEnv { mode: Hd2dMode::Soft, night: 0.0, clock: 18 * 60 + 30, dungeon: false, phase: 0, using_pal: false, dof: false });
        apply(&mut with_pal, &[], &[], Hd2dEnv { mode: Hd2dMode::Soft, night: 0.0, clock: 18 * 60 + 30, dungeon: false, phase: 0, using_pal: true, dof: false });
        let mid = (16 * 32 + 16) * 4;
        let diff_no_pal = no_pal.rgba[mid].abs_diff(no_pal.rgba[mid + 2]);
        let diff_with_pal = with_pal.rgba[mid].abs_diff(with_pal.rgba[mid + 2]);
        assert!(diff_with_pal < diff_no_pal, "using_pal should soften golden R-B shift: pal={diff_with_pal} no_pal={diff_no_pal}");

        let base_night = vec![120u8; 32 * 32 * 4];
        let mut night_no_pal = Canvas { width: 32, height: 32, rgba: base_night.clone() };
        let mut night_with_pal = Canvas { width: 32, height: 32, rgba: base_night };
        apply(&mut night_no_pal, &[], &[], Hd2dEnv { mode: Hd2dMode::Soft, night: 0.9, clock: 2 * 60, dungeon: false, phase: 0, using_pal: false, dof: false });
        apply(&mut night_with_pal, &[], &[], Hd2dEnv { mode: Hd2dMode::Soft, night: 0.9, clock: 2 * 60, dungeon: false, phase: 0, using_pal: true, dof: false });
        let cool_no_pal = night_no_pal.rgba[mid + 2].saturating_sub(night_no_pal.rgba[mid]);
        let cool_with_pal = night_with_pal.rgba[mid + 2].saturating_sub(night_with_pal.rgba[mid]);
        assert!(cool_with_pal < cool_no_pal, "using_pal should soften night B-R shift: pal={cool_with_pal} no_pal={cool_no_pal}");
    }

    #[test]
    fn occlusion_grid_softens_light_behind_wall() {
        let (w, h) = (96u32, 64u32);
        let env = Hd2dEnv { mode: Hd2dMode::Soft, night: 0.9, clock: 22 * 60, dungeon: false, phase: 0, using_pal: false, dof: false };
        let light = LightPoint { x: 28.0, y: 36.0, radius: 70.0, intensity: 1.0, color: [1.0, 0.72, 0.36], seed: 7 };

        let mut open = Canvas { width: w, height: h, rgba: vec![40; (w * h * 4) as usize] };
        let mut s_open = Hd2dScratch::default();
        s_open.lights.push(light);
        apply_scratch(&mut open, env, &mut s_open);

        let mut walled = Canvas { width: w, height: h, rgba: vec![40; (w * h * 4) as usize] };
        let mut s_wall = Hd2dScratch::default();
        s_wall.lights.push(light);
        s_wall.occ_w = (w as usize).div_ceil(8) + (OCC_PAD as usize) * 2;
        s_wall.occ_h = (h as usize).div_ceil(8) + (OCC_PAD as usize) * 2;
        s_wall.occ_grid.resize(s_wall.occ_w * s_wall.occ_h, 0);
        // Place a vertical wall at screen tile x=5 (pixels ~40..48), strictly between light (x=28) and probe (x=68).
        let wall_gx = 5 + OCC_PAD as usize;
        for gy in 0..s_wall.occ_h {
            s_wall.occ_grid[gy * s_wall.occ_w + wall_gx] = 1;
        }
        apply_scratch(&mut walled, env, &mut s_wall);

        let probe = (36 * w as usize + 68) * 4;
        assert!(walled.rgba[probe] < open.rgba[probe], "light behind wall should be attenuated: walled={} open={}", walled.rgba[probe], open.rgba[probe]);
        // Light source side remains bright.
        let near = (36 * w as usize + 28) * 4;
        assert_eq!(walled.rgba[near], open.rgba[near], "light center should not self-occlude");
    }

    #[test]
    fn tilt_shift_keeps_center_sharp_and_softens_edges() {
        // High-contrast vertical stripes make blurring easy to detect.
        let (w, h) = (32usize, 32usize);
        let mut rgba = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let v = if x % 2 == 0 { 160 } else { 40 };
                let i = (y * w + x) * 4;
                rgba[i..i + 3].copy_from_slice(&[v, v, v]);
            }
        }
        let mut c = Canvas { width: w as u32, height: h as u32, rgba: rgba.clone() };
        apply(&mut c, &[], &[], Hd2dEnv { mode: Hd2dMode::Full, night: 0.0, clock: 12 * 60, dungeon: false, phase: 0, using_pal: false, dof: true });
        let mid_contrast = c.rgba[(16 * w + 16) * 4].abs_diff(c.rgba[(16 * w + 17) * 4]);
        let top_contrast = c.rgba[16 * 4].abs_diff(c.rgba[17 * 4]);
        assert!(mid_contrast > top_contrast + 20, "center contrast {mid_contrast} should stay sharper than top edge {top_contrast}");

        let mut soft = Canvas { width: w as u32, height: h as u32, rgba: rgba.clone() };
        apply(&mut soft, &[], &[], Hd2dEnv { mode: Hd2dMode::Soft, night: 0.0, clock: 12 * 60, dungeon: false, phase: 0, using_pal: false, dof: true });
        let soft_top = soft.rgba[16 * 4].abs_diff(soft.rgba[17 * 4]);
        assert!(soft_top > top_contrast + 20, "soft mode should skip tilt-shift blur: soft={soft_top} full={top_contrast}");

        let mut no_dof = Canvas { width: w as u32, height: h as u32, rgba };
        apply(&mut no_dof, &[], &[], Hd2dEnv { mode: Hd2dMode::Full, night: 0.0, clock: 12 * 60, dungeon: false, phase: 0, using_pal: false, dof: false });
        let no_dof_top = no_dof.rgba[16 * 4].abs_diff(no_dof.rgba[17 * 4]);
        assert!(no_dof_top > top_contrast + 20, "full mode with dof=false should skip tilt-shift blur: no_dof={no_dof_top} full={top_contrast}");
    }

    #[test]
    fn shadow_and_golden_hour_follow_clock() {
        let (mx, _, _) = shadow_offset(7 * 60, false);
        let (nx, _, _) = shadow_offset(12 * 60 + 30, false);
        let (ax, _, _) = shadow_offset(18 * 60, false);
        assert!(mx < -1.0 && nx.abs() < 0.01 && ax > 1.0);
        assert!(golden_hour(18 * 60 + 30, false) > 0.9);
        assert_eq!(golden_hour(18 * 60 + 30, true), 0.0);
    }

    #[test]
    #[ignore = "生成 HD-2D 前後對照 PNG 截圖（寫入 artifact 目錄）"]
    fn render_preview_pngs() {
        use rexult_data::flex::Flex;
        use rexult_data::game::GameDir;
        use rexult_data::map::ALL_LAYERS;
        use rexult_data::palette::Palette;
        use rexult_data::render::{MapRenderer, View};
        let Ok(g) = GameDir::detect("/Library/Application Support/Exult/blackgate", None) else { return };
        let shapes = Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap();
        let infos = ShapeInfos::load(&g).unwrap();
        let pals = Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap();
        let pal = Palette::from_flex(&pals, 0).unwrap();
        let mut map = WorldMap::load(&g).unwrap();
        map.add_initial_state(&g, &infos).unwrap();
        map.place_npcs(Some(0));
        map.sync_npc_objects();
        let renderer = MapRenderer::new(&shapes, infos.clone(), pal);
        // Britain town square at night (22:00) with streetlamps/torches.
        let (vw, vh) = (56, 36);
        let origin = (1035 - vw / 2, 1140 - vh / 2);
        let view = View { tx: origin.0, ty: origin.1, w: vw, h: vh, lift_cutoff: 255, layers: ALL_LAYERS };
        let mut classic = renderer.render_with(&map, view, &[]);
        // Apply night tint identical to viewport.rs.
        let night = 0.72f32;
        let (kr, kg, kb) = (1.0 - 0.5 * night, 1.0 - 0.45 * night, 1.0 - 0.2 * night);
        for px in classic.rgba.as_chunks_mut::<4>().0 {
            px[0] = (px[0] as f32 * kr) as u8;
            px[1] = (px[1] as f32 * kg) as u8;
            px[2] = (px[2] as f32 * kb) as u8;
        }
        let mut hd = Canvas { width: classic.width, height: classic.height, rgba: classic.rgba.clone() };
        let mut scratch = Hd2dScratch::default();
        scratch.party_lights.push((1035, 1140, 0, 5, true));
        let env = Hd2dEnv { mode: Hd2dMode::Full, night, clock: 22 * 60, dungeon: false, phase: 20, using_pal: false, dof: true };
        // Warm up buffers to measure steady-state zero-alloc frame time.
        let mut warm = Canvas { width: classic.width, height: classic.height, rgba: classic.rgba.clone() };
        collect_lights_into(&map, &infos, GameKind::BlackGate, origin, (hd.width, hd.height), 255, &mut scratch);
        let col = rexult_data::walk::Collision::empty();
        collect_shadows_into(&map, &col, origin, (hd.width, hd.height), 255, (0, 0), &mut scratch.shadows);
        apply_scratch(&mut warm, env, &mut scratch);

        let t_collect = std::time::Instant::now();
        collect_lights_into(&map, &infos, GameKind::BlackGate, origin, (hd.width, hd.height), 255, &mut scratch);
        let col = rexult_data::walk::Collision::empty();
        collect_shadows_into(&map, &col, origin, (hd.width, hd.height), 255, (0, 0), &mut scratch.shadows);
        let collect_ms = t_collect.elapsed().as_secs_f64() * 1000.0;
        let t_apply = std::time::Instant::now();
        apply_scratch(&mut hd, env, &mut scratch);
        let apply_ms = t_apply.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "HD-2D ({}x{}, {} lights, {} shadows, {}x{} occ): collect={:.3} ms, apply={:.3} ms, total={:.3} ms",
            hd.width,
            hd.height,
            scratch.lights.len(),
            scratch.shadows.len(),
            scratch.occ_w,
            scratch.occ_h,
            collect_ms,
            apply_ms,
            collect_ms + apply_ms
        );

        let save = |name: &str, c: &Canvas| {
            let path = std::env::temp_dir().join(name);
            let scaled = rexult_ui::scale::upscale(&c.rgba, c.width, c.height, 2, rexult_ui::scale::Mode::Sharp);
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), c.width * 2, c.height * 2);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&scaled).unwrap();
        };
        save("hd2d_classic.png", &classic);
        save("hd2d_after.png", &hd);
    }
}
