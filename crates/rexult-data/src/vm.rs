//! usecode 虛擬機（以對話為目標的最小可用版）。
//!
//! 行為對照 Exult `ucinternal.cc` 的 `Usecode_internal::run`：堆疊機，區域變數 = 引數 + 區域變數，
//! 全域旗標、靜態變數、`converse`／`cmps` 的答案比對流程都照原版。
//!
//! 與原版不同的是它是**可暫停**的：`run()` 在需要玩家輸入時回傳 [`Stop`]，
//! 呼叫端（CLI／GUI）處理完後再呼叫 `run()` 繼續。畫面相關的事件（NPC 台詞、頭像、玩家選擇）
//! 會累積在事件佇列，用 [`Vm::drain_events`] 取出。
//!
//! 只實作對話需要的 intrinsic；其他一律回傳 0 並記錄在 [`Vm::unimplemented`]。
//! 尚不支援：32 位元 usecode、class／method 相關指令、`CALLO`（原函式）、腳本（`execute_usecode_array`）。

use crate::game::GameKind;
use crate::script::{Cell, Script, ScriptWorld};
use crate::state::Npc;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

/// usecode 值。`Undef` 是「未初始化」，多數情況下視為整數 0。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undef,
    Int(i64),
    Str(String),
    Array(Vec<Value>),
    /// 物件參考；目前只有 NPC（值為 NPC 編號，主角 = 0）。
    Ptr(i32),
}

impl Value {
    fn is_false(&self) -> bool {
        match self {
            Value::Undef => true,
            Value::Int(v) => *v == 0,
            Value::Array(a) => a.is_empty(),
            Value::Str(_) => false,
            Value::Ptr(_) => false,
        }
    }
    fn is_true(&self) -> bool {
        !self.is_false()
    }
    /// Exult `get_int_value`：只有整數有值，其餘為 0。
    pub fn int(&self) -> i64 {
        match self {
            Value::Int(v) => *v,
            _ => 0,
        }
    }
    /// Exult `need_int_value`：字串轉成整數（atoi）。
    fn need_int(&self) -> i64 {
        match self {
            Value::Str(s) => atoi(s),
            Value::Array(a) if !a.is_empty() => a[0].need_int(),
            Value::Ptr(n) => *n as i64,
            v => v.int(),
        }
    }
    /// Exult `get_str_value`：字串、未定義與空陣列（後兩者為空字串）。
    fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            Value::Undef => Some(""),
            Value::Array(a) if a.is_empty() => Some(""),
            _ => None,
        }
    }
    fn elem0(&self) -> Value {
        match self {
            Value::Array(a) => a.first().cloned().unwrap_or(Value::Int(0)),
            v => v.clone(),
        }
    }
    fn elem(&self, i: usize) -> Value {
        match self {
            Value::Array(a) => a.get(i).cloned().unwrap_or(Value::Int(0)),
            _ => Value::Int(0),
        }
    }
    fn array_len(&self) -> usize {
        match self {
            Value::Array(a) => a.len(),
            _ => 0,
        }
    }
    fn find(&self, v: &Value) -> Option<usize> {
        match self {
            Value::Array(a) => a.iter().position(|x| values_eq(x, v)),
            _ => None,
        }
    }
}

fn atoi(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let n: i64 = t.chars().take_while(|c| c.is_ascii_digit()).fold(0i64, |a, c| a.wrapping_mul(10).wrapping_add(c as i64 - '0' as i64));
    if neg {
        -n
    } else {
        n
    }
}

/// Exult `Usecode_value::operator==`。
fn values_eq(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (Undef | Int(_), Undef | Int(_)) => a.int() == b.int(),
        (Undef | Int(_), Ptr(_)) | (Ptr(_), Undef | Int(_)) => false,
        (Undef | Int(_), Array(x)) => values_eq(a, &x.first().cloned().unwrap_or(Int(0))),
        (Array(x), Undef | Int(_)) => values_eq(&x.first().cloned().unwrap_or(Int(0)), b),
        (Ptr(x), Ptr(y)) => x == y,
        (Ptr(_), Array(y)) => !y.is_empty() && values_eq(a, &y[0]),
        (Array(x), Ptr(_)) => !x.is_empty() && values_eq(&x[0], b),
        (Array(x), Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| values_eq(p, q)),
        (Str(x), Str(y)) => x == y,
        _ => false,
    }
}

fn op_add(a: Value, b: Value) -> Value {
    use Value::*;
    match (a, b) {
        (Undef, b) => b,
        (a, Undef) => a,
        (Int(x), Int(y)) => Int(x.wrapping_add(y)),
        (Int(x), Str(y)) => Str(format!("{x}{y}")),
        (Int(x), _) => Int(x),
        (Str(mut x), Int(y)) => {
            x.push_str(&y.to_string());
            Str(x)
        }
        (Str(mut x), Str(y)) => {
            x.push_str(&y);
            Str(x)
        }
        (Str(x), _) => Str(x),
        _ => Int(0),
    }
}

/// `-`、`*`、`/`、`%` 共用（Exult `operate`）。
fn op_arith(a: Value, b: Value, f: impl Fn(i64, i64) -> i64) -> Value {
    use Value::*;
    if matches!(a, Undef) {
        return Int(f(0, b.need_int()));
    }
    if matches!(b, Undef) {
        return Int(0);
    }
    match (a, b) {
        (Int(x), Int(y)) => Int(f(x, y)),
        (Int(x), Str(y)) => Int(f(x, atoi(&y))),
        (Int(x), _) => Int(x),
        (Str(mut x), Str(y)) => {
            x.push(' ');
            x.push_str(&y);
            Str(x)
        }
        (Str(x), _) => Str(x),
        _ => Int(0),
    }
}

fn safe_div(x: i64, y: i64) -> i64 {
    if y == 0 {
        if x < 0 {
            i64::MIN
        } else {
            i64::MAX
        }
    } else {
        x.wrapping_div(y)
    }
}
fn safe_mod(x: i64, y: i64) -> i64 {
    if y == 0 {
        if x < 0 {
            i64::MIN
        } else {
            i64::MAX
        }
    } else {
        x.wrapping_rem(y)
    }
}

/// 位元組 → 字串：合法 UTF-8（補丁後的譯文）照用，否則視為 Latin-1（原版資料）。
fn decode_text(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

#[derive(Debug)]
struct Func {
    id: u32,
    body: Vec<u8>,
    data_off: usize,
    data_len: usize,
    num_args: usize,
    num_vars: usize,
    externs_off: usize,
    num_externs: usize,
    code_off: usize,
}

fn rd16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

impl Func {
    fn parse(id: u32, body: Vec<u8>) -> Option<Func> {
        let data_len = rd16(&body, 0)? as usize;
        let mut p = 2 + data_len;
        let num_args = rd16(&body, p)? as usize;
        let num_vars = rd16(&body, p + 2)? as usize;
        let num_externs = rd16(&body, p + 4)? as usize;
        p += 6;
        let code_off = p + 2 * num_externs;
        if code_off > body.len() {
            return None;
        }
        Some(Func { id, data_off: 2, data_len, num_args, num_vars, externs_off: p, num_externs, code_off, body })
    }
    fn string_at(&self, off: usize) -> Option<String> {
        if off >= self.data_len {
            return None;
        }
        let s = &self.body[self.data_off + off..self.data_off + self.data_len];
        let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        Some(decode_text(&s[..end]))
    }
}

struct Frame {
    f: Rc<Func>,
    ip: usize,
    locals: Vec<Value>,
    eventid: i64,
    caller: Value,
    save_sp: usize,
    catch: Option<usize>,
}

/// 虛擬機需要暫停、等待呼叫端的原因。
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    /// 顯示完一段 NPC 台詞，等玩家按鍵繼續。
    Click,
    /// 等玩家從 [`Vm::answers`] 選一個答案，再呼叫 [`Vm::choose`]。
    Choice,
    /// 等玩家在世界上點選目標，再呼叫 [`Vm::provide_target`]（`click_on_item`）。
    Target,
    /// 等玩家用拉桿選一個數字，再呼叫 [`Vm::provide_number`]（`input_numeric_value`）。
    Number(NumberAsk),
    /// 函式執行完畢（回傳值）。
    Done(Value),
    /// 被 `abort`／`throw` 中止。
    Aborted,
    /// 超過單次執行的指令上限（疑似無窮迴圈）。
    StepLimit,
}

/// 拉桿的範圍與起始值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberAsk {
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub default: i64,
}

impl NumberAsk {
    /// 夾在範圍內。
    pub fn clamp(&self, v: i64) -> i64 {
        v.clamp(self.min, self.max.max(self.min))
    }
}

/// 供 UI 呈現的事件。
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// `SPRITES.VGA` 特效：掛在 `on`（跟著走）或固定在 `at`。
    Sprite {
        sprite: crate::effects::Sprite,
        on: Option<ScriptTarget>,
    },
    /// 閃電。
    Lightning,
    /// 地震，`len` 是 Exult 的次數（每次 0.1 秒）。
    /// `display_runes`：告示、墓碑、路牌。`gump` 是牌子在 GUMPS.VGA 的編號，`serpentine` 是蛇文（還讀不懂）。
    Sign {
        gump: u16,
        lines: Vec<String>,
        serpentine: bool,
    },
    Quake {
        len: i64,
    },
    /// NPC（0 是主角）走到 `to`，到了就對 `run` 的對象呼叫函式；`always` 表示走不到也呼叫。
    PathRun {
        npc: usize,
        to: (i64, i64, i64),
        run: Option<(u16, ScriptTarget, i64)>,
        always: bool,
    },
    /// 上一個 `PathRun` 走不到時改呼叫這個。
    PathFail {
        run: (u16, ScriptTarget, i64),
    },
    /// NPC 從世界上拿掉（`remove_npc`）。
    Remove {
        npc: usize,
    },
    /// 換掉 NPC 的日程表（`set_new_schedules`）：`(時段, 活動, x, y)`。
    Reschedule {
        npc: usize,
        entries: Vec<(u8, u8, u16, u16)>,
    },
    /// 立刻照目前時段的日程行動（`run_schedule`）。
    RunSchedule {
        npc: usize,
    },
    /// NPC 說的一段話（已依 `~` 分段）。
    Say(String),
    /// 玩家選擇後，主角說出的話。
    AvatarSays(String),
    /// 顯示 NPC 頭像（FACES.VGA 的 shape、frame）。
    Face {
        shape: i64,
        frame: i64,
    },
    RemoveFace {
        shape: i64,
    },
    /// 頭上冒出的短句（`item_say`）。
    Bark {
        npc: i32,
        text: String,
    },
    /// 錯誤訊息等。
    Message(String),
    /// 排定一個 script：`delay` 個影格時間（約 200ms）後開始。
    Script {
        target: ScriptTarget,
        ops: Vec<Cell>,
        delay: u64,
    },
    HaltScripts(ScriptTarget),
    /// 召喚一隻外形 `shape` 的怪物到聖者附近；`caster` 是施法者。
    Summon {
        shape: u16,
        caster: Option<usize>,
    },
    /// usecode 讓 NPC 死亡（`kill_npc`）。
    Kill {
        npc: usize,
    },
    /// usecode 把整隊（`MoveParty`）或某位 NPC 搬到別處。
    MoveParty {
        to: (i64, i64, i64),
    },
    MoveNpc {
        npc: usize,
        to: (i64, i64, i64),
    },
    /// NPC 換行程活動、換陣營。
    Schedule {
        npc: usize,
        kind: u8,
    },
    Alignment {
        npc: usize,
        value: u8,
    },
    /// 畫面淡出（`out`）或淡入。
    Fade {
        out: bool,
        cycles: i64,
    },
    /// 聖者上床睡覺（床的 shape、影格、位置）。
    Nap {
        shape: u16,
        frame: u8,
        pos: (i64, i64, i64),
    },
    /// 時間快轉（分鐘）。
    AdvanceTime {
        minutes: i64,
    },
    /// 重新開始遊戲（離開 Trinsic 前死亡）。
    Restart,
    /// 復活：屍體裡的東西還給本人。`body` 是指定的那具屍體（位置與外形）。
    Resurrect {
        npc: usize,
        body: Option<(i64, i64, i64, u16)>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptTarget {
    /// [`Vm::objs`] 的索引。
    Obj(usize),
    Npc(usize),
}

/// [`Vm::finish_script`] 用：只改得到快照物件本身。
struct SnapshotObject<'a>(&'a mut WorldObj);

impl ScriptWorld for SnapshotObject<'_> {
    fn frame(&self) -> u8 {
        self.0.frame
    }
    fn num_frames(&self) -> u8 {
        32
    }
    fn set_frame(&mut self, frame: u8) {
        self.0.frame = frame;
    }
    fn lift(&mut self, delta: i32) {
        self.0.pos.2 = (self.0.pos.2 + delta as i64).clamp(0, 10);
    }
    fn walk(&mut self, _: Option<u8>, _: i64) {}
    fn face(&mut self, _: u8) {}
    fn say(&mut self, _: &str) {}
    fn remove(&mut self) {
        self.0.removed = true;
    }
    fn call(&mut self, _: u16, _: Option<i64>) {}
    fn near(&self, _: i64) -> bool {
        false
    }
    fn music(&mut self, _: i64, _: bool) {}
    fn weather(&mut self, _: i64) {}
}

