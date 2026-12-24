//! VM 執行期資料型別：`NpcInfo`、`WorldObj`、`WorldFacts`、`Scene`、`MonsterState`、`Picture` 與物品輔助。

use super::*;

pub(super) enum SayItem {
    Text(String),
    Click,
}

/// VM 所知的 NPC 執行期狀態。
#[derive(Debug, Clone, Default)]
pub struct NpcInfo {
    /// 最後打它的 NPC（`get_oppressor`；0 = 聖者或沒有）。
    pub oppressor: i64,
    /// `set_attack_mode` 的值（[`crate::combat::mode`]；遊戲端抄到 NPC 身上給戰鬥用）。
    pub attack_mode: i64,
    /// 蛇島的體溫（`set_temperature`）。
    pub temperature: i64,
    pub name: String,
    pub shape: i64,
    /// 目前的影格（含朝向位元）。
    pub frame: i64,
    pub flags: u64,
    /// 依 Exult `Actor::Item_properties` 順序：力量、敏捷、智力、生命、戰鬥、法力、魔力、訓練、經驗、食物。
    pub props: [i64; 10],
    pub schedule: i64,
    /// 正在走 usecode 的「走到定點再執行」路徑（遊戲端執行 usecode 前填）。
    pub walking: bool,
    /// 日程表上這個時段該做的事（遊戲端執行 usecode 前填）：`run_schedule` 換回它。
    pub scheduled: Option<i64>,
    pub alignment: i64,
    /// `get_npc_id`／`set_npc_id` 用的識別值。
    pub ident: i64,
    /// 目前所在 tile（x, y, lift）。
    pub pos: (i64, i64, i64),
    /// 隨身物品 `(shape, frame, 數量)`（主角的以 [`Vm::inv`] 為準）。
    pub items: Vec<ItemEntry>,
}

/// 交給 VM 的一件（或一疊）隨身物品：`(shape, frame, q, quality)`。`q` 是數量，鑰匙則是它的編號
/// （見 [`crate::state::carried`]）。
pub type ItemEntry = (u16, u8, u16, u8);

/// Exult 看到的 quality 位元組。
pub(super) fn item_quality(i: &ItemEntry) -> u8 {
    if i.0 == crate::state::KEY_SHAPE {
        i.2.min(255) as u8
    } else {
        i.3
    }
}

/// 三個條件各自 -359 表示不限。
pub(super) fn matches_item(i: &ItemEntry, shape: i64, frame: i64, quality: i64) -> bool {
    // 影格只比低 5 位（Exult `count_objects`）：高位是轉向，轉向躺著的屍體也算。
    (shape == -359 || i.0 as i64 == shape) && (frame == -359 || i64::from(i.1 & 31) == frame) && (quality == -359 || item_quality(i) as i64 == quality)
}

/// 往清單加 `qty` 件；quality -359 表示沒指定。同款同 quality 併成一筆（不能疊的由遊戲端拆開），
/// 鑰匙一把一筆。
pub(super) fn add_items(list: &mut Vec<ItemEntry>, qty: i64, shape: i64, frame: i64, quality: i64) {
    if shape < 0 || qty <= 0 {
        return;
    }
    let (shape, frame) = (shape as u16, frame.clamp(0, 255) as u8);
    let quality = if quality == -359 { 0 } else { quality.clamp(0, 255) as u8 };
    let qty = qty.min(65535) as u16;
    if shape == crate::state::KEY_SHAPE {
        list.extend((0..qty.min(20)).map(|_| (shape, frame, quality.max(1) as u16, 0)));
    } else if let Some(i) = list.iter_mut().find(|i| i.0 == shape && i.1 == frame && i.3 == quality && i.2 > 0) {
        i.2 = i.2.saturating_add(qty);
    } else {
        list.push((shape, frame, qty, quality));
    }
}

/// 蛇島的鑰匙環。
pub(super) const KEYRING_SHAPE: u16 = 485;
/// 火藥桶。
pub(super) const KEG_SHAPE: u16 = 704;
/// Exult 的 `Schedule::walk_to_schedule`。
pub(super) const WALK_TO_SCHEDULE: i64 = 32;
/// 世界物件（非 NPC）在 usecode 裡以 `Value::Ptr(OBJ_BASE + 索引)` 表示。
pub(super) const OBJ_BASE: i32 = 1 << 20;

#[derive(Debug, Clone, Copy)]
pub(super) enum Sailor {
    Npc(usize),
    Thing(u16, u8),
}

/// Exult `Obj_flags::active_sailor`。
pub(super) const FLAG_SAILOR: i64 = 20;

/// usecode 可以讀寫的世界物件（由遊戲端在執行前提供快照，執行後比對差異套回世界）。
#[derive(Debug, Clone, PartialEq)]
pub struct WorldObj {
    pub shape: u16,
    pub frame: u8,
    pub quality: u8,
    /// tile 座標與 lift。
    pub pos: (i64, i64, i64),
    pub removed: bool,
    /// usecode 新建的物件（`create_new_object`）。
    pub created: bool,
    /// 新建物件是否已用 `update_last_created` 放進世界。
    pub placed: bool,
    /// 暫時物件（物件旗標 18）。
    pub temporary: bool,
}

/// 查地圖用的資料（遊戲端在執行前給）：擋路物、各 shape 的大小、哪些是武器。
#[derive(Clone)]
pub struct WorldFacts {
    pub col: Arc<Collision>,
    pub infos: Arc<ShapeInfos>,
    /// 武器 shape → 傷害。
    pub weapons: Arc<HashMap<u16, u8>>,
    /// 護甲 shape → 防禦。
    pub armor: Arc<HashMap<u16, u8>>,
    pub immunity: Arc<HashMap<u16, u8>>,
    /// 依 shape 的重量（十分之一石）。
    pub weights: Arc<Vec<u8>>,
    /// MONSTERS.DAT 裡有資料的 shape：建出來的是 NPC。
    pub monsters: Arc<HashMap<u16, crate::monsters::MonsterInfo>>,
}

/// 只有遊戲端知道的畫面狀態，執行前給。
#[derive(Debug, Clone, Default)]
pub struct Scene {
    /// 聖者頭上有屋頂。
    pub indoors: bool,
    /// 開著任何物品視窗。
    pub gumps: bool,
    /// 正在播的曲號（沒有是 -1）。
    pub music: i64,
    /// 正在跑 script 的 NPC 與物件位置。
    pub busy_npcs: Vec<usize>,
    pub busy_at: Vec<(i64, i64, i64)>,
    /// 船（行進與否會被 usecode 改）。
    pub barges: Vec<crate::barge::Barge>,
    /// 聖者在地城裡。
    pub in_dungeon: bool,
    /// 地上屬於別人的物品（[`crate::map::WorldMap::owned`]）。
    pub owned: std::collections::HashSet<crate::map::ContainerKey>,
}

/// 一隻怪物目前的狀態（遊戲端同步過來）。
#[derive(Debug, Clone, Copy)]
pub struct MonsterState {
    pub shape: u16,
    pub alignment: u8,
    pub schedule: u8,
    pub pos: (i64, i64, i64),
    pub props: [i64; 10],
    /// 死掉或移除了。
    pub gone: bool,
}

/// 蓋住畫面、點一下才收的圖。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    /// `SPRITES.VGA` 的圖（布地圖）；`locate` = 有六分儀，在圖上標出位置。
    Sprite { shape: u16, locate: bool },
    /// 水晶球看遠方：以 `(x, y)` 為中心的地圖。
    Area { x: u16, y: u16 },
}
