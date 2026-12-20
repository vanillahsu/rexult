//! 存檔：把遊戲進行中會變的東西寫成一個小型二進位檔（開頭 `RXSV2`，TLV 區段格式；讀取時向下相容 `RXSV1`），與原版存檔格式無關。
//! 內容：遊戲時間、主角位置與面向、背包、usecode 全域旗標與 NPC 旗標、世界物件（除 NPC 外全部）、
//! 容器內容物、蛋的已觸發狀態、天數與劇情計時器、NPC 的 id 與體溫、物品所有權、光源、戰鬥模式、音樂。讀檔時以「重新載入原始資料再覆寫」的方式還原。

use crate::map::{FixedObject, ObjKind, WorldMap};
use crate::state::Item;
use crate::{fmt_err, Result};

/// virtue stone 的記號：（影格, 位置）。
pub type Mark = (u8, (u16, u16, u8));

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SaveData {
    /// 遊戲時鐘（分鐘）。
    pub clock: u32,
    pub avatar: (u16, u16, u8),
    pub facing: u8,
    pub inventory: Vec<(u16, u8, u16)>,
    /// 背包的完整內容（含袋子裡面）；舊存檔沒有，改用 `inventory`。
    pub inventory_tree: Option<Vec<Item>>,
    pub gflags: Vec<u8>,
    pub npc_flags: Vec<u64>,
    pub objects: Vec<FixedObject>,
    pub contents: Vec<(crate::map::ContainerKey, Vec<Item>)>,
    pub eggs_hatched: Vec<bool>,
    /// 穿戴狀態（欄位, shape）；舊存檔沒有這一段，就是 `None`。
    pub worn: Option<Vec<(u8, u16)>>,
    /// 存活的怪物；舊存檔沒有這一段。
    pub monsters: Option<Vec<SavedMonster>>,
    /// 天氣（種類, 剩餘分鐘）；舊存檔沒有。
    pub weather: Option<(u8, u32)>,
    /// 選過攻擊方式的 NPC：`(編號, 方式)`。舊存檔沒有。
    pub attack_modes: Option<Vec<(u16, u8)>>,
    /// 各 NPC 的隨身物品（NPC 編號, 物品）；舊存檔沒有。
    pub npc_items: Option<Vec<(u16, Vec<Item>)>>,
    /// 世界裡的法術書內容（舊存檔沒有，沿用資料檔的）。這段和 `female` 接在 `inventory_tree`
    /// 後面，所以要有 `npc_items` 與 `inventory_tree` 才會寫出去。
    pub books: Option<Vec<(crate::map::ContainerKey, [u8; 9])>>,
    pub female: bool,
    /// 聖者的名字（接在 `female` 後面）。
    pub name: Option<String>,
    /// 原版 NPC（含聖者）的屬性：力量、生命、法力…；舊存檔沒有。接在怪物物品後面。
    pub npc_props: Option<Vec<(u16, [i64; 10])>>,
    /// 原版 NPC 的陣營，以及被 usecode 留在原地的位置；舊存檔沒有。接在 `npc_props` 後面。
    pub npc_places: Option<Vec<SavedPlace>>,
    /// 劇情換過的日程（NPC 編號, 日程）；舊存檔沒有。接在 `npc_places` 後面。
    pub npc_schedules: Option<Vec<(u16, Vec<crate::state::ScheduleEntry>)>>,
    /// 鑰匙圈上的鑰匙；舊存檔沒有。接在 `npc_schedules` 後面。
    pub keyring: Option<Vec<u16>>,
    /// 變形中的 NPC（編號, 原本 shape, 現在 shape）；舊存檔沒有。接在 `keyring` 後面。
    pub polymorphs: Option<Vec<(u16, u16, u16)>>,
    /// `save_pos` 記下的位置；接在 `polymorphs` 後面。
    pub saved_pos: Option<(u16, u16, u8)>,
    /// virtue stone 記下的位置（影格, 位置）；舊存檔沒有。接在 `polymorphs` 那段之後。
    pub marks: Option<Vec<Mark>>,
    /// 船的位置與狀態；舊存檔沒有。接在 `marks` 後面。
    pub barges: Option<Vec<crate::barge::Barge>>,
    /// 還沒播完的 script 與排隊中的 usecode 呼叫；舊存檔沒有。接在 `barges` 後面。
    pub tasks: Option<Tasks>,
    /// 舊存檔沒有。接在 `attack_modes` 後面。
    pub world: Option<WorldState>,
    /// 聖者法術書的書籤（法術編號 0–71）；舊存檔沒有。
    pub spell_bookmark: Option<u8>,
    /// 戴光環的人（NPC 編號）；舊存檔沒有。
    pub protected: Option<u16>,
    /// 筆記本；舊存檔沒有。
    pub notebook: Option<Vec<crate::notebook::Note>>,
}

/// 世界與劇情的其他狀態。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldState {
    pub day: u32,
    /// 劇情計時器（編號, 起算的遊戲小時）。
    pub timers: Vec<(i64, i64)>,
    /// 原版 NPC 的（編號, id, 體溫）。
    pub ids: Vec<(u16, i64, i64)>,
    /// 地上屬於別人的物品。
    pub owned: Vec<crate::map::ContainerKey>,
    pub light: u32,
    pub ambient: bool,
    pub combat: bool,
    /// 正在播的曲子和是否重複。
    pub music: Option<(u16, bool)>,
    /// 改過的蛋：`(索引, 啟動條件, 範圍)`。
    pub eggs: Vec<(u32, u8, u8)>,
    /// 隊友收在包裡不穿的東西（NPC 編號, 清單中的位置）。
    pub stowed: Vec<(u16, u16)>,
    /// 正在跟人打的原版 NPC：`(編號, 對手的索引)`。
    pub foes: Vec<(u16, u16)>,
    /// 改過的蛋的 `(索引, data1, 旗標)`：usecode 拿 quality（data1 低位元組）數次數，也會把蛋移除。
    /// 旗標 bit 0 是 `once`，bit 1 是 `removed`。
    pub egg_data: Vec<(u32, u16, u8)>,
}

/// 進行中的事。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tasks {
    pub scripts: Vec<SavedScript>,
    pub calls: Vec<SavedCall>,
}

/// script 作用的對象。怪物的編號是讀檔後的編號。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedTarget {
    Npc(u32),
    Obj {
        pos: (u16, u16, u8),
        shape: u16,
    },
    Virtual {
        pos: (u16, u16, u8),
        shape: u16,
        frame: u8,
    },
    /// 身上或容器裡的物品。
    Carried {
        owner: SavedOwner,
        shape: u16,
        frame: u8,
        quality: u8,
    },
}