/// 「讀得懂」旗標（Exult `Obj_flags::read`）。
const FLAG_READ: u32 = 34;

/// usecode 的欄位編號（兩款不同）→ 可能的 `monsters::slot` 欄位碼；照 Exult `Ready_spot_from_BG`／`SI`。
fn ready_slots(game: GameKind, spot: i64) -> &'static [u8] {
    use crate::monsters::slot::*;
    let si = game == GameKind::SerpentIsle;
    match (si, spot) {
        (false, 0x09) | (true, 4) => &[HEAD],
        (false, 0x03) | (true, 11) => &[BELT],
        (false, 0x01 | 0x12) | (true, 1) => &[LHAND, BOTH],
        (false, 0x02) | (true, 0) => &[RHAND],
        (false, 0x06) | (true, 8) => &[LFINGER],
        (false, 0x07) | (true, 7) => &[RFINGER],
        (false, 0x0a) | (true, 14) => &[LEGS],
        (false, 0x0b) | (true, 13) => &[FEET],
        (false, 0x05) | (true, 12) => &[TORSO],
        (false, 0x16) | (true, 3) => &[NECK],
        (false, 0x08) | (true, 10) => &[QUIVER],
        (false, 0x10) | (true, 9) => &[EARRINGS],
        (false, 0x0d) | (true, 2) => &[CLOAK],
        (false, 0x0e) | (true, 5) => &[GLOVES],
        _ => &[],
    }
}

/// 讀得懂之後，符文改成字母（合字展開、轉大寫）。
pub(crate) fn spell_out(line: &str) -> String {
    line.chars()
        .map(|c| match c {
            '(' => "TH".to_string(),
            ')' => "EE".to_string(),
            '*' => "NG".to_string(),
            '+' => "EA".to_string(),
            ',' => "ST".to_string(),
            '|' => " ".to_string(),
            c => c.to_ascii_uppercase().to_string(),
        })
        .collect()
}

enum SayItem {
    Text(String),
    Click,
}

/// VM 所知的 NPC 執行期狀態。
#[derive(Debug, Clone, Default)]
pub struct NpcInfo {
    pub name: String,
    pub shape: i64,
    pub flags: u64,
    /// 依 Exult `Actor::Item_properties` 順序：力量、敏捷、智力、生命、戰鬥、法力、魔力、訓練、經驗、食物。
    pub props: [i64; 10],
    pub schedule: i64,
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
fn item_quality(i: &ItemEntry) -> u8 {
    if i.0 == crate::state::KEY_SHAPE {
        i.2.min(255) as u8
    } else {
        i.3
    }
}

/// 三個條件各自 -359 表示不限。
fn matches_item(i: &ItemEntry, shape: i64, frame: i64, quality: i64) -> bool {
    (shape == -359 || i.0 as i64 == shape) && (frame == -359 || i.1 as i64 == frame) && (quality == -359 || item_quality(i) as i64 == quality)
}

/// 往清單加 `qty` 件；quality -359 表示沒指定。同款同 quality 併成一筆（不能疊的由遊戲端拆開），
/// 鑰匙一把一筆。
fn add_items(list: &mut Vec<ItemEntry>, qty: i64, shape: i64, frame: i64, quality: i64) {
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

/// 世界物件（非 NPC）在 usecode 裡以 `Value::Ptr(OBJ_BASE + 索引)` 表示。
pub const OBJ_BASE: i32 = 1 << 20;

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
}

pub const FLAG_DEAD: u32 = 4;
pub const FLAG_IN_PARTY: u32 = 6;
pub const FLAG_MET: u32 = 28;

pub struct Vm {
    game: GameKind,
    funcs: HashMap<u32, Rc<Func>>,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    gflags: Vec<u8>,
    statics: Vec<Value>,
    fn_statics: HashMap<u32, Vec<Value>>,
    string: Option<String>,
    answers: Vec<String>,
    answer_stack: Vec<Vec<String>>,
    user_choice: Option<String>,
    found_answer: bool,
    say_queue: VecDeque<SayItem>,
    awaiting_choice: bool,
    awaiting_target: bool,
    initializing_loop: bool,
    events: Vec<Event>,
    pub npcs: Vec<NpcInfo>,
    pub hour: i64,
    pub minute: i64,
    rng: u64,
    /// 沒實作而被呼叫的 intrinsic（名稱 → 次數）。
    pub unimplemented: HashMap<String, usize>,
    /// 執行中的警告（上限 200 筆）。
    pub warnings: Vec<String>,
    pub step_limit: u64,
    /// 把 intrinsic 呼叫印到 stderr（除錯用）。
    pub trace: bool,
    /// `get_timer`／`set_timer`：計時器編號 → 設定時的總小時數。
    timers: HashMap<i64, i64>,
    /// 目前遊戲日（計時用）。
    pub day: i64,
    /// 正在等玩家從選單選擇（`select_from_menu`）：`false` = 回傳字串，`true` = 回傳 1 起算的編號。
    menu: Option<bool>,
    /// 各 NPC（0 = 主角）身上穿戴的東西：`(monsters::slot 欄位碼, shape, frame)`；由呼叫端在執行前給。
    pub worn: HashMap<usize, Vec<(u8, u16, u8)>>,
    /// 正在等玩家拉數字。
    awaiting_number: Option<NumberAsk>,
    /// 最近一次 `abort`／`throw`：（函式 id，位移，值）。
    pub last_abort: Option<(u32, usize, Value)>,
    /// 目前載入的世界物件（見 [`WorldObj`]）。
    pub objs: Vec<WorldObj>,
    /// 主角（隊伍共用）背包：`(shape, frame, 數量)`；遊戲在每次執行前後與自己的背包同步。
    pub inv: Vec<ItemEntry>,
    /// 聖者手上那本法術書裡的法術（每圈 8 個 bit）；由呼叫端在執行前後同步。
    pub book: [u8; 9],
    pub female: bool,
    /// 玩家是否在戰鬥模式（遊戲端填入）。
    pub in_combat: bool,
    /// 數量類（class 3）的 shape：它們的 quality 位元組是數量。
    pub stacks: std::collections::HashSet<u16>,
    /// usecode 要求播放的音樂 `(曲號, 是否重複)`；遊戲取走後清掉。
    pub music: Option<(i64, bool)>,
    /// usecode 要求的天氣；遊戲取走後清掉。
    pub set_weather: Option<i64>,
    /// 目前天氣（`get_weather` 回傳）；由遊戲填入。
    pub weather: i64,
    /// 世界容器（快照索引）的內容物；遊戲在執行前填入，結束後讀回。
    pub cont: std::collections::HashMap<usize, Vec<ItemEntry>>,
    /// `get_cont_items` 產生的暫存物件：快照索引 → (擁有者, 在其清單中的位置)；擁有者 `Ok(npc)` 或 `Err(物件索引)`。
    transient: std::collections::HashMap<usize, (Result<usize, usize>, usize)>,
    last_created: Option<usize>,
}

impl Vm {
    /// 由 `USECODE`（或補丁後的 usecode）位元組建立。
    pub fn new(game: GameKind, usecode: &[u8]) -> Vm {
        let mut funcs = HashMap::new();
        Self::parse_functions(usecode, &mut funcs);
        Vm {
            game,
            funcs,
            stack: Vec::new(),
            frames: Vec::new(),
            gflags: vec![0; 1024],
            statics: Vec::new(),
            fn_statics: HashMap::new(),
            string: None,
            answers: Vec::new(),
            answer_stack: Vec::new(),
            user_choice: None,
            found_answer: false,
            say_queue: VecDeque::new(),
            awaiting_choice: false,
            awaiting_target: false,
            initializing_loop: false,
            events: Vec::new(),
            npcs: Vec::new(),
            hour: 9,
            minute: 0,
            rng: 0x2545_f491_4f6c_dd1d,
            unimplemented: HashMap::new(),
            warnings: Vec::new(),
            step_limit: 5_000_000,
            trace: std::env::var_os("REXULT_TRACE").is_some(),
            last_abort: None,
            objs: Vec::new(),
            inv: Vec::new(),
            book: [0; 9],
            female: false,
            in_combat: false,
            stacks: Default::default(),
            music: None,
            set_weather: None,
            weather: 0,
            cont: Default::default(),
            transient: Default::default(),
            last_created: None,
            timers: HashMap::new(),
            day: 0,
            menu: None,
            worn: HashMap::new(),
            awaiting_number: None,
        }
    }

    fn parse_functions(usecode: &[u8], funcs: &mut HashMap<u32, Rc<Func>>) {
        let mut pos = 0usize;
        while pos + 4 <= usecode.len() {
            let (id, len, hdr) = match rd16(usecode, pos) {
                Some(0xfffe) | Some(0xffff) => break, // 擴充格式：原版資料沒有
                Some(id) => (id as u32, rd16(usecode, pos + 2).unwrap_or(0) as usize, 4),
                None => break,
            };
            let start = pos + hdr;
            let Some(body) = usecode.get(start..start + len) else { break };
            if let Some(f) = Func::parse(id, body.to_vec()) {
                funcs.insert(id, Rc::new(f));
            }
            pos = start + len;
        }
    }

    /// 套用 usecode 補丁（`patch/usecode`）：依函式 id 覆蓋原函式，與 Exult 載入補丁的行為相同。
    pub fn apply_patch(&mut self, patch: &[u8]) -> usize {
        let before = self.funcs.len();
        let mut tmp = HashMap::new();
        Self::parse_functions(patch, &mut tmp);
        let n = tmp.len();
        self.funcs.extend(tmp);
        debug_assert!(self.funcs.len() >= before);
        n
    }

    pub fn has_function(&self, id: u32) -> bool {
        self.funcs.contains_key(&id)
    }

    pub fn function_count(&self) -> usize {
        self.funcs.len()
    }

    /// 全域旗標初值（`FLAGINIT`：每個旗標一個位元組）。
    /// 目前的全域旗標（用來在重建 VM 時帶過去）。
    pub fn export_flags(&self) -> Vec<u8> {
        self.gflags.clone()
    }

    pub fn load_flags(&mut self, init: &[u8]) {
        if self.gflags.len() < init.len() {
            self.gflags.resize(init.len(), 0);
        }
        self.gflags[..init.len()].copy_from_slice(init);
    }

    pub fn flag(&self, n: usize) -> bool {
        self.gflags.get(n).is_some_and(|&b| b != 0)
    }

    pub fn set_flag(&mut self, n: usize, v: bool) {
        if n >= self.gflags.len() {
            self.gflags.resize(n + 1, 0);
        }
        self.gflags[n] = v as u8;
    }

    /// 從 `npc.dat` 的角色載入名字、旗標與屬性。
    pub fn load_npcs(&mut self, npcs: &[Npc]) {
        self.npcs = npcs
            .iter()
            .map(|n| NpcInfo {
                name: n.name.clone(),
                shape: n.shape as i64,
                flags: n.flags,
                props: n.props,
                schedule: n.schedule_type as i64,
                alignment: n.alignment as i64,
                ident: n.ident as i64,
                pos: (n.tx as i64, n.ty as i64, n.tz as i64),
                items: n.items.iter().map(|i| (i.shape, i.frame, i.quantity, i.quality)).collect(),
            })
            .collect();
    }

    pub fn set_seed(&mut self, seed: u64) {
        self.rng = seed | 1;
    }

    fn rand(&mut self, n: i64) -> i64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        let r = x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33;
        (r % n.max(1) as u64) as i64
    }

    fn warn(&mut self, msg: impl Into<String>) {
        if self.warnings.len() < 200 {
            self.warnings.push(msg.into());
        }
    }

    pub fn drain_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// 目前可選的答案。
    pub fn answers(&self) -> &[String] {
        &self.answers
    }

    pub fn is_running(&self) -> bool {
        !self.frames.is_empty()
    }

    /// 開始與某個 NPC 對話：呼叫 usecode 函式 `0x400 + npc`（事件 1 = 雙擊）。
    pub fn start_conversation(&mut self, npc: i32) -> Result<(), String> {
        let id = 0x400 + npc as u32;
        // 黑門：雙擊（事件 1）直接進入對話。
        // 蛇島：雙擊只會讓 NPC 走向主角並設為「交談」日程，真正的對話由事件 9（chat）觸發。
        let event = if self.game == GameKind::SerpentIsle { 9 } else { 1 };
        self.start(id, Value::Ptr(npc), event, &[])
    }

