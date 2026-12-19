//! 「遊戲」分頁：最小可玩迴圈——主角在世界裡用方向鍵走動（有碰撞）、鏡頭跟隨、NPC 依日程活動，
//! 按空白鍵與附近的 NPC 對話（對話框用系統字型顯示繁體中文，可套用目前的譯文）。

use crate::mouse::{self, Release, RightMouse};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{button::*, h_flex, v_flex, ActiveTheme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rexult_data::combat::{self, armor_of};
use rexult_data::flex::Flex;
use rexult_data::formation;
use rexult_data::game::GameDir;
use rexult_data::game::GameKind;
use rexult_data::items::{self, apply_lists, can_put, contains_shape, flatten, is_hidden, lift_backpack, list_mut, node, owned_entries, split_unstackable, total_weight, Extra, Synced, BOOK_SHAPE};
use rexult_data::map::{pick_key, ContainerKey, ShapeInfos, WorldMap};
use rexult_data::names::{FrameNames, NameSources, MISC_BASE};
use rexult_data::palette::Palette;
use rexult_data::render::{MapRenderer, View};
use rexult_data::spells;
use rexult_data::state::{carried, stored_quality, units, KEY_SHAPE};
use rexult_data::state::{Item, Npc};
use rexult_data::text::display_name;
use rexult_data::walk::Collision;
use rexult_ui::make_image;
use rexult_ui::talk_view::{CloseTalk, TalkView};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// usecode 把身上的東西換了外形（點火把：595 → 701）時，穿戴記錄跟著換。
fn follow_reshaped(worn: &mut [(u8, u16)], old: &[Item], new: &[Item]) {
    if old.len() != new.len() {
        return;
    }
    for w in worn {
        // 穿戴記錄指的是該外形的第一件。
        if let Some(n) = old.iter().position(|i| i.shape == w.1).and_then(|k| new.get(k)) {
            w.1 = n.shape;
        }
    }
}

/// 跟著高度 `tz` 的人時，畫面中央對準的格子（Exult `scroll_if_needed`：兩層算半格高，即一格）。
fn follow_tile((x, y): (u16, u16), tz: i32) -> (i32, i32) {
    let back = |v: u16| rexult_data::map::wrap(i32::from(v) - tz / 2);
    (i32::from(back(x)), i32::from(back(y)))
}

/// 照 [`follow_tile`] 捲動後，高度 `tz` 的人比站在地面時偏左上幾個像素（每層畫高 4 像素）。
fn screen_lift(tz: i32) -> i32 {
    4 * tz - 8 * (tz / 2)
}

#[cfg(test)]
mod follow_tests {
    use super::{follow_tile, screen_lift};

    #[test]
    fn the_view_follows_someone_upstairs() {
        assert_eq!(follow_tile((928, 1216), 0), (928, 1216));
        assert_eq!(follow_tile((928, 1216), 5), (926, 1214));
        assert_eq!(follow_tile((0, 1), 5).0, 3070, "地圖邊界繞回來");
        for tz in 0..16 {
            assert_eq!(screen_lift(tz), 4 * (tz % 2), "{tz}");
        }
    }
}

/// 幾個計時點（250ms）算一個遊戲分鐘：照 Exult 是 5 秒，一天約 2 小時。
const TICKS_PER_MINUTE: u32 = 20;
/// 與 NPC 對話的最遠距離（tile）。
const TALK_RANGE: i32 = 3;
/// 清單 `r` 的第 `n` 件被拿走後，調整開著的袋子視窗。
fn fix_open(open: &mut Vec<OpenCont>, r: &ContRef, n: usize) {
    open.retain_mut(|o| {
        if o.r.root != r.root {
            return true;
        }
        match items::path_after_remove(&o.r.path, &r.path, n) {
            Some(p) => {
                o.r.path = p;
                true
            }
            None => false,
        }
    });
}

/// 世界像素座標換成離 `anchor` 最近的那一份（地圖是環面）。
fn unwrap_px(p: i32, anchor: i32) -> i32 {
    const PIXELS: i32 = rexult_data::map::SPAN * 8;
    anchor + (p - anchor + PIXELS / 2).rem_euclid(PIXELS) - PIXELS / 2
}

/// usecode 看得到多遠（格）。原版不限距離，劇情常搜 80、100 格內的機關。
const SNAPSHOT: i32 = 100;

/// usecode 看得到的周圍物件：世界位置與交給 VM 的快照（兩者索引相同）。
type SnapshotMap = Vec<(usize, usize, rexult_data::map::ObjKind)>;

/// 劇情會把人傳送過去的地方，周圍多遠也帶進快照（原版劇情搬完人最遠找 80 格）。
const BEYOND: i32 = 80;

/// `(ix, iy)` 周圍，加上 `far` 各點附近的物件與蛋。
fn snapshot(world: &WorldMap, (ix, iy): (i32, i32), far: &[(i32, i32)]) -> (SnapshotMap, Vec<rexult_data::vm::WorldObj>) {
    let areas: Vec<(i32, i32, i32)> = std::iter::once((ix, iy, SNAPSHOT)).chain(far.iter().map(|&(x, y)| (x, y, BEYOND))).collect();
    let seen = |x: u16, y: u16| areas.iter().any(|&(cx, cy, r)| rexult_data::map::delta(cx, x.into()).abs() <= r && rexult_data::map::delta(cy, y.into()).abs() <= r);
    let (mut map, mut base) = (Vec::new(), Vec::new());
    let mut done = std::collections::HashSet::new();
    for chunk in areas.iter().flat_map(|&(x, y, r)| rexult_data::map::chunks_near(x, y, r)).filter(|&c| done.insert(c)) {
        let Some(list) = world.objects.get(chunk) else { continue };
        for (j, o) in list.iter().enumerate() {
            if o.kind == rexult_data::map::ObjKind::Npc || !seen(o.tx, o.ty) {
                continue;
            }
            map.push((chunk, j, o.kind));
            base.push(rexult_data::vm::WorldObj {
                shape: o.shape,
                frame: o.frame,
                quality: o.quality,
                pos: (o.tx as i64, o.ty as i64, o.tz as i64),
                removed: false,
                created: false,
                placed: false,
                temporary: o.temporary,
            });
        }
    }
    // 蛋不是世界物件，但 usecode 找得到、能啟動；用 Npc 當作「不套回」的記號。
    for g in &world.eggs {
        if g.gone() || !seen(g.tx, g.ty) {
            continue;
        }
        map.push((0, 0, rexult_data::map::ObjKind::Npc));
        base.push(egg_object((g.tx, g.ty, g.tz), g.shape, g.frame, g.data1));
    }
    (map, base)
}

/// 蛋在快照裡的樣子；usecode 蛋的 quality 是 data1 低位元組（Exult `Usecode_egg`）。
fn egg_object((x, y, z): (u16, u16, u8), shape: u16, frame: u8, data1: u16) -> rexult_data::vm::WorldObj {
    rexult_data::vm::WorldObj { shape, frame, quality: (data1 & 0xff) as _, pos: (x as i64, y as i64, z as i64), removed: false, created: false, placed: false, temporary: false }
}

/// 念出語音字幕的 usecode 函式（Exult `do_speech`）。
/// 同時存在的怪物上限。
const MAX_MONSTERS: usize = 100;
const SPEECH_TEXT: u16 = 0x614;

/// 等著復活的 NPC 與指定的屍體（位置、外形）。
type Revival = (usize, Option<(i64, i64, i64, u16)>);

/// 聖者目前的攻擊距離，以及這一下要消耗的背包位置。
struct Reach {
    range: i32,
    ammo: Option<usize>,
    thrown: Option<usize>,
}

/// 把隨身物品放到地上；袋子的內容物跟著變成世界容器的內容。
fn place_on_ground(map: &mut WorldMap, infos: &ShapeInfos, it: Item, tx: u16, ty: u16, tz: u8) {
    use rexult_data::map::{FixedObject, ObjKind};
    let (shape, frame, q) = (it.shape, it.frame, it.quantity);
    if is_hidden(shape) {
        return;
    }
    let stack = infos.get(shape).class == 3;
    let quality = if stack {
        q.min(127) as u8
    } else if shape == KEY_SHAPE {
        q.min(255) as u8
    } else {
        it.quality
    };
    let ci = (ty as usize / 16) * 192 + tx as usize / 16;
    if it.owned {
        map.owned.insert((tx, ty, tz, shape));
    }
    for _ in 0..(if stack { 1 } else { units(shape, q).max(1) }) {
        map.objects[ci].push(FixedObject { kind: ObjKind::Loose, tx, ty, tz, shape, frame, quality, temporary: false });
    }
    if let Some(c) = it.circles {
        map.books.insert((tx, ty, tz, shape), c);
    }
    if !it.children.is_empty() {
        map.contents.entry((tx, ty, tz, shape)).or_default().extend(it.children);
    }
}

/// 沿路徑走時每步的預設間隔。
const PATH_STEP_MS: u64 = 110;
/// usecode 的穿上、脫下事件。
/// 按住方向鍵的步速（Exult `get_walking_speed` 的預設值與戰鬥中的值）。
const KEY_STEP_MS: u64 = 100;
const KEY_COMBAT_STEP_MS: u64 = 266;
/// 按下到連續走之前的停頓：輕按一下只走一步。
const KEY_HOLD_MS: u64 = 150;

/// 由主角指向滑鼠的 8 方向（`dy` 向上為正）：0 北，順時針到 7 西北。
fn direction(dx: f32, dy: f32) -> usize {
    if dx == 0.0 {
        return if dy > 0.0 { 0 } else { 4 };
    }
    let t = dy / dx;
    match (t >= 0.0, dx >= 0.0) {
        (true, true) => {
            if t <= 0.414 {
                2
            } else if t <= 2.414 {
                1
            } else {
                0
            }
        }
        (true, false) => {
            if t <= 0.414 {
                6
            } else if t <= 2.414 {
                5
            } else {
                4
            }
        }
        (false, true) => {
            if t >= -0.414 {
                2
            } else if t >= -2.414 {
                3
            } else {
                4
            }
        }
        (false, false) => {
            if t >= -0.414 {
                6
            } else if t >= -2.414 {
                7
            } else {
                0
            }
        }
    }
}

mod ambient;
mod autofight;
mod barks;
mod bash;
mod bg_intro;
mod blocked;
mod cheats;
mod cold;
mod death;
mod doors;
mod effects;
mod ending;
mod errands;
mod explosion;
mod fade;
mod flights;
mod front;
mod guards;
mod hunger;
mod hurt;
mod keys;
mod monsters;
mod picture;
mod placing;
mod readied;
mod refusal;
mod sailing;
mod saves;
mod scripts;
mod sign;
mod sleep;
mod slider;
mod sounds;
mod stacks;
mod status;
mod traps;
mod vortices;
mod walks;
mod work;

pub(crate) struct Loaded {
    pub(crate) map: WorldMap,
    pub(crate) renderer: MapRenderer,
    red: Option<Palette>,
    pub(crate) col: Arc<Collision>,
    pub(crate) infos: ShapeInfos,
    /// 給 usecode VM 查地圖用。
    shared_infos: Arc<ShapeInfos>,
    shared_weapons: Arc<std::collections::HashMap<u16, u8>>,
    shared_armor: Arc<std::collections::HashMap<u16, u8>>,
    shared_weights: Arc<Vec<u8>>,
    /// 每個 shape 的重量（`WGTVOL.DAT`；0 = 拿不動）。
    weights: Vec<u8>,
    /// 每個 shape 的體積（`WGTVOL.DAT`）；容器的體積就是容量上限。
    volumes: Vec<u8>,
    /// `TEXT.FLX` 的雜項名稱（依外觀區分的物品名稱）。
    misc_names: Vec<String>,
    /// `TEXT.FLX` 0x400 起的喊話。
    messages: Vec<String>,
    frame_names: FrameNames,
    /// 物品名稱（`TEXT.FLX` 前 0x400 筆，索引即 shape 編號）。
    names: Vec<String>,
    monsters: std::collections::HashMap<u16, rexult_data::monsters::MonsterInfo>,
    weapons: std::collections::HashMap<u16, u8>,
    armor: std::collections::HashMap<u16, u8>,
    shots: std::collections::HashMap<u16, rexult_data::monsters::WeaponShot>,
    looks: rexult_data::projectile::Looks,
    /// 各武器出手的音效。
    weapon_sfx: std::collections::HashMap<u16, u16>,
    weapon_usecode: std::collections::HashMap<u16, u16>,
    /// 標成法術的物品外形。
    spell_items: std::collections::HashSet<u16>,
    /// 武器出手時的動作種類（`WEAPONS.DAT`）。
    swing_styles: std::collections::HashMap<u16, u8>,
    ammo_family: std::collections::HashMap<u16, u16>,
    ammo_damage: std::collections::HashMap<u16, u8>,
    damage_types: std::collections::HashMap<u16, u8>,
    hit_flags: std::collections::HashMap<u16, u8>,
    immunity: Arc<std::collections::HashMap<u16, u8>>,
    powers: std::collections::HashMap<u16, u8>,
    explosives: std::collections::HashMap<u16, rexult_data::monsters::Explosive>,
    equip: Vec<Vec<rexult_data::monsters::Gear>>,
    /// shape → 可裝備的欄位（`READY.DAT`）。
    ready: std::collections::HashMap<u16, u8>,
    /// 怪物以外（`npc.dat`）的 NPC 數；之後的編號都是怪物。
    base_npcs: usize,
}

gpui::actions!(rexult, [Quit]);

/// 主選單選了「返回」：回到挑遊戲的畫面。
pub struct LeaveGame;

impl EventEmitter<LeaveGame> for GameView {}

pub(crate) use front::title_picture;

/// 沒有原版主角 gump 圖時（蛇島用紙娃娃，圖不在資料檔裡）改畫的素色面板。
const PANEL: u16 = u16::MAX;
/// 蛇島的紙娃娃底圖（`PAPERDOL.VGA` #123）。
const PAPERDOLL: u16 = u16::MAX - 1;

/// 一份物品清單的根：主角背包、某位 NPC 身上、某個世界容器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Root {
    Inv,
    Npc(usize),
    World(ContainerKey),
}

/// 指到一份清單：`path` 是從根往下依序打開的袋子。
#[derive(Clone, PartialEq)]
struct ContRef {
    root: Root,
    path: Vec<usize>,
}

impl ContRef {
    fn top(root: Root) -> Self {
        Self { root, path: Vec::new() }
    }

    /// 第 `n` 件（袋子）的內容清單。
    fn child(&self, n: usize) -> Self {
        let mut c = self.clone();
        c.path.push(n);
        c
    }
}

/// usecode 移開的鏡頭：（跟著的 NPC, 地點, 設定時聖者的位置）。
type Camera = (Option<usize>, (u16, u16), (u16, u16));

/// 浮在物件上的名稱（Exult 單擊物品時的 `Text_effect`），約兩秒後消失。
struct Label {
    text: String,
    at: LabelAt,
    age: u8,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum LabelAt {
    /// 世界像素座標（物件外框左上角）。
    World(i32, i32),
    /// 跟著會走動的 NPC。
    Npc(usize),
    /// 畫面座標（gump 裡的物品）。
    Gump(i32, i32),
}

const LABEL_TICKS: u8 = 8;

/// 戰鬥模式按鈕的各個影格。
const MODE_NAMES: [&str; 10] = ["打最近的", "打最弱的", "打最強的", "死戰不退", "保護", "防守", "側擊", "逃跑", "隨機", "手動"];

/// 畫面上的一個 gump 視窗（用來記位置與上下順序）。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Win {
    Actor,
    Pack,
    Npc,
    NpcPack,
    Stats,
    Spells,
    Cont(u32),
}

impl Win {
    fn num(self) -> usize {
        match self {
            Win::Actor => 0,
            Win::Pack => 1,
            Win::Npc => 2,
            Win::NpcPack => 3,
            Win::Stats => 4,
            Win::Spells => 5,
            Win::Cont(n) => 6 + n as usize,
        }
    }
}

/// 一個開著的容器視窗。
struct OpenCont {
    id: u32,
    r: ContRef,
}

/// 拖拉的來源：某份清單的第 n 件，或世界上某個物件（chunk, 索引）。
#[derive(Clone)]
enum DragSrc {
    Item(ContRef, usize),
    World(usize, usize),
}

/// 執行 usecode 前交給 VM 的攤平清單各筆原本的位置。
struct Pushed {
    inv: Vec<Vec<usize>>,
    npcs: Vec<(usize, Vec<Vec<usize>>)>,
    conts: std::collections::HashMap<usize, Vec<Vec<usize>>>,
    /// 交給 VM 的法術書內容；回來沒變就不寫回。
    book: [u8; 9],
}

/// 東西拖到地圖上的落點。
#[derive(Clone, Copy)]
struct Spot {
    at: (u16, u16, u8),
    /// 併進那裡的同一疊。
    merge: bool,
}

struct Drag {
    src: DragSrc,
    shape: u16,
    frame: u8,
    start: Point<Pixels>,
    pos: Point<Pixels>,
    active: bool,
    /// 一疊東西只拿幾個；`None` 是還沒問。
    amount: Option<u16>,
}

/// 物件 usecode 的快照：`map[k]` = 快照第 k 個物件在世界裡的（chunk 索引, 位置, 種類）。
/// 執行 usecode 時的 `item` 是什麼。
#[derive(Clone, Copy)]
enum Caller {
    /// 沒有對應世界物件的（蛋）。
    Egg,
    Npc(usize),
    Object(usize, usize),
}

struct ObjSession {
    /// 清單裡物品的 usecode：（清單的根, 物品在裡面的路徑, 在快照中的索引）；結束後依 VM 裡的狀態更新那份清單。
    inv: Option<(Root, Vec<usize>, usize)>,
    inv_item: Option<(u16, u8, u16)>,
    map: Vec<(usize, usize, rexult_data::map::ObjKind)>,
    base: Vec<rexult_data::vm::WorldObj>,
    /// 由 script 接續呼叫開始的（對話或選目標後才結束也要記得）。
    chained: bool,
}

/// 原版的畫面大小（遊戲像素）。
const SCREEN: (f32, f32) = (320.0, 200.0);

/// 點擊走路時，最多容許幾次尋路失敗就放棄。
const MAX_MISSES: u32 = 4;
/// 聖者的「不能動」旗標。
const DONT_MOVE: u32 = 16;
/// 左鍵按住超過這麼久，就從「走到點上」變成「一路朝游標走」。
const LEFT_HOLD: Duration = Duration::from_millis(250);
/// 開場劇情演過了的全域旗標。
const BG_DID_FIRST_SCENE: usize = 0x3b;
const SI_DID_FIRST_SCENE: usize = 0x03;

/// 可用區域 `aw`×`ah` 要用的倍率與畫面大小。視野不超過原版的 40×25 格：
/// 看得更遠會露出原版畫面外的東西（蛇島開場旁邊另一份場景的冰牆）。
fn viewport(aw: f32, ah: f32) -> (u32, f32, f32) {
    let scale = ((aw / SCREEN.0).min(ah / SCREEN.1).floor() as u32).clamp(2, 8);
    let step = (8 * scale) as f32;
    let fit = |avail: f32, max: f32| (avail.min(max * scale as f32) / step).floor() * step;
    (scale, fit(aw, SCREEN.0), fit(ah, SCREEN.1))
}

pub struct GameView {
    data: Result<Loaded, String>,
    focus: FocusHandle,
    image: Option<Arc<RenderImage>>,
    /// 換下來、還沒從 GPU 圖集釋放的舊畫面。
    stale: Option<Arc<RenderImage>>,
    /// 遊戲時鐘（分鐘，0..1440）；從早上 9 點開始。
    clock: u32,
    /// 世界跑了幾個計時點。
    ticks: u32,
    /// 第幾天（從開始遊戲算）。
    day: u32,
    slot: u8,
    /// 上次檢查日程的遊戲小時（Exult 每小時叫 `schedule_npcs`，被劇情拉走的人下一小時就回日程）。
    hour: u8,
    talk: Entity<TalkView>,
    talking: bool,
    /// 遊戲畫面的大小（螢幕像素）與放大倍率；依視窗大小調整（全螢幕時放大）。
    view_w: f32,
    view_h: f32,
    scale: u32,
    /// 原版風格的 gump 圖（GUMPS.VGA）與物品圖（SHAPES.VGA）及其快取。
    gump_art: GumpArt,
    /// 告示牌的文字圖（字型在 FONTS.VGA）。
    sign_art: sign::SignArt,
    /// 原版游標（`POINTERS.SHP`）與滑鼠目前位置（離開視窗時為 `None`）。
    cursor_art: CursorArt,
    cursor_pos: Option<Point<Pixels>>,
    status: SharedString,
    dirty: bool,
    /// 遊戲畫面（圖像區）在視窗中的範圍，用來把滑鼠位置換成世界座標。
    surface_bounds: Bounds<Pixels>,
    pre_bounds: Bounds<Pixels>,
    img_bounds: Bounds<Pixels>,
    /// 最近一次繪製時畫面左上角的 tile 座標。
    view_origin: (i32, i32),
    /// 平滑捲動（Exult 的 lerp）：鏡頭這次移動的格數、開始時間與持續毫秒。
    glide: (f32, f32),
    glide_at: Instant,
    /// 上次畫面中心的 tile，用來看鏡頭有沒有移動。
    last_cam: (i32, i32),
    /// 主角上一步的時間與兩步間隔（毫秒），平滑捲動照這個速度滑。
    last_step: Instant,
    step_gap: u64,
    /// 上次看到誰穿著什麼（NPC 編號, 外形），用來發出穿上／脫下事件。
    was_worn: Vec<(usize, u16)>,
    /// 穿戴已經看過的人；`None` 是剛開局或讀檔，第一次看到的都要發穿上事件。
    worn_seen: Option<std::collections::HashSet<usize>>,
    /// 主角待走的路徑（反向存放，尾端是下一步）。
    path: Vec<(u16, u16)>,
    /// 戰鬥模式：雙擊 NPC 改為攻擊。
    combat: bool,
    /// 戰鬥中按空白鍵暫停。
    combat_paused: bool,
    show_spells: bool,
    show_stats: bool,
    /// 正在決定一疊東西拿幾個。
    split: Option<stacks::Split>,
    /// 法術書目前翻到的圈數（0..9）與是否為 Serpent Isle（gump 編號不同）。
    spell_page: usize,
    /// 按 Cmd-Q 後顯示「要離開嗎？」。
    confirm_quit: bool,
    /// 蛇島的紙娃娃對照表（黑門為 `None`）。
    paperdoll: Option<Arc<rexult_data::paperdoll::Paperdoll>>,
    /// 開著的隊友物品視窗（NPC 編號）與 Shift 是否按著。
    npc_view: Option<usize>,
    shift_down: bool,
    /// 已確認離開：視窗關閉時不再詢問。
    quitting: bool,
    /// 進行中的拖拉；以及每個 gump 在畫面上的範圍 `(種類 1 主角 2 背包 3 容器, x, y, w, h)`（相對畫面左上）。
    drag: Option<Drag>,
    gump_rects: Vec<(Win, f32, f32, f32, f32)>,
    mouse_pos: Point<Pixels>,
    /// 目前畫面隱藏了 lift 大於等於它的物件（屋頂）；點擊也要跳過這些。
    lift_cutoff: u8,
    /// 主角法術書裡的法術旗標（找不到法術書資料時為 `None`，顯示全部）。
    /// 舊存檔沒記法術書內容時用資料檔裡的那本。
    default_book: Option<[u8; 9]>,
    female: bool,
    /// 開新遊戲時先取名字、選性別。
    choosing: bool,
    name_input: Entity<InputState>,
    /// 名字輸入框按 Enter 就開始遊戲。
    name_sub: Option<Subscription>,
    /// 主選單與角色創建畫面；`choosing` 時顯示。
    front: front::Front,
    cheats: cheats::Cheats,
    cheat_search: Entity<InputState>,
    /// 片頭與結局語音的中文字幕（`translations/` 裡有才顯示）。
    voice_captions: rexult_data::translation::VoiceCaptions,
    name_focused: bool,
    search_focused: bool,
    is_si: bool,
    show_help: bool,
    music: crate::audio::Music,
    /// 戰鬥音樂：0 = 無；>0 = 戰鬥中，數字是離開戰鬥還要等幾個 tick。
    battle: u8,
    gore: barks::Gore,
    hurt: hurt::Hurt,
    sounds: sounds::Queued,
    /// 游標正在閃的影格與到什麼時候。
    flash: Option<(usize, std::time::Instant)>,
    /// 開著的容器視窗的擺放區：（視窗, 熱點 x, y, 區域）。
    areas: Vec<(Win, f32, f32, placing::Area)>,
    /// 按住右鍵：朝滑鼠方向持續走。
    right: RightMouse<Point<Pixels>>,
    /// 左鍵按在地面上：位置與按下的時間。按得夠久就像右鍵一樣一路朝游標走。
    left_walk: Option<(Point<Pixels>, Instant)>,
    /// 下一次主角可以走步的時間，與沿路徑走時每步的間隔。
    next_step: Instant,
    path_ms: u64,
    /// 目前這條路徑終點的高度（開門後重算路徑要用）。
    path_floor: i32,
    /// 路徑上連續被擋住的次數。
    blocked_tries: u8,
    /// 譯文提供的物品名稱（shape 編號 → 名稱），優先於原文。
    name_override: std::collections::HashMap<usize, String>,
    /// 背包：（shape, frame）。
    inventory: Vec<Item>,
    pushed: Option<Pushed>,
    /// usecode 這次真的生出來、還沒收下身上物品的怪物。
    conjured: Vec<usize>,
    /// 視窗裡的袋子圖示：拖東西到上面就放進去。
    bag_rects: Vec<(Win, ContRef, f32, f32, f32, f32)>,
    /// 各視窗被拖動的位移。
    win_off: std::collections::HashMap<Win, (f32, f32)>,
    /// 視窗的上下順序（後面的在上面）。
    z: Vec<Win>,
    next_win: u32,
    /// 正在拖動的視窗：（哪個、起點、起始位移）。
    win_drag: Option<(Win, Point<Pixels>, (f32, f32))>,
    /// 正在組的視窗與它左上角的畫面座標。
    cur_win: Win,
    cur_root: (f32, f32),
    /// 身上穿戴／手持的東西：（欄位, shape）。物品本身仍在 `inventory` 裡。
    worn: Vec<(u8, u16)>,
    /// 飛行中的箭矢：（起點 x, y, 終點 x, y, 已飛的 tick 數），單位是格。
    flights: Vec<rexult_data::projectile::Shot>,
    vortices: Vec<rexult_data::vortex::Vortex>,
    /// 等著開口的隊友（NPC 索引）。
    chat_with: Option<usize>,
    /// 啟動中的陷阱。
    traps: Vec<traps::Trap>,
    missiles: Vec<rexult_data::trap::Missile>,
    /// 上一個 tick 站在力場上的 NPC。
    scorched: std::collections::HashSet<usize>,
    /// 等著爆炸的火藥桶。
    blasts: Vec<explosion::Blast>,
    /// 正在打的門或箱子。
    bash: Option<bash::Bash>,
    /// 打壞了、等著倒出內容物的東西。
    broken: Vec<ContainerKey>,
    /// 環境音輪到第幾次（依序播放的用）。
    ambient_turn: u32,
    /// 下一次環境音還要等幾個 tick。
    ambient_wait: u8,
    /// 目前聲源的音效（同種聲源之間走動不重播）。
    ambient_source: u16,
    /// 中毒或睡著的隊員（NPC 編號 → 剩多久）。
    ailments: status::Ailments,
    /// 會分裂的怪物上一輪的生命值。
    slime_hp: std::collections::HashMap<usize, i64>,
    /// 剛被打中弱點、這次不分裂的怪物。
    seared: std::collections::HashSet<usize>,
    errands: errands::Errands,
    /// 隊伍和怪物上一次在哪一格（走上沼澤才中毒）。
    trod: std::collections::HashMap<usize, (u16, u16)>,
    /// 照明術剩下的遊戲分鐘。
    light: u32,
    /// `ambient_light`：黑暗中也看得清楚。
    ambient: bool,
    /// 正在播的結局；蓋住整個畫面，世界暫停。
    ending: Option<ending::Ending>,
    /// 遊戲的 `static/` 目錄。
    static_dir: std::path::PathBuf,
    /// `stop_time` 剩下的 tick。
    time_stop: u32,
    /// usecode 移開的鏡頭：（跟著的 NPC, 地點, 設定時聖者的位置）。聖者一走動就回來。
    camera: Option<Camera>,
    /// `wizard_eye` 剩下的 tick 數：這段時間方向鍵與右鍵移動的是視線。
    wizard_eye: u32,
    /// 路徑上開過、還沒關的門。
    opened_doors: Vec<doors::OpenedDoor>,
    theft: guards::Theft,
    hunger: hunger::Hunger,
    saves: saves::Saves,
    /// 上一次有人呼救的時間。
    last_cry: Option<std::time::Instant>,
    /// 按住右鍵走路中（上一步有走成）。
    striding: bool,
    /// 念力法術指定的函式：下次被呼叫時算雙擊。
    telekinesis: Option<u16>,
    /// 水晶球影像的快取：（中心, 倍率）→ 圖。
    area_art: Option<((u16, u16, u32), Arc<gpui::RenderImage>)>,
    /// 上一個 tick 的視線中心（聖者或鏡頭看著的人）：清除暫時怪物用。
    cache_center: Option<(u16, u16)>,
    /// `set_to_attack` 還沒出手的：攻擊者 → (瞄準處, 武器)。
    pending_attacks: std::collections::HashMap<usize, (rexult_data::vm::Aim, u16)>,
    labels: Vec<Label>,
    /// 目前天氣（1 雪 2 雨）與剩餘分鐘。
    weather: (u8, u32),
    /// 開著的容器（`(tx, ty, tz, shape)`）。
    open: Vec<OpenCont>,
    show_inventory: bool,
    /// 目前關著的門佔的 tile；主角不能穿過。
    closed_doors: std::collections::HashSet<(u16, u16)>,
    /// 主角停止移動後經過的計時點數（用來換回站姿）。
    idle: u32,
    rng: u64,
    /// 進行中的物件 usecode（快照與對應的世界位置）。
    session: Option<ObjSession>,
    /// 上一次清暫時物件時聖者的位置；`None` = 剛開局或讀檔，下一次只記不清。
    swept_at: Option<(u16, u16)>,
    save_path: std::path::PathBuf,
    /// 這一步啟動、等 `step` 結束後再執行的 usecode 蛋。
    pending_eggs: Vec<(u16, (u16, u16, u8), u16, u8)>,
    _sub: Subscription,
    /// 正在分步播放的 usecode script。
    pub(crate) scripts: Vec<scripts::Running>,
    pub(crate) calls: Vec<scripts::Call>,
    /// 排著、要對清單裡的物品呼叫的函式。
    item_calls: Vec<scripts::ItemCall>,
    /// 會特殊能力的怪物的計時（鍵是 NPC 編號）。
    specials: std::collections::HashMap<usize, monsters::Special>,
    /// 正按著的方向鍵：放開前由 [`Self::avatar_tick`] 固定步速走。
    key_walk: Option<(i32, i32)>,
    /// 照隊形走過步、停下來時要站好的隊友。
    strode: Vec<usize>,
    /// 正在打鬥、暫時不跟隨的隊友。
    party_busy: Vec<usize>,
    /// usecode 執行期間死掉、復活的 NPC，等物品套回後處理。
    deaths: Vec<usize>,
    revivals: Vec<Revival>,
    /// 正在執行 script 接續呼叫的 usecode。
    from_script: bool,
    /// usecode 要求的搬移（`None` 是整隊）。
    moves: Vec<(Option<usize>, (i64, i64, i64))>,
    /// usecode 要求立刻照日程行動的 NPC。
    runs: Vec<usize>,
    /// 劇情要求走到定點再執行的 usecode。
    walks: Vec<walks::Walk>,
    /// 播放中的畫面特效，以及閃電、地震還剩幾格。
    effects: Vec<rexult_data::effects::Sprite>,
    lightning: u32,
    quake: u32,
    /// usecode 要求重新開始。
    restart: bool,
    /// 剛開始遊戲時的狀態（重新開始用）。
    opening: Option<rexult_data::save::SaveData>,
    /// 聖者的死亡流程進行中（經過的 tick 數）。
    dying: Option<u16>,
    /// 聖者是因為昏迷才被放倒的（睡床等其他躺下的動作不要叫醒）。
    fainted: bool,
    /// 世界畫面的淡出狀態。
    fade: fade::Fade,
    /// 聖者正在睡覺。
    napping: Option<sleep::Nap>,
    /// 尚未套用的 `advance_time`（分鐘）。
    slept: Vec<i64>,
    /// usecode 叫了衛兵。
    guards_wanted: bool,
    /// 戰鬥模式下聖者的自動攻擊。
    auto: autofight::AutoFight,
}

