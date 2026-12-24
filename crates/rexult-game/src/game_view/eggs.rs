//! 蛋觸發、NPC 靠近與開口（`proximity`、`hail`、`hatch_eggs`、`arrive_eggs`、`eggs_under`、`apply_egg_events`）。

use super::*;

impl GameView {
    /// NPC 的「靠近」usecode（事件 0）：多半是自言自語，有些會觸發劇情。一次一個，劇情進行中就略過。
    pub(super) fn proximity(&mut self, cx: &mut Context<Self>) {
        if self.talking
            || self.session.is_some()
            || self.confirm_quit
            || self.combat
            || self.right.hold().is_some()
            || self.drag.as_ref().is_some_and(|d| d.active)
            || !self.calls.is_empty()
            || self.scripts.iter().any(scripts::Running::imminent)
            || self.avatar_down()
        {
            return;
        }
        let watched = self.rt.camera.and_then(|(npc, ..)| npc);
        let Ok(l) = &self.data else { return };
        let Some(&i) = l.map.barkers.iter().find(|&&i| Some(i) == watched).or_else(|| l.map.barkers.first()) else { return };
        // 淡出中不插話；鏡頭正看著的人除外：觀看畫面要靠牠的函式淡入（水晶球的貓）。
        if self.fade.level() > 0.0 && Some(i) != watched {
            return;
        }
        let Some(n) = l.map.npcs.get(i).filter(|n| !n.unused && !n.knocked_out()) else { return };
        // 怪物沒有 NPC 函式，用生出來時的外形（Exult 在建立時就定下，變形不換）。
        let own = 0x400 + n.num as u16;
        let function = if i >= l.base_npcs {
            l.map.polymorphed.get(&i).copied().unwrap_or(n.shape)
        } else if n.num >= 256 && !self.talk.read(cx).has_usecode(own) {
            n.shape
        } else {
            own
        };
        let call = scripts::Call { function, at: (n.cur.0, n.cur.1, n.tz), shape: n.shape, frame: n.frame, event: 0, npc: Some(i) };
        self.run_call(call, cx);
    }

    /// 「走過來講話」行程的 NPC 到了：聖者有空就開始對話（Exult `Talk_schedule`）。
    pub(super) fn hail(&mut self, n: usize, cx: &mut Context<Self>) -> bool {
        let busy = self.talking
            || self.session.is_some()
            || self.confirm_quit
            || self.combat
            || self.right.hold().is_some()
            || self.drag.as_ref().is_some_and(|d| d.active)
            || self.fade.level() > 0.0
            || !self.calls.is_empty()
            || self.scripts.iter().any(scripts::Running::imminent)
            || self.avatar_down();
        if busy {
            return false;
        }
        let Ok(l) = &mut self.data else { return false };
        let Some((ax, ay)) = l.map.npcs.first().map(|a| a.cur) else { return false };
        let r = &l.renderer;
        let Some(npc) = l.map.npcs.get_mut(n) else { return false };
        // 開口前先轉向聖者。
        let (dx, dy) = (rexult_data::map::delta(npc.cur.0.into(), ax.into()), rexult_data::map::delta(npc.cur.1.into(), ay.into()));
        npc.facing = if dy.abs() >= dx.abs() {
            if dy < 0 {
                0
            } else {
                16
            }
        } else if dx > 0 {
            48
        } else {
            32
        };
        npc.stand(&|s, f| r.has_frame(s, f));
        let (num, arresting) = (npc.num, npc.action == Some(guards::ARREST));
        l.map.mark_talked(n);
        l.map.sync_npc_objects();
        self.path.clear();
        if arresting {
            self.arrest(n, cx);
        } else {
            self.talk_with(num, true, cx);
        }
        true
    }

