//! usecode 的 script 在遊戲世界裡分步播放（Exult 的 `Usecode_script` 排在 time queue 上）。
//! 對話或物件動作進行中整個暫停。

use super::{GameView, LabelAt, Loaded};
use gpui_kit::Context;
use rexult_data::map::{FixedObject, ObjKind};
use rexult_data::script::{Cell, Script, ScriptWorld};
use rexult_data::vm::{Event, ScriptTarget, WorldObj};

/// 同時最多幾個 script（避免重複觸發的無限迴圈越積越多）。
const MAX_SCRIPTS: usize = 64;

/// script 作用的對象。快照索引在快照結束後就沒意義，所以用世界裡的鍵。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Npc(usize),
    /// 世界物件：`(x, y, z, shape)`，移動或換 shape 時跟著更新。
    Obj { x: u16, y: u16, z: u8, shape: u16 },
    /// 沒有世界物件可改的（蛋）：只有呼叫函式之類的指令有作用。
    Virtual { x: u16, y: u16, z: u8, shape: u16, frame: u8 },
}

impl Running {
    /// 是否正在操控聖者。
    pub(super) fn on_avatar(&self) -> bool {
        matches!(self.target, Target::Npc(0))
    }
}

pub(crate) struct Running {
    pub target: Target,
    pub script: Script,
    wait: u64,
}

/// 等沒有其他事在執行時再呼叫的 usecode 函式。
pub(crate) struct Call {
    pub function: u16,
    pub at: (u16, u16, u8),
    pub shape: u16,
    pub frame: u8,
    pub event: i64,
    pub npc: Option<usize>,
}

#[derive(Default)]
struct Effects {
    labels: Vec<(LabelAt, String)>,
    calls: Vec<Call>,
    music: Option<(i64, bool)>,
    weather: Option<i64>,
    /// 影像要重畫。
    changed: bool,
    /// 門變了：只要重算關著的門。
    doors: bool,
    /// 會擋路的一般物件變了：要重建整張碰撞表（很慢，約 0.4 秒）。
    collision: bool,
}

fn chunk_of(x: u16, y: u16) -> usize {
    (y as usize / 16) * 192 + x as usize / 16
}

struct World<'a> {
    l: &'a mut Loaded,
    target: &'a mut Target,
    fx: &'a mut Effects,
    weather_now: i64,
}

impl World<'_> {
    fn object(&self) -> Option<(usize, usize)> {
        let Target::Obj { x, y, z, shape } = *self.target else { return None };
        let ci = chunk_of(x, y);
        self.l.map.objects[ci].iter().position(|o| o.kind != ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == (x, y, z, shape)).map(|i| (ci, i))
    }

    fn get(&self) -> Option<FixedObject> {
        self.object().map(|(ci, i)| self.l.map.objects[ci][i])
    }

    /// 改世界物件；鍵（位置、shape）跟著更新。
    fn change(&mut self, f: impl FnOnce(&mut FixedObject)) {
        let Some((ci, i)) = self.object() else { return };
        let old = self.l.map.objects[ci][i];
        let mut new = old;
        f(&mut new);
        if new == old {
            return;
        }
        let (a, b) = (self.l.infos.get(old.shape), self.l.infos.get(new.shape));
        self.fx.doors |= a.door || b.door;
        // 換影格不影響碰撞表（和 `finish_object` 相同）。
        self.fx.collision |= ((a.solid && !a.door) || (b.solid && !b.door)) && (old.shape, old.tz) != (new.shape, new.tz);
        self.fx.changed = true;
        self.l.map.objects[ci][i] = new;
        self.l.map.rekey_contents(&[((old.tx, old.ty, old.tz, old.shape), (new.tx, new.ty, new.tz, new.shape))]);
        *self.target = Target::Obj { x: new.tx, y: new.ty, z: new.tz, shape: new.shape };
    }

    fn npc(&mut self) -> Option<&mut rexult_data::state::Npc> {
        let Target::Npc(n) = *self.target else { return None };
        self.l.map.npcs.get_mut(n)
    }

    fn position(&self) -> Option<(u16, u16, u8, u16, u8)> {
        match *self.target {
            Target::Npc(n) => self.l.map.npcs.get(n).map(|n| (n.cur.0, n.cur.1, n.tz, n.shape, n.frame)),
            Target::Obj { .. } => self.get().map(|o| (o.tx, o.ty, o.tz, o.shape, o.frame)),
            Target::Virtual { x, y, z, shape, frame } => Some((x, y, z, shape, frame)),
        }
    }
}

/// 面向 `dir`（0~7，0 = 北）時 NPC 影格組的起點。
fn facing_of(dir: u8) -> u8 {
    [0, 0, 48, 48, 16, 16, 32, 32][(dir & 7) as usize]
}

