//! 腳本執行時對世界狀態的讀寫橋接：`Effects`、`World` 與 `ScriptWorld` 實作。

use super::*;

#[derive(Default)]
pub(super) struct Effects {
    pub(super) labels: Vec<(LabelAt, String)>,
    pub(super) calls: Vec<Call>,
    pub(super) music: Option<(i64, bool)>,
    pub(super) sfx: Option<i64>,
    pub(super) speech: Option<i64>,
    pub(super) weather: Option<i64>,
    /// script 要出手的 NPC。
    pub(super) attacks: Vec<usize>,
    /// 被 script 拿掉的 NPC 與蛋。
    pub(super) gone_npcs: Vec<usize>,
    pub(super) gone_eggs: Vec<usize>,
    /// 受傷的 NPC 與傷害點數。
    pub(super) hits: Vec<(usize, i64, i64)>,
    /// 要啟動的蛋：位置、外形、影格。
    pub(super) eggs: Vec<((u16, u16, u8), u16, u8)>,
    /// 要扣生命的物件：位置、外形、點數、傷害種類。
    pub(super) wounds: Vec<(Spot, u16, i64, i64)>,
    /// 要改啟動條件的蛋：位置、外形、影格、條件、範圍。
    pub(super) set_eggs: Vec<(Spot, u16, u8, u8, u8)>,
    /// 影像要重畫。
    pub(super) changed: bool,
    pub(super) item_calls: Vec<ItemCall>,
    /// 從清單裡拿掉的東西：清單、位置。開著的容器視窗要跟著調整。
    pub(super) taken: Vec<(ContRef, usize)>,
    /// 門變了：只要重算關著的門。
    pub(super) doors: bool,
}

pub(super) fn chunk_of(x: u16, y: u16) -> usize {
    (y as usize / 16) * 192 + x as usize / 16
}

pub(super) struct World<'a> {
    pub(super) l: &'a mut Loaded,
    pub(super) inv: &'a mut Vec<Item>,
    pub(super) target: &'a mut Target,
    pub(super) fx: &'a mut Effects,
    pub(super) weather_now: i64,
}