impl GameView {
    pub fn new(game: &GameDir, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = (|| -> Result<Loaded, String> {
            let e = |e: rexult_data::Error| e.to_string();
            let infos = ShapeInfos::load(game).map_err(e)?;
            let mut map = WorldMap::load(game).map_err(e)?;
            map.add_initial_state(game, &infos).map_err(e)?;
            let pal = Palette::from_flex(&Flex::open(game.file("PALETTES.FLX").map_err(e)?).map_err(e)?, 0).map_err(e)?;
            let shapes = Flex::open(game.file("SHAPES.VGA").map_err(e)?).map_err(e)?;
            let col = Arc::new(Collision::build(&map, &infos));
            // 第 8 個調色盤是受傷時閃的紅色（Exult `PALETTE_RED`）；讀不到就不閃。
            let red = game.file("PALETTES.FLX").ok().and_then(|p| Flex::open(p).ok()).and_then(|f| Palette::from_flex(&f, 8).ok());
            let mut renderer = MapRenderer::new(&shapes, infos.clone(), pal);
            if let Ok(t) = game.file("XFORM.TBL").map_err(e).and_then(|p| Flex::open(p).map_err(e)) {
                renderer.set_xforms(&t);
            }
            if let Ok(f) = game.file("SPRITES.VGA").map_err(e).and_then(|p| Flex::open(p).map_err(e)) {
                renderer.set_sprites(&f);
            }
            map.place_npcs(Some(3));
            map.keep_waiting();
            map.settle_heights(&col);
            let r = &renderer;
            map.apply_poses(&|s, f| r.has_frame(s, f));
            // 主角起始影格在 npc.dat 裡是特殊姿勢，改成面向南的站姿。
            if let Some(a) = map.npcs.first_mut() {
                a.facing = 16;
                a.stand(&|s, f| r.has_frame(s, f));
            }
            map.sync_npc_objects();
            let weights = game
                .file("WGTVOL.DAT")
                .ok()
                .and_then(|p| std::fs::read(p).ok())
                .map(|b| b.chunks(2).map(|c| (c[0], c.get(1).copied().unwrap_or(0))).unzip::<u8, u8, Vec<u8>, Vec<u8>>())
                .unwrap_or_default();
            let (weights, volumes) = weights;
            let mut names = vec![String::new(); 0x400];
            // 雜項名稱的範圍和 Exult 相同：黑門到 0x600、蛇島到 0x686。
            let misc_end = if game.kind == GameKind::SerpentIsle { 0x686 } else { 0x600 };
            let mut misc_names = vec![String::new(); misc_end - MISC_BASE];
            let mut messages = vec![String::new(); MISC_BASE - 0x400];
            if let Ok(entries) = game.file("TEXT.FLX").map_err(e).and_then(|p| rexult_data::text::read_text_flx(p).map_err(e)) {
                for t in entries {
                    if t.index < 0x400 {
                        names[t.index] = t.text;
                    } else if t.index < MISC_BASE {
                        messages[t.index - 0x400] = t.text;
                    } else if (MISC_BASE..misc_end).contains(&t.index) {
                        misc_names[t.index - MISC_BASE] = t.text;
                    }
                }
            }
            let frame_names = FrameNames::for_game(game.kind);
            let monsters = rexult_data::monsters::read_monsters(game).unwrap_or_default();
            let base_npcs = map.npcs.len();
            let weapons = rexult_data::monsters::read_weapons(game).unwrap_or_default();
            let armor = rexult_data::monsters::read_armor(game).unwrap_or_default();
            let ready = rexult_data::monsters::read_ready(game).unwrap_or_default();
            let mut shots = rexult_data::monsters::read_weapon_shots(game).unwrap_or_default();
            rexult_data::monsters::mark_charged(&mut shots, &|s| infos.get(s).class);
            let looks = rexult_data::projectile::Looks::load(game).unwrap_or_default();
            let powers = rexult_data::monsters::read_powers(game).unwrap_or_default();
            let explosives = rexult_data::monsters::read_explosives(game).unwrap_or_default();
            let ammo_family = rexult_data::monsters::read_ammo_family(game).unwrap_or_default();
            let ammo_damage = rexult_data::monsters::read_ammo_damage(game).unwrap_or_default();
            let damage_types = rexult_data::monsters::read_damage_types(game).unwrap_or_default();
            let hit_flags = rexult_data::monsters::read_hit_flags(game).unwrap_or_default();
            let immunity = Arc::new(rexult_data::monsters::read_armor_immunity(game).unwrap_or_default());
            let weapon_sfx = rexult_data::monsters::read_weapon_sfx(game).unwrap_or_default();
            let weapon_usecode = rexult_data::monsters::read_weapon_usecode(game).unwrap_or_default();
            let swing_styles = rexult_data::monsters::read_swing_styles(game).unwrap_or_default();
            let equip = rexult_data::monsters::read_equip(game).unwrap_or_default();
            let spell_items = rexult_data::monsters::read_spell_items(game).unwrap_or_default();
            let shared_infos = Arc::new(infos.clone());
            let shared_weapons = Arc::new(weapons.clone());
            let shared_armor = Arc::new(armor.clone());
            let shared_weights = Arc::new(weights.clone());
            Ok(Loaded {
                map,
                renderer,
                red,
                col,
                infos,
                shared_infos,
                shared_weapons,
                shared_armor,
                shared_weights,
                weights,
                volumes,
                misc_names,
                messages,
                frame_names,
                names,
                monsters,
                weapons,
                armor,
                shots,
                looks,
                weapon_sfx,
                weapon_usecode,
                spell_items,
                swing_styles,
                ammo_family,
                ammo_damage,
                damage_types,
                hit_flags,
                immunity,
                powers,
                explosives,
                equip,
                ready,
                base_npcs,
            })
        })();
        let talk = cx.new(|cx| TalkView::new(game, window, cx));
        if let Ok(l) = &data {
            talk.update(cx, |t, _| l.map.entombed_owners().into_iter().for_each(|n| t.set_npc_flag(n, 4)));
        }
        let sub = cx.subscribe(&talk, |this: &mut Self, _, _: &CloseTalk, cx| {
            this.talking = false;
            this.finish_object(cx);
            cx.notify();
        });
        // 法術書的法術旗標：主角身上的（含背包內）優先，否則用地圖上找到的那一本（BG 的主角之後會撿到它）。
        let data_book: Option<[u8; 9]> = data.as_ref().ok().and_then(|l| {
            fn find(v: &[rexult_data::state::Item]) -> Option<[u8; 9]> {
                v.iter().find_map(|i| i.circles.or_else(|| find(&i.children)))
            }
            l.map.npcs.first().and_then(|a| find(&a.items)).or_else(|| l.map.npcs.iter().find_map(|n| find(&n.items))).or_else(|| l.map.contents.values().find_map(|v| find(v)))
        });
        // 背包裡的東西提到最上層（其他袋子保持原樣，可以打開看）。
        let mut data = data;
        if let Ok(l) = &mut data {
            for n in l.map.npcs.iter_mut() {
                n.items = lift_backpack(std::mem::take(&mut n.items));
            }
        }
        let inv0: Vec<Item> = data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or_else(Vec::new, |a| a.items.clone());
        let mut v = Self {
            data,
            focus: cx.focus_handle(),
            image: None,
            stale: None,
            clock: 9 * 60,
            ticks: 0,
            day: 0,
            slot: 3,
            hour: 9,
            talk,
            talking: false,
            view_w: 960.0,
            view_h: 640.0,
            scale: 2,
            gump_art: GumpArt::new(game),
            sign_art: sign::SignArt::new(game),
            cursor_art: CursorArt::new(game),
            cursor_pos: None,
            status: "方向鍵移動；右鍵點一下走過去、按住朝滑鼠方向走；雙擊 NPC 或按空白鍵對話".into(),
            dirty: true,
            surface_bounds: Bounds::default(),
            pre_bounds: Bounds::default(),
            img_bounds: Bounds::default(),
            view_origin: (0, 0),
            glide: (0.0, 0.0),
            glide_at: Instant::now(),
            last_cam: (0, 0),
            last_step: Instant::now(),
            step_gap: 100,
            was_worn: Vec::new(),
            worn_seen: None,
            path: Vec::new(),
            right: RightMouse::default(),
            left_walk: None,
            next_step: Instant::now(),
            path_ms: PATH_STEP_MS,
            path_floor: 0,
            blocked_tries: 0,
            combat: false,
            combat_paused: false,
            show_spells: false,
            show_stats: false,
            split: None,
            spell_page: 0,
            confirm_quit: false,
            paperdoll: (game.kind == rexult_data::game::GameKind::SerpentIsle).then(|| Arc::new(rexult_data::paperdoll::Paperdoll::serpent_isle())),
            npc_view: None,
            shift_down: false,
            quitting: false,
            drag: None,
            gump_rects: Vec::new(),
            mouse_pos: Point::default(),
            lift_cutoff: 255,
            default_book: data_book,
            female: false,
            choosing: true,
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("聖者")),
            name_focused: false,
            search_focused: false,
            name_sub: None,
            front: Default::default(),
            cheats: Default::default(),
            cheat_search: cx.new(|cx| InputState::new(window, cx).placeholder("搜尋 NPC")),
            voice_captions: Default::default(),
            is_si: game.kind == rexult_data::game::GameKind::SerpentIsle,
            show_help: true,
            battle: 0,
            gore: Default::default(),
            hurt: Default::default(),
            sounds: Default::default(),
            flash: None,
            areas: Vec::new(),
            music: crate::audio::Music::new(game.static_dir.parent().unwrap_or(&game.static_dir), game.kind),
            name_override: Default::default(),
            inventory: inv0,
            pushed: None,
            conjured: Vec::new(),
            bag_rects: Vec::new(),
            win_off: Default::default(),
            swept_at: None,
            z: Vec::new(),
            next_win: 0,
            win_drag: None,
            cur_win: Win::Actor,
            cur_root: (0.0, 0.0),
            worn: Vec::new(),
            flights: Vec::new(),
            vortices: Vec::new(),
            chat_with: None,
            traps: Vec::new(),
            missiles: Vec::new(),
            ending: None,
            static_dir: game.static_dir.clone(),
            scorched: Default::default(),
            blasts: Vec::new(),
            bash: None,
            broken: Vec::new(),
            ambient_turn: 0,
            ambient_wait: 0,
            ambient_source: 0,
            ailments: Default::default(),
            slime_hp: Default::default(),
            seared: Default::default(),
            errands: Default::default(),
            trod: Default::default(),
            light: 0,
            ambient: false,
            time_stop: 0,
            camera: None,
            wizard_eye: 0,
            opened_doors: Vec::new(),
            theft: Default::default(),
            hunger: Default::default(),
            saves: Default::default(),
            last_cry: None,
            striding: false,
            telekinesis: None,
            area_art: None,
            cache_center: None,
            pending_attacks: Default::default(),
            labels: Vec::new(),
            weather: (0, 0),
            open: Vec::new(),
            show_inventory: false,
            closed_doors: Default::default(),
            idle: 0,
            rng: rexult_ui::talk_view::clock_seed(),
            session: None,
            save_path: {
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
                let code = if game.kind == rexult_data::game::GameKind::SerpentIsle { "si" } else { "bg" };
                home.join("Library/Application Support/rexult").join(format!("{code}.sav"))
            },
            pending_eggs: Vec::new(),
            scripts: Vec::new(),
            calls: Vec::new(),
            item_calls: Vec::new(),
            specials: Default::default(),
            key_walk: None,
            strode: Vec::new(),
            party_busy: Vec::new(),
            deaths: Vec::new(),
            revivals: Vec::new(),
            from_script: false,
            moves: Vec::new(),
            runs: Vec::new(),
            walks: Vec::new(),
            effects: Vec::new(),
            lightning: 0,
            quake: 0,
            restart: false,
            opening: None,
            dying: None,
            fainted: false,
            fade: Default::default(),
            napping: None,
            slept: Vec::new(),
            guards_wanted: false,
            auto: Default::default(),
            _sub: sub,
        };
        // 主角起點：npc.dat 的第 0 號角色。
        if let Ok(l) = &mut v.data {
            if let Some(a) = l.map.npcs.first_mut() {
                a.cur = (a.tx, a.ty);
            }
            l.map.sync_npc_objects();
            v.closed_doors = l.map.closed_door_tiles(&l.infos);
        }
        // 主角移動計時器（滑鼠路徑、按住右鍵）。
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(10)).await;
            if this.update(cx, |t, cx| t.avatar_tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        // usecode script 計時器（Exult 的標準影格時間）。
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            if this.update(cx, |t, cx| t.script_tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        // 飛彈計時器（Exult 每半個標準影格走一步）。
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
            if this.update(cx, |t, cx| t.missile_tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        // 水、火和動畫物件（Exult 每 0.1 秒一格，這裡 0.2 秒重畫一次）。
        let started = Instant::now();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            let phase = (started.elapsed().as_millis() / 100) as u32;
            if this.update(cx, |t, cx| t.animate(phase, cx)).is_err() {
                break;
            }
        })
        .detach();
        // NPC 日程計時器。
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            if this.update(cx, |t, cx| t.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        v.auto_equip();
        v.name_sub = Some(cx.subscribe(&v.name_input, |t: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) && t.choosing {
                let female = t.female;
                t.start_game(female, cx);
            }
        }));
        // 開程式先播片頭，看完（或按掉）進主選單。
        v.begin_intro(cx);
        // 弱參考：換遊戲後這個畫面要能整個丟掉（計時器跟著停）。
        let e = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            e.update(cx, |t, cx| {
                if t.quitting {
                    return true;
                }
                t.confirm_quit = true;
                cx.notify();
                false
            })
            .unwrap_or(true)
        });
        v
    }

    /// 由編輯器提供依目前譯文產生的 usecode 補丁。
    pub fn set_patch(&mut self, patch: Option<Vec<u8>>, cx: &mut Context<Self>) {
        self.talk.update(cx, |t, _| t.set_patch(patch));
    }

    /// 有另一套遊戲可以換時，主選單多一個「返回」。
    pub fn set_can_leave(&mut self, can_leave: bool) {
        self.front.can_leave = can_leave;
    }

    pub fn set_voice_captions(&mut self, captions: rexult_data::translation::VoiceCaptions) {
        self.voice_captions = captions;
    }

    /// 告示牌的中文說明。
    pub fn set_sign_captions(&mut self, captions: std::collections::HashMap<String, String>) {
        self.sign_art.captions = captions;
    }

    fn avatar(&self) -> Option<(u16, u16)> {
        self.data.as_ref().ok()?.map.npcs.first().map(|a| a.cur)
    }

    /// usecode 要念的語音。
    fn play_speech(&mut self, cx: &mut Context<Self>) {
        if let Some(track) = self.talk.update(cx, |t, _| t.take_speech()) {
            self.music.speak(track);
        }
        if let Some(won) = self.talk.update(cx, |t, _| t.take_endgame()) {
            self.begin_ending(won, cx);
        }
    }

    /// 走遠後清掉暫時物件（劇情的火焰之類）。usecode 對話或拖拉地上東西時先不清：它們記著物件在清單裡的位置。
    fn sweep_temporary(&mut self, cx: &mut Context<Self>) {
        if self.session.is_some() || matches!(self.drag, Some(Drag { src: DragSrc::World(..), .. })) {
            return;
        }
        let Some(now) = self.avatar() else { return };
        let Some(before) = self.swept_at.replace(now) else { return };
        let Ok(l) = &mut self.data else { return };
        let monsters = l.map.cull_monsters(l.base_npcs, before, now);
        for &i in &monsters {
            // 盤問中的衛兵一併走人。
            if let Some(n) = l.map.npcs.get_mut(i) {
                n.action = None;
            }
            self.specials.remove(&i);
        }
        if !monsters.is_empty() {
            l.map.sync_npc_objects();
            self.dirty = true;
            cx.notify();
        }
        let gone = l.map.cull_temporary(before, now);
        if gone.is_empty() {
            return;
        }
        if gone.iter().any(|o| l.infos.get(o.shape).solid) {
            l.col = Arc::new(Collision::build(&l.map, &l.infos));
            self.closed_doors = l.map.closed_door_tiles(&l.infos);
        }
        self.open.retain(|o| !matches!(o.r.root, Root::World(k) if gone.iter().any(|g| (g.tx, g.ty, g.tz, g.shape) == k)));
        self.dirty = true;
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        // 視窗沒在重畫（被遮住）時也要出聲。
        self.play_speech(cx);
        if self.ending.is_some() {
            self.music.hush_ambient();
            self.step_ending(cx);
            return;
        }
        if self.talking || self.choosing {
            return; // 對話與選擇性別時世界暫停。
        }
        if self.paused() {
            return;
        }
        self.close_door_behind(cx);
        self.open_doors_for_npcs(cx);
        self.sweep_temporary(cx);
        if self.opening.is_none() {
            // 重新開始時不重播當下正在跑的 script。
            self.opening = self.capture_state(cx).map(|s| rexult_data::save::SaveData { tasks: None, ..s });
        }
        let story = self.dying.is_some() || !self.calls.is_empty() || self.scripts.iter().any(|r| self.story_script(r)) || self.session.is_some();
        if self.fade.watch(story) {
            cx.notify();
        }
        self.ticks = self.ticks.wrapping_add(1);
        let minute = u32::from(self.ticks.is_multiple_of(TICKS_PER_MINUTE));
        self.advance_clock(minute, cx);
        if self.wizard_eye > 0 {
            self.wizard_eye -= 1;
            if self.wizard_eye == 0 {
                self.end_wizard_eye(cx);
            }
        }
        self.light = self.light.saturating_sub(minute);
        if self.weather.0 != 0 {
            self.weather.1 = self.weather.1.saturating_sub(minute);
            if self.weather.1 == 0 {
                self.weather.0 = 0;
            }
            self.dirty = true;
        }
        if !self.labels.is_empty() {
            for l in &mut self.labels {
                l.age += 1;
            }
            self.labels.retain(|l| l.age < LABEL_TICKS);
            cx.notify();
        }
        // 時間停止：時鐘、NPC、戰鬥都不動；主角照走（另一個計時器）。
        if self.time_stop > 0 {
            self.time_stop -= 1;
            return;
        }
        let slot = (self.clock / 180) as u8;
        let hour = (self.clock / 60) as u8;
        let Ok(l) = &mut self.data else { return };
        if slot != self.slot || hour != self.hour {
            self.slot = slot;
            self.hour = hour;
            let reqs = l.map.request_paths(slot);
            if !reqs.is_empty() {
                let col = l.col.clone();
                cx.spawn(async move |this, cx| {
                    let done = cx
                        .background_executor()
                        .spawn(async move {
                            let n = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
                            let chunk = reqs.len().div_ceil(n).max(1);
                            std::thread::scope(|sc| {
                                let hs: Vec<_> = reqs
                                    .chunks(chunk)
                                    .map(|c| {
                                        let col = &col;
                                        sc.spawn(move || c.iter().map(|r| (r.clone(), col.find_path(r.from, r.goal, r.z, 400_000))).collect::<Vec<_>>())
                                    })
                                    .collect();
                                hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect::<Vec<_>>()
                            })
                        })
                        .await;
                    this.update(cx, |t, cx| {
                        if let Ok(l) = &mut t.data {
                            for (r, p) in done {
                                l.map.apply_path(&r, p);
                            }
                            l.map.settle_heights(&l.col);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        self.wear_off();
        self.ambient_tick();
        self.bash_tick(cx);
        // 死亡流程中敵人不再追打（Exult 不打死者）。
        if self.dying.is_none() {
            self.foes_tick(cx);
            self.traps_tick();
            self.blast_tick(cx);
            self.fields_tick(cx);
            self.status_tick(cx);
            self.split_slimes();
            self.apply_god_mode();
            self.check_avatar_death();
        }
        self.mend_party();
        self.avatar_posture();
        self.watch_nap();
        if !self.avatar_down() {
            self.auto_fight(cx);
        }
        if self.dying.is_none() {
            self.hunger_tick(cx);
            self.drip();
        }
        let hidden = !self.is_si && self.frozen(cx);
        let Ok(l) = &mut self.data else { return };
        // 隊伍成員平常照隊形跟著主角的每一步（[`Self::party_step`]）；
        // 落後超出隊形範圍才尋路追上，太遠就傳送到身邊。
        if let Some(&(ax, ay)) = l.map.npcs.first().map(|a| &a.cur) {
            let az = l.map.npcs[0].tz;
            let col = l.col.clone();
            let busy = &self.party_busy;
            let walks = &self.walks;
            // 行進中站在船上的人不要自己走動。
            let riding = l.map.moving_barge().map(|i| l.map.riders(i)).unwrap_or_default();
            for (_, n) in l
                .map
                .npcs
                .iter_mut()
                .enumerate()
                .skip(1)
                .filter(|(i, n)| n.follow && !n.unused && !n.scripted && !n.out_cold() && !busy.contains(i) && !walks.iter().any(|w| w.npc == *i) && !riding.contains(i))
            {
                let d = rexult_data::map::dist(n.cur, (ax, ay));
                n.action = None;
                if d > 24 {
                    n.cur = (ax, ay);
                    n.tz = az;
                    n.path.clear();
                    n.path_goal = None;
                } else if d > 7 || n.tz.abs_diff(az) > 2 {
                    let stale = n.path_goal.is_none_or(|g| rexult_data::map::dist(g, (ax, ay)) > 1) || n.path.is_empty();
                    if stale {
                        match col.find_path_to(n.cur, (ax, ay), n.tz as i32, az as i32, 20_000) {
                            Some(mut p) if p.len() > 1 => {
                                p.reverse();
                                p.remove(0); // 不走進主角那一格
                                n.path_goal = p.first().copied();
                                n.path = p;
                            }
                            _ => {
                                n.path.clear();
                                n.path_goal = None;
                            }
                        }
                    }
                } else if d <= 6 {
                    n.path.clear();
                    n.path_goal = None;
                }
            }
        }
        let r = &l.renderer;
        let has = |s, f| r.has_frame(s, f);
        let mut approaching = None;
        l.map.lost_patrol_loiters = self.is_si;
        l.map.eye = self.camera.and_then(|(npc, ..)| npc).and_then(|n| l.map.npcs.get(n)).map(|n| n.cur);
        if let Some(at) = l.map.npcs.first().map(|a| a.cur) {
            let rng = &mut self.rng;
            approaching = l.map.roam_npcs(&l.col, &self.closed_doors, at, &mut |n| {
                *rng ^= *rng << 13;
                *rng ^= *rng >> 7;
                *rng ^= *rng << 17;
                (*rng % n.max(1) as u64) as u32
            });
        }
        l.map.hide_avatar = hidden;
        l.map.advance_npcs(1, &l.col, &has);
        l.map.assign_furniture(&l.infos, &has);
        if std::mem::take(&mut l.map.reshaped) {
            l.col = Arc::new(Collision::build(&l.map, &l.infos));
        }
        self.dirty = true;
        cx.notify();
        if let Some(n) = approaching {
            self.hail(n, cx);
        }
        if let Some(n) = self.chat_with {
            if self.hail(n, cx) {
                self.chat_with = None;
            }
        }
        self.schedule_chatter();
        self.errands_tick(cx);
        self.drop_temporaries(cx);
        self.proximity(cx);
    }

    /// NPC 的「靠近」usecode（事件 0）：多半是自言自語，有些會觸發劇情。一次一個，劇情進行中就略過。
    fn proximity(&mut self, cx: &mut Context<Self>) {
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
        let watched = self.camera.and_then(|(npc, ..)| npc);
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
    fn hail(&mut self, n: usize, cx: &mut Context<Self>) -> bool {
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
    fn eggs_under(&mut self, (x, y, z): (u16, u16, u8), cx: &mut Context<Self>) {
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

    /// 主角走一步；`turn_first` 時面向不同只轉身。回傳是否真的移動了。
    fn step(&mut self, dx: i32, dy: i32, turn_first: bool, cx: &mut Context<Self>) -> bool {
        if self.avatar_down() || self.paused() {
            return false;
        }
        if self.frozen(cx) && !self.led() {
            self.path.clear();
            return false;
        }
        let Ok(l) = &mut self.data else { return false };
        // 走動打斷出手的動作。
        if let Some(a) = l.map.npcs.first_mut() {
            a.strike.clear();
        }
        // Exult 的 `is_really_blocked` → `move_aside`：擋路的隊友先閃到旁邊（左鍵路徑、右鍵、方向鍵都適用）。
        if let Some(a) = l.map.npcs.first() {
            let (ax, ay, z) = (a.cur.0 as i32, a.cur.1 as i32, a.tz as i32);
            // 轉身那一步不算移動。
            if !turn_first {
                let mut need = vec![(ax + dx, ay + dy)];
                if dx != 0 && dy != 0 {
                    need.extend([(ax + dx, ay), (ax, ay + dy)]);
                }
                if need.iter().all(|&(x, y)| l.col.lift_at(x, y, z, 3).is_some()) {
                    for &(x, y) in &need {
                        let Some(i) = l.map.npcs.iter().position(|n| n.follow && n.num != 0 && !n.unused && n.cur == (rexult_data::map::wrap(x), rexult_data::map::wrap(y))) else { continue };
                        let free = |p: (i32, i32)| {
                            p != (ax, ay)
                                && !need.contains(&p)
                                && !self.closed_doors.contains(&(rexult_data::map::wrap(p.0), rexult_data::map::wrap(p.1)))
                                && l.col.lift_at(p.0, p.1, z, 3).is_some()
                                && !l.map.npcs.iter().any(|n| !n.unused && n.shape != 0 && n.cur == (rexult_data::map::wrap(p.0), rexult_data::map::wrap(p.1)))
                        };
                        // 先試與前進方向垂直的兩格，再試其他鄰格。
                        let to =
                            [(-dy, dx), (dy, -dx), (1, 1), (-1, 1), (1, -1), (-1, -1), (1, 0), (-1, 0), (0, 1), (0, -1)].iter().map(|&(mx, my)| (x + mx, y + my)).find(|&p| p != (x, y) && free(p));
                        if let Some((tx, ty)) = to {
                            let n = &mut l.map.npcs[i];
                            n.cur = (rexult_data::map::wrap(tx), rexult_data::map::wrap(ty));
                            n.path.clear();
                            n.path_goal = None;
                        }
                    }
                }
            }
        }
        // 同一層樓的門（開著的門板也擋路）。
        let closed = l.map.npcs.first().map(|a| l.map.door_tiles_near(&l.infos, (a.cur.0, a.cur.1, a.tz), 2)).unwrap_or_default();
        // 其他角色佔的格子（主角不能穿過去）。
        let others: Vec<(u16, u16, u8)> = l.map.npcs.iter().filter(|n| n.num != 0 && !n.unused && n.shape != 0).map(|n| n.display_pos()).collect();
        let Some(a) = l.map.npcs.first_mut() else { return false };
        let r = &l.renderer;
        let has = |s, f| r.has_frame(s, f);
        self.idle = 0;
        let (nx, ny) = (a.cur.0 as i32 + dx, a.cur.1 as i32 + dy);
        let want = if dy.abs() >= dx.abs() {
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
        if turn_first && a.facing != want {
            // 面向不同：這一步只轉身，不移動
            a.facing = want;
            a.stand(&has);
            l.map.sync_npc_objects();
            self.dirty = true;
            cx.notify();
            return false;
        }
        let z = a.tz as i32;
        // 該格站得上去的話回傳新高度（可踏上 1 階、掉下 1 階，與 Exult 相同）；關著的門擋路。
        let lift = |x: i32, y: i32| -> Option<i32> {
            let at = (rexult_data::map::wrap(x), rexult_data::map::wrap(y));
            if closed.contains(&at) || others.iter().any(|&(ox, oy, oz)| (ox, oy) == at && (oz as i32 - z).abs() <= 2) {
                return None;
            }
            l.col.lift_at(x, y, z, 3)
        };
        let diagonal_ok = dx == 0 || dy == 0 || (lift(a.cur.0 as i32 + dx, a.cur.1 as i32).is_some() && lift(a.cur.0 as i32, a.cur.1 as i32 + dy).is_some());
        let target = if diagonal_ok { lift(nx, ny) } else { None };
        let moved = target.is_some();
        // 走不過去只轉身，不換腳。
        if moved {
            a.walk_frame(dx, dy, &has);
        } else {
            a.turn(dx, dy);
            a.stand(&has);
        }
        let from = (a.cur.0 as i32, a.cur.1 as i32);
        if let Some(nz) = target {
            let now = Instant::now();
            let gap = now.duration_since(self.last_step).as_millis() as u64;
            self.step_gap = if gap > 450 { 100 } else { gap.clamp(50, 450) };
            self.last_step = now;
            a.cur = (rexult_data::map::wrap(nx), rexult_data::map::wrap(ny));
            a.tz = nz.clamp(0, 255) as u8;
            self.party_step((dx, dy), cx);
            self.hatch_eggs((rexult_data::map::wrap(nx).into(), rexult_data::map::wrap(ny).into(), nz), from, cx);
        }
        if let Ok(l) = &mut self.data {
            l.map.sync_npc_objects();
        }
        self.dirty = true;
        cx.notify();
        moved
    }

    /// 聖者走了一步：隊友照隊形各走一步（[`formation`]）。
    fn party_step(&mut self, dir: (i32, i32), cx: &mut Context<Self>) {
        let party = self.talk.read(cx).party();
        let Ok(l) = &mut self.data else { return };
        let riding = l.map.moving_barge().map(|i| l.map.riders(i)).unwrap_or_default();
        // 打鬥中、劇情操控中、正在尋路追上的人不入列。
        let members: Vec<usize> = party
            .iter()
            .filter_map(|&num| l.map.npcs.iter().position(|n| n.num != 0 && n.num == num))
            .filter(|&i| {
                let n = &l.map.npcs[i];
                n.follow && !n.unused && !n.scripted && !n.out_cold() && n.path.is_empty() && !self.party_busy.contains(&i) && !riding.contains(&i) && !self.walks.iter().any(|w| w.npc == i)
            })
            .collect();
        let spot = |n: &Npc| (i32::from(n.cur.0), i32::from(n.cur.1), i32::from(n.tz));
        let Some(avatar) = l.map.npcs.first().map(spot) else { return };
        let spots: Vec<formation::Spot> = members.iter().map(|&i| spot(&l.map.npcs[i])).collect();
        let taken: Vec<formation::Spot> = l.map.npcs.iter().enumerate().filter(|(i, n)| !n.unused && n.shape != 0 && !members.contains(i)).map(|(_, n)| spot(n)).collect();
        let closed = &self.closed_doors;
        let col = &l.col;
        let lift = |x: i32, y: i32, z: i32| {
            if closed.contains(&(rexult_data::map::wrap(x), rexult_data::map::wrap(y))) {
                return None;
            }
            col.lift_at(x, y, z, 3)
        };
        let r = &l.renderer;
        let has = |s, f| r.has_frame(s, f);
        for m in formation::follow(avatar, dir, &spots, &taken, &lift) {
            let Some(&i) = members.get(m.member) else { continue };
            let n = &mut l.map.npcs[i];
            let (Ok(x), Ok(y)) = (u16::try_from(m.to.0), u16::try_from(m.to.1)) else { continue };
            n.cur = (x, y);
            n.tz = m.to.2.clamp(0, 255) as u8;
            n.path.clear();
            n.path_goal = None;
            n.action = None;
            n.walk_frame(rexult_data::map::delta(m.from.0, m.to.0).signum(), rexult_data::map::delta(m.from.1, m.to.1).signum(), &has);
            n.led = true;
            if !self.strode.contains(&i) {
                self.strode.push(i);
            }
        }
    }

    /// 滑鼠位置 → 世界像素。
    /// 主角的防護值：背包裡最好的 4 件護甲相加（簡化的自動穿戴）。
    fn avatar_prot(&self) -> i64 {
        let Ok(l) = &self.data else { return 0 };
        armor_of(&l.armor, self.worn_shapes().into_iter())
    }

    /// 聖者頭上是山（Exult `is_in_dungeon`）。
    fn avatar_in_dungeon(&self) -> bool {
        let Ok(l) = &self.data else { return false };
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        self.lift_cutoff != 255 && l.map.npcs.first().is_some_and(|a| l.map.in_dungeon(kind, &l.infos, (a.cur.0, a.cur.1, a.tz)))
    }

    /// 聖者周圍的亮度：隊伍身上點著的東西，加上附近地上的燈和火。
    fn light_around(&self, l: &Loaded, (ax, ay): (u16, u16), lift_cutoff: u8, dungeon: bool) -> u32 {
        use rexult_data::light::{brightness, strength};
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let lit = |shape: u16, frame: u8, x: u16, y: u16| {
            strength(brightness(kind, shape, frame), rexult_data::map::delta(ax.into(), x.into()).unsigned_abs() as u16, rexult_data::map::delta(ay.into(), y.into()).unsigned_abs() as u16)
        };
        // 隊伍裡的人只算拿著、穿著的；掛在腰帶上的不算（Exult `refigure_gear`）。
        let mine: u32 =
            self.worn.iter().filter(|w| w.0 != rexult_data::monsters::slot::BELT).filter_map(|w| self.inventory.iter().find(|i| i.shape == w.1)).map(|i| lit(i.shape, i.frame, ax, ay)).sum();
        let party: u32 = l
            .map
            .npcs
            .iter()
            .skip(1)
            .filter(|n| n.follow && !n.unused)
            .flat_map(|n| {
                self.npc_worn(&n.items).into_iter().filter(|w| w.0 != rexult_data::monsters::slot::BELT).filter_map(|(_, at)| n.items.get(at)).map(|i| lit(i.shape, i.frame, n.cur.0, n.cur.1))
            })
            .sum();
        let (cx, cy) = (ax as usize / 16, ay as usize / 16);
        let ground: u32 = rexult_data::map::chunks_near(cx as i32 * 16 + 8, cy as i32 * 16 + 8, 32)
            .flat_map(|c| l.map.objects.get(c).into_iter().flatten())
            .filter(|o| o.kind != rexult_data::map::ObjKind::Npc && o.tz < lift_cutoff)
            // 地城裡只算地城裡的燈，外面只算外面的；燈只看平面位置，掛多高不管（Exult `is_dungeon`）。
            .filter(|o| brightness(kind, o.shape, o.frame) > 0 && l.map.in_dungeon(kind, &l.infos, (o.tx, o.ty, 0)) == dungeon)
            .map(|o| lit(o.shape, o.frame, o.tx, o.ty))
            .sum();
        mine + party + ground
    }

    /// 仍在背包裡的穿戴物 shape。
    fn worn_shapes(&self) -> Vec<u16> {
        self.worn.iter().filter(|w| self.inventory.iter().any(|i| i.shape == w.1)).map(|w| w.1).collect()
    }

    /// 依 `READY.DAT` 自動穿戴：每個欄位挑防護／傷害最高的；雙手武器與單手互斥。
    fn auto_equip(&mut self) {
        use rexult_data::monsters::slot::*;
        let Ok(l) = &self.data else { return };
        let mut cand: Vec<(i64, u8, u16)> = self
            .inventory
            .iter()
            .filter_map(|i| {
                let s = i.shape;
                let sl = *l.ready.get(&s)?;
                (sl != NONE).then(|| (l.weapons.get(&s).copied().unwrap_or(0).max(l.armor.get(&s).copied().unwrap_or(0)) as i64, sl, s))
            })
            .collect();
        cand.sort_by_key(|a| std::cmp::Reverse(a.0));
        self.worn.clear();
        for (_, sl, s) in cand {
            let busy = |w: &[(u8, u16)], x: u8| w.iter().any(|e| e.0 == x);
            let ok = match sl {
                BOTH => !busy(&self.worn, LHAND) && !busy(&self.worn, RHAND) && !busy(&self.worn, BOTH),
                LHAND | RHAND => !busy(&self.worn, sl) && !busy(&self.worn, BOTH),
                _ => !busy(&self.worn, sl),
            };
            if ok {
                self.worn.push((sl, s));
            }
        }
    }

    /// 穿上或脫下背包第 `n` 件。
    fn toggle_equip(&mut self, n: usize, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        use rexult_data::monsters::slot::{clashes, NAMES, NONE};
        let Some((shape, frame, quality)) = self.inventory.get(n).map(|i| (i.shape, i.frame, i.quality)) else { return };
        let name = self.object_name(shape, frame, Some(quality), 1);
        // 同款有好幾件時，要穿的那件排到最前面（`worn` 只記 shape，取第一件）。
        let first = self.inventory.iter().position(|i| i.shape == shape).unwrap_or(n);
        let Ok(l) = &self.data else { return };
        let sl = l.ready.get(&shape).copied().unwrap_or(NONE);
        if sl == NONE {
            self.status = format!("{name}不能穿戴").into();
        } else if n == first && self.worn.iter().any(|w| w.1 == shape) {
            self.worn.retain(|w| w.1 != shape);
            self.status = format!("脫下了{name}").into();
        } else {
            self.worn.retain(|w| !clashes(sl, w.0));
            self.worn.retain(|w| w.1 != shape);
            self.worn.push((sl, shape));
            // 容器不換位置：開著的袋子視窗是用索引記的。
            if l.infos.get(shape).class != 6 {
                self.inventory.swap(first, n);
            }
            self.status = format!("裝備了{name}（{}）", NAMES[sl as usize]).into();
        }
        cx.notify();
    }

    fn hp_text(&self) -> String {
        self.data
            .as_ref()
            .ok()
            .and_then(|l| l.map.npcs.first())
            .map_or(String::new(), |a| format!("HP {}/{}　MP {}/{}　防護 {}", a.props[3], a.props[0].max(a.props[3]), a.props[5], a.props[6], self.avatar_prot()))
    }

    fn rand(&mut self, n: u32) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % n.max(1) as u64) as u32
    }

    /// 換編號 `num` 的攻擊方式。usecode 虛擬機的那份為準，NPC 身上的給戰鬥和按鈕看。
    fn set_mode(&mut self, num: usize, mode: u8, cx: &mut Context<Self>) {
        self.talk.update(cx, |t, _| t.set_attack_mode(num, mode));
        if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.iter_mut().find(|n| n.num == num)) {
            n.attack_mode = mode;
        }
    }

    /// 人物視窗上的戰鬥模式按鈕（`GUMPS.VGA` 12，影格就是模式）。按一下換下一個；手動只有聖者能選。
    fn mode_button(&mut self, num: usize, (ox, oy): (f32, f32), cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let k = self.scale as f32;
        let mode = self.data.as_ref().ok()?.map.npcs.iter().find(|n| n.num == num)?.attack_mode;
        let (ax, ay) = if self.is_si { (75.0, 140.0) } else { (48.0, 132.0) };
        let (im, w, h, xl, ya) = self.gump_art.get(true, 12, mode)?;
        let count = if num == 0 { 10 } else { 9 };
        let button = div().id(("combat-mode", num)).absolute().left(px(ox + ax * k - xl)).top(px(oy + ay * k - ya)).w(px(w)).h(px(h)).cursor_pointer().child(img(im).w(px(w)).h(px(h))).on_click(
            cx.listener(move |t, _, _, cx| {
                let next = (mode + 1) % count;
                t.set_mode(num, next, cx);
                t.status = format!("攻擊方式：{}", MODE_NAMES.get(usize::from(next)).copied().unwrap_or("")).into();
                cx.notify();
            }),
        );
        Some(button.into_any_element())
    }

    /// 手上最強的武器能打多遠；遠程武器要有彈藥。
    fn weapon_reach(&self) -> Option<Reach> {
        let l = self.data.as_ref().ok()?;
        let best = self.wielded_weapon();
        let mut reach = Reach { range: 2, ammo: None, thrown: None };
        if let Some(ws) = best {
            let bomb = l.explosives.contains_key(&ws);
            if let Some(sh) = l.shots.get(&ws).filter(|s| (1..=2).contains(&s.uses) && (s.range > 2 || bomb)) {
                reach.thrown = self.inventory.iter().position(|i| i.shape == ws);
                if reach.thrown.is_some() {
                    reach.range = (sh.range as i32).clamp(2, 12);
                    // 爆炸性的投擲物資料裡射程是 0：照 Exult 用力量與戰鬥值的較小者算（好投擲的加倍）。
                    if bomb {
                        let arm = l.map.npcs.first().map_or(0, |a| a.props[0].min(a.props[4]));
                        let thrown = arm * i64::from(sh.uses);
                        reach.range = thrown.clamp(2, 31).max(i64::from(sh.range)) as i32;
                    }
                }
            }
            // 法杖之類不用彈藥的遠程武器，射程照表。
            if let Some(sh) = l.shots.get(&ws).filter(|s| s.uses == 3 && s.ammo == -2) {
                reach.range = (sh.range as i32).clamp(2, 16);
            }
            if let Some(sh) = l.shots.get(&ws).filter(|s| s.uses == 3 && s.ammo > 0) {
                let fam = sh.ammo as u16;
                reach.ammo = self.inventory.iter().position(|i| l.ammo_family.get(&i.shape) == Some(&fam));
                if reach.ammo.is_some() {
                    reach.range = (sh.range as i32).clamp(2, 16);
                }
            }
        }
        Some(reach)
    }

    /// 聖者手上傷害最高、還能用的武器（沒充能的法杖不算）。
    fn wielded_weapon(&self) -> Option<u16> {
        let l = self.data.as_ref().ok()?;
        self.worn
            .iter()
            .filter(|w| self.inventory.iter().any(|i| i.shape == w.1 && combat::usable(l.shots.get(&w.1), i.quality)))
            .filter_map(|w| l.weapons.get(&w.1).map(|&dm| (dm, w.1)))
            .max()
            .map(|w| w.1)
    }

    /// 出手一次扣掉 `weapon` 的充能，用完就從身上拿掉。
    fn drain_weapon(&mut self, weapon: u16) {
        let Ok(l) = &self.data else { return };
        let shot = l.shots.get(&weapon);
        let Some(k) = self.inventory.iter().position(|i| i.shape == weapon && combat::usable(shot, i.quality)) else { return };
        if self.inventory.get_mut(k).is_some_and(|it| combat::spend_charge(shot, it)) {
            self.inventory.remove(k);
            if !self.inventory.iter().any(|i| i.shape == weapon) {
                self.worn.retain(|w| w.1 != weapon);
            }
            fix_open(&mut self.open, &ContRef::top(Root::Inv), k);
        }
    }

    /// 出手的聲音：先用武器的，沒有才用這種怪物自己的。
    /// 第 `npc` 號朝 `to` 出手：播舉武器、揮下的動作。
    fn begin_strike(&mut self, npc: usize, weapon: Option<u16>, to: (u16, u16), shooting: bool) {
        let Ok(l) = &mut self.data else { return };
        let style = weapon.and_then(|w| l.swing_styles.get(&w)).copied().unwrap_or(2);
        if let Some(n) = l.map.npcs.get_mut(npc).filter(|n| !n.scripted && !n.unused) {
            n.begin_strike(to, rexult_data::monsters::swing_frames(style, shooting));
        }
    }

    /// 播出手動作的下一格（跟著 script 計時器走）。
    pub(super) fn strike_tick(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &mut self.data else { return };
        if l.map.npcs.iter().all(|n| n.strike.is_empty()) {
            return;
        }
        let r = &l.renderer;
        for n in l.map.npcs.iter_mut().filter(|n| !n.strike.is_empty()) {
            n.step_strike(&|s, f| r.has_frame(s, f));
        }
        l.map.sync_npc_objects();
        self.dirty = true;
        cx.notify();
    }

    fn swing_sound(&self, npc: usize, weapon: Option<u16>) -> Option<i64> {
        let l = self.data.as_ref().ok()?;
        let own = || l.map.npcs.get(npc).and_then(|n| l.monsters.get(&n.shape)).and_then(|m| m.sfx);
        weapon.and_then(|w| l.weapon_sfx.get(&w).copied()).or_else(own).map(i64::from)
    }

    /// 主角攻擊 NPC `num`：距離 2 格內才打得到；命中看敏捷，傷害看力量；打死就倒下並掉出隨身物品。
    fn attack(&mut self, num: usize, cx: &mut Context<Self>) {
        // 命中一顆、傷害三顆。
        let dice: [u32; 4] = [(); 4].map(|_| self.rand(1 << 16));
        let arm = self.weapon_reach();
        let wielded = self.wielded_weapon();
        // 弓弩：有箭就貼身也射（Exult）；沒箭了空手打。
        let bow = wielded.is_some_and(|w| self.data.as_ref().is_ok_and(|l| combat::needs_ammo(&l.shots, w)));
        let dry = bow && arm.as_ref().is_some_and(|r| r.ammo.is_none());
        let wielded = wielded.filter(|_| !dry);
        let bow = bow && !dry;
        let sound = self.swing_sound(0, wielded);
        // 箭和彈藥的能力：消耗掉之前先記下外形。
        let ammo = arm.as_ref().and_then(|r| r.ammo).and_then(|k| self.inventory.get(k)).map(|i| i.shape);
        let power_dice: [u32; 6] = [(); 6].map(|_| self.rand(30));
        // 揮空也有出手聲，要在判定命中之前排進去。
        let wand = wielded.is_some_and(|w| self.data.as_ref().is_ok_and(|l| l.shots.get(&w).is_some_and(|s| s.uses == 3 && s.ammo == -2)));
        let shooting = wand || arm.as_ref().is_some_and(|r| r.thrown.is_some() || r.ammo.is_some());
        let swing_wait = sounds::swing_delay(self.strike_len(wielded, shooting), shooting);
        let Ok(l) = &mut self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let (apos, az, str_, skill, intelligence) = (a.cur, a.tz, combat::effective(a, 0), combat::effective(a, 4), combat::effective(a, 2));
        let Some(Reach { range: reach, ammo: spend, thrown }) = arm else { return };
        let Some(t) = l.map.npcs.iter_mut().find(|n| n.num == num && !n.unused) else { return };
        let d = rexult_data::map::dist(t.cur, apos);
        if d > reach {
            self.status = format!("{}太遠了", t.name).into();
            cx.notify();
            return;
        }
        let note = if dry { "（彈藥用完，空手打）" } else { "" };
        // 飛出去的一擊：隔得遠，或是用弓弩。
        let loosed = d > 2 || bow || wand;
        // 隔著牆或關著的門打不到；這裡就擋下，箭和投擲物不會消耗。
        let closed = &self.closed_doors;
        if d > 1 && !l.col.clear_line((apos.0 as i32, apos.1 as i32), (t.cur.0 as i32, t.cur.1 as i32), az as i32, &|x, y| closed.contains(&(x as u16, y as u16))) {
            self.status = format!("打不到{}，中間有東西擋著", t.name).into();
            cx.notify();
            return;
        }
        let (aim, shooting) = (t.cur, wand || thrown.is_some() || spend.is_some());
        let style = wielded.and_then(|w| l.swing_styles.get(&w)).copied().unwrap_or(2);
        if let Some(me) = l.map.npcs.first_mut() {
            me.begin_strike(aim, rexult_data::monsters::swing_frames(style, shooting));
        }
        let Some(t) = l.map.npcs.iter_mut().find(|n| n.num == num && !n.unused) else { return };
        // 飛行物的畫面等這段借用結束再放出去。
        let mut flight = None;
        if loosed {
            let mut removed = Vec::new();
            let comes_back = wielded.and_then(|w| l.shots.get(&w)).is_some_and(|s| s.returns);
            flight = wielded.map(|w| (t.cur, w, comes_back));
            if let (Some(k), None) = (thrown.filter(|_| !comes_back), spend) {
                // 投擲：丟出一件，落在目標腳邊。
                let (shape, frame) = (self.inventory[k].shape, self.inventory[k].frame);
                if self.inventory[k].quantity > 1 {
                    self.inventory[k].quantity -= 1;
                } else {
                    self.inventory.remove(k);
                    self.worn.retain(|w| w.1 != shape);
                    removed.push(k);
                }
                // 會爆炸的投擲物不會落地（Exult 投射物爆掉）。
                if !l.explosives.contains_key(&shape) {
                    let (x, y, z) = (t.cur.0, t.cur.1, t.tz);
                    l.map.objects[(y as usize / 16) * 192 + x as usize / 16].push(rexult_data::map::FixedObject {
                        kind: rexult_data::map::ObjKind::Loose,
                        tx: x,
                        ty: y,
                        tz: z,
                        shape,
                        frame,
                        quality: 0,
                        temporary: false,
                    });
                }
            }
            if let Some(k) = spend {
                if self.inventory[k].quantity > 1 {
                    self.inventory[k].quantity -= 1;
                } else {
                    self.inventory.remove(k);
                    removed.push(k);
                }
            }
            for k in removed {
                fix_open(&mut self.open, &ContRef::top(Root::Inv), k);
            }
        }
        // 爆炸性的武器和箭：不管準不準都在目標那裡炸開。彈藥和投擲物要真的射出去才算。
        let at = (t.cur.0, t.cur.1, t.tz);
        let ammo_shot = ammo.filter(|_| loosed);
        // 會丟的爆炸物貼身時拿在手上打，不引爆。
        let throwable = wielded.and_then(|w| l.shots.get(&w)).is_some_and(|s| (1..=2).contains(&s.uses));
        let arrival = flight.and_then(|(aim, weapon, comes_back)| self.shoot(0, aim, weapon, ammo, comes_back));
        // 飛出去的當下就出手，聲音不等動作做完。
        if let Some(num) = sound {
            self.sounds.push(if arrival.is_some() { 1 } else { swing_wait }, num, sounds::SWING);
        }
        if let Some(w) = wielded {
            self.drain_weapon(w);
        }
        if let Some(weapon) = wielded.filter(|_| !throwable || (thrown.is_some() && d > 2)) {
            if self.detonate(combat::Detonation { at, weapon, ammo: ammo_shot, strength: str_ }) {
                self.provoke(num, cx);
                self.dirty = true;
                cx.notify();
                return;
            }
        }
        let Ok(l) = &mut self.data else { return };
        let Some(t) = l.map.npcs.iter_mut().find(|n| n.num == num && !n.unused) else { return };
        let weapon = wielded.and_then(|w| l.weapons.get(&w)).copied().unwrap_or(1) as i64 + if d > 1 || bow { ammo.and_then(|a| l.ammo_damage.get(&a)).map_or(0, |&w| i64::from(w)) } else { 0 };
        let guard = combat::gear_shapes(t, &l.ready);
        let prot = combat::armor_points(&l.monsters, &l.armor, t.shape, &guard);
        let bonus = if d > 1 || bow { wielded.and_then(|w| l.shots.get(&w)).map_or(0, |s| combat::ranged_bonus(s.uses, d)) } else { 0 };
        let mut rolls = dice.into_iter();
        let Some(dealt) = combat::strike(combat::hit_bonus(&l.hit_flags, [wielded, ammo.filter(|_| d > 1 || bow)]), skill + bonus, combat::defence_of(t), str_, weapon, prot, &mut |n| {
            rolls.next().unwrap_or(0) % n.max(1)
        }) else {
            self.status = format!("沒打中{}{note}", t.name).into();
            cx.notify();
            return;
        };
        let powers = [wielded, ammo].into_iter().flatten().filter_map(|s| l.powers.get(&s)).fold(0, |a, &b| a | b);
        let harmless = powers & rexult_data::monsters::power::NO_DAMAGE != 0;
        let mut spare = power_dice[5];
        let dealt = combat::through_guard(dealt, t, str_, &mut |n| std::mem::take(&mut spare) % n.max(1));
        let kind = [ammo.filter(|_| d > 1 || bow), wielded].into_iter().flatten().find_map(|s| l.damage_types.get(&s)).copied().unwrap_or(0);
        let info = l.monsters.get(&t.shape);
        let warded = combat::warded(&l.immunity, guard.iter().copied(), kind);
        // 怪物天生免疫的沒有回饋；穿的防具免疫、護甲吃掉的才有。
        let block = if harmless {
            None
        } else if warded {
            Some(false)
        } else {
            (dealt == 0).then_some(true)
        };
        let dmg = if harmless || warded { 0 } else { combat::resisted(info, dealt, kind) };
        let weak = dmg > 0 && combat::weak_to(info, kind);
        let alive = t.props[3] > 0;
        t.lose_health(dmg);
        if weak {
            // 怪物的編號就是索引。
            self.seared.insert(t.num);
        }
        let arms = combat::Arsenal {
            monsters: &l.monsters,
            weapons: &l.weapons,
            armor: &l.armor,
            immunity: &l.immunity,
            powers: &l.powers,
            hit_flags: &l.hit_flags,
            explosive: &l.explosives,
            shots: &l.shots,
        };
        let earned = if alive && t.props[3] <= 0 { combat::kill_exp(t, &arms) } else { 0 };
        let mut dice = power_dice.into_iter();
        // 護甲全擋掉的那一下，武器的附帶能力也不生效。
        let flags = if dmg > 0 || harmless && !warded { combat::on_hit(powers, intelligence, t, &mut |_| dice.next().unwrap_or(0)) } else { Vec::new() };
        let index = t.num;
        let name = t.name.clone();
        self.status = format!("打中{name}，傷害 {dmg}（剩 {}）{note}", t.props[3].max(0)).into();
        let dead = t.is_dying();
        if earned > 0 {
            if let Some(a) = l.map.npcs.first_mut() {
                combat::gain_exp(a, earned);
                self.status = format!("打倒{name}，得到 {earned} 經驗值").into();
            }
        }
        if powers & rexult_data::monsters::power::MAGEBANE != 0 && (dmg > 0 || harmless && !warded) {
            self.magebane(index, cx);
        }
        if let Some(weapon) = wielded {
            self.weapon_hit(index, Some(0), weapon, cx);
        }
        self.ammo_hit(index, ammo.filter(|_| d > 1 || bow), harmless);
        self.wounded(index, dmg, kind);
        let wait = self.impact_wait(wielded, shooting, arrival);
        if let Some(absorbed) = block {
            self.blocked(index, wait, absorbed);
        } else if let Some(num) = wielded.and_then(|w| self.hit_sound(w, loosed)) {
            self.queue_hit(num, wait);
        }
        // 打中了才會還手、呼救（Exult `fight_back`）；打死的話由旁觀者喊。
        if dead {
            self.provoke(num, cx);
            self.bury(num, cx);
        } else {
            for flag in flags {
                // 傷害訊息留著，接在後面。
                let so_far = self.status.clone();
                self.hit_affliction(index, flag, cx);
                if self.status != so_far {
                    self.status = format!("{so_far}；{}", self.status).into();
                }
            }
            self.provoke(num, cx);
        }
        self.dirty = true;
        cx.notify();
    }

    /// 敵我雙方的戰鬥。每個世界 tick 呼叫一次。
    fn foes_tick(&mut self, cx: &mut Context<Self>) {
        combat::set_dungeon(self.avatar_in_dungeon());
        let worn = self.worn_shapes();
        let rng = &mut self.rng;
        let Ok(l) = &mut self.data else { return };
        let col = l.col.clone();
        let field = combat::Field {
            col: &col,
            closed: &self.closed_doors,
            shots: &l.shots,
            weapons: &l.weapons,
            armor: &l.armor,
            ready: &l.ready,
            ammo_family: &l.ammo_family,
            ammo_damage: &l.ammo_damage,
            powers: &l.powers,
            explosive: &l.explosives,
            party_fights: self.combat,
            monsters: &l.monsters,
            damage_types: &l.damage_types,
            hit_flags: &l.hit_flags,
            immunity: &l.immunity,
            avatar_worn: &worn,
        };
        let prot = combat::armor_of(&l.armor, worn.iter().copied());
        let out = combat::tick(&mut l.map.npcs, &field, prot, &mut |n| {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % n.max(1) as u64) as u32
        });
        // 先放出飛行物：打中聲要知道幾拍後飛到（出手的人 → 等幾拍）。
        let mut arrivals = std::collections::HashMap::new();
        for b in &out.bolts {
            let returns = self.data.as_ref().ok().and_then(|l| l.shots.get(&b.weapon)).is_some_and(|s| s.returns);
            if let Some(wait) = self.shoot(b.shooter, b.to, b.weapon, b.ammo, returns) {
                arrivals.insert(b.shooter, wait);
            }
        }
        for s in &out.swings {
            self.begin_strike(s.npc, s.weapon, s.to, s.shooting);
            if let Some(num) = self.swing_sound(s.npc, s.weapon) {
                if arrivals.contains_key(&s.npc) {
                    self.sounds.push(1, num, sounds::SWING);
                } else {
                    self.queue_swing(num, s.weapon, s.shooting);
                }
            }
        }
        for &(_, attacker, weapon, ranged) in &out.struck {
            if let Some(num) = self.hit_sound(weapon, ranged) {
                let shooting = out.swings.iter().any(|s| s.npc == attacker && s.shooting);
                let wait = self.impact_wait(Some(weapon), shooting, arrivals.get(&attacker).copied());
                self.queue_hit(num, wait);
            }
        }
        for &(victim, attacker, absorbed) in &out.blocked {
            let swing = out.swings.iter().find(|s| s.npc == attacker);
            let wait = self.impact_wait(swing.and_then(|s| s.weapon), swing.is_some_and(|s| s.shooting), arrivals.get(&attacker).copied());
            self.blocked(victim, wait, absorbed);
        }
        let ours = |i: usize| i == 0 || self.data.as_ref().is_ok_and(|l| l.map.npcs.get(i).is_some_and(|n| n.follow));
        let hit = out.wounds.iter().any(|&(victim, ..)| ours(victim)) || out.struck.iter().any(|&(victim, ..)| ours(victim));
        self.battle_music(out.engaged, hit, cx);
        let attackers: Vec<usize> = out.swings.iter().map(|s| s.npc).collect();
        self.battle_cries(&attackers, &out.fled);
        self.seared.extend(out.seared.iter().copied());
        for &(victim, attacker, weapon, _) in &out.struck {
            self.weapon_hit(victim, Some(attacker), weapon, cx);
        }
        if out.hurt > 0 {
            if let Some(a) = self.data.as_mut().ok().and_then(|l| l.map.npcs.first_mut()) {
                a.lose_health(out.hurt);
                self.status = if a.props[3] <= 0 { "你昏倒了".into() } else { format!("你受到 {} 點傷害（剩 {}）", out.hurt, a.props[3]).into() };
            }
        }
        for &(victim, lost, kind) in &out.wounds {
            self.wounded(victim, lost, kind);
        }
        for d in out.blasts {
            self.detonate(d);
        }
        for i in out.drained {
            self.magebane(i, cx);
        }
        for (i, flag) in out.afflictions {
            self.hit_affliction(i, flag, cx);
        }
        for n in out.fallen {
            self.bury(n, cx);
        }
        for n in out.downed {
            if let Some(m) = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(n)) {
                self.status = format!("{}昏倒了", m.name).into();
                self.dirty = true;
            }
        }
        self.party_busy = out.busy;
        for i in out.casters {
            self.use_ability(i);
        }
    }

    /// 時鐘往前走；過午夜換日。
    fn advance_clock(&mut self, minutes: u32, cx: &mut Context<Self>) {
        let now = self.clock + minutes;
        self.clock = now % 1440;
        if now >= 1440 {
            self.day = self.day.saturating_add(now / 1440);
            self.tell_day(cx);
        }
    }

    fn tell_day(&mut self, cx: &mut Context<Self>) {
        let day = i64::from(self.day);
        self.talk.update(cx, |t, _| t.set_day(day));
    }

    /// 昏迷的人慢慢恢復（Exult `Npc_sleep_timer`：每 30 秒 1/6 機率回 1 點；不是隊伍又離得遠的直接補滿）。
    fn mend_party(&mut self) {
        if !self.ticks.is_multiple_of(120) {
            return;
        }
        let downed: Vec<usize> = match &self.data {
            Ok(l) => l.map.npcs.iter().enumerate().filter(|(_, n)| n.knocked_out() && !n.unused).map(|(i, _)| i).collect(),
            Err(_) => return,
        };
        for i in downed {
            let luck = self.rand(6);
            let Ok(l) = &mut self.data else { return };
            let home = l.map.npcs.first().map(|a| a.cur);
            let r = &l.renderer;
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            let far = i != 0 && !n.follow && home.is_some_and(|at| rexult_data::map::dist(n.cur, at) > 40);
            if !far && luck != 0 {
                continue;
            }
            n.props[3] = if far { n.props[0] } else { n.props[3] + 1 };
            // 不是隊伍的在這裡爬起來（隊友由走路那邊處理）。
            if i != 0 && !n.follow && n.props[3] > 0 {
                n.stand(&|s, f| r.has_frame(s, f));
                l.map.sync_npc_objects();
            }
            self.dirty = true;
        }
    }

    /// 在畫面上畫出一個 gump：背景圖加一組絕對定位的子元素；`origin` 是 gump 錨點在畫面上的位置。
    fn gump_frame(&mut self, shape: u16, origin: (f32, f32), win: Win, cx: &mut Context<Self>) -> Option<(gpui::Stateful<gpui::Div>, f32, f32)> {
        self.gump_frame_at(shape, 0, origin, win, cx)
    }

    /// 同 [`Self::gump_frame`]，背景用第 `frame` 個影格（沒有就用第一個）。
    fn gump_frame_at(&mut self, shape: u16, frame: u8, origin: (f32, f32), win: Win, cx: &mut Context<Self>) -> Option<(gpui::Stateful<gpui::Div>, f32, f32)> {
        let k = self.scale as f32;
        let art = match shape {
            PANEL => None,
            PAPERDOLL => self.gump_art.get_pd(123, 0),
            _ => self.gump_art.get(true, shape, frame).or_else(|| self.gump_art.get(true, shape, 0)),
        };
        if art.is_none() && shape != PANEL {
            return self.gump_frame(PANEL, origin, win, cx);
        }
        let (w, h, xl, ya) = art.as_ref().map_or((133.0 * k, 136.0 * k, 0.0, 0.0), |a| (a.1, a.2, a.3, a.4));
        // 拖動過的位移；至少留一角在畫面裡。
        let off = self.win_off.get(&win).copied().unwrap_or_default();
        let x = (origin.0 - xl + off.0).clamp(40.0 - w, self.view_w - 40.0);
        let y = (origin.1 - ya + off.1).clamp(0.0, self.view_h - 30.0);
        // 超出畫面的部分不記，往回拖才會馬上跟著動。
        if off != (0.0, 0.0) {
            self.win_off.insert(win, (x - (origin.0 - xl), y - (origin.1 - ya)));
        }
        self.cur_win = win;
        self.cur_root = (x, y);
        self.gump_rects.push((win, x, y, w, h));
        let root = div()
            .id(("gump", win.num()))
            .occlude()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                    if t.talking && t.talk.read(cx).targeting() {
                        t.target_window(win, cx);
                        return;
                    }
                    // 雙擊可能剛開了新視窗，不能再把舊的拉到上面。
                    if ev.click_count < 2 {
                        t.raise(win);
                        if t.drag.is_none() {
                            let off = t.win_off.get(&win).copied().unwrap_or_default();
                            t.win_drag = Some((win, ev.position, off));
                        }
                        cx.notify();
                    }
                }),
            )
            // 與 Exult 相同：右鍵點視窗就關掉它。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |t, _, _, cx| {
                    t.close_win(win);
                    cx.notify();
                }),
            );
        let root = match art {
            Some(a) => root.child(img(a.0).w(px(w)).h(px(h))),
            None => root.bg(rgb(0x7a4f24)).border_2().border_color(rgb(0x3b2410)),
        };
        Some((root, xl, ya))
    }

    fn raise(&mut self, win: Win) {
        self.z.retain(|w| *w != win);
        self.z.push(win);
    }

    fn close_win(&mut self, win: Win) {
        match win {
            Win::Actor | Win::Pack => self.show_inventory = false,
            Win::Npc | Win::NpcPack => self.npc_view = None,
            Win::Stats => self.show_stats = false,
            Win::Spells => self.show_spells = false,
            Win::Cont(id) => {
                self.open.retain(|o| o.id != id);
                self.win_off.remove(&win);
            }
        }
        self.drag = None;
    }

    /// 換下一種像素放大方式，做好的影像都丟掉重做。
    fn cycle_scaling(&mut self, cx: &mut Context<Self>) {
        use rexult_ui::scale;
        let mode = scale::mode().next();
        scale::set_mode(mode);
        self.gump_art.cache.clear();
        self.cursor_art.cache.clear();
        self.sign_art.clear_cache();
        self.area_art = None;
        self.talk.update(cx, |t, _| t.refresh_images());
        self.status = format!("畫質：{}", mode.name()).into();
        self.dirty = true;
        cx.notify();
    }

    /// Esc、施法時：全部關掉。
    fn close_all(&mut self) {
        self.cheats.close();
        self.show_inventory = false;
        self.npc_view = None;
        self.show_stats = false;
        self.show_spells = false;
        self.close_saves();
        self.open.clear();
        self.drag = None;
        self.win_drag = None;
    }

    /// 開著任何視窗（Exult 的 gump 會暫停遊戲），或戰鬥中按了暫停。劇情進行中不停。
    /// 有劇情正在進行（昏迷、睡覺、對話、排隊的呼叫、會結束的 script、走到定點的回呼）。
    fn story_running(&self) -> bool {
        self.dying.is_some() || self.napping.is_some() || self.session.is_some() || !self.calls.is_empty() || !self.walks.is_empty() || self.scripts.iter().any(|r| self.story_script(r))
    }

    fn paused(&self) -> bool {
        let story = self.story_running();
        let gump = self.cheats.showing() || self.saves_open() || self.show_inventory || self.npc_view.is_some() || self.show_stats || self.show_spells || self.split.is_some() || !self.open.is_empty();
        !story && (gump || self.combat && self.combat_paused)
    }

    /// 開一個容器視窗；已經開著就拉到最上面。
    fn open_window(&mut self, r: ContRef) {
        let id = match self.open.iter().find(|o| o.r == r) {
            Some(o) => o.id,
            None => {
                self.next_win += 1;
                let id = self.next_win;
                let step = (self.open.len() % 8) as f32 * 28.0;
                self.win_off.insert(Win::Cont(id), (step, step));
                self.open.push(OpenCont { id, r });
                id
            }
        };
        self.raise(Win::Cont(id));
    }

    /// 蛇島的紙娃娃：回傳依序疊好的角色與裝備圖。`worn` 是（`READY.DAT` 欄位碼, shape, frame）。
    fn paperdoll_children(&mut self, char_shape: u16, worn: &[(u8, u16, u8)], origin: (f32, f32)) -> Vec<gpui::AnyElement> {
        use rexult_data::monsters::slot;
        use rexult_data::paperdoll::spot::LHAND;
        let Some(pd) = self.paperdoll.clone() else { return Vec::new() };
        let spots: Vec<(i32, u16, u8)> = worn.iter().filter_map(|&(sl, sh, fr)| pd_spot(sl).map(|sp| (sp, sh, fr))).collect();
        let both = worn.iter().any(|w| w.0 == slot::BOTH);
        let has_weapon = spots.iter().any(|&(sp, sh, _)| sp == LHAND && self.data.as_ref().is_ok_and(|l| l.weapons.contains_key(&sh)));
        let k = self.scale as f32;
        let (bx, by) = (origin.0 + 26.0 * k, origin.1);
        let mut out = Vec::new();
        for l in pd.layers(char_shape, &spots, both, has_weapon) {
            let art = if l.pd { self.gump_art.get_pd(l.shape, l.frame) } else { self.gump_art.get(false, l.shape, l.frame) };
            let Some((im, w, h, xl, ya)) = art else { continue };
            let (left, top) = if l.pd { (bx + l.x as f32 * k - xl, by + l.y as f32 * k - ya) } else { (bx + l.x as f32 * k - w / 2.0, by + l.y as f32 * k - h / 2.0) };
            out.push(div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))).into_any_element());
        }
        out
    }

    /// 一件放在 gump 裡的物品（以中心座標 `(cx0, cy0)`，gump 錨點座標系）。
    fn gump_item(
        &mut self,
        id: (&'static str, usize),
        shape: u16,
        frame: u8,
        qty: u16,
        quality: u8,
        center: (i32, i32),
        anchor: (f32, f32),
        cx: &mut Context<Self>,
        on_left: impl Fn(&mut Self, usize, &mut Context<Self>) + 'static,
        hot: Option<f32>,
    ) -> Option<gpui::AnyElement> {
        let (im, w, h, _, _) = self.gump_art.get(false, shape, frame)?;
        let (w, h) = hot.map_or((w, h), |sz| (sz, sz));
        let k = self.scale as f32;
        let (x, y) = (anchor.0 + center.0 as f32 * k - w / 2.0, anchor.1 + center.1 as f32 * k - h / 2.0);
        let n = id.1;
        let owner = match id.0 {
            "citem" => match self.cur_win {
                Win::Cont(id) => self.open.iter().find(|o| o.id == id).map(|o| o.r.clone()),
                _ => None,
            },
            "nitem" => self.npc_view.map(|num| ContRef::top(Root::Npc(num))),
            _ => Some(ContRef::top(Root::Inv)),
        }?;
        if self.is_container(shape) && !self.locked(shape) {
            // 主背包的內容就是背包視窗那一層，拖到它上面等於放進背包。
            let b = if self.is_main_pack(&owner, n) { owner.clone() } else { owner.child(n) };
            self.bag_rects.push((self.cur_win, b, self.cur_root.0 + x, self.cur_root.1 + y, w, h));
        }
        let name = self.object_name(shape, frame, Some(quality), units(shape, qty).max(1));
        let label_at = LabelAt::Gump((self.cur_root.0 + x) as i32, (self.cur_root.1 + y) as i32);
        Some(
            div()
                .id(id)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .cursor_pointer()
                .when(hot.is_none(), |d| d.child(img(im).w(px(w)).h(px(h))))
                .when(units(shape, qty) > 1, |d| d.child(div().absolute().right_0().bottom_0().text_size(px(8.0 * k)).font_weight(FontWeight::BOLD).text_color(rgb(0xffffff)).child(qty.to_string())))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                        // 等目標時不拿東西，這件就是目標。
                        if t.talking && t.talk.read(cx).targeting() {
                            t.target_item(owner.child(n), cx);
                            cx.stop_propagation();
                            return;
                        }
                        if ev.click_count >= 2 {
                            t.labels.clear();
                            t.drag = None;
                            on_left(t, n, cx);
                            // 這一下可能剛開始等目標，別讓視窗把它當成點選。
                            cx.stop_propagation();
                        } else {
                            t.status = name.clone().into();
                            t.add_label(label_at, name.clone());
                            t.drag = Some(Drag { src: DragSrc::Item(owner.clone(), n), shape, frame, start: ev.position, pos: ev.position, active: false, amount: None });
                            cx.notify();
                        }
                    }),
                )
                .into_any_element(),
        )
    }

    /// 背包（主角 gump）、背包容器與世界容器的原版風格畫面。
    fn build_gumps(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        self.gump_rects.clear();
        self.bag_rects.clear();
        self.areas.clear();
        let mut wins = self.build_gumps_inner(cx);
        let z = self.z.clone();
        let depth = |w: Win| z.iter().position(|x| *x == w).map_or(0, |p| p + 1);
        wins.sort_by_key(|w| depth(w.0));
        self.gump_rects.sort_by_key(|r| depth(r.0));
        let mut out: Vec<gpui::AnyElement> = wins.into_iter().map(|w| w.1).collect();
        out.extend(self.label_elements());
        // 拖拉中的物品跟著滑鼠。
        if let Some((shape, frame, pos)) = self.drag.as_ref().filter(|d| d.active).map(|d| (d.shape, d.frame, d.pos)) {
            if let Some((im, w, h, _, _)) = self.gump_art.get(false, shape, frame) {
                let o = self.view_bounds().origin;
                out.push(div().absolute().left(px(f32::from(pos.x - o.x) - w / 2.0)).top(px(f32::from(pos.y - o.y) - h / 2.0)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))).into_any_element());
            }
        }
        out
    }

    fn build_gumps_inner(&mut self, cx: &mut Context<Self>) -> Vec<(Win, gpui::AnyElement)> {
        let mut out: Vec<(Win, gpui::AnyElement)> = Vec::new();
        let k = self.scale as f32;
        let muted = rgb(0x2b1a0a);
        // 世界容器（箱子、屍體…）：靠左。
        let windows: Vec<(u32, ContRef)> = self.open.iter().map(|o| (o.id, o.r.clone())).collect();
        for (id, open) in windows {
            let items: Vec<(u16, u8, u16, u8)> = self.list(&open).iter().map(|it| (it.shape, it.frame, it.quantity, it.quality)).collect();
            let cshape = self.container_shape(&open).unwrap_or(801);
            let (g, area, check) = container_gump(cshape, self.is_si);
            let win = Win::Cont(id);
            let Some((root, xl, ya)) = self.gump_frame(g, (8.0, 8.0), win, cx) else { continue };
            let origin = (xl, ya);
            let mut kids = Vec::new();
            let visible: Vec<usize> = (0..items.len()).filter(|&n| !is_hidden(items[n].0)).collect();
            self.areas.push((win, self.cur_root.0 + origin.0, self.cur_root.1 + origin.1, area));
            for (pos, &n) in self.lay_out(&open, &visible, area).into_iter().zip(&visible) {
                let (shape, frame, qty, quality) = items[n];
                let from = open.clone();
                if let Some(e) = self.gump_item(("citem", n), shape, frame, qty, quality, pos, origin, cx, move |t, n, cx| t.use_from_container(from.clone(), n, cx), None) {
                    kids.push(e);
                }
            }
            if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                kids.push(
                    div()
                        .id("close-cont")
                        .absolute()
                        .left(px(origin.0 + check.0 as f32 * k - cxl))
                        .top(px(origin.1 + check.1 as f32 * k - cya))
                        .w(px(w))
                        .h(px(h))
                        .cursor_pointer()
                        .child(img(im).w(px(w)).h(px(h)))
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.close_win(win);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            let title = self.item_name(cshape);
            kids.push(div().absolute().left(px(origin.0 + 8.0)).top(px(origin.1 + 8.0)).text_sm().text_color(muted).child(title).into_any_element());
            out.push((win, root.children(kids).into_any_element()));
        }
        // 隊友的物品視窗（左下）：他的主角 gump（穿著的放在欄位上）加一個放其餘物品的背包。
        if let Some(num) = self.npc_view {
            let (strength, nshape, items): (i64, u16, Vec<Item>) =
                self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == num)).map_or((0, 0, Vec::new()), |n| (n.props[0], n.shape, n.items.clone()));
            let load = self.data.as_ref().ok().map_or(0, |l| total_weight(&items, &l.weights)) / 10;
            let worn = self.npc_worn(&items);
            let gshape = if self.is_si {
                PAPERDOLL
            } else {
                match nshape {
                    465 => 59,
                    487 => 61,
                    488 => 62,
                    489 => 60,
                    490 => 63,
                    721 => 57,
                    989 => 58,
                    _ => 65,
                }
            };
            let (gw, gh) = if gshape == PANEL || gshape == PAPERDOLL { (133.0 * k, 144.0 * k) } else { self.gump_art.get(true, gshape, 0).map_or((133.0 * k, 136.0 * k), |a| (a.1, a.2)) };
            let gy = (self.view_h - gh - 8.0).max(8.0);
            let mut shown = std::collections::HashSet::new();
            if let Some((root, xl, ya)) = self.gump_frame(gshape, (8.0, gy), Win::Npc, cx) {
                let origin = (xl, ya);
                let mut kids = Vec::new();
                if self.is_si {
                    let wl: Vec<(u8, u16, u8)> = worn.iter().map(|&(sl, n)| (sl, items[n].shape, items[n].frame)).collect();
                    kids.extend(self.paperdoll_children(nshape, &wl, origin));
                }
                for &(sl, n) in &worn {
                    let (shape, frame, qty) = (items[n].shape, items[n].frame, items[n].quantity);
                    let (pos, hot) = if self.is_si {
                        let Some(sp) = pd_spot(sl) else { continue };
                        let (hx, hy) = rexult_data::paperdoll::HOT[sp as usize];
                        ((hx + 26, hy), Some(22.0 * k))
                    } else {
                        let Some(pos) = actor_slot_pos(sl) else { continue };
                        (pos, None)
                    };
                    shown.insert(n);
                    if let Some(e) = self.gump_item(("nitem", n), shape, frame, qty, items[n].quality, pos, origin, cx, |t, n, cx| t.use_from_npc(n, cx), hot) {
                        kids.push(e);
                    }
                }
                if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                    kids.push(
                        div()
                            .id("close-npc")
                            .absolute()
                            .left(px(origin.0 + 22.0 * k - cxl))
                            .top(px(origin.1 + (if self.is_si { 133.0 } else { 124.0 }) * k - cya))
                            .w(px(w))
                            .h(px(h))
                            .cursor_pointer()
                            .child(img(im).w(px(w)).h(px(h)))
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.npc_view = None;
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                }
                // 負重／上限，和聖者的視窗一樣（黑門的圖上是「CARRYING ＿ STONES」）。
                let weight = format!("{load}/{}", strength * 2);
                kids.push(
                    div()
                        .absolute()
                        .left(px(origin.0 + if self.is_si { 33.0 } else { 28.0 } * k))
                        .top(px(origin.1 + if self.is_si { 112.0 } else { 118.0 } * k))
                        .w(px(102.0 * k))
                        .flex()
                        .justify_center()
                        .text_sm()
                        .text_color(muted)
                        .child(weight)
                        .into_any_element(),
                );
                kids.extend(self.mode_button(num, origin, cx));
                out.push((Win::Npc, root.children(kids).into_any_element()));
            }
            let rest: Vec<usize> = (0..items.len()).filter(|n| !shown.contains(n) && !is_hidden(items[*n].shape)).collect();
            let (bg, area, _) = container_gump(801, self.is_si);
            let bh = self.gump_art.get(true, bg, 0).map_or(0.0, |a| a.2);
            if let Some((root, xl, ya)) = self.gump_frame(bg, (16.0 + gw, (self.view_h - bh - 8.0).max(8.0)), Win::NpcPack, cx) {
                let origin = (xl, ya);
                let mut kids = Vec::new();
                self.areas.push((Win::NpcPack, self.cur_root.0 + origin.0, self.cur_root.1 + origin.1, area));
                for (pos, &n) in self.lay_out(&ContRef::top(Root::Npc(num)), &rest, area).into_iter().zip(rest.iter()) {
                    let (shape, frame, qty) = (items[n].shape, items[n].frame, items[n].quantity);
                    if let Some(e) = self.gump_item(("nitem", n), shape, frame, qty, items[n].quality, pos, origin, cx, |t, n, cx| t.use_from_npc(n, cx), None) {
                        kids.push(e);
                    }
                }
                out.push((Win::NpcPack, root.children(kids).into_any_element()));
            }
        }
        // 狀態 gump（左下）。
        if self.show_stats {
            let sh = if self.is_si { 42 } else { 47 };
            if let Some((_, _, h, _, _)) = self.gump_art.get(true, sh, 0) {
                let origin = (8.0, self.view_h - h - 8.0);
                // 開著隊友的物品視窗時看那位隊友。
                let who = self.npc_view.unwrap_or(0);
                // 蛇島在寒冷的地方，狀態板的影格顯示受凍程度。
                let chill = self.chill_frame(who, cx);
                if let Some((root, xl, ya)) = self.gump_frame_at(sh, chill, origin, Win::Stats, cx) {
                    let (name, p, lvl) = {
                        let l = self.data.as_ref().ok();
                        let a = l.and_then(|l| l.map.npcs.iter().find(|n| n.num == who && !n.unused));
                        let p = a.map_or([0i64; 10], |a| a.props);
                        let lvl = combat::level_of(p[8]);
                        (a.map_or(String::new(), |a| a.name.clone()), p, lvl)
                    };
                    let vals = [p[0], p[1], p[2], p[4], p[6], p[3], p[5], p[8], lvl, p[7]];
                    let ys = [17.0f32, 26.0, 35.0, 46.0, 55.0, 67.0, 76.0, 86.0, 95.0, 104.0];
                    let (ox, oy) = (xl, ya);
                    let fs = 9.0 * k;
                    let mut kids =
                        vec![div().absolute().left(px(ox + 30.0 * k)).top(px(oy + 5.0 * k)).w(px(95.0 * k)).flex().justify_center().text_size(px(fs)).text_color(muted).child(name).into_any_element()];
                    for (v, y) in vals.iter().zip(ys) {
                        kids.push(
                            div().absolute().left(px(ox)).top(px(oy + y * k - 1.0)).w(px(123.0 * k)).flex().justify_end().text_size(px(fs)).text_color(muted).child(v.to_string()).into_any_element(),
                        );
                    }
                    // 底部的狀態圖示（睡眠、中毒、魅惑、飢餓、保護、詛咒、麻痺）。
                    let flags = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == who && !n.unused)).map_or(0, |a| a.flags);
                    let has = |f: u32| flags >> f & 1 != 0;
                    let atts = [(has(1), 0u8), (has(8), 1), (has(2), 2), (p[9] <= 9, 3), (has(9), 4), (has(3), 5), (has(7), 6)];
                    let mut ax = 29.0f32;
                    for (on, frame) in atts {
                        if !on {
                            continue;
                        }
                        if let Some((im, w, h, _, _)) = self.gump_art.get(true, if self.is_si { 23 } else { 28 }, frame) {
                            kids.push(div().absolute().left(px(ox + ax * k)).top(px(oy + 130.0 * k)).w(px(w)).h(px(h)).child(img(im).w(px(w)).h(px(h))).into_any_element());
                            ax += w / k + 2.0;
                        }
                    }
                    if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                        kids.push(
                            div()
                                .id("close-stats")
                                .absolute()
                                .left(px(ox + 22.0 * k - cxl))
                                .top(px(oy + 124.0 * k - cya))
                                .w(px(w))
                                .h(px(h))
                                .cursor_pointer()
                                .child(img(im).w(px(w)).h(px(h)))
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.show_stats = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    out.push((Win::Stats, root.children(kids).into_any_element()));
                }
            }
        }
        // 法術書 gump。
        // 沒有法術書就沒有畫面可看。
        let avatar_book = self.avatar_book().map(|i| i.circles.unwrap_or_default());
        self.show_spells &= avatar_book.is_some();
        if self.show_spells {
            let book_spells = avatar_book.unwrap_or_default();
            let (book, spells0, lp, rp) = if self.is_si { (38u16, 28u16, 39u16, 40u16) } else { (43, 33, 44, 45) };
            if let Some((_, bw, _, _, _)) = self.gump_art.get(true, book, 0) {
                let origin = (((self.view_w - bw) / 2.0).max(8.0), 8.0);
                if let Some((root, ox, oy)) = self.gump_frame(book, origin, Win::Spells, cx) {
                    let page = self.spell_page.min(8);
                    let area = (36.0f32, 28.0f32, 102.0f32, 66.0f32);
                    let dims = self.gump_art.get(true, spells0, 0).map_or((44.0, 16.0, 0.0, 0.0), |a| (a.1 / k, a.2 / k, a.3 / k, a.4 / k));
                    let (spw, sph, sxl, syb) = dims;
                    let vert = ((area.3 - 4.0 * sph) / 4.0).floor();
                    let mut kids = Vec::new();
                    for sp in 0..8usize {
                        if book_spells[page] >> sp & 1 == 0 {
                            continue;
                        }
                        let ax = if sp < 4 { area.0 + sxl + 1.0 } else { area.0 + area.2 - (spw - sxl) - 2.0 };
                        let ay = area.1 + syb + (sph + vert) * (sp % 4) as f32;
                        if let Some((im, w, h, xl, ya)) = self.gump_art.get(true, spells0 + sp as u16, page as u8) {
                            let n = page * 8 + sp;
                            kids.push(
                                div()
                                    .id(("spellbtn", n))
                                    .absolute()
                                    .left(px(ox + ax * k - xl))
                                    .top(px(oy + ay * k - ya))
                                    .w(px(w))
                                    .h(px(h))
                                    .cursor_pointer()
                                    .child(img(im).w(px(w)).h(px(h)))
                                    .on_click(cx.listener(move |t, _, _, cx| t.cast_spell(n, cx)))
                                    .into_any_element(),
                            );
                        }
                    }
                    let fs = 9.0 * k;
                    kids.push(
                        div()
                            .absolute()
                            .left(px(ox + 40.0 * k))
                            .top(px(oy + 18.0 * k))
                            .w(px(44.0 * k))
                            .flex()
                            .justify_center()
                            .text_size(px(fs))
                            .text_color(muted)
                            .child(format!("第{}圈", page + 1))
                            .into_any_element(),
                    );
                    for (btn, ax, ay, d) in [(lp, 43.0f32, 25.0f32, -1i32), (rp, 137.0, 25.0, 1)] {
                        if (d < 0 && page == 0) || (d > 0 && page >= 8) {
                            continue;
                        }
                        if let Some((im, w, h, xl, ya)) = self.gump_art.get(true, btn, 0) {
                            kids.push(
                                div()
                                    .id(("page", btn as usize))
                                    .absolute()
                                    .left(px(ox + ax * k - xl))
                                    .top(px(oy + ay * k - ya))
                                    .w(px(w))
                                    .h(px(h))
                                    .cursor_pointer()
                                    .child(img(im).w(px(w)).h(px(h)))
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.spell_page = (t.spell_page as i32 + d).clamp(0, 8) as usize;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                    if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                        kids.push(
                            div()
                                .id("close-spells")
                                .absolute()
                                .left(px(ox + 23.0 * k - cxl))
                                .top(px(oy + 42.0 * k - cya))
                                .w(px(w))
                                .h(px(h))
                                .cursor_pointer()
                                .child(img(im).w(px(w)).h(px(h)))
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.show_spells = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    out.push((Win::Spells, root.children(kids).into_any_element()));
                }
            }
        }
        if !self.show_inventory {
            return out;
        }
        // 主角 gump（右側）：裝備欄位 + 重量。
        let actor_shape = if self.is_si {
            PAPERDOLL
        } else if self.female {
            58
        } else {
            57
        };
        let aw = if self.is_si { 133.0 * k } else { self.gump_art.get(true, 57, 0).map_or(260.0, |a| a.1) };
        let actor_x = self.view_w - aw - 8.0 + if self.is_si { 0.0 } else { self.gump_art.get(true, 57, 0).map_or(0.0, |a| a.3) };
        let worn_idx: Vec<(u8, usize)> = self.worn.iter().filter_map(|&(sl, sh)| self.inventory.iter().position(|i| i.shape == sh).map(|n| (sl, n))).collect();
        let (load, cap) = {
            let l = self.data.as_ref().ok();
            let load = l.map_or(0, |l| total_weight(&self.inventory, &l.weights));
            (load / 10, l.and_then(|l| l.map.npcs.first()).map_or(0, |a| a.props[0] * 2))
        };
        let mut shown_in_actor = std::collections::HashSet::new();
        if let Some((root, xl, ya)) = self.gump_frame(actor_shape, (actor_x, 8.0), Win::Actor, cx) {
            let origin = (xl, ya);
            let mut kids = Vec::new();
            if self.is_si {
                let avshape = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or(721, |a| a.shape);
                let wl: Vec<(u8, u16, u8)> = worn_idx.iter().map(|&(sl, n)| (sl, self.inventory[n].shape, self.inventory[n].frame)).collect();
                kids.extend(self.paperdoll_children(avshape, &wl, origin));
            }
            for &(sl, n) in &worn_idx {
                let (shape, frame, qty) = (self.inventory[n].shape, self.inventory[n].frame, self.inventory[n].quantity);
                let (pos, hot) = if self.is_si {
                    let Some(sp) = pd_spot(sl) else { continue };
                    let (hx, hy) = rexult_data::paperdoll::HOT[sp as usize];
                    ((hx + 26, hy), Some(22.0 * k))
                } else {
                    let Some(pos) = actor_slot_pos(sl) else { continue };
                    (pos, None)
                };
                shown_in_actor.insert(n);
                if let Some(e) = self.gump_item(("worn", n), shape, frame, qty, self.inventory[n].quality, pos, origin, cx, |t, n, cx| t.toggle_equip(n, cx), hot) {
                    kids.push(e);
                }
            }
            if let Some((im, w, h, cxl, cya)) = self.gump_art.get(true, 2, 0) {
                kids.push(
                    div()
                        .id("close-inv")
                        .absolute()
                        .left(px(origin.0 + 22.0 * k - cxl))
                        .top(px(origin.1 + (if self.is_si { 133.0 } else { 124.0 }) * k - cya))
                        .w(px(w))
                        .h(px(h))
                        .cursor_pointer()
                        .child(img(im).w(px(w)).h(px(h)))
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.show_inventory = false;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            kids.push(
                div()
                    .absolute()
                    .left(px(origin.0 + if self.is_si { 33.0 } else { 28.0 } * k))
                    .top(px(origin.1 + if self.is_si { 112.0 } else { 118.0 } * k))
                    .w(px(102.0 * k))
                    .flex()
                    .justify_center()
                    .text_sm()
                    .text_color(muted)
                    .child(format!("{load}/{cap}"))
                    .into_any_element(),
            );
            kids.extend(self.mode_button(0, origin, cx));
            out.push((Win::Actor, root.children(kids).into_any_element()));
        }
        // 背包 gump（主角 gump 左邊）：其餘的物品。
        let rest = self.pack_list(&shown_in_actor);
        let (bg, area, check) = container_gump(801, self.is_si);
        let (bw, bxl) = self.gump_art.get(true, bg, 0).map_or((260.0, 0.0), |a| (a.1, a.3));
        let pack_x = actor_x - aw.min(260.0) * 0.0 - bw - 12.0 + bxl;
        if let Some((root, xl, ya)) = self.gump_frame(bg, (pack_x.max(8.0), 8.0), Win::Pack, cx) {
            let origin = (xl, ya);
            let mut kids = Vec::new();
            self.areas.push((Win::Pack, self.cur_root.0 + origin.0, self.cur_root.1 + origin.1, area));
            for (pos, &n) in self.lay_out(&ContRef::top(Root::Inv), &rest, area).into_iter().zip(rest.iter()) {
                let (shape, frame, qty) = (self.inventory[n].shape, self.inventory[n].frame, self.inventory[n].quantity);
                if let Some(e) = self.gump_item(
                    ("pack", n),
                    shape,
                    frame,
                    qty,
                    self.inventory[n].quality,
                    pos,
                    origin,
                    cx,
                    |t, n, cx| {
                        let Some(sh) = t.inventory.get(n).map(|i| i.shape) else { return };
                        let eq = t.data.as_ref().is_ok_and(|l| l.ready.get(&sh).is_some_and(|&s| s != 0));
                        if t.is_container(sh) {
                            t.activate_container(ContRef::top(Root::Inv), n, sh, cx)
                        } else if eq {
                            t.toggle_equip(n, cx)
                        } else {
                            t.use_item(vec![n], cx)
                        }
                    },
                    None,
                ) {
                    kids.push(e);
                }
            }
            let _ = check;
            kids.push(div().absolute().left(px(origin.0 + 8.0)).top(px(origin.1 + 8.0)).text_sm().text_color(muted).child(format!("背包（{} 件）", rest.len())).into_any_element());
            out.push((Win::Pack, root.children(kids).into_any_element()));
        }
        out
    }

    fn view_bounds(&self) -> Bounds<Pixels> {
        if f32::from(self.img_bounds.size.width) > 100.0 {
            self.img_bounds
        } else {
            self.surface_bounds
        }
    }

    fn world_px(&self, pos: Point<Pixels>) -> (i32, i32) {
        let b = self.view_bounds();
        let wx = self.view_origin.0 as f32 * 8.0 + f32::from(pos.x - b.origin.x) / self.scale as f32;
        let wy = self.view_origin.1 as f32 * 8.0 + f32::from(pos.y - b.origin.y) / self.scale as f32;
        (wx.floor() as i32, wy.floor() as i32)
    }

    /// 游標下的人物：和 Exult 的 `find_object` 一樣只看不透明像素，被前面的物件擋住就點不到。
    fn person_at(&self, wx: i32, wy: i32) -> Option<usize> {
        let l = self.data.as_ref().ok()?;
        let (n, (z, y, x)) = l.map.npc_hit(wx, wy, self.lift_cutoff, &|o| l.renderer.object_hit(o, wx, wy))?;
        let hidden = rexult_data::map::chunks_near(x.into(), y.into(), 16).into_iter().any(|ci| {
            l.map.objects[ci].iter().any(|o| {
                let nearer = o.tz > z || (o.tz == z && rexult_data::map::delta(x.into(), o.tx.into()) + rexult_data::map::delta(y.into(), o.ty.into()) > 0);
                // 貼在地上的扁平東西（地毯、血跡）不算擋住。
                let stands = o.tz > z || l.infos.get(o.shape).height > 0;
                o.kind != rexult_data::map::ObjKind::Npc && o.tz < self.lift_cutoff && nearer && stands && l.renderer.object_hit(o, wx, wy)
            })
        });
        (!hidden).then_some(n)
    }

    /// 規劃主角走到同一層樓 `goal` 的路徑；找不到回傳 false。
    fn walk_to(&mut self, goal: (u16, u16)) -> bool {
        let Ok(l) = &self.data else { return false };
        let z = l.map.npcs.first().map_or(0, |a| a.tz as i32);
        self.walk_to_level(goal, z, 120_000)
    }

    /// 同 [`Self::walk_to`]，但終點在高度 `goal_z` 那一層（經樓梯上下樓）。
    fn walk_to_level(&mut self, goal: (u16, u16), goal_z: i32, budget: usize) -> bool {
        let Ok(l) = &self.data else { return false };
        let Some(a) = l.map.npcs.first() else { return false };
        let avoid = l.map.door_path_blocks(&l.infos, (a.cur.0, a.cur.1, a.tz), 64);
        match l.col.find_path_avoiding(a.cur, goal, a.tz as i32, goal_z, budget, &avoid) {
            Some(mut p) => {
                p.reverse();
                self.path = p;
                self.path_floor = goal_z;
                self.path_ms = PATH_STEP_MS;
                self.blocked_tries = 0;
                true
            }
            None => false,
        }
    }

    /// 點到的是別層樓的地板（從樓下點二樓，或反過來）就走樓梯過去；不是或走不到回傳 false。
    fn walk_to_other_floor(&mut self, wx: i32, wy: i32) -> bool {
        let Ok(l) = &self.data else { return false };
        let tz = l.map.npcs.first().map_or(0, |a| a.tz as i32);
        // 屋裡看不到被藏起來的樓層。
        let Some((x, y, z)) = l.col.floor_under(wx, wy, i32::from(self.lift_cutoff).min(15)) else { return false };
        if z.div_euclid(5) == tz.div_euclid(5) {
            return false;
        }
        // 找不到樓梯（多半是屋頂、樹頂）要快點放棄。
        let found = self.walk_to_level((rexult_data::map::wrap(x), rexult_data::map::wrap(y)), z, 40_000);
        if found {
            self.status = format!("走向 ({x},{y})").into();
        }
        found
    }

    /// usecode 在等目標（`click_on_item`）：把這次點擊換成物件或地面座標回覆給 VM。
    fn resolve_target(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.status = "".into();
        let (wx, wy) = self.world_px(pos);
        // 人物和一般點擊用同一套判定：貼在地上的地板、血跡不會擋住人。
        if let Some(n) = self.person_at(wx, wy) {
            self.talk.update(cx, |t, _| t.provide_npc_target(n));
            self.after_target(cx);
            return;
        }
        let Ok(l) = &self.data else { return };
        // 和一般點擊同一套優先順序：高的、可移動的、有 usecode 的優先。
        let mut hit: Option<(usize, (u8, bool, bool, u16, u16))> = None;
        let has_uc = |s: u16| self.talk.read(cx).has_usecode(s);
        if let Some(sess) = &self.session {
            for (k, &(ci, j, kind)) in sess.map.iter().enumerate() {
                if kind == rexult_data::map::ObjKind::Npc {
                    continue;
                }
                let Some(o) = l.map.objects.get(ci).and_then(|v| v.get(j)) else { continue };
                let key = pick_key(o, has_uc(o.shape));
                if o.tz < self.lift_cutoff && l.renderer.object_hit(o, wx, wy) && hit.is_none_or(|(_, best)| key > best) {
                    hit = Some((k, key));
                }
            }
        }
        let ground = (!hit.is_some()).then_some((i64::from(rexult_data::map::wrap(wx.div_euclid(8))), i64::from(rexult_data::map::wrap(wy.div_euclid(8))), 0));
        self.talk.update(cx, |t, _| t.provide_target(hit.map(|h| h.0), ground));
        self.after_target(cx);
    }

    /// 等目標時點了視窗裡的一件物品（`item` 的路徑最後一格就是它）。
    fn target_item(&mut self, item: ContRef, cx: &mut Context<Self>) {
        let found = self.pushed.as_ref().and_then(|p| {
            let at = |paths: &[Vec<usize>]| paths.iter().position(|q| *q == item.path);
            match item.root {
                Root::Inv => at(&p.inv).map(|i| (Ok(0), i)),
                Root::Npc(num) => {
                    let index = self.data.as_ref().ok()?.map.npcs.iter().position(|n| n.num == num)?;
                    let paths = &p.npcs.iter().find(|(n, _)| *n == index)?.1;
                    at(paths).map(|i| (Ok(index), i))
                }
                Root::World(key) => {
                    let l = self.data.as_ref().ok()?;
                    let map = &self.session.as_ref()?.map;
                    let k = map
                        .iter()
                        .position(|&(ci, j, kind)| kind != rexult_data::map::ObjKind::Npc && l.map.objects.get(ci).and_then(|v| v.get(j)).is_some_and(|o| (o.tx, o.ty, o.tz, o.shape) == key))?;
                    at(p.conts.get(&k)?).map(|i| (Err(k), i))
                }
            }
        });
        let Some((owner, i)) = found else {
            self.status = "這件東西不能當目標".into();
            cx.notify();
            return;
        };
        self.talk.update(cx, |t, _| t.provide_item_target(owner, i));
        self.after_target(cx);
    }

    /// 等目標時點到視窗：人物視窗就是指那個人（Exult 點紙娃娃等於點他本人）。
    fn target_window(&mut self, win: Win, cx: &mut Context<Self>) {
        let who = match win {
            Win::Actor => Some(0),
            Win::Npc => self.npc_view,
            _ => None,
        };
        if let Some(num) = who {
            self.status = "".into();
            self.talk.update(cx, |t, _| t.provide_npc_target(num));
            self.after_target(cx);
        } else {
            self.status = "請點物品、人像或地圖上的目標（Esc 取消）".into();
            cx.notify();
        }
    }

    fn after_target(&mut self, cx: &mut Context<Self>) {
        if !self.talk.read(cx).active() {
            self.talking = false;
            self.finish_object(cx);
        }
        cx.notify();
    }

    fn on_click(&mut self, pos: Point<Pixels>, clicks: usize, cx: &mut Context<Self>) {
        // 視線離體時不能走動或操作。
        if self.avatar_down() || self.wizard_eye > 0 {
            return;
        }
        self.mouse_pos = pos;
        self.drag = None;
        if self.choosing {
            return;
        }
        if self.talking {
            if self.talk.read(cx).targeting() {
                self.resolve_target(pos, cx);
            }
            return;
        }
        // 劇情正帶著聖者走（騎士試煉的帶路）：點地面會把路徑改掉，劇情就當他走不到。
        if self.led() {
            return;
        }
        let (wx, wy) = self.world_px(pos);
        self.right.clear_hold();
        let npc = self.person_at(wx, wy);
        // 劇情定住時只能看名字，不能動手（Exult `double_clicked` 直接返回）。
        if clicks >= 2 && self.frozen(cx) {
            return;
        }
        if let Some(n) = npc {
            if clicks < 2 {
                self.label_npc(n, cx);
            } else {
                self.labels.clear();
            }
        }
        let Ok(l) = &self.data else { return };
        if npc == Some(0) {
            // 與 Exult 相同：雙擊聖者打開身上的裝備與背包。
            let name = l.map.npcs.first().map_or_else(String::new, |a| a.name.clone());
            if clicks >= 2 {
                self.path.clear();
                self.show_inventory = true;
                self.status = format!("{name}的物品").into();
            } else {
                self.status = format!("{name}（雙擊打開物品欄）").into();
            }
        } else if let Some(n) = npc {
            let Some(target) = l.map.npcs.iter().find(|x| x.num == n) else { return };
            let name = target.name.clone();
            // 與 Exult 相同：已經開著物品視窗、或在戰鬥模式時，雙擊隊友是看他的物品；否則是對話。
            if clicks >= 2 && target.follow && (self.show_inventory || self.combat) {
                self.npc_view = Some(n);
                self.status = format!("{name}的物品").into();
                cx.notify();
                return;
            }
            // 戰鬥中雙擊昏倒的敵人是補刀。
            if clicks >= 2 && target.knocked_out() && (target.follow || !self.combat || self.combat_paused) {
                self.status = format!("{name}昏迷中").into();
                cx.notify();
                return;
            }
            if clicks >= 2 && self.combat && !self.combat_paused {
                self.path.clear();
                // Exult `set_target`：之後自動追著這個對象打。
                self.auto.target = Some(n);
                self.auto.finish = target.knocked_out().then_some(n);
                // 雙擊只是指定對象；出手一樣照敏捷的節奏，還沒到就由自動戰鬥接手。
                self.swing_at(n, cx);
                return;
            }
            if clicks >= 2 {
                // 與 Exult 相同：不論距離立刻對話，不必先走到他身邊。
                if !target.ignores_talk() {
                    self.path.clear();
                    self.talk_with(n, false, cx);
                }
            } else {
                self.status = format!("{name}（雙擊對話）").into();
            }
        } else {
            self.click_object((wx, wy), clicks, cx);
            cx.notify();
            return;
        }
        cx.notify();
    }

    /// 物品名稱：譯文優先，其次原文，都沒有就顯示編號。
    fn item_name(&self, shape: u16) -> String {
        self.counted_name(shape, 1)
    }

    /// 帶數量的名稱（「5 金幣」），不分外觀。
    fn counted_name(&self, shape: u16, quantity: u16) -> String {
        self.shape_text(shape).map_or_else(|| format!("物品 {shape}"), |n| display_name(&n, quantity))
    }

    /// shape 的原始名稱（譯文優先）。
    fn shape_text(&self, shape: u16) -> Option<String> {
        let raw = self.name_override.get(&(shape as usize)).filter(|n| !n.is_empty()).or_else(|| self.data.as_ref().ok().and_then(|l| l.names.get(shape as usize)).filter(|n| !n.is_empty()));
        raw.cloned()
    }

    fn misc_text(&self, i: usize) -> Option<String> {
        let raw = self.name_override.get(&(MISC_BASE + i)).filter(|n| !n.is_empty()).or_else(|| self.data.as_ref().ok().and_then(|l| l.misc_names.get(i)).filter(|n| !n.is_empty()));
        raw.cloned()
    }

    /// 依外觀區分的名稱（黑珍珠、麵包…）；`quality` 不知道時給 `None`。
    fn object_name(&self, shape: u16, frame: u8, quality: Option<u8>, quantity: u16) -> String {
        let Ok(l) = &self.data else { return self.counted_name(shape, quantity) };
        // 與 Exult 相同：只有帶品質欄位的類別才拿品質來比對。
        let quality = quality.filter(|_| matches!(l.infos.get(shape).class, 2 | 6 | 7 | 11 | 12 | 13));
        let text = self.shape_text(shape).unwrap_or_else(|| format!("物品 {shape}"));
        let misc = |i: usize| self.misc_text(i);
        let npc = |num: usize| l.map.npcs.iter().find(|n| n.num == num && !n.unused && !n.name.is_empty()).map(|n| n.name.clone());
        l.frame_names.name(shape, frame, quality, quantity, &NameSources { shape: &text, misc: &misc, npc: &npc })
    }

    pub(crate) fn add_label(&mut self, at: LabelAt, text: String) {
        if text.is_empty() {
            return;
        }
        self.labels.retain(|l| l.at != at);
        self.labels.push(Label { text, at, age: 0 });
    }

    /// NPC 的名字：認識了才叫名字，否則是他的種類（守衛、女人…）；聖者一律是「聖者」。
    fn label_npc(&mut self, num: usize, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.iter().find(|n| n.num == num) else { return };
        let met = num != 0 && (n.flags >> rexult_data::vm::FLAG_MET & 1 != 0 || self.talk.read(cx).npc_met(num));
        let text = if num == 0 {
            // 與 Exult 相同：點自己顯示雜項名稱裡的「yourself」。
            let i = if self.is_si { 0x4e } else { 0x42 };
            self.misc_text(i).unwrap_or_else(|| self.item_name(n.shape))
        } else if met && !n.name.is_empty() {
            n.name.clone()
        } else {
            self.item_name(n.shape)
        };
        self.add_label(LabelAt::Npc(num), text);
    }

    /// 浮在畫面上的名稱。
    fn label_elements(&self) -> Vec<gpui::AnyElement> {
        let Ok(l) = &self.data else { return Vec::new() };
        let k = self.scale as f32;
        let to_screen = |wx: i32, wy: i32| {
            let beside = |w: i32, origin: i32| unwrap_px(w, origin * 8) - origin * 8;
            (beside(wx, self.view_origin.0) as f32 * k, beside(wy, self.view_origin.1) as f32 * k)
        };
        let mut out = Vec::new();
        for label in &self.labels {
            let (x, y) = match label.at {
                LabelAt::Gump(x, y) => (x as f32, y as f32),
                LabelAt::World(wx, wy) => to_screen(wx, wy),
                LabelAt::Npc(num) => {
                    let Some(n) = l.map.npcs.iter().find(|n| n.num == num && !n.unused) else { continue };
                    let (tx, ty, _) = n.display_pos();
                    let ci = (ty as usize / 16) * 192 + tx as usize / 16;
                    let found = l.map.objects.get(ci).and_then(|v| v.iter().filter(|o| o.kind == rexult_data::map::ObjKind::Npc && o.tx == tx && o.ty == ty).find_map(|o| l.renderer.object_bounds(o)));
                    let Some((x0, y0, _, _)) = found else { continue };
                    to_screen(x0, y0)
                }
            };
            // 黑邊黃字，任何底色都看得清楚。
            for (dx, dy, color) in [(-1.0, 0.0, 0x000000), (1.0, 0.0, 0x000000), (0.0, -1.0, 0x000000), (0.0, 1.0, 0x000000), (0.0, 0.0, 0xffe070)] {
                out.push(
                    div()
                        .absolute()
                        .left(px(x.max(0.0) + dx))
                        .top(px(y.max(0.0) + dy))
                        .whitespace_nowrap()
                        .text_size(px(8.0 * k))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(color))
                        .child(label.text.clone())
                        .into_any_element(),
                );
            }
        }
        out
    }

    /// 點到世界物件：單擊顯示名稱；雙擊執行該 shape 的 usecode（沒有的話，拿得動的就撿起來）。
    fn click_object(&mut self, (wx, wy): (i32, i32), clicks: usize, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        let Some((ax, ay)) = self.avatar() else { return };
        let Ok(l) = &self.data else { return };
        let has_uc = |shape: u16| self.talk.read(cx).has_usecode(shape);
        let Some((ci, i)) = self.object_under((wx, wy), None, cx) else {
            // 點到空地：走過去（比 Exult 只認右鍵直覺）。
            self.walk_to_pixel(wx, wy);
            return;
        };
        let o = l.map.objects[ci][i];
        // 點到屋頂、樓板這類高處又沒有互動的東西：當成點到它底下的地面（高度會讓畫面位置偏移），走過去。
        let az = l.map.npcs.first().map_or(0, |a| a.tz);
        if o.tz > az + 2 && o.kind != ObjKind::Loose && !has_uc(o.shape) && l.infos.get(o.shape).class != 6 {
            if !self.walk_to_other_floor(wx, wy) {
                let (tx, ty) = ((wx + 4 * o.tz as i32).div_euclid(8), (wy + 4 * o.tz as i32).div_euclid(8));
                self.walk_to_near(tx, ty, 2);
            }
            return;
        }
        let uc = has_uc(o.shape);
        let quantity = if o.kind == ObjKind::Loose && l.infos.get(o.shape).class == 3 { (o.quality & 0x7f) as u16 } else { 1 };
        let name = self.object_name(o.shape, o.frame, Some(o.quality), quantity);
        if clicks < 2 {
            if let Some((x0, y0, _, _)) = l.renderer.object_bounds(&o) {
                self.add_label(LabelAt::World(x0, y0), name.clone());
            }
        } else {
            self.labels.clear();
        }
        let Ok(l) = &self.data else { return };
        // 固定又沒有互動的景物：顯示名稱，並走向游標底下的地面。山洞口整個被岩壁蓋住
        // （Exult 用右鍵走路不管點到什麼），只顯示名稱的話就進不去也出不來。
        if o.kind != ObjKind::Loose && !uc && l.infos.get(o.shape).class != 6 {
            if !self.frozen(cx) {
                self.walk_to_pixel(wx, wy);
            }
            self.status = name.into();
            return;
        }
        if clicks < 2 {
            self.status = name.into();
            if o.kind == ObjKind::Loose {
                let mp = self.mouse_pos;
                self.drag = Some(Drag { src: DragSrc::World(ci, i), shape: o.shape, frame: o.frame, start: mp, pos: mp, active: false, amount: None });
            }
            return;
        }
        if self.start_bash(o, &name, cx) {
            return;
        }
        let dist = rexult_data::map::dist((o.tx, o.ty), (ax, ay));
        let locked = self.locked(o.shape);
        let usable = uc || self.data.as_ref().is_ok_and(|l| l.infos.get(o.shape).class == 6);
        if usable && dist <= 6 && !self.reaches(o.shape, o.frame, (o.tx, o.ty, o.tz), 6) {
            self.status = format!("中間有東西擋著，搆不到{name}").into();
            cx.notify();
            return;
        }
        if locked && !uc {
            self.status = format!("{name}鎖住了").into();
            return;
        }
        let Ok(l) = &self.data else { return };
        let scripted = uc && items::forces_usecode(if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate }, o.shape, o.quality);
        if l.infos.get(o.shape).class == 6 && !locked && !scripted {
            if dist > 4 {
                self.status = format!("{name}太遠了，走近一點").into();
            } else {
                let key = (o.tx, o.ty, o.tz, o.shape);
                let empty = l.map.contents.get(&key).is_none_or(|v| v.is_empty());
                self.open_window(ContRef::top(Root::World(key)));
                self.status = if empty { format!("{name}是空的").into() } else { format!("打開了{name}").into() };
            }
            return;
        }
        if uc {
            if dist > 6 {
                self.status = format!("{name}太遠了，走近一點").into();
            } else {
                self.run_object(ci, i, cx);
            }
            return;
        }
        // 沒有用途的東西雙擊不會有事（Exult `Game_object::activate` 只跑 usecode）；撿起要用拖的。
        self.status = format!("{name}沒有反應").into();
        cx.notify();
    }

    /// 對 `objects[ci][i]` 執行它的 usecode：把附近的物件做成快照交給 VM，結束後把差異套回世界。
    fn run_object(&mut self, ci: usize, i: usize, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        use rexult_data::vm::WorldObj;
        let Ok(l) = &self.data else { return };
        let item = l.map.objects[ci][i];
        let (ix, iy) = (item.tx as i32, item.ty as i32);
        let mut map = Vec::new();
        let mut base = Vec::new();
        let mut item_idx = 0;
        {
            for cj in rexult_data::map::chunks_near(ix, iy, SNAPSHOT) {
                for (j, o) in l.map.objects[cj].iter().enumerate() {
                    if o.kind == ObjKind::Npc || rexult_data::map::delta(ix, o.tx.into()).abs() > SNAPSHOT || rexult_data::map::delta(iy, o.ty.into()).abs() > SNAPSHOT {
                        continue;
                    }
                    if (cj, j) == (ci, i) {
                        item_idx = base.len();
                    }
                    map.push((cj, j, o.kind));
                    base.push(WorldObj {
                        shape: o.shape,
                        frame: o.frame,
                        quality: o.quality,
                        pos: (o.tx as i64, o.ty as i64, o.tz as i64),
                        removed: false,
                        created: false,
                        placed: false,
                        temporary: o.temporary,
                    });
                }
            }
        }
        let npc_pos: Vec<(usize, (i64, i64, i64))> = l.map.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| (n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64))).collect();
        let hour = (self.clock / 60) as i64;
        let shape = item.shape;
        self.session = Some(ObjSession { inv: None, inv_item: None, map, base: base.clone(), chained: self.from_script });
        let conts = self.push_items(cx);
        self.push_props(cx);
        if let Some(reach) = self.reach_check() {
            self.talk.update(cx, |t, _| t.set_reach(reach));
        }
        self.talk.update(cx, |t, _| t.start_object(item_idx, shape as u32, 1, base, &npc_pos, hour, conts));
        if self.talk.read(cx).active() {
            self.talking = true; // 物件說了話（告示、書…）：顯示對話框，結束時再套用變更
            if self.talk.read(cx).targeting() {
                self.status = "請在地圖上點選目標（Esc 取消）".into();
            }
        } else {
            self.finish_object(cx);
        }
        cx.notify();
    }

    /// 使用背包第 `n` 件（吃、喝、讀…）：它當作主角腳下的物件執行 usecode；用掉就從背包移除。
    fn use_item(&mut self, path: Vec<usize>, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        if node(&self.inventory, &path).is_some_and(|i| i.shape == 761) {
            self.open_spellbook(cx);
            return;
        }
        self.use_item_event(Root::Inv, path, 1, cx);
    }

    /// 對清單 `root` 裡 `path` 那件執行它的 usecode，事件是 `event`。
    fn use_item_event(&mut self, root: Root, path: Vec<usize>, event: i64, cx: &mut Context<Self>) {
        self.call_on_item(root, path, None, event, cx);
    }

    /// 以清單裡的那件物品當 `item` 執行函式 `function`（`None` 是它自己外形的 usecode）。
    fn call_on_item(&mut self, root: Root, path: Vec<usize>, function: Option<u16>, event: i64, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        use rexult_data::vm::WorldObj;
        if self.talking || self.session.is_some() {
            return;
        }
        let Some((&n, parent)) = path.split_last() else { return };
        let list = ContRef { root, path: parent.to_vec() };
        let Some((shape, frame, qty, item_quality)) = self.list(&list).get(n).map(|i| (i.shape, i.frame, i.quantity, i.quality)) else { return };
        if function.is_none() && !self.talk.read(cx).has_usecode(shape) {
            self.status = format!("{}不能這樣用", self.object_name(shape, frame, None, 1)).into();
            cx.notify();
            return;
        }
        let at_in_list = rexult_data::items::flatten(self.list(&ContRef::top(root))).1.iter().position(|p| *p == path);
        let Some((ax, ay)) = self.avatar() else { return };
        let Ok(l) = &self.data else { return };
        let az = l.map.npcs.first().map_or(0, |a| a.tz);
        let (ix, iy) = (ax as i32, ay as i32);
        let mut map = Vec::new();
        let mut base = Vec::new();
        {
            for cj in rexult_data::map::chunks_near(ix, iy, SNAPSHOT) {
                for (j, o) in l.map.objects[cj].iter().enumerate() {
                    if o.kind == ObjKind::Npc || rexult_data::map::delta(ix, o.tx.into()).abs() > SNAPSHOT || rexult_data::map::delta(iy, o.ty.into()).abs() > SNAPSHOT {
                        continue;
                    }
                    map.push((cj, j, o.kind));
                    base.push(WorldObj {
                        shape: o.shape,
                        frame: o.frame,
                        quality: o.quality,
                        pos: (o.tx as i64, o.ty as i64, o.tz as i64),
                        removed: false,
                        created: false,
                        placed: false,
                        temporary: o.temporary,
                    });
                }
            }
        }
        // 物品在誰身上，位置就算在那裡。
        let mut at = (ax as i64, ay as i64, az as i64);
        let owner = match root {
            Root::Inv => None,
            Root::Npc(num) => {
                let Some((index, n)) = l.map.npcs.iter().enumerate().find(|(_, n)| n.num == num) else { return };
                at = (n.cur.0.into(), n.cur.1.into(), n.tz.into());
                Some(Ok(index))
            }
            Root::World(key) => {
                let found = map.iter().position(|&(cj, j, _)| l.map.objects[cj].get(j).is_some_and(|o| (o.tx, o.ty, o.tz, o.shape) == key));
                let Some(k) = found else {
                    // 計時器自己呼叫的就安靜放棄。
                    if function.is_none() {
                        self.status = "太遠了".into();
                        cx.notify();
                    }
                    return;
                };
                at = (key.0.into(), key.1.into(), key.2.into());
                Some(Err(k))
            }
        };
        let item_idx = base.len();
        map.push((0, 0, ObjKind::Npc));
        let keeps_count = l.infos.get(shape).class == 3 || shape == KEY_SHAPE;
        base.push(WorldObj { shape, frame, quality: if keeps_count { qty.min(255) as u8 } else { item_quality }, pos: at, removed: false, created: false, placed: false, temporary: false });
        let npc_pos: Vec<(usize, (i64, i64, i64))> = l.map.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| (n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64))).collect();
        let hour = (self.clock / 60) as i64;
        self.session = Some(ObjSession { inv: Some((root, path, item_idx)), inv_item: Some((shape, frame, qty)), map, base: base.clone(), chained: self.from_script });
        let conts = self.push_items(cx);
        self.push_props(cx);
        self.talk.update(cx, |t, _| {
            t.set_held(item_idx, owner, at_in_list);
            t.start_object(item_idx, function.unwrap_or(shape).into(), event, base, &npc_pos, hour, conts);
        });
        if self.talk.read(cx).active() {
            self.talking = true;
            if self.talk.read(cx).targeting() {
                self.status = "請在地圖上點選目標（Esc 取消）".into();
            }
        } else {
            self.finish_object(cx);
        }
        cx.notify();
    }

    /// usecode 蛋啟動：以蛋當 item 執行函式 `fun`（事件 3 = egg_proximity）。
    fn run_egg(&mut self, fun: u16, pos: (u16, u16, u8), shape: u16, frame: u8, cx: &mut Context<Self>) {
        self.run_function(fun, pos, shape, frame, 3, Caller::Egg, cx);
    }

    /// 以主角為施法者執行法術 usecode（`0x640 + 法術編號`，事件 1）。
    /// 身上（含袋子裡）的第一本法術書。
    fn avatar_book(&self) -> Option<&Item> {
        flatten(&self.inventory).1.iter().find_map(|p| node(&self.inventory, p).filter(|i| i.shape == 761))
    }

    fn avatar_book_mut(&mut self) -> Option<&mut Item> {
        let path = flatten(&self.inventory).1.into_iter().find(|p| node(&self.inventory, p).is_some_and(|i| i.shape == 761))?;
        let (&last, parent) = path.split_last()?;
        list_mut(&mut self.inventory, parent)?.get_mut(last)
    }

    fn open_spellbook(&mut self, cx: &mut Context<Self>) {
        if self.avatar_book().is_some() {
            self.show_spells = true;
            self.raise(Win::Spells);
        } else {
            self.status = "身上沒有法術書".into();
        }
        cx.notify();
    }

    fn toggle_spells(&mut self, cx: &mut Context<Self>) {
        if self.show_spells {
            self.show_spells = false;
            cx.notify();
        } else {
            self.open_spellbook(cx);
        }
    }

    /// 聖者的性別決定外形、臉與 usecode 的 `is_pc_female`。
    fn set_gender(&mut self, female: bool, cx: &mut Context<Self>) {
        self.female = female;
        if let Ok(l) = &mut self.data {
            let r = &l.renderer;
            if let Some(a) = l.map.npcs.first_mut() {
                a.shape = if female { 989 } else { 721 };
                a.stand(&|s, f| r.has_frame(s, f));
            }
            l.map.sync_npc_objects();
        }
        self.talk.update(cx, |t, _| t.set_female(female));
        self.dirty = true;
        cx.notify();
    }

    /// 劇情裡角色用這個名字稱呼聖者。
    fn set_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Ok(l) = &mut self.data {
            if let Some(a) = l.map.npcs.first_mut() {
                a.name = name.to_string();
            }
        }
        self.talk.update(cx, |t, _| t.set_avatar_name(name));
    }

    /// 進遊戲時放主角附近那顆音樂蛋的曲子（曲 4–7 是雨聲、夜晚之類的環境音，Exult 的 FM 模式也不播）。
    fn play_area_music(&mut self) {
        let start = self.data.as_ref().ok().and_then(|l| {
            let (ax, ay) = l.map.npcs.first().map(|a| (a.cur.0 as i32, a.cur.1 as i32))?;
            l.map
                .eggs
                .iter()
                .filter(|e| e.kind == 2)
                .min_by_key(|e| rexult_data::map::delta(ax, e.tx.into()).abs().max(rexult_data::map::delta(ay, e.ty.into()).abs()))
                .map(|e| (e.data1 & 0xff) as i64)
        });
        self.music.stop();
        if let Some(t) = start {
            self.music.play(t, true);
        }
    }

    fn start_game(&mut self, female: bool, cx: &mut Context<Self>) {
        self.choosing = false;
        self.play_area_music();
        let typed: String = self.name_input.read(cx).value().trim().chars().take(16).collect();
        let name = if typed.is_empty() { "聖者".to_string() } else { typed };
        self.set_name(&name, cx);
        self.set_gender(female, cx);
        self.status = format!("歡迎，{name}").into();
        // 黑月之門的開場劇情還沒演過：聖者先隱形（Exult `bg_dont_render`），Iolo 的蛋看到這個旗標才會開演。
        if !self.is_si {
            // 先把世界的狀態交給 VM，旗標才有地方放。
            self.push_items(cx);
            self.push_props(cx);
            self.talk.update(cx, |t, _| {
                if !t.global_flag(BG_DID_FIRST_SCENE) {
                    t.set_npc_flag(0, DONT_MOVE);
                }
            });
            // 第一個畫面就不要畫出聖者。
            let hidden = self.frozen(cx);
            if let Ok(l) = &mut self.data {
                l.map.hide_avatar = hidden;
                l.map.sync_npc_objects();
            }
        }
        // Exult 進遊戲時先啟動聖者腳下的蛋。
        if let Some(at) = self.data.as_ref().ok().and_then(|l| l.map.npcs.first().map(|a| (a.cur.0 as i32, a.cur.1 as i32, a.tz as i32))) {
            self.hatch_eggs(at, (-1, -1), cx);
        }
        self.skip_to_ship(cx);
    }

    /// 蛇島開場：聖者先隱形躺在海灘上，等劇本替身走到定點才被搬上船。那片海灘和登船處
    /// 長得一樣，照實播會看到一幅沒有船的景，所以在畫出第一個畫面前直接跑完。
    fn skip_to_ship(&mut self, cx: &mut Context<Self>) {
        const LIMIT: usize = 200;
        for _ in 0..LIMIT {
            let hidden = self.is_si && self.data.as_ref().is_ok_and(|l| l.map.polymorphed.contains_key(&0));
            if !hidden || self.talking {
                break;
            }
            self.tick(cx);
            self.script_tick(cx);
        }
    }

    /// 施法（條件與消耗同 Exult）：等級、法力、藥材都夠才放得出來。
    fn cast_spell(&mut self, spell: usize, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        if self.weather.0 == 3 {
            self.status = "魔法風暴：法術失效".into();
            cx.notify();
            return;
        }
        if self.talking || self.session.is_some() {
            return;
        }
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let circle = (spell / 8) as i64;
        let cost = spells::mana_cost(kind, spell);
        // `worn` 只記 shape：戴的是背包裡第一個同款的（`toggle_equip` 保證）。
        let ring = self.worn.iter().any(|w| w.1 == 296).then(|| self.inventory.iter().find(|i| i.shape == 296).map(|i| (i.shape, i.frame))).flatten();
        let need = if spells::reagent_ring(kind, ring) { Vec::new() } else { spells::reagents(kind, spell) };
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let (mana, level) = (a.props[5], combat::level_of(a.props[8]));
        let (x, y, z) = (a.cur.0, a.cur.1, a.tz);
        let missing = spells::missing(&self.inventory, &need);
        let problem = if !contains_shape(&self.inventory, 761) {
            Some("需要法術書（背包裡沒有）".to_string())
        } else if level < circle {
            Some(format!("等級不夠（第 {circle} 圈需要 {circle} 級，現在 {level} 級）"))
        } else if mana < cost {
            Some(format!("法力不足（需要 {cost}，現有 {mana}）"))
        } else if !self.talk.read(cx).has_function(0x640 + spell as u32) {
            // 放不出來就不扣藥材與法力。
            Some("這個法術無法施放".to_string())
        } else if !missing.is_empty() {
            let names: Vec<String> = missing.iter().map(|&f| self.object_name(spells::REAGENT_SHAPE, f, None, 1)).collect();
            Some(format!("缺少藥材：{}", names.join("、")))
        } else {
            None
        };
        if let Some(p) = problem {
            self.status = p.into();
            cx.notify();
            return;
        }
        // 施法時闔上法術書（Exult），不然等目標時它會擋在前面。
        self.show_spells = false;
        for &f in &need {
            if let Some((parent, n)) = spells::take_one(&mut self.inventory, f) {
                fix_open(&mut self.open, &ContRef { root: Root::Inv, path: parent }, n);
            }
        }
        if let Ok(l) = &mut self.data {
            if let Some(a) = l.map.npcs.first_mut() {
                a.props[5] -= cost;
            }
        }
        // Exult 施法時會把視窗全部收起來。
        self.close_all();
        self.status = format!("施放第 {} 圈法術 #{}", circle, spell % 8 + 1).into();
        self.run_function(0x640 + spell as u16, (x, y, z), 0, 0, 1, Caller::Npc(0), cx);
    }

    /// 執行 script 排定的 usecode 呼叫。
    pub(crate) fn run_call(&mut self, c: scripts::Call, cx: &mut Context<Self>) {
        let who = match (c.npc, &self.data) {
            (Some(n), _) => Caller::Npc(n),
            (None, Ok(l)) => {
                let (x, y, z) = c.at;
                let ci = (y as usize / 16) * 192 + x as usize / 16;
                let found = l.map.objects[ci].iter().position(|o| o.kind != rexult_data::map::ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == (x, y, z, c.shape));
                found.map_or(Caller::Egg, |i| Caller::Object(ci, i))
            }
            _ => Caller::Egg,
        };
        // 排隊等著的時候怪物可能已經死了。
        if let (Some(n), Ok(l)) = (c.npc, &self.data) {
            // 打死的那一下照樣要跑武器的 usecode（Exult 在扣血之後才呼叫）。
            if n >= l.base_npcs && l.map.npcs.get(n).is_none_or(|m| m.unused && c.event != scripts::WEAPON_HIT) {
                return;
            }
        }
        self.run_function(c.function, c.at, c.shape, c.frame, c.event, who, cx);
    }

    fn run_function(&mut self, fun: u16, (x, y, z): (u16, u16, u8), shape: u16, frame: u8, event: i64, who: Caller, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        if self.talking || self.session.is_some() || !self.talk.read(cx).has_function(fun as u32) {
            return;
        }
        let Ok(l) = &self.data else { return };
        let far = self.talk.read(cx).teleport_targets(fun as u32);
        let (map_objs, mut base) = snapshot(&l.map, (x as i32, y as i32), &far);
        let mut map = map_objs;
        let object = match who {
            Caller::Object(ci, i) => map.iter().position(|&(c, j, _)| (c, j) == (ci, i)),
            _ => None,
        };
        // 蛋本身：放在快照最後，對應的世界位置用 Npc 當作「不套回」的記號。
        let egg_idx = if let Some(k) = object {
            k
        } else if let Caller::Npc(n) = who {
            (1 << 30) + n
        } else {
            // usecode 蛋的 quality 是 data1 低位元組，傳送陷阱靠它找目的地。
            let data1 = l.map.eggs.iter().find(|g| (g.tx, g.ty, g.tz, g.shape, g.data2) == (x, y, z, shape, fun)).map_or(0, |g| g.data1);
            let me = egg_object((x, y, z), shape, frame, data1);
            // 快照裡已經有這顆蛋就用它，免得附近搜尋找到兩顆。
            let same = |o: &rexult_data::vm::WorldObj, m: &(usize, usize, ObjKind)| m.2 == ObjKind::Npc && (o.pos, o.shape, o.frame) == (me.pos, me.shape, me.frame);
            let exact = base.iter().zip(&map).position(|(o, m)| same(o, m) && o.quality == me.quality);
            exact.or_else(|| base.iter().zip(&map).position(|(o, m)| same(o, m))).unwrap_or_else(|| {
                map.push((0, 0, ObjKind::Npc));
                base.push(me);
                base.len() - 1
            })
        };
        let mut npc_pos: Vec<(usize, (i64, i64, i64))> = l.map.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| (n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64))).collect();
        // 剛被打死的目標也要讓 usecode 查得到位置。
        if let Caller::Npc(n) = who {
            if let Some(n) = l.map.npcs.get(n).filter(|n| n.unused) {
                npc_pos.push((n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64)));
            }
        }
        let hour = (self.clock / 60) as i64;
        self.session = Some(ObjSession { inv: None, inv_item: None, map, base: base.clone(), chained: self.from_script });
        let conts = self.push_items(cx);
        self.push_props(cx);
        if let Some(reach) = self.reach_check() {
            self.talk.update(cx, |t, _| t.set_reach(reach));
        }
        self.talk.update(cx, |t, _| t.start_object(egg_idx, fun as u32, event, base, &npc_pos, hour, conts));
        if self.talk.read(cx).active() {
            self.talking = true;
            if self.talk.read(cx).targeting() {
                self.status = "請在地圖上點選目標（Esc 取消）".into();
            }
        } else {
            self.finish_object(cx);
        }
        cx.notify();
    }

    /// 取回 VM 裡的物件，與快照比對，把變更套回世界。
    /// 執行 usecode 前：把背包、NPC 身上與快照中各容器的內容攤平交給 VM，回傳容器部分。
    fn push_items(&mut self, cx: &mut Context<Self>) -> std::collections::HashMap<usize, Vec<rexult_data::vm::ItemEntry>> {
        let mut conts = std::collections::HashMap::new();
        let Ok(l) = &self.data else { return conts };
        let (inv, inv_paths) = flatten(&self.inventory);
        let mut npcs = Vec::new();
        let mut npc_lists = Vec::new();
        // 怪物也算：有的法術清的是牠們身上的東西。剛召喚出來、`equip_spawned` 還沒收的不能蓋掉。
        for (n, npc) in l.map.npcs.iter().enumerate().skip(1).filter(|(n, _)| !self.conjured.contains(n)) {
            let (list, paths) = flatten(&npc.items);
            npcs.push((n, paths));
            npc_lists.push((n, list));
        }
        let mut cont_paths = std::collections::HashMap::new();
        for (k, &(ci, j, kind)) in self.session.iter().flat_map(|s| s.map.iter().enumerate()) {
            if kind == rexult_data::map::ObjKind::Npc {
                continue;
            }
            let Some(o) = l.map.objects.get(ci).and_then(|v| v.get(j)) else { continue };
            if let Some(items) = l.map.contents.get(&(o.tx, o.ty, o.tz, o.shape)) {
                let (list, paths) = flatten(items);
                conts.insert(k, list);
                cont_paths.insert(k, paths);
            }
        }
        let mut owned = std::collections::HashSet::new();
        owned.extend(owned_entries(&self.inventory, &inv_paths).into_iter().map(|at| (Ok(0), at)));
        for (n, paths) in &npcs {
            if let Some(npc) = l.map.npcs.get(*n) {
                owned.extend(owned_entries(&npc.items, paths).into_iter().map(|at| (Ok(*n), at)));
            }
        }
        for (&k, paths) in &cont_paths {
            let items = self.session.as_ref().and_then(|s| s.map.get(k)).and_then(|&(ci, j, _)| l.map.objects.get(ci)?.get(j)).and_then(|o| l.map.contents.get(&(o.tx, o.ty, o.tz, o.shape)));
            if let Some(items) = items {
                owned.extend(owned_entries(items, paths).into_iter().map(|at| (Err(k), at)));
            }
        }
        let born_female: std::collections::HashSet<usize> = l.map.npcs.iter().enumerate().filter(|(_, n)| n.female).map(|(i, _)| i).collect();
        let book = self.avatar_book().and_then(|i| i.circles).unwrap_or_default();
        self.pushed = Some(Pushed { inv: inv_paths, npcs, conts: cont_paths, book });
        let worn = self.worn_by_all();
        let stones = self.data.as_ref().map_or_else(|_| Vec::new(), |l| l.map.virtue_stones.clone());
        let facts = self.data.as_ref().ok().map(|l| rexult_data::vm::WorldFacts {
            col: l.col.clone(),
            infos: l.shared_infos.clone(),
            weapons: l.shared_weapons.clone(),
            armor: l.shared_armor.clone(),
            immunity: l.immunity.clone(),
            weights: l.shared_weights.clone(),
            monsters: Arc::new(l.monsters.clone()),
        });
        // 先登記怪物，下面的清單才放得進去。
        self.sync_monsters(cx);
        self.talk.update(cx, |t, _| {
            t.set_item_owners(owned, born_female);
            if let Some(facts) = facts {
                t.set_facts(facts);
                t.seed_marks(&stones);
            }
            t.set_inventory(inv);
            t.set_worn(worn);
            t.set_npc_items(npc_lists);
            t.set_book(book);
        });
        conts
    }

    /// 執行後：把 VM 改過的清單套回（要在世界物件變更之前，容器的鍵還是舊的）。
    /// 回傳被拿掉、還沒有新主人的法術書內容。
    fn pull_items(&mut self, objs: &[rexult_data::vm::WorldObj], cx: &mut Context<Self>) -> Vec<Extra> {
        let mut pool = Vec::new();
        // 被拿掉的世界容器：（`pool` 的第幾個, 它的內容在哪）。
        let mut emptied = Vec::new();
        let Some(pushed) = self.pushed.take() else { return pool };
        // usecode 可能拿走了開著的袋子或它前面的東西：記下是哪種容器，套回後對不上就關掉。
        let shapes: Vec<(u32, u16)> = self.open.iter().filter(|o| !o.r.path.is_empty()).filter_map(|o| self.container_shape(&o.r).map(|s| (o.id, s))).collect();
        let inv = self.talk.read(cx).inventory();
        let book = self.talk.read(cx).book();
        let lifted = self.talk.update(cx, |t, _| t.take_lifted());
        let (conts, npc_items) = self.talk.update(cx, |t, _| t.take_items());
        let Ok(l) = &mut self.data else { return pool };
        // 世界裡被拿掉的東西身上的法術與 quality 先收下。
        for (k, _) in objs.iter().enumerate().filter(|(_, o)| o.removed) {
            let Some(&(ci, j, kind)) = self.session.as_ref().and_then(|s| s.map.get(k)) else { continue };
            if kind == rexult_data::map::ObjKind::Npc {
                continue; // 沒有對應世界物件的項目
            }
            let Some(old) = l.map.objects.get(ci).and_then(|v| v.get(j)) else { continue };
            let circles = if old.shape == BOOK_SHAPE { l.map.books.remove(&(old.tx, old.ty, old.tz, old.shape)) } else { None };
            let extra = Extra { shape: old.shape, quality: stored_quality(l.infos.get(old.shape).class, old.shape, old.quality), circles, ..Default::default() };
            let key = (old.tx, old.ty, old.tz, old.shape);
            let holds = l.map.contents.get(&key).is_some_and(|v| !v.is_empty());
            if holds {
                emptied.push((pool.len(), key));
            }
            if holds || !extra.is_empty() {
                pool.push(extra);
            }
        }
        // 背包、NPC、容器的清單一起套回（東西可能在任兩份之間移動）。
        enum Home {
            Inv,
            Npc(usize),
            Cont(ContainerKey),
        }
        let mut homes = Vec::new();
        let mut lists = Vec::new();
        if let Some(flat) = inv {
            homes.push(Home::Inv);
            lists.push(Synced { items: std::mem::take(&mut self.inventory), flat, paths: pushed.inv });
        }
        for (n, paths) in pushed.npcs {
            if let (Some(npc), Some(flat)) = (l.map.npcs.get_mut(n), npc_items.get(n)) {
                homes.push(Home::Npc(n));
                lists.push(Synced { items: std::mem::take(&mut npc.items), flat: flat.clone(), paths });
            }
        }
        let mut cont_paths = pushed.conts;
        for (k, flat) in conts {
            let key = match self.session.as_ref().and_then(|s| s.map.get(k)) {
                Some(&(ci, j, _)) => l.map.objects.get(ci).and_then(|v| v.get(j)).map(|o| (o.tx, o.ty, o.tz, o.shape)),
                // 這次才生出來的容器（還不在世界清單裡）：用它要放的位置認。
                None => objs.get(k).filter(|o| o.created && o.placed && !o.removed).map(|o| {
                    let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
                    (x, y, o.pos.2.clamp(0, 255) as u8, o.shape)
                }),
            };
            let Some(key) = key else { continue };
            homes.push(Home::Cont(key));
            lists.push(Synced { items: l.map.contents.remove(&key).unwrap_or_default(), flat, paths: cont_paths.remove(&k).unwrap_or_default() });
        }
        // 拿到地上的袋子和法術書，內容跟著走（要趁原清單還沒改）。
        for (k, owner, at) in lifted {
            let Some(o) = objs.get(k).filter(|o| o.placed && !o.removed) else { continue };
            let key = |k: usize| {
                let &(ci, j, _) = self.session.as_ref()?.map.get(k)?;
                l.map.objects.get(ci)?.get(j).map(|o| (o.tx, o.ty, o.tz, o.shape))
            };
            let from = homes.iter().position(|h| match (h, owner) {
                (Home::Inv, Ok(0)) => true,
                (Home::Npc(a), Ok(b)) => *a == b,
                (Home::Cont(a), Err(b)) => key(b) == Some(*a),
                _ => false,
            });
            let Some(item) = from.and_then(|h| lists.get(h)).and_then(|s| items::node(&s.items, s.paths.get(at)?)) else { continue };
            let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
            let to = (x, y, o.pos.2.clamp(0, 255) as u8, o.shape);
            if !item.children.is_empty() {
                l.map.contents.insert(to, item.children.clone());
            }
            if let Some(circles) = item.circles {
                l.map.books.insert(to, circles);
            }
        }
        for (i, key) in emptied {
            if let Some(e) = pool.get_mut(i) {
                e.from = homes.iter().position(|h| matches!(h, Home::Cont(k) if *k == key));
            }
        }
        apply_lists(&mut lists, &mut pool);
        // 能疊的是數量類（3）；鑰匙的那個欄位是編號，不能拆。
        let stackable = |s: u16| l.infos.get(s).class == 3 || s == KEY_SHAPE;
        for list in &mut lists {
            split_unstackable(&mut list.items, &stackable);
        }
        for (home, list) in homes.into_iter().zip(lists) {
            match home {
                Home::Inv => {
                    follow_reshaped(&mut self.worn, &self.inventory, &list.items);
                    self.inventory = list.items;
                }
                Home::Npc(n) => l.map.npcs[n].items = list.items,
                Home::Cont(key) => {
                    if list.items.is_empty() {
                        l.map.contents.remove(&key);
                    } else {
                        l.map.contents.insert(key, list.items);
                    }
                }
            }
        }
        for (id, shape) in shapes {
            if self.open.iter().find(|o| o.id == id).and_then(|o| self.container_shape(&o.r)) != Some(shape) {
                self.open.retain(|o| o.id != id);
            }
        }
        // 法術書內容只在 usecode 真的改過時寫回（它可能剛給了一本新的並把法術加進去）。
        if let Some(book) = book.filter(|b| *b != pushed.book) {
            if let Some(it) = self.avatar_book_mut() {
                it.circles = Some(book);
            }
        }
        pool
    }

    /// 讓 usecode 看得到、打得到蛋孵出的怪物。
    pub(super) fn sync_monsters(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let base = l.base_npcs;
        let monsters: Vec<rexult_data::vm::MonsterState> = l
            .map
            .npcs
            .iter()
            .skip(base)
            .map(|n| rexult_data::vm::MonsterState {
                shape: n.shape,
                alignment: n.alignment,
                // Exult 對 usecode 回報盤問中的衛兵在戰鬥行程。
                schedule: match n.action.unwrap_or(n.schedule_type) {
                    guards::ARREST => 0,
                    k => k,
                },
                pos: (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64),
                props: n.props,
                gone: n.unused,
            })
            .collect();
        self.talk.update(cx, |t, _| t.sync_monsters(base, &monsters));
    }

    fn push_props(&mut self, cx: &mut Context<Self>) {
        let Ok(l) = &self.data else { return };
        let props: Vec<(usize, [i64; 10])> = l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num, n.props)).collect();
        let frames: Vec<u8> = l.map.npcs.iter().map(|n| n.frame).collect();
        self.talk.update(cx, |t, _| t.set_frames(&frames));
        let Ok(l) = &self.data else { return };
        let slot = self.slot;
        let scheduled: Vec<(usize, u8)> = l.map.npcs.iter().take(l.base_npcs).filter(|n| n.num > 0 && !n.follow).filter_map(|n| Some((n.num, n.kind_at(Some(slot))?))).collect();
        self.talk.update(cx, |t, _| t.set_scheduled(&scheduled));
        let walking: Vec<usize> = self.walks.iter().map(|w| w.npc).collect();
        self.talk.update(cx, |t, _| t.set_walking(&walking));
        let Ok(l) = &self.data else { return };
        let combat = self.combat;
        let now: Vec<(usize, u8, u8)> = l
            .map
            .npcs
            .iter()
            .take(l.base_npcs)
            .filter(|n| n.num > 0)
            .map(|n| {
                (
                    n.num,
                    if n.follow {
                        if combat {
                            0
                        } else {
                            31
                        }
                    } else {
                        n.action.unwrap_or(n.schedule_type)
                    },
                    n.alignment,
                )
            })
            .collect();
        let scene = rexult_data::vm::Scene {
            indoors: self.lift_cutoff != 255,
            gumps: !self.open.is_empty() || self.show_inventory,
            music: self.music.current.map_or(-1, |t| t as i64),
            busy_npcs: self.scripts.iter().filter_map(|r| r.npc()).collect(),
            busy_at: self.scripts.iter().filter_map(|r| r.object_at()).collect(),
            barges: self.data.as_ref().map_or_else(|_| Vec::new(), |l| l.map.barges.clone()),
            in_dungeon: self.avatar_in_dungeon(),
            owned: self.data.as_ref().map_or_else(|_| Default::default(), |l| l.map.owned.clone()),
        };
        self.sync_monsters(cx);
        let Ok(l) = &self.data else { return };
        let shapes: Vec<(usize, u16, bool)> = l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num, n.shape, l.map.polymorphed.contains_key(&n.num))).collect();
        self.talk.update(cx, |t, _| {
            t.set_shapes(&shapes);
            t.set_scene(scene);
            t.set_props(&props);
            t.set_schedules(&now);
            t.set_in_combat(combat);
        });
    }

    /// 執行後：把 VM 改過的屬性（生命、法力…）寫回；生命歸零的 NPC 倒下。
    fn pull_props(&mut self, cx: &mut Context<Self>) {
        if let Some(female) = self.talk.update(cx, |t, _| t.take_sex_change()) {
            self.female = female;
            // 換身體中（變形）外形由劇情管。
            if let Ok(l) = &mut self.data {
                if let Some(a) = l.map.npcs.first_mut().filter(|a| matches!(a.shape, 721 | 989)) {
                    a.shape = if female { 989 } else { 721 };
                }
            }
        }
        let vp = self.talk.read(cx).props();
        let Ok(l) = &mut self.data else { return };
        let mut died = Vec::new();
        for n in l.map.npcs.iter_mut() {
            let Some(&p) = vp.get(n.num) else { continue };
            if p != n.props {
                n.props = p;
                if n.num != 0 && !n.unused && n.is_dying() {
                    died.push(n.num);
                }
            }
        }
        // 先讓 VM 知道，隊伍名單才不含死者；屍體等物品套回後再做。
        for &n in &died {
            self.talk.update(cx, |t, _| t.set_npc_flag(n, 4));
        }
        self.deaths.extend(died);
    }

    /// 依 usecode 的隊伍旗標更新哪些 NPC 跟隨主角。
    fn sync_party(&mut self, cx: &mut Context<Self>) {
        let party = self.talk.read(cx).party();
        let Ok(l) = &mut self.data else { return };
        for n in l.map.npcs.iter_mut().skip(1) {
            let f = party.contains(&{ n.num });
            // 入隊就不記仇了，免得隊友回頭打聖者。
            if f && !n.follow {
                (n.opponent, n.picked) = (None, None);
                // 入隊就不再是原地等待（Exult 改排跟隨 31）。
                n.schedule_type = 31;
            }
            if n.follow && !f {
                n.path.clear();
                n.path_goal = None;
                n.held = false;
                // 劇情在他離隊時另外指定的活動（例如原地等）照做，否則下次換時段回日程。
                n.action = (n.schedule_type != 31).then_some(n.schedule_type);
            }
            n.follow = f;
        }
    }

    /// usecode 給剛生出來的怪物的東西（勇者試煉的狼身上的鑰匙）接在牠自帶的裝備後面，改過的數值也補上。
    fn equip_spawned(&mut self, cx: &mut Context<Self>) {
        let props = self.talk.read(cx).props();
        for num in std::mem::take(&mut self.conjured) {
            let mut given = [Synced { items: Vec::new(), flat: self.talk.read(cx).npc_items(num), paths: Vec::new() }];
            apply_lists(&mut given, &mut Vec::new());
            let Ok(l) = &mut self.data else { return };
            if let (Some(n), [list]) = (l.map.npcs.get_mut(num), given) {
                n.items.extend(list.items);
                if let Some(&p) = props.get(num) {
                    n.props = p;
                }
            }
        }
    }

    fn finish_object(&mut self, cx: &mut Context<Self>) {
        self.apply_usecode(cx);
        self.settle_deaths(cx);
    }

    fn apply_usecode(&mut self, cx: &mut Context<Self>) {
        if let Some((t, rep)) = self.talk.update(cx, |t, _| t.take_music()) {
            self.music.play(t, rep);
        }
        if let Some(w) = self.talk.update(cx, |t, _| t.take_weather()) {
            self.weather = (w.clamp(0, 6) as u8, 15);
            self.dirty = true;
        }
        let w = self.weather.0 as i64;
        self.talk.update(cx, |t, _| t.put_weather(w));
        self.pull_props(cx);
        self.sync_party(cx);
        let mut scripts = self.talk.update(cx, |t, _| t.take_scripts());
        // 背包裡的物品沒有世界物件可播：趁快照還在先跑完（用掉、換影格）。
        if let Some(k) = self.session.as_ref().and_then(|s| s.inv.as_ref()).map(|i| i.2) {
            scripts.retain(|e| match e {
                rexult_data::vm::Event::Script { target: rexult_data::vm::ScriptTarget::Obj(i), ops, .. } if *i == k => {
                    // 它要說的話浮在聖者頭上。
                    for pair in ops.windows(2) {
                        if let [rexult_data::script::Cell::Int(0x52), rexult_data::script::Cell::Str(text)] = pair {
                            self.add_label(LabelAt::Npc(0), text.trim_matches(['@', ' ']).to_string());
                        }
                    }
                    self.talk.update(cx, |t, _| t.finish_script(k, ops.clone()));
                    false
                }
                _ => true,
            });
        }
        let objs = if self.session.is_some() { self.talk.update(cx, |t, _| t.take_world()) } else { Vec::new() };
        let mut extras = self.pull_items(&objs, cx);
        use rexult_data::map::FixedObject;
        let Some(sess) = self.session.take() else {
            // 純對話：沒有物件快照，只有 NPC 的 script。
            self.queue_scripts(scripts, &[], &[], false);
            self.equip_spawned(cx);
            return;
        };
        if let Some((root, path, k)) = sess.inv {
            // 清單裡的物品被用掉（removed）就少一件；否則同步它的影格。VM 可能已改過清單，位置不對就依 shape 找。
            if let (Some(o), Some(&(shape, frame, _))) = (objs.get(k), sess.inv_item.as_ref()) {
                let same = |i: &Item| i.shape == shape && i.frame == frame;
                let mine = root == Root::Inv;
                let items = self.list(&ContRef::top(root)).to_vec();
                let found = if node(&items, &path).is_some_and(same) { Some(path) } else { flatten(&items).1.into_iter().find(|p| node(&items, p).is_some_and(same)) };
                if let Some((&last, parent)) = found.as_deref().and_then(<[usize]>::split_last) {
                    let keeps_count = self.data.as_ref().is_ok_and(|l| l.infos.get(shape).class == 3) || shape == KEY_SHAPE;
                    let mut reshaped = None;
                    let mut gone = false;
                    if let Some(list) = self.list_of(&ContRef { root, path: parent.to_vec() }) {
                        if !o.removed {
                            // 只寫回這件物件本身被改過的欄位：usecode 可能另外經背包清單改了它。
                            let before = &sess.base[k];
                            if o.shape != before.shape {
                                let was = list[last].shape;
                                // 穿戴記錄指的是該外形的第一件。
                                if mine && parent.is_empty() && list.iter().position(|i| i.shape == was) == Some(last) {
                                    reshaped = Some((was, o.shape));
                                }
                                list[last].shape = o.shape;
                            }
                            if o.frame != before.frame {
                                list[last].frame = o.frame;
                            }
                            if !keeps_count && o.quality != before.quality {
                                list[last].quality = o.quality;
                            }
                        } else if units(shape, list[last].quantity) > 1 {
                            list[last].quantity -= 1;
                        } else {
                            list.remove(last);
                            gone = true;
                        }
                    }
                    if let Some((was, now)) = reshaped {
                        self.worn.iter_mut().filter(|w| w.1 == was).for_each(|w| w.1 = now);
                    }
                    if gone {
                        fix_open(&mut self.open, &ContRef { root, path: parent.to_vec() }, last);
                    }
                    self.dirty |= !mine;
                }
            }
        }
        let Ok(l) = &mut self.data else { return };
        let mut remove: Vec<(usize, usize)> = Vec::new();
        let mut add: Vec<(usize, FixedObject)> = Vec::new();
        // 只有「會擋路的一般物件」變了才需要重算碰撞（門另外處理）。
        let blocks = |shape: u16| {
            let i = l.infos.get(shape);
            i.solid && !i.door
        };
        let mut solid_changed = false;
        // 換了 shape 或位置的容器，內容物要跟著走。
        let mut moved: Vec<(ContainerKey, ContainerKey)> = Vec::new();
        let chunk_of = |x: u16, y: u16| (y as usize / 16) * 192 + x as usize / 16;
        for (k, o) in objs.iter().enumerate() {
            if k < sess.base.len() {
                let (ci, i, kind) = sess.map[k];
                if kind == rexult_data::map::ObjKind::Npc {
                    // 蛋這類沒有對應世界物件的項目：usecode 改了它的 quality（常拿來數次數）
                    // 或把它移除，要記到蛋上，下次觸發才接得上（魔法 gremlin 的蛋靠這個停下來）。
                    let b = &sess.base[k];
                    if o.quality != b.quality || o.removed {
                        let at = (b.pos.0, b.pos.1, b.pos.2);
                        let found =
                            l.map.eggs.iter().position(|g| (g.tx as i64, g.ty as i64, g.tz as i64, g.shape, g.frame) == (at.0, at.1, at.2, b.shape, b.frame) && g.data1 & 0xff == u16::from(b.quality));
                        if let Some(n) = found {
                            if o.removed {
                                l.map.remove_egg(n);
                                self.traps.retain(|t| t.egg != n);
                            } else if let Some(g) = l.map.eggs.get_mut(n) {
                                g.changed = true;
                                g.data1 = (g.data1 & !0xff) | u16::from(o.quality);
                            }
                        }
                    }
                    continue;
                }
                if *o == sess.base[k] {
                    continue;
                }
                solid_changed |= blocks(sess.base[k].shape) || blocks(o.shape);
                if o.removed {
                    remove.push((ci, i));
                    continue;
                }
                let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
                let new = FixedObject { kind, tx: x, ty: y, tz: o.pos.2.clamp(0, 255) as u8, shape: o.shape, frame: o.frame, quality: o.quality, temporary: o.temporary };
                if let Some(old) = l.map.objects[ci].get(i) {
                    moved.push(((old.tx, old.ty, old.tz, old.shape), (new.tx, new.ty, new.tz, new.shape)));
                }
                if chunk_of(x, y) == ci {
                    l.map.objects[ci][i] = new;
                } else {
                    remove.push((ci, i));
                    add.push((chunk_of(x, y), new));
                }
            } else if o.created && o.placed && !o.removed {
                solid_changed |= blocks(o.shape);
                let (x, y) = (o.pos.0.clamp(0, 3071) as u16, o.pos.1.clamp(0, 3071) as u16);
                add.push((
                    chunk_of(x, y),
                    FixedObject { kind: rexult_data::map::ObjKind::Loose, tx: x, ty: y, tz: o.pos.2.clamp(0, 255) as u8, shape: o.shape, frame: o.frame, quality: o.quality, temporary: o.temporary },
                ));
            }
        }
        l.map.rekey_contents(&moved);
        scripts::retarget(&mut self.scripts, &mut self.calls, &mut self.item_calls, &moved);
        for o in &mut self.open {
            if let Root::World(key) = &mut o.r.root {
                if let Some(&(_, to)) = moved.iter().find(|m| m.0 == *key) {
                    *key = to;
                }
            }
        }
        // 劇情把開著的箱子鎖上了：關掉視窗。
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        self.open.retain(|o| !matches!(o.r.root, Root::World(k) if items::is_locked(kind, k.3)));
        remove.sort_unstable_by(|a, b| b.cmp(a));
        remove.dedup();
        for (ci, i) in remove {
            l.map.objects[ci].remove(i);
        }
        for (ci, o) in add {
            // 東西從清單移到地上：把法術與 quality 帶過去。
            let mut o = o;
            if let Some(k) = extras.iter().position(|e| e.shape == o.shape) {
                let e = extras.remove(k);
                if o.quality == 0 {
                    o.quality = e.quality;
                }
                if let Some(c) = e.circles {
                    l.map.books.entry((o.tx, o.ty, o.tz, o.shape)).or_insert(c);
                }
            }
            l.map.objects[ci].push(o);
        }
        // 世界變了：重算會擋路的東西。
        self.closed_doors = l.map.closed_door_tiles(&l.infos);
        if solid_changed {
            l.col = Arc::new(Collision::build(&l.map, &l.infos));
        }
        // 物件變更套用完才收 script：對象用世界裡的位置認。
        self.queue_scripts(scripts, &objs, &sess.map, sess.chained);
        self.equip_spawned(cx);
        self.dirty = true;
        cx.notify();
    }

    fn locked(&self, shape: u16) -> bool {
        items::is_locked(if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate }, shape)
    }

    fn is_container(&self, shape: u16) -> bool {
        self.data.as_ref().is_ok_and(|l| l.infos.get(shape).class == 6)
    }

    /// 背包視窗列出的東西：`shown`（已穿在主角身上的）、隱藏物件與主背包本身除外。
    fn pack_list(&self, shown: &std::collections::HashSet<usize>) -> Vec<usize> {
        let top = ContRef::top(Root::Inv);
        (0..self.inventory.len()).filter(|&n| !shown.contains(&n) && !is_hidden(self.inventory[n].shape) && !self.is_main_pack(&top, n)).collect()
    }

    /// 工具列上的背包件數。
    fn pack_count(&self) -> usize {
        let worn = self.worn.iter().filter_map(|&(_, sh)| self.inventory.iter().position(|i| i.shape == sh)).collect();
        self.pack_list(&worn).len()
    }

    /// 主角或隊友身上第一個背包（801）：它的內容在開局時已提到最上層。
    fn is_main_pack(&self, r: &ContRef, n: usize) -> bool {
        r.path.is_empty() && !matches!(r.root, Root::World(_)) && self.list(r).iter().position(|i| i.shape == 801) == Some(n) && self.list(r)[n].children.is_empty()
    }

    fn list(&self, r: &ContRef) -> &[Item] {
        let root: &[Item] = match (&r.root, &self.data) {
            (Root::Inv, _) => &self.inventory,
            (Root::Npc(n), Ok(l)) => l.map.npcs.iter().find(|x| x.num == *n).map_or(&[][..], |x| &x.items),
            (Root::World(k), Ok(l)) => l.map.contents.get(k).map_or(&[][..], |v| v),
            _ => &[],
        };
        items::list(root, &r.path).unwrap_or(&[])
    }

    fn list_of(&mut self, r: &ContRef) -> Option<&mut Vec<Item>> {
        let root = match (&r.root, &mut self.data) {
            (Root::Inv, _) => &mut self.inventory,
            (Root::Npc(n), Ok(l)) => &mut l.map.npcs.iter_mut().find(|x| x.num == *n)?.items,
            (Root::World(k), Ok(l)) => l.map.contents.entry(*k).or_default(),
            _ => return None,
        };
        list_mut(root, &r.path)
    }

    /// 清單 `r` 本身是哪個容器（背包與 NPC 身上的最上層不是容器）。
    fn container_shape(&self, r: &ContRef) -> Option<u16> {
        match r.path.split_last() {
            Some((&n, parent)) => self.list(&ContRef { root: r.root, path: parent.to_vec() }).get(n).map(|i| i.shape),
            None => match r.root {
                Root::World(k) => Some(k.3),
                _ => None,
            },
        }
    }

    /// 從清單拿走第 `n` 件；開著的袋子路徑跟著調整。
    fn take_item(&mut self, r: &ContRef, n: usize) -> Option<Item> {
        let list = self.list_of(r)?;
        if n >= list.len() {
            return None;
        }
        let it = list.remove(n);
        fix_open(&mut self.open, r, n);
        if r.root == Root::Inv && r.path.is_empty() && !self.inventory.iter().any(|i| i.shape == it.shape) {
            self.worn.retain(|w| w.1 != it.shape);
        }
        if let (Root::World(k), Ok(l)) = (&r.root, &mut self.data) {
            if l.map.contents.get(k).is_some_and(|v| v.is_empty()) {
                l.map.contents.remove(k);
            }
        }
        Some(it)
    }

    fn open_bag(&mut self, r: ContRef, cx: &mut Context<Self>) {
        if let Some((&n, parent)) = r.path.split_last() {
            if self.is_main_pack(&ContRef { root: r.root, path: parent.to_vec() }, n) {
                self.status = "背包裡的東西就在背包視窗".into();
                cx.notify();
                return;
            }
        }
        if let Some(shape) = self.container_shape(&r) {
            let name = self.item_name(shape);
            if self.locked(shape) {
                self.status = format!("{name}鎖住了").into();
                cx.notify();
                return;
            }
            self.status = if self.list(&r).is_empty() { format!("{name}是空的").into() } else { format!("打開了{name}").into() };
            self.open_window(r);
        }
        cx.notify();
    }

    /// 雙擊清單 `list` 裡的容器：一般的打開；身上上鎖的跑 usecode（黑門的封盒靠這個拆封），
    /// 其他上鎖的由 [`Self::open_bag`] 提示。
    fn activate_container(&mut self, list: ContRef, n: usize, shape: u16, cx: &mut Context<Self>) {
        if self.locked(shape) && list.root == Root::Inv && self.talk.read(cx).has_usecode(shape) {
            let mut path = list.path;
            path.push(n);
            self.use_item(path, cx);
        } else {
            self.open_bag(list.child(n), cx);
        }
    }

    /// 雙擊開著的容器或隊友包裡第 `n` 件：袋子就打開，有 usecode 的就地使用；其餘沒有反應，拿東西要用拖的
    /// （Exult `Gump_manager::double_clicked` 只呼叫 `activate`）。
    fn use_from_container(&mut self, open: ContRef, n: usize, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        let Some((shape, frame)) = self.list(&open).get(n).map(|i| (i.shape, i.frame)) else { return };
        if self.is_container(shape) {
            self.activate_container(open, n, shape, cx);
        } else if self.talk.read(cx).has_usecode(shape) {
            let mut path = open.path;
            path.push(n);
            self.use_item_event(open.root, path, 1, cx);
        } else {
            self.status = format!("{}沒有反應", self.object_name(shape, frame, None, 1)).into();
            cx.notify();
        }
    }

    /// 雙擊隊友的穿戴畫面或背包裡第 `n` 件。
    fn use_from_npc(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(num) = self.npc_view else { return };
        self.use_from_container(ContRef::top(Root::Npc(num)), n, cx);
    }

    /// 隊友的物品裡哪些「穿著」：玩家沒收起來的東西裡，每個欄位取第一件符合 `READY.DAT` 的。
    fn npc_worn(&self, items: &[Item]) -> Vec<(u8, usize)> {
        self.data.as_ref().map(|l| rexult_data::monsters::worn_slots(items, &l.ready)).unwrap_or_default()
    }

    /// 讓隊友穿上清單中第 `at` 件：同欄位的其他東西收起來。不能穿的就留在包裡。
    fn npc_wear(&mut self, num: usize, at: usize) {
        use rexult_data::monsters::slot::{clashes, NONE};
        let Ok(l) = &mut self.data else { return };
        let Some(n) = l.map.npcs.iter_mut().find(|n| n.num == num) else { return };
        let Some(sl) = n.items.get(at).map(|i| l.ready.get(&i.shape).copied().unwrap_or(NONE)) else { return };
        for (k, it) in n.items.iter_mut().enumerate() {
            let other = l.ready.get(&it.shape).copied().unwrap_or(NONE);
            if k == at {
                it.stowed = sl == NONE;
            } else if sl != NONE && other != NONE && clashes(sl, other) {
                it.stowed = true;
            }
        }
        self.dirty = true;
    }

    /// 主角與各 NPC 身上穿戴的東西 `(欄位碼, shape, frame)`，給 usecode 查。
    fn worn_by_all(&self) -> std::collections::HashMap<usize, Vec<(u8, u16, u8)>> {
        let mut out = std::collections::HashMap::new();
        out.insert(0, self.worn.iter().filter_map(|&(sl, shape)| self.inventory.iter().find(|i| i.shape == shape).map(|i| (sl, shape, i.frame))).collect());
        if let Ok(l) = &self.data {
            for (n, npc) in l.map.npcs.iter().enumerate().take(l.base_npcs).skip(1) {
                out.insert(n, self.npc_worn(&npc.items).into_iter().map(|(sl, i)| (sl, npc.items[i].shape, npc.items[i].frame)).collect());
            }
        }
        out
    }

    fn drag_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((win, start, off)) = self.win_drag {
            let new = (off.0 + f32::from(pos.x - start.x), off.1 + f32::from(pos.y - start.y));
            if self.win_off.get(&win).copied().unwrap_or_default() != new {
                self.win_off.insert(win, new);
                cx.notify();
            }
        }
        // 牆、門、大型家具（重量 0）一開始就拖不動（Exult `Dragging_info::start`）。
        let moved = |d: &Drag| {
            let (dx, dy) = (f32::from(pos.x - d.start.x), f32::from(pos.y - d.start.y));
            !d.active && dx * dx + dy * dy > 36.0
        };
        // 搆不到的東西一開始就拿不起來（Exult `Dragging_info::start`）。
        let far = self.drag.as_ref().filter(|d| moved(d)).is_some_and(|d| match &d.src {
            DragSrc::World(ci, i) => {
                let at = self.data.as_ref().ok().and_then(|l| l.map.objects.get(*ci)?.get(*i).map(|o| (o.tx, o.ty, o.tz)));
                at.is_some_and(|at| !self.reaches(d.shape, d.frame, at, 5))
            }
            DragSrc::Item(r, _) => !self.reaches_root(r.root),
        });
        if far {
            self.drag = None;
            self.status = "搆不到".into();
            cx.notify();
            return;
        }
        if let Some((shape, frame)) = self.drag.as_ref().filter(|d| moved(d) && matches!(d.src, DragSrc::World(..))).map(|d| (d.shape, d.frame)) {
            if !self.cheats.hack_mover && self.immovable(shape) {
                self.refuse_drag(shape, frame, cx);
                return;
            }
        }
        let Some(d) = &mut self.drag else { return };
        d.active |= moved(d);
        d.pos = pos;
        if d.active {
            cx.notify();
        }
    }

    /// 重量 0 代表搬不動。
    fn immovable(&self, shape: u16) -> bool {
        self.data.as_ref().is_ok_and(|l| l.weights.get(usize::from(shape)).copied().unwrap_or(0) == 0)
    }

    fn refuse_drag(&mut self, shape: u16, frame: u8, cx: &mut Context<Self>) {
        self.drag = None;
        let name = self.object_name(shape, frame, None, 1);
        self.refuse(refusal::Refusal::TooHeavy, format!("{name}拿不起來"), cx);
    }

    fn drag_end(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.win_drag = None;
        let Some(d) = self.drag.take() else { return };
        if d.active && !self.talking {
            self.drop_drag(d, pos, cx);
        }
        cx.notify();
    }

    /// 拖拉落點上的世界容器（箱子、袋子…）。
    /// 主角伸手拿不拿得到這個位置的東西（最遠 `max` 格，牆和關著的門擋住）。
    fn reaches(&self, shape: u16, frame: u8, at: (u16, u16, u8), max: i32) -> bool {
        if self.cheats.hack_mover {
            return true;
        }
        let Ok(l) = &self.data else { return false };
        let Some(a) = l.map.npcs.first() else { return false };
        let closed = &self.closed_doors;
        let from = (a.cur.0.into(), a.cur.1.into(), a.tz.into());
        l.col.can_reach(from, l.infos.dims(shape, frame), (at.0.into(), at.1.into(), at.2.into()), max, &|x, y| closed.contains(&(rexult_data::map::wrap(x), rexult_data::map::wrap(y))))
    }

    /// 開著的清單（背包、隊友、世界裡的容器）現在搆不搆得著。
    fn reaches_root(&self, root: Root) -> bool {
        match root {
            Root::Inv => true,
            Root::Npc(num) => {
                let at = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == num)).map(|n| (n.shape, n.cur, n.tz));
                at.is_some_and(|(shape, cur, tz)| self.reaches(shape, 0, (cur.0, cur.1, tz), 5))
            }
            Root::World((x, y, z, shape)) => self.reaches(shape, 0, (x, y, z), 5),
        }
    }

    /// 世界像素 `(wx, wy)` 上點得到的物件（不透明像素），偏好有 usecode 的、可移動的、最上層的。
    fn object_under(&self, (wx, wy): (i32, i32), skip: Option<(usize, usize)>, cx: &Context<Self>) -> Option<(usize, usize)> {
        use rexult_data::map::ObjKind;
        let (ax, ay) = self.avatar()?;
        let l = self.data.as_ref().ok()?;
        let mut best: Option<((u8, bool, bool, u16, u16), usize, usize)> = None;
        for ci in rexult_data::map::chunks_near(ax.into(), ay.into(), 16) {
            for (i, o) in l.map.objects[ci].iter().enumerate() {
                if o.kind != ObjKind::Npc && skip != Some((ci, i)) && o.tz < self.lift_cutoff && l.renderer.object_hit(o, wx, wy) {
                    let key = pick_key(o, self.talk.read(cx).has_usecode(o.shape));
                    if best.is_none_or(|(k, _, _)| key > k) {
                        best = Some((key, ci, i));
                    }
                }
            }
        }
        best.map(|(_, ci, i)| (ci, i))
    }

    /// 拖到地圖上的東西會落在哪裡（Exult `Dragging_info::drop_on_map`）：游標下有同種的一疊就併進去，
    /// 有別的東西就放到它上面，否則從原本的高度往上找放得下的地方。
    fn drop_spot(&self, item: &Item, d: &Drag, (wx, wy): (i32, i32), cx: &Context<Self>) -> Result<Spot, &'static str> {
        use rexult_data::map::{wrap, ObjKind};
        let Ok(l) = &self.data else { return Err("那裡放不下") };
        let Some(a) = l.map.npcs.first() else { return Err("那裡放不下") };
        let (ax, ay, az) = (i32::from(a.cur.0), i32::from(a.cur.1), i32::from(a.tz));
        let skip = match &d.src {
            DragSrc::World(ci, i) => Some((*ci, *i)),
            DragSrc::Item(..) => None,
        };
        let found = self.object_under((wx, wy), skip, cx).and_then(|(ci, i)| l.map.objects[ci].get(i).copied());
        // 看不見的高度不能放。
        let max = (az + 5).min(i32::from(self.lift_cutoff) - 1);
        let size = l.infos.dims(item.shape, item.frame);
        // 抬高的東西畫面位置往左上偏，格子要照高度換算。
        let tile = |lift: i32| ((wx + 4 * lift).div_euclid(8), (wy + 4 * lift).div_euclid(8));
        let fall = |lift: i32| {
            let (tx, ty) = tile(lift);
            l.col.drop_lift(size, (tx, ty), lift).filter(|&z| z > 0 || !l.col.is_water(tx, ty)).map(|z| (tx, ty, z))
        };
        let pile = found.filter(|o| o.kind == ObjKind::Loose && o.shape == item.shape && l.infos.get(o.shape).class == 3 && u16::from(o.quality & 0x7f) + item.quantity <= stacks::MAX_STACK);
        let spot = if let Some(o) = pile {
            Some((i32::from(o.tx), i32::from(o.ty), i32::from(o.tz)))
        } else {
            let on_top = match found {
                Some(o) => {
                    let top = i32::from(o.tz) + l.infos.dims(o.shape, o.frame).2;
                    if top > max {
                        return Err("放不上去");
                    }
                    fall(top)
                }
                None => None,
            };
            let start = match &d.src {
                DragSrc::World(ci, i) => l.map.objects[*ci].get(*i).map_or(az, |o| i32::from(o.tz)),
                DragSrc::Item(..) => az,
            };
            on_top.or_else(|| (start..=max).find_map(fall))
        };
        let Some((tx, ty, z)) = spot else { return Err("那裡放不下") };
        if rexult_data::map::delta(ax, tx).abs().max(rexult_data::map::delta(ay, ty).abs()) > 5 {
            return Err("太遠了，放不到那裡");
        }
        let at = (wrap(tx), wrap(ty), z.clamp(0, 15) as u8);
        // 落點比人低時，從人的高度看過去也算（東西會掉下去）。
        let reach = |lift: u8| self.reaches(item.shape, item.frame, (at.0, at.1, lift), 5);
        if !reach(at.2) && !(i32::from(at.2) < az && reach(a.tz)) {
            return Err("搆不到那裡");
        }
        Ok(Spot { at, merge: pile.is_some() })
    }

    /// 把拖拉的物品放到 `pos`：主角 gump（穿戴）、背包、容器或袋子、隊友，或世界地面。
    fn drop_drag(&mut self, d: Drag, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.avatar_down() {
            cx.notify();
            return;
        }
        use rexult_data::map::ObjKind;
        use rexult_data::monsters::slot::NONE;
        let b = self.view_bounds();
        let (rx, ry) = (f32::from(pos.x - b.origin.x), f32::from(pos.y - b.origin.y));
        let inside = |x: f32, y: f32, w: f32, h: f32| rx >= x && rx < x + w && ry >= y && ry < y + h;
        // 最上層蓋住落點的視窗。
        let over = self.gump_rects.iter().rev().find(|r| inside(r.1, r.2, r.3, r.4)).map(|r| r.0);
        // 落在那個視窗裡的袋子圖示上（自己除外）。
        let own = match &d.src {
            DragSrc::Item(r, n) => Some(r.child(*n)),
            DragSrc::World(..) => None,
        };
        let bag = self.bag_rects.iter().rev().find(|r| Some(r.0) == over && Some(&r.1) != own.as_ref() && inside(r.2, r.3, r.4, r.5)).map(|r| r.1.clone());
        let name = self.object_name(d.shape, d.frame, None, 1);
        let Ok(l) = &self.data else { return };
        let Some(av) = l.map.npcs.first() else { return };
        let (ax, ay) = (av.cur.0 as i32, av.cur.1 as i32);
        let cap = av.props[0] * 2 * 10;
        let equippable = l.ready.get(&d.shape).is_some_and(|&s| s != NONE);
        // 來源物品（含內容物）。
        let (item, src_key) = match &d.src {
            DragSrc::Item(r, n) => {
                let Some(it) = self.list(r).get(*n).filter(|i| i.shape == d.shape) else { return };
                (it.clone(), None)
            }
            DragSrc::World(ci, i) => {
                let Some(o) = l.map.objects.get(*ci).and_then(|v| v.get(*i)).copied().filter(|o| o.shape == d.shape && o.kind == ObjKind::Loose) else { return };
                if !self.cheats.hack_mover && l.weights.get(o.shape as usize).copied().unwrap_or(0) == 0 {
                    self.refuse(refusal::Refusal::TooHeavy, format!("{name}拿不起來"), cx);
                    return;
                }
                if rexult_data::map::delta(ax, o.tx.into()).abs().max(rexult_data::map::delta(ay, o.ty.into()).abs()) > 5 {
                    self.refuse(refusal::Refusal::Unreachable, format!("{name}太遠了"), cx);
                    return;
                }
                let key = (o.tx, o.ty, o.tz, o.shape);
                let mut it = Item::new(o.shape, o.frame, carried(l.infos.get(o.shape).class, o.shape, o.quality));
                it.children = l.map.contents.get(&key).cloned().unwrap_or_default();
                it.circles = l.map.books.get(&key).copied();
                it.quality = stored_quality(l.infos.get(o.shape).class, o.shape, o.quality);
                it.owned = l.map.owned.contains(&key);
                (it, Some(key))
            }
        };
        let name = self.object_name(item.shape, item.frame, Some(item.quality), 1);
        // 目的地：某份清單，或地面（`None`）。
        let inv_top = ContRef::top(Root::Inv);
        let (wx, wy) = self.world_px(pos);
        let onto_bag = bag.is_some();
        let dest: Option<ContRef> = if let Some(b) = bag {
            Some(b)
        } else {
            match over {
                Some(Win::Actor | Win::Pack) => Some(inv_top.clone()),
                Some(Win::Cont(id)) => match self.open.iter().find(|o| o.id == id) {
                    Some(o) => Some(o.r.clone()),
                    None => return,
                },
                Some(Win::Npc | Win::NpcPack) => match self.npc_view {
                    Some(n) => Some(ContRef::top(Root::Npc(n))),
                    None => return,
                },
                Some(Win::Stats | Win::Spells) => return,
                None => match self.person_at(wx, wy) {
                    // 和原版一樣：拖到主角身上就是收進背包。
                    Some(0) if matches!(&d.src, DragSrc::Item(r, _) if r.root == Root::Inv) => return,
                    Some(0) => Some(inv_top.clone()),
                    // 只有隊友收下。
                    Some(num) => {
                        let Some(n) = l.map.npcs.iter().find(|x| x.num == num) else { return };
                        if !n.follow {
                            self.refuse(refusal::Refusal::No, format!("{}不想要{name}", n.name), cx);
                            return;
                        }
                        if rexult_data::map::delta(ax, n.cur.0.into()).abs().max(rexult_data::map::delta(ay, n.cur.1.into()).abs()) > 5 {
                            self.refuse(refusal::Refusal::OutOfRange, format!("{}太遠了", n.name), cx);
                            return;
                        }
                        Some(ContRef::top(Root::Npc(num)))
                    }
                    // 地圖上的箱子、桌子：放在它上面（Exult `Container_game_object::drop` 只收身上的容器）。
                    None => None,
                },
            }
        };
        // 放進容器或交給人之前也要搆得到。
        if let Some(to) = &dest {
            let same = matches!(&d.src, DragSrc::Item(r, _) if r.root == to.root);
            if !same && !self.reaches_root(to.root) {
                self.refuse(refusal::Refusal::OutOfRange, "搆不到", cx);
                return;
            }
        }
        // 地面落點：格子、高度、併進去的那一疊。
        let mut ground = None;
        if dest.is_none() {
            match self.drop_spot(&item, &d, (wx, wy), cx) {
                Ok(spot) => ground = Some(spot),
                Err(why) => {
                    // 「太高」與一般的放不下在原版是不同的游標。
                    let kind = match why {
                        "放不上去" => refusal::Refusal::Blocked,
                        "太遠了，放不到那裡" => refusal::Refusal::OutOfRange,
                        _ => refusal::Refusal::No,
                    };
                    self.refuse(kind, why, cx);
                    return;
                }
            }
        }
        // 拿走一疊：先問要幾個（放回原來那份清單不用問），重量和容量照要拿的份量算。
        let stacked = l.infos.get(item.shape).class == 3 && item.quantity > 1;
        let moves = !matches!((&d.src, &dest), (DragSrc::Item(from, _), Some(to)) if from == to);
        if stacked && moves && d.amount.is_none() {
            let max = i64::from(item.quantity);
            self.split = Some(stacks::Split { drag: d, pos, value: max, max });
            cx.notify();
            return;
        }
        let (si, ammo) = (self.is_si, l.ammo_family.contains_key(&item.shape));
        let mut item = item;
        item.stowed = false;
        // 只拿一部分：剩下的留在原地。
        let left = d.amount.filter(|_| stacked && moves).map_or(0, |n| item.quantity.saturating_sub(n));
        if left > 0 {
            item.quantity -= left;
            item.frame = stacks::stack_frame(si, item.shape, item.frame, item.quantity, ammo);
        }
        if let Some(to) = &dest {
            match &d.src {
                // 原地放下：只處理穿脫。
                DragSrc::Item(from, n) if from == to => {
                    // 在同一個視窗裡挪位置。
                    if let Some(at) = over.filter(|_| !onto_bag).and_then(|w| self.gump_spot(w, pos, d.shape, d.frame)) {
                        if let Some(it) = self.list_of(from).and_then(|v| v.get_mut(*n)) {
                            it.pos = Some(at);
                            self.dirty = true;
                            self.dropped_sound();
                        }
                    }
                    if let (Root::Npc(num), true) = (&from.root, from.path.is_empty()) {
                        let worn = self.npc_worn(self.list(from)).iter().any(|w| w.1 == *n);
                        if over == Some(Win::Npc) && !worn {
                            self.npc_wear(*num, *n);
                            // 紙娃娃沒有擺放區，上面挪位置那段不會出聲。
                            if self.npc_worn(self.list(from)).iter().any(|w| w.1 == *n) {
                                self.dropped_sound();
                            }
                        } else if over == Some(Win::NpcPack) && worn {
                            if let Some(it) = self.list_of(from).and_then(|v| v.get_mut(*n)) {
                                it.stowed = true;
                                self.dirty = true;
                            }
                        }
                    }
                    if *from == inv_top {
                        let worn = self.worn.iter().any(|w| w.1 == d.shape);
                        if (over == Some(Win::Pack) && worn) || (over == Some(Win::Actor) && equippable && !worn) {
                            self.toggle_equip(*n, cx);
                            if !worn && self.worn.iter().any(|w| w.1 == d.shape) {
                                self.dropped_sound();
                            }
                        }
                    }
                    return;
                }
                DragSrc::Item(from, n) if from.root == to.root && to.path.starts_with(&from.child(*n).path) => {
                    self.refuse(refusal::Refusal::No, format!("{name}不能放進自己裡面"), cx);
                    return;
                }
                _ => {}
            }
            if src_key.is_some_and(|k| to.root == Root::World(k)) {
                self.refuse(refusal::Refusal::No, format!("{name}不能放進自己裡面"), cx);
                return;
            }
            // 放進容器：同種容器不能互裝、體積要放得下。
            if let Some(shape) = self.container_shape(to) {
                if !can_put(shape, self.list(to), item.shape, &l.volumes) {
                    self.refuse(refusal::Refusal::WontFit, format!("{}放不下{name}", self.item_name(shape)), cx);
                    return;
                }
            }
            if let Root::Npc(num) = to.root {
                let theirs = matches!(&d.src, DragSrc::Item(r, _) if r.root == to.root);
                let full = l.map.npcs.iter().find(|x| x.num == num).is_some_and(|n| total_weight(&n.items, &l.weights) + items::weight(&item, &l.weights) > n.props[0] * 2 * 10);
                if !theirs && full {
                    self.refuse(refusal::Refusal::TooHeavy, "太重了，拿不動", cx);
                    return;
                }
            }
            let from_inv = matches!(&d.src, DragSrc::Item(r, _) if r.root == Root::Inv);
            if to.root == Root::Inv && !from_inv && total_weight(&self.inventory, &l.weights) + items::weight(&item, &l.weights) > cap {
                self.refuse(refusal::Refusal::TooHeavy, "太重了，拿不動", cx);
                return;
            }
            // 放進背包（穿到身上的不算）：體積要放得下。
            let loose = matches!(&d.src, DragSrc::Item(r, _) if *r == inv_top);
            if *to == inv_top && !loose && !(over == Some(Win::Actor) && equippable) {
                let worn: Vec<u16> = self.worn.iter().map(|w| w.1).collect();
                if !items::pack_has_room(&self.inventory, &worn, item.shape, l.infos.get(item.shape).class == 3, &l.volumes) {
                    self.refuse(refusal::Refusal::WontFit, format!("背包放不下{name}"), cx);
                    return;
                }
            }
        }
        // 放在容器視窗裡的哪一點；丟到袋子圖示上的由畫面排。
        let spot = over.filter(|w| !onto_bag && matches!(w, Win::Pack | Win::NpcPack | Win::Cont(_))).and_then(|w| self.gump_spot(w, pos, item.shape, item.frame));
        item.pos = spot;
        // 拿別人的東西（Exult `Dragging_info::drop`）：從地上收走或搬超過兩格、從世界裡的容器拿出來。
        let stolen = item.owned
            && match (&d.src, &dest) {
                (DragSrc::World(..), Some(_)) => true,
                (DragSrc::World(..), None) => src_key.zip(ground).is_some_and(|((x, y, ..), spot)| rexult_data::map::dist((x, y), (spot.at.0, spot.at.1)) > 2),
                (DragSrc::Item(from, _), to) => matches!(from.root, Root::World(_)) && to.as_ref().is_none_or(|t| t.root != from.root),
            };
        // 取出來源。
        let mut dest = dest;
        // 放下後要回頭找黑劍。
        let mut bounce = false;
        // 放下或拿起的地面位置。
        let mut touched = Vec::new();
        match &d.src {
            DragSrc::Item(from, n) if left > 0 => {
                let Some(rest) = self.list_of(from).and_then(|v| v.get_mut(*n)) else { return };
                rest.quantity = left;
                rest.frame = stacks::stack_frame(si, rest.shape, rest.frame, left, ammo);
            }
            DragSrc::World(ci, i) if left > 0 => {
                let Ok(l) = &mut self.data else { return };
                let Some(rest) = l.map.objects[*ci].get_mut(*i) else { return };
                rest.quality = left.min(127) as u8;
                rest.frame = stacks::stack_frame(si, rest.shape, rest.frame, left, ammo);
                touched.push((rest.tx, rest.ty, rest.tz));
                self.dirty = true;
            }
            DragSrc::Item(from, n) => {
                // 脫下的 usecode 可能挪動背包或開對話：那就放棄這次拖放，免得按舊索引拿錯東西。
                let held = self.list(from).get(*n).map(|i| i.shape);
                // 黑劍離手的事件要在放下之後才發，它看到自己不在聖者身上會飛回來。
                if self.is_si && d.shape == readied::BLACK_SWORD && self.forget_readied(from, *n) {
                    bounce = true;
                } else {
                    self.unready_before(from, *n, cx);
                }
                if self.session.is_some() || self.talking || self.list(from).get(*n).map(|i| i.shape) != held {
                    return;
                }
                if self.take_item(from, *n).is_none() {
                    return;
                }
                // 拿走之後同一份清單後面的索引會前移。
                if let Some(to) = &mut dest {
                    if to.root == from.root {
                        match items::path_after_remove(&to.path, &from.path, *n) {
                            Some(p) => to.path = p,
                            None => return,
                        }
                    }
                }
            }
            DragSrc::World(ci, i) => {
                let Ok(l) = &mut self.data else { return };
                let gone = l.map.objects[*ci].remove(*i);
                touched.push((gone.tx, gone.ty, gone.tz));
                l.map.books.remove(&(gone.tx, gone.ty, gone.tz, gone.shape));
                l.map.owned.remove(&(gone.tx, gone.ty, gone.tz, gone.shape));
                if let Some(k) = src_key {
                    l.map.contents.remove(&k);
                    self.open.retain(|o| o.r.root != Root::World(k));
                }
                self.dirty = true;
            }
        }
        // 放回聖者身上的不用握回手裡。
        let to_me = dest.as_ref() == Some(&inv_top);
        // 放到目標。
        match dest {
            Some(to) => {
                let who = match (&to.root, to.path.is_empty()) {
                    (Root::Inv, true) => format!("放進背包：{name}"),
                    (Root::Npc(num), true) => {
                        let n = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|x| x.num == *num)).map(|x| x.name.clone()).unwrap_or_default();
                        format!("把{name}交給了{n}")
                    }
                    _ => format!("放進容器：{name}"),
                };
                let is_inv = to == inv_top;
                let stack = self.data.as_ref().is_ok_and(|l| l.infos.get(item.shape).class == 3);
                // 放到隊友的背包上是收著，放到他身上的格子是穿上。
                item.stowed = matches!(to.root, Root::Npc(_)) && over == Some(Win::NpcPack);
                // 蛇島：鑰匙放進帶著鑰匙環的容器，直接併進環（Exult `add_quantity` 的 `Add2keyring`）。
                if self.is_si && item.shape == rexult_data::state::KEY_SHAPE && !(21..=23).contains(&item.frame) && item.quantity > 0 {
                    let ringed = self.list_of(&to).is_some_and(|list| stacks::holds_ring(list));
                    let quality = item.quantity;
                    let merged = ringed && self.talk.update(cx, |t, _| t.add_to_keyring(quality));
                    if merged {
                        self.status = format!("{name}併進了鑰匙環").into();
                        self.dirty = true;
                        cx.notify();
                        return;
                    }
                }
                let Some(list) = self.list_of(&to) else { return };
                // 併進去的那一疊可能不在清單最後面，穿上時要指到它。
                let at = match if stack { stacks::merge_into(list, item, si, ammo) } else { Err(item) } {
                    Ok(at) => at,
                    Err(item) => {
                        list.push(item);
                        list.len() - 1
                    }
                };
                self.status = who.into();
                if let (Root::Npc(num), true, Some(Win::Npc)) = (&to.root, to.path.is_empty(), over) {
                    self.npc_wear(*num, at);
                }
                if over == Some(Win::Actor) && is_inv && equippable && !self.worn.iter().any(|w| w.1 == d.shape) {
                    self.toggle_equip(at, cx);
                }
                if bounce {
                    let mut path = to.path.clone();
                    path.push(at);
                    self.use_item_event(to.root, path, readied::UNREADIED, cx);
                }
            }
            None => {
                let Some(Spot { at: (tx, ty, tz), merge }) = ground else { return };
                if let Ok(l) = &mut self.data {
                    // 放在同一種的一疊上就併進去。
                    let pile = merge.then(|| {
                        l.map.objects[(ty as usize / 16) * 192 + tx as usize / 16]
                            .iter_mut()
                            .find(|o| o.kind == ObjKind::Loose && (o.tx, o.ty, o.tz, o.shape) == (tx, ty, tz, item.shape) && u16::from(o.quality & 0x7f) + item.quantity <= stacks::MAX_STACK)
                    });
                    match pile.flatten() {
                        Some(o) => {
                            let total = u16::from(o.quality & 0x7f).max(1) + item.quantity;
                            o.quality = total.min(127) as u8;
                            o.frame = stacks::stack_frame(si, o.shape, o.frame, total, ammo);
                        }
                        None => place_on_ground(&mut l.map, &l.infos, item, tx, ty, tz),
                    }
                    touched.push((tx, ty, tz));
                    self.dirty = true;
                    self.status = format!("放下了{name}").into();
                }
            }
        }
        self.dropped_sound();
        if stolen {
            self.theft(cx);
        }
        for at in touched {
            self.eggs_under(at, cx);
        }
        if let Some(Spot { at, .. }) = ground.filter(|_| bounce) {
            let call = scripts::Call { function: readied::BLACK_SWORD, at, shape: readied::BLACK_SWORD, frame: d.frame, event: readied::UNREADIED, npc: None };
            self.run_call(call, cx);
        }
        if bounce && !to_me {
            self.take_back_sword(cx);
        }
        cx.notify();
    }

    /// 劇情把聖者定住了（Exult `dont_move` 旗標；黑月之門裡同時代表隱形）。
    /// 開場演完後，只在劇情還在跑（script、走路、排隊的呼叫）時照做：
    /// 萬一解除的那一步沒做到，玩家也不會永遠動不了。
    fn frozen(&self, cx: &Context<Self>) -> bool {
        let done = if self.is_si { SI_DID_FIRST_SCENE } else { BG_DID_FIRST_SCENE };
        let talk = self.talk.read(cx);
        // usecode 讓鏡頭跟著別人時也要定住：走一步鏡頭就回來，收尾就不會跑了。
        let watching = self.camera.is_some_and(|c| c.0.is_some());
        talk.npc_flag(0, DONT_MOVE) && (!talk.global_flag(done) || self.story_running() || watching)
    }

    fn save_game(&mut self, cx: &mut Context<Self>) {
        if self.choosing {
            return;
        }
        // 劇情播到一半的狀態（排著的 script、替身）不在存檔裡。
        // 觀看畫面（水晶球等）的收尾靠場上的臨時角色，存了讀回來會卡住。
        if self.frozen(cx) || self.camera.is_some() || !self.walks.is_empty() {
            self.status = "劇情進行中，不能存檔".into();
            cx.notify();
            return;
        }
        if self.dying.is_some() || self.napping.is_some() {
            self.status = "現在不能存檔".into();
            cx.notify();
            return;
        }
        if self.talking || self.session.is_some() {
            self.status = "對話或物件動作進行中，不能存檔".into();
            cx.notify();
            return;
        }
        let Some(sd) = self.capture_state(cx) else {
            self.status = "存檔失敗：usecode 沒載入".into();
            cx.notify();
            return;
        };
        let r = self.save_path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&self.save_path, sd.to_bytes()));
        self.status = match r {
            Ok(()) => format!("已存檔 → {}", self.save_path.display()).into(),
            Err(e) => format!("存檔失敗：{e}").into(),
        };
        cx.notify();
    }

    /// 目前遊戲狀態（存檔內容）。
    fn capture_state(&mut self, cx: &mut Context<Self>) -> Option<rexult_data::save::SaveData> {
        use rexult_data::save::SaveData;
        if let Ok(l) = &self.data {
            let base = l.base_npcs;
            self.talk.update(cx, |t, _| t.forget_monsters(base));
        }
        let (gflags, npc_flags) = self.talk.update(cx, |t, _| t.export_state())?;
        let Ok(l) = &self.data else { return None };
        let a = l.map.npcs.first()?;
        let mut sd = SaveData {
            clock: self.clock,
            avatar: (a.cur.0, a.cur.1, a.tz),
            facing: a.facing,
            inventory: self.inventory.iter().map(|i| (i.shape, i.frame, i.quantity)).collect(),
            inventory_tree: Some(self.inventory.clone()),
            gflags,
            npc_flags,
            worn: Some(self.worn.clone()),
            keyring: Some(self.talk.read(cx).keyring()),
            polymorphs: Some(l.map.polymorphed.iter().filter(|(&i, _)| i < l.base_npcs).filter_map(|(&i, &original)| l.map.npcs.get(i).map(|n| (n.num as u16, original, n.shape))).collect()),
            saved_pos: self.talk.read(cx).saved_pos(),
            marks: Some(self.talk.read(cx).marks()),
            barges: self.data.as_ref().ok().map(|l| l.map.barges.clone()),
            tasks: Some(self.saved_tasks()),
            weather: Some(self.weather),
            attack_modes: Some(l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num as u16, self.talk.read(cx).attack_mode(n.num))).filter(|m| m.1 != 0).collect()),
            female: self.female,
            name: l.map.npcs.first().map(|a| a.name.clone()),
            npc_items: Some(l.map.npcs.iter().take(l.base_npcs).filter(|n| n.num > 0).map(|n| (n.num as u16, n.items.clone())).collect()),
            monsters: Some(
                l.map
                    .npcs
                    .iter()
                    .skip(l.base_npcs)
                    // 盤問中的衛兵是臨時的（Exult 同樣不存）。
                    .filter(|n| !n.unused && n.action != Some(guards::ARREST))
                    .map(|n| rexult_data::save::SavedMonster {
                        shape: n.shape,
                        frame: n.frame,
                        pos: (n.cur.0, n.cur.1, n.tz),
                        alignment: n.alignment,
                        hp: n.props[3] as i32,
                        items: n.items.clone(),
                        activity: n.schedule_type,
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        sd.npc_props = Some(l.map.npcs.iter().take(l.base_npcs).map(|n| (n.num as u16, n.props)).collect());
        sd.npc_schedules = Some(l.map.rescheduled.keys().filter_map(|&i| l.map.npcs.get(i).map(|n| (n.num as u16, n.schedule.clone()))).collect());
        let talk = self.talk.read(cx);
        sd.world = Some(rexult_data::save::WorldState {
            eggs: Vec::new(),
            stowed: l
                .map
                .npcs
                .iter()
                .take(l.base_npcs)
                .filter(|n| n.num > 0)
                .flat_map(|n| n.items.iter().enumerate().filter(|(_, i)| i.stowed).filter_map(|(k, _)| Some((n.num as u16, u16::try_from(k).ok()?))))
                .collect(),
            day: self.day,
            timers: talk.timers(),
            ids: talk.npc_ids(l.base_npcs),
            owned: Vec::new(),
            egg_data: Vec::new(),
            foes: l
                .map
                .npcs
                .iter()
                .take(l.base_npcs)
                .filter(|n| n.num > 0 && !n.unused)
                // 怪物讀檔後編號會變，只記原版的人（含聖者）。
                .filter_map(|n| Some((n.num as u16, u16::try_from(n.opponent.filter(|&t| t < l.base_npcs)?).ok()?)))
                .collect(),
            light: self.light,
            ambient: self.ambient,
            combat: self.combat,
            music: self.music.current.and_then(|t| u16::try_from(t).ok()).map(|t| (t, self.music.repeat)),
        });
        sd.npc_places = Some(
            l.map
                .npcs
                .iter()
                .take(l.base_npcs)
                .filter(|n| n.num > 0)
                .map(|n| rexult_data::save::SavedPlace { num: n.num as u16, pos: (n.cur.0, n.cur.1, n.tz), kind: n.action.unwrap_or(n.schedule_type), alignment: n.alignment, held: n.held })
                .collect(),
        );
        sd.capture_world(&l.map);
        Some(sd)
    }

    /// 讀取存檔並還原世界。
    fn load_game(&mut self, cx: &mut Context<Self>) {
        use rexult_data::save::SaveData;
        let sd = match std::fs::read(&self.save_path).map_err(|e| e.to_string()).and_then(|b| SaveData::from_bytes(&b).map_err(|e| e.to_string())) {
            Ok(sd) => sd,
            Err(e) => {
                self.status = format!("讀檔失敗：{e}").into();
                cx.notify();
                return;
            }
        };
        self.apply_save(sd, cx);
        self.status = "已讀檔".into();
        cx.notify();
    }

    /// 把存檔內容套到目前的世界。
    fn apply_save(&mut self, sd: rexult_data::save::SaveData, cx: &mut Context<Self>) {
        self.dying = None;
        self.fainted = false;
        self.fade = Default::default();
        self.get_up();
        self.slept.clear();
        self.guards_wanted = false;
        self.theft = Default::default();
        self.moves.clear();
        self.runs.clear();
        self.walks.clear();
        self.effects.clear();
        (self.lightning, self.quake) = (0, 0);
        self.restart = false;
        // 讀得到存檔才丟掉正在播的 script；NPC 解除控制。
        self.scripts.clear();
        self.calls.clear();
        self.item_calls.clear();
        self.specials.clear();
        self.auto = Default::default();
        self.mark_scripted();
        let Ok(l) = &mut self.data else { return };
        sd.apply_world(&mut l.map);
        if self.is_si {
            l.map.fix_silver_seed_lever();
        }
        for &(egg, criteria, distance) in sd.world.iter().flat_map(|w| &w.eggs) {
            if let Some(g) = l.map.eggs.get_mut(egg as usize) {
                g.set(criteria, distance, &l.infos);
            }
        }
        l.map.npcs.truncate(l.base_npcs);
        self.pending_attacks.clear();
        l.map.cargo = None;
        match &sd.barges {
            Some(barges) => l.map.barges = barges.clone(),
            // 舊存檔沒記船：至少不要停在行進中。
            None => l.map.barges.iter_mut().for_each(|b| b.moving = false),
        }
        (self.light, self.ambient, self.time_stop, self.camera) = (0, false, 0, None);
        self.cache_center = None;
        self.wizard_eye = 0;
        self.opened_doors.clear();
        self.telekinesis = None;
        l.map.npcs.iter_mut().for_each(|n| n.opponent = None);
        l.map.restore_shapes();
        for &(num, original, now) in sd.polymorphs.iter().flatten() {
            let i = num as usize;
            if let Some(n) = l.map.npcs.get_mut(i) {
                n.shape = original;
                l.map.polymorph(i, now);
            }
        }
        l.map.restore_schedules();
        for (num, list) in sd.npc_schedules.iter().flatten() {
            l.map.reschedule(*num as usize, list.clone());
        }
        let mut roamers = Vec::new();
        for m in sd.monsters.iter().flatten() {
            let info = l.monsters.get(&m.shape).copied().unwrap_or_default();
            let name = l.names.get(m.shape as usize).map(|n| display_name(n, 1)).unwrap_or_default();
            let n = l.map.spawn_monster(name, m.shape, m.frame, m.pos, m.alignment, &info);
            l.map.npcs[n].props[3] = m.hp as i64;
            l.map.npcs[n].items = m.items.clone();
            roamers.push((n, m.activity));
        }
        self.clock = sd.clock % 1440;
        self.slot = (self.clock / 180) as u8;
        self.hour = (self.clock / 60) as u8;
        l.map.place_npcs(Some(self.slot));
        // 要放在 `place_npcs` 之後：它會清掉沒有日程表的 NPC 的行程。
        for (n, activity) in roamers {
            if rexult_data::state::moves_about(activity) {
                let r = &l.renderer;
                if let Some(n) = l.map.npcs.get_mut(n) {
                    n.set_activity(activity, &|s, f| r.has_frame(s, f));
                }
            }
        }
        if let Some(a) = l.map.npcs.first_mut() {
            a.cur = (sd.avatar.0, sd.avatar.1);
            a.tz = sd.avatar.2;
            a.facing = sd.facing;
            let r = &l.renderer;
            a.stand(&|s, f| r.has_frame(s, f));
        }
        for p in sd.npc_places.iter().flatten() {
            let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == p.num as usize) else { continue };
            n.alignment = p.alignment;
            if p.held {
                n.cur = (p.pos.0, p.pos.1);
                n.tz = p.pos.2;
                n.schedule_type = p.kind;
                n.action = Some(p.kind);
                n.hold();
            }
        }
        // 打到一半的人留在原地接著打，不回日程上的位置。
        for &(num, foe) in sd.world.iter().flat_map(|w| &w.foes) {
            let place = sd.npc_places.iter().flatten().find(|p| p.num == num);
            if let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == usize::from(num)) {
                n.opponent = Some(foe.into());
                if let Some(p) = place {
                    (n.cur, n.tz) = ((p.pos.0, p.pos.1), p.pos.2);
                    n.path.clear();
                    n.path_goal = None;
                }
            }
        }
        let r = &l.renderer;
        l.map.apply_poses(&|s, f| r.has_frame(s, f));
        l.map.sync_npc_objects();
        l.col = Arc::new(Collision::build(&l.map, &l.infos));
        l.map.settle_heights(&l.col);
        self.closed_doors = l.map.closed_door_tiles(&l.infos);
        self.inventory = sd.inventory_tree.clone().unwrap_or_else(|| sd.inventory.iter().map(|&(s, f, q)| Item::new(s, f, q)).collect());
        self.was_worn.clear();
        self.worn_seen = None;
        match &sd.worn {
            Some(w) => {
                self.worn = w.clone();
            }
            None => self.auto_equip(),
        }
        self.weather = sd.weather.unwrap_or((0, 0));
        let modes = sd.attack_modes.clone().unwrap_or_default();
        let count = match &self.data {
            Ok(l) => l.base_npcs,
            Err(_) => 0,
        };
        for num in 0..count {
            let mode = modes.iter().find(|m| usize::from(m.0) == num).map_or(0, |m| m.1);
            self.set_mode(num, mode, cx);
        }
        // 舊存檔沒有這些：燈是暗的、第 0 天、戰鬥和音樂照舊。
        let world = sd.world.clone().unwrap_or_default();
        self.day = world.day;
        if sd.world.is_some() {
            (self.light, self.ambient, self.combat) = (world.light, world.ambient, world.combat);
            match world.music {
                Some((track, repeat)) => self.music.play(i64::from(track), repeat),
                None => self.music.play(255, false),
            }
        }
        // 要在 `push_props` 之前寫回，usecode 虛擬機才拿得到。
        if let (Some(props), Ok(l)) = (&sd.npc_props, &mut self.data) {
            for &(num, p) in props {
                if let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == num as usize) {
                    n.props = p;
                }
            }
        }
        if let (Some(ni), Ok(l)) = (&sd.npc_items, &mut self.data) {
            for (num, items) in ni {
                if let Some(n) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == *num as usize) {
                    n.items = items.clone();
                }
            }
        }
        if let (Some(world), Ok(l)) = (&sd.world, &mut self.data) {
            for &(num, at) in &world.stowed {
                if let Some(it) = l.map.npcs.iter_mut().take(l.base_npcs).find(|n| n.num == usize::from(num)).and_then(|n| n.items.get_mut(usize::from(at))) {
                    it.stowed = true;
                }
            }
        }
        self.path.clear();
        self.session = None;
        self.swept_at = None;
        self.traps.clear();
        self.missiles.clear();
        self.flights.clear();
        self.vortices.clear();
        self.chat_with = None;
        self.scorched.clear();
        self.blasts.clear();
        self.bash = None;
        self.broken.clear();
        self.ailments.clear();
        self.slime_hp.clear();
        self.seared.clear();
        self.forget_gore();
        self.hurt = Default::default();
        self.sounds.clear();
        self.errands = Default::default();
        self.trod.clear();
        self.strode.clear();
        self.ending = None;
        self.close_all();
        self.win_off.clear();
        let base = match &self.data {
            Ok(l) => l.base_npcs,
            Err(_) => return,
        };
        let entombed = self.data.as_ref().map(|l| l.map.entombed_owners()).unwrap_or_default();
        self.talk.update(cx, |t, _| {
            t.forget_monsters(base);
            t.import_state(&sd.gflags, &sd.npc_flags);
            // 屍體還躺在石棺裡的人，舊存檔裡沒標死亡：補上。
            entombed.iter().for_each(|&n| t.set_npc_flag(n, 4));
            t.set_keyring(sd.keyring.as_deref().unwrap_or_default());
            t.set_saved_pos(sd.saved_pos);
            // 舊存檔沒有記號：沿用原版資料裡的。
            if let Some(marks) = &sd.marks {
                t.set_marks(marks);
            }
            t.restore_story(&world.timers, &world.ids);
            // 定身中不能存檔，帶著這個旗標的只有舊版存的檔（當時沒照做）：清掉才走得動。
            t.clear_npc_flag(0, DONT_MOVE);
        });
        if let Ok(l) = &mut self.data {
            for (i, n) in l.map.npcs.iter_mut().enumerate().take(base).skip(1) {
                let Some(&flags) = sd.npc_flags.get(i) else { continue };
                // 和目前不同的，就是遊戲中死掉（或存檔後才死掉）的人。
                if (flags & (1 << 4) != 0) != (n.flags & (1 << 4) != 0) {
                    n.unused = flags & (1 << 4) != 0;
                    n.flags ^= 1 << 4;
                }
            }
            l.map.sync_npc_objects();
        }
        self.deaths.clear();
        self.revivals.clear();
        self.specials.clear();
        self.pending_attacks.clear();
        self.walks.clear();
        self.moves.clear();
        self.runs.clear();
        self.conjured.clear();
        self.slept.clear();
        self.time_stop = 0;
        self.wizard_eye = 0;
        self.lightning = 0;
        self.quake = 0;
        self.camera = None;
        self.telekinesis = None;
        self.dying = None;
        self.battle = 0;
        self.auto = Default::default();
        self.pushed = None;
        self.restore_tasks(sd.tasks.as_ref());
        self.drag = None;
        self.labels.clear();
        if std::mem::take(&mut self.choosing) {
            self.play_area_music();
        }
        if sd.books.is_none() {
            if let (Some(c), Some(it)) = (self.default_book, self.avatar_book_mut()) {
                it.circles.get_or_insert(c);
            }
        }
        self.tell_day(cx);
        self.set_gender(sd.female, cx);
        if let Some(name) = &sd.name {
            self.set_name(name, cx);
        }
        self.push_props(cx);
        self.sync_party(cx);
        self.dirty = true;
        cx.notify();
    }

    /// 由編輯器提供譯文裡的物品名稱。
    pub fn set_item_names(&mut self, names: std::collections::HashMap<usize, String>, cx: &mut Context<Self>) {
        self.name_override = names;
        cx.notify();
    }

    /// 滑鼠相對主角腳下熱點的位移（遊戲像素，y 向下）。熱點只由畫面大小決定，不受重畫落後影響。
    fn mouse_offset(&self, pos: Point<Pixels>) -> (f32, f32) {
        let b = self.view_bounds();
        let tz = self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or(0, |a| a.tz as i32);
        let cell = 8 * self.scale;
        let (w, h) = ((self.view_w / cell as f32) as i32, (self.view_h / cell as f32) as i32);
        let lift = screen_lift(tz);
        let ax = ((w / 2 + 1) * 8 - 1 - lift) as f32;
        let ay = ((h / 2 + 1) * 8 - 1 - lift) as f32;
        (f32::from(pos.x - b.origin.x) / self.scale as f32 - ax, f32::from(pos.y - b.origin.y) / self.scale as f32 - ay)
    }

    fn speed_for(&self, pos: Point<Pixels>) -> u64 {
        let (dx, dy) = self.mouse_offset(pos);
        let view = (self.view_w / self.scale as f32, self.view_h / self.scale as f32);
        mouse::step_interval(dx, dy, view, self.combat)
    }

    /// 右鍵按下：立刻走第一步（Exult 在按下當下就 `start_actor`）。
    fn right_down(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.talking || self.confirm_quit || self.choosing || self.led() {
            return;
        }
        self.right.down(pos);
        self.next_step = Instant::now();
        self.avatar_tick(cx);
    }

    /// 右鍵放開：單擊停下，雙擊尋路走過去。
    fn right_up(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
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
    fn walk_to_near(&mut self, tx: i32, ty: i32, r: i32) {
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

    fn walk_to_pixel(&mut self, wx: i32, wy: i32) {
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
    fn walk_towards(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (dx, dy) = self.mouse_offset(pos);
        self.walk_dir(direction(dx, -dy), cx);
    }

    /// 方向鍵走一步：和滑鼠一樣，撞到轉角時往旁邊的方向繞（Exult `start_actor`）。
    fn walk_key(&mut self, (dx, dy): (i32, i32), cx: &mut Context<Self>) {
        self.walk_dir(direction(dx as f32, -dy as f32), cx);
    }

    /// 朝 `dir` 走一步。
    fn walk_dir(&mut self, dir: usize, cx: &mut Context<Self>) {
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

    fn cursor_moved(&mut self, pos: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.cursor_pos != pos {
            self.cursor_pos = pos;
            cx.notify();
        }
    }

    /// 遊戲畫面上用原版游標：走路方向與速度的箭頭，gump／對話框上是手型。
    /// 滑鼠在畫面外、視窗不在前景時還原系統游標。
    fn cursor_overlay(&mut self, active: bool, cx: &Context<Self>) -> Option<gpui::AnyElement> {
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
    fn avatar_tick(&mut self, cx: &mut Context<Self>) {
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
        if self.wizard_eye > 0 {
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
            self.next_step = now + Duration::from_millis(if self.combat { KEY_COMBAT_STEP_MS } else { KEY_STEP_MS });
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
                    for i in self.strode.drain(..) {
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

    /// `approached`：是對方走過來開口（[`Self::hail`]），否則是玩家找他。
    fn talk_with(&mut self, num: usize, approached: bool, cx: &mut Context<Self>) {
        // 劇情生出來的角色沒有 NPC 編號，對話函式就是外形的 usecode（Exult 的 `Actor::get_usecode`）。
        let created = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(num).filter(|n| num >= l.base_npcs && !n.unused).map(|n| (n.shape, n.cur, n.tz)));
        if let Some((shape, cur, tz)) = created {
            if self.talk.read(cx).has_function(u32::from(shape)) && !self.talking && self.session.is_none() {
                // 雙擊先喊一聲並排成「交談」行程，接著他開口（事件 9）才進入對話。
                self.run_function(shape, (cur.0, cur.1, tz), shape, 0, if approached { 9 } else { 1 }, Caller::Npc(num), cx);
                if !approached {
                    self.chat_with = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().position(|n| n.num == num));
                }
                return;
            }
        }
        if self.data.as_ref().is_ok_and(|l| num >= l.base_npcs) {
            self.status = "牠不會說話".into();
            cx.notify();
            return;
        }
        // 玩家先開口也算，免得對方接著又自己找上來講一次。
        if let Ok(l) = &mut self.data {
            if let Some(idx) = l.map.npcs.iter().position(|n| n.num == num) {
                l.map.mark_talked(idx);
            }
        }
        let name = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().find(|n| n.num == num).map(|n| n.name.clone())).unwrap_or_default();
        let hour = (self.clock / 60) as i64;
        // 對話的 usecode 也看得到周圍物件（治療師要找地上的屍體）。
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let far = self.talk.read(cx).teleport_targets(0x400 + num as u32);
        let (map, base) = snapshot(&l.map, (a.cur.0 as i32, a.cur.1 as i32), &far);
        let npc_pos: Vec<(usize, (i64, i64, i64))> = l.map.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| (n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64))).collect();
        self.session = Some(ObjSession { inv: None, inv_item: None, map, base: base.clone(), chained: self.from_script });
        let conts = self.push_items(cx);
        self.push_props(cx);
        if let Some(reach) = self.reach_check() {
            self.talk.update(cx, |t, _| t.set_reach(reach));
        }
        self.talk.update(cx, |t, _| {
            t.set_surroundings(base, npc_pos, conts);
            t.start_in_game(num, hour, approached);
        });
        if self.talk.read(cx).active() {
            self.talking = true;
            self.status = format!("與 {name} 對話").into();
        } else {
            // 只喊一聲或排了行程：不開對話框，直接套用效果。隊友照著隊伍走、不照行程，
            // 不會自己走過來，有空就讓他開口。
            if !approached && self.talk.read(cx).wants_chat(num) {
                self.chat_with = self.data.as_ref().ok().and_then(|l| l.map.npcs.iter().position(|n| n.num == num && n.follow));
            }
            self.finish_object(cx);
        }
        cx.notify();
    }

    /// 與主角附近最近的 NPC 對話。
    fn talk_nearby(&mut self, cx: &mut Context<Self>) {
        if self.avatar_down() || self.frozen(cx) {
            return;
        }
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let (ax, ay) = (a.cur.0 as i32, a.cur.1 as i32);
        let best = l
            .map
            .npcs
            .iter()
            .filter(|n| n.num != 0 && !n.unused && n.shape != 0)
            .filter_map(|n| {
                let (x, y, _) = n.display_pos();
                let d = rexult_data::map::delta(ax, x.into()).abs().max(rexult_data::map::delta(ay, y.into()).abs());
                (d <= TALK_RANGE).then_some((d, n.num, ()))
            })
            .min();
        match best {
            Some((_, num, _)) => {
                self.path.clear();
                self.talk_with(num, false, cx);
                return;
            }
            None => self.status = "附近沒有人可以交談".into(),
        }
        cx.notify();
    }

    /// 視線移動 `(dx, dy)` 格。
    fn move_eye(&mut self, dx: i32, dy: i32, cx: &mut Context<Self>) {
        let Some(avatar) = self.avatar() else { return };
        let at = self.camera.map_or(avatar, |c| c.1);
        let clamp = rexult_data::map::wrap;
        self.camera = Some((None, (clamp(at.0 as i32 + dx), clamp(at.1 as i32 + dy)), avatar));
        self.dirty = true;
        cx.notify();
    }

    fn end_wizard_eye(&mut self, cx: &mut Context<Self>) {
        (self.wizard_eye, self.camera) = (0, None);
        self.dirty = true;
        cx.notify();
    }

    fn animate(&mut self, phase: u32, cx: &mut Context<Self>) {
        // 對話頭像的輪轉色（和世界的水、火同一個節奏）。
        self.talk.update(cx, |t, cx| t.cycle_face(phase / 2, cx));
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

    fn render_view(&mut self) {
        let Some(avatar) = self.avatar() else { return };
        if self.camera.is_some_and(|c| c.2 != avatar) {
            self.camera = None;
        }
        let outlined = self.outlined_tiles();
        let Ok(l) = &self.data else { return };
        // 鏡頭被移開時看那邊。跟著某人時，屋頂與地城依那個人判斷（Exult 用 camera actor）。
        let watched = self.camera.and_then(|(npc, ..)| npc).and_then(|n| l.map.npcs.get(n));
        let (ax, ay) = watched.map_or_else(|| self.camera.map_or(avatar, |c| c.1), |n| n.cur);
        let above = watched.map_or(avatar, |n| n.cur);
        let az = watched.or_else(|| l.map.npcs.first()).map_or(0, |a| a.tz as i32);
        let (w, h) = ((self.view_w / (8 * self.scale) as f32) as i32, (self.view_h / (8 * self.scale) as f32) as i32);
        if w <= 0 || h <= 0 {
            return;
        }
        // 跟著人時，樓層每高兩層畫面往左上捲一格，人才留在中央；鏡頭指著固定位置時不調。
        let raised = if watched.is_some() || self.camera.is_none() { az } else { 0 };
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
        if self.camera.is_none() && dcx.abs() <= 3 && dcy.abs() <= 3 {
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
        if flashing {
            self.hurt.drawn();
        }
        l.renderer.instead.replace(red);
        let mut c = l.renderer.render_with(&l.map, view, &self.overlays());
        l.renderer.slide.set(None);
        l.renderer.instead.replace(None);
        l.renderer.outlined.borrow_mut().clear();
        if let Some((sx, sy)) = slide {
            // 視窗起點在 (8 * pad - sx, 8 * pad - sy)：場景往右移 sx 像素。
            let (cw, ch) = ((w * 8) as usize, (h * 8) as usize);
            let (x0, y0) = ((8 * pad - sx) as usize, (8 * pad - sy) as usize);
            let stride = c.width as usize * 4;
            let mut out = Vec::with_capacity(cw * ch * 4);
            for row in 0..ch {
                let at = (y0 + row) * stride + x0 * 4;
                out.extend_from_slice(&c.rgba[at..at + cw * 4]);
            }
            c = rexult_data::font::Canvas { width: cw as u32, height: ch as u32, rgba: out };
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
        if night > 0.0 && !flashing {
            let (kr, kg, kb) = (1.0 - 0.5 * night, 1.0 - 0.45 * night, 1.0 - 0.2 * night);
            for px in c.rgba.as_chunks_mut::<4>().0 {
                px[0] = (px[0] as f32 * kr) as u8;
                px[1] = (px[1] as f32 * kg) as u8;
                px[2] = (px[2] as f32 * kb) as u8;
            }
        }
        // 魔法風暴：偏紫的閃爍（室內也看得到）。
        if self.weather.0 == 3 && !flashing {
            for px in c.rgba.as_chunks_mut::<4>().0 {
                px[0] = px[0].saturating_add(25);
                px[2] = px[2].saturating_add(40);
            }
        }
        // 陰天／多雲：整體變暗；霧：往灰白混合。Exult 只在清晨和白天換這兩種調色盤，室內外都一樣。
        if !flashing && !dungeon && (5 * 60..20 * 60).contains(&self.clock) && matches!(self.weather.0, 4..=6) {
            let (k, fog) = match self.weather.0 {
                4 => (0.9, 0.35),
                5 => (0.9, 0.0),
                _ => (0.75, 0.0),
            };
            for px in c.rgba.as_chunks_mut::<4>().0 {
                for ch in &mut px[..3] {
                    *ch = ((*ch as f32 * k) * (1.0 - fog) + 190.0 * fog) as u8;
                }
            }
        }
        // 天氣：雨（斜線）或雪（白點）；室內只看得到魔法閃光。
        if self.weather.0 != 0 && (!indoors || self.weather.0 == 3) {
            let seed = (self.clock as u64).wrapping_mul(2654435761);
            let (w, h) = (c.width as u64, c.height as u64);
            for k in 0..(w * h / 90) {
                let r = seed.wrapping_add(k.wrapping_mul(0x9E3779B97F4A7C15)).wrapping_mul(0xBF58476D1CE4E5B9);
                let (x, y) = ((r >> 8) % w, (r >> 32) % h);
                let pts: &[(i64, i64)] = if self.weather.0 == 2 { &[(0, 0), (1, 1), (2, 2)] } else { &[(0, 0)] };
                for &(dx, dy) in pts {
                    let (qx, qy) = (x as i64 + dx, y as i64 + dy);
                    if qx < w as i64 && qy < h as i64 {
                        let i = ((qy as u64 * w + qx as u64) * 4) as usize;
                        let v = if self.weather.0 == 2 { [150, 170, 220] } else { [240, 240, 250] };
                        c.rgba[i..i + 3].copy_from_slice(&v);
                    }
                }
            }
        }
        effects::flash_and_shake(&mut c, self.lightning, self.quake, &mut self.rng);
        self.stale = std::mem::replace(&mut self.image, make_image(&c.rgba, c.width, c.height, self.scale));
        self.dirty = false;
    }
}

/// 夜色濃淡（0 白天、1 深夜）：5–7 時、18–20 時漸變；地城裡一律是深夜。
fn night_level(minute: i32, dungeon: bool) -> f32 {
    if dungeon || !(5 * 60..=20 * 60).contains(&minute) {
        1.0
    } else if minute < 7 * 60 {
        (7 * 60 - minute) as f32 / 120.0
    } else {
        ((minute - 18 * 60) as f32 / 120.0).max(0.0)
    }
}

#[cfg(test)]
mod night_tests {
    use super::night_level;

    #[test]
    fn night_follows_the_clock_except_in_dungeons() {
        for (minute, level) in [(0, 1.0), (5 * 60, 1.0), (6 * 60, 0.5), (7 * 60, 0.0), (12 * 60, 0.0), (19 * 60, 0.5), (21 * 60, 1.0)] {
            assert_eq!(night_level(minute, false), level, "{minute}");
            assert_eq!(night_level(minute, true), 1.0);
        }
    }
}

/// 方向鍵 → 移動方向。
fn arrow(key: &str) -> Option<(i32, i32)> {
    match key {
        "left" => Some((-1, 0)),
        "right" => Some((1, 0)),
        "up" => Some((0, -1)),
        "down" => Some((0, 1)),
        _ => None,
    }
}

impl Render for GameView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !window.is_window_active() {
            self.right.clear();
            self.key_walk = None;
        }
        if let Some((out, cycles)) = self.talk.update(cx, |t, _| t.take_fade()) {
            self.fade.set(out, cycles);
        }
        if self.fade.animating() {
            window.request_animation_frame();
        }
        self.play_speech(cx);
        let dark = self.fade.level();
        let cursor = self.cursor_overlay(window.is_window_active(), cx);
        if let Err(e) = &self.data {
            return div().p_4().child(format!("載入遊戲資料失敗：{e}")).into_any_element();
        }
        {
            // 依視窗大小決定畫面倍率與大小（全螢幕時放大）。
            let vp = window.viewport_size();
            let (aw, ah) = ((f32::from(vp.width) - 26.0).max(480.0), (f32::from(vp.height) - 96.0).max(320.0));
            let (scale, vw, vh) = viewport(aw, ah);
            if scale != self.scale || vw != self.view_w || vh != self.view_h {
                self.scale = scale;
                self.view_w = vw;
                self.view_h = vh;
                self.gump_art.set_scale(scale);
                self.dirty = true;
            }
        }
        if self.dirty || self.image.is_none() {
            self.render_view();
        }
        if let Some(old) = self.stale.take() {
            cx.drop_image(old, Some(window));
        }
        let naming = self.choosing && self.ending.is_none() && matches!(self.front.screen, front::Screen::NewGame);
        if naming && !self.name_focused {
            self.name_focused = true;
            self.name_input.update(cx, |s, cx| s.focus(window, cx));
        }
        // NPC 清單的搜尋框：打開時清空並取得焦點。
        let searching = self.cheats.npcs;
        if searching && !std::mem::replace(&mut self.search_focused, true) {
            self.cheat_search.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        }
        self.search_focused &= searching;
        if !self.talking && !naming && !searching && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let talking = self.talking;
        // 對話時收起視窗；等目標時留著，才點得到人像（Exult 也是）。
        let gumps_ui = if talking && !self.talk.read(cx).targeting() { Vec::new() } else { self.build_gumps(cx) };
        let clock = format!("{:02}:{:02}", self.clock / 60, self.clock % 60);

        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    // 開場畫面沒有工具列（留著位置，進遊戲時畫面大小不變）。
                    .when(self.choosing, |d| d.invisible())
                    .child(div().font_weight(FontWeight::BOLD).child(format!("遊戲時間 {clock}")))
                    .child(div().text_sm().text_color(muted).child(self.status.clone()))
                    .child(div().flex_1())
                    .child(Button::new("save").label("存檔（F5）").on_click(cx.listener(|t, _, _, cx| t.save_game(cx))))
                    .child(Button::new("load").label("讀檔（F9）").on_click(cx.listener(|t, _, _, cx| t.load_game(cx))))
                    .child(Button::new("music-prev").label("◀").on_click(cx.listener(|t, _, _, cx| {
                        t.music.step(-1);
                        cx.notify();
                    })))
                    .child(div().text_sm().child(match (self.music.current, self.music.status.is_empty()) {
                        (Some(c), _) => format!("曲 {c}"),
                        (None, true) => "無曲".to_string(),
                        (None, false) => self.music.status.clone(),
                    }))
                    .child(Button::new("music-next").label("▶").on_click(cx.listener(|t, _, _, cx| {
                        t.music.step(1);
                        cx.notify();
                    })))
                    .child(Button::new("music").label(if self.music.muted { "音樂：關（M）" } else { "音樂：開（M）" }).on_click(cx.listener(|t, _, _, cx| {
                        let m = !t.music.muted;
                        t.music.set_muted(m);
                        cx.notify();
                    })))
                    .child(Button::new("combat").label(if self.combat { "戰鬥：開（C）" } else { "戰鬥：關（C）" }).on_click(cx.listener(|t, _, _, cx| {
                        t.combat = !t.combat;
                        t.combat_paused = false;
                        if t.combat {
                            t.chat_with = None;
                            t.stop_barges();
                        }
                        cx.notify();
                    })))
                    .child(div().text_sm().child(self.hp_text()))
                    .child(Button::new("saves").label("存檔（O）").on_click(cx.listener(|t, _, _, cx| t.toggle_saves(cx))))
                    .child(Button::new("help").label("說明（H）").on_click(cx.listener(|t, _, _, cx| {
                        t.show_help = !t.show_help;
                        cx.notify();
                    })))
                    .child(Button::new("stats").label("狀態（P）").on_click(cx.listener(|t, _, _, cx| {
                        t.show_stats = !t.show_stats;
                        cx.notify();
                    })))
                    .child(Button::new("spells").label("法術（S）").on_click(cx.listener(|t, _, _, cx| {
                        t.toggle_spells(cx);
                    })))
                    .child(Button::new("inv").label(format!("背包（I）{}", self.pack_count())).on_click(cx.listener(|t, _, _, cx| {
                        t.show_inventory = !t.show_inventory;
                        cx.notify();
                    })))
                    .child(Button::new("talk").label("對話（空白鍵）").on_click(cx.listener(|t, _, _, cx| t.talk_nearby(cx)))),
            )
            .child(
                div()
                    .on_children_prepainted({
                        let e = cx.entity();
                        move |bs, _, cx| {
                            if let Some(b) = bs.iter().find(|b| f32::from(b.size.width) > 100.0) {
                                let b = *b;
                                e.update(cx, |t, _| t.img_bounds = b);
                            }
                        }
                    })
                    .id("game-surface")
                    .key_context("Game")
                    .on_action(cx.listener(|t, _: &Quit, _, cx| {
                        t.confirm_quit = true;
                        cx.notify();
                    }))
                    .track_focus(&self.focus)
                    .relative()
                    .mx_auto()
                    .w(px(self.view_w))
                    .h(px(self.view_h))
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .bg(rgb(0x000000))
                    .when_some(self.image.clone(), |d, im| d.child(img(im).w(px(self.view_w)).h(px(self.view_h))))
                    .when(dark > 0.0, |d| d.child(div().absolute().top_0().left_0().w(px(self.view_w)).h(px(self.view_h)).bg(gpui::black().opacity(dark))))
                    .child({
                        let e = cx.entity();
                        {
                            let e2 = e.clone();
                            canvas(
                                move |b, _, cx| e.update(cx, |t, _| t.pre_bounds = b),
                                move |b, _, window, cx| {
                                    e2.update(cx, |t, _| t.surface_bounds = b);
                                    let (em, eu, rm, ru) = (e2.clone(), e2.clone(), e2.clone(), e2.clone());
                                    let (cm, cl) = (e2.clone(), e2.clone());
                                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            cm.update(cx, |t, cx| t.cursor_moved(Some(ev.position), cx));
                                        }
                                    });
                                    window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            cl.update(cx, |t, cx| t.cursor_moved(None, cx));
                                        }
                                    });
                                    window.on_mouse_event(move |ev: &MouseMoveEvent, _, _, cx| em.update(cx, |t, cx| t.drag_move(ev.position, cx)));
                                    // 右鍵走路看整個視窗的事件：移到 gump 上照走，放開一定收得到。
                                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            rm.update(cx, |t, _| {
                                                t.right.moved(ev.position, ev.pressed_button.is_none());
                                                match (ev.pressed_button, &mut t.left_walk) {
                                                    (Some(MouseButton::Left), Some(w)) => w.0 = ev.position,
                                                    (_, w) => *w = None,
                                                }
                                            });
                                        }
                                    });
                                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Right {
                                            ru.update(cx, |t, cx| t.right_up(ev.position, cx));
                                        }
                                    });
                                    window.on_mouse_event(move |ev: &MouseUpEvent, _, _, cx| {
                                        if ev.button == MouseButton::Left {
                                            eu.update(cx, |t, cx| {
                                                t.drag_end(ev.position, cx);
                                                // 按住走路時放開就停；只是點一下的照原路走到點上。
                                                if t.left_walk.take().is_some_and(|(_, at)| at.elapsed() >= LEFT_HOLD) {
                                                    t.path.clear();
                                                }
                                            });
                                        }
                                    });
                                },
                            )
                            .absolute()
                            .size_full()
                        }
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|t, ev: &MouseDownEvent, _, cx| {
                            t.shift_down = ev.modifiers.shift;
                            t.on_click(ev.position, ev.click_count, cx);
                            // 點在地面上（沒拿起東西、也不是對話）才算按住走路。
                            t.left_walk = (t.drag.is_none() && !t.talking && !t.path.is_empty()).then_some((ev.position, Instant::now()));
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, cx.listener(|t, ev: &MouseDownEvent, _, cx| t.right_down(ev.position, cx)))
                    .on_key_up(cx.listener(|t, ev: &KeyUpEvent, _, _| {
                        if arrow(ev.keystroke.key.as_str()).is_some_and(|d| t.key_walk == Some(d)) {
                            t.key_walk = None;
                        }
                    }))
                    .on_key_down(cx.listener(|t, ev: &KeyDownEvent, window, cx| {
                        let k = ev.keystroke.key.as_str();
                        if t.confirm_quit {
                            match k {
                                "y" | "enter" => {
                                    t.quitting = true;
                                    cx.quit();
                                }
                                "n" | "escape" => {
                                    t.confirm_quit = false;
                                    cx.notify();
                                }
                                _ => {}
                            }
                            return;
                        }
                        if k == "q" && ev.keystroke.modifiers.platform {
                            t.confirm_quit = true;
                            cx.notify();
                            return;
                        }
                        if t.split.is_some() {
                            match k {
                                "escape" => t.finish_split(false, cx),
                                "enter" => t.finish_split(true, cx),
                                _ => {}
                            }
                            return;
                        }
                        if t.ending.is_some() {
                            if matches!(k, "escape" | "space" | "enter") {
                                t.skip_ending(cx);
                            }
                            return;
                        }
                        // 開場畫面的按鍵不往下傳（不然取名打 f 會切全螢幕）。
                        if t.choosing {
                            if t.saves_open() {
                                if matches!(k, "escape" | "f9") {
                                    t.close_saves();
                                    cx.notify();
                                }
                                if k == "f9" {
                                    t.load_game(cx);
                                }
                            } else {
                                t.front_key(k, cx);
                            }
                            return;
                        }
                        // 要在全螢幕鍵之前：NPC 搜尋框裡打 f 不能切全螢幕。
                        if t.cheats.showing() {
                            t.cheat_key(k, cx);
                            return;
                        }
                        if k == "f" && !ev.keystroke.modifiers.platform {
                            window.toggle_fullscreen();
                            return;
                        }
                        if t.talking {
                            if !t.talk.read(cx).targeting() && t.talk.update(cx, |v, cx| v.key(k, cx)) {
                                return;
                            }
                            if k == "escape" {
                                if t.talk.read(cx).targeting() {
                                    t.talk.update(cx, |v, _| v.provide_target(None, None));
                                }
                                t.talking = false;
                                t.finish_object(cx);
                                cx.notify();
                            }
                            return;
                        }
                        if t.wizard_eye > 0 {
                            match k {
                                "left" => t.move_eye(-4, 0, cx),
                                "right" => t.move_eye(4, 0, cx),
                                "up" => t.move_eye(0, -4, cx),
                                "down" => t.move_eye(0, 4, cx),
                                "escape" => t.end_wizard_eye(cx),
                                _ => {}
                            }
                            return;
                        }
                        match k {
                            "left" | "right" | "up" | "down" => {
                                // 系統的按鍵重複不用：步速固定，由 `avatar_tick` 接手。
                                if let Some(d) = arrow(k).filter(|_| !ev.is_held) {
                                    t.path.clear();
                                    t.walk_key(d, cx);
                                    t.key_walk = Some(d);
                                    t.next_step = Instant::now() + Duration::from_millis(KEY_HOLD_MS);
                                }
                            }
                            "space" if t.combat => {
                                t.combat_paused = !t.combat_paused;
                                t.status = if t.combat_paused { "戰鬥暫停（空白鍵繼續）" } else { "戰鬥繼續" }.into();
                                cx.notify();
                            }
                            "space" | "enter" => t.talk_nearby(cx),
                            "escape" => {
                                t.close_all();
                                cx.notify();
                            }
                            "s" if ev.keystroke.modifiers.control => t.save_game(cx),
                            "r" if ev.keystroke.modifiers.control => t.load_game(cx),
                            "w" => t.use_carried(keys::watch(t.is_si), cx),
                            "x" => t.use_carried(keys::SEXTANT, cx),
                            "b" => t.toggle_spells(cx),
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" => t.show_member(k.parse::<usize>().map_or(0, |n| n - 1), cx),
                            "o" => t.toggle_saves(cx),
                            "f2" => t.toggle_cheats(cx),
                            "h" if ev.keystroke.modifiers.control => t.toggle_cheats(cx),
                            "f5" => t.save_game(cx),
                            "f9" => t.load_game(cx),
                            "v" => t.cycle_scaling(cx),
                            "h" => {
                                t.show_help = !t.show_help;
                                cx.notify();
                            }
                            "p" | "z" => {
                                t.show_stats = !t.show_stats;
                                cx.notify();
                            }
                            "m" => {
                                let m = !t.music.muted;
                                t.music.set_muted(m);
                                cx.notify();
                            }
                            "s" => {
                                t.toggle_spells(cx);
                            }
                            "c" => {
                                t.combat = !t.combat;
                                t.combat_paused = false;
                                if t.combat {
                                    t.chat_with = None;
                                    t.stop_barges();
                                }
                                cx.notify();
                            }
                            "i" => {
                                t.show_inventory = !t.show_inventory;
                                cx.notify();
                            }
                            _ => {}
                        }
                    }))
                    .when(self.show_help && !talking, |d| {
                        let lines = [
                            "操作說明（按 H 關閉）",
                            "左鍵：點空地走過去；點人物看名字，雙擊對話",
                            "左鍵雙擊物品：撿起、開箱、使用（門、開關…）",
                            "右鍵：按住朝滑鼠方向走（越遠越快）；雙擊走到該處",
                            "方向鍵：移動　空白鍵：與附近的人對話",
                            "C：戰鬥模式（雙擊敵人攻擊）　S：法術　P：狀態　F：全螢幕",
                            "視窗：拖邊框移動，右鍵或 Esc 關閉　M：音樂與語音開關　F5/F9：快速存檔/讀檔　O：存檔欄位",
                            "V：切換畫質（原始像素／銳利放大／平滑放大）　F2 或 Ctrl-H：作弊選單",
                            "1–8：聖者與隊友的物品　B：法術書　Z：狀態　W：懷錶　X：六分儀　Ctrl-S/R：快速存讀檔",
                        ];
                        d.child(
                            v_flex()
                                .absolute()
                                .top_2()
                                .left_2()
                                .p_2()
                                .gap_1()
                                .bg(cx.theme().background)
                                .border_1()
                                .border_color(border)
                                .children(lines.into_iter().enumerate().map(|(i, t)| div().text_sm().when(i == 0, |d| d.font_weight(FontWeight::BOLD)).child(t))),
                        )
                    })
                    .children(gumps_ui)
                    .children(self.slider_ui(cx))
                    .children(self.sign_ui(cx))
                    .children(self.book_ui(cx))
                    .children(self.picture_ui(cx))
                    .children(self.ending_ui(window, cx))
                    .children((self.choosing && self.ending.is_none()).then(|| self.front_ui(window, cx)))
                    .children(self.saves_panel(cx))
                    .children(self.cheat_ui(cx))
                    .when(self.confirm_quit, |d| {
                        d.child(
                            div().id("quit-overlay").occlude().absolute().top_0().bottom_0().left_0().right_0().flex().items_center().justify_center().bg(gpui::rgba(0x00000099)).child(
                                v_flex()
                                    .gap_3()
                                    .p_5()
                                    .items_center()
                                    .bg(rgb(0xe8dab0))
                                    .border_2()
                                    .border_color(rgb(0x6b4a1c))
                                    .rounded_md()
                                    .text_color(rgb(0x2b1a0a))
                                    .child(div().text_xl().font_weight(FontWeight::BOLD).child("要離開遊戲嗎？"))
                                    .child(
                                        h_flex()
                                            .gap_6()
                                            .child(div().id("quit-yes").cursor_pointer().text_color(rgb(0x1b3fa6)).font_weight(FontWeight::BOLD).child("是（Y）").on_click(cx.listener(
                                                |t, _, _, cx| {
                                                    t.quitting = true;
                                                    cx.quit();
                                                },
                                            )))
                                            .child(div().id("quit-no").cursor_pointer().text_color(rgb(0x1b3fa6)).font_weight(FontWeight::BOLD).child("否（N）").on_click(cx.listener(
                                                |t, _, _, cx| {
                                                    t.confirm_quit = false;
                                                    cx.notify();
                                                },
                                            ))),
                                    ),
                            ),
                        )
                    })
                    .when(talking && !self.talk.read(cx).targeting(), |d| {
                        let size = self.view_bounds().size;
                        let (width, height) = (f32::from(size.width), f32::from(size.height));
                        self.talk.update(cx, |t, _| t.set_area_size(width, height));
                        d.child(div().absolute().top_0().bottom_0().left_0().right_0().child(self.talk.clone()))
                    })
                    .children(cursor),
            )
            .into_any_element()
    }
}