/// 物品清單的主人。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedOwner {
    /// 聖者的背包。
    Avatar,
    Npc(u32),
    Container {
        pos: (u16, u16, u8),
        shape: u16,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedScript {
    pub target: SavedTarget,
    pub wait: u32,
    pub ip: u32,
    pub no_halt: bool,
    pub must_finish: bool,
    pub ops: Vec<crate::script::Cell>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedCall {
    pub function: u16,
    pub at: (u16, u16, u8),
    pub shape: u16,
    pub frame: u8,
    pub event: u8,
    pub npc: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedPlace {
    pub num: u16,
    pub pos: (u16, u16, u8),
    pub kind: u8,
    pub alignment: u8,
    pub held: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedMonster {
    pub shape: u16,
    pub frame: u8,
    pub pos: (u16, u16, u8),
    pub alignment: u8,
    pub hp: i32,
    /// 身上的東西（寫在存檔後段；舊存檔沒有）。
    pub items: Vec<Item>,
    /// 行程編號（寫在存檔最後面；舊存檔沒有，當成 0）。
    pub activity: u8,
}

struct W(Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend(v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend(v.to_le_bytes());
    }
}

fn write_world(w: &mut W, s: &WorldState) {
    w.u8(1);
    w.u32(s.day);
    w.u32(s.timers.len() as u32);
    for &(id, at) in &s.timers {
        w.u64(id as u64);
        w.u64(at as u64);
    }
    w.u32(s.ids.len() as u32);
    for &(num, ident, temperature) in &s.ids {
        w.u16(num);
        w.u64(ident as u64);
        w.u64(temperature as u64);
    }
    w.u32(s.owned.len() as u32);
    for &(x, y, z, shape) in &s.owned {
        w.u16(x);
        w.u16(y);
        w.u8(z);
        w.u16(shape);
    }
    w.u32(s.light);
    w.u8(u8::from(s.ambient));
    w.u8(u8::from(s.combat));
    let (track, repeat) = s.music.unwrap_or((u16::MAX, false));
    w.u16(track);
    w.u8(u8::from(repeat));
    w.u32(s.eggs.len() as u32);
    for &(egg, criteria, distance) in &s.eggs {
        w.u32(egg);
        w.u8(criteria);
        w.u8(distance);
    }
    w.u32(s.stowed.len() as u32);
    for &(num, at) in &s.stowed {
        w.u16(num);
        w.u16(at);
    }
    w.u32(s.foes.len() as u32);
    for &(num, foe) in &s.foes {
        w.u16(num);
        w.u16(foe);
    }
    w.u32(s.egg_data.len() as u32);
    for &(egg, data1, flags) in &s.egg_data {
        w.u32(egg);
        w.u16(data1);
        w.u8(flags);
    }
}

fn read_world(r: &mut R) -> Option<WorldState> {
    if r.u8()? != 1 {
        return None;
    }
    let mut s = WorldState { day: r.u32()?, ..Default::default() };
    for _ in 0..r.u32()? {
        s.timers.push((r.u64()? as i64, r.u64()? as i64));
    }
    for _ in 0..r.u32()? {
        s.ids.push((r.u16()?, r.u64()? as i64, r.u64()? as i64));
    }
    for _ in 0..r.u32()? {
        s.owned.push((r.u16()?, r.u16()?, r.u8()?, r.u16()?));
    }
    s.light = r.u32()?;
    s.ambient = r.u8()? != 0;
    s.combat = r.u8()? != 0;
    let (track, repeat) = (r.u16()?, r.u8()? != 0);
    s.music = (track != u16::MAX).then_some((track, repeat));
    // 舊存檔到這裡就結束。
    for _ in 0..r.u32().unwrap_or(0) {
        s.eggs.push((r.u32()?, r.u8()?, r.u8()?));
    }
    for _ in 0..r.u32().unwrap_or(0) {
        s.stowed.push((r.u16()?, r.u16()?));
    }
    // 舊版寫到這裡為止。
    let Some(n) = r.u32() else { return Some(s) };
    for _ in 0..n {
        s.foes.push((r.u16()?, r.u16()?));
    }
    // 舊版寫到這裡為止。
    for _ in 0..r.u32().unwrap_or(0) {
        s.egg_data.push((r.u32()?, r.u16()?, r.u8()?));
    }
    Some(s)
}

struct R<'a>(&'a [u8], usize);
impl R<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.1.checked_add(n)?;
        let s = self.0.get(self.1..end)?;
        self.1 = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8).and_then(|b| b.first_chunk().map(|a| u64::from_le_bytes(*a)))
    }
}

fn write_pos(w: &mut W, (x, y, z): (u16, u16, u8)) {
    w.u16(x);
    w.u16(y);
    w.u8(z);
}

fn read_pos(r: &mut R) -> Option<(u16, u16, u8)> {
    Some((r.u16()?, r.u16()?, r.u8()?))
}

fn write_tasks(w: &mut W, tasks: &Tasks) {
    use crate::script::Cell;
    w.u32(tasks.scripts.len() as u32);
    for s in &tasks.scripts {
        match s.target {
            SavedTarget::Npc(n) => {
                w.u8(0);
                w.u32(n);
            }
            SavedTarget::Obj { pos, shape } => {
                w.u8(1);
                write_pos(w, pos);
                w.u16(shape);
            }
            SavedTarget::Virtual { pos, shape, frame } => {
                w.u8(2);
                write_pos(w, pos);
                w.u16(shape);
                w.u8(frame);
            }
            SavedTarget::Carried { owner, shape, frame, quality } => {
                w.u8(3);
                match owner {
                    SavedOwner::Avatar => w.u8(0),
                    SavedOwner::Npc(num) => {
                        w.u8(1);
                        w.u32(num);
                    }
                    SavedOwner::Container { pos, shape } => {
                        w.u8(2);
                        write_pos(w, pos);
                        w.u16(shape);
                    }
                }
                w.u16(shape);
                w.u8(frame);
                w.u8(quality);
            }
        }
        w.u32(s.wait);
        w.u32(s.ip);
        w.u8(u8::from(s.no_halt) | u8::from(s.must_finish) << 1);
        w.u32(s.ops.len() as u32);
        for c in &s.ops {
            match c {
                Cell::Int(v) => {
                    w.u8(0);
                    w.u64(*v as u64);
                }
                Cell::Str(t) => {
                    w.u8(1);
                    w.u32(t.len() as u32);
                    w.0.extend(t.as_bytes());
                }
            }
        }
    }
    w.u32(tasks.calls.len() as u32);
    for c in &tasks.calls {
        w.u16(c.function);
        write_pos(w, c.at);
        w.u16(c.shape);
        w.u8(c.frame);
        w.u8(c.event);
        w.u32(c.npc.unwrap_or(u32::MAX));
    }
}

fn read_tasks(r: &mut R) -> Option<Tasks> {
    use crate::script::Cell;
    let mut tasks = Tasks::default();
    for _ in 0..r.u32()? {
        let target = match r.u8()? {
            0 => SavedTarget::Npc(r.u32()?),
            1 => SavedTarget::Obj { pos: read_pos(r)?, shape: r.u16()? },
            2 => SavedTarget::Virtual { pos: read_pos(r)?, shape: r.u16()?, frame: r.u8()? },
            3 => {
                let owner = match r.u8()? {
                    0 => SavedOwner::Avatar,
                    1 => SavedOwner::Npc(r.u32()?),
                    2 => SavedOwner::Container { pos: read_pos(r)?, shape: r.u16()? },
                    _ => return None,
                };
                SavedTarget::Carried { owner, shape: r.u16()?, frame: r.u8()?, quality: r.u8()? }
            }
            _ => return None,
        };
        let (wait, ip, flags) = (r.u32()?, r.u32()?, r.u8()?);
        let mut ops = Vec::new();
        for _ in 0..r.u32()? {
            ops.push(match r.u8()? {
                0 => Cell::Int(r.u64()? as i64),
                _ => {
                    let n = r.u32()? as usize;
                    Cell::Str(String::from_utf8_lossy(r.take(n)?).into_owned())
                }
            });
        }
        tasks.scripts.push(SavedScript { target, wait, ip, no_halt: flags & 1 != 0, must_finish: flags & 2 != 0, ops });
    }
    for _ in 0..r.u32()? {
        let (function, at, shape, frame, event, npc) = (r.u16()?, read_pos(r)?, r.u16()?, r.u8()?, r.u8()?, r.u32()?);
        tasks.calls.push(SavedCall { function, at, shape, frame, event, npc: (npc != u32::MAX).then_some(npc) });
    }
    Some(tasks)
}