impl World<'_> {
    fn object(&self) -> Option<(usize, usize)> {
        let Target::Obj { x, y, z, shape } = *self.target else { return None };
        let ci = chunk_of(x, y);
        self.l.map.objects.get(ci)?.iter().position(|o| o.kind != ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == (x, y, z, shape)).map(|i| (ci, i))
    }

    fn get(&self) -> Option<FixedObject> {
        self.object().and_then(|(ci, i)| self.l.map.objects.get(ci)?.get(i).copied())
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
        // 換影格不影響碰撞表（和 `finish_object` 相同）；形狀、位置或高度變了就增量更新。
        if ((a.solid && !a.door) || (b.solid && !b.door)) && (old.tx, old.ty, old.tz, old.shape) != (new.tx, new.ty, new.tz, new.shape) {
            std::sync::Arc::make_mut(&mut self.l.col).move_objects(&[old], &[new], &self.l.infos);
        }
        self.fx.changed = true;
        let new_ci = chunk_of(new.tx, new.ty);
        if new_ci != ci && new_ci < self.l.map.objects.len() {
            self.l.map.objects[ci].remove(i);
            self.l.map.objects[new_ci].push(new);
        } else {
            self.l.map.objects[ci][i] = new;
        }
        self.l.map.rekey_contents(&[((old.tx, old.ty, old.tz, old.shape), (new.tx, new.ty, new.tz, new.shape))]);
        *self.target = Target::Obj { x: new.tx, y: new.ty, z: new.tz, shape: new.shape };
    }

    /// 持有者是第幾號 NPC。
    fn holder(&self, root: Root) -> Option<usize> {
        match root {
            Root::Inv => Some(0),
            Root::Npc(num) => self.l.map.npcs.iter().position(|n| n.num == num),
            Root::World(_) => None,
        }
    }

    fn list(&mut self, root: Root) -> Option<&mut Vec<Item>> {
        match root {
            Root::Inv => Some(&mut *self.inv),
            Root::Npc(num) => self.l.map.npcs.iter_mut().find(|n| n.num == num).map(|n| &mut n.items),
            Root::World(key) => self.l.map.contents.get_mut(&key),
        }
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
            // 東西在誰身上，位置就算在那裡。
            Target::Carried(c) => {
                let (x, y, z) = match c.root {
                    Root::World((x, y, z, _)) => (x, y, z),
                    root => self.l.map.npcs.get(self.holder(root)?).map(|n| (n.cur.0, n.cur.1, n.tz))?,
                };
                Some((x, y, z, c.shape, c.frame))
            }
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
        if let Target::Carried(c) = *self.target {
            let Some(items) = self.list(c.root) else { return };
            let Some(mut path) = c.path_in(items) else { return };
            let Some(last) = path.pop() else { return };
            let Some(item) = layer(items, &path).and_then(|l| l.get_mut(last)) else { return };
            item.frame = frame;
            *self.target = Target::Carried(Carried { frame, ..c });
            self.fx.changed = true;
        } else if let Some(n) = self.npc() {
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
        // 船（飛毯）：上面的東西和人一起升降。
        if let Target::Obj { x, y, z, shape } = *self.target {
            if self.l.infos.get(shape).class == rexult_data::barge::CLASS {
                if let Some(i) = self.l.map.barges.iter().position(|b| b.pos == (x, y, z)) {
                    let dz = delta.clamp(-(z as i32), 10 - z as i32);
                    let m = self.l.map.lift_barge(i, dz, &self.l.infos);
                    std::sync::Arc::make_mut(&mut self.l.col).move_objects(&m.from, &m.to, &self.l.infos);
                    *self.target = Target::Obj { x, y, z: (z as i32 + dz) as u8, shape };
                    self.fx.changed = true;
                }
                return;
            }
        }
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
            n.cur = (rexult_data::map::wrap(n.cur.0 as i32 + dx), rexult_data::map::wrap(n.cur.1 as i32 + dy));
            n.facing = facing_of(d);
        }
        n.tz = (n.tz as i64 + dz).clamp(0, 15) as u8;
        let r = &self.l.renderer;
        n.step_pose(&|s, f| r.has_frame(s, f));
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
            Target::Carried(c) if self.holder(c.root).is_some() => {
                let n = self.holder(c.root).unwrap_or_default();
                self.fx.labels.push((LabelAt::Npc(n), text));
            }
            _ => {
                if let Some((x, y, z, ..)) = self.position() {
                    let lift = 4 * z as i32;
                    self.fx.labels.push((LabelAt::World(x as i32 * 8 - lift, y as i32 * 8 - lift - 8), text));
                }
            }
        }
    }

    fn remove(&mut self) {
        match *self.target {
            Target::Npc(n) => return self.fx.gone_npcs.push(n),
            Target::Virtual { x, y, z, shape, frame } => return self.fx.gone_eggs.extend(self.l.map.egg_at((x, y, z), shape, frame)),
            Target::Carried(c) => {
                let Some(items) = self.list(c.root) else { return };
                let Some(mut path) = c.path_in(items) else { return };
                let Some(last) = path.pop() else { return };
                let Some(list) = layer(items, &path) else { return };
                let Some(item) = list.get_mut(last) else { return };
                if units(item.shape, item.quantity) > 1 {
                    item.quantity -= 1;
                } else {
                    list.remove(last);
                    self.fx.taken.push((ContRef { root: c.root, path }, last));
                }
                self.fx.changed = true;
                return;
            }
            Target::Obj { .. } => {}
        }
        let Some((ci, i)) = self.object() else { return };
        let o = self.l.map.objects[ci].remove(i);
        let info = self.l.infos.get(o.shape);
        self.fx.doors |= info.door;
        if info.solid && !info.door {
            std::sync::Arc::make_mut(&mut self.l.col).move_objects(&[o], &[], &self.l.infos);
        }
        self.fx.changed = true;
    }

    fn call(&mut self, function: u16, event: Option<i64>) {
        let Some((x, y, z, shape, frame)) = self.position() else { return };
        if let Target::Carried(item) = *self.target {
            self.fx.item_calls.push(ItemCall { item, function, event: event.unwrap_or(2) });
            return;
        }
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
        i64::from(rexult_data::map::dist((p.0, p.1), a.cur)) <= dist
    }

    fn music(&mut self, track: i64, repeat: bool) {
        self.fx.music = Some((track, repeat));
    }

    fn sfx(&mut self, num: i64) {
        self.fx.sfx = Some(num);
    }

    fn speech(&mut self, track: i64) {
        self.fx.speech = Some(track);
    }

    fn attack(&mut self) {
        if let Target::Npc(n) = *self.target {
            self.fx.attacks.push(n);
        }
    }

    fn hit(&mut self, hps: i64, kind: i64) {
        match *self.target {
            Target::Npc(n) => self.fx.hits.push((n, hps, kind)),
            Target::Obj { x, y, z, shape } => self.fx.wounds.push(((x, y, z), shape, hps, kind)),
            Target::Virtual { x, y, z, shape, .. } => self.fx.wounds.push(((x, y, z), shape, hps, kind)),
            // 清單裡的東西不受傷。
            Target::Carried(_) => {}
        }
    }

    fn set_egg(&mut self, criteria: i64, distance: i64) {
        if let Target::Virtual { x, y, z, shape, frame } = *self.target {
            self.fx.set_eggs.push(((x, y, z), shape, frame, criteria.clamp(0, 7) as u8, distance.clamp(0, 31) as u8));
        }
    }

    fn egg(&mut self) {
        if let Target::Virtual { x, y, z, shape, frame } = *self.target {
            self.fx.eggs.push(((x, y, z), shape, frame));
        }
    }

    fn weather(&mut self, kind: i64) {
        // 與 Exult 相同：0xff 一律停；其他只在已經有天氣時才換。
        if kind == 0xff || self.weather_now != 0 {
            self.fx.weather = Some(if kind == 0xff { 0 } else { kind });
        }
    }
}