type ArtKey = (u8, u16, u8);
type ArtImg = Option<(Arc<RenderImage>, f32, f32, f32, f32)>;

/// 原版游標圖（`POINTERS.SHP` 整個檔案是一個 shape），以及系統游標的隱藏狀態。
struct CursorArt {
    frames: Vec<rexult_data::shape::Frame>,
    pal: Option<Palette>,
    cache: std::collections::HashMap<(usize, u32), ArtImg>,
    hidden: bool,
}

impl CursorArt {
    fn new(game: &GameDir) -> Self {
        let frames = game.file("POINTERS.SHP").ok().and_then(|p| std::fs::read(p).ok()).and_then(|d| rexult_data::shape::parse_shape(&d).ok());
        let pal = game.file("PALETTES.FLX").ok().and_then(|p| Flex::open(p).ok()).and_then(|f| Palette::from_flex(&f, 0).ok());
        Self { frames: frames.unwrap_or_default(), pal, cache: Default::default(), hidden: false }
    }

    /// `(影像, 寬, 高, 熱點 x, 熱點 y)`，單位是螢幕像素。
    fn get(&mut self, frame: usize, scale: u32) -> ArtImg {
        let (frames, pal) = (&self.frames, &self.pal);
        self.cache
            .entry((frame, scale))
            .or_insert_with(|| {
                let (f, pal) = (frames.get(frame)?, pal.as_ref()?);
                let im = make_image(&f.to_rgba(pal), f.width, f.height, scale)?;
                let k = scale as f32;
                Some((im, f.width as f32 * k, f.height as f32 * k, f.xleft as f32 * k, f.yabove as f32 * k))
            })
            .clone()
    }