impl ScriptWorld for World<'_> {
    fn frame(&self) -> u8 {
        self.position().map_or(0, |p| p.4)
    }

    fn num_frames(&self) -> u8 {
        let shape = self.position().map_or(0, |p| p.3);
        (0..32).rev().find(|&f| self.l.renderer.has_frame(shape, f)).map_or(0, |f| f + 1)
    }

    fn set_frame(&mut self, frame: u8) {
        let Some(shape) = self.position().map(|p| p.3) else { return };
        if !self.l.renderer.has_frame(shape, frame) {
            return;
        }
        if let Some(n) = self.npc() {
            if n.frame != frame {
                n.frame = frame;
                n.draw = None;
                self.fx.changed = true;
            }
        } else {
            self.change(|o| o.frame = frame);
        }
    }

    fn lift(&mut self, delta: i32) {
        let up = |z: u8| (z as i32 + delta).clamp(0, 10) as u8;
        if let Some(n) = self.npc() {
            n.tz = up(n.tz);
            self.fx.changed = true;
        } else {
            self.change(|o| o.tz = up(o.tz));
        }
    }

    /// 只有 NPC 會走（Exult 對一般物件的 step 也沒有作用）。
    fn walk(&mut self, dir: Option<u8>, dz: i64) {
        const DIRS: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];
        let Target::Npc(num) = *self.target else { return };
        let Some(n) = self.l.map.npcs.get_mut(num) else { return };
        if let Some(d) = dir {
            let (dx, dy) = DIRS[(d & 7) as usize];
            n.cur = ((n.cur.0 as i32 + dx).clamp(0, 3071) as u16, (n.cur.1 as i32 + dy).clamp(0, 3071) as u16);
            n.facing = facing_of(d);
        }
        n.tz = (n.tz as i64 + dz).clamp(0, 15) as u8;
        n.phase = n.phase.wrapping_add(1) % 4;
        // 站、右腳、站、左腳。
        let f = n.facing + [0, 1, 0, 2][n.phase as usize];
        if self.l.renderer.has_frame(n.shape, f) {
            n.frame = f;
        }
        n.draw = None;
        n.path.clear();
        n.path_goal = None;
        self.fx.changed = true;
    }

    fn face(&mut self, dir: u8) {
        let facing = facing_of(dir);
        let Some(n) = self.npc() else { return };
        n.facing = facing;
        let f = facing | (n.frame & 15);
        self.set_frame(f);
    }

    fn say(&mut self, text: &str) {
        let text = text.trim_start_matches(['@', ' ']).trim_end_matches(['@', ' ']).replace('@', "\"");
        match *self.target {
            Target::Npc(n) => self.fx.labels.push((LabelAt::Npc(n), text)),
            _ => {
                if let Some((x, y, z, ..)) = self.position() {
                    let lift = 4 * z as i32;
                    self.fx.labels.push((LabelAt::World(x as i32 * 8 - lift, y as i32 * 8 - lift - 8), text));
                }
            }
        }
    }

    fn remove(&mut self) {
        let Some((ci, i)) = self.object() else { return };
        let o = self.l.map.objects[ci].remove(i);
        let info = self.l.infos.get(o.shape);
        self.fx.doors |= info.door;
        self.fx.collision |= info.solid && !info.door;
        self.fx.changed = true;
    }

    fn call(&mut self, function: u16, event: Option<i64>) {
        let Some((x, y, z, shape, frame)) = self.position() else { return };
        let npc = match *self.target {
            Target::Npc(n) => Some(n),
            _ => None,
        };
        // Exult：蛋上的呼叫是 `egg_proximity` = 3，其他是 `internal_exec` = 2。
        let default = if matches!(self.target, Target::Virtual { .. }) { 3 } else { 2 };
        self.fx.calls.push(Call { function, at: (x, y, z), shape, frame, event: event.unwrap_or(default), npc });
    }

    fn near(&self, dist: i64) -> bool {
        let (Some(p), Some(a)) = (self.position(), self.l.map.npcs.first()) else { return false };
        (p.0 as i64 - a.cur.0 as i64).abs().max((p.1 as i64 - a.cur.1 as i64).abs()) <= dist
    }

    fn music(&mut self, track: i64, repeat: bool) {
        self.fx.music = Some((track, repeat));
    }

    fn weather(&mut self, kind: i64) {
        // 與 Exult 相同：0xff 一律停；其他只在已經有天氣時才換。
        if kind == 0xff || self.weather_now != 0 {
            self.fx.weather = Some(if kind == 0xff { 0 } else { kind });
        }
    }
}

