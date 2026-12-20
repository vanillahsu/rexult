//! 深度圖光影（原型）：不動任何圖資，用繪製時順便產生的「每像素離地高度」算投影陰影與環境遮蔽。
//!
//! 高度圖是畫面空間的高度場（見 [`crate::render::MapRenderer::height`]）：越高的像素越接近光源。
//! 陽光從左上方來，影子往右下延伸。物件的高度由 `ShapeInfos` 的三維佔地推出，是近似值：
//! 每個物件從腳底到頂端線性爬升，所以牆與樹的影子長度大致對，但不是精確的幾何。

use crate::font::Canvas;

#[derive(Debug, Clone, Copy)]
pub struct Light {
    /// 影子每單位高度往右下延伸的對角格數（越大太陽越低、影子越長）。
    pub shadow_per_height: f32,
    /// 影子最多往光源方向搜尋幾格。
    pub reach: i32,
    /// 影子的最深程度（0 = 沒影子，1 = 全黑）。
    pub shadow_strength: f32,
    /// 環境遮蔽的最深程度。
    pub occlusion_strength: f32,
    /// 日光方向的亮部補光（讓向光面略亮）。
    pub highlight: f32,
    /// 越高越亮：每單位高度提亮多少（牆頂亮、牆腳暗，立體感最直接的線索）。
    pub height_gain: f32,
    /// 坡面朝向光源的明暗對比（法線光照）。
    pub facing: f32,
}

impl Default for Light {
    fn default() -> Self {
        Self { shadow_per_height: 1.1, reach: 28, shadow_strength: 0.62, occlusion_strength: 0.7, highlight: 0.08, height_gain: 0.012, facing: 0.1 }
    }
}

impl Light {
    /// 一天裡 `minute`（0..1440）分鐘時的陽光：日出日落（約 6 點與 18 點）時太陽低、影子長又淡，
    /// 正午影子短又深；夜裡沒有日光影子，只剩環境遮蔽。`indoors` 時影子減半（只當作接地的陰影）。
    pub fn at(minute: u32, indoors: bool) -> Self {
        let hours = minute as f32 / 60.0;
        // 太陽高度 0..1：6 點升起、正午最高、18 點落下。
        let sun = (std::f32::consts::PI * (hours - 6.0) / 12.0).sin().max(0.0);
        let base = Self::default();
        let strength = base.shadow_strength * (0.35 + 0.65 * sun) * if sun > 0.0 { 1.0 } else { 0.0 };
        Self { shadow_per_height: 1.7 - 1.2 * sun, shadow_strength: if indoors { strength * 0.5 } else { strength }, ..base }
    }
}

