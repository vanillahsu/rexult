//! usecode 的 script 在遊戲世界裡分步播放（Exult 的 `Usecode_script` 排在 time queue 上）。
//! 對話或物件動作進行中整個暫停。

use super::effects::LIGHTNING_TICKS;
use super::walks::{Run, Walk};
use super::{fix_open, guards, ContRef, GameView, LabelAt, Loaded, Root};
use gpui_kit::Context;
use rexult_data::map::{FixedObject, ObjKind};
use rexult_data::save::{SavedCall, SavedOwner, SavedScript, SavedTarget, Tasks};
use rexult_data::script::{Cell, Script, ScriptWorld};
use rexult_data::state::{units, Item};
use rexult_data::vm::{Aim, Event, ScriptTarget, WorldObj};

/// 同時最多幾個 script（避免重複觸發的無限迴圈越積越多）。
const MAX_SCRIPTS: usize = 64;

/// script 作用的對象。快照索引在快照結束後就沒意義，所以用世界裡的鍵。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Npc(usize),
    /// 世界物件：`(x, y, z, shape)`，移動或換 shape 時跟著更新。
    Obj {
        x: u16,
        y: u16,
        z: u8,
        shape: u16,
    },
    /// 沒有世界物件可改的（蛋）：只有呼叫函式之類的指令有作用。
    Virtual {
        x: u16,
        y: u16,
        z: u8,
        shape: u16,
        frame: u8,
    },
    /// 身上或容器裡的物品。
    Carried(Carried),
}

/// 清單裡的一件物品：誰的、哪一種。到時在那份清單裡找第一件相符的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Carried {
    root: Root,
    shape: u16,
    frame: u8,
    quality: u8,
}

/// 等著對清單裡的物品呼叫的函式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemCall {
    item: Carried,
    function: u16,
    event: i64,
}

impl Carried {
    /// 在清單樹裡的位置。
    fn path_in(&self, items: &[Item]) -> Option<Vec<usize>> {
        let (flat, mut paths) = rexult_data::items::flatten(items);
        let at = flat.iter().position(|i| (i.0, i.1, i.3) == (self.shape, self.frame, self.quality) && i.2 > 0)?;
        Some(paths.swap_remove(at))
    }
}

/// `path` 所在的那一層清單。
fn layer<'a>(items: &'a mut Vec<Item>, path: &[usize]) -> Option<&'a mut Vec<Item>> {
    path.iter().try_fold(items, |list, &i| list.get_mut(i).map(|it| &mut it.children))
}

impl Running {
    /// 是否正在操控聖者。
    pub(super) fn on_avatar(&self) -> bool {
        matches!(self.target, Target::Npc(0))
    }
}

/// 一次 usecode 執行要排的 script（`None` 是 `halt_scheduled`）。
type Batch = Vec<(Target, Option<(Vec<Cell>, u64)>)>;

/// 把一批 script 排進去。
///
/// 玩家又讓同一個對象開口時（例如連打鸚鵡），先丟掉它之前還沒講完的台詞：
/// 這類台詞原版標成 `dont_halt`，一般的取代規則管不到。
fn enqueue(scripts: &mut Vec<Running>, batch: Batch, chained: bool) {
    if !chained {
        let speaking: Vec<Target> = batch.iter().filter(|(_, s)| s.as_ref().is_some_and(|(ops, _)| Script::new(ops.clone()).speech_only())).map(|(t, _)| *t).collect();
        scripts.retain(|r| !(speaking.contains(&r.target) && r.script.speech_only()));
    }
    for (target, start) in batch {
        let script = start.map(|(ops, delay)| (Script::new(ops), delay));
        // 沒有 `dont_halt` 的新 script 會取代同一對象上原有的。
        if script.as_ref().is_none_or(|(s, _)| !s.no_halt) {
            scripts.retain(|r| r.target != target || r.script.no_halt);
        }
        if let Some((script, wait)) = script {
            if scripts.len() < MAX_SCRIPTS {
                scripts.push(Running { target, script, wait });
            }
        }
    }
}

pub(crate) struct Running {
    pub target: Target,
    pub script: Script,
    wait: u64,
}

/// 再過這麼多 tick 內就要跑的 script 算「劇情還在進行」；排得更遠的（蛇島刺青椅幾分鐘後的收尾）
/// 不該擋住 NPC 開口。
const SOON: u64 = 40;

impl GameView {
    /// 這個 script 算不算劇情：隔一陣子重新呼叫自己 shape 的 usecode 的（長矛兵的閃爍）是背景動作。
    pub(crate) fn story_script(&self, r: &Running) -> bool {
        if !r.in_story() {
            return false;
        }
        let shape = match r.target {
            Target::Npc(n) => self.data.as_ref().ok().and_then(|l| l.map.npcs.get(n)).map(|x| x.shape),
            Target::Obj { shape, .. } => Some(shape),
            _ => None,
        };
        !shape.is_some_and(|s| r.script.only_calls(i64::from(s)))
    }
}

impl Running {
    pub(crate) fn imminent(&self) -> bool {
        self.wait <= SOON && self.in_story()
    }

    /// 算不算「劇情進行中」（擋存檔、睡覺、淡出）。身上物品的計時器（燃燒的火把、中毒）
    /// 會一直掛著，存檔也記得住，不算。
    pub(crate) fn in_story(&self) -> bool {
        !self.script.endless() && !matches!(self.target, Target::Carried(_))
    }
}

/// 物件在世界裡的鍵：`(x, y, z, shape)`。
type Key = (u16, u16, u8, u16);