impl GameView {
    /// usecode 執行完後，把排定的 script 收進來。`objs` 是這次快照的最後狀態（沒有快照就是空的）。
    pub(crate) fn queue_scripts(&mut self, events: Vec<Event>, objs: &[WorldObj], sess: &[(usize, usize, ObjKind)]) {
        for e in events {
            let (target, start) = match e {
                Event::Kill { npc } => {
                    self.deaths.push(npc);
                    continue;
                }
                Event::MoveParty { to } => {
                    self.moves.push((None, to));
                    continue;
                }
                Event::MoveNpc { npc, to } => {
                    self.moves.push((Some(npc), to));
                    continue;
                }
                Event::Schedule { npc, kind } => {
                    if npc == 0 {
                        // 把聖者換成戰鬥以外的行程就脫離戰鬥（Exult 同樣如此）。
                        if kind != 0 {
                            self.combat = false;
                        }
                        if kind != 14 {
                            self.get_up();
                        }
                    } else if let Ok(l) = &mut self.data {
                        let r = &l.renderer;
                        if let Some(n) = l.map.npcs.get_mut(npc) {
                            n.set_activity(kind, &|s, f| r.has_frame(s, f));
                            l.map.sync_npc_objects();
                            self.dirty = true;
                        }
                    }
                    continue;
                }
                Event::Alignment { npc, value } => {
                    if let Ok(l) = &mut self.data {
                        if let Some(n) = l.map.npcs.get_mut(npc) {
                            n.alignment = value;
                        }
                    }
                    continue;
                }
                Event::Nap { shape, frame, pos } => {
                    self.lie_down(shape, frame, pos);
                    continue;
                }
                Event::AdvanceTime { minutes } => {
                    self.slept.push(minutes);
                    continue;
                }
                Event::Restart => {
                    self.restart = true;
                    continue;
                }
                Event::Resurrect { npc, body } => {
                    self.revivals.push((npc, body));
                    continue;
                }
                Event::Summon { shape, caster } => {
                    self.summon(shape, caster);
                    continue;
                }
                Event::Script { target, ops, delay } => (target, Some((ops, delay))),
                Event::HaltScripts(t) => (t, None),
                _ => continue,
            };
            let target = match target {
                ScriptTarget::Npc(n) => Target::Npc(n),
                ScriptTarget::Obj(k) => {
                    let Some(o) = objs.get(k).filter(|o| !o.removed && (!o.created || o.placed)) else { continue };
                    let (x, y, z) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16, o.pos.2.clamp(0, 255) as u8);
                    if sess.get(k).is_some_and(|s| s.2 == ObjKind::Npc) {
                        Target::Virtual { x, y, z, shape: o.shape, frame: o.frame }
                    } else {
                        Target::Obj { x, y, z, shape: o.shape }
                    }
                }
            };
            match start {
                Some((ops, delay)) => self.start_script(target, ops, delay),
                None => self.halt_scripts(target),
            }
        }
        self.mark_scripted();
    }

    fn start_script(&mut self, target: Target, ops: Vec<Cell>, delay: u64) {
        let script = Script::new(ops);
        // 沒有 `dont_halt` 的新 script 會取代同一對象上原有的。
        if !script.no_halt {
            self.halt_scripts(target);
        }
        if self.scripts.len() < MAX_SCRIPTS {
            self.scripts.push(Running { target, script, wait: delay });
        }
    }

    fn halt_scripts(&mut self, target: Target) {
        self.scripts.retain(|r| r.target != target || r.script.no_halt);
    }

    pub(super) fn mark_scripted(&mut self) {
        let Ok(l) = &mut self.data else { return };
        for (i, n) in l.map.npcs.iter_mut().enumerate() {
            n.scripted = self.scripts.iter().any(|r| r.target == Target::Npc(i));
        }
    }

    /// 每個影格時間（約 200ms）呼叫一次。
    pub(crate) fn script_tick(&mut self, cx: &mut Context<Self>) {
        if self.talking || self.choosing || self.session.is_some() {
            return;
        }
        if !self.calls.is_empty() {
            let c = self.calls.remove(0);
            self.run_call(c, cx);
            return;
        }
        if self.scripts.is_empty() {
            return;
        }
        self.advance_scripts(false, cx);
    }

    /// 存檔前：把還沒播完的跑完（無限迴圈的就丟掉），script 本身不存。
    pub(crate) fn finish_all_scripts(&mut self, cx: &mut Context<Self>) {
        self.scripts.retain(|r| !r.script.endless());
        self.advance_scripts(true, cx);
        self.scripts.clear();
        self.calls.clear();
        self.mark_scripted();
    }

    fn advance_scripts(&mut self, finish: bool, cx: &mut Context<Self>) {
        let mut fx = Effects::default();
        let weather_now = self.weather.0 as i64;
        let Ok(l) = &mut self.data else { return };
        for r in &mut self.scripts {
            if !finish {
                r.wait = r.wait.saturating_sub(1);
                if r.wait > 0 {
                    continue;
                }
            }
            let Running { target, script, wait } = r;
            let mut w = World { l, target, fx: &mut fx, weather_now };
            if finish {
                script.finish(&mut w);
            } else {
                *wait = script.step(&mut w, false);
            }
        }
        self.scripts.retain(|r| !r.script.done());
        if fx.doors || fx.collision {
            self.closed_doors = l.map.closed_door_tiles(&l.infos);
        }
        if fx.collision {
            l.col = std::sync::Arc::new(rexult_data::walk::Collision::build(&l.map, &l.infos));
        }
        if fx.changed {
            l.map.sync_npc_objects();
            self.dirty = true;
        }
        if let Some((t, rep)) = fx.music {
            self.music.play(t, rep);
        }
        if let Some(w) = fx.weather {
            self.weather = (w.clamp(0, 6) as u8, 15);
            self.dirty = true;
        }
        for (at, text) in fx.labels {
            self.add_label(at, text);
        }
        self.calls.append(&mut fx.calls);
        self.mark_scripted();
        cx.notify();
    }
}