/// 在 `canvas`（與 `height` 同大）上套光影。`height` 每像素一個位元組。
pub fn shade(canvas: &mut Canvas, height: &[u8], light: Light) {
    let (w, h) = (canvas.width as i32, canvas.height as i32);
    if w <= 0 || h <= 0 || height.len() < (w * h) as usize {
        return;
    }
    let at = |x: i32, y: i32| -> Option<i32> { (x >= 0 && y >= 0 && x < w && y < h).then(|| i32::from(height[(y * w + x) as usize])) };
    // 每往光源（左上）一格，高度要多出幾單位才擋得住；影子長度 = 高度 × shadow_per_height 格。
    let rise_per_step = 1.0 / light.shadow_per_height.max(0.05);
    let mut out = canvas.rgba.clone();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if canvas.rgba[i * 4 + 3] == 0 {
                continue;
            }
            let hp = i32::from(height[i]);
            // 投影陰影：往左上走，看有沒有東西高過這條光線。
            let mut shadow = 0.0f32;
            for k in 1..=light.reach {
                let Some(hq) = at(x - k, y - k) else { break };
                // 留 3 單位的容許：每列只升 1 的斜面（直立物件）不會自己擋自己。
                let over = hq as f32 - hp as f32 - rise_per_step * k as f32 - 3.0;
                if over > 0.0 {
                    // 越靠近擋住的東西越深；剛好擦過邊緣的地方淡出，避免鋸齒。
                    shadow = shadow.max((over / 3.0).min(1.0));
                    if shadow >= 1.0 {
                        break;
                    }
                }
            }
            // 環境遮蔽：周圍比自己高很多（牆角、物件腳邊）就變暗。
            let mut occ = 0.0f32;
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                for r in [2, 4, 7] {
                    if let Some(hq) = at(x + dx * r, y + dy * r) {
                        let d = hq - hp - 1;
                        if d > 0 {
                            occ += (d as f32 / 6.0).min(1.0) / 20.0;
                        }
                    }
                }
            }
            // 向光面（比左上鄰居高、比右下鄰居高）略提亮。
            let lit = match (at(x + 1, y + 1), at(x - 1, y - 1)) {
                (Some(a), Some(b)) if hp > a && hp >= b => light.highlight,
                _ => 0.0,
            };
            // 法線光照：往右下升高的坡面朝向左上的太陽（亮），往左上升高的背光（暗）。
            let slope = match (at(x + 1, y + 1), at(x - 1, y - 1), at(x + 1, y - 1), at(x - 1, y + 1)) {
                (Some(a), Some(b), Some(c), Some(d)) => ((a - b) + (c - d)).clamp(-6, 6) as f32 / 6.0,
                _ => 0.0,
            };
            let lit = lit + slope * light.facing + (hp as f32).min(40.0) * light.height_gain;
            let dark = (shadow * light.shadow_strength + occ.min(1.0) * light.occlusion_strength).min(0.85);
            for c in 0..3 {
                let v = f32::from(canvas.rgba[i * 4 + c]);
                // 影子帶一點冷色：藍色少減一點。
                let cool = if c == 2 { 0.75 } else { 1.0 };
                out[i * 4 + c] = (v * (1.0 - dark * cool + lit)).clamp(0.0, 255.0) as u8;
            }
        }
    }
    canvas.rgba = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: u32, h: u32) -> Canvas {
        Canvas { width: w, height: h, rgba: [200u8, 200, 200, 255].repeat((w * h) as usize) }
    }

    fn px(c: &Canvas, x: u32, y: u32) -> u8 {
        c.rgba[((y * c.width + x) * 4) as usize]
    }

    #[test]
    fn the_sun_makes_longer_fainter_shadows_at_the_edges_of_the_day() {
        let (dawn, noon, night) = (Light::at(6 * 60 + 30, false), Light::at(12 * 60, false), Light::at(0, false));
        assert!(dawn.shadow_per_height > noon.shadow_per_height, "早晨影子比正午長");
        assert!(dawn.shadow_strength < noon.shadow_strength, "早晨影子比正午淡");
        assert_eq!(night.shadow_strength, 0.0, "夜裡沒有日光影子");
        assert!(Light::at(12 * 60, true).shadow_strength < noon.shadow_strength, "室內減半");
    }

    #[test]
    fn a_wall_casts_its_shadow_down_and_right() {
        let (w, h) = (40u32, 40u32);
        let mut heights = vec![0u8; (w * h) as usize];
        // 一根高 16 的柱子在 (10..12, 10..12)。
        for y in 10..12 {
            for x in 10..12 {
                heights[(y * w + x) as usize] = 16;
            }
        }
        let mut c = flat(w, h);
        shade(&mut c, &heights, Light::default());
        // 影子長度約 16 × 0.5 = 8 格：右下方 5 格內變暗，左上方與很遠的地方不變。
        assert!(px(&c, 15, 15) < 200, "影子裡要變暗");
        assert_eq!(px(&c, 5, 5), 200, "光源那一側不變");
        assert_eq!(px(&c, 30, 30), 200, "影子之外不變");
    }

    #[test]
    fn flat_ground_stays_untouched() {
        let mut c = flat(16, 16);
        shade(&mut c, &vec![0u8; 256], Light::default());
        assert!(c.rgba.chunks(4).all(|p| p == [200, 200, 200, 255]));
    }

    #[test]
    fn a_sloped_surface_does_not_shadow_itself() {
        // 每列升高 1 的牆面（直立物件的斜坡）不該自己擋自己。
        let (w, h) = (20u32, 30u32);
        let mut heights = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 5..15 {
                heights[(y * w + x) as usize] = (29 - y) as u8;
            }
        }
        let mut c = flat(w, h);
        shade(&mut c, &heights, Light { occlusion_strength: 0.0, ..Light::default() });
        assert!((10..20).all(|y| px(&c, 10, y) >= 195), "斜坡中段不該有影子");
    }
}