    /// 呼叫某個 usecode 函式作為進入點。
    pub fn start(&mut self, id: u32, item: Value, event: i64, args: &[Value]) -> Result<(), String> {
        if !self.funcs.contains_key(&id) {
            return Err(format!("找不到 usecode 函式 {id:#06x}"));
        }
        self.reset_run();
        for a in args {
            self.stack.push(a.clone());
        }
        self.call_function(id, event, Some(item), true);
        Ok(())
    }

    fn reset_run(&mut self) {
        self.stack.clear();
        self.frames.clear();
        self.say_queue.clear();
        self.string = None;
        self.answers.clear();
        self.answer_stack.clear();
        self.user_choice = None;
        self.found_answer = false;
        self.awaiting_choice = false;
        self.awaiting_target = false;
        self.initializing_loop = false;
    }

    /// 回應 [`Stop::Choice`]：選第 `index` 個答案。
    /// 回覆 `click_on_item`：`Some(物件索引)` 點到物件、`None` 取消；`ground` 為點到地面的座標。
    pub fn provide_target(&mut self, obj: Option<usize>, ground: Option<(i64, i64, i64)>) {
        let r = match (obj, ground) {
            (Some(i), _) => Self::obj_ref(i),
            (None, Some((x, y, z))) => Value::Array(vec![Value::Int(x), Value::Int(y), Value::Int(z)]),
            _ => Value::Int(0),
        };
        self.answer_target(r);
    }

    /// 回覆 [`Stop::Number`]。
    pub fn provide_number(&mut self, value: i64) {
        let Some(ask) = self.awaiting_number.take() else { return };
        let value = ask.clamp(value);
        self.events.push(Event::AvatarSays(value.to_string()));
        if let Some(top) = self.stack.last_mut() {
            *top = Value::Int(value);
        }
    }

    /// 回覆 `click_on_item`：點到第 `npc` 號人物。
    pub fn provide_npc_target(&mut self, npc: usize) {
        self.answer_target(Value::Ptr(npc as i32));
    }

    fn answer_target(&mut self, r: Value) {
        if !self.awaiting_target {
            return;
        }
        self.awaiting_target = false;
        if let Some(top) = self.stack.last_mut() {
            *top = r;
        }
    }

    /// 加上或拿掉一個法術；書裡的內容有變才回傳 true。
    fn set_spell(&mut self, spell: i64, on: bool) -> bool {
        if !(0..72).contains(&spell) {
            return false;
        }
        let (circle, bit) = (spell as usize / 8, 1u8 << (spell % 8));
        let had = self.book[circle] & bit != 0;
        if on {
            self.book[circle] |= bit;
        } else {
            self.book[circle] &= !bit;
        }
        had != on
    }

    fn list_mut_of(&mut self, owner: Result<usize, usize>) -> Option<&mut Vec<ItemEntry>> {
        match owner {
            Ok(0) => Some(&mut self.inv),
            Ok(n) => self.npcs.get_mut(n).map(|n| &mut n.items),
            Err(o) => Some(self.cont.entry(o).or_default()),
        }
    }

    /// 暫存物件對應的清單項目。
    fn entry_of(&mut self, obj: usize) -> Option<&mut ItemEntry> {
        let (owner, at) = self.transient.get(&obj).copied()?;
        self.list_mut_of(owner)?.get_mut(at)
    }

    /// 清單裡符合條件的物品，各建一個暫存物件。
    fn items_of(&mut self, owner: Result<usize, usize>, shape: i64, frame: i64, quality: i64) -> Vec<Value> {
        let (list, pos) = match owner {
            Ok(0) => (self.inv.clone(), self.npcs.first().map_or((0, 0, 0), |n| n.pos)),
            Ok(n) => self.npcs.get(n).map_or_else(Default::default, |n| (n.items.clone(), n.pos)),
            Err(o) => (self.cont.get(&o).cloned().unwrap_or_default(), self.objs[o].pos),
        };
        let mut out = Vec::new();
        for (at, it) in list.iter().enumerate() {
            if it.2 > 0 && matches_item(it, shape, frame, quality) {
                self.objs.push(WorldObj { shape: it.0, frame: it.1, quality: item_quality(it), pos, removed: false, created: false, placed: false });
                self.transient.insert(self.objs.len() - 1, (owner, at));
                out.push(Self::obj_ref(self.objs.len() - 1));
            }
        }
        out
    }

    /// Exult 的 `find_object`：回傳第一件符合的物品，找不到是 0。
    /// 顯示牌子並等玩家點一下（Exult 的 `Sign_gump`）。
    fn show_sign(&mut self, gump: i64, text: &Value) {
        let mut lines: Vec<String> = match text {
            Value::Array(a) => a.iter().map(|v| if let Value::Str(s) = v { s.clone() } else { String::new() }).collect(),
            Value::Str(s) => vec![s.clone()],
            _ => vec![String::new()],
        };
        let read = self.npcs.first().is_some_and(|a| a.flags >> FLAG_READ & 1 != 0);
        let (mut gump, mut serpentine) = (gump.max(0) as u16, false);
        // 蛇島的 49 號實際上是金牌子，還不會讀蛇文時顯示蛇文。
        if self.game == GameKind::SerpentIsle && gump == 49 {
            gump = 46;
            serpentine = !read;
        }
        if read && !serpentine {
            lines = lines.iter().map(|l| spell_out(l)).collect();
        }
        self.events.push(Event::Sign { gump, lines, serpentine });
        self.say_queue.push_back(SayItem::Click);
    }

    /// 穿戴中的東西裡，有沒有符合欄位、shape、frame（-359 = 任意）的。
    fn readied(&mut self, npc: usize, spot: i64, shape: i64, frame: i64) -> Option<(u16, u8)> {
        let slots = ready_slots(self.game, spot);
        let list = self.worn.get(&npc)?;
        let found = list.iter().find(|w| slots.contains(&w.0) && (shape == -359 || w.1 as i64 == shape) && (frame == -359 || w.2 as i64 == frame)).map(|w| (w.1, w.2))?;
        // 同一次執行裡已經被拿走的不算。
        self.list_mut_of(Ok(npc))?.iter().any(|i| i.0 == found.0 && i.1 == found.1).then_some(found)
    }

    fn find_object(&mut self, place: &Value, shape: i64, quality: i64, frame: i64) -> Value {
        let anywhere = place.int() == -359;
        let found = if matches!(place, Value::Array(a) if a.len() == 3) || anywhere {
            // 世界上：指定座標附近一格，或主角周圍。
            let at = match place {
                Value::Array(a) => (a[0].int(), a[1].int(), a[2].int()),
                _ => self.npcs.first().map_or((0, 0, 0), |a| a.pos),
            };
            let near = self.find_near(at, shape, if anywhere { 20 } else { 1 }, false);
            near.into_iter().find(|v| {
                self.obj_of(v).is_some_and(|i| {
                    let o = &self.objs[i];
                    (quality == -359 || o.quality as i64 == quality) && (frame == -359 || o.frame as i64 == frame)
                })
            })
        } else if place.int() == -357 {
            self.party_owners().into_iter().find_map(|o| self.items_of(o, shape, frame, quality).into_iter().next())
        } else {
            let owner = self.npc_of(place).map(Ok).or_else(|| self.obj_of(place).map(Err));
            owner.and_then(|o| self.items_of(o, shape, frame, quality).into_iter().next())
        };
        found.unwrap_or(Value::Int(0))
    }

    /// usecode 指的是誰的東西：-357 全隊，否則某個 NPC 或容器。
    fn owners_of(&self, place: &Value) -> Vec<Result<usize, usize>> {
        if place.int() == -357 {
            self.party_owners()
        } else {
            self.npc_of(place).map(Ok).or_else(|| self.obj_of(place).map(Err)).into_iter().collect()
        }
    }

    fn party_owners(&self) -> Vec<Result<usize, usize>> {
        std::iter::once(0).chain(self.party_list()).map(Ok).collect()
    }

    fn count_of(&mut self, owners: &[Result<usize, usize>], shape: i64, frame: i64, quality: i64) -> i64 {
        owners.iter().map(|&o| self.list_mut_of(o).map_or(0, |l| l.iter().filter(|i| matches_item(i, shape, frame, quality)).map(|i| crate::state::units(i.0, i.2) as i64).sum())).sum()
    }

    /// 移除 `qty` 件；總數不足就什麼都不動並回傳 false。
    fn remove_of(&mut self, owners: &[Result<usize, usize>], qty: i64, shape: i64, frame: i64, quality: i64) -> bool {
        if self.count_of(owners, shape, frame, quality) < qty {
            return false;
        }
        let mut left = qty;
        for &o in owners {
            let Some(list) = self.list_mut_of(o) else { continue };
            for i in list.iter_mut().filter(|i| matches_item(i, shape, frame, quality)) {
                let t = left.min(crate::state::units(i.0, i.2) as i64);
                i.2 = if i.0 == crate::state::KEY_SHAPE && t > 0 { 0 } else { i.2 - t as u16 };
                left -= t;
            }
        }
        true
    }

    /// 結束一次執行：清掉暫存物件記錄。數量 0 的項目保留原位，由呼叫端套回時拿掉。
    pub fn finish_items(&mut self) {
        self.transient.clear();
    }

    /// 隊伍成員的 NPC 編號（不含主角）。
    /// 活著的隊友。死掉的保留隊伍旗標，復活後自然歸隊。
    pub fn party_list(&self) -> Vec<usize> {
        (1..self.npcs.len()).filter(|&n| self.npcs[n].flags >> FLAG_IN_PARTY & 1 != 0 && !self.dead(n)).collect()
    }

    fn dead(&self, n: usize) -> bool {
        self.npcs.get(n).is_some_and(|i| i.flags >> FLAG_DEAD & 1 != 0)
    }

    /// 這個物件是哪位死者的屍體（NPC 編號記在 quality）。
    fn body_owner(&self, v: &Value) -> Option<usize> {
        let o = self.objs.get(self.obj_of(v)?).filter(|o| !o.removed)?;
        let n = o.quality as usize;
        let shape = u16::try_from(self.npcs.get(n)?.shape).ok()?;
        (n > 0 && self.dead(n) && crate::bodies::body_of(self.game, shape).is_some_and(|b| b.0 == o.shape)).then_some(n)
    }

    fn revive(&mut self, n: usize, body: Option<usize>) -> Value {
        let body = body.and_then(|i| self.objs.get(i)).map(|o| (o.pos.0, o.pos.1, o.pos.2, o.shape));
        if let Some(i) = self.npcs.get_mut(n) {
            i.flags &= !(1 << FLAG_DEAD);
            i.props[3] = i.props[0];
        }
        self.events.push(Event::Resurrect { npc: n, body });
        Value::Ptr(n as i32)
    }

    pub fn choose(&mut self, index: usize) -> Result<(), String> {
        if !self.awaiting_choice {
            return Err("目前不在等待選擇".into());
        }
        let Some(a) = self.answers.get(index).cloned() else { return Err("選項超出範圍".into()) };
        self.events.push(Event::AvatarSays(a.clone()));
        if let Some(by_index) = self.menu.take() {
            // select_from_menu：結果取代佔位值，不影響 converse 的 user_choice。
            let r = if by_index { Value::Int(index as i64 + 1) } else { Value::Str(a) };
            if let Some(top) = self.stack.last_mut() {
                *top = r;
            }
        } else {
            self.user_choice = Some(a);
        }
        self.awaiting_choice = false;
        Ok(())
    }

    // ---------- 堆疊與呼叫 ----------

    fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or(Value::Int(0))
    }
    fn popi(&mut self) -> i64 {
        self.pop().int()
    }
    fn push(&mut self, v: Value) {
        self.stack.push(v);
    }
    fn pushi(&mut self, v: i64) {
        self.stack.push(Value::Int(v));
    }

    fn is_object_fun(&self, id: u32) -> bool {
        id < 0x800
    }

    fn call_function(&mut self, id: u32, event: i64, caller: Option<Value>, entry: bool) -> bool {
        let Some(f) = self.funcs.get(&id).cloned() else {
            self.warn(format!("呼叫不存在的函式 {id:#06x}"));
            return false;
        };
        let (oldstack, caller) = if entry {
            (0, caller.unwrap_or(Value::Int(0)))
        } else {
            let Some((save_sp, parent_caller)) = self.frames.last().map(|p| (p.save_sp, p.caller.clone())) else {
                self.warn(format!("函式 {id:#06x} 沒有呼叫端框架"));
                return false;
            };
            (self.stack.len().saturating_sub(save_sp), caller.unwrap_or(parent_caller))
        };
        let mut oldstack = oldstack;
        let mut num_args = f.num_args;
        if self.is_object_fun(id) {
            num_args = num_args.saturating_sub(1);
        }
        while num_args > oldstack {
            self.pushi(0);
            oldstack += 1;
        }
        let nlocals = f.num_args + f.num_vars;
        let mut locals = vec![Value::Undef; nlocals];
        for i in 0..num_args {
            let v = self.pop();
            let slot = num_args - i - 1;
            if slot < nlocals {
                locals[slot] = v;
            }
        }
        let save_sp = self.stack.len();
        self.frames.push(Frame { ip: f.code_off, f, locals, eventid: event, caller, save_sp, catch: None });
        true
    }

    fn return_from(&mut self, value: Option<Value>) {
        if let Some(fr) = self.frames.pop() {
            self.stack.truncate(fr.save_sp);
        }
        if let Some(v) = value {
            // 進入點的回傳值留在堆疊上，由 run() 取走。
            self.push(v);
        }
    }

    fn abort(&mut self, value: Value) {
        if let Some(fr) = self.frames.last() {
            self.last_abort = Some((fr.f.id, fr.ip.saturating_sub(1), value.clone()));
        }
        while let Some(fr) = self.frames.pop() {
            self.stack.truncate(fr.save_sp);
            if let Some(parent) = self.frames.last_mut() {
                if let Some(target) = parent.catch.take() {
                    parent.ip = target;
                    self.stack.push(value);
                    return;
                }
            }
        }
    }

    fn append_string(&mut self, s: &str) {
        self.string.get_or_insert_with(String::new).push_str(s);
    }

    /// `say`：把累積的字串依 `~` 分段，`*` 為額外的等待按鍵（Exult `say_string`）。
    fn say_string(&mut self) {
        let Some(text) = self.string.take() else { return };
        let mut rest = text.as_str();
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix('*') {
                self.say_queue.push_back(SayItem::Click);
                rest = r;
                continue;
            }
            match rest.find('~') {
                None => {
                    self.say_queue.push_back(SayItem::Text(rest.to_string()));
                    break;
                }
                Some(i) => {
                    self.say_queue.push_back(SayItem::Text(rest[..i].to_string()));
                    rest = &rest[i + 1..];
                    if let Some(r) = rest.strip_prefix('~') {
                        rest = r;
                    }
                }
            }
        }
    }

    // ---------- 主迴圈 ----------

    /// 執行到下一個需要輸入的地方。
    pub fn run(&mut self) -> Stop {
        let mut steps = 0u64;
        loop {
            if self.awaiting_choice {
                return Stop::Choice;
            }
            if self.awaiting_target {
                return Stop::Target;
            }
            if let Some(ask) = self.awaiting_number {
                return Stop::Number(ask);
            }
            if let Some(item) = self.say_queue.pop_front() {
                if let SayItem::Text(t) = item {
                    self.events.push(Event::Say(t));
                }
                return Stop::Click;
            }
            let Some(fr) = self.frames.last() else {
                return Stop::Done(self.stack.pop().unwrap_or(Value::Int(0)));
            };
            steps += 1;
            if steps > self.step_limit {
                return Stop::StepLimit;
            }
            let (ip, code_off, len, id) = (fr.ip, fr.f.code_off, fr.f.body.len(), fr.f.id);
            if ip >= len || ip < code_off {
                self.warn(format!("函式 {id:#06x} 跳到程式碼範圍外，中止"));
                self.abort(Value::Str("Out of bounds usecode execution!".into()));
                if self.frames.is_empty() {
                    return Stop::Aborted;
                }
                continue;
            }
            if let Step::Stop(s) = self.step() {
                return s;
            }
        }
    }

    fn step(&mut self) -> Step {
        let fi = self.frames.len() - 1;
        let f = self.frames[fi].f.clone();
        let code = &f.body;
        let mut ip = self.frames[fi].ip;
        let op = code[ip];
        ip += 1;

        macro_rules! need {
            ($n:expr) => {
                if ip + $n > code.len() {
                    self.warn(format!("函式 {:#06x}：運算元超出範圍（opcode {op:#04x}）", f.id));
                    self.abort(Value::Str("Out of bounds usecode execution!".into()));
                    return if self.frames.is_empty() { Step::Stop(Stop::Aborted) } else { Step::Continue };
                }
            };
        }
        macro_rules! u16op {
            () => {{
                need!(2);
                let v = u16::from_le_bytes([code[ip], code[ip + 1]]) as usize;
                ip += 2;
                v
            }};
        }
        macro_rules! i16op {
            () => {{
                need!(2);
                let v = i16::from_le_bytes([code[ip], code[ip + 1]]) as isize;
                ip += 2;
                v
            }};
        }
        macro_rules! jump {
            ($off:expr) => {
                ip = (ip as isize + $off) as usize
            };
        }
        macro_rules! save_ip {
            () => {
                self.frames[fi].ip = ip
            };
        }
        let nlocals = self.frames[fi].locals.len();

        match op {
            0x04 => {
                // converse
                let off = i16op!();
                self.found_answer = false;
                save_ip!();
                if self.answers.is_empty() {
                    jump!(off);
                    save_ip!();
                } else {
                    self.awaiting_choice = true;
                    return Step::Stop(Stop::Choice);
                }
                return Step::Continue;
            }
            0x05 => {
                let off = i16op!();
                if self.pop().is_false() {
                    jump!(off);
                }
            }
            0x06 => {
                let off = i16op!();
                jump!(off);
            }
            0x07 => {
                // cmps
                let mut cnt = u16op!() as i32;
                let off = i16op!();
                let mut matched = false;
                loop {
                    if matched || self.found_answer {
                        break;
                    }
                    let c = cnt;
                    cnt -= 1;
                    if c <= 0 {
                        break;
                    }
                    let s = self.pop();
                    if let (Some(a), Some(b)) = (s.as_str(), self.user_choice.as_deref()) {
                        if a == b {
                            matched = true;
                            self.found_answer = true;
                        }
                    }
                }
                loop {
                    let c = cnt;
                    cnt -= 1;
                    if c <= 0 {
                        break;
                    }
                    self.pop();
                }
                if !matched {
                    jump!(off);
                }
            }
            0x09 => {
                let b = self.pop();
                let a = self.pop();
                self.push(op_add(a, b));
            }
            0x0a => {
                let b = self.pop();
                let a = self.pop();
                self.push(op_arith(a, b, |x, y| x.wrapping_sub(y)));
            }
            0x0b => {
                let b = self.pop();
                let a = self.pop();
                self.push(op_arith(a, b, safe_div));
            }
            0x0c => {
                let b = self.pop();
                let a = self.pop();
                self.push(op_arith(a, b, |x, y| x.wrapping_mul(y)));
            }
            0x0d => {
                let b = self.pop();
                let a = self.pop();
                self.push(op_arith(a, b, safe_mod));
            }
            0x0e => {
                let a = self.pop();
                let b = self.pop();
                self.pushi((a.is_true() && b.is_true()) as i64);
            }
            0x0f => {
                let a = self.pop();
                let b = self.pop();
                self.pushi((a.is_true() || b.is_true()) as i64);
            }
            0x10 => {
                let a = self.pop();
                self.pushi(!a.is_true() as i64);
            }
            0x12 => {
                let off = u16op!();
                let v = self.pop();
                if off < nlocals {
                    self.frames[fi].locals[off] = v;
                } else {
                    self.warn(format!("函式 {:#06x}：區域變數 {off} 超出範圍", f.id));
                }
            }
            0x13 => self.pushi(1),
            0x14 => self.pushi(0),
            0x16 => {
                let s = self.popi();
                let a = self.popi();
                self.pushi((a > s) as i64);
            }
            0x17 => {
                let s = self.popi();
                let a = self.popi();
                self.pushi((a < s) as i64);
            }
            0x18 => {
                let s = self.popi();
                let a = self.popi();
                self.pushi((a >= s) as i64);
            }
            0x19 => {
                let s = self.popi();
                let a = self.popi();
                self.pushi((a <= s) as i64);
            }
            0x1a => {
                let a = self.pop();
                let b = self.pop();
                self.pushi(!values_eq(&a, &b) as i64);
            }
            0x22 => {
                let a = self.pop();
                let b = self.pop();
                self.pushi(values_eq(&a, &b) as i64);
            }
            0x1c => {
                let off = u16op!();
                match f.string_at(off) {
                    Some(s) => self.append_string(&s),
                    None => self.warn(format!("函式 {:#06x}：字串位移 {off} 超出資料區", f.id)),
                }
            }
            0x1d => {
                let off = u16op!();
                match f.string_at(off) {
                    Some(s) => self.push(Value::Str(s)),
                    None => {
                        self.warn(format!("函式 {:#06x}：字串位移 {off} 超出資料區", f.id));
                        self.pushi(0);
                    }
                }
            }
            0x1e => {
                // arrc
                let num = u16op!();
                let mut arr = vec![Value::Undef; num];
                let mut to = 0usize;
                for _ in 0..num {
                    let v = self.pop();
                    match v {
                        Value::Array(items) => {
                            if to + items.len() > arr.len() {
                                arr.resize(to + items.len(), Value::Undef);
                            }
                            for (k, it) in items.iter().enumerate() {
                                arr[to + k] = it.clone();
                            }
                            to += items.len();
                        }
                        v => {
                            if to >= arr.len() {
                                arr.push(v);
                            } else {
                                arr[to] = v;
                            }
                            to += 1;
                        }
                    }
                }
                if to < num {
                    arr.truncate(to);
                }
                self.push(Value::Array(arr));
            }
            0x1f => {
                let v = i16op!();
                self.pushi(v as i64);
            }
            0x21 => {
                let off = u16op!();
                if off < nlocals {
                    let v = self.frames[fi].locals[off].clone();
                    self.push(v);
                } else {
                    self.warn(format!("函式 {:#06x}：區域變數 {off} 超出範圍", f.id));
                    self.pushi(0);
                }
            }
            0x24 => {
                // call (extern)
                let off = u16op!();
                if off >= f.num_externs {
                    self.warn(format!("函式 {:#06x}：extern {off} 超出範圍", f.id));
                    save_ip!();
                    return Step::Continue;
                }
                let at = f.externs_off + 2 * off;
                let id = rd16(code, at).unwrap_or(0) as u32;
                save_ip!();
                let ev = self.frames[fi].eventid;
                self.call_function(id, ev, None, false);
                return Step::Continue;
            }
            0x47 => {
                // calle: 堆疊頂端是 caller item
                let item = self.pop();
                let id = u16op!() as u32;
                save_ip!();
                let ev = self.frames[fi].eventid;
                self.call_function(id, ev, Some(item), false);
                return Step::Continue;
            }
            0x52 => {
                // callo（原函式）：沒有原函式可呼叫，當作 calle。
                let item = self.pop();
                let id = u16op!() as u32;
                save_ip!();
                let ev = self.frames[fi].eventid;
                self.call_function(id, ev, Some(item), false);
                return Step::Continue;
            }
            0x53 | 0xd4 => {
                // callind / callindex
                let fun = self.pop().int() as u32;
                let item = self.pop();
                let numargs = if op == 0xd4 {
                    need!(1);
                    let n = code[ip] as usize;
                    ip += 1;
                    n
                } else {
                    0
                };
                save_ip!();
                let ev = self.frames[fi].eventid;
                // 間接呼叫：引數個數由呼叫端指定。
                let _ = numargs;
                self.call_function(fun, ev, Some(item), false);
                return Step::Continue;
            }
            0x25 | 0x2c => {
                save_ip!();
                self.return_from(None);
                return Step::Continue;
            }
            0x2d => {
                let v = self.pop();
                save_ip!();
                self.return_from(Some(v));
                return Step::Continue;
            }
            0x32 => {
                save_ip!();
                self.return_from(Some(Value::Int(0)));
                return Step::Continue;
            }
            0x26 => {
                // aidx
                let idx = self.popi() - 1;
                let off = u16op!();
                if off >= nlocals {
                    self.warn(format!("函式 {:#06x}：區域變數 {off} 超出範圍", f.id));
                    self.pushi(0);
                } else if idx < 0 {
                    self.pushi(0);
                } else {
                    let r = match &self.frames[fi].locals[off] {
                        Value::Array(a) => a.get(idx as usize).cloned().unwrap_or(Value::Int(0)),
                        v if idx == 0 => v.clone(),
                        _ => Value::Int(0),
                    };
                    self.push(r);
                }
            }
            0x46 => {
                // poparr
                let off = u16op!();
                let idx = (self.popi() as i16 as i64) - 1;
                let val = self.pop();
                if off >= nlocals {
                    self.warn(format!("函式 {:#06x}：區域變數 {off} 超出範圍", f.id));
                } else if idx >= 0 {
                    let arr = &mut self.frames[fi].locals[off];
                    let size = arr.array_len();
                    if (idx as usize) >= size {
                        // resize：非陣列者先變成以原值填滿的陣列
                        let n = idx as usize + 1;
                        *arr = match std::mem::replace(arr, Value::Undef) {
                            Value::Array(mut a) => {
                                a.resize(n, Value::Undef);
                                Value::Array(a)
                            }
                            other => Value::Array(vec![other; n]),
                        };
                    }
                    if let Value::Array(a) = arr {
                        a[idx as usize] = val;
                    }
                }
            }
            0x2e => {
                // loop 的第一個位元組
                let next = code.get(ip).copied().unwrap_or(0) & 0x7f;
                if next != 0x02 && next != 0x5c && next != 0x5f {
                    self.warn(format!("函式 {:#06x}：loop 後面不是 looptop", f.id));
                } else {
                    self.initializing_loop = true;
                }
            }
            0x02 => {
                let l1 = u16op!();
                let l2 = u16op!();
                let l3 = u16op!();
                let l4 = u16op!();
                let off = i16op!();
                if l1 >= nlocals || l2 >= nlocals || l3 >= nlocals || l4 >= nlocals {
                    self.warn(format!("函式 {:#06x}：loop 變數超出範圍", f.id));
                    save_ip!();
                    return Step::Continue;
                }
                let init = self.initializing_loop;
                let locals = &mut self.frames[fi].locals;
                if init && matches!(locals[l4], Value::Undef) {
                    self.initializing_loop = false;
                    jump!(off);
                    save_ip!();
                    return Step::Continue;
                }
                let arr = locals[l4].clone();
                let mut next = locals[l1].int();
                if init {
                    self.initializing_loop = false;
                    let cnt = if matches!(arr, Value::Array(_)) { arr.array_len() } else { 1 };
                    locals[l2] = Value::Int(cnt as i64);
                    locals[l1] = Value::Int(0);
                    next = 0;
                }
                let cnt = if matches!(arr, Value::Array(_)) { arr.array_len() } else { 1 } as i64;
                if cnt != locals[l2].int() {
                    // 迴圈中陣列大小改變：修正總數與目前位置（Exult 的小幅修正）。
                    let old = locals[l2].int();
                    locals[l2] = Value::Int(cnt);
                    let cur = if matches!(arr, Value::Array(_)) { arr.elem((next - 1).max(0) as usize) } else { arr.clone() };
                    if !values_eq(&cur, &locals[l3]) {
                        if cnt > old {
                            next += 1;
                        } else {
                            next -= 1;
                        }
                    }
                }
                if next >= locals[l2].int() {
                    jump!(off);
                } else {
                    locals[l3] = if matches!(arr, Value::Array(_)) { arr.elem(next as usize) } else { arr };
                    locals[l1] = Value::Int(next + 1);
                }
            }
            0x2f => {
                // addsv
                let off = u16op!();
                if off >= nlocals {
                    self.warn(format!("函式 {:#06x}：區域變數 {off} 超出範圍", f.id));
                } else {
                    let v = self.frames[fi].locals[off].clone();
                    match v.as_str() {
                        Some(s) => self.append_string(s),
                        None => {
                            if v.int() >= 0 {
                                self.append_string(&v.int().to_string());
                            }
                        }
                    }
                }
            }
            0x30 => {
                let arr = self.pop();
                let val = self.pop().elem0();
                self.pushi(arr.find(&val).is_some() as i64);
            }
            0x31 => {
                // default（converse 的預設分支）
                ip += 2;
                let off = i16op!();
                if !self.found_answer {
                    self.found_answer = true;
                } else {
                    jump!(off);
                }
            }
            0x33 => {
                save_ip!();
                // 先把 ip 存好再排入台詞，下次 run() 才會依序輸出。
                self.say_string();
                return Step::Continue;
            }
            0x38 | 0x39 => {
                let id = u16op!();
                need!(1);
                let argc = code[ip] as usize;
                ip += 1;
                save_ip!();
                let r = self.call_intrinsic(id, argc);
                if op == 0x38 {
                    self.push(r);
                }
                if self.awaiting_choice {
                    return Step::Stop(Stop::Choice);
                }
                if self.awaiting_target {
                    return Step::Stop(Stop::Target);
                }
                if let Some(ask) = self.awaiting_number {
                    return Step::Stop(Stop::Number(ask));
                }
                return Step::Continue;
            }
            0x3e => {
                let c = self.frames[fi].caller.clone();
                self.push(c);
            }
            0x3f | 0xbf => {
                let v = if op == 0xbf { self.pop() } else { Value::Str("abort executed".into()) };
                save_ip!();
                self.abort(v);
                if self.frames.is_empty() {
                    return Step::Stop(Stop::Aborted);
                }
                return Step::Continue;
            }
            0x61 => {
                let off = i16op!();
                self.frames[fi].catch = Some((ip as isize + off) as usize);
            }
            0x62 => self.frames[fi].catch = None,
            0x40 => self.found_answer = true,
            0x42 | 0xc2 => {
                let n = if op == 0xc2 { self.popi() as usize } else { u16op!() };
                self.pushi(self.flag(n) as i64);
            }
            0x43 | 0xc3 => {
                let n = if op == 0xc3 { self.popi() as usize } else { u16op!() };
                let v = self.popi() != 0;
                self.set_flag(n, v);
            }
            0x44 => {
                need!(1);
                let b = code[ip];
                ip += 1;
                self.pushi(b as i64);
            }
            0x48 => {
                let e = self.frames[fi].eventid;
                self.pushi(e);
            }
            0x4b => {
                let v = self.popi();
                self.frames[fi].eventid = v;
            }
            0x4a => {
                // arra
                let val = self.pop();
                let arr = self.pop();
                let mut a = match arr {
                    Value::Array(a) => a,
                    other => vec![other],
                };
                match val {
                    Value::Array(b) => a.extend(b),
                    v => a.push(v),
                }
                self.push(Value::Array(a));
            }
            0x4c => {
                let _ = u16op!();
            }
            0x4d => {
                let _ = u16op!();
                let _ = u16op!();
            }
            0x50 => {
                let off = i16op!();
                let v = if off < 0 { self.statics.get((-off) as usize).cloned() } else { self.fn_statics.get(&f.id).and_then(|s| s.get(off as usize)).cloned() };
                self.push(v.unwrap_or(Value::Int(0)));
            }
            0x51 => {
                let off = i16op!();
                let v = self.pop();
                if off < 0 {
                    let i = (-off) as usize;
                    if i >= self.statics.len() {
                        self.statics.resize(i + 1, Value::Undef);
                    }
                    self.statics[i] = v;
                } else {
                    let s = self.fn_statics.entry(f.id).or_default();
                    if off as usize >= s.len() {
                        s.resize(off as usize + 1, Value::Undef);
                    }
                    s[off as usize] = v;
                }
            }
            0x60 => {
                let c = self.user_choice.clone().unwrap_or_default();
                self.push(Value::Str(c));
            }
            _ => {
                self.warn(format!("函式 {:#06x}：不支援的 opcode {op:#04x}（位移 {:#x}），中止", f.id, ip - 1));
                save_ip!();
                self.abort(Value::Str("unsupported opcode".into()));
                return if self.frames.is_empty() { Step::Stop(Stop::Aborted) } else { Step::Continue };
            }
        }
        self.frames[fi].ip = ip;
        Step::Continue
    }
}