    /// 隱藏或還原系統游標（AppKit 的 hide／unhide 要成對呼叫，所以記住狀態）。
    fn hide_system(&mut self, hide: bool) {
        if hide == self.hidden {
            return;
        }
        self.hidden = hide;
        #[cfg(target_os = "macos")]
        if hide {
            objc2_app_kit::NSCursor::hide();
        } else {
            objc2_app_kit::NSCursor::unhide();
        }
    }
}

/// 原版 gump 與物品圖的載入與快取（每個影格轉成 2 倍放大的 `RenderImage`）。
struct GumpArt {
    gumps: Option<Flex>,
    shapes: Option<Flex>,
    paperdol: Option<Flex>,
    sprites: Option<Flex>,
    pal: Option<Palette>,
    cache: std::collections::HashMap<ArtKey, ArtImg>,
    scale: u32,
}

impl GumpArt {
    fn new(game: &GameDir) -> Self {
        let open = |n: &str| game.file(n).ok().and_then(|p| Flex::open(p).ok());
        let pal = open("PALETTES.FLX").and_then(|f| Palette::from_flex(&f, 0).ok());
        Self { gumps: open("GUMPS.VGA"), shapes: open("SHAPES.VGA"), paperdol: open("PAPERDOL.VGA"), sprites: open("SPRITES.VGA"), pal, cache: Default::default(), scale: 2 }
    }