fn write_items(w: &mut W, items: &[Item]) {
    w.u32(items.len() as u32);
    for it in items {
        // shape 編號小於 0x400，最高位元拿來表示後面跟著法術書內容（舊存檔沒有）。
        // shape 編號遠小於 0x1000：高四位元表示有沒有法術圈、quality、是不是別人的、視窗裡的位置。
        w.u16(it.shape | if it.circles.is_some() { 0x8000 } else { 0 } | if it.quality != 0 { 0x4000 } else { 0 } | if it.owned { 0x2000 } else { 0 } | if it.pos.is_some() { 0x1000 } else { 0 });
        w.u8(it.frame);
        w.u16(it.quantity);
        if let Some(c) = it.circles {
            w.0.extend(c);
        }
        if it.quality != 0 {
            w.u8(it.quality);
        }
        if let Some((x, y)) = it.pos {
            w.u8(x);
            w.u8(y);
        }
        write_items(w, &it.children);
    }
}

fn read_items(r: &mut R, depth: usize) -> Option<Vec<Item>> {
    let n = r.u32()? as usize;
    if n > 100_000 || depth > 16 {
        return None;
    }
    let rem = r.0.len().saturating_sub(r.1);
    let mut v = Vec::with_capacity(n.min(rem / 9));
    for _ in 0..n {
        let (shape, frame, quantity) = (r.u16()?, r.u8()?, r.u16()?);
        let circles = if shape & 0x8000 != 0 { Some(r.take(9)?.try_into().ok()?) } else { None };
        let quality = if shape & 0x4000 != 0 { r.u8()? } else { 0 };
        let pos = if shape & 0x1000 != 0 { Some((r.u8()?, r.u8()?)) } else { None };
        v.push(Item { shape: shape & 0x0fff, frame, quantity, children: read_items(r, depth + 1)?, circles, quality, owned: shape & 0x2000 != 0, stowed: false, pos });
    }
    Some(v)
}

impl SaveData {
    /// 從目前世界擷取（世界物件、容器、蛋）。其餘欄位由呼叫端填。
    pub fn capture_world(&mut self, map: &WorldMap) {
        self.objects = map.objects.iter().flatten().filter(|o| o.kind != ObjKind::Npc).copied().collect();
        self.contents = map.contents.iter().map(|(k, v)| (*k, v.clone())).collect();
        self.contents.sort_by_key(|(k, _)| *k);
        let mut books: Vec<_> = map.books.iter().map(|(k, v)| (*k, *v)).collect();
        books.sort_by_key(|(k, _)| *k);
        self.books = Some(books);
        self.eggs_hatched = map.eggs.iter().map(|e| e.hatched).collect();
        if let Some(world) = &mut self.world {
            world.owned = map.owned.iter().copied().collect();
            world.owned.sort_unstable();
            world.eggs = map.eggs.iter().enumerate().filter(|(_, e)| e.changed).map(|(i, e)| (i as u32, e.criteria, e.distance)).collect();
            world.egg_data = map.eggs.iter().enumerate().filter(|(_, e)| e.changed).map(|(i, e)| (i as u32, e.data1, u8::from(e.once) | u8::from(e.removed) << 1)).collect();
        }
    }

    /// 套用到剛載入原始資料的世界：換掉所有非 NPC 物件，還原容器與蛋。
    pub fn apply_world(&self, map: &mut WorldMap) {
        for list in &mut map.objects {
            list.retain(|o| o.kind == ObjKind::Npc);
        }
        for o in &self.objects {
            let (cx, cy) = (o.tx as usize / 16, o.ty as usize / 16);
            if cx < 192 && cy < 192 {
                map.objects[cy * 192 + cx].push(*o);
            }
        }
        map.contents = self.contents.iter().cloned().collect();
        if let Some(books) = &self.books {
            map.books = books.iter().copied().collect();
        }
        if let Some(world) = &self.world {
            map.owned = world.owned.iter().copied().collect();
        }
        for (e, &h) in map.eggs.iter_mut().zip(&self.eggs_hatched) {
            // 陷阱讀檔後要能再啟動（和從地圖讀入時一樣）。
            e.hatched = h && e.kind != 6;
        }
        for &(i, criteria, distance) in self.world.iter().flat_map(|w| &w.eggs) {
            if let Some(e) = map.eggs.get_mut(i as usize) {
                (e.criteria, e.distance, e.changed) = (criteria, distance, true);
            }
        }
        for &(i, data1, flags) in self.world.iter().flat_map(|w| &w.egg_data) {
            if let Some(e) = map.eggs.get_mut(i as usize) {
                (e.data1, e.once, e.removed, e.changed) = (data1, flags & 1 != 0, flags & 2 != 0, true);
            }
        }
    }
}

const TAG_CORE: u16 = 0x0001;
const TAG_WORN: u16 = 0x0002;
const TAG_MONSTERS: u16 = 0x0003;
const TAG_WEATHER: u16 = 0x0004;
const TAG_NPC_ITEMS: u16 = 0x0005;
const TAG_INVENTORY_TREE: u16 = 0x0006;
const TAG_BOOKS: u16 = 0x0007;
const TAG_NAME: u16 = 0x0008;
const TAG_NPC_PROPS: u16 = 0x0009;
const TAG_NPC_PLACES: u16 = 0x000a;
const TAG_NPC_SCHEDULES: u16 = 0x000b;
const TAG_KEYRING: u16 = 0x000c;
const TAG_POLYMORPHS: u16 = 0x000d;
const TAG_SAVED_POS: u16 = 0x000e;
const TAG_MARKS: u16 = 0x000f;
const TAG_BARGES: u16 = 0x0010;
const TAG_TASKS: u16 = 0x0011;
const TAG_ATTACK_MODES: u16 = 0x0012;
const TAG_WORLD: u16 = 0x0013;
const TAG_BOOKMARK: u16 = 0x0014;
const TAG_NOTEBOOK: u16 = 0x0015;
const TAG_PROTECTED: u16 = 0x0016;

fn write_section(out: &mut Vec<u8>, tag: u16, f: impl FnOnce(&mut W)) {
    let mut body = W(Vec::new());
    f(&mut body);
    out.extend(tag.to_le_bytes());
    out.extend((body.0.len() as u32).to_le_bytes());
    out.extend(body.0);
}

fn write_core(w: &mut W, s: &SaveData) {
    w.u32(s.clock);
    w.u16(s.avatar.0);
    w.u16(s.avatar.1);
    w.u8(s.avatar.2);
    w.u8(s.facing);
    w.u8(u8::from(s.female));
    w.u32(s.inventory.len() as u32);
    for &(sh, f, q) in &s.inventory {
        w.u16(sh);
        w.u8(f);
        w.u16(q);
    }
    w.u32(s.gflags.len() as u32);
    w.0.extend(&s.gflags);
    w.u32(s.npc_flags.len() as u32);
    for &f in &s.npc_flags {
        w.u64(f);
    }
    w.u32(s.objects.len() as u32);
    for o in &s.objects {
        // 3 = 暫時的鬆散物件。
        w.u8(match o.kind {
            ObjKind::Fixed => 0,
            ObjKind::Loose if o.temporary => 3,
            ObjKind::Loose => 1,
            ObjKind::Npc => 2,
        });
        w.u16(o.tx);
        w.u16(o.ty);
        w.u8(o.tz);
        w.u16(o.shape);
        w.u8(o.frame);
        w.u8(o.quality);
    }
    w.u32(s.contents.len() as u32);
    for ((x, y, z, sh), items) in &s.contents {
        w.u16(*x);
        w.u16(*y);
        w.u8(*z);
        w.u16(*sh);
        write_items(w, items);
    }
    w.u32(s.eggs_hatched.len() as u32);
    for &h in &s.eggs_hatched {
        w.u8(u8::from(h));
    }
}