enum Step {
    Continue,
    Stop(Stop),
}

// ---------- intrinsic ----------

impl Vm {
    /// 把 usecode 的物件／NPC 參考解成 NPC 編號（Exult `get_item`）。
    fn npc_of(&self, v: &Value) -> Option<usize> {
        let e = v.elem0();
        match e {
            Value::Ptr(n) => Some(n as usize).filter(|&n| n < self.npcs.len()),
            Value::Int(0) | Value::Undef => None,
            Value::Int(-356) => (!self.npcs.is_empty()).then_some(0),
            Value::Int(x) if x < 0 && (-x) < self.npcs.len() as i64 => Some((-x) as usize),
            Value::Int(x) if (0..0x400).contains(&x) && !matches!(v, Value::Array(_)) => {
                // 特例：值等於呼叫者外形時，指呼叫者本身。
                match self.frames.last().map(|f| &f.caller) {
                    Some(Value::Ptr(n)) if self.npcs.get(*n as usize).is_some_and(|i| i.shape == x) => Some(*n as usize),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// 載入世界物件快照。
    pub fn load_objects(&mut self, objs: Vec<WorldObj>) {
        self.objs = objs;
        self.last_created = None;
    }

    /// 世界物件在 usecode 裡的參考值。
    pub fn obj_ref(index: usize) -> Value {
        Value::Ptr(OBJ_BASE + index as i32)
    }

    fn obj_of(&self, v: &Value) -> Option<usize> {
        match v.elem0() {
            Value::Ptr(n) if n >= OBJ_BASE => Some((n - OBJ_BASE) as usize).filter(|&i| i < self.objs.len()),
            _ => None,
        }
    }

    /// 引數若是 `[x, y, z]` 就是位置，否則取物件／NPC 的位置。
    fn pos_of(&self, v: &Value) -> Option<(i64, i64, i64)> {
        if let Value::Array(a) = v {
            if a.len() >= 2 && a.iter().all(|x| matches!(x, Value::Int(_))) {
                return Some((a[0].int(), a[1].int(), a.get(2).map_or(0, |z| z.int())));
            }
        }
        if let Some(i) = self.obj_of(v) {
            return Some(self.objs[i].pos);
        }
        self.npc_of(v).map(|n| self.npcs[n].pos)
    }

    /// 在 `center` 附近 `dist` 格內找 `shape`（-359 = 任何）的世界物件與 NPC，由近到遠。
    fn find_near(&self, center: (i64, i64, i64), shape: i64, dist: i64, include_npcs: bool) -> Vec<Value> {
        let cheb = |p: (i64, i64, i64)| (p.0 - center.0).abs().max((p.1 - center.1).abs());
        let mut found: Vec<(i64, Value)> = Vec::new();
        for (i, o) in self.objs.iter().enumerate() {
            if o.removed || (o.created && !o.placed) || (shape >= 0 && o.shape as i64 != shape) {
                continue;
            }
            let d = cheb(o.pos);
            if d <= dist {
                found.push((d, Value::Ptr(OBJ_BASE + i as i32)));
            }
        }
        if include_npcs {
            for (n, info) in self.npcs.iter().enumerate() {
                if info.shape == 0 || (shape >= 0 && info.shape != shape) || info.pos == (0, 0, 0) {
                    continue;
                }
                let d = cheb(info.pos);
                if d <= dist {
                    found.push((d, Value::Ptr(n as i32)));
                }
            }
        }
        found.sort_by_key(|(d, _)| *d);
        found.into_iter().map(|(_, v)| v).collect()
    }

    /// 在 `target` 頭上浮出一句話（用 script 播，不打斷其他 script）。
    pub fn say_script(target: ScriptTarget, text: String) -> Event {
        Event::Script { target, ops: vec![Cell::Int(0x23), Cell::Int(0x52), Cell::Str(text)], delay: 1 }
    }

    fn path_run(&mut self, npc: usize, to: (i64, i64, i64), func: i64, item: &Value, event: i64, always: bool) -> Value {
        // Exult 的權宜：蛇島鐵娘子（0x60a）就在旁邊時不必走，否則會一直重來。
        let at = self.npcs.get(npc).map_or((0, 0, 0), |n| n.pos);
        if self.game == GameKind::SerpentIsle && func == 0x60a && (at.0 - to.0).abs().max((at.1 - to.1).abs()) <= 1 {
            return Value::Int(1);
        }
        let run = self.script_target(item).map(|t| (func.clamp(0, 0xffff) as u16, t, event));
        self.events.push(Event::PathRun { npc, to, run, always });
        // 走不走得到要到遊戲端尋路才知道：先回成功，走不到時呼叫失敗函式。
        Value::Int(1)
    }

    fn script_target(&self, v: &Value) -> Option<ScriptTarget> {
        self.obj_of(v).map(ScriptTarget::Obj).or_else(|| self.npc_of(v).map(ScriptTarget::Npc))
    }

    /// 把累積的 script 事件一口氣套到快照物件上（不看過程時用；NPC 的只保留說話）。
    pub fn finish_scripts(&mut self) {
        let events = std::mem::take(&mut self.events);
        for e in events {
            match e {
                Event::Script { target: ScriptTarget::Obj(i), ops, .. } => self.finish_script(i, ops),
                e => self.events.push(e),
            }
        }
    }

    /// 立刻跑完一個作用在快照物件 `i` 上的 script。
    pub fn finish_script(&mut self, i: usize, ops: Vec<Cell>) {
        if let Some(o) = self.objs.get_mut(i) {
            Script::new(ops).finish(&mut SnapshotObject(o));
        }
    }

    fn name_of(&self, v: &Value) -> Option<String> {
        self.npc_of(v).map(|n| self.npcs[n].name.clone())
    }

    fn call_intrinsic(&mut self, id: usize, argc: usize) -> Value {
        // parms[i] 是第 i 次 pop 的值，即第 i 個引數。
        let parms: Vec<Value> = (0..argc).map(|_| self.pop()).collect();
        let p = |i: usize| parms.get(i).cloned().unwrap_or(Value::Int(0));
        let name = self.game.intrinsic_name(id).unwrap_or("UNKNOWN");
        if self.trace {
            eprintln!("  [intrinsic {name}({:?})]", parms);
        }
        match name {
            "get_random" => {
                let n = p(0).int();
                Value::Int(if n == 0 { 0 } else { 1 + self.rand(n) })
            }
            "die_roll" => {
                let (mut lo, mut hi) = (p(0).int(), p(1).int());
                if lo > hi {
                    std::mem::swap(&mut lo, &mut hi);
                }
                Value::Int(lo + self.rand(hi - lo + 1))
            }
            "show_npc_face" | "show_npc_face0" | "show_npc_face1" => {
                let arg = p(0);
                let shape = match arg.elem0() {
                    Value::Int(v) => {
                        let s = v.abs();
                        if s == 356 {
                            0
                        } else {
                            s
                        }
                    }
                    other => self.npc_of(&other).map_or(-1, |n| n as i64),
                };
                if shape >= 0 {
                    if self.game == GameKind::BlackGate {
                        if let Some(n) = self.npc_of(&arg) {
                            self.npcs[n].flags |= 1 << FLAG_MET;
                        }
                    }
                    self.events.push(Event::Face { shape, frame: p(1).int() });
                }
                Value::Undef
            }
            "remove_npc_face" | "remove_npc_face0" | "remove_npc_face1" => {
                let shape = match p(0).elem0() {
                    Value::Int(v) => v.abs(),
                    other => self.npc_of(&other).map_or(-1, |n| n as i64),
                };
                self.events.push(Event::RemoveFace { shape });
                Value::Undef
            }
            "add_answer" => {
                let items = match p(0) {
                    Value::Array(a) => a,
                    v => vec![v],
                };
                for it in items {
                    if let Some(s) = it.as_str().filter(|s| !s.is_empty() || matches!(it, Value::Str(_))) {
                        let s = s.to_string();
                        self.answers.retain(|a| *a != s);
                        self.answers.push(s);
                    }
                }
                Value::Undef
            }
            "remove_answer" => {
                let items = match p(0) {
                    Value::Array(a) => a,
                    v => vec![v],
                };
                for it in items {
                    if let Some(s) = it.as_str() {
                        if let Some(i) = self.answers.iter().position(|a| a == s) {
                            self.answers.remove(i);
                        }
                    }
                }
                Value::Undef
            }
            "push_answers" => {
                self.answer_stack.push(std::mem::take(&mut self.answers));
                Value::Undef
            }
            "pop_answers" => {
                self.answers = self.answer_stack.pop().unwrap_or_default();
                Value::Undef
            }
            "clear_answers" => {
                self.answers.clear();
                Value::Undef
            }
            "get_npc_name" => match p(0) {
                Value::Array(a) if !a.is_empty() => Value::Array(a.iter().filter_map(|v| self.name_of(v)).map(Value::Str).collect()),
                v => Value::Str(self.name_of(&v).unwrap_or_else(|| "??name??".into())),
            },
            "get_npc_number" => match self.npc_of(&p(0)) {
                Some(0) => Value::Int(-356),
                Some(n) => Value::Int(-(n as i64)),
                None => Value::Int(0),
            },
            "get_npc_object" => match p(0) {
                Value::Array(a) => Value::Array(a.iter().map(|v| self.npc_of(v).map_or(Value::Int(0), |n| Value::Ptr(n as i32))).collect()),
                v => self.npc_of(&v).map_or(Value::Int(0), |n| Value::Ptr(n as i32)),
            },
            "get_avatar_ref" => Value::Ptr(0),
            "is_npc" => Value::Int(self.npc_of(&p(0)).is_some() as i64),
            "is_dead" => Value::Int(self.npc_of(&p(0)).is_some_and(|n| self.npcs[n].flags & (1 << 4) != 0) as i64),
            "get_array_size" => Value::Int(match p(0) {
                Value::Array(a) => a.len() as i64,
                _ => 1,
            }),
            "game_hour" => Value::Int(self.hour),
            "game_minute" => Value::Int(self.minute),
            "part_of_day" => Value::Int(self.hour / 3),
            "get_item_flag" => {
                let f = p(1).int();
                Value::Int(self.npc_of(&p(0)).is_some_and(|n| (0..64).contains(&f) && self.npcs[n].flags >> f & 1 != 0) as i64)
            }
            "set_item_flag" | "clear_item_flag" => {
                let f = p(1).int();
                if let (Some(n), true) = (self.npc_of(&p(0)), (0..64).contains(&f)) {
                    if name == "set_item_flag" {
                        self.npcs[n].flags |= 1 << f;
                    } else {
                        self.npcs[n].flags &= !(1 << f);
                    }
                }
                Value::Undef
            }
            "get_npc_prop" => match self.npc_of(&p(0)) {
                Some(n) => Value::Int(self.npcs[n].props.get(p(1).int() as usize).copied().unwrap_or(0)),
                None => Value::Int(0),
            },
            "set_npc_prop" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let i = p(1).int() as usize;
                    if let Some(slot) = self.npcs[n].props.get_mut(i) {
                        *slot += p(2).int();
                    }
                }
                Value::Undef
            }
            "get_item_shape" => match self.obj_of(&p(0)) {
                Some(i) => Value::Int(self.objs[i].shape as i64),
                None => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].shape)),
            },
            "get_item_frame" => Value::Int(self.obj_of(&p(0)).map_or(0, |i| self.objs[i].frame as i64)),
            "get_item_quality" => Value::Int(self.obj_of(&p(0)).map_or(0, |i| self.objs[i].quality as i64)),
            "get_item_quantity" => Value::Int(self.obj_of(&p(0)).map_or(0, |i| match self.entry_of(i).copied() {
                Some(e) if e.0 == crate::state::KEY_SHAPE => 1,
                Some(e) => e.2 as i64,
                // 世界物件：數量類的 quality 位元組是數量，其他就是一件。
                None if self.stacks.is_empty() || self.stacks.contains(&self.objs[i].shape) => self.objs[i].quality as i64,
                None => 1,
            })),
            "set_item_shape" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    let shape = p(1).int().clamp(0, 0x3ff) as u16;
                    self.objs[i].shape = shape;
                    if let Some(e) = self.entry_of(i) {
                        e.0 = shape;
                    }
                }
                Value::Int(1)
            }
            "set_item_frame" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    let frame = p(1).int().clamp(0, 255) as u8;
                    self.objs[i].frame = frame;
                    if let Some(e) = self.entry_of(i) {
                        e.1 = frame;
                    }
                }
                Value::Int(1)
            }
            "set_item_quality" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    let q = p(1).int().clamp(0, 255) as u8;
                    self.objs[i].quality = q;
                    if let Some(e) = self.entry_of(i) {
                        if e.0 == crate::state::KEY_SHAPE {
                            e.2 = q.max(1) as u16;
                        } else {
                            e.3 = q;
                        }
                    }
                }
                Value::Int(1)
            }
            "set_item_quantity" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    let n = p(1).int().clamp(0, 255) as u8;
                    match self.entry_of(i) {
                        // 鑰匙的那個欄位是編號，不是數量。
                        Some(e) if e.0 == crate::state::KEY_SHAPE => {}
                        Some(e) => e.2 = n as u16,
                        None => self.objs[i].quality = n,
                    }
                }
                Value::Int(1)
            }
            "get_lift" => Value::Int(self.pos_of(&p(0)).map_or(0, |p| p.2)),
            "find_direction" | "direction_from" => match (self.pos_of(&p(0)), self.pos_of(&p(1))) {
                (Some(a), Some(b)) => {
                    // 0 北、1 東北、2 東、3 東南、4 南、5 西南、6 西、7 西北。
                    let (dx, dy) = ((b.0 - a.0) as f64, (a.1 - b.1) as f64);
                    let ang = dy.atan2(dx).to_degrees(); // 東 = 0°，北 = 90°
                    let oct = (((90.0 - ang) / 45.0).round() as i64).rem_euclid(8);
                    Value::Int(oct)
                }
                _ => Value::Int(0),
            },
            "get_distance" => match (self.pos_of(&p(0)), self.pos_of(&p(1))) {
                (Some(a), Some(b)) => Value::Int((a.0 - b.0).abs().max((a.1 - b.1).abs())),
                _ => Value::Int(0),
            },
            "move_object" => {
                // 整隊要先判斷：怪物登記後 `npc_of(-357)` 可能是某隻怪物。
                if let Some(to) = self.pos_of(&p(1)) {
                    if p(0).elem0() == Value::Int(-357) {
                        for n in std::iter::once(0).chain(self.party_list()) {
                            if let Some(info) = self.npcs.get_mut(n) {
                                info.pos = to;
                            }
                        }
                        self.events.push(Event::MoveParty { to });
                    } else if let Some(i) = self.obj_of(&p(0)) {
                        self.objs[i].pos = to;
                    } else if let Some(n) = self.npc_of(&p(0)) {
                        self.npcs[n].pos = to;
                        self.events.push(Event::MoveNpc { npc: n, to });
                    }
                }
                Value::Int(1)
            }
            "path_run_usecode" => {
                // (座標, 函式, 對象, 事件)：主角走過去。
                let Some(to) = self.pos_of(&p(0)) else { return Value::Int(0) };
                self.path_run(0, to, p(1).elem0().int(), &p(2), p(3).int(), false)
            }
            "si_path_run_usecode" => {
                // (NPC, 座標, 事件, 對象, 函式, 走不到也呼叫)。
                let (Some(npc), Some(to)) = (self.npc_of(&p(0)), self.pos_of(&p(1))) else { return Value::Undef };
                self.path_run(npc, to, p(4).elem0().int(), &p(3), p(2).int(), parms.len() > 5 && p(5).int() != 0);
                Value::Undef
            }
            "set_path_failure" => {
                if let Some(target) = self.script_target(&p(1)) {
                    self.events.push(Event::PathFail { run: (p(0).int().clamp(0, 0xffff) as u16, target, p(2).int()) });
                }
                Value::Undef
            }
            "sprite_effect" => {
                // (特效, tx, ty, dx, dy, 影格, 次數)
                let sprite = crate::effects::Sprite {
                    num: p(0).int().clamp(0, 0xffff) as u16,
                    at: (p(1).int() as i32, p(2).int() as i32, 0),
                    follow: None,
                    off: (0, 0),
                    delta: (p(3).int() as i32, p(4).int() as i32),
                    frame: p(5).int(),
                    reps: p(6).int(),
                    age: 0,
                };
                self.events.push(Event::Sprite { sprite, on: None });
                Value::Undef
            }
            "obj_sprite_effect" => {
                // (對象, 特效, -x 位移, -y 位移, dx, dy, 影格, 次數)
                if let Some(on) = self.script_target(&p(0)) {
                    let sprite = crate::effects::Sprite {
                        num: p(1).int().clamp(0, 0xffff) as u16,
                        at: (0, 0, 0),
                        follow: None,
                        off: (-p(2).int() as i32, -p(3).int() as i32),
                        delta: (p(4).int() as i32, p(5).int() as i32),
                        frame: p(6).int(),
                        reps: p(7).int(),
                        age: 0,
                    };
                    self.events.push(Event::Sprite { sprite, on: Some(on) });
                }
                Value::Undef
            }
            "lightning" => {
                self.events.push(Event::Lightning);
                Value::Undef
            }
            "earthquake" => {
                self.events.push(Event::Quake { len: p(0).int() });
                Value::Undef
            }
            "remove_npc" => {
                // Exult：改成等待、從地圖上拿掉（之後 `move_object` 可以放回來）。
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    self.npcs[n].schedule = 15;
                    self.npcs[n].pos = crate::state::LIMBO;
                    self.events.push(Event::Remove { npc: n });
                }
                Value::Undef
            }
            "set_new_schedules" => {
                let Some(n) = self.npc_of(&p(0)) else { return Value::Undef };
                let list = |v: Value| match v {
                    Value::Array(a) => a.iter().map(Value::int).collect::<Vec<_>>(),
                    v => vec![v.int()],
                };
                let (times, kinds, at) = (list(p(1)), list(p(2)), list(p(3)));
                // 第五個參數非 0 時座標是 (x, y, z) 三個一組。
                let step = if parms.len() > 4 && p(4).int() != 0 { 3 } else { 2 };
                let entries = times
                    .iter()
                    .zip(&kinds)
                    .zip(at.chunks(step))
                    .filter(|(_, c)| c.len() == step)
                    .map(|((&t, &k), c)| (t.clamp(0, 7) as u8, k.clamp(0, 255) as u8, c[0].clamp(0, 3071) as u16, c[1].clamp(0, 3071) as u16))
                    .collect();
                self.events.push(Event::Reschedule { npc: n, entries });
                Value::Undef
            }
            "run_schedule" => {
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    self.events.push(Event::RunSchedule { npc: n });
                }
                Value::Undef
            }
            "remove_item" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    self.objs[i].removed = true;
                    if let Some((owner, at)) = self.transient.get(&i).copied() {
                        if let Some(it) = self.list_mut_of(owner).and_then(|l| l.get_mut(at)) {
                            it.2 = 0;
                        }
                    }
                }
                Value::Int(1)
            }
            "create_new_object" | "create_new_object2" => {
                let shape = p(0).int().clamp(0, 0x3ff) as u16;
                self.objs.push(WorldObj { shape, frame: 0, quality: 0, pos: (0, 0, 0), removed: false, created: true, placed: false });
                let i = self.objs.len() - 1;
                self.last_created = Some(i);
                Value::Ptr(OBJ_BASE + i as i32)
            }
            "set_last_created" => {
                self.last_created = self.obj_of(&p(0));
                Value::Int(1)
            }
            "update_last_created" => match (self.last_created, self.pos_of(&p(0))) {
                (Some(i), Some(pos)) => {
                    self.objs[i].pos = pos;
                    self.objs[i].placed = true;
                    Value::Int(1)
                }
                _ => Value::Int(0),
            },
            "give_last_created" => {
                // 放進 NPC 或容器：世界裡不再出現。
                if let Some(i) = self.last_created {
                    let o = &self.objs[i];
                    let (shape, frame, quality, gone) = (o.shape as i64, o.frame as i64, o.quality as i64, o.removed);
                    let owner = self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err));
                    if let (Some(list), false) = (owner.and_then(|w| self.list_mut_of(w)), gone) {
                        add_items(list, 1, shape, frame, quality);
                    }
                    self.objs[i].removed = true;
                }
                Value::Int(1)
            }
            "get_schedule_type" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].schedule)),
            "set_schedule_type" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let kind = p(1).int().clamp(0, 255);
                    self.npcs[n].schedule = kind;
                    self.events.push(Event::Schedule { npc: n, kind: kind as u8 });
                }
                Value::Undef
            }
            "get_alignment" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].alignment)),
            "set_alignment" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let value = p(1).int().clamp(0, 3);
                    self.npcs[n].alignment = value;
                    self.events.push(Event::Alignment { npc: n, value: value as u8 });
                }
                Value::Undef
            }
            "get_party_list" => {
                let mut v = vec![Value::Ptr(0)];
                v.extend(self.party_list().into_iter().map(|n| Value::Ptr(n as i32)));
                Value::Array(v)
            }
            "add_to_party" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].flags |= 1 << FLAG_IN_PARTY;
                }
                Value::Undef
            }
            "remove_from_party" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].flags &= !(1 << FLAG_IN_PARTY);
                }
                Value::Undef
            }
            "item_say" => {
                if let Some(t) = p(1).as_str().map(str::to_string) {
                    if let Some(i) = self.obj_of(&p(0)) {
                        self.events.push(Self::say_script(ScriptTarget::Obj(i), t));
                    } else if let Some(n) = self.npc_of(&p(0)) {
                        self.events.push(Event::Bark { npc: n as i32, text: t });
                    }
                }
                Value::Undef
            }
            "error_message" => {
                if let Some(t) = p(0).as_str() {
                    self.events.push(Event::Message(t.to_string()));
                }
                Value::Undef
            }
            "display_runes" => {
                self.show_sign(p(0).int(), &p(1));
                Value::Undef
            }
            "input_numeric_value" => {
                // (最小, 最大, 每格, 預設)
                let ask = NumberAsk { min: p(0).int(), max: p(1).int(), step: p(2).int().max(1), default: p(3).int() };
                self.awaiting_number = Some(NumberAsk { default: ask.clamp(ask.default), ..ask });
                Value::Undef
            }
            "select_from_menu" | "select_from_menu2" => {
                if self.answers.is_empty() {
                    return Value::Int(0);
                }
                self.menu = Some(name == "select_from_menu2");
                self.awaiting_choice = true;
                Value::Undef
            }
            "npc_nearby" | "npc_nearby2" => {
                // 假設在畫面內；已死、睡著或麻痺的 NPC 不算（Exult `can_act`）。
                Value::Int(self.npc_of(&p(0)).is_some_and(|n| self.npcs[n].flags & ((1 << 4) | (1 << 1) | (1 << 7)) == 0) as i64)
            }
            "get_npc_id" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].ident)),
            "set_npc_id" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].ident = p(1).int();
                }
                Value::Undef
            }
            "get_object_position" => {
                let (x, y, z) = self.pos_of(&p(0)).unwrap_or((0, 0, 0));
                Value::Array(vec![Value::Int(x), Value::Int(y), Value::Int(z)])
            }
            "get_timer" => {
                let now = self.day * 24 + self.hour;
                match self.timers.get(&p(0).int()) {
                    Some(&t) if t > 0 => Value::Int(now - t),
                    _ => Value::Int(self.rand(13)),
                }
            }
            "set_timer" => {
                let now = self.day * 24 + self.hour;
                self.timers.insert(p(0).int(), now.max(1));
                Value::Undef
            }
            "get_party_list2" => {
                let mut v = vec![Value::Ptr(0)];
                v.extend(self.party_list().into_iter().map(|n| Value::Ptr(n as i32)));
                Value::Array(v)
            }
            "find_nearby" => {
                let Some(c) = self.pos_of(&p(0)) else { return Value::Array(vec![]) };
                let (shape, mask) = (p(1).int(), p(3).int());
                let mut found = self.find_near(c, shape, p(2).int(), mask & 0x10 == 0 || shape == -359);
                // Exult 的遮罩：4 只要 NPC（指定了 shape 時單獨的 4 不算）、8 只要活著的 NPC。
                if mask & 8 != 0 || (mask & 4 != 0 && (shape <= 0 || mask != 4)) {
                    found.retain(|v| matches!(v, Value::Ptr(p) if *p < OBJ_BASE));
                }
                Value::Array(found)
            }
            "find_nearest" => {
                let Some(c) = self.pos_of(&p(0)) else { return Value::Int(0) };
                self.find_near(c, p(1).int(), p(2).int(), false).into_iter().next().unwrap_or(Value::Int(0))
            }
            "find_nearby_avatar" => {
                let c = self.npcs.first().map_or((0, 0, 0), |a| a.pos);
                Value::Array(self.find_near(c, p(0).int(), 24, false))
            }
            // find_object(容器／-357 全隊／座標／-359 附近, shape, quality, frame) → 一件物品或 0。
            "find_object" => self.find_object(&p(0), p(1).int(), p(2).int(), p(3).int()),
            "get_cont_items" => {
                // 只支援 NPC／主角與容器的物品；物品以暫存物件回傳，改動經 `transient` 寫回清單。
                let owner = self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err));
                Value::Array(owner.map_or_else(Vec::new, |o| self.items_of(o, p(1).int(), p(3).int(), p(2).int())))
            }
            "execute_usecode_array" | "delayed_execute_usecode_array" => {
                let delayed = name == "delayed_execute_usecode_array";
                if let Value::Array(ops) = p(1) {
                    // 黑門的 0x6f7 會無限重排自己（Exult 同樣擋掉）。
                    let looping = delayed && self.game == GameKind::BlackGate && ops.len() == 3 && ops[2].int() == 0x6f7 && self.frames.last().is_some_and(|f| f.eventid == 2);
                    if !looping {
                        if let Some(target) = self.script_target(&p(0)) {
                            let ops = ops
                                .iter()
                                .map(|v| match v {
                                    Value::Str(t) => Cell::Str(t.to_string()),
                                    v => Cell::Int(v.int()),
                                })
                                .collect();
                            let delay = if delayed { p(2).int().clamp(0, 100_000) as u64 } else { 1 };
                            self.events.push(Event::Script { target, ops, delay: delay.max(1) });
                        }
                    }
                }
                Value::Int(1)
            }
            "summon" => {
                let shape = p(0).int().clamp(0, 0x3ff) as u16;
                if shape > 0 {
                    let caster = self.frames.last().and_then(|f| match f.caller.elem0() {
                        Value::Ptr(n) if n >= 0 && (n as usize) < self.npcs.len() => Some(n as usize),
                        _ => None,
                    });
                    self.events.push(Event::Summon { shape, caster });
                }
                Value::Int(1)
            }
            "fade_palette" => {
                self.events.push(Event::Fade { out: p(2).int() == 0, cycles: p(0).int() });
                Value::Int(1)
            }
            "nap_time" => {
                if let Some(o) = self.obj_of(&p(0)).map(|i| &self.objs[i]) {
                    let e = Event::Nap { shape: o.shape, frame: o.frame, pos: o.pos };
                    self.events.push(e);
                }
                Value::Undef
            }
            // 時間單位是 1/25 分鐘（Exult `ticks_per_minute`）。
            "advance_time" => {
                self.events.push(Event::AdvanceTime { minutes: p(0).int() / 25 });
                Value::Undef
            }
            // 睡覺用的淡出淡入，附帶音樂。
            "fade_palette_sleep" => {
                let out = p(2).int() == 0;
                self.music = Some((if out { 33 } else { 31 }, false));
                self.events.push(Event::Fade { out, cycles: p(0).int() });
                Value::Int(1)
            }
            "in_combat" => Value::Int(self.in_combat as i64),
            "restart_game" => {
                self.events.push(Event::Restart);
                Value::Undef
            }
            "kill_npc" => {
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n > 0 && !self.dead(n)) {
                    self.npcs[n].flags |= 1 << FLAG_DEAD;
                    self.events.push(Event::Kill { npc: n });
                }
                Value::Undef
            }
            "resurrect" => match self.body_owner(&p(0)) {
                Some(n) => {
                    let body = self.obj_of(&p(0));
                    self.revive(n, body)
                }
                None => Value::Int(0),
            },
            "resurrect_npc" => match self.npc_of(&p(0)).filter(|&n| self.dead(n)) {
                Some(n) => self.revive(n, None),
                None => Value::Int(0),
            },
            "get_body_npc" => Value::Int(self.body_owner(&p(0)).map_or(0, |n| -(n as i64))),
            "get_dead_party" => Value::Array((0..self.objs.len()).map(Self::obj_ref).filter(|b| self.body_owner(b).is_some_and(|n| self.npcs[n].flags >> FLAG_IN_PARTY & 1 != 0)).collect()),
            "halt_scheduled" => {
                if let Some(t) = self.script_target(&p(0)) {
                    self.events.push(Event::HaltScripts(t));
                }
                Value::Int(1)
            }
            "init_conversation" => {
                self.events.push(Event::RemoveFace { shape: -1 });
                Value::Undef
            }
            // 與畫面、音效、移動、日程排程相關：對話流程不需要，安靜地忽略。
            "clear_item_say"
            | "set_conversation_slot"
            | "play_sound_effect"
            | "play_sound_effect2"
            | "revert_schedule"
            | "approach_avatar"
            | "set_opponent"
            | "set_oppressor"
            | "set_polymorph"
            | "set_time_palette"
            | "set_light"
            | "stop_time"
            | "book_mode"
            | "call_guards"
            | "display_area"
            | "display_map"
            | "set_to_attack"
            | "sit_down"
            | "view_tile"
            | "wizard_eye"
            | "set_camera"
            | "si_display_map"
            | "apply_damage"
            | "set_attack_mode"
            | "attack_object"
            | "set_temperature"
            | "set_orrery"
            | "start_blocking_speech"
            | "run_endgame"
            | "end_conversation"
            | "close_gumps"
            | "close_gump"
            | "flash_mouse"
            | "start_speech"
            | "get_speech_track" => Value::Int(1),
            "set_weather" => {
                self.set_weather = Some(p(0).int());
                Value::Int(1)
            }
            "get_weather" => Value::Int(self.weather),
            "play_music" => {
                // play_music(曲號, 物件)：曲號 255 = 停止；Exult 預設重複播放。
                self.music = Some((p(0).int(), true));
                Value::Undef
            }
            "reduce_health" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].props[3] -= p(1).int();
                }
                Value::Int(1)
            }
            "click_on_item" => {
                self.awaiting_target = true;
                Value::Undef
            }
            "count_objects" => {
                let owners = self.owners_of(&p(0));
                Value::Int(self.count_of(&owners, p(1).int(), p(3).int(), p(2).int()))
            }
            "add_cont_items" | "add_party_items" => {
                let o = if name == "add_cont_items" { 1 } else { 0 };
                let (qty, shape, quality, frame) = (p(o).int(), p(o + 1).int(), p(o + 2).int(), p(o + 3).int());
                let owner = if o == 0 { Some(Ok(0)) } else { self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err)) };
                if let Some(list) = owner.and_then(|w| self.list_mut_of(w)) {
                    add_items(list, qty, shape, frame, quality);
                }
                Value::Int(1)
            }
            "remove_cont_items" | "remove_party_items" => {
                let o = if name == "remove_cont_items" { 1 } else { 0 };
                let owners = if o == 0 { self.party_owners() } else { self.owners_of(&p(0)) };
                Value::Int(self.remove_of(&owners, p(o).int(), p(o + 1).int(), p(o + 3).int(), p(o + 2).int()) as i64)
            }
            "get_barge" | "is_water" | "get_item_weight" | "get_oppressor" | "on_barge" => Value::Int(0),
            "get_container" | "get_skin_colour" | "get_temperature" => Value::Int(0),
            // is_readied(npc, 欄位, shape, frame)
            "is_readied" => {
                let found = self.npc_of(&p(0)).and_then(|n| self.readied(n, p(1).int(), p(2).int(), p(3).int()));
                Value::Int(found.is_some() as i64)
            }
            // get_readied(npc, 欄位)：回傳那件物品。
            "get_readied" => {
                let found = self.npc_of(&p(0)).and_then(|n| self.readied(n, p(1).int(), -359, -359).map(|w| (n, w)));
                found.and_then(|(n, (shape, frame))| self.items_of(Ok(n), shape as i64, frame as i64, -359).into_iter().next()).unwrap_or(Value::Int(0))
            }
            // 同伴會徽章：頸上 shape 955、frame 1。
            "wearing_fellowship" => {
                let amulet = if self.game == GameKind::BlackGate { 0x16 } else { 3 };
                Value::Int(self.readied(0, amulet, 955, 1).is_some() as i64)
            }
            "is_not_blocked" => Value::Int(1),
            "roll_to_win" => Value::Int((self.rand(100) < 60) as i64),
            "is_pc_female" => Value::Int(self.female as i64),
            // 與 Exult 相同的參數順序：add_spell(法術, ?, 書)，其餘是（書, 法術）。
            "add_spell" => Value::Int(self.set_spell(p(0).int(), true) as i64),
            "remove_spell" => Value::Int(self.set_spell(p(1).int(), false) as i64),
            "has_spell" => {
                let n = p(1).int();
                Value::Int(((0..72).contains(&n) && self.book[n as usize / 8] >> (n % 8) & 1 != 0) as i64)
            }
            "remove_all_spells" => {
                self.book = [0; 9];
                Value::Undef
            }
            "is_pc_inside" | "in_gump_mode" | "in_usecode" => Value::Int(0),
            "mouse_exists" => Value::Int(1),

            other => {
                *self.unimplemented.entry(other.to_string()).or_default() += 1;
                Value::Int(0)
            }
        }
    }
}