    /// 取影像與（寬、高、xleft、yabove，單位是螢幕像素）。
    fn set_scale(&mut self, scale: u32) {
        if scale != self.scale {
            self.scale = scale;
            self.cache.clear();
        }
    }

    fn get(&mut self, gump: bool, shape: u16, frame: u8) -> ArtImg {
        self.get_k(u8::from(gump), shape, frame)
    }

    /// `SPRITES.VGA`（布地圖、水晶球外框）。
    fn get_sprite(&mut self, shape: u16) -> ArtImg {
        self.get_k(3, shape, 0)
    }

    /// `PAPERDOL.VGA`（蛇島的紙娃娃部件）。
    fn get_pd(&mut self, shape: u16, frame: u8) -> ArtImg {
        self.get_k(2, shape, frame)
    }

    fn get_k(&mut self, kind: u8, shape: u16, frame: u8) -> ArtImg {
        if let Some(v) = self.cache.get(&(kind, shape, frame)) {
            return v.clone();
        }
        let v = (|| {
            let flex = match kind {
                1 => self.gumps.as_ref()?,
                3 => self.sprites.as_ref()?,
                2 => self.paperdol.as_ref()?,
                _ => self.shapes.as_ref()?,
            };
            let frames = rexult_data::shape::parse_shape(flex.get(shape as usize)?).ok()?;
            let f = frames.get(frame as usize).or_else(|| frames.first())?;
            let im = make_image(&f.to_rgba(self.pal.as_ref()?), f.width, f.height, self.scale)?;
            let k = self.scale as f32;
            Some((im, f.width as f32 * k, f.height as f32 * k, f.xleft as f32 * k, f.yabove as f32 * k))
        })();
        self.cache.insert((kind, shape, frame), v.clone());
        v
    }
}

