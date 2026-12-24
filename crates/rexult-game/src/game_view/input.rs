//! 滑鼠移動、右鍵走路、方向鍵、游標疊加與 `avatar_tick`。

use super::*;

impl GameView {
    /// 滑鼠相對主角腳下熱點的位移（遊戲像素，y 向下）。熱點只由畫面大小決定，不受重畫落後影響。
    pub(super) fn mouse_offset(&self, pos: Point<Pixels>) -> (f32, f32) {
        let b = self.view_bounds();
        let tz = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or(0, |a| a.tz as i32);
        let cell = 8 * self.scale;
        let (w, h) = ((self.view_w / cell as f32) as i32, (self.view_h / cell as f32) as i32);
        let lift = screen_lift(tz);
        let ax = ((w / 2 + 1) * 8 - 1 - lift) as f32;
        let ay = ((h / 2 + 1) * 8 - 1 - lift) as f32;
        (f32::from(pos.x - b.origin.x) / self.scale as f32 - ax, f32::from(pos.y - b.origin.y) / self.scale as f32 - ay)
    }

    pub(super) fn speed_for(&self, pos: Point<Pixels>) -> u64 {
        let (dx, dy) = self.mouse_offset(pos);
        let view = (self.view_w / self.scale as f32, self.view_h / self.scale as f32);
        mouse::step_interval(dx, dy, view, self.combat)
    }

    /// 右鍵按下：立刻走第一步（Exult 在按下當下就 `start_actor`）。
    pub(super) fn right_down(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.talking || self.confirm_quit || self.choosing || self.led() {
            return;
        }
        self.right.down(pos);
        self.next_step = Instant::now();
        self.avatar_tick(cx);
    }

    /// 右鍵放開：單擊停下，雙擊尋路走過去。
    pub(super) fn right_up(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(release) = self.right.up(pos, Instant::now()) else { return };
        self.striding = false;
        self.path.clear();
        if let Release::Path(p) = release {
            let (wx, wy) = self.world_px(p);
            self.walk_to_pixel(wx, wy);
            self.path_ms = self.speed_for(p);
        }
        cx.notify();
    }

    /// 走到 `(tx, ty)`；走不到就試半徑 `r` 內由近到遠的其他格子。
    pub(super) fn walk_to_near(&mut self, tx: i32, ty: i32, r: i32) {
        let mut cands: Vec<(i32, i32)> = (-r..=r).flat_map(|dy| (-r..=r).map(move |dx| (dx, dy))).collect();
        // 同樣近的先試靠聖者這一側的（牆的另一邊多半走不到）。
        let (ax, ay) = self.avatar().map_or((tx, ty), |(x, y)| (x as i32, y as i32));
        cands.sort_by_key(|&(dx, dy)| (dx * dx + dy * dy, (tx + dx - ax).pow(2) + (ty + dy - ay).pow(2)));
        // 走不到的尋路每次要十幾毫秒，連試幾十格會卡住畫面。
        let mut misses = 0;
        for (dx, dy) in cands {
            let (x, y) = (tx + dx, ty + dy);
            // 站不上去的格子直接略過，不必白跑一次尋路。
            let standable = self.data.as_ref().is_ok_and(|l| l.col.lift_at(x, y, l.map.npcs.first().map_or(0, |a| a.tz as i32), 3).is_some());
            if !standable {
                continue;
            }
            if self.walk_to((rexult_data::map::wrap(x), rexult_data::map::wrap(y))) {
                self.status = format!("走向 ({x},{y})").into();
                return;
            }
            misses += 1;
            if misses >= MAX_MISSES {
                break;
            }
        }
        self.path.clear();
        self.status = "走不到那裡".into();
    }

    pub(super) fn walk_to_pixel(&mut self, wx: i32, wy: i32) {
        if self.walk_to_other_floor(wx, wy) {
            return;
        }
        let Ok(l) = &self.data else { return };
        let tz = l.map.npcs.first().map_or(0, |a| a.tz as i32);
        let (tx, ty) = ((wx + 4 * tz).div_euclid(8), (wy + 4 * tz).div_euclid(8));
        // 指到牆裡或岩壁裡時，走到最近能到的地方。
        self.walk_to_near(tx, ty, 3);
    }

    /// 按住右鍵時朝滑鼠走一步（Exult `start_actor_alt`）：量化成 8 個方向，被擋住試鄰向；
    /// 三個方向都不行時，若擋路的是隊友就請他讓開，否則停下。
    pub(super) fn walk_towards(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (dx, dy) = self.mouse_offset(pos);
        self.walk_dir(direction(dx, -dy), cx);
    }