impl Vm {
    /// 載入遊戲資料並建立 VM：讀遊戲目錄的 `USECODE`，再套用 `patch`（`patch/usecode` 的內容，可為空）。
    /// 同時載入全域旗標初值與初始 NPC。
    pub fn for_game(game: &crate::game::GameDir, patch: Option<&[u8]>) -> crate::Result<Vm> {
        let mut vm = Vm::new(game.kind, &std::fs::read(game.file("USECODE")?)?);
        if let Some(p) = patch {
            vm.apply_patch(p);
        }
        vm.load_flags(&crate::state::read_flag_init(game)?);
        let infos = crate::map::ShapeInfos::load(game)?;
        let (npcs, _) = crate::state::read_initial_npcs(game, &infos)?;
        vm.load_npcs(&npcs);
        vm.stacks = (0..1024).filter(|&s| infos.get(s).class == 3).collect();
        Ok(vm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 劇情裡稱呼聖者用的是 `get_npc_name(-356)`。
    #[test]
    fn avatar_name_reaches_usecode() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        if vm.npcs.is_empty() {
            vm.npcs.push(NpcInfo::default());
        }
        vm.npcs[0].name = "阿凡達".into();
        assert_eq!(vm.name_of(&Value::Int(-356)).as_deref(), Some("阿凡達"));
        assert_eq!(vm.name_of(&Value::Ptr(0)).as_deref(), Some("阿凡達"), "get_avatar_ref 的回傳值");
    }

    fn give(vm: &mut Vm, qty: i64, shape: i64, quality: i64) {
        add_items(&mut vm.inv, qty, shape, 0, quality);
    }

    #[test]
    fn item_quality_is_visible_to_usecode() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo::default());
        give(&mut vm, 1, 641, 255);
        give(&mut vm, 1, 810, 10);
        give(&mut vm, 1, 810, 0);
        give(&mut vm, 30, 644, -359);
        // 給鑰匙時指定的 quality 就是它的編號。
        assert_eq!(vm.inv[0], (641, 0, 255, 0));
        assert_eq!(vm.count_of(&[Ok(0)], 810, -359, -359), 2);
        assert_eq!(vm.count_of(&[Ok(0)], 810, -359, 10), 1);
        assert_eq!(vm.count_of(&[Ok(0)], 641, -359, 255), 1);
        assert_eq!(vm.count_of(&[Ok(0)], 641, -359, 1), 0);
        assert!(!vm.remove_of(&[Ok(0)], 1, 810, -359, 11));