fn read_core(r: &mut R, s: &mut SaveData) -> Option<()> {
    s.clock = r.u32()?;
    s.avatar = (r.u16()?, r.u16()?, r.u8()?);
    s.facing = r.u8()?;
    s.female = r.u8()? != 0;
    for _ in 0..r.u32()? {
        s.inventory.push((r.u16()?, r.u8()?, r.u16()?));
    }
    let n = r.u32()? as usize;
    s.gflags = r.take(n)?.to_vec();
    for _ in 0..r.u32()? {
        s.npc_flags.push(r.u64()?);
    }
    let n = r.u32()? as usize;
    if n > 2_000_000 {
        return None;
    }
    let rem = r.0.len().saturating_sub(r.1);
    s.objects.reserve(n.min(rem / 10));
    for _ in 0..n {
        let tag = r.u8()?;
        let kind = match tag {
            0 => ObjKind::Fixed,
            1 | 3 => ObjKind::Loose,
            2 => ObjKind::Npc,
            _ => return None,
        };
        s.objects.push(FixedObject { kind, tx: r.u16()?, ty: r.u16()?, tz: r.u8()?, shape: r.u16()?, frame: r.u8()?, quality: r.u8()?, temporary: tag == 3 });
    }
    for _ in 0..r.u32()? {
        let key = (r.u16()?, r.u16()?, r.u8()?, r.u16()?);
        s.contents.push((key, read_items(r, 0)?));
    }
    for _ in 0..r.u32()? {
        s.eggs_hatched.push(r.u8()? != 0);
    }
    Some(())
}