    /// 方向鍵走一步：和滑鼠一樣，撞到轉角時往旁邊的方向繞（Exult `start_actor`）。
    pub(super) fn walk_key(&mut self, (dx, dy): (i32, i32), cx: &mut Context<Self>) {
        self.walk_dir(direction(dx as f32, -dy as f32), cx);
    }

    /// 朝 `dir` 走一步。
    pub(super) fn walk_dir(&mut self, dir: usize, cx: &mut Context<Self>) {
        // 0 北 1 東北 2 東 3 東南 4 南 5 西南 6 西 7 西北（與 Exult 的 `Get_direction_NoWrap` 相同）。
        const D: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let (ax, ay, tz) = (a.cur.0 as i32, a.cur.1 as i32, a.tz as i32);
        let others: Vec<(u16, u16, u8)> = l.map.npcs.iter().filter(|n| n.num != 0 && !n.unused && n.shape != 0).map(|n| n.display_pos()).collect();
        let closed = l.map.door_tiles_near(&l.infos, (a.cur.0, a.cur.1, a.tz), 2);
        let col = &l.col;
        let wall = |x: i32, y: i32| closed.contains(&(rexult_data::map::wrap(x), rexult_data::map::wrap(y))) || col.lift_at(x, y, tz, 3).is_none();
        let blk = |x: i32, y: i32| wall(x, y) || others.iter().any(|p| (p.0, p.1) == (rexult_data::map::wrap(x), rexult_data::map::wrap(y)) && (p.2 as i32 - tz).abs() <= 2);
        let blocked = |d: usize| {
            let (mx, my) = D[d];
            blk(ax + mx, ay + my) || (mx != 0 && my != 0 && (blk(ax + mx, ay) || blk(ax, ay + my)))
        };
        // 三個方向都不行就照原方向走：擋路的若是隊友，`step` 會請他讓開；否則停下。
        let straight_blocked = blocked(dir);
        let d = mouse::choose_dir(dir, blocked).unwrap_or(dir);
        // 走著走著撞上沒鎖的門就打開（Exult 按住右鍵時走的是一段路徑，途中會開門；
        // 站在門前才按則只會停住）。
        if straight_blocked && self.striding && self.open_door_ahead(D[dir].0, D[dir].1, cx) {
            return;
        }
        self.striding = self.step(D[d].0, D[d].1, false, cx);
        if self.striding {
            self.close_door_behind(cx);
        } else {
            if let Ok(l) = &mut self.data {
                if let Some(a) = l.map.npcs.first_mut() {
                    let r = &l.renderer;
                    a.stand(&|s, f| r.has_frame(s, f));
                }
                l.map.sync_npc_objects();
            }
            self.dirty = true;
            cx.notify();
        }
    }

    pub(super) fn cursor_moved(&mut self, pos: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.cursor_pos != pos {
            self.cursor_pos = pos;
            cx.notify();
        }
    }

    /// 遊戲畫面上用原版游標：走路方向與速度的箭頭，gump／對話框上是手型。
    /// 滑鼠在畫面外、視窗不在前景時還原系統游標。
    pub(super) fn cursor_overlay(&mut self, active: bool, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        let pos = self.cursor_pos.filter(|&p| active && self.data.is_ok() && self.view_bounds().contains(&p));
        let art = pos.and_then(|p| {
            let b = self.view_bounds();
            let (rx, ry) = (f32::from(p.x - b.origin.x), f32::from(p.y - b.origin.y));
            let over_gump = self.gump_rects.iter().any(|r| rx >= r.1 && rx < r.1 + r.3 && ry >= r.2 && ry < r.2 + r.4);
            if let Some(art) = self.flashing().and_then(|f| self.cursor_art.get(f, self.scale)) {
                return Some(art);
            }
            let frame = if self.talking && self.talk.read(cx).targeting() {
                mouse::CURSOR_SELECT
            } else if self.talking || self.confirm_quit || self.choosing || over_gump || self.drag.as_ref().is_some_and(|d| d.active) {
                mouse::CURSOR_HAND
            } else {
                let (dx, dy) = self.mouse_offset(p);
                mouse::cursor_frame(direction(dx, -dy), self.speed_for(p), self.combat)
            };
            self.cursor_art.get(frame, self.scale)
        });
        self.cursor_art.hide_system(art.is_some());
        let ((im, w, h, xl, ya), p) = (art?, pos?);
        // 絕對定位的原點就是遊戲影像的左上角（與 gump 相同）。`surface_bounds` 來自排在影像後面的
        // canvas，原點在影像下方，不能拿來定位。
        let origin = self.view_bounds().origin;
        Some(div().absolute().left(p.x - origin.x - px(xl)).top(p.y - origin.y - px(ya)).child(img(im).w(px(w)).h(px(h))).into_any_element())
    }