/// 容器物件的 gump 圖樣（原版寫死在程式裡；取自 Exult 的 container.dat）與物件區 `(x, y, w, h)`、關閉鈕位置。
/// 容器 shape 的 gump 編號、放物品的區域、勾號位置。蛇島版面相同、GUMPS.VGA 編號不同
/// （Exult 的 `container.dat`／`gump_info.txt`）。
fn container_gump(shape: u16, si: bool) -> (u16, (i32, i32, i32, i32), (i32, i32)) {
    let g = match shape {
        799 => 0,
        800 => 22,
        801 => 10,
        802 => 9,
        803 => 11,
        804 => 1,
        819 => 8,
        405 => 26,
        406 | 407 | 416 | 679 | 283 => 27,
        _ => 53,
    };
    let (area, check) = match g {
        0 => ((46, 28, 74, 32), (24, 44)),
        1 => ((50, 20, 80, 24), (24, 52)),
        8 => ((32, 32, 40, 40), (28, 112)),
        9 => ((48, 20, 66, 44), (24, 54)),
        10 => ((36, 36, 85, 40), (24, 50)),
        11 => ((42, 32, 70, 26), (24, 44)),
        22 => ((40, 18, 60, 37), (24, 34)),
        26 => ((38, 10, 82, 80), (24, 80)),
        27 => ((36, 12, 70, 26), (24, 34)),
        _ => ((36, 46, 84, 40), (24, 58)),
    };
    let g = match g {
        22 if si => 18,
        26 if si => 21,
        27 if si => 22,
        53 if si => 48,
        g => g,
    };
    (g, area, check)
}