/// usecode 搬動或換了外形的物件 `(舊鍵, 新鍵)`：排著的 script 與呼叫跟著改，否則接下來就找不到
/// 對象了（蛇島的城門一格一格抬起，每一格都是同一個 script 再呼叫一次）。
pub(super) fn retarget(scripts: &mut [Running], calls: &mut [Call], item_calls: &mut [ItemCall], moved: &[(Key, Key)]) {
    // 一次查一張表：A→B、B→C 同時發生時不能讓 A 一路跟到 C。
    let to = |key: Key| moved.iter().find(|m| m.0 == key).map(|m| m.1);
    let carried = scripts.iter_mut().filter_map(|r| match &mut r.target {
        Target::Carried(c) => Some(c),
        _ => None,
    });
    for c in carried.chain(item_calls.iter_mut().map(|c| &mut c.item)) {
        if let Root::World(key) = c.root {
            c.root = Root::World(to(key).unwrap_or(key));
        }
    }
    for r in scripts {
        if let Target::Obj { x, y, z, shape } = r.target {
            if let Some((x, y, z, shape)) = to((x, y, z, shape)) {
                r.target = Target::Obj { x, y, z, shape };
            }
        }
    }
    for c in calls.iter_mut().filter(|c| c.npc.is_none()) {
        if let Some((x, y, z, shape)) = to((c.at.0, c.at.1, c.at.2, c.shape)) {
            (c.at, c.shape) = ((x, y, z), shape);
        }
    }
}

impl Running {
    pub fn npc(&self) -> Option<usize> {
        match self.target {
            Target::Npc(n) => Some(n),
            _ => None,
        }
    }

    pub fn object_at(&self) -> Option<(i64, i64, i64)> {
        match self.target {
            Target::Obj { x, y, z, .. } => Some((x as i64, y as i64, z as i64)),
            _ => None,
        }
    }
}

fn saved_item(c: Carried) -> SavedTarget {
    let owner = match c.root {
        Root::Inv => SavedOwner::Avatar,
        Root::Npc(num) => SavedOwner::Npc(num as u32),
        Root::World((x, y, z, shape)) => SavedOwner::Container { pos: (x, y, z), shape },
    };
    SavedTarget::Carried { owner, shape: c.shape, frame: c.frame, quality: c.quality }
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

/// 世界上的一個位置 `(x, y, z)`。
type Spot = (u16, u16, u8);

/// usecode 的「被武器打中」事件。
pub(super) const WEAPON_HIT: i64 = 4;
/// usecode 的「死亡」事件。
const DIED: i64 = 7;

#[derive(Default)]
struct Effects {
    labels: Vec<(LabelAt, String)>,
    calls: Vec<Call>,
    music: Option<(i64, bool)>,
    sfx: Option<i64>,
    speech: Option<i64>,
    weather: Option<i64>,
    /// script 要出手的 NPC。
    attacks: Vec<usize>,
    /// 被 script 拿掉的 NPC 與蛋。
    gone_npcs: Vec<usize>,
    gone_eggs: Vec<usize>,
    /// 受傷的 NPC 與傷害點數。
    hits: Vec<(usize, i64, i64)>,
    /// 要啟動的蛋：位置、外形、影格。
    eggs: Vec<((u16, u16, u8), u16, u8)>,
    /// 要扣生命的物件：位置、外形、點數、傷害種類。
    wounds: Vec<(Spot, u16, i64, i64)>,
    /// 要改啟動條件的蛋：位置、外形、影格、條件、範圍。
    set_eggs: Vec<(Spot, u16, u8, u8, u8)>,
    /// 影像要重畫。
    changed: bool,
    item_calls: Vec<ItemCall>,
    /// 從清單裡拿掉的東西：清單、位置。開著的容器視窗要跟著調整。
    taken: Vec<(ContRef, usize)>,
    /// 門變了：只要重算關著的門。
    doors: bool,
}

fn chunk_of(x: u16, y: u16) -> usize {
    (y as usize / 16) * 192 + x as usize / 16
}

struct World<'a> {
    l: &'a mut Loaded,
    inv: &'a mut Vec<Item>,
    target: &'a mut Target,
    fx: &'a mut Effects,
    weather_now: i64,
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

/// VM 的對象換成世界裡認得出來的位置。
fn place(target: ScriptTarget, objs: &[WorldObj], sess: &[(usize, usize, ObjKind)], npcs: &[rexult_data::state::Npc]) -> Option<Target> {
    Some(match target {
        ScriptTarget::Npc(n) => Target::Npc(n),
        ScriptTarget::Carried { owner, shape, frame, quality } => {
            let root = match owner {
                Ok(0) => Root::Inv,
                Ok(n) => Root::Npc(npcs.get(n)?.num),
                Err(k) => {
                    let o = objs.get(k)?;
                    Root::World((u16::try_from(o.pos.0).ok()?, u16::try_from(o.pos.1).ok()?, u8::try_from(o.pos.2).ok()?, o.shape))
                }
            };
            Target::Carried(Carried { root, shape, frame, quality })
        }
        ScriptTarget::Obj(k) => {
            let o = objs.get(k).filter(|o| !o.removed && (!o.created || o.placed))?;
            let (x, y, z) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16, o.pos.2.clamp(0, 255) as u8);
            if sess.get(k).is_some_and(|s| s.2 == ObjKind::Npc) {
                Target::Virtual { x, y, z, shape: o.shape, frame: o.frame }
            } else {
                Target::Obj { x, y, z, shape: o.shape }
            }
        }
    })
}

/// Exult 的 `si_path_fail` 事件。
const PATH_FAIL_EVENT: i64 = 14;