    /// 主角移動計時：沿路徑走、按住右鍵朝滑鼠走、停下後換回站姿。
    pub(super) fn avatar_tick(&mut self, cx: &mut Context<Self>) {
        if self.talking || self.confirm_quit || self.choosing || self.avatar_down() {
            self.right.clear();
            self.key_walk = None;
            return;
        }
        // 暫停中不走；路徑留著，關掉視窗後接著走。
        if self.paused() {
            return;
        }
        let now = Instant::now();
        if self.glide != (0.0, 0.0) {
            // 滑動中每個計時週期重畫，畫面才會一格格追上去。
            self.dirty = true;
            cx.notify();
        }
        if now < self.next_step {
            return;
        }
        self.next_step = now + Duration::from_millis(PATH_STEP_MS);
        if self.sail(now, cx) {
            return;
        }
        if self.rt.wizard_eye > 0 {
            if let Some(p) = self.right.hold() {
                // 往游標相對畫面中心的方向移。
                let (wx, wy) = self.world_px(p);
                let (vx, vy) = self.view_origin;
                let (cx_tile, cy_tile) = (vx + (self.view_w / (16 * self.scale) as f32) as i32, vy + (self.view_h / (16 * self.scale) as f32) as i32);
                let (dx, dy) = (wx / 8 - cx_tile, wy / 8 - cy_tile);
                self.move_eye(dx.signum() * i32::from(dx.abs() > 2), dy.signum() * i32::from(dy.abs() > 2), cx);
            }
            return;
        }
        // 劇情帶著走的時候，滑鼠與方向鍵都不能改他的路。
        if self.led() {
            self.right.clear();
            self.left_walk = None;
            self.key_walk = None;
        }
        let held = self.right.hold().or_else(|| self.left_walk.filter(|(_, t)| t.elapsed() >= LEFT_HOLD).map(|(p, _)| p));
        if let Some(p) = held {
            self.path.clear();
            self.next_step = now + Duration::from_millis(self.speed_for(p));
            self.walk_towards(p, cx);
            return;
        }
        if let Some((dx, dy)) = self.key_walk {
            self.next_step = now
                + Duration::from_millis(if self.combat {
                    KEY_COMBAT_STEP_MS
                } else if self.key_slow {
                    KEY_MEDIUM_STEP_MS
                } else {
                    KEY_STEP_MS
                });
            self.walk_key((dx, dy), cx);
            return;
        }
        if let Some(next) = self.path.pop() {
            let Some((ax, ay)) = self.avatar() else { return };
            let (dx, dy) = (rexult_data::map::delta(ax.into(), next.0.into()).signum(), rexult_data::map::delta(ay.into(), next.1.into()).signum());
            self.next_step = now + Duration::from_millis(self.path_ms);
            if self.step(dx, dy, false, cx) {
                self.blocked_tries = 0;
                self.close_door_behind(cx);
            } else if self.open_door_ahead(dx, dy, cx) {
                // 開了門之後門板換了位置，照原目的地重算路徑。
                let goal = self.path.first().copied().unwrap_or(next);
                let speed = self.path_ms;
                if !self.walk_to_level(goal, self.path_floor, 120_000) {
                    self.path.clear();
                }
                self.path_ms = speed;
                self.next_step = now + Duration::from_millis(300);
                return;
            } else if self.blocked_tries < 3 {
                // Exult 的 `Path_walking_actor_action`：被擋住先等一下再試，三次都不行才放棄。
                self.blocked_tries += 1;
                self.path.push(next);
                self.next_step = now + Duration::from_millis(300);
                return;
            } else {
                self.blocked_tries = 0;
                self.path.clear();
            }
        }
        if self.path.is_empty() {
            self.idle += 1;
            if self.idle == 2 {
                if let Ok(l) = &mut self.data {
                    if let Some(a) = l.map.npcs.first_mut() {
                        let r = &l.renderer;
                        if a.strike.is_empty() {
                            a.stand(&|s, f| r.has_frame(s, f));
                        }
                    }
                    for i in self.rt.strode.drain(..) {
                        let Some(n) = l.map.npcs.get_mut(i) else { continue };
                        n.led = false;
                        // 這期間開打、被劇情接手或改走路徑的，姿勢不動。
                        if !n.scripted && n.path.is_empty() && !self.party_busy.contains(&i) {
                            let r = &l.renderer;
                            n.stand(&|s, f| r.has_frame(s, f));
                        }
                    }
                    l.map.sync_npc_objects();
                }
                self.dirty = true;
                cx.notify();
            }
        }
    }
}