/// 主角 gump（GUMPS.VGA 57）上各裝備欄位的物件中心座標。
fn actor_slot_pos(slot: u8) -> Option<(i32, i32)> {
    use rexult_data::monsters::slot::*;
    Some(match slot {
        HEAD => (114, 10),
        CLOAK => (115, 24),
        BELT => (115, 37),
        LHAND => (115, 55),
        LFINGER => (115, 71),
        LEGS => (114, 85),
        FEET => (76, 98),
        RFINGER => (35, 70),
        RHAND | BOTH => (37, 56),
        TORSO => (37, 37),
        NECK => (37, 24),
        QUIVER => (37, 11),
        _ => return None,
    })
}

/// `READY.DAT` 的欄位碼 → 紙娃娃欄位編號。
fn pd_spot(slot: u8) -> Option<i32> {
    use rexult_data::monsters::slot::*;
    use rexult_data::paperdoll::spot;
    Some(match slot {
        HEAD => spot::HEAD,
        NECK => spot::AMULET,
        TORSO => spot::TORSO,
        LEGS => spot::LEGS,
        FEET => spot::FEET,
        LHAND | BOTH => spot::LHAND,
        RHAND => spot::RHAND,
        LFINGER => spot::LFINGER,
        RFINGER => spot::RFINGER,
        BELT => spot::BELT,
        QUIVER => spot::QUIVER,
        CLOAK => spot::CLOAK,
        GLOVES => spot::GLOVES,
        EARRINGS => spot::EARRINGS,
        _ => return None,
    })
}

#[cfg(test)]
mod viewport_tests {
    use super::viewport;

    #[test]
    fn never_shows_more_than_the_original_screen() {
        for (w, h) in [(480.0, 320.0), (1214.0, 684.0), (1894.0, 984.0), (2534.0, 1344.0), (3000.0, 700.0)] {
            let (scale, vw, vh) = viewport(w, h);
            let cell = (8 * scale) as f32;
            assert!(vw <= w && vh <= h && vw / cell <= 40.0 && vh / cell <= 25.0, "{w}x{h}: {scale} {vw}x{vh}");
        }
        // 預設視窗：三倍、剛好原版的 40×25 格。
        assert_eq!(viewport(1214.0, 684.0), (3, 960.0, 600.0));
    }
}