impl GameView {
    /// 末日法術：除了聖者和少數例外（不列顛王、巴特林等），在場的人都死（Exult `Armageddon_death`）。
    fn armageddon(&mut self) {
        const SAFE_BG: [u16; 3] = [403, 466, 482];
        const SAFE_SI: [u16; 1] = [318];
        let safe: &[u16] = if self.is_si { &SAFE_SI } else { &SAFE_BG };
        let Ok(l) = &self.data else { return };
        let Some(at) = l.map.npcs.first().map(|a| a.cur) else { return };
        let dying: Vec<usize> = l
            .map
            .npcs
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, n)| !n.unused && n.shape != 0 && !safe.contains(&n.shape) && (!n.monster || (rexult_data::map::dist(n.cur, at) as u16) <= 40))
            .map(|(i, _)| i)
            .collect();
        self.rt.deaths.extend(dying);
    }

    /// `attack_avatar`：附近最多三個人轉而攻擊聖者，盤問中的衛兵優先。
    pub(super) fn attack_avatar(&mut self) {
        let Ok(l) = &mut self.data else { return };
        let Some(at) = l.map.npcs.first().map(|a| a.cur) else { return };
        let mut helpers: Vec<_> = l
            .map
            .npcs
            .iter_mut()
            .skip(1)
            // 睡著、死亡、麻痺的不算。
            // 智力太低的動物不幫忙。
            .filter(|n| {
                !n.unused
                    && n.shape != 0
                    && !n.follow
                    && n.alignment == 0
                    && n.props[2] > 5
                    && n.props[3] > 0
                    && n.flags & (1 << 1 | 1 << 4 | 1 << 7) == 0
                    && (rexult_data::map::dist(n.cur, at) as u16) <= 20
            })
            .collect();
        helpers.sort_by_key(|n| n.action != Some(guards::ARREST));
        for n in helpers.into_iter().take(3) {
            n.opponent = Some(0);
            // 衛兵不再盤問，直接開打。
            if n.action == Some(guards::ARREST) {
                (n.action, n.schedule_type, n.alignment) = (Some(0), 0, 3);
            }
        }
    }

    /// `set_to_attack` 之後的那一下。
    fn usecode_attack(&mut self, attacker: usize, cx: &mut Context<Self>) {
        let Some((aim, weapon)) = self.rt.pending_attacks.remove(&attacker) else { return };
        let mut seed = self.rand(1000) + 1;
        let Ok(l) = &mut self.data else { return };
        let Some((from, strength)) = l.map.npcs.get(attacker).map(|n| (n.cur, n.props[0])) else { return };
        let to = match aim {
            Aim::Npc(t) => l.map.npcs.get(t).map(|n| n.cur),
            Aim::Tile(x, y) => Some((x, y)),
            Aim::Object { at, .. } => Some((at.0, at.1)),
        };
        let Some(to) = to else { return };
        // 爆炸性的法術和武器：打到哪裡炸到哪裡。
        let z = match aim {
            Aim::Npc(t) => l.map.npcs.get(t).map_or(0, |n| n.tz),
            Aim::Tile(..) => l.map.npcs.get(attacker).map_or(0, |n| n.tz),
            Aim::Object { at, .. } => at.2,
        };
        // 追蹤型法術從施法者身上飄出去追人（Exult 同樣不另外射一發）。
        let caster = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(attacker)).map(|n| (n.cur.0, n.cur.1, n.tz));
        let prey = match aim {
            Aim::Npc(t) => Some(t),
            Aim::Tile(..) | Aim::Object { .. } => None,
        };
        if let Some(at) = caster {
            // 打向空地的停在目標位置。
            let start = if prey.is_some() { at } else { (to.0, to.1, z) };
            if self.release_vortex(start, prey, weapon, strength, attacker == 0) {
                return;
            }
        }
        let flies = self.flies(weapon, (from.0.into(), from.1.into()), (to.0.into(), to.1.into()));
        let arrival = if flies { self.shoot(attacker, to, weapon, None, false) } else { None };
        self.dirty = true;
        if self.detonate(rexult_data::combat::Detonation { at: (to.0, to.1, z), weapon, ammo: None, strength }) {
            return;
        }
        let t = match aim {
            Aim::Npc(t) => t,
            Aim::Tile(..) => return,
            Aim::Object { at, shape } => return self.object_struck(at, shape, weapon),
        };
        let worn = self.worn_shapes();
        let Ok(l) = &mut self.data else { return };
        let points = l.weapons.get(&weapon).copied().unwrap_or(1) as i64;
        let mut roll = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % n.max(1)
        };
        // 不傷人的武器只帶能力（定身、催眠…），能不能生效看施法者的智力。
        let powers = l.powers.get(&weapon).copied().unwrap_or(0);
        let harmless = powers & rexult_data::monsters::power::NO_DAMAGE != 0;
        let wits = l.map.npcs.get(attacker).map_or(0, |n| n.props[2]);
        let skill = l.map.npcs.get(attacker).map_or(0, |n| rexult_data::combat::effective(n, 4));
        let apos = l.map.npcs.get(attacker).map_or((from.0, from.1), |n| n.cur);
        let Some(victim) = l.map.npcs.get_mut(t) else { return };
        // 擲命中（Exult `attack_target`）：射出去的加成和弓箭一樣，必中的不擲。
        let uses = l.shots.get(&weapon).map_or(0, |w| w.uses);
        let ranged = if flies { rexult_data::combat::ranged_bonus(uses, rexult_data::map::dist(apos, victim.cur)) } else { 0 };
        let bonus = rexult_data::combat::hit_bonus(&l.hit_flags, [Some(weapon)]);
        if !bonus.sure && !rexult_data::combat::roll_to_win(skill + bonus.add + ranged, rexult_data::combat::defence_of(victim), &mut roll) {
            return;
        }
        // 護甲、免疫、弱點和近身攻擊同一套（Exult 都走 `apply_damage`）。
        let gear = if t == 0 { worn } else { rexult_data::combat::gear_shapes(victim, &l.ready) };
        let armor = rexult_data::combat::armor_points(&l.monsters, &l.armor, victim.shape, &gear);
        let kind = l.damage_types.get(&weapon).copied().unwrap_or(0);
        let warded = rexult_data::combat::warded(&l.immunity, gear.iter().copied(), kind);
        let mut lost = 0;
        if !harmless && !warded {
            let dealt = rexult_data::combat::usecode_damage(strength, points, i64::from(kind), armor, &mut roll);
            let dealt = rexult_data::combat::through_guard(dealt, victim, strength, &mut roll);
            lost = rexult_data::combat::resisted(l.monsters.get(&victim.shape), dealt, kind);
        }
        let flags = if !warded && (lost > 0 || harmless) { rexult_data::combat::on_hit(powers, wits, victim, &mut roll) } else { Vec::new() };
        victim.lose_health(lost);
        let dying = t != 0 && victim.is_dying();
        if lost == 0 && !harmless {
            self.blocked(t, arrival.unwrap_or(1), !warded);
        }
        self.wounded(t, lost, kind);
        if powers & rexult_data::monsters::power::MAGEBANE != 0 && !warded && (lost > 0 || harmless) {
            self.magebane(t, cx);
        }
        self.weapon_hit(t, Some(attacker), weapon, cx);
        if dying {
            self.bury(t, cx);
        } else {
            for flag in flags {
                self.hit_affliction(t, flag, cx);
            }
        }
    }

    fn place(&self, target: ScriptTarget, objs: &[WorldObj], sess: &[(usize, usize, ObjKind)]) -> Option<Target> {
        place(target, objs, sess, &self.data.as_ref().ok()?.map.npcs)
    }

    /// usecode 執行完後，把排定的 script 收進來。`objs` 是這次快照的最後狀態（沒有快照就是空的）。
    /// `chained`：這批是劇情 script 自己接續呼叫產生的。
    pub(crate) fn queue_scripts(&mut self, events: Vec<Event>, objs: &[WorldObj], sess: &[(usize, usize, ObjKind)], chained: bool) {
        let mut batch: Batch = Vec::new();
        for e in events {
            let (target, start) = match e {
                Event::Wounded { npc, lost, kind } => {
                    if let Some(i) = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().position(|n| n.num == npc)) {
                        self.wounded(i, lost, kind);
                    }
                    continue;
                }
                Event::Blocked { npc, absorbed } => {
                    if let Some(i) = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().position(|n| n.num == npc)) {
                        self.blocked_now(i, absorbed);
                    }
                    continue;
                }
                Event::Beaten { npc } => {
                    if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.iter_mut().find(|n| n.num == npc)) {
                        n.beaten = true;
                    }
                    continue;
                }
                Event::Kill { npc } => {
                    self.rt.deaths.push(npc);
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
                            // 盤問中的衛兵被叫去戰鬥：翻臉打聖者。
                            if n.action == Some(guards::ARREST) && kind == 0 {
                                n.alignment = 3;
                                n.opponent = Some(0);
                            }
                            n.set_activity(kind, &|s, f| r.has_frame(s, f));
                            l.map.sync_npc_objects();
                            self.dirty = true;
                        }
                    }
                    continue;
                }
                Event::NpcFrame { npc, frame, rotated } => {
                    if let Ok(l) = &mut self.data {
                        let r = &l.renderer;
                        if let Some(n) = l.map.npcs.get_mut(npc) {
                            let to = if rotated { frame } else { n.frame & 32 | frame & 31 };
                            if r.has_frame(n.shape, to) {
                                (n.frame, n.facing, n.draw) = (to, to & 48, None);
                                self.dirty = true;
                            }
                        }
                    }
                    continue;
                }
                Event::Remove { npc } => {
                    if let Ok(l) = &mut self.data {
                        l.map.remove_npc(npc, npc >= l.base_npcs);
                        self.dirty = true;
                    }
                    continue;
                }
                Event::Reschedule { npc, entries } => {
                    if let Ok(l) = &mut self.data {
                        let entries = entries.into_iter().map(|(slot, kind, tx, ty)| rexult_data::state::ScheduleEntry { slot, kind, tx, ty }).collect();
                        l.map.reschedule(npc, entries);
                    }
                    continue;
                }
                Event::RemoveArea { shape, frame, from, to } => {
                    if let Ok(l) = &mut self.data {
                        let gone = l.map.take_from_area(shape, frame, from, to);
                        if !gone.is_empty() {
                            self.closed_doors = l.map.closed_door_tiles(&l.infos);
                            std::sync::Arc::make_mut(&mut l.col).move_objects(&gone, &[], &l.infos);
                            self.dirty = true;
                        }
                    }
                    continue;
                }
                Event::Polymorph { npc, shape } => {
                    if let Ok(l) = &mut self.data {
                        l.map.polymorph(npc, shape);
                        l.map.sync_npc_objects();
                        self.dirty = true;
                    }
                    continue;
                }
                Event::BeginCasting { npc, shape } => {
                    if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.get_mut(npc)) {
                        (n.cast, n.cast_age, n.cast_shape) = (1, 0, shape);
                    }
                    continue;
                }
                Event::Opponent { npc, target } => {
                    if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.get_mut(npc)) {
                        n.opponent = Some(target);
                    }
                    continue;
                }
                Event::SetToAttack { npc, aim, weapon } => {
                    self.rt.pending_attacks.insert(npc, (aim, weapon));
                    continue;
                }
                Event::Bolt { from, to, weapon, missile } => {
                    let from = (from.0 as i32, from.1 as i32, from.2 as i32);
                    let to = (to.0 as i32, to.1 as i32);
                    if missile.is_some() || self.flies(weapon, (from.0, from.1), to) {
                        self.launch(super::flights::Launch { shooter: None, from, to, weapon, ammo: None, sprite: missile, returns: false });
                    }
                    self.dirty = true;
                    continue;
                }
                Event::CallGuards => {
                    self.guards_wanted = true;
                    continue;
                }
                Event::StopArresting => {
                    self.stop_arresting();
                    continue;
                }
                Event::AttackAvatar => {
                    self.attack_avatar();
                    continue;
                }
                Event::Spawn { npc, shape, frame, at, equip } => {
                    self.spawn_created(npc, shape, frame, at, equip);
                    continue;
                }
                Event::Clone { npc } => {
                    self.clone_npc(npc);
                    continue;
                }
                Event::WizardEye { ticks } => {
                    // 一個 usecode 影格時間約 200ms、Exult 再多給一半；世界一個 tick 250ms。
                    self.rt.wizard_eye = (ticks.clamp(1, 2000) as u32 * 300 / 250).max(1);
                    continue;
                }
                Event::CloseGumps => {
                    self.close_all();
                    continue;
                }
                Event::ClearSay { npc } => {
                    self.rt.labels.retain(|l| l.at != LabelAt::Npc(npc));
                    continue;
                }
                Event::Light { minutes } => {
                    self.light = self.light.saturating_add(minutes.clamp(0, 1440) as u32);
                    self.dirty = true;
                    continue;
                }
                Event::Ambient(on) => {
                    self.ambient = on;
                    self.dirty = true;
                    continue;
                }
                Event::Camera { npc, at } => {
                    self.rt.camera = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map(|a| a.cur).filter(|_| npc != Some(0)).map(|avatar| (npc, at, avatar));
                    self.dirty = true;
                    continue;
                }
                Event::StopTime { ms } => {
                    // 世界的 tick 是 250 毫秒。
                    self.rt.time_stop = (ms.max(0) as u32).div_ceil(250);
                    continue;
                }
                Event::CloseGump { at } => {
                    self.open.retain(|o| !matches!(o.r.root, Root::World(k) if (k.0 as i64, k.1 as i64, k.2 as i64) == at));
                    continue;
                }
                Event::Telekinesis { function } => {
                    self.rt.telekinesis = Some(function);
                    continue;
                }
                Event::BargeMove { pos, moving } => {
                    self.set_barge_moving(pos, moving);
                    continue;
                }
                Event::BargeTurn { pos, dir } => {
                    self.turn_barge_at(pos, dir);
                    continue;
                }
                Event::Sit { npc, at } => {
                    let seat =
                        self.data.as_ref().ok().and_then(|l| {
                            l.map.objects[chunk_of(at.0.clamp(0, 3071) as u16, at.1.clamp(0, 3071) as u16)].iter().find(|o| (o.tx as i64, o.ty as i64, o.tz as i64) == at).map(|o| o.shape)
                        });
                    if let Ok(l) = &mut self.data {
                        let renderer = &l.renderer;
                        if let Some(n) = l.map.npcs.get_mut(npc) {
                            (n.cur, n.tz) = ((at.0.clamp(0, 3071) as u16, at.1.clamp(0, 3071) as u16), at.2.clamp(0, 255) as u8);
                            n.set_activity(16, &|s, f| renderer.has_frame(s, f));
                        }
                        l.map.sync_npc_objects();
                        self.dirty = true;
                    }
                    if let Some(seat) = seat {
                        self.board_if_seated(seat);
                    }
                    continue;
                }
                Event::Flash { shape } => {
                    self.status = match shape {
                        2 => "超出範圍",
                        3 => "彈藥不足",
                        4 => "太重了",
                        5 => "放不下",
                        7 => "被擋住了",
                        _ => "不行",
                    }
                    .into();
                    continue;
                }
                Event::Armageddon => {
                    self.armageddon();
                    continue;
                }
                Event::RevertSchedule { npc } => {
                    if let Ok(l) = &mut self.data {
                        l.map.revert_schedule(npc);
                    }
                    continue;
                }
                Event::ModifySchedule { npc, slot, kind, at: (tx, ty) } => {
                    if let Ok(l) = &mut self.data {
                        l.map.modify_schedule(npc, rexult_data::state::ScheduleEntry { slot, kind, tx, ty });
                    }
                    continue;
                }
                Event::Sprite { mut sprite, on } => {
                    if let Some(on) = on {
                        let Some(target) = self.place(on, objs, sess) else { continue };
                        match target {
                            Target::Npc(n) => sprite.follow = Some(n),
                            Target::Obj { x, y, z, .. } | Target::Virtual { x, y, z, .. } => sprite.at = (x as i32, y as i32, z as i32),
                            Target::Carried(_) => continue,
                        }
                    }
                    self.add_effect(sprite);
                    continue;
                }
                Event::Sfx(num) => {
                    self.music.sfx(num);
                    continue;
                }
                Event::Destroy { at, shape, frame } => {
                    self.destroy_object(at, shape, frame);
                    continue;
                }
                Event::Explode { at } => {
                    let at = (at.0.clamp(0, 3071) as u16, at.1.clamp(0, 3071) as u16, at.2.clamp(0, 255) as u8);
                    self.rt.blasts.push(super::explosion::Blast::keg(at));
                    continue;
                }
                Event::Lightning => {
                    self.rt.lightning = LIGHTNING_TICKS;
                    continue;
                }
                Event::Quake { len } => {
                    // 一次 0.1 秒，這裡一格 0.2 秒。
                    self.rt.quake = (len.clamp(0, 100) as u32).div_ceil(2);
                    continue;
                }
                Event::PathRun { npc, to, run, always } => {
                    let success = run.and_then(|(function, t, event)| Some(Run { function, target: self.place(t, objs, sess)?, event }));
                    // Exult：走不到也要做的情況，失敗事件固定是 14。
                    let failure = success.filter(|_| always).map(|r| Run { event: PATH_FAIL_EVENT, ..r });
                    let goal = (to.0.clamp(0, 3071) as u16, to.1.clamp(0, 3071) as u16);
                    self.walks.retain(|w| w.npc != npc);
                    self.walks.push(Walk { npc, goal, success, failure, ticks: None, retries: 0 });
                    continue;
                }
                Event::Approach { npc } => {
                    // Exult `approach_another`：畫面外的 NPC 從畫面邊緣出現，走向聖者。
                    let Ok(l) = &self.data else { continue };
                    let Some(a) = l.map.npcs.first().map(|a| (a.cur, a.tz)) else { continue };
                    // 畫面邊緣（半個畫面不到 20 格），Hound_schedule 才會自己走過來。
                    if let Some(spot) = self.spot_around(a.0, a.1, &[16, 14, 12, 10, 8, 6]) {
                        if let Ok(l) = &mut self.data {
                            if let Some(n) = l.map.npcs.get_mut(npc) {
                                n.cur = (spot.0, spot.1);
                                n.tz = spot.2;
                                n.hold();
                            }
                            l.map.sync_npc_objects();
                        }
                    }
                    let goal = a.0;
                    self.walks.retain(|w| w.npc != npc);
                    self.walks.push(Walk { npc, goal, success: None, failure: None, ticks: None, retries: 0 });
                    continue;
                }
                Event::PathFail { run: (function, t, event) } => {
                    let target = self.place(t, objs, sess);
                    if let (Some(w), Some(target)) = (self.walks.last_mut(), target) {
                        w.failure = Some(Run { function, target, event });
                    }
                    continue;
                }
                Event::RunSchedule { npc } => {
                    // 等 `move_object` 的搬動做完才照日程走，順序反了會又被定在原地。
                    self.runs.push(npc);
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
                    self.rt.slept.push(minutes);
                    continue;
                }
                Event::Restart => {
                    self.restart = true;
                    continue;
                }
                Event::Resurrect { npc, body } => {
                    self.rt.revivals.push((npc, body));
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
            let Some(target) = self.place(target, objs, sess) else { continue };
            batch.push((target, start));
        }
        enqueue(&mut self.scripts, batch, chained);
        self.mark_scripted();
    }

    pub(super) fn mark_scripted(&mut self) {
        let Ok(l) = &mut self.data else { return };
        for (i, n) in l.map.npcs.iter_mut().enumerate() {
            n.scripted = self.scripts.iter().any(|r| r.target == Target::Npc(i));
        }
    }

    /// 每個影格時間（約 200ms）呼叫一次。
    pub(crate) fn script_tick(&mut self, cx: &mut Context<Self>) {
        // 特效不等對話：劇情常常一邊講話一邊打雷。
        self.effect_tick(cx);
        self.sound_tick();
        if self.talking || self.choosing || self.session.is_some() {
            return;
        }
        self.walk_tick();
        self.strike_tick(cx);
        self.queue_beaten(cx);
        if !self.calls.is_empty() {
            let c = self.calls.remove(0);
            self.from_script = true;
            self.run_call(c, cx);
            self.from_script = false;
            return;
        }
        if !self.item_calls.is_empty() {
            let c = self.item_calls.remove(0);
            let path = c.item.path_in(self.list(&ContRef::top(c.item.root)));
            // 東西已經不在原主那裡就算了。
            if let Some(path) = path {
                self.from_script = true;
                self.call_on_item(c.item.root, path, Some(c.function), c.event, cx);
                self.from_script = false;
            }
            return;
        }
        if self.readied_tick(cx) || self.scripts.is_empty() {
            return;
        }
        self.advance_scripts(cx);
    }

    /// 存檔內容：播到一半的 script 與排隊中的呼叫。怪物讀檔後會重新編號，這裡先換好。
    pub(crate) fn saved_tasks(&self) -> Tasks {
        let Ok(l) = &self.data else { return Tasks::default() };
        let renumber = |n: usize| -> Option<u32> {
            l.map.npcs.get(n).filter(|m| !m.unused)?;
            if n < l.base_npcs {
                return Some(n as u32);
            }
            let rank = l.map.npcs.iter().take(n).skip(l.base_npcs).filter(|m| !m.unused).count();
            Some((l.base_npcs + rank) as u32)
        };
        let scripts = self
            .scripts
            .iter()
            .filter_map(|r| {
                let target = match r.target {
                    Target::Npc(n) => SavedTarget::Npc(renumber(n)?),
                    Target::Obj { x, y, z, shape } => SavedTarget::Obj { pos: (x, y, z), shape },
                    Target::Virtual { x, y, z, shape, frame } => SavedTarget::Virtual { pos: (x, y, z), shape, frame },
                    Target::Carried(c) => saved_item(c),
                };
                let (ops, ip, no_halt, must_finish) = r.script.save();
                Some(SavedScript { target, wait: r.wait.min(u32::MAX as u64) as u32, ip: ip as u32, no_halt, must_finish, ops: ops.to_vec() })
            })
            // 還沒呼叫到的存成「下一拍呼叫」的 script。
            .chain(self.item_calls.iter().map(|c| {
                let ops = [0x80, i64::from(c.function), c.event].map(Cell::Int).to_vec();
                SavedScript { target: saved_item(c.item), wait: 1, ip: 0, no_halt: true, must_finish: false, ops }
            }))
            .collect();
        let calls = self
            .calls
            .iter()
            .filter_map(|c| {
                let npc = match c.npc {
                    Some(n) => Some(renumber(n)?),
                    None => None,
                };
                Some(SavedCall { function: c.function, at: c.at, shape: c.shape, frame: c.frame, event: c.event.clamp(0, 255) as u8, npc })
            })
            .collect();
        Tasks { scripts, calls }
    }

    /// 讀檔：換上存檔裡進行中的事。
    pub(crate) fn restore_tasks(&mut self, tasks: Option<&Tasks>) {
        self.scripts.clear();
        self.calls.clear();
        self.item_calls.clear();
        let alive = |n: usize| self.data.as_ref().ok().and_then(|l| l.map.npcs.get(n)).is_some_and(|m| !m.unused);
        for s in tasks.iter().flat_map(|t| &t.scripts) {
            let target = match s.target {
                SavedTarget::Npc(n) if alive(n as usize) => Target::Npc(n as usize),
                SavedTarget::Npc(_) => continue,
                SavedTarget::Obj { pos: (x, y, z), shape } => Target::Obj { x, y, z, shape },
                SavedTarget::Virtual { pos: (x, y, z), shape, frame } => Target::Virtual { x, y, z, shape, frame },
                SavedTarget::Carried { owner, shape, frame, quality } => {
                    let root = match owner {
                        SavedOwner::Avatar => Root::Inv,
                        SavedOwner::Npc(num) => Root::Npc(num as usize),
                        SavedOwner::Container { pos: (x, y, z), shape } => Root::World((x, y, z, shape)),
                    };
                    Target::Carried(Carried { root, shape, frame, quality })
                }
            };
            let script = Script::restore(s.ops.clone(), s.ip as usize, s.no_halt, s.must_finish);
            self.scripts.push(Running { target, script, wait: u64::from(s.wait) });
        }
        for c in tasks.iter().flat_map(|t| &t.calls) {
            if c.npc.is_some_and(|n| !alive(n as usize)) {
                continue;
            }
            self.calls.push(Call { function: c.function, at: c.at, shape: c.shape, frame: c.frame, event: i64::from(c.event), npc: c.npc.map(|n| n as usize) });
        }
        self.mark_scripted();
    }

    /// 比武被打敗的人：呼叫他的 usecode（事件 7），劇情在裡面決定投降或處死。
    fn queue_beaten(&mut self, cx: &mut Context<Self>) {
        use rexult_data::state::TOURNAMENT;
        let talk = self.talk.read(cx);
        let Ok(l) = &mut self.data else { return };
        // 比武旗標由 usecode 設在虛擬機裡，抄一份到世界裡的人身上給各種扣血看。
        for n in l.map.npcs.iter_mut() {
            n.flags = n.flags & !(1 << TOURNAMENT) | u64::from(talk.npc_flag(n.num, TOURNAMENT)) << TOURNAMENT;
        }
        let base = l.base_npcs;
        for (i, n) in l.map.npcs.iter_mut().enumerate() {
            if !std::mem::take(&mut n.beaten) || n.unused {
                continue;
            }
            // 編號 256 起的 NPC 若沒有自己的函式，Exult 讓他用 shape 的（霍扎德、獵犬）。
            let own = 0x400 + n.num as u16;
            let function = if i >= base {
                l.map.polymorphed.get(&i).copied().unwrap_or(n.shape)
            } else if n.num >= 256 && !talk.has_usecode(own) {
                n.shape
            } else {
                own
            };
            if !self.calls.iter().any(|c| c.function == function && c.event == DIED && c.npc == Some(i)) {
                self.calls.push(Call { function, at: (n.cur.0, n.cur.1, n.tz), shape: n.shape, frame: n.frame, event: DIED, npc: Some(i) });
            }
        }
    }

    /// 第 `attacker` 號 NPC（爆炸、漩渦沒有）用 `weapon` 打中了第 `victim` 號：武器有 usecode 就對目標跑（Exult 事件 4）。
    pub(super) fn weapon_hit(&mut self, victim: usize, attacker: Option<usize>, weapon: u16, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some(&function) = l.weapon_usecode.get(&weapon) else { return };
        let Some(n) = l.map.npcs.get(victim).filter(|n| !n.unused) else { return };
        let call = Call { function, at: (n.cur.0, n.cur.1, n.tz), shape: n.shape, frame: n.frame, event: WEAPON_HIT, npc: Some(victim) };
        if let Some(attacker) = attacker {
            self.talk.update(cx, |t, _| t.set_oppressor(victim, attacker));
        }
        // 同一個人身上還沒跑的同一招不重複排。
        if !self.calls.iter().any(|c| c.function == function && c.event == WEAPON_HIT && c.npc == Some(victim)) {
            self.calls.push(call);
        }
    }

    /// 不傷人的彈藥打中時另外呼叫的函式（Exult `shape_info.txt` 的 `on_hit_usecode`）：蛇島的催眠箭 0x7e1。
    /// 原版只有催眠箭會這樣，其他彈藥照舊不呼叫。
    pub(super) fn ammo_hit(&mut self, victim: usize, ammo: Option<u16>, harmless: bool) {
        const SLEEP_ARROW: u16 = 568;
        const SLEEP_ARROW_USECODE: u16 = 0x7e1;
        if !harmless || ammo != Some(SLEEP_ARROW) || !self.is_si {
            return;
        }
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.get(victim).filter(|n| !n.unused) else { return };
        let call = Call { function: SLEEP_ARROW_USECODE, at: (n.cur.0, n.cur.1, n.tz), shape: n.shape, frame: n.frame, event: WEAPON_HIT, npc: Some(victim) };
        if !self.calls.iter().any(|c| c.function == call.function && c.npc == Some(victim)) {
            self.calls.push(call);
        }
    }

    /// 劇情用 `weapon` 打中了地圖上的東西：武器有 usecode 就對它跑（隔空取物靠這個，Exult 事件 4）。
    fn object_struck(&mut self, at: (u16, u16, u8), shape: u16, weapon: u16) {
        let Ok(l) = &self.data else { return };
        let Some(&function) = l.weapon_usecode.get(&weapon) else { return };
        let here = |o: &&rexult_data::map::FixedObject| o.kind != ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == (at.0, at.1, at.2, shape);
        let Some(o) = l.map.objects.iter().flatten().find(here) else { return };
        self.calls.push(Call { function, at, shape, frame: o.frame, event: WEAPON_HIT, npc: None });
    }

    /// script 的 `hit`：扣血，撐不住的倒下或死亡（Exult `reduce_health`）。
    fn script_hit(&mut self, num: usize, hps: i64, kind: i64, cx: &mut Context<Self>) {
        let Ok(l) = &mut self.data else { return };
        let Some(n) = l.map.npcs.get_mut(num).filter(|n| !n.unused && n.shape != 0 && !n.is_dying()) else { return };
        let kind = kind.clamp(0, 255) as u8;
        if hps > 0 && rexult_data::combat::weak_to(l.monsters.get(&n.shape), kind) {
            self.rt.seared.insert(num);
        }
        let hps = rexult_data::combat::resisted(l.monsters.get(&n.shape), hps, kind);
        // Exult 把生命值最低壓在 −50。
        n.lose_health(hps.min(n.props[3] + 50));
        let (left, dying) = (n.props[3], n.is_dying());
        self.wounded(num, hps, kind);
        if num == 0 {
            self.status = if left <= 0 { "你昏倒了".into() } else { format!("你受到 {hps} 點傷害（剩 {left}）").into() };
        } else if dying {
            self.bury(num, cx);
        }
        self.dirty = true;
    }

    fn advance_scripts(&mut self, cx: &mut Context<Self>) {
        let mut fx = Effects::default();
        let weather_now = self.weather.0 as i64;
        let Ok(l) = &mut self.data else { return };
        for r in &mut self.scripts {
            r.wait = r.wait.saturating_sub(1);
            if r.wait > 0 {
                continue;
            }
            let Running { target, script, wait } = r;
            let mut w = World { l, inv: &mut self.inventory, target, fx: &mut fx, weather_now };
            *wait = script.step(&mut w, false);
        }
        self.scripts.retain(|r| !r.script.done());
        if fx.doors {
            self.closed_doors = l.map.closed_door_tiles(&l.infos);
        }
        if fx.changed {
            l.map.sync_npc_objects();
            self.dirty = true;
        }
        if let Some(num) = fx.sfx {
            self.music.sfx(num);
        }
        if let Some(track) = fx.speech.and_then(|t| usize::try_from(t).ok()) {
            self.music.speak(track);
        }
        if let Some((t, rep)) = fx.music {
            self.music.play(t, rep);
        }
        for n in std::mem::take(&mut fx.attacks) {
            self.usecode_attack(n, cx);
        }
        if let Some(w) = fx.weather {
            self.weather = (w.clamp(0, 6) as u8, 15);
            self.dirty = true;
        }
        for (at, text) in fx.labels {
            self.add_label(at, text);
        }
        for c in &mut fx.calls {
            if self.rt.telekinesis == Some(c.function) {
                (c.event, self.rt.telekinesis) = (1, None);
            }
        }
        self.calls.append(&mut fx.calls);
        self.item_calls.append(&mut fx.item_calls);
        for (list, at) in fx.taken {
            fix_open(&mut self.open, &list, at);
        }
        if let Ok(l) = &mut self.data {
            for i in fx.gone_eggs {
                l.map.remove_egg(i);
                self.rt.traps.retain(|t| t.egg != i);
            }
            for n in fx.gone_npcs {
                l.map.remove_npc(n, n >= l.base_npcs);
                self.dirty = true;
            }
        }
        for (n, hps, kind) in fx.hits {
            self.script_hit(n, hps, kind, cx);
        }
        for (at, shape, hps, kind) in fx.wounds {
            self.wound_object(at, shape, hps, kind);
        }
        for (at, shape, frame, criteria, distance) in fx.set_eggs {
            let Ok(l) = &mut self.data else { break };
            l.map.set_egg(at, shape, frame, criteria, distance, &l.infos);
        }
        for (at, shape, frame) in fx.eggs {
            let Ok(l) = &mut self.data else { break };
            let rng = &mut self.rng;
            let events = l.map.activate_egg(at, shape, frame, || {
                *rng ^= *rng << 13;
                *rng ^= *rng >> 7;
                *rng ^= *rng << 17;
                (*rng % 100) as u8 + 1
            });
            if !events.is_empty() {
                self.apply_egg_events(events, cx);
            }
        }
        self.mark_scripted();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARROT: Target = Target::Obj { x: 1, y: 2, z: 0, shape: 675 };

    fn say(target: Target, text: &str, delay: u64) -> (Target, Option<(Vec<Cell>, u64)>) {
        (target, Some((vec![Cell::Int(0x23), Cell::Int(0x52), Cell::Str(text.into())], delay)))
    }

    fn four_lines() -> Batch {
        ["a", "b", "c", "d"].iter().enumerate().map(|(i, t)| say(PARROT, t, 1 + 16 * i as u64)).collect()
    }

    #[test]
    fn scripts_and_calls_follow_a_moved_object() {
        let gate = Target::Obj { x: 791, y: 2745, z: 0, shape: 271 };
        let mut scripts = vec![Running { target: gate, script: Script::new(Vec::new()), wait: 0 }];
        let mut calls = vec![Call { function: 1543, at: (791, 2745, 0), shape: 271, frame: 0, event: 2, npc: None }];
        retarget(&mut scripts, &mut calls, &mut [], &[((791, 2745, 0, 271), (791, 2745, 1, 271)), ((791, 2745, 1, 271), (0, 0, 0, 1))]);
        assert_eq!(scripts.first().and_then(Running::object_at), Some((791, 2745, 1)));
        assert_eq!(calls.first().map(|c| c.at), Some((791, 2745, 1)));
    }

    #[test]
    fn repeated_use_replaces_pending_speech() {
        let mut scripts = Vec::new();
        enqueue(&mut scripts, four_lines(), false);
        enqueue(&mut scripts, four_lines(), false);
        assert_eq!(scripts.len(), 4);
    }

    #[test]
    fn halt_in_the_same_batch_keeps_new_lines() {
        let mut scripts = Vec::new();
        enqueue(&mut scripts, vec![(Target::Npc(3), Some((vec![Cell::Int(0x61)], 1))), say(Target::Npc(4), "舊", 1)], false);
        enqueue(&mut scripts, vec![(Target::Npc(3), None), say(PARROT, "一", 1), say(PARROT, "二", 2)], false);
        assert_eq!(scripts.iter().filter(|r| r.target == PARROT).count(), 2);
    }

    #[test]
    fn other_scripts_and_chained_calls_are_kept() {
        let mut scripts = Vec::new();
        let action = (PARROT, Some((vec![Cell::Int(0x23), Cell::Int(0x61)], 1)));
        enqueue(&mut scripts, vec![action, say(PARROT, "一", 1)], false);
        enqueue(&mut scripts, vec![say(PARROT, "二", 1)], true);
        assert_eq!(scripts.len(), 3);
        enqueue(&mut scripts, vec![say(PARROT, "三", 1)], false);
        assert_eq!(scripts.len(), 2);
    }

    #[test]
    fn a_distant_script_does_not_count_as_running() {
        let at = |wait| Running { target: Target::Npc(0), script: Script::new(Vec::new()), wait };
        assert!(at(SOON).imminent());
        assert!(!at(SOON + 1).imminent());
        let mut timer = at(1);
        assert!(timer.in_story());
        timer.target = Target::Carried(Carried { root: Root::Inv, shape: 701, frame: 0, quality: 50 });
        assert!(!timer.in_story() && !timer.imminent());
    }
}