impl SaveData {
    /// 以 `RXSV2`（TLV 區段格式）序列化。每個可選欄位獨立編碼，互不依賴。
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = b"RXSV2".to_vec();
        write_section(&mut out, TAG_CORE, |w| write_core(w, self));
        if let Some(worn) = &self.worn {
            write_section(&mut out, TAG_WORN, |w| {
                w.u32(worn.len() as u32);
                for &(sl, s) in worn {
                    w.u8(sl);
                    w.u16(s);
                }
            });
        }
        if let Some(ms) = &self.monsters {
            write_section(&mut out, TAG_MONSTERS, |w| {
                w.u32(ms.len() as u32);
                for m in ms {
                    w.u16(m.shape);
                    w.u8(m.frame);
                    write_pos(w, m.pos);
                    w.u8(m.alignment);
                    w.u32(m.hp as u32);
                    w.u8(m.activity);
                    write_items(w, &m.items);
                }
            });
        }
        if let Some((k, m)) = self.weather {
            write_section(&mut out, TAG_WEATHER, |w| {
                w.u8(k);
                w.u32(m);
            });
        }
        if let Some(ni) = &self.npc_items {
            write_section(&mut out, TAG_NPC_ITEMS, |w| {
                w.u32(ni.len() as u32);
                for (num, items) in ni {
                    w.u16(*num);
                    write_items(w, items);
                }
            });
        }
        if let Some(tree) = &self.inventory_tree {
            write_section(&mut out, TAG_INVENTORY_TREE, |w| write_items(w, tree));
        }
        if let Some(books) = &self.books {
            write_section(&mut out, TAG_BOOKS, |w| {
                w.u32(books.len() as u32);
                for &((x, y, z, s), c) in books {
                    w.u16(x);
                    w.u16(y);
                    w.u8(z);
                    w.u16(s);
                    w.0.extend(c);
                }
            });
        }
        if let Some(name) = &self.name {
            write_section(&mut out, TAG_NAME, |w| w.0.extend(name.as_bytes()));
        }
        if let Some(props) = &self.npc_props {
            write_section(&mut out, TAG_NPC_PROPS, |w| {
                w.u32(props.len() as u32);
                for (num, p) in props {
                    w.u16(*num);
                    for &v in p {
                        w.u64(v as u64);
                    }
                }
            });
        }
        if let Some(places) = &self.npc_places {
            write_section(&mut out, TAG_NPC_PLACES, |w| {
                w.u32(places.len() as u32);
                for p in places {
                    w.u16(p.num);
                    write_pos(w, p.pos);
                    w.u8(p.kind);
                    w.u8(p.alignment);
                    w.u8(u8::from(p.held));
                }
            });
        }
        if let Some(all) = &self.npc_schedules {
            write_section(&mut out, TAG_NPC_SCHEDULES, |w| {
                w.u32(all.len() as u32);
                for (num, list) in all {
                    w.u16(*num);
                    w.u32(list.len() as u32);
                    for e in list {
                        w.u8(e.slot);
                        w.u8(e.kind);
                        w.u16(e.tx);
                        w.u16(e.ty);
                    }
                }
            });
        }
        if let Some(keys) = &self.keyring {
            write_section(&mut out, TAG_KEYRING, |w| {
                w.u32(keys.len() as u32);
                for &k in keys {
                    w.u16(k);
                }
            });
        }
        if let Some(list) = &self.polymorphs {
            write_section(&mut out, TAG_POLYMORPHS, |w| {
                w.u32(list.len() as u32);
                for &(num, original, now) in list {
                    w.u16(num);
                    w.u16(original);
                    w.u16(now);
                }
            });
        }
        if let Some(pos) = self.saved_pos {
            write_section(&mut out, TAG_SAVED_POS, |w| write_pos(w, pos));
        }
        if let Some(marks) = &self.marks {
            write_section(&mut out, TAG_MARKS, |w| {
                w.u32(marks.len() as u32);
                for &(frame, pos) in marks {
                    w.u8(frame);
                    write_pos(w, pos);
                }
            });
        }
        if let Some(barges) = &self.barges {
            write_section(&mut out, TAG_BARGES, |w| {
                w.u32(barges.len() as u32);
                for b in barges {
                    write_pos(w, b.pos);
                    w.u8(b.xtiles);
                    w.u8(b.ytiles);
                    w.u8(b.dir);
                    w.u8(u8::from(b.moving));
                }
            });
        }
        if let Some(tasks) = &self.tasks {
            write_section(&mut out, TAG_TASKS, |w| write_tasks(w, tasks));
        }
        if let Some(modes) = &self.attack_modes {
            write_section(&mut out, TAG_ATTACK_MODES, |w| {
                w.u32(modes.len() as u32);
                for &(num, mode) in modes {
                    w.u16(num);
                    w.u8(mode);
                }
            });
        }
        if let Some(world) = &self.world {
            write_section(&mut out, TAG_WORLD, |w| write_world(w, world));
        }
        if let Some(notes) = &self.notebook {
            write_section(&mut out, TAG_NOTEBOOK, |w| {
                w.u32(notes.len() as u32);
                for n in notes {
                    w.u32(n.day);
                    w.u8(n.hour);
                    w.u8(n.minute);
                    w.u16(n.at.0);
                    w.u16(n.at.1);
                    w.u16(n.flag.unwrap_or(u16::MAX));
                    w.u32(n.text.len() as u32);
                    w.0.extend(n.text.as_bytes());
                }
            });
        }
        if let Some(mark) = self.spell_bookmark {
            write_section(&mut out, TAG_BOOKMARK, |w| w.u8(mark));
        }
        if let Some(num) = self.protected {
            write_section(&mut out, TAG_PROTECTED, |w| w.u16(num));
        }
        out
    }

    /// 舊版 `RXSV1` 序列化（僅供測試驗證向下相容）。
    #[cfg(test)]
    fn to_bytes_v1(&self) -> Vec<u8> {
        let mut w = W(b"RXSV1".to_vec());
        w.u32(self.clock);
        w.u16(self.avatar.0);
        w.u16(self.avatar.1);
        w.u8(self.avatar.2);
        w.u8(self.facing);
        w.u32(self.inventory.len() as u32);
        for &(s, f, q) in &self.inventory {
            w.u16(s);
            w.u8(f);
            w.u16(q);
        }
        w.u32(self.gflags.len() as u32);
        w.0.extend(&self.gflags);
        w.u32(self.npc_flags.len() as u32);
        for &f in &self.npc_flags {
            w.u64(f);
        }
        w.u32(self.objects.len() as u32);
        for o in &self.objects {
            // 3 = 暫時的鬆散物件（舊存檔沒有）。
            w.u8(match o.kind {
                ObjKind::Fixed => 0,
                ObjKind::Loose if o.temporary => 3,
                ObjKind::Loose => 1,
                ObjKind::Npc => 2,
            });
            w.u16(o.tx);
            w.u16(o.ty);
            w.u8(o.tz);
            w.u16(o.shape);
            w.u8(o.frame);
            w.u8(o.quality);
        }
        w.u32(self.contents.len() as u32);
        for ((x, y, z, s), items) in &self.contents {
            w.u16(*x);
            w.u16(*y);
            w.u8(*z);
            w.u16(*s);
            write_items(&mut w, items);
        }
        w.u32(self.eggs_hatched.len() as u32);
        for &h in &self.eggs_hatched {
            w.u8(h as u8);
        }
        if let Some(worn) = &self.worn {
            w.u32(worn.len() as u32);
            for &(sl, s) in worn {
                w.u8(sl);
                w.u16(s);
            }
            if let Some(ms) = &self.monsters {
                w.u32(ms.len() as u32);
                for m in ms {
                    w.u16(m.shape);
                    w.u8(m.frame);
                    w.u16(m.pos.0);
                    w.u16(m.pos.1);
                    w.u8(m.pos.2);
                    w.u8(m.alignment);
                    w.u32(m.hp as u32);
                }
                if let Some((k, m)) = self.weather {
                    w.u8(k);
                    w.u32(m);
                    if let Some(ni) = &self.npc_items {
                        w.u32(ni.len() as u32);
                        for (num, items) in ni {
                            w.u16(*num);
                            write_items(&mut w, items);
                        }
                        if let Some(tree) = &self.inventory_tree {
                            write_items(&mut w, tree);
                            if let Some(books) = &self.books {
                                w.u32(books.len() as u32);
                                for ((x, y, z, s), c) in books {
                                    w.u16(*x);
                                    w.u16(*y);
                                    w.u8(*z);
                                    w.u16(*s);
                                    w.0.extend(c);
                                }
                                w.u8(self.female as u8);
                                if let Some(name) = &self.name {
                                    w.u16(name.len() as u16);
                                    w.0.extend(name.as_bytes());
                                    w.u32(ms.len() as u32);
                                    for m in ms {
                                        write_items(&mut w, &m.items);
                                    }
                                    if let Some(props) = &self.npc_props {
                                        w.u32(props.len() as u32);
                                        for (num, p) in props {
                                            w.u16(*num);
                                            for &v in p {
                                                w.u64(v as u64);
                                            }
                                        }
                                        if let Some(places) = &self.npc_places {
                                            w.u32(places.len() as u32);
                                            for p in places {
                                                w.u16(p.num);
                                                w.u16(p.pos.0);
                                                w.u16(p.pos.1);
                                                w.u8(p.pos.2);
                                                w.u8(p.kind);
                                                w.u8(p.alignment);
                                                w.u8(p.held as u8);
                                            }
                                            if let Some(all) = &self.npc_schedules {
                                                w.u32(all.len() as u32);
                                                for (num, list) in all {
                                                    w.u16(*num);
                                                    w.u16(list.len() as u16);
                                                    for e in list {
                                                        w.u8(e.slot);
                                                        w.u8(e.kind);
                                                        w.u16(e.tx);
                                                        w.u16(e.ty);
                                                    }
                                                }
                                                if let Some(keys) = &self.keyring {
                                                    w.u32(keys.len() as u32);
                                                    for &k in keys {
                                                        w.u16(k);
                                                    }
                                                    if let Some(list) = &self.polymorphs {
                                                        w.u32(list.len() as u32);
                                                        for &(num, original, now) in list {
                                                            w.u16(num);
                                                            w.u16(original);
                                                            w.u16(now);
                                                        }
                                                        let pos = self.saved_pos.unwrap_or((u16::MAX, 0, 0));
                                                        w.u16(pos.0);
                                                        w.u16(pos.1);
                                                        w.u8(pos.2);
                                                        if let Some(marks) = &self.marks {
                                                            w.u32(marks.len() as u32);
                                                            for &(frame, (x, y, z)) in marks {
                                                                w.u8(frame);
                                                                w.u16(x);
                                                                w.u16(y);
                                                                w.u8(z);
                                                            }
                                                            if let Some(barges) = &self.barges {
                                                                w.u32(barges.len() as u32);
                                                                for b in barges {
                                                                    w.u16(b.pos.0);
                                                                    w.u16(b.pos.1);
                                                                    w.u8(b.pos.2);
                                                                    w.u8(b.xtiles);
                                                                    w.u8(b.ytiles);
                                                                    w.u8(b.dir);
                                                                    w.u8(u8::from(b.moving));
                                                                }
                                                                if let Some(tasks) = &self.tasks {
                                                                    write_tasks(&mut w, tasks);
                                                                    w.u32(ms.len() as u32);
                                                                    for m in ms {
                                                                        w.u8(m.activity);
                                                                    }
                                                                    if let Some(modes) = &self.attack_modes {
                                                                        w.u32(modes.len() as u32);
                                                                        for &(num, mode) in modes {
                                                                            w.u16(num);
                                                                            w.u8(mode);
                                                                        }
                                                                        if let Some(world) = &self.world {
                                                                            write_world(&mut w, world);
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        w.0
    }

    pub fn from_bytes(b: &[u8]) -> Result<Self> {
        if b.starts_with(b"RXSV2") {
            return Self::from_bytes_v2(b);
        }
        if b.starts_with(b"RXSV1") {
            return Self::from_bytes_v1(b);
        }
        fmt_err("存檔", "不支援的存檔標頭")
    }

    fn from_bytes_v2(b: &[u8]) -> Result<Self> {
        let mut outer = R(b, 5);
        let mut s = SaveData::default();
        let mut saw_core = false;
        while outer.1 < outer.0.len() {
            let at = outer.1;
            let (Some(tag), Some(len)) = (outer.u16(), outer.u32()) else {
                return Err(crate::Error::Format { what: "存檔", detail: format!("區段標頭被截斷（位移 {at}）") });
            };
            let Some(payload) = outer.take(len as usize) else {
                return Err(crate::Error::Format { what: "存檔", detail: format!("區段 {tag:#06x} 長度 {len} 超出檔案範圍（位移 {at}）") });
            };
            let mut r = R(payload, 0);
            let ok = match tag {
                TAG_CORE => {
                    saw_core = true;
                    read_core(&mut r, &mut s)
                }
                TAG_WORN => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push((r.u8()?, r.u16()?));
                    }
                    s.worn = Some(v);
                    Some(())
                })(),
                TAG_MONSTERS => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push(SavedMonster { shape: r.u16()?, frame: r.u8()?, pos: read_pos(&mut r)?, alignment: r.u8()?, hp: r.u32()? as i32, activity: r.u8()?, items: read_items(&mut r, 0)? });
                    }
                    s.monsters = Some(v);
                    Some(())
                })(),
                TAG_WEATHER => (|| {
                    s.weather = Some((r.u8()?, r.u32()?));
                    Some(())
                })(),
                TAG_NPC_ITEMS => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push((r.u16()?, read_items(&mut r, 0)?));
                    }
                    s.npc_items = Some(v);
                    Some(())
                })(),
                TAG_INVENTORY_TREE => read_items(&mut r, 0).map(|t| s.inventory_tree = Some(t)),
                TAG_BOOKS => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push(((r.u16()?, r.u16()?, r.u8()?, r.u16()?), r.take(9)?.try_into().ok()?));
                    }
                    s.books = Some(v);
                    Some(())
                })(),
                TAG_NAME => {
                    s.name = Some(String::from_utf8_lossy(payload).into_owned());
                    Some(())
                }
                TAG_NPC_PROPS => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        let num = r.u16()?;
                        let mut p = [0i64; 10];
                        for x in &mut p {
                            *x = r.u64()? as i64;
                        }
                        v.push((num, p));
                    }
                    s.npc_props = Some(v);
                    Some(())
                })(),
                TAG_NPC_PLACES => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push(SavedPlace { num: r.u16()?, pos: read_pos(&mut r)?, kind: r.u8()?, alignment: r.u8()?, held: r.u8()? != 0 });
                    }
                    s.npc_places = Some(v);
                    Some(())
                })(),
                TAG_NPC_SCHEDULES => (|| {
                    let mut all = Vec::new();
                    for _ in 0..r.u32()? {
                        let num = r.u16()?;
                        let mut list = Vec::new();
                        for _ in 0..r.u32()? {
                            list.push(crate::state::ScheduleEntry { slot: r.u8()?, kind: r.u8()?, tx: r.u16()?, ty: r.u16()? });
                        }
                        all.push((num, list));
                    }
                    s.npc_schedules = Some(all);
                    Some(())
                })(),
                TAG_KEYRING => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push(r.u16()?);
                    }
                    s.keyring = Some(v);
                    Some(())
                })(),
                TAG_POLYMORPHS => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push((r.u16()?, r.u16()?, r.u16()?));
                    }
                    s.polymorphs = Some(v);
                    Some(())
                })(),
                TAG_SAVED_POS => read_pos(&mut r).map(|p| s.saved_pos = Some(p)),
                TAG_MARKS => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push((r.u8()?, read_pos(&mut r)?));
                    }
                    s.marks = Some(v);
                    Some(())
                })(),
                TAG_BARGES => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push(crate::barge::Barge { pos: read_pos(&mut r)?, xtiles: r.u8()?, ytiles: r.u8()?, dir: r.u8()?, moving: r.u8()? != 0 });
                    }
                    s.barges = Some(v);
                    Some(())
                })(),
                TAG_TASKS => read_tasks(&mut r).map(|t| s.tasks = Some(t)),
                TAG_ATTACK_MODES => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        v.push((r.u16()?, r.u8()?));
                    }
                    s.attack_modes = Some(v);
                    Some(())
                })(),
                TAG_WORLD => read_world(&mut r).map(|w| s.world = Some(w)),
                TAG_NOTEBOOK => (|| {
                    let mut v = Vec::new();
                    for _ in 0..r.u32()? {
                        let (day, hour, minute, at, flag) = (r.u32()?, r.u8()?, r.u8()?, (r.u16()?, r.u16()?), r.u16()?);
                        let len = r.u32()? as usize;
                        let text = String::from_utf8_lossy(r.take(len)?).into_owned();
                        v.push(crate::notebook::Note { day, hour, minute, at, flag: Some(flag).filter(|&f| f != u16::MAX), text });
                    }
                    s.notebook = Some(v);
                    Some(())
                })(),
                TAG_PROTECTED => r.u16().map(|n| s.protected = Some(n)),
                TAG_BOOKMARK => r.u8().map(|m| s.spell_bookmark = Some(m).filter(|&m| m < 72)),
                // 不認識的區段依長度略過，保留向前相容。
                _ => Some(()),
            };
            if ok.is_none() {
                return Err(crate::Error::Format { what: "存檔", detail: format!("區段 {tag:#06x} 格式錯誤或被截斷（位移 {at}）") });
            }
        }
        if !saw_core {
            return fmt_err("存檔", "缺少核心區段");
        }
        Ok(s)
    }

    fn from_bytes_v1(b: &[u8]) -> Result<Self> {
        let mut r = R(b, 5);
        let parse = |r: &mut R| -> Option<SaveData> {
            let mut s = SaveData { clock: r.u32()?, avatar: (r.u16()?, r.u16()?, r.u8()?), facing: r.u8()?, ..Default::default() };
            for _ in 0..r.u32()? {
                s.inventory.push((r.u16()?, r.u8()?, r.u16()?));
            }
            let n = r.u32()? as usize;
            s.gflags = r.take(n)?.to_vec();
            for _ in 0..r.u32()? {
                s.npc_flags.push(r.u64()?);
            }
            let n = r.u32()? as usize;
            if n > 2_000_000 {
                return None;
            }
            let rem = r.0.len().saturating_sub(r.1);
            s.objects.reserve(n.min(rem / 10));
            for _ in 0..n {
                let tag = r.u8()?;
                let kind = match tag {
                    0 => ObjKind::Fixed,
                    1 | 3 => ObjKind::Loose,
                    2 => ObjKind::Npc,
                    _ => return None,
                };
                s.objects.push(FixedObject { kind, tx: r.u16()?, ty: r.u16()?, tz: r.u8()?, shape: r.u16()?, frame: r.u8()?, quality: r.u8()?, temporary: tag == 3 });
            }
            for _ in 0..r.u32()? {
                let key = (r.u16()?, r.u16()?, r.u8()?, r.u16()?);
                s.contents.push((key, read_items(r, 0)?));
            }
            for _ in 0..r.u32()? {
                s.eggs_hatched.push(r.u8()? != 0);
            }
            if let Some(n) = r.u32() {
                let mut worn = Vec::new();
                for _ in 0..n {
                    worn.push((r.u8()?, r.u16()?));
                }
                s.worn = Some(worn);
                if let Some(n) = r.u32() {
                    let mut ms = Vec::new();
                    for _ in 0..n {
                        ms.push(SavedMonster { shape: r.u16()?, frame: r.u8()?, pos: (r.u16()?, r.u16()?, r.u8()?), alignment: r.u8()?, hp: r.u32()? as i32, items: Vec::new(), activity: 0 });
                    }
                    s.monsters = Some(ms);
                    if let Some(k) = r.u8() {
                        s.weather = Some((k, r.u32()?));
                        if let Some(n) = r.u32() {
                            let mut ni = Vec::new();
                            for _ in 0..n {
                                ni.push((r.u16()?, read_items(r, 0)?));
                            }
                            s.npc_items = Some(ni);
                            s.inventory_tree = read_items(r, 0);
                            if let Some(n) = r.u32() {
                                let mut books = Vec::new();
                                for _ in 0..n {
                                    books.push(((r.u16()?, r.u16()?, r.u8()?, r.u16()?), r.take(9)?.try_into().ok()?));
                                }
                                s.books = Some(books);
                                s.female = r.u8()? != 0;
                                if let Some(n) = r.u16() {
                                    s.name = Some(String::from_utf8_lossy(r.take(n as usize)?).into_owned());
                                    if r.u32().is_some() {
                                        for m in s.monsters.iter_mut().flatten() {
                                            m.items = read_items(r, 0)?;
                                        }
                                        if let Some(n) = r.u32() {
                                            let mut props = Vec::new();
                                            for _ in 0..n {
                                                let num = r.u16()?;
                                                let mut p = [0i64; 10];
                                                for v in &mut p {
                                                    *v = r.u64()? as i64;
                                                }
                                                props.push((num, p));
                                            }
                                            s.npc_props = Some(props);
                                            if let Some(n) = r.u32() {
                                                let mut places = Vec::new();
                                                for _ in 0..n {
                                                    places.push(SavedPlace { num: r.u16()?, pos: (r.u16()?, r.u16()?, r.u8()?), kind: r.u8()?, alignment: r.u8()?, held: r.u8()? != 0 });
                                                }
                                                s.npc_places = Some(places);
                                                if let Some(n) = r.u32() {
                                                    let mut all = Vec::new();
                                                    for _ in 0..n {
                                                        let num = r.u16()?;
                                                        let mut list = Vec::new();
                                                        for _ in 0..r.u16()? {
                                                            list.push(crate::state::ScheduleEntry { slot: r.u8()?, kind: r.u8()?, tx: r.u16()?, ty: r.u16()? });
                                                        }
                                                        all.push((num, list));
                                                    }
                                                    s.npc_schedules = Some(all);
                                                    if let Some(n) = r.u32() {
                                                        let mut keys = Vec::new();
                                                        for _ in 0..n {
                                                            keys.push(r.u16()?);
                                                        }
                                                        s.keyring = Some(keys);
                                                        if let Some(n) = r.u32() {
                                                            let mut list = Vec::new();
                                                            for _ in 0..n {
                                                                list.push((r.u16()?, r.u16()?, r.u16()?));
                                                            }
                                                            s.polymorphs = Some(list);
                                                            if let Some(x) = r.u16() {
                                                                let pos = (x, r.u16()?, r.u8()?);
                                                                s.saved_pos = (x != u16::MAX).then_some(pos);
                                                                if let Some(n) = r.u32() {
                                                                    let mut marks = Vec::new();
                                                                    for _ in 0..n {
                                                                        marks.push((r.u8()?, (r.u16()?, r.u16()?, r.u8()?)));
                                                                    }
                                                                    s.marks = Some(marks);
                                                                    if let Some(n) = r.u32() {
                                                                        let mut barges = Vec::new();
                                                                        for _ in 0..n {
                                                                            let pos = (r.u16()?, r.u16()?, r.u8()?);
                                                                            barges.push(crate::barge::Barge { pos, xtiles: r.u8()?, ytiles: r.u8()?, dir: r.u8()?, moving: r.u8()? != 0 });
                                                                        }
                                                                        s.barges = Some(barges);
                                                                        s.tasks = read_tasks(r);
                                                                        if s.tasks.is_some() && r.u32().is_some() {
                                                                            for m in s.monsters.iter_mut().flatten() {
                                                                                m.activity = r.u8()?;
                                                                            }
                                                                            if let Some(n) = r.u32() {
                                                                                let mut modes = Vec::new();
                                                                                for _ in 0..n {
                                                                                    modes.push((r.u16()?, r.u8()?));
                                                                                }
                                                                                s.attack_modes = Some(modes);
                                                                                s.world = read_world(r);
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Some(s)
        };
        parse(&mut r).ok_or_else(|| crate::Error::Format { what: "存檔", detail: "格式錯誤或被截斷".into() })
    }
}

#[cfg(test)]
mod schedule_tests {
    use super::*;
    use crate::state::ScheduleEntry;

    /// 地上和容器裡別人的東西讀檔後還是別人的。
    #[test]
    fn keeps_who_owns_what() {
        let mut map = WorldMap::default();
        map.owned.insert((10, 20, 1, 377));
        map.contents.insert((30, 40, 0, 802), vec![Item { owned: true, ..Item::new(377, 0, 1) }]);
        let mut data = SaveData { worn: Some(Vec::new()), monsters: Some(Vec::new()), world: Some(WorldState::default()), ..Default::default() };
        data.capture_world(&map);
        // 世界段接在好幾個可有可無的段落後面，全部要有才寫得出去。
        data.weather = Some((0, 0));
        data.npc_items = Some(Vec::new());
        data.inventory_tree = Some(Vec::new());
        data.name = Some(String::new());
        data.npc_props = Some(Vec::new());
        data.npc_places = Some(Vec::new());
        data.npc_schedules = Some(Vec::new());
        data.keyring = Some(Vec::new());
        data.polymorphs = Some(Vec::new());
        data.marks = Some(Vec::new());
        data.barges = Some(Vec::new());
        data.tasks = Some(Tasks::default());
        data.attack_modes = Some(Vec::new());
        let back = SaveData::from_bytes(&data.to_bytes()).unwrap_or_default();
        let mut fresh = WorldMap::default();
        back.apply_world(&mut fresh);
        assert_eq!(fresh.owned, map.owned);
        assert!(fresh.contents.values().flatten().all(|i| i.owned) && !fresh.contents.is_empty());
    }

    #[test]
    fn keeps_temporary_objects_temporary() {
        let at = |temporary| FixedObject { kind: ObjKind::Loose, tx: 7, ty: 8, tz: 0, shape: 895, frame: 1, quality: 0, temporary };
        let data = SaveData { objects: vec![at(true), at(false)], ..Default::default() };
        let back = SaveData::from_bytes(&data.to_bytes()).ok();
        assert_eq!(back.map(|b| b.objects), Some(data.objects));
    }

    #[test]
    fn keeps_story_state() {
        let world = WorldState {
            day: 3,
            timers: vec![(2, 75), (9, 1)],
            ids: vec![(0, 0, 0), (12, 7, -3)],
            owned: vec![(10, 20, 1, 377)],
            light: 40,
            ambient: true,
            combat: true,
            music: Some((12, true)),
            eggs: vec![(3, 2, 5)],
            stowed: vec![(1, 0), (4, 7)],
            foes: vec![(12, 0)],
            egg_data: vec![(3, 0x0203, 3)],
        };
        let data = SaveData {
            worn: Some(Vec::new()),
            monsters: Some(Vec::new()),
            weather: Some((0, 0)),
            npc_items: Some(Vec::new()),
            inventory_tree: Some(Vec::new()),
            books: Some(Vec::new()),
            name: Some(String::new()),
            npc_props: Some(Vec::new()),
            npc_places: Some(Vec::new()),
            npc_schedules: Some(Vec::new()),
            keyring: Some(Vec::new()),
            polymorphs: Some(Vec::new()),
            marks: Some(Vec::new()),
            barges: Some(Vec::new()),
            tasks: Some(Tasks::default()),
            attack_modes: Some(Vec::new()),
            world: Some(world.clone()),
            ..Default::default()
        };
        assert_eq!(SaveData::from_bytes(&data.to_bytes()).ok().and_then(|b| b.world), Some(world.clone()));
        // 舊版的世界段結尾少了「對手」「收起的東西」，更舊的連「改過的蛋」也沒有，照樣讀得回來。
        let none = SaveData { world: Some(WorldState { eggs: Vec::new(), stowed: Vec::new(), foes: Vec::new(), egg_data: Vec::new(), ..world.clone() }), ..data.clone() };
        for missing in [4, 8, 12, 16] {
            let mut bytes = none.to_bytes_v1();
            bytes.truncate(bytes.len() - missing);
            assert_eq!(SaveData::from_bytes(&bytes).ok().and_then(|b| b.world), none.world);
        }
        // 沒有這一段的舊存檔照樣讀得回來。
        let old = SaveData { world: None, ..data };
        assert_eq!(SaveData::from_bytes(&old.to_bytes()).ok().map(|b| b.world), Some(None));
    }

    #[test]
    fn notebook_round_trips() {
        let notes = vec![
            crate::notebook::Note { day: 3, hour: 13, minute: 5, at: (100, 200), flag: Some(27), text: "磨坊的線索".into() },
            crate::notebook::Note { day: 4, hour: 0, minute: 0, at: (1, 2), flag: None, text: "line1\nline2".into() },
        ];
        let saved = SaveData { notebook: Some(notes.clone()), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&saved.to_bytes()).ok().and_then(|b| b.notebook), Some(notes));
        assert_eq!(SaveData::from_bytes(&SaveData::default().to_bytes()).ok().and_then(|b| b.notebook), None);
    }

    #[test]
    fn the_halo_round_trips() {
        let marked = SaveData { protected: Some(3), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&marked.to_bytes()).ok().and_then(|b| b.protected), Some(3));
        assert_eq!(SaveData::from_bytes(&SaveData::default().to_bytes()).ok().and_then(|b| b.protected), None);
    }

    #[test]
    fn spell_bookmark_round_trips() {
        let marked = SaveData { spell_bookmark: Some(42), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&marked.to_bytes()).ok().and_then(|b| b.spell_bookmark), Some(42));
        assert_eq!(SaveData::from_bytes(&SaveData::default().to_bytes()).ok().and_then(|b| b.spell_bookmark), None);
        let bad = SaveData { spell_bookmark: Some(200), ..Default::default() };
        assert_eq!(SaveData::from_bytes(&bad.to_bytes()).ok().and_then(|b| b.spell_bookmark), None);
    }

    #[test]
    fn keeps_replaced_schedules() {
        let data = SaveData {
            inventory_tree: Some(Vec::new()),
            npc_items: Some(Vec::new()),
            books: Some(Vec::new()),
            name: Some(String::new()),
            monsters: Some(Vec::new()),
            worn: Some(Vec::new()),
            weather: Some((0, 0)),
            attack_modes: Some(vec![(3, 7)]),
            npc_props: Some(Vec::new()),
            npc_places: Some(Vec::new()),
            npc_schedules: Some(vec![(2, vec![ScheduleEntry { slot: 0, kind: 10, tx: 607, ty: 2611 }])]),
            ..Default::default()
        };
        let back = SaveData::from_bytes(&data.to_bytes()).ok();
        assert_eq!(back.and_then(|b| b.npc_schedules), data.npc_schedules);
        // 鑰匙圈接在最後面；沒有它的舊存檔照樣讀得回來。
        let keyed = SaveData { keyring: Some(vec![3, 250]), ..data };
        assert_eq!(SaveData::from_bytes(&keyed.to_bytes()).ok().and_then(|b| b.keyring), Some(vec![3, 250]));
        let more = SaveData { polymorphs: Some(vec![(28, 500, 658)]), saved_pos: Some((719, 2608, 1)), ..keyed };
        let back = SaveData::from_bytes(&more.to_bytes()).ok();
        assert_eq!(back.map(|b| (b.polymorphs, b.saved_pos)), Some((more.polymorphs.clone(), more.saved_pos)));
        let marked = SaveData { saved_pos: None, marks: Some(vec![(3, (10, 20, 0))]), ..more };
        let back = SaveData::from_bytes(&marked.to_bytes()).ok();
        assert_eq!(back.map(|b| (b.saved_pos, b.marks)), Some((None, marked.marks.clone())));
        let script = SavedScript {
            target: SavedTarget::Obj { pos: (1, 2, 3), shape: 675 },
            wait: 4,
            ip: 1,
            no_halt: true,
            must_finish: false,
            ops: vec![crate::script::Cell::Int(-2), crate::script::Cell::Str("喂".into())],
        };
        let call = SavedCall { function: 0x634, at: (5, 6, 0), shape: 721, frame: 1, event: 1, npc: Some(0) };
        let timer = SavedScript { target: SavedTarget::Carried { owner: SavedOwner::Npc(3), shape: 607, frame: 4, quality: 0 }, ..script.clone() };
        let held = SavedScript { target: SavedTarget::Carried { owner: SavedOwner::Container { pos: (4, 5, 6), shape: 800 }, shape: 607, frame: 3, quality: 9 }, ..script.clone() };
        let busy = SaveData { barges: Some(Vec::new()), tasks: Some(Tasks { scripts: vec![script, timer, held], calls: vec![call] }), ..marked.clone() };
        let back = SaveData::from_bytes(&busy.to_bytes()).ok();
        assert_eq!(back.and_then(|b| b.tasks), busy.tasks);
        // 怪物行程接在最後；沒有那一段的舊存檔當成 0。
        let wolf = SavedMonster { shape: 537, frame: 2, pos: (3, 4, 0), alignment: 2, hp: 9, items: Vec::new(), activity: 12 };
        let armed = SaveData { monsters: Some(vec![wolf.clone()]), ..busy };
        let back = SaveData::from_bytes(&armed.to_bytes()).ok();
        assert_eq!(back.and_then(|b| b.attack_modes), Some(vec![(3, 7)]));
        let bytes_v1 = SaveData { attack_modes: None, ..armed }.to_bytes_v1();
        let back = SaveData::from_bytes(&bytes_v1).ok();
        assert_eq!(back.and_then(|b| b.monsters), Some(vec![wolf.clone()]));
        let old = SaveData::from_bytes(&bytes_v1[..bytes_v1.len() - 5]).ok();
        assert_eq!(old.and_then(|b| b.monsters), Some(vec![SavedMonster { activity: 0, ..wolf }]));
    }

    #[test]
    fn tlv_v2_sections_are_independent_and_skip_unknown() {
        let world = WorldState { day: 5, eggs: vec![(0, 3, 7)], egg_data: vec![(0, 0x0102, 1)], ..Default::default() };
        // 只設定 world 與 female，其餘 Optional 全為 None，在 RXSV2 仍必須完整保留。
        let sparse = SaveData { female: true, world: Some(world.clone()), ..Default::default() };
        let mut bytes = sparse.to_bytes();
        assert!(bytes.starts_with(b"RXSV2"));
        // 在結尾加上不認識的區段，讀檔必須安全略過。
        bytes.extend(0x9999u16.to_le_bytes());
        bytes.extend(3u32.to_le_bytes());
        bytes.extend([1u8, 2, 3]);
        let back = SaveData::from_bytes(&bytes).ok();
        assert_eq!(back.as_ref().map(|b| (b.female, &b.world)), Some((true, &Some(world))));
        // 確認 apply_world 也會還原 world.eggs 的 criteria 與 distance。
        let mut map = WorldMap::default();
        map.eggs.push(crate::egg::Egg {
            tx: 0,
            ty: 0,
            tz: 0,
            shape: 0,
            frame: 0,
            kind: 6,
            criteria: 0,
            distance: 0,
            prob: 0,
            nocturnal: false,
            once: false,
            hatched: false,
            auto_reset: false,
            data1: 0,
            data2: 0,
            data3: 0,
            area: (0, 0, 0, 0),
            removed: false,
            changed: false,
        });
        if let Some(b) = back {
            b.apply_world(&mut map);
        }
        assert_eq!((map.eggs[0].criteria, map.eggs[0].distance, map.eggs[0].data1), (3, 7, 0x0102));
    }
}