        // find_object 回傳單一物品；改它的 quality 會寫回清單。
        let found = vm.find_object(&Value::Int(-357), 810, 10, -359);
        let i = vm.obj_of(&found).expect("找得到水桶");
        assert_eq!(vm.objs[i].quality, 10);
        vm.entry_of(i).unwrap().3 = 12;
        assert_eq!(vm.inv[1], (810, 0, 1, 12));
        assert_eq!(vm.find_object(&Value::Int(-357), 810, 10, -359), Value::Int(0));
        assert!(vm.remove_of(&[Ok(0)], 1, 810, -359, 12));
        assert_eq!(vm.count_of(&[Ok(0)], 810, -359, -359), 1);

        // -357 是全隊：隊友身上的也數得到、拿得走；指定隊友就只看他。
        vm.npcs.push(NpcInfo { flags: 1 << FLAG_IN_PARTY, items: vec![(644, 0, 20, 0)], ..NpcInfo::default() });
        let party = vm.owners_of(&Value::Int(-357));
        assert_eq!(vm.count_of(&party, 644, -359, -359), 50);
        assert_eq!(vm.count_of(&[Ok(1)], 644, -359, -359), 20);
        assert!(vm.remove_of(&party, 40, 644, -359, -359));
        assert_eq!((vm.inv.iter().find(|i| i.0 == 644).unwrap().2, vm.npcs[1].items[0].2), (0, 10));
    }

    #[test]
    fn spells_are_added_once() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        assert!(vm.set_spell(9, true));
        assert!(!vm.set_spell(9, true));
        assert_eq!(vm.book[1], 2);
        assert!(vm.set_spell(9, false));
        assert!(!vm.set_spell(72, true));
    }

    /// 袋中袋：VM 在攤平清單上數、拿、加，項目位置不能跑掉，套回後仍在原本的袋子裡。
    #[test]
    fn inventory_intrinsics_work_through_bags() {
        use crate::items::{flatten, reconcile};
        use crate::state::Item;
        let bag = |shape, children| Item { children, ..Item::new(shape, 0, 1) };
        let mut tree = vec![Item::new(644, 0, 5), bag(802, vec![Item::new(641, 0, 253), bag(801, vec![Item::new(760, 0, 1)])])];
        let (flat, paths) = flatten(&tree);
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.inv = flat;
        assert_eq!(vm.count_of(&[Ok(0)], 641, -359, -359), 1, "鑰匙算一件，不是 253 件");
        assert_eq!(vm.count_of(&[Ok(0)], 760, -359, -359), 1, "袋中袋裡的也數得到");
        assert!(vm.remove_of(&[Ok(0)], 2, 644, -359, -359));
        assert!(vm.remove_of(&[Ok(0)], 1, 760, -359, -359));
        add_items(&mut vm.inv, 3, 700, 0, -359);
        vm.finish_items();
        reconcile(&mut tree, &vm.inv, &paths);
        assert_eq!(tree, vec![Item::new(644, 0, 3), bag(802, vec![Item::new(641, 0, 253), bag(801, Vec::new())]), Item::new(700, 0, 3)]);
    }

    /// 組一個只有一個函式的 usecode：`data` 為字串資料區，`code` 為位元組碼。
    fn one_function(id: u16, data: &[u8], args: u16, vars: u16, code: &[u8]) -> Vec<u8> {
        let mut body = (data.len() as u16).to_le_bytes().to_vec();
        body.extend_from_slice(data);
        body.extend_from_slice(&args.to_le_bytes());
        body.extend_from_slice(&vars.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(code);
        let mut out = id.to_le_bytes().to_vec();
        out.extend_from_slice(&(body.len() as u16).to_le_bytes());
        out.extend(body);
        out
    }

    #[test]
    fn readied_items_are_checked_by_spot() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo::default());
        add_items(&mut vm.inv, 1, 955, 1, 0);
        add_items(&mut vm.inv, 1, 623, 0, 0);
        vm.worn.insert(0, vec![(crate::monsters::slot::NECK, 955, 1), (crate::monsters::slot::BOTH, 623, 0)]);
        // 黑門的欄位編號：1 = 慣用手、2 = 副手、0x16 = 護身符。
        assert_eq!(vm.readied(0, 1, 623, -359), Some((623, 0)));
        assert_eq!(vm.readied(0, 2, 623, -359), None);
        assert_eq!(vm.readied(0, 0x16, 955, 1), Some((955, 1)));
        assert_eq!(vm.readied(0, 0x16, 955, 0), None);
        // 同一次執行裡被拿走就不算穿著了。
        vm.inv.retain(|i| i.0 != 955);
        assert_eq!(vm.readied(0, 0x16, 955, 1), None);
    }

    #[test]
    fn signs_spell_out_once_the_avatar_can_read() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        let text = Value::Array(vec![Value::Str("(e".into()), Value::Str("go|in".into())]);
        vm.show_sign(49, &text);
        vm.npcs[0].flags |= 1 << FLAG_READ;
        vm.show_sign(49, &text);
        let sign = |lines: [&str; 2], serpentine| Event::Sign { gump: 46, lines: lines.map(String::from).to_vec(), serpentine };
        assert_eq!(vm.drain_events(), vec![sign(["(e", "go|in"], true), sign(["THE", "GO IN"], false)]);
        assert_eq!(vm.run(), Stop::Click);
    }

    #[test]
    fn number_from_the_slider_reaches_the_script() {
        // 參數由後往前推：預設 35、每格 1、最大 70、最小 1；蛇島的 `input_numeric_value` 是 0x13。
        let code = [0x1f, 35, 0, 0x1f, 1, 0, 0x1f, 70, 0, 0x1f, 1, 0, 0x38, 0x13, 0, 4, 0x2d];
        let uc = one_function(0x500, b"", 0, 0, &code);
        for (picked, got) in [(37, 37), (99, 70), (-3, 1)] {
            let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
            vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
            assert_eq!(vm.run(), Stop::Number(NumberAsk { min: 1, max: 70, step: 1, default: 35 }));
            vm.provide_number(picked);
            assert_eq!(vm.run(), Stop::Done(Value::Int(got)));
        }
    }

    #[test]
    fn say_splits_on_tilde_and_star() {
        // "A~~B" → 兩段台詞（連續兩個 ~ 視為一次換段）。
        let uc = one_function(0x500, b"A~~B\0", 0, 0, &[0x1c, 0, 0, 0x33, 0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
        assert_eq!(vm.run(), Stop::Click);
        assert_eq!(vm.drain_events(), vec![Event::Say("A".into())]);
        assert_eq!(vm.run(), Stop::Click);
        assert_eq!(vm.drain_events(), vec![Event::Say("B".into())]);
        assert_eq!(vm.run(), Stop::Done(Value::Int(0)));
    }

    #[test]
    fn arithmetic_and_return() {
        // pushi 7; pushi 5; sub; pushi 3; mul; retv  → (7-5)*3 = 6
        let uc = one_function(0x500, b"\0", 0, 0, &[0x1f, 7, 0, 0x1f, 5, 0, 0x0a, 0x1f, 3, 0, 0x0c, 0x2d]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
        assert_eq!(vm.run(), Stop::Done(Value::Int(6)));
    }

    #[test]
    fn division_by_zero_does_not_panic() {
        let uc = one_function(0x500, b"\0", 0, 0, &[0x1f, 7, 0, 0x1f, 0, 0, 0x0b, 0x2d]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
        assert!(matches!(vm.run(), Stop::Done(Value::Int(_))));
    }

    #[test]
    fn jump_out_of_range_aborts() {
        let uc = one_function(0x500, b"\0", 0, 0, &[0x06, 0x7f, 0x00]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
        assert_eq!(vm.run(), Stop::Aborted);
        assert!(!vm.warnings.is_empty());
    }

    #[test]
    fn infinite_loop_hits_step_limit() {
        // jmp -3（跳回自己）
        let uc = one_function(0x500, b"\0", 0, 0, &[0x06, 0xfd, 0xff]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.step_limit = 1000;
        vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
        assert_eq!(vm.run(), Stop::StepLimit);
    }

    #[test]
    fn value_semantics_match_exult() {
        assert!(values_eq(&Value::Int(0), &Value::Undef));
        assert!(values_eq(&Value::Int(5), &Value::Array(vec![Value::Int(5), Value::Int(9)])));
        assert!(!values_eq(&Value::Str("a".into()), &Value::Int(0)));
        assert_eq!(op_add(Value::Str("a".into()), Value::Int(3)), Value::Str("a3".into()));
        assert_eq!(atoi("12abc"), 12);
        assert!(Value::Array(vec![]).is_false());
        assert!(Value::Str(String::new()).is_true());
    }
}
