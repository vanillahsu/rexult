//! 畫面繪製與鏡頭動畫：`end_wizard_eye`、`animate`、`render_view`。

use super::*;

impl GameView {
    pub(super) fn end_wizard_eye(&mut self, cx: &mut Context<Self>) {
        (self.rt.wizard_eye, self.rt.camera) = (0, None);
        self.dirty = true;
        cx.notify();
    }

    pub(super) fn animate(&mut self, phase: u32, cx: &mut Context<Self>) {
        // 對話頭像的輪轉色（和世界的水、火同一個節奏）；舊影像交給 render.rs 呼叫 drop_image。
        if let Some(old) = self.talk.update(cx, |t, cx| t.cycle_face(phase / 2, cx)) {
            self.stale_images.push(old);
        }
        if self.paused() || self.choosing || self.ending.is_some() {
            return;
        }
        let Ok(l) = &mut self.data else { return };
        if l.renderer.live() {
            l.renderer.phase = phase;
            self.dirty = true;
            cx.notify();
        }
    }

    pub(super) fn render_view(&mut self) {
        let Some(avatar) = self.avatar() else { return };
        if self.rt.camera.is_some_and(|c| c.2 != avatar) {
            self.rt.camera = None;
        }
        let outlined = self.outlined_tiles();
        let Ok(l) = &self.data else { return };
        // 鏡頭被移開時看那邊。跟著某人時，屋頂與地城依那個人判斷（Exult 用 camera actor）。
        let watched = self.rt.camera.and_then(|(npc, ..)| npc).and_then(|n| l.map.npcs.get(n));
        let (ax, ay) = watched.map_or_else(|| self.rt.camera.map_or(avatar, |c| c.1), |n| n.cur);
        let above = watched.map_or(avatar, |n| n.cur);
        let az = watched.or_else(|| l.map.npcs.first()).map_or(0, |a| a.tz as i32);
        let (w, h) = ((self.view_w / (8 * self.scale) as f32) as i32, (self.view_h / (8 * self.scale) as f32) as i32);
        if w <= 0 || h <= 0 {
            return;
        }
        // 跟著人時，樓層每高兩層畫面往左上捲一格，人才留在中央；鏡頭指著固定位置時不調。
        let raised = if watched.is_some() || self.rt.camera.is_none() { az } else { 0 };
        let cam = follow_tile((ax, ay), raised);
        let (dcx, dcy) = (rexult_data::map::delta(self.last_cam.0, cam.0), rexult_data::map::delta(self.last_cam.1, cam.1));
        // 還沒追上的位移以固定速度（一格 8 像素花一步的時間）縮小，新的一步再加上去；
        // 這樣步伐不整齊或連按時也是平順地滑，不會每步重來。
        let dt = self.glide_at.elapsed().as_secs_f32() * 1000.0;
        self.glide_at = Instant::now();
        let reach = 8.0 / self.step_gap.max(1) as f32 * dt;
        let decay = |v: f32| v - v.signum() * v.abs().min(reach);
        self.glide = (decay(self.glide.0), decay(self.glide.1));
        // 畫面慢一點時兩三步才畫一次，一樣接著滑（Exult 也接受 3 格以內）。
        if self.rt.camera.is_none() && dcx.abs() <= 3 && dcy.abs() <= 3 {
            self.glide = ((self.glide.0 + dcx as f32 * 8.0).clamp(-32.0, 32.0), (self.glide.1 + dcy as f32 * 8.0).clamp(-32.0, 32.0));
        } else {
            self.glide = (0.0, 0.0);
        }
        self.last_cam = cam;
        // 平滑捲動：多畫幾圈 tile，再依位移裁掉；主角自己留在畫面中央。
        let slide = Some((self.glide.0.round() as i32, self.glide.1.round() as i32)).filter(|s| *s != (0, 0));
        let pad = slide.map_or(0, |s| (s.0.abs().max(s.1.abs()) + 7) / 8);
        let view = View {
            tx: cam.0 - w / 2 - pad,
            ty: cam.1 - h / 2 - pad,
            w: w + 2 * pad,
            h: h + 2 * pad,
            // 頭上有屋頂或樓板時，隱藏它與更高的東西（Exult 的 skip_above_actor），才看得到室內。
            lift_cutoff: l.col.ceiling(above.0 as i32, above.1 as i32, az).map_or(255, |c| c.clamp(1, 255) as u8),
            layers: rexult_data::map::ALL_LAYERS,
        };
        self.view_origin = (view.tx + pad, view.ty + pad);
        let indoors = view.lift_cutoff != 255;
        self.lift_cutoff = view.lift_cutoff;
        let me = l.map.npcs.first().map(|a| a.display_pos());
        l.renderer.slide.set(slide.zip(me).map(|(s, m)| (m.0, m.1, -s.0, -s.1)));
        l.renderer.outlined.replace(outlined);
        // 閃紅的那一格整個換調色盤，日夜和天氣的色調也蓋掉（Exult）。
        let red = l.red.as_ref().filter(|_| self.hurt.screen()).cloned();
        let flashing = red.is_some();
        let time_pal = if self.exult_palette && !flashing { self.time_palette(l, avatar, view.lift_cutoff) } else { None };
        let using_pal = time_pal.is_some();
        if flashing {
            self.hurt.drawn();
        }
        l.renderer.instead.replace(red.or(time_pal));
        let mut c = l.renderer.render_with(&l.map, view, &self.overlays());
        l.renderer.slide.set(None);
        l.renderer.instead.replace(None);
        l.renderer.outlined.borrow_mut().clear();
        if let Some((sx, sy)) = slide {
            // 視窗起點在 (8 * pad - sx, 8 * pad - sy)：場景往右移 sx 像素。
            let (cw, ch) = ((w * 8) as usize, (h * 8) as usize);
            let (x0, y0) = ((8 * pad - sx) as usize, (8 * pad - sy) as usize);
            let stride = c.width as usize * 4;
            let row_bytes = cw * 4;
            self.slide_buf.clear();
            self.slide_buf.reserve(cw * ch * 4);
            for row in 0..ch {
                let at = (y0 + row) * stride + x0 * 4;
                self.slide_buf.extend_from_slice(&c.rgba[at..at + row_bytes]);
            }
            std::mem::swap(&mut c.rgba, &mut self.slide_buf);
            c.width = cw as u32;
            c.height = ch as u32;
        }
        // 地城裡不分日夜都是暗的（Exult 用和夜晚同一個調色盤）。
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let dungeon = indoors && l.map.in_dungeon(kind, &l.infos, (above.0, above.1, az.clamp(0, 255) as u8));
        // 日夜色調（Exult 用調色盤變化；這裡直接調亮度與偏藍）。和 Exult 一樣只看時間與地城，
        // 屋子裡到晚上也是暗的，要靠燈。
        let night = if self.cheats.infravision { 0.0 } else { night_level(self.clock as i32, dungeon) };
        // 光明法術、或身邊有火把與燈時夜色淡很多。
        let night = if self.light > 0 || self.ambient {
            night * 0.2
        } else if night > 0.0 {
            night * rexult_data::light::darkness(self.light_around(l, avatar, view.lift_cutoff, dungeon))
        } else {
            night
        };
        let apply_night = night > 0.0 && !flashing && !using_pal;
        let apply_storm = self.weather.0 == 3 && !flashing;
        let apply_cloud = !flashing && !using_pal && !dungeon && (5 * 60..20 * 60).contains(&self.clock) && matches!(self.weather.0, 4..=6);
        let apply_weather = self.weather.0 != 0 && (!indoors || self.weather.0 == 3);
        let apply_gamma = (self.gamma - 1.0).abs() > 0.01;
        if apply_gamma && (self.gamma - self.gamma_lut.0).abs() > 1e-4 {
            let inv = 1.0 / self.gamma;
            self.gamma_lut = (self.gamma, std::array::from_fn(|v| ((v as f32 / 255.0).powf(inv) * 255.0).round().clamp(0.0, 255.0) as u8));
        }
        let fuse_gamma = apply_gamma && !apply_weather && self.rt.lightning == 0 && self.rt.quake == 0;
        if apply_night || apply_storm || apply_cloud || fuse_gamma {
            let night_k = [1.0 - 0.5 * night, 1.0 - 0.45 * night, 1.0 - 0.2 * night];
            let (cloud_k, fog) = match self.weather.0 {
                4 => (0.9, 0.35),
                5 => (0.9, 0.0),
                _ => (0.75, 0.0),
            };
            let lut: [[u8; 256]; 3] = std::array::from_fn(|ch| {
                std::array::from_fn(|v| {
                    let mut x = v as u8;
                    if apply_night {
                        x = (x as f32 * night_k[ch]) as u8;
                    }
                    if apply_storm {
                        // 魔法風暴：偏紫的閃爍（室內也看得到）。
                        x = match ch {
                            0 => x.saturating_add(25),
                            2 => x.saturating_add(40),
                            _ => x,
                        };
                    }
                    if apply_cloud {
                        // 陰天／多雲：整體變暗；霧：往灰白混合。Exult 只在清晨和白天換這兩種調色盤，室內外都一樣。
                        x = ((x as f32 * cloud_k) * (1.0 - fog) + 190.0 * fog) as u8;
                    }
                    if fuse_gamma {
                        x = self.gamma_lut.1[x as usize];
                    }
                    x
                })
            });
            for px in c.rgba.as_chunks_mut::<4>().0 {
                px[0] = lut[0][px[0] as usize];
                px[1] = lut[1][px[1] as usize];
                px[2] = lut[2][px[2] as usize];
            }
        }
        // 天氣：雨（斜線）或雪（白點）；室內只看得到魔法閃光。
        let hd2d_mode = if flashing { None } else { hd2d::Hd2dMode::from_pref(self.hd2d) };
        if apply_weather {
            let phase = l.renderer.phase;
            let (cw, ch) = (c.width as i64, c.height as i64);
            if hd2d_mode.is_some() {
                let is_rain = self.weather.0 == 2;
                let seed = (self.clock as u64).wrapping_mul(2654435761);
                let step = if is_rain { 120u64 } else { 150u64 };
                let count = (c.width as u64 * c.height as u64) / step;
                let blend = |rgba: &mut [u8], x: i64, y: i64, rgb: [f32; 3], a: f32| {
                    if x >= 0 && y >= 0 && x < cw && y < ch {
                        let i = ((y * cw + x) * 4) as usize;
                        let inv = 1.0 - a;
                        rgba[i] = (rgba[i] as f32 * inv + rgb[0] * a).clamp(0.0, 255.0) as u8;
                        rgba[i + 1] = (rgba[i + 1] as f32 * inv + rgb[1] * a).clamp(0.0, 255.0) as u8;
                        rgba[i + 2] = (rgba[i + 2] as f32 * inv + rgb[2] * a).clamp(0.0, 255.0) as u8;
                    }
                };
                for k in 0..count {
                    let r = seed.wrapping_add(k.wrapping_mul(0x9E3779B97F4A7C15)).wrapping_mul(0xBF58476D1CE4E5B9);
                    let bx = ((r >> 8) % cw as u64) as i64;
                    let by = ((r >> 32) % ch as u64) as i64;
                    if is_rain {
                        let x = (bx + (phase as i64 * 2)).rem_euclid(cw);
                        let y = (by + (phase as i64 * 5)).rem_euclid(ch);
                        let col = [175.0f32, 198.0, 238.0];
                        for &(dx, dy, a) in &[(0, 0, 0.12f32), (1, 1, 0.22), (1, 2, 0.30), (2, 3, 0.36), (2, 4, 0.24), (3, 5, 0.12)] {
                            blend(&mut c.rgba, x + dx, y + dy, col, a);
                        }
                    } else {
                        let drift = ((phase as f32 * 0.25 + k as f32 * 1.3).sin() * 2.5).round() as i64;
                        let x = (bx + drift).rem_euclid(cw);
                        let y = (by + phase as i64).rem_euclid(ch);
                        let col = [238.0f32, 242.0, 252.0];
                        let large = r & 3 == 0;
                        let core_a = if large { 0.52 } else { 0.38 };
                        blend(&mut c.rgba, x, y, col, core_a);
                        if large {
                            for &(dx, dy) in &[(1, 0), (-1, 0), (0, 1), (0, -1)] {
                                blend(&mut c.rgba, x + dx, y + dy, col, 0.16);
                            }
                        }
                    }
                }
            } else {
                let seed = (self.clock as u64).wrapping_mul(2654435761);
                let (w, h) = (c.width as u64, c.height as u64);
                for k in 0..(w * h / 90) {
                    let r = seed.wrapping_add(k.wrapping_mul(0x9E3779B97F4A7C15)).wrapping_mul(0xBF58476D1CE4E5B9);
                    let (x, y) = ((r >> 8) % w, (r >> 32) % h);
                    let pts: &[(i64, i64)] = if self.weather.0 == 2 { &[(0, 0), (1, 1), (2, 2)] } else { &[(0, 0)] };
                    for &(dx, dy) in pts {
                        let (qx, qy) = (x as i64 + dx, y as i64 + dy);
                        if qx < cw && qy < ch {
                            let i = ((qy as u64 * w + qx as u64) * 4) as usize;
                            let v = if self.weather.0 == 2 { [150, 170, 220] } else { [240, 240, 250] };
                            c.rgba[i..i + 3].copy_from_slice(&v);
                        }
                    }
                }
            }
        }
        effects::flash_and_shake(&mut c, self.rt.lightning, self.rt.quake, &mut self.rng);
        if apply_gamma && !fuse_gamma {
            let table = &self.gamma_lut.1;
            for px in c.rgba.as_chunks_mut::<4>().0 {
                px[0] = table[px[0] as usize];
                px[1] = table[px[1] as usize];
                px[2] = table[px[2] as usize];
            }
        }
        if let Some(mode) = hd2d_mode {
            let scratch = &mut self.hd2d_scratch;
            scratch.party_lights.clear();
            for w in self.worn.iter().filter(|w| w.0 != rexult_data::monsters::slot::BELT) {
                if let Some(i) = self.inventory.iter().find(|i| i.shape == w.1) {
                    let b = rexult_data::light::brightness(kind, i.shape, i.frame);
                    if b > 0 {
                        scratch.party_lights.push((avatar.0, avatar.1, az.clamp(0, 255) as u8, b, true));
                    }
                }
            }
            for n in l.map.npcs.iter().skip(1).filter(|n| n.follow && !n.unused) {
                scratch.worn_slots.clear();
                for it in &n.items {
                    let sl = l.ready.get(&it.shape).copied().unwrap_or(rexult_data::monsters::slot::NONE);
                    if sl != rexult_data::monsters::slot::NONE && !it.stowed && !scratch.worn_slots.iter().any(|&u| rexult_data::monsters::slot::clashes(sl, u)) {
                        scratch.worn_slots.push(sl);
                        if sl != rexult_data::monsters::slot::BELT {
                            let b = rexult_data::light::brightness(kind, it.shape, it.frame);
                            if b > 0 {
                                scratch.party_lights.push((n.cur.0, n.cur.1, n.tz, b, false));
                            }
                        }
                    }
                }
            }
            scratch.slide = slide.unwrap_or((0, 0));
            hd2d::collect_lights_into(&l.map, &l.infos, kind, self.view_origin, (c.width, c.height), view.lift_cutoff, scratch);
            hd2d::collect_shadows_into(&l.map, &l.col, self.view_origin, (c.width, c.height), view.lift_cutoff, scratch.slide, &mut scratch.shadows);
            hd2d::apply_scratch(&mut c, hd2d::Hd2dEnv { mode, night, clock: self.clock as i32, dungeon, phase: l.renderer.phase, using_pal, dof: self.hd2d_dof }, scratch);
        }
        if std::mem::take(&mut self.screenshot) {
            self.status = save_screenshot(&c, "exult").into();
        }
        // CPU 放大倍率限制在 4 倍以內（1280×800）：再大交給 GPU img().w().h() 縮放，避免全螢幕卡頓或爆圖集。
        self.stale = std::mem::replace(&mut self.image, rexult_ui::make_image_opaque_with(&c.rgba, c.width, c.height, self.scale.min(4), &mut self.scale_buf));
        self.dirty = false;
    }
}

/// 把世界畫面存成 `exultNNN.png`（Exult 的 `make_screenshot`，放在 rexult 資料夾）；回傳要顯示的訊息。
pub(super) fn save_screenshot(c: &rexult_data::font::Canvas, prefix: &str) -> String {
    let dir = crate::paths::data_dir();
    let Some(path) = (0..1000).map(|i| dir.join(format!("{prefix}{i:03}.png"))).find(|p| !p.exists()) else { return "截圖失敗：檔名用完了".into() };
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        std::fs::create_dir_all(&dir)?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path)?), c.width, c.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&c.rgba)?;
        Ok(())
    };
    match write() {
        Ok(()) => format!("截圖：{}", path.display()),
        Err(e) => format!("截圖失敗：{e}"),
    }
}