    /// 聖者到了 `to`（從 `from` 來）：依 Exult 的啟動條件處理蛋。開新遊戲時 `from` 給界外座標，
    /// 讓原地的蛋立刻啟動（Exult `activate_eggs`）。
    pub(crate) fn hatch_eggs(&mut self, to: (i32, i32, i32), from: (i32, i32), cx: &mut Context<Self>) {
        let Ok(l) = &mut self.data else { return };
        // 踏上蛋的範圍：依 Exult 的啟動條件處理（目前實作傳送蛋）。
        let hour = (self.clock / 60) as i64;
        let rng = &mut self.rng;
        let events = l.map.check_eggs(to, from, hour, || {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % 100) as u8 + 1
        });
        self.apply_egg_events(events, cx);
    }

    /// 主角被傳送到 `to`（從 `from`）之後啟動那裡的蛋。
    pub(crate) fn arrive_eggs(&mut self, to: (i32, i32, i32), from: (i32, i32), cx: &mut Context<Self>) {
        let hour = (self.clock / 60) as i64;
        let rng = &mut self.rng;
        let Ok(l) = &mut self.data else { return };
        let events = l.map.check_eggs_arriving(to, from, hour, || {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % 100) as u8 + 1
        });
        self.apply_egg_events(events, cx);
    }

    /// 東西放到或拿離地面：啟動壓在下面的機關。
    pub(super) fn eggs_under(&mut self, (x, y, z): (u16, u16, u8), cx: &mut Context<Self>) {
        let hour = (self.clock / 60) as i64;
        let rng = &mut self.rng;
        let Ok(l) = &mut self.data else { return };
        let events = l.map.check_eggs_under((x as i32, y as i32, z as i32), hour, || {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % 100) as u8 + 1
        });
        if !events.is_empty() {
            self.apply_egg_events(events, cx);
        }
    }

    pub(crate) fn apply_egg_events(&mut self, events: Vec<rexult_data::state::EggEvent>, cx: &mut Context<Self>) {
        let Ok(l) = &mut self.data else { return };
        let mut voices = Vec::new();
        let mut missiles = Vec::new();
        for ev in events {
            match ev {
                rexult_data::state::EggEvent::Teleport(x, y, z) => {
                    if let Some(a) = l.map.npcs.first_mut() {
                        a.cur = (x, y);
                        a.tz = z;
                    }
                    self.path.clear();
                    self.status = format!("傳送到 ({x},{y})").into();
                }
                rexult_data::state::EggEvent::Usecode { fun, x, y, z, shape, frame } => self.pending_eggs.push((fun, (x, y, z), shape, frame)),
                rexult_data::state::EggEvent::Music(t) => self.music.play(t as i64, true),
                rexult_data::state::EggEvent::Sfx(n) => self.music.sfx(i64::from(n)),
                rexult_data::state::EggEvent::Missile(egg) => missiles.push(egg),
                rexult_data::state::EggEvent::Voice { track, x, y, z } => voices.push((track, (x, y, z))),
                rexult_data::state::EggEvent::Weather(w, len) => {
                    self.weather = (w, len.max(15) as u32);
                    self.dirty = true;
                }
                rexult_data::state::EggEvent::Monster { data: (d1, d2, d3), x, y, z } => {
                    // Exult：data3 > 0 時 shape = data3、frame = data2 低 8 位元；否則 shape = data2 低 10 位元、frame = data2 >> 10。
                    let (shape, frame) = if d3 > 0 { (d3, (d2 & 0xff) as u8) } else { (d2 & 0x3ff, (d2 >> 10) as u8) };
                    let (sched, align, most) = (d1 >> 8, (d1 & 3) as u8, (d1 & 0xff) >> 2);
                    // 寫幾隻就最多幾隻，實際出幾隻隨機（Exult `Monster_egg`）。
                    let cnt = if most > 1 {
                        self.rng ^= self.rng << 13;
                        self.rng ^= self.rng >> 7;
                        self.rng ^= self.rng << 17;
                        1 + (self.rng % u64::from(most)) as u16
                    } else {
                        most
                    };
                    let info = l.monsters.get(&shape).copied().unwrap_or_default();
                    // 只數還在的：死掉、清掉的怪物仍佔清單位置。
                    if shape == 0 || cnt == 0 || l.map.npcs.iter().skip(l.base_npcs).filter(|n| !n.unused).count() >= MAX_MONSTERS {
                        continue;
                    }
                    let mut placed = 0;
                    let mut hostile = false;
                    let first = l.map.npcs.len();
                    'ring: for r in 1..=5i32 {
                        for k in 0..(8 * r) {
                            let (dx, dy) = match k / (2 * r) {
                                0 => (-r + k % (2 * r), -r),
                                1 => (r, -r + k % (2 * r)),
                                2 => (r - k % (2 * r), r),
                                _ => (-r, r - k % (2 * r)),
                            };
                            let (px, py) = (x as i32 + dx, y as i32 + dy);
                            if l.map.npcs.iter().any(|n| !n.unused && n.cur == (rexult_data::map::wrap(px), rexult_data::map::wrap(py))) {
                                continue;
                            }
                            let Some(nz) = l.col.lift_at(px, py, z as i32, 3) else { continue };
                            let al = if sched == 0 && info.alignment != 1 {
                                2
                            } else if align != 0 {
                                align
                            } else {
                                info.alignment
                            };
                            hostile |= al >= 2;
                            monsters::spawn_with_gear(l, &mut self.rng, shape, frame, (rexult_data::map::wrap(px), rexult_data::map::wrap(py), nz.clamp(0, 255) as u8), al, &info);
                            placed += 1;
                            if placed >= cnt {
                                break 'ring;
                            }
                        }
                    }
                    // 照蛋上寫的行程活動（蛇島開場的劇本替身靠這個走到路徑標記）。敵人追打時戰鬥會接手。
                    if rexult_data::state::moves_about(sched as u8) {
                        let r = &l.renderer;
                        for n in l.map.npcs.iter_mut().skip(first) {
                            n.set_activity(sched as u8, &|s, f| r.has_frame(s, f));
                        }
                    }
                    // 只提醒敵人：劇情用蛋放的角色（蛇島的隱形替身、索克莎）不該冒出這句。
                    if hostile {
                        self.status = "有東西出現了！".into();
                    }
                }
            }
        }
        l.map.sync_npc_objects();
        self.dirty = true;
        for (fun, pos, shape, frame) in std::mem::take(&mut self.pending_eggs) {
            self.run_egg(fun, pos, shape, frame, cx);
        }
        for egg in missiles {
            self.arm_trap(egg);
        }
        for (track, pos) in voices {
            self.talk.update(cx, |t, _| t.cue_speech(track as usize));
            self.run_egg(SPEECH_TEXT, pos, 275, 0, cx);
        }
    }
}
