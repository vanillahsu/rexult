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
//! 尚不支援：32 位元 usecode、class／method 相關指令、`CALLO`（原函式）。

use crate::game::GameKind;
use crate::map::ShapeInfos;
use crate::script::{Cell, Script, ScriptWorld};
use crate::state::Npc;
use crate::walk::Collision;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

/// usecode 值。`Undef` 是「未初始化」，多數情況下視為整數 0。
/// 人出手的高度（身高約 4，四分之三處；Exult `get_missile_tile`）。
const SHOULDER: i64 = 3;

/// usecode 座標版的跨接縫差值與距離（[`crate::map::delta`]）。
fn delta(from: i64, to: i64) -> i64 {
    i64::from(crate::map::delta(from as i32, to as i32))
}

fn cheb(a: (i64, i64, i64), b: (i64, i64, i64)) -> i64 {
    delta(b.0, a.0).abs().max(delta(b.1, a.1).abs())
}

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

/// `click_on_item` 的回傳值（Exult）：`[物件或 0, x, y, z]`，腳本會直接拿後三項當座標。
fn click_result(item: Value, (x, y, z): (i64, i64, i64)) -> Value {
    Value::Array(vec![item, Value::Int(x), Value::Int(y), Value::Int(z)])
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
    /// 比武中的 NPC 被 usecode 打到要倒下了。
    Beaten {
        npc: usize,
    },
    /// usecode 扣了血：讓遊戲喊痛、流血、閃紅。
    Wounded {
        npc: usize,
        lost: i64,
        kind: u8,
    },
    /// usecode 打中了卻沒扣到血：`absorbed` 是護甲吃掉的，否則是防具免疫。
    Blocked {
        npc: usize,
        absorbed: bool,
    },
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
    /// `approach_avatar`：NPC 離畫面太遠時，Exult 讓他從畫面邊緣出現再走向聖者。
    Approach {
        npc: usize,
    },
    /// 上一個 `PathRun` 走不到時改呼叫這個。
    PathFail {
        run: (u16, ScriptTarget, i64),
    },
    /// NPC 從世界上拿掉（`remove_npc`）。
    /// `set_item_frame`／`set_item_frame_rot` 用在角色身上（擺姿勢）。
    NpcFrame {
        npc: usize,
        frame: u8,
        /// 影格含轉向位元（`_rot`）；否則保留角色原本的。
        rotated: bool,
    },
    Remove {
        npc: usize,
    },
    /// 換掉 NPC 的日程表（`set_new_schedules`）：`(時段, 活動, x, y)`。
    Reschedule {
        npc: usize,
        entries: Vec<(u8, u8, u16, u16)>,
    },
    /// `reset_conv_face`：說話中的頭像換回第 0 格。
    ResetFace,
    /// `set_conversation_slot`：改由第 `slot` 個頭像說話。
    FaceSlot {
        slot: usize,
    },
    /// 拿掉這個 NPC 頭上的字（`clear_item_say`）。
    ClearSay {
        npc: usize,
    },
    Picture(Picture),
    /// `cause_light`：照亮 `minutes` 個遊戲分鐘。
    Light {
        minutes: i64,
    },
    /// `ambient_light`／`infravision`：黑暗中也看得清楚。
    Ambient(bool),
    /// 鏡頭移到某個 NPC（0 = 回到聖者）或地點。
    Camera {
        npc: Option<usize>,
        at: (u16, u16),
    },
    /// `stop_time`，毫秒。
    StopTime {
        ms: i64,
    },
    /// 關掉這個位置的容器視窗。
    CloseGump {
        at: (i64, i64, i64),
    },
    /// NPC 坐到椅子上。
    Sit {
        npc: usize,
        at: (i64, i64, i64),
    },
    /// 游標提示（Exult `flash_shape`）。
    Flash {
        shape: i64,
    },
    Armageddon,
    /// `telekenesis`：之後 script 呼叫這個函式時當成雙擊。
    Telekinesis {
        function: u16,
    },
    /// 開始或停止駕駛位於 `pos` 的船。
    BargeMove {
        pos: (u16, u16, u8),
        moving: bool,
    },
    /// 位於 `pos` 的船轉向（0 北、1 東、2 南、3 西）。
    BargeTurn {
        pos: (u16, u16, u8),
        dir: u8,
    },
    /// NPC 換外形（`set_polymorph`）；換回原本的就解除。
    Polymorph {
        npc: usize,
        shape: u16,
    },
    /// 指定對手（`set_opponent`）。
    Opponent {
        npc: usize,
        target: usize,
    },
    /// `set_to_attack`：之後 script 的攻擊指令才出手。
    SetToAttack {
        npc: usize,
        aim: Aim,
        weapon: u16,
    },
    /// 一道飛行中的彈道（`attack_object`）。
    Bolt {
        /// 出手的位置與高度。
        from: (i64, i64, i64),
        to: (i64, i64),
        weapon: u16,
        /// `fire_projectile` 指定的飛行物外形。
        missile: Option<u16>,
    },
    /// 附近的人起來打聖者（`attack_avatar`）。
    AttackAvatar,
    /// 念出一段語音（`U7SPEECH.SPC`／`SISPEECH.SPC` 的項目）。
    Speech(usize),
    /// 通關（`true`）或失敗的結局。
    Endgame(bool),
    /// 播一個音效（目前這款遊戲的編號）。
    Sfx(i64),
    /// 地上 `at` 的火藥桶被引爆。
    Explode {
        at: (i64, i64, i64),
    },
    /// 叫衛兵來抓聖者。
    CallGuards,
    /// 盤問中的衛兵收手。
    StopArresting,
    /// `book_mode` 之後累積的文字：顯示成書或卷軸。
    Book {
        scroll: bool,
        serpentine: bool,
        text: String,
    },
    /// `clone`：照 NPC `npc` 複製一個善良、加入戰鬥的分身（排在 NPC 清單最後面）。
    Clone {
        npc: usize,
    },
    /// `create_new_object`(`2`) 建出怪物外形：它是一個 NPC（排在清單最後面）；`at` = `None` 表示還沒放到世界上。
    Spawn {
        npc: usize,
        shape: u16,
        frame: u8,
        at: Option<(i64, i64, i64)>,
        /// 要不要配裝備（Exult 只有 `create_new_object2` 配）。
        equip: bool,
    },
    /// `wizard_eye`：聖者不動、讓玩家移動視線 `ticks` 個影格時間。
    WizardEye {
        ticks: i64,
    },
    /// 收起所有視窗（`close_gumps`）。
    CloseGumps,
    /// 清掉範圍內 shape、frame 相符的地上物（`remove_from_area`）。
    RemoveArea {
        shape: i64,
        frame: i64,
        from: (i64, i64),
        to: (i64, i64),
    },
    /// 日程還原成資料檔的（`revert_schedule`）。
    RevertSchedule {
        npc: usize,
    },
    /// 改日程表的一個時段（`modify_schedule`）。
    ModifySchedule {
        npc: usize,
        slot: u8,
        kind: u8,
        at: (u16, u16),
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
    /// `slot`：0、1 是 `show_npc_face0/1` 指定的位置，-1 是排到下一格（`show_npc_face`）。
    Face {
        shape: i64,
        frame: i64,
        slot: i64,
    },
    RemoveFace {
        shape: i64,
    },
    /// `remove_npc_face0/1`：拿掉某一格的頭像（不帶參數）。
    RemoveFaceSlot {
        slot: usize,
    },
    /// `change_npc_face0/1`：換某一格頭像的影格。
    FaceFrame {
        slot: usize,
        frame: i64,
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
    /// usecode 把物件打壞了：跑損毀函式。
    Destroy {
        at: (u16, u16, u8),
        shape: u16,
        frame: u8,
    },
}

/// `set_to_attack` 瞄準的東西。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aim {
    Npc(usize),
    Tile(u16, u16),
    /// 世界上的一件物品（打中後可能要跑武器的 usecode）。
    Object {
        at: (u16, u16, u8),
        shape: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptTarget {
    /// [`Vm::objs`] 的索引。
    Obj(usize),
    Npc(usize),
    /// 身上或容器裡的物品。它沒有世界位置，排著的 script 靠持有者與外形、影格、quality 找回它。
    /// `owner`：`Ok(n)` 是第 n 號 NPC（0 = 聖者），`Err(o)` 是第 o 號快照容器。
    Carried {
        owner: Result<usize, usize>,
        shape: u16,
        frame: u8,
        quality: u8,
    },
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
fn item_quality(i: &ItemEntry) -> u8 {
    if i.0 == crate::state::KEY_SHAPE {
        i.2.min(255) as u8
    } else {
        i.3
    }
}

/// 三個條件各自 -359 表示不限。
fn matches_item(i: &ItemEntry, shape: i64, frame: i64, quality: i64) -> bool {
    // 影格只比低 5 位（Exult `count_objects`）：高位是轉向，轉向躺著的屍體也算。
    (shape == -359 || i.0 as i64 == shape) && (frame == -359 || i64::from(i.1 & 31) == frame) && (quality == -359 || item_quality(i) as i64 == quality)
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

/// 蛇島的鑰匙環。
const KEYRING_SHAPE: u16 = 485;
/// 火藥桶。
const KEG_SHAPE: u16 = 704;
/// Exult 的 `Schedule::walk_to_schedule`。
const WALK_TO_SCHEDULE: i64 = 32;
/// 世界物件（非 NPC）在 usecode 裡以 `Value::Ptr(OBJ_BASE + 索引)` 表示。
const OBJ_BASE: i32 = 1 << 20;

#[derive(Debug, Clone, Copy)]
enum Sailor {
    Npc(usize),
    Thing(u16, u8),
}

/// Exult `Obj_flags::active_sailor`。
const FLAG_SAILOR: i64 = 20;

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

pub const FLAG_DEAD: u32 = 4;
/// 船本體的 shape。
const BARGE_SHAPE: u16 = 961;
/// 飛毯能不能降落。
/// 念出語音字幕的 usecode 函式（Exult `SpeechUsecode`）。
/// 物件旗標：暫時物件（Exult `Obj_flags::is_temporary`）。
const FLAG_TEMPORARY: i64 = 18;
const FLAG_OKAY_TO_TAKE: i64 = 11;
const FLAG_CANT_DIE: i64 = 14;
const FLAG_IN_DUNGEON: i64 = 23;
const FLAG_IS_SOLID: i64 = 24;
/// `get_npc_prop` 的性別。
const PROP_SEX: i64 = 10;
/// NPC 旗標裡記「性別和天生的相反」的位元（跟著旗標存檔）。
const FLAG_SEX_CHANGED: u32 = 63;
const SPEECH_TEXT: u32 = 0x614;
const FLAG_OKAY_TO_LAND: i64 = 21;
pub const FLAG_IN_PARTY: u32 = 6;
pub const FLAG_MET: u32 = 28;
/// `book_mode` 打開中的書。
struct Book {
    scroll: bool,
    serpentine: bool,
    serpent_isle: bool,
    text: String,
}

/// `path_run_usecode` 要當場知道走不走得到：`(起點, 目的地, 物件位置)`。
pub type Reach = Box<dyn Fn((i64, i64, i64), (i64, i64, i64), Option<(i64, i64, i64)>) -> bool>;

pub struct Vm {
    /// 主角走不走得到（起點、目的地、要操作的物件）；由遊戲端提供。
    reach: Option<Reach>,
    /// 上一次要求走位就沒有路：接著的 `set_path_failure` 不能掛到別人的走位上。
    path_blocked: bool,
    /// 這段 usecode 改過世界物件（例如開門）：`reach` 看的是改之前的地圖，不能拿來判定走不到。
    world_changed: bool,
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
    /// 怪物從這個編號開始。
    monster_base: Option<usize>,
    reading: Option<Book>,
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
    /// 天生是女的 NPC（聖者看 [`Self::female`]）。
    pub born_female: std::collections::HashSet<usize>,
    /// 身上與容器裡屬於別人的物品：（清單的主人, 攤平清單的第幾個）。
    pub carried_owned: std::collections::HashSet<(Result<usize, usize>, usize)>,
    /// 玩家是否在戰鬥模式（遊戲端填入）。
    pub in_combat: bool,
    /// 數量類（class 3）的 shape：它們的 quality 位元組是數量。
    pub stacks: std::collections::HashSet<u16>,
    /// 自己帶耐久（存在 quality）的 shape。
    pub hp_shapes: std::collections::HashSet<u16>,
    /// usecode 要求播放的音樂 `(曲號, 是否重複)`；遊戲取走後清掉。
    pub music: Option<(i64, bool)>,
    /// usecode 要求的天氣；遊戲取走後清掉。
    pub set_weather: Option<i64>,
    /// 最近一次要念的語音（`get_speech_track`），以及是否要接著叫字幕函式。
    speech_track: i64,
    speech_due: bool,
    /// 目前天氣（`get_weather` 回傳）；由遊戲填入。
    pub weather: i64,
    /// 世界容器（快照索引）的內容物；遊戲在執行前填入，結束後讀回。
    pub cont: std::collections::HashMap<usize, Vec<ItemEntry>>,
    /// `get_cont_items` 產生的暫存物件：快照索引 → (擁有者, 在其清單中的位置)；擁有者 `Ok(npc)` 或 `Err(物件索引)`。
    transient: std::collections::HashMap<usize, (Result<usize, usize>, usize)>,
    /// 從清單裡拿到世界上的東西 `(物件, 原主, 在清單裡的位置)`，遊戲端要把內容物跟著搬。
    lifted: Vec<(usize, Result<usize, usize>, usize)>,
    /// 旗標 20 不是旗標，是記住掌舵的船帆或船夫（Exult `sailor`），跨次執行都在。
    sailor: Option<Sailor>,
    last_created: Option<usize>,
    /// 最後建出的是怪物時，它的 NPC 編號（和 `last_created` 只會有一個有值）。
    last_monster: Option<usize>,
    /// 查地圖用的資料；沒給就當作查不到。
    pub facts: Option<WorldFacts>,
    /// 快照裡代表「背包中正在使用的那件東西」的索引。
    pub held: Option<usize>,
    /// `held` 那件在誰身上：`Ok(n)` 是第 n 號 NPC，`Err(o)` 是第 o 號世界容器；`None` 是聖者。
    pub held_by: Option<Result<usize, usize>>,
    /// `held` 那件在持有者攤平清單裡的位置。
    pub held_at: Option<usize>,
    /// 蛇島鑰匙圈上的鑰匙（quality）。
    pub keyring: BTreeSet<u16>,
    /// `save_pos` 記下的位置。
    pub saved_pos: Option<(u16, u16, u8)>,
    /// virtue stone 記下的位置（影格 = 哪一顆）。
    pub marks: BTreeMap<u8, (u16, u16, u8)>,
    pub scene: Scene,
}

impl Vm {
    /// 由 `USECODE`（或補丁後的 usecode）位元組建立。
    pub fn new(game: GameKind, usecode: &[u8]) -> Vm {
        let mut funcs = HashMap::new();
        Self::parse_functions(usecode, &mut funcs);
        Vm {
            reach: None,
            path_blocked: false,
            world_changed: false,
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
            monster_base: None,
            reading: None,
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
            born_female: Default::default(),
            carried_owned: Default::default(),
            in_combat: false,
            stacks: Default::default(),
            hp_shapes: Default::default(),
            music: None,
            set_weather: None,
            speech_track: 0,
            speech_due: false,
            weather: 0,
            cont: Default::default(),
            transient: Default::default(),
            lifted: Default::default(),
            sailor: None,
            last_created: None,
            last_monster: None,
            facts: None,
            held: None,
            held_by: None,
            held_at: None,
            keyring: BTreeSet::new(),
            saved_pos: None,
            marks: BTreeMap::new(),
            scene: Scene { music: -1, ..Scene::default() },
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

    /// 函式 `fun`（含它呼叫的）寫死的傳送目的地。搬完隊伍後劇情常接著找附近的東西
    /// （沒收箱、機關），快照要先把那一帶也帶進來；寧可多帶，不必精確。
    pub fn teleport_targets(&self, fun: u32) -> Vec<(i32, i32)> {
        let movers: Vec<usize> = (0..512).filter(|&i| self.game.intrinsic_name(i) == Some("move_object")).collect();
        let (mut todo, mut seen, mut out) = (vec![fun], std::collections::HashSet::new(), Vec::new());
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(f) = self.funcs.get(&id) else { continue };
            todo.extend((0..f.num_externs).filter_map(|k| rd16(&f.body, f.externs_off + 2 * k)).map(u32::from));
            let (mut ip, mut moves, mut pushed, mut arrays) = (f.code_off, false, Vec::new(), Vec::new());
            while let Some(&op) = f.body.get(ip) {
                let Some(len) = crate::usecode::operand_len(op) else { break };
                match (op, rd16(&f.body, ip + 1)) {
                    (0x1f, Some(v)) => pushed.push(v as i16 as i32),
                    (op, arg) => {
                        // `[x, y, z]`：依序推入 z、y、x 再組成陣列。
                        if let (0x1e, Some(3), [.., z, y, x]) = (op, arg, pushed.as_slice()) {
                            if (64..3072).contains(x) && (64..3072).contains(y) && (0..16).contains(z) {
                                arrays.push((*x, *y));
                            }
                        }
                        moves |= matches!(op, 0x38 | 0x39) && arg.is_some_and(|a| movers.contains(&(a as usize)));
                        pushed.clear();
                    }
                }
                ip += 1 + len;
            }
            if moves {
                out.extend(arrays);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn set_reach(&mut self, reach: Reach) {
        self.reach = Some(reach);
        self.world_changed = false;
    }

    pub fn function_count(&self) -> usize {
        self.funcs.len()
    }

    /// 劇情計時器（編號, 起算的遊戲小時），存檔用。
    pub fn export_timers(&self) -> Vec<(i64, i64)> {
        let mut all: Vec<(i64, i64)> = self.timers.iter().map(|(&k, &v)| (k, v)).collect();
        all.sort_unstable();
        all
    }

    pub fn load_timers(&mut self, timers: &[(i64, i64)]) {
        self.timers = timers.iter().copied().collect();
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
                ..Default::default()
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
        let mut events = std::mem::take(&mut self.events);
        // 身上的東西要到這時才認定是哪一件：排計時器之後，同一段 usecode 可能還會改它。
        for e in &mut events {
            match e {
                // 立刻跑完就好的（換影格、說話）照舊在快照上做；要等的或要呼叫函式的才記住是哪一件。
                Event::Script { target, ops, delay } if *delay > 1 || ops.iter().any(|c| matches!(c, &Cell::Int(0x55 | 0x80))) => {
                    if let ScriptTarget::Obj(i) = *target {
                        *target = self.carried(i).unwrap_or(*target);
                    }
                }
                Event::HaltScripts(target) => {
                    if let ScriptTarget::Obj(i) = *target {
                        *target = self.carried(i).unwrap_or(*target);
                    }
                }
                _ => {}
            }
        }
        events
    }

    /// 目前可選的答案。
    pub fn answers(&self) -> &[String] {
        &self.answers
    }

    pub fn is_running(&self) -> bool {
        !self.frames.is_empty()
    }

    /// 雙擊某個 NPC：兩代都是以事件 1 呼叫 `0x400 + npc`。蛇島多半只喊一聲、把自己排成
    /// 「交談」行程，走到聖者身邊才由 [`Self::start_conversation`] 開口；少數直接開口。
    pub fn activate_npc(&mut self, npc: i32) -> Result<(), String> {
        let id = self.npc_function(npc);
        self.start(id, Value::Ptr(npc), 1, &[])
    }

    /// NPC 的對話函式：`0x400 + 編號`。編號 256 起的 NPC 沒有專屬函式時，Exult 讓他用 shape 的 usecode
    /// （`usecode = -1`），多斯卡獵犬就是這樣。
    fn npc_function(&self, npc: i32) -> u32 {
        let own = 0x400 + npc as u32;
        match self.npcs.get(npc as usize) {
            Some(info) if npc >= 256 && !self.funcs.contains_key(&own) && self.funcs.contains_key(&(info.shape as u32)) => info.shape as u32,
            _ => own,
        }
    }

    /// NPC 開口（走到聖者身邊時）：呼叫 usecode 函式 `0x400 + npc`。
    pub fn start_conversation(&mut self, npc: i32) -> Result<(), String> {
        let id = self.npc_function(npc);
        // 黑門用事件 1（雙擊），蛇島用事件 9（chat），同 Exult 的 `Talk_schedule`。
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

    /// 語音蛋：接下來的字幕函式念哪一段。
    pub fn set_speech_track(&mut self, track: usize) {
        self.speech_track = track as i64;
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
        self.reading = None;
    }

    /// 回應 [`Stop::Choice`]：選第 `index` 個答案。
    /// 回覆 `click_on_item`：`Some(物件索引)` 點到物件、`None` 取消；`ground` 為點到地面的座標。
    pub fn provide_target(&mut self, obj: Option<usize>, ground: Option<(i64, i64, i64)>) {
        let r = match (obj, ground) {
            (Some(i), _) => click_result(Self::obj_ref(i), self.objs.get(i).map_or((0, 0, 0), |o| o.pos)),
            (None, Some(at)) => click_result(Value::Int(0), at),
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
        let at = self.npcs.get(npc).map_or((0, 0, 0), |n| n.pos);
        self.answer_target(click_result(Value::Ptr(npc as i32), at));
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

    /// 蛇島：帶著鑰匙環的人拿到一把還沒上環的鑰匙，鑰匙直接併進環、不留實體
    /// （Exult `Container_game_object::add_quantity` 的 `Add2keyring`；火、冰、黑岩鑰匙除外）。
    fn merge_key(&mut self, owner: Result<usize, usize>, qty: i64, shape: i64, frame: i64, quality: i64) -> bool {
        if self.game != GameKind::SerpentIsle || shape != i64::from(crate::state::KEY_SHAPE) || qty != 1 || (21..=23).contains(&frame) || !(0..=0xffff).contains(&quality) || quality == 0 {
            return false;
        }
        let ringed = self.list_mut_of(owner).is_some_and(|l| l.iter().any(|i| i.0 == KEYRING_SHAPE));
        ringed && self.keyring.insert(quality as u16)
    }

    fn list_mut_of(&mut self, owner: Result<usize, usize>) -> Option<&mut Vec<ItemEntry>> {
        match owner {
            Ok(0) => Some(&mut self.inv),
            Ok(n) => self.npcs.get_mut(n).map(|n| &mut n.items),
            Err(o) => Some(self.cont.entry(o).or_default()),
        }
    }

    /// 角色擺姿勢：虛擬機裡先改（同一次執行讀得到），再交給遊戲端。
    fn pose(&mut self, npc: usize, frame: u8, rotated: bool) {
        let Some(n) = self.npcs.get_mut(npc) else { return };
        n.frame = if rotated { frame.into() } else { n.frame & 32 | i64::from(frame & 31) };
        self.events.push(Event::NpcFrame { npc, frame, rotated });
    }

    /// 暫存物件對應的清單項目。
    fn entry_of(&mut self, obj: usize) -> Option<&mut ItemEntry> {
        let (owner, at) = self.transient.get(&obj).copied()?;
        self.list_mut_of(owner)?.get_mut(at)
    }

    /// `update_last_created` 動到的是清單裡的東西：從原主身上拿走，改當成這次建出的物件（Exult `remove_this`）。
    /// 回傳數量類的總數（清單裡可能併成超過一百個的一疊）。
    fn lift_out(&mut self, obj: usize) -> Option<i64> {
        let (owner, at) = self.transient.remove(&obj)?;
        let it = self.list_mut_of(owner).and_then(|l| l.get_mut(at))?;
        let (shape, count) = (it.0, std::mem::take(&mut it.2));
        let stacks = self.facts.as_ref().is_some_and(|f| f.infos.get(shape).class == 3);
        if let Some(o) = self.objs.get_mut(obj) {
            o.created = true;
        }
        self.lifted.push((obj, owner, at));
        stacks.then_some(count.into())
    }

    /// 放到地上的數量類：一堆最多一百個（Exult 的上限，數量記在 quality 低 7 位元），多的再分幾堆。
    fn pile_up(&mut self, obj: usize, mut count: i64) {
        let Some(o) = self.objs.get_mut(obj) else { return };
        o.quality = count.min(100) as u8;
        let first = o.clone();
        while count > 100 {
            count -= 100;
            self.objs.push(WorldObj { quality: count.min(100) as u8, ..first.clone() });
        }
    }

    pub fn take_lifted(&mut self) -> Vec<(usize, Result<usize, usize>, usize)> {
        std::mem::take(&mut self.lifted)
    }

    /// 清單裡符合條件的物品，各建一個暫存物件。
    fn items_of(&mut self, owner: Result<usize, usize>, shape: i64, frame: i64, quality: i64) -> Vec<Value> {
        let (list, pos) = match owner {
            Ok(0) => (self.inv.clone(), self.npcs.first().map_or((0, 0, 0), |n| n.pos)),
            Ok(n) => self.npcs.get(n).map_or_else(Default::default, |n| (n.items.clone(), n.pos)),
            Err(o) => (self.cont.get(&o).cloned().unwrap_or_default(), self.objs[o].pos),
        };
        let mut out = Vec::new();
        let held = self.held.filter(|_| self.held_by.unwrap_or(Ok(0)) == owner);
        for (at, it) in list.iter().enumerate() {
            if it.2 == 0 || !matches_item(it, shape, frame, quality) {
                continue;
            }
            // 同一件東西每次查到都要是同一個物件：usecode 會拿 `item` 和查詢結果相比。
            if let Some(held) = held.filter(|_| self.held_at == Some(at)) {
                if self.objs.get(held).is_some_and(|o| !o.removed) {
                    out.push(Self::obj_ref(held));
                }
                continue;
            }
            let known = self.transient.iter().find(|t| *t.1 == (owner, at)).map(|t| *t.0);
            let i = match known {
                Some(i) => {
                    if let Some(o) = self.objs.get_mut(i) {
                        (o.shape, o.frame, o.quality) = (it.0, it.1, item_quality(it));
                    }
                    i
                }
                None => self.transient_item(owner, at, it, pos),
            };
            out.push(Self::obj_ref(i));
        }
        out
    }

    /// 替清單裡的一件物品建暫存物件，改動經 `transient` 寫回清單。
    fn transient_item(&mut self, owner: Result<usize, usize>, at: usize, it: &ItemEntry, pos: (i64, i64, i64)) -> usize {
        self.objs.push(WorldObj { shape: it.0, frame: it.1, quality: item_quality(it), pos, removed: false, created: false, placed: false, temporary: false });
        self.transient.insert(self.objs.len() - 1, (owner, at));
        self.objs.len() - 1
    }

    /// 第 `obj` 個物件是清單裡的哪一筆：持有者、位置。
    fn slot_of(&self, obj: usize) -> Option<(Result<usize, usize>, usize)> {
        Some(match self.held {
            Some(held) if held == obj => (self.held_by.unwrap_or(Ok(0)), self.held_at?),
            _ => self.transient.get(&obj).copied()?,
        })
    }

    fn entry_at(&self, owner: Result<usize, usize>, at: usize) -> Option<&ItemEntry> {
        match owner {
            Ok(0) => &self.inv,
            Ok(n) => &self.npcs.get(n)?.items,
            Err(o) => self.cont.get(&o)?,
        }
        .get(at)
    }

    /// 清單裡目前記的樣子。`held` 那件的改動要到結束後才寫回，所以是執行前的樣子。
    fn listed(&self, obj: usize) -> Option<ScriptTarget> {
        let (owner, at) = self.slot_of(obj)?;
        let &(shape, frame, _, quality) = self.entry_at(owner, at)?;
        Some(ScriptTarget::Carried { owner, shape, frame, quality })
    }

    /// 第 `obj` 個物件若是身上或容器裡的東西，換成之後找得回來的目標。
    fn carried(&self, obj: usize) -> Option<ScriptTarget> {
        let (owner, at) = self.slot_of(obj)?;
        let o = self.objs.get(obj)?;
        let entry = self.entry_at(owner, at)?;
        // `held` 那件的 quality 改在快照上，結束後才寫回清單；數量類與鑰匙的清單 quality 不動。
        let stacks = o.shape == crate::state::KEY_SHAPE || self.facts.as_ref().is_some_and(|f| f.infos.get(o.shape).class == 3);
        let quality = if self.held == Some(obj) && !stacks { o.quality } else { entry.3 };
        Some(ScriptTarget::Carried { owner, shape: o.shape, frame: o.frame, quality })
    }

    /// 回覆 `click_on_item`：點到清單裡（身上或容器中）的第 `at` 件物品。沒有那一件就繼續等。
    pub fn provide_item_target(&mut self, owner: Result<usize, usize>, at: usize) {
        if !self.awaiting_target {
            return;
        }
        let pos = match owner {
            Ok(n) => self.npcs.get(n).map(|n| n.pos),
            Err(o) => self.objs.get(o).map(|o| o.pos),
        };
        let Some(it) = self.list_mut_of(owner).and_then(|l| l.get(at).copied()) else { return };
        let pos = pos.unwrap_or_default();
        let i = self.transient_item(owner, at, &it, pos);
        self.answer_target(click_result(Self::obj_ref(i), pos));
    }

    /// `is_water([x, y, z])`，或 Exult 擴充的 `[物件, x, y, z]`。
    fn is_water(&self, v: &Value) -> bool {
        let Value::Array(a) = v else { return false };
        let Some(f) = &self.facts else { return false };
        if a.len() == 4 {
            if let Some(o) = self.obj_of(&a[0]).and_then(|i| self.objs.get(i)) {
                return f.infos.get(o.shape).water;
            }
        }
        let skip = usize::from(a.len() == 4);
        match (a.get(skip), a.get(skip + 1)) {
            (Some(x), Some(y)) => f.col.is_water(x.int() as i32, y.int() as i32),
            _ => false,
        }
    }

    /// `is_not_blocked([x, y, z], shape, frame)`：那個位置放得下這個 shape 嗎。
    fn is_not_blocked(&self, at: &Value, shape: i64, frame: i64) -> bool {
        let Value::Array(a) = at else { return false };
        let [x, y, z, ..] = a.as_slice() else { return false };
        // 沒有地圖資料（命令列試跑）：當作放得下。
        let Some(f) = &self.facts else { return true };
        let at = (x.int() as i32, y.int() as i32, z.int() as i32);
        let size = f.infos.dims(shape.clamp(0, 0x3ff) as u16, frame.clamp(0, 255) as u8);
        // 站在那裡的 NPC 也擋。
        let occupied = self.npcs.iter().any(|n| {
            let (nx, ny, nz) = (n.pos.0 as i32, n.pos.1 as i32, n.pos.2 as i32);
            (0..size.0.max(1)).contains(&crate::map::delta(nx, at.0)) && (0..size.1.max(1)).contains(&crate::map::delta(ny, at.1)) && (nz - at.2).abs() < 3
        });
        !occupied && f.col.fits(size, at)
    }

    /// 手上（慣用手或雙手）拿的武器 shape；沒有是 0。
    fn weapon_of(&self, npc: usize) -> i64 {
        use crate::monsters::slot::{BOTH, LHAND};
        let Some(f) = &self.facts else { return 0 };
        self.worn.get(&npc).and_then(|w| w.iter().find(|&&(sl, shape, _)| (sl == LHAND || sl == BOTH) && f.weapons.contains_key(&shape))).map_or(0, |w| w.1 as i64)
    }

    /// `remove_from_area(shape, frame, [x, y], [x, y])`：照 Exult 只清 shape、frame 都相符的
    /// （沒有「不限」這回事）。快照裡的先標記掉，快照外的交給遊戲端清。
    fn remove_from_area(&mut self, shape: i64, frame: i64, from: &Value, to: &Value) {
        let from = (from.elem(0).int(), from.elem(1).int());
        let to = (to.elem(0).int(), to.elem(1).int());
        if to.0 < from.0 || to.1 < from.1 {
            return;
        }
        for (i, o) in self.objs.iter_mut().enumerate() {
            let inside = (from.0..=to.0).contains(&o.pos.0) && (from.1..=to.1).contains(&o.pos.1);
            let wanted = o.shape as i64 == shape && o.frame as i64 == frame;
            // 身上、背包裡的東西不在地圖上。
            if inside && wanted && self.held != Some(i) && !self.transient.contains_key(&i) {
                o.removed = true;
            }
        }
        self.events.push(Event::RemoveArea { shape, frame, from, to });
    }

    fn damage(&mut self, npc: usize, strength: i64, weapon: i64, kind: i64) {
        let armor = self.facts.as_ref().map_or(0, |f| self.worn.get(&npc).map_or(0, |w| w.iter().filter_map(|&(_, s, _)| f.armor.get(&s)).map(|&a| a as i64).sum()));
        let monster = self.facts.as_ref().and_then(|f| self.npcs.get(npc).and_then(|n| f.monsters.get(&u16::try_from(n.shape).ok()?))).copied();
        let armor = armor + monster.map_or(0, |m| i64::from(m.armor));
        let immune = self.facts.as_ref().is_some_and(|f| self.worn.get(&npc).is_some_and(|w| crate::combat::warded(&f.immunity, w.iter().map(|&(_, s, _)| s), u8::try_from(kind).unwrap_or(0))));
        if immune {
            self.events.push(Event::Blocked { npc, absorbed: false });
            return;
        }
        let mut seed = self.rng;
        let lost = crate::combat::usecode_damage(strength, weapon, kind, armor, &mut |n| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as u32
        });
        self.rng = seed;
        if lost <= 0 {
            self.events.push(Event::Blocked { npc, absorbed: true });
        }
        let lost = crate::combat::resisted(monster.as_ref(), lost, u8::try_from(kind).unwrap_or(0));
        self.lose_health(npc, lost);
        if lost > 0 {
            self.events.push(Event::Wounded { npc, lost, kind: u8::try_from(kind).unwrap_or(0) });
        }
    }

    /// 和 [`crate::state::Npc::lose_health`] 一樣的比武規則，usecode 直接扣血時用。
    fn lose_health(&mut self, npc: usize, amount: i64) {
        let n = &mut self.npcs[npc];
        let left = n.props[3] - amount;
        if amount > 0 && left <= 0 && n.props[3] > 0 && n.flags >> crate::state::TOURNAMENT & 1 != 0 {
            self.events.push(Event::Beaten { npc });
        } else {
            n.props[3] = left;
        }
    }

    fn weapon_points(&self, shape: i64) -> Option<i64> {
        self.facts.as_ref()?.weapons.get(&u16::try_from(shape).ok()?).map(|&d| d as i64)
    }

    /// `set_to_attack(npc, 目標或 [?, x, y], 武器)`：不是武器就失敗。
    fn set_to_attack(&mut self, from: &Value, to: &Value, weapon: i64) -> bool {
        let Some(npc) = self.npc_of(from) else { return false };
        if self.weapon_points(weapon).is_none() {
            return false;
        }
        let aim = match (self.npc_of(to), to) {
            (Some(t), _) => Aim::Npc(t),
            (None, v) if self.obj_of(v).is_some() => {
                let Some(o) = self.obj_of(v).and_then(|i| self.objs.get(i)) else { return false };
                let (x, y, z) = o.pos;
                Aim::Object { at: (x.clamp(0, 3071) as u16, y.clamp(0, 3071) as u16, z.clamp(0, 15) as u8), shape: o.shape }
            }
            (None, Value::Array(a)) if a.len() >= 3 => Aim::Tile(a[1].int().clamp(0, 3071) as u16, a[2].int().clamp(0, 3071) as u16),
            _ => return false,
        };
        self.events.push(Event::SetToAttack { npc, aim, weapon: weapon as u16 });
        true
    }

    /// `attack_object(攻擊者, 目標, 武器)`：立刻出手。打 NPC 會受傷；打東西只看得到彈道。
    fn attack_object(&mut self, from: &Value, to: &Value, weapon: i64) -> bool {
        let (Some(a), Some(b)) = (self.pos_of(from), self.pos_of(to)) else { return false };
        if let Some(t) = self.npc_of(to) {
            let strength = self.npc_of(from).map_or(0, |n| self.npcs[n].props[0]);
            let points = self.weapon_points(weapon).unwrap_or(1);
            self.damage(t, strength, points, 0);
        }
        let lift = if self.npc_of(from).is_some() { SHOULDER } else { 0 };
        self.events.push(Event::Bolt { from: (a.0, a.1, a.2 + lift), to: (b.0, b.1), weapon: weapon as u16, missile: None });
        self.detonate(to);
        true
    }

    /// 目標是火藥桶就引爆。
    fn detonate(&mut self, target: &Value) {
        if let Some(o) = self.obj_of(target).and_then(|i| self.objs.get(i)).filter(|o| o.shape == KEG_SHAPE && !o.removed) {
            self.events.push(Event::Explode { at: o.pos });
        }
    }

    /// `can_avatar_reach_pos([x, y, z])`。
    fn can_reach(&self, at: &Value) -> bool {
        let Value::Array(a) = at else { return false };
        let (Some(f), Some(avatar), [x, y, ..]) = (&self.facts, self.npcs.first(), a.as_slice()) else { return false };
        let clamp = |v: i64| v.clamp(0, 3071) as u16;
        let (from, to) = ((clamp(avatar.pos.0), clamp(avatar.pos.1)), (clamp(x.int()), clamp(y.int())));
        crate::map::dist(from, to) <= 1 || f.col.find_path(from, to, avatar.pos.2 as i32, 20_000).is_some()
    }

    /// 船本身，或物件／NPC 所在的那艘（Exult `Get_barge`）。
    fn barge_of(&mut self, v: &Value) -> Option<usize> {
        if let Some(i) = self.obj_of(v).filter(|&i| self.objs[i].shape == BARGE_SHAPE) {
            let pos = self.objs[i].pos;
            return self.scene.barges.iter().position(|b| (b.pos.0 as i64, b.pos.1 as i64, b.pos.2 as i64) == pos);
        }
        let at = self.pos_of(v)?;
        crate::barge::barge_at(&self.scene.barges, (at.0 as i32, at.1 as i32, at.2 as i32))
    }

    /// 第 `b` 艘船在物件清單裡的代表（沒有就建一個隱形的）。
    fn barge_object(&mut self, b: usize) -> Option<Value> {
        let barge = self.scene.barges.get(b)?;
        let pos = (barge.pos.0 as i64, barge.pos.1 as i64, barge.pos.2 as i64);
        let i = match self.objs.iter().position(|o| o.shape == BARGE_SHAPE && !o.removed && o.pos == pos) {
            Some(i) => i,
            None => {
                self.objs.push(WorldObj { shape: BARGE_SHAPE, frame: 0, quality: 0, pos, removed: false, created: false, placed: true, temporary: false });
                self.objs.len() - 1
            }
        };
        Some(Self::obj_ref(i))
    }

    fn sailor_of(&self, v: &Value) -> Option<Sailor> {
        if let Some(n) = self.npc_of(v) {
            return Some(Sailor::Npc(n));
        }
        let o = self.objs.get(self.obj_of(v)?)?;
        Some(Sailor::Thing(o.shape, o.quality))
    }

    /// 物件會跟著船走、下次執行的編號也不同：用 shape 和 quality 找離聖者最近的那一個。
    fn sailor_ref(&self) -> Value {
        match self.sailor {
            None => Value::Int(0),
            Some(Sailor::Npc(n)) => Value::Ptr(n as i32),
            Some(Sailor::Thing(shape, quality)) => {
                let (x, y, _) = self.npcs.first().map_or((0, 0, 0), |a| a.pos);
                let near = |o: &WorldObj| (o.pos.0 - x).abs().max((o.pos.1 - y).abs());
                let found = self.objs.iter().enumerate().filter(|(_, o)| !o.removed && o.shape == shape && o.quality == quality).min_by_key(|(_, o)| near(o));
                found.map_or(Value::Int(0), |(i, _)| Self::obj_ref(i))
            }
        }
    }

    /// 與行進、降落有關的旗標（Exult `Is_moving_barge_flag` 與 `okay_to_land`）。
    fn barge_flag(&mut self, item: &Value, flag: i64) -> Option<bool> {
        let moving = matches!(flag, 10 | 26) || (flag == 17 && self.game == GameKind::SerpentIsle);
        if !moving && flag != FLAG_OKAY_TO_LAND {
            return None;
        }
        let Some(b) = self.barge_of(item).and_then(|b| self.scene.barges.get(b)).copied() else { return Some(false) };
        if moving {
            return Some(b.moving);
        }
        let Some(facts) = &self.facts else { return Some(false) };
        let (x0, y0, x1, y1) = b.footprint();
        let lift = b.pos.2 as i32;
        Some((y0..=y1).all(|y| (x0..=x1).all(|x| !facts.col.is_water(x, y) && !facts.col.object_within(x, y, 0, lift))))
    }

    /// 不是存起來的旗標，問的當下才算的那幾個（Exult `get_item_flag` 的特例）。
    fn is_female(&self, npc: usize) -> bool {
        match npc {
            0 => self.female,
            n => self.born_female.contains(&n) != self.npcs.get(n).is_some_and(|v| v.flags >> FLAG_SEX_CHANGED & 1 != 0),
        }
    }

    fn set_female(&mut self, npc: usize, female: bool) {
        if npc == 0 {
            self.female = female;
        } else if self.is_female(npc) != female {
            if let Some(n) = self.npcs.get_mut(npc) {
                n.flags ^= 1 << FLAG_SEX_CHANGED;
            }
        }
    }

    fn derived_flag(&self, item: &Value, flag: i64) -> Option<bool> {
        let npc = self.npc_of(item);
        let obj = if npc.is_none() { self.obj_of(item) } else { None };
        let shape = || npc.and_then(|n| self.npcs.get(n)).map(|n| n.shape as u16).or_else(|| obj.map(|i| self.objs[i].shape));
        match flag {
            FLAG_CANT_DIE => Some(shape().and_then(|s| self.facts.as_ref()?.monsters.get(&s)).is_some_and(|m| m.cant_die)),
            // 舷梯用來問擋在前面的東西能不能穿過。
            FLAG_IS_SOLID => Some(shape().zip(self.facts.as_ref()).is_some_and(|(s, f)| f.infos.get(s).solid)),
            FLAG_IN_DUNGEON => Some(npc == Some(0) && self.scene.in_dungeon),
            // 沒有主人的東西才可以拿（食物吃下去前 usecode 會問）。
            FLAG_OKAY_TO_TAKE => obj.map(|i| {
                let (o, (x, y, z)) = (&self.objs[i], self.objs[i].pos);
                match self.transient.get(&i) {
                    Some(at) => !self.carried_owned.contains(at),
                    None => !self.scene.owned.contains(&(x as u16, y as u16, z as u8, o.shape)),
                }
            }),
            _ => None,
        }
    }

    /// `set_item_flag`／`clear_item_flag` 的行進旗標。
    fn drive(&mut self, item: &Value, flag: i64, on: bool) {
        if !(matches!(flag, 10 | 26) || (flag == 17 && self.game == GameKind::SerpentIsle)) {
            return;
        }
        let Some(b) = self.barge_of(item) else { return };
        let Some(barge) = self.scene.barges.get_mut(b) else { return };
        if barge.moving != on {
            barge.moving = on;
            let pos = barge.pos;
            self.events.push(Event::BargeMove { pos, moving: on });
        }
    }

    /// 蛋孵出的怪物（編號 `base` 以後，和遊戲端的序號相同）：讓 usecode 看得到、打得到。
    pub fn sync_monsters(&mut self, base: usize, monsters: &[MonsterState]) {
        if self.npcs.len() < base {
            return;
        }
        self.monster_base = Some(base);
        self.npcs.resize_with(base + monsters.len(), Default::default);
        for (info, m) in self.npcs.iter_mut().skip(base).zip(monsters) {
            // 同一個編號換了怪物（讀檔後重編）：舊的旗標不留。
            if info.shape != m.shape as i64 && info.shape != 0 {
                *info = Default::default();
            }
            // 死掉或移除的：shape 0 讓搜尋略過。
            info.shape = if m.gone { 0 } else { m.shape as i64 };
            info.alignment = m.alignment as i64;
            info.schedule = m.schedule as i64;
            info.pos = m.pos;
            info.props = m.props;
            info.flags = info.flags & !(1 << FLAG_DEAD) | u64::from(m.gone) << FLAG_DEAD;
        }
    }

    /// `clone`：回傳分身（排在最後，遊戲端收到事件後在同一個編號生出來）。
    fn clone_npc(&mut self, v: &Value) -> Value {
        let Some(n) = self.npc_of(v) else { return Value::Int(0) };
        let mut copy = self.npcs[n].clone();
        copy.alignment = 1;
        copy.schedule = 0;
        copy.flags = 0;
        self.npcs.push(copy);
        self.events.push(Event::Clone { npc: n });
        Value::Ptr(self.npcs.len() as i32 - 1)
    }

    /// Exult `create_object`：有怪物資料或是人、怪類別的 shape 生出 NPC（待命、中立），其他是一般物件。
    fn create_object(&mut self, shape: i64, at: Option<(i64, i64, i64)>, frame: Option<i64>, equip: bool) -> Value {
        let shape = shape.clamp(0, 0x3ff) as u16;
        let frame = frame.map_or(0, |f| f.clamp(0, 255) as u8);
        let monster = self.facts.as_ref().is_some_and(|f| f.monsters.contains_key(&shape) || matches!(f.infos.get(shape).class, 12 | 13));
        if monster {
            let npc = self.npcs.len();
            // 數值先照怪物表給，usecode 接著讀、改的才是真的那一份。
            let info = self.facts.as_ref().and_then(|f| f.monsters.get(&shape)).copied().unwrap_or_default();
            let mut seed = self.rng;
            let props = info.rolled_props(&mut |n| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % u64::from(n.max(1))) as u32
            });
            self.rng = seed;
            self.npcs.push(NpcInfo { shape: shape.into(), schedule: 15, pos: at.unwrap_or_default(), props, ..Default::default() });
            (self.last_created, self.last_monster) = (None, Some(npc));
            self.events.push(Event::Spawn { npc, shape, frame, at, equip });
            return Value::Ptr(npc as i32);
        }
        self.objs.push(WorldObj { shape, frame, quality: 0, pos: at.unwrap_or_default(), removed: false, created: true, placed: at.is_some(), temporary: false });
        let i = self.objs.len() - 1;
        (self.last_created, self.last_monster) = (Some(i), None);
        Value::Ptr(OBJ_BASE + i as i32)
    }

    /// 蓋上一張圖並等玩家點一下。
    fn show_picture(&mut self, picture: Picture) {
        self.events.push(Event::Picture(picture));
        self.say_queue.push_back(SayItem::Click);
    }

    /// `display_map`（0）與蛇島的 `si_display_map`。
    fn show_map(&mut self, which: i64) {
        let shape = match which {
            0 => 22,
            1..=4 => 56 + which as u16,
            5 => 52,
            _ => return,
        };
        // 六分儀（shape 650）讓布地圖標出所在位置。
        let locate = which == 0 && self.count_of(&[Ok(0)], 650, -359, -359) > 0;
        self.show_picture(Picture::Sprite { shape, locate });
    }

    /// 走到聖者身邊；已經夠近或走得成回 true。
    fn approach_avatar(&mut self, who: &Value) -> bool {
        let Some(n) = self.npc_of(who).filter(|&n| n != 0 && !self.dead(n)) else { return false };
        let Some(avatar) = self.npcs.first().map(|a| a.pos) else { return false };
        let at = self.npcs[n].pos;
        if cheb(at, avatar) > 40 {
            self.events.push(Event::Approach { npc: n });
        } else if cheb(at, avatar) >= 10 {
            self.events.push(Event::PathRun { npc: n, to: avatar, run: None, always: false });
        }
        true
    }

    /// `fire_projectile(發射者, 方向 0–7, 飛彈, 傷害, …)`：直線飛 31 格，打到第一個 NPC 為止。
    fn fire_projectile(&mut self, from: &Value, dir: i64, points: i64, (weapon, missile): (i64, i64)) {
        const DIRS: [(i64, i64); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];
        let Some(start) = self.pos_of(from) else { return };
        let shooter = self.npc_of(from);
        let (dx, dy) = DIRS[dir.rem_euclid(8) as usize];
        let mut end = (start.0 + 31 * dx, start.1 + 31 * dy);
        for step in 1..=31 {
            let tile = (start.0 + step * dx, start.1 + step * dy);
            let hit = self.npcs.iter().enumerate().find(|(i, n)| Some(*i) != shooter && n.shape != 0 && (n.pos.0, n.pos.1) == tile && n.flags >> FLAG_DEAD & 1 == 0).map(|(i, _)| i);
            if let Some(t) = hit {
                self.damage(t, 0, points, 0);
                end = tile;
                break;
            }
        }
        let lift = if shooter.is_some() { SHOULDER } else { 0 };
        // 負的飛彈外形是看不見的一發（Exult `skip_render`）。
        let Ok(missile) = u16::try_from(missile) else { return };
        self.events.push(Event::Bolt { from: (start.0, start.1, start.2 + lift), to: end, weapon: weapon as u16, missile: Some(missile) });
    }

    /// 黑門的天象儀：依 `state`（0–9）重排太陽儀旁的八顆行星（Exult 的位移表）。
    fn set_orrery(&mut self, at: &Value, state: i64) {
        #[rustfmt::skip]
        const OFFSETS: [[(i64, i64); 8]; 10] = [
            [(2, -3), (3, -3), (1, -6), (6, -2), (7, -1), (8, 1), (-4, 8), (9, -2)],
            [(3, -1), (4, -1), (-5, -3), (3, 6), (7, 2), (4, 7), (-8, 4), (8, 5)],
            [(3, 1), (3, 2), (-3, 4), (-5, 4), (2, 7), (-2, 8), (-9, 1), (2, 9)],
            [(1, 3), (1, 4), (4, 3), (-5, -3), (-4, 6), (-7, 4), (-9, -1), (-4, 9)],
            [(-2, 3), (-2, 4), (5, -2), (5, -4), (-7, 2), (-8, 1), (-8, -4), (-8, 6)],
            [(-4, 1), (-5, 1), (-5, -3), (6, 3), (-7, -2), (-7, -4), (-7, -6), (-10, 1)],
            [(-4, 9), (-5, -1), (-3, 4), (-3, 6), (-6, -4), (-5, -6), (-7, -6), (-10, -2)],
            [(-4, 2), (-4, -3), (4, 3), (-6, 1), (-5, -5), (-3, -7), (-4, -8), (-8, -6)],
            [(-3, -3), (-3, -4), (5, -2), (-3, -5), (-1, -7), (0, -8), (-1, -9), (-5, -9)],
            [(0, -4), (0, -5), (1, -6), (1, -6), (1, -7), (1, -8), (1, -9), (-1, -10)],
        ];
        let (Some(offsets), Value::Array(a)) = (usize::try_from(state).ok().and_then(|s| OFFSETS.get(s)), at) else { return };
        let [x, y, z, ..] = a.as_slice() else { return };
        let (x, y, z) = (x.int(), y.int(), z.int());
        let near = |p: (i64, i64, i64), c: (i64, i64)| cheb(p, (c.0, c.1, 0)) <= 24;
        let Some(center) = self.objs.iter().find(|o| o.shape == 765 && !o.removed && near(o.pos, (x, y))).map(|o| (o.pos.0, o.pos.1)) else { return };
        for o in &mut self.objs {
            if o.shape == 988 && o.frame <= 7 && near(o.pos, center) {
                o.removed = true;
            }
        }
        for (frame, &(dx, dy)) in offsets.iter().enumerate() {
            self.objs.push(WorldObj { shape: 988, frame: frame as u8, quality: 0, pos: (x + dx, y + dy, z), removed: false, created: true, placed: true, temporary: false });
        }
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
            let near = self.find_near(at, shape, if anywhere { 20 } else { 1 }, false, false);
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
        self.lifted.clear();
    }

    /// 隊伍成員的 NPC 編號（不含主角）。
    /// 活著的隊友。死掉的保留隊伍旗標，復活後自然歸隊。
    pub fn party_list(&self) -> Vec<usize> {
        (1..self.npcs.len()).filter(|&n| self.npcs[n].flags >> FLAG_IN_PARTY & 1 != 0 && !self.dead(n)).collect()
    }

    /// 陣亡的隊友（保留著隊伍旗標）。
    pub fn dead_party(&self) -> Vec<usize> {
        (1..self.npcs.len()).filter(|&n| self.npcs[n].flags >> FLAG_IN_PARTY & 1 != 0 && self.dead(n)).collect()
    }

    /// 解除死亡和死時身上的狀態（Exult `Actor::resurrect`）：隱形、睡著、魅惑、詛咒、麻痺、中毒、保護。
    pub fn clear_death(&mut self, n: usize) {
        if let Some(i) = self.npcs.get_mut(n) {
            i.flags &= !(1 << FLAG_DEAD | 1 | 1 << 1 | 1 << 2 | 1 << 3 | 1 << 7 | 1 << 8 | 1 << 9);
            i.props[3] = i.props[0];
        }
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
        self.clear_death(n);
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
    /// Exult `popi` 用 `need_int_value`：字串 atoi、陣列取第一個，物件參照是位址
    /// （非零的大數）。劇情拿「找到的東西 < 8」之類的方式判斷有沒有找到。
    fn popi(&mut self) -> i64 {
        match self.pop().elem0() {
            Value::Ptr(n) => (1 << 24) + i64::from(n),
            v => v.need_int(),
        }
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

    /// `book_mode(item)`：之後的文字寫進書（或卷軸）裡。
    fn open_book(&mut self, v: &Value) {
        let shape = self.obj_of(v).and_then(|i| self.objs.get(i)).map_or(0, |o| o.shape as i64);
        // 蛇形文字寫的書，聖者還不會讀（`read` 旗標）時用蛇形字型。
        let read = self.npcs.first().is_some_and(|a| a.flags >> FLAG_READ & 1 != 0);
        let serpentine = matches!(shape, 705 | 707) && !read;
        self.reading = Some(Book { scroll: matches!(shape, 707 | 797), serpentine, serpent_isle: self.game == GameKind::SerpentIsle, text: String::new() });
    }

    /// 有還沒給玩家看的書頁就送出事件。
    fn show_book(&mut self) -> bool {
        let Some(book) = &mut self.reading else { return false };
        if book.text.is_empty() {
            return false;
        }
        let (scroll, serpentine, text) = (book.scroll, book.serpentine, std::mem::take(&mut book.text));
        self.events.push(Event::Book { scroll, serpentine, text });
        true
    }

    fn append_string(&mut self, s: &str) {
        self.string.get_or_insert_with(String::new).push_str(s);
    }

    /// `say`：把累積的字串依 `~` 分段，`*` 為額外的等待按鍵（Exult `say_string`）。
    fn say_string(&mut self) {
        let Some(text) = self.string.take() else { return };
        // 書本模式：整段收進書裡，不分成對話（Exult `show_book`）。
        if let Some(book) = &mut self.reading {
            if !book.text.is_empty() && !book.text.ends_with('*') {
                // 蛇島的卷軸每段之間換頁。
                book.text.push(if book.scroll && book.serpent_isle { '*' } else { '~' });
            }
            book.text.push_str(&text);
            return;
        }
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
            // 問問題或結束前，書要先讓玩家看完。
            if (self.awaiting_choice || self.awaiting_target || self.awaiting_number.is_some() || (self.frames.is_empty() && self.say_queue.is_empty())) && self.show_book() {
                return Stop::Click;
            }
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
                            next = next.saturating_add(1);
                        } else {
                            next = (next - 1).max(0);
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
                // 語音的字幕是另一個函式（Exult `do_speech`）：等回傳值放好再進去。
                if std::mem::take(&mut self.speech_due) {
                    self.call_function(SPEECH_TEXT, 1, Some(Value::Int(0)), false);
                    return Step::Continue;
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
                let n = if op == 0xc2 { self.popi() } else { u16op!() as i64 };
                let v = usize::try_from(n).map_or(0, |i| self.flag(i) as i64);
                self.pushi(v);
            }
            0x43 | 0xc3 => {
                let n = if op == 0xc3 { self.popi() } else { u16op!() as i64 };
                let v = self.popi() != 0;
                if let Ok(i) = usize::try_from(n) {
                    if i <= 65_535 {
                        self.set_flag(i, v);
                    }
                }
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
                let v = if off < 0 { self.statics.get(off.unsigned_abs() as usize).cloned() } else { self.fn_statics.get(&f.id).and_then(|s| s.get(off as usize)).cloned() };
                self.push(v.unwrap_or(Value::Int(0)));
            }
            0x51 => {
                let off = i16op!();
                let v = self.pop();
                if off < 0 {
                    let i = off.unsigned_abs() as usize;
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
            // 負數是真正的 NPC 或代號（-356 聖者、-357 隊伍……），不能指到排在後面的怪物。
            Value::Int(x) if x < 0 && -x < self.monster_base.map_or(self.npcs.len(), |b| b.min(self.npcs.len())) as i64 => Some((-x) as usize),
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
        self.last_monster = None;
        self.held = None;
        self.held_by = None;
        self.held_at = None;
    }

    /// 世界物件在 usecode 裡的參考值。
    pub fn obj_ref(index: usize) -> Value {
        Value::Ptr(OBJ_BASE + index as i32)
    }

    /// `v` 和聖者在兩個方向上各差幾格。
    fn apart(&self, v: &Value) -> Option<(i64, i64)> {
        let (x, y, _) = self.pos_of(v)?;
        let (ax, ay, _) = self.pos_of(&Value::Int(-356))?;
        Some((delta(ax, x).abs(), delta(ay, y).abs()))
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
            // `click_on_item` 的結果 `[物件或 0, x, y, z]`（Exult `get_position`）。
            if let [_, x, y, z] = a.as_slice() {
                if matches!((x, y, z), (Value::Int(_), Value::Int(_), Value::Int(_))) {
                    return Some((x.int(), y.int(), z.int()));
                }
            }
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
    fn find_near(&self, center: (i64, i64, i64), shape: i64, dist: i64, include_npcs: bool, include_eggs: bool) -> Vec<Value> {
        let cheb = |p: (i64, i64, i64)| cheb(p, center);
        let mut found: Vec<(i64, Value)> = Vec::new();
        for (i, o) in self.objs.iter().enumerate() {
            // 背包或容器裡的東西（暫存物件）不在地上：Exult 的 `find_nearby` 看不到。
            if o.removed || (o.created && !o.placed) || (shape >= 0 && o.shape as i64 != shape) || self.transient.contains_key(&i) {
                continue;
            }
            if !include_eggs && matches!(o.shape, 200 | 275) {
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
        if self.game == GameKind::SerpentIsle && func == 0x60a && cheb(at, to) <= 1 {
            return Value::Int(1);
        }
        // Exult：主角沒有路過去就回傳失敗，劇情才會改試別的位置。
        // `always` 的走位走不到也要照樣呼叫函式（事件換成失敗），所以事件還是要送出。
        let blocked = npc == 0 && !self.world_changed && self.reach.as_ref().is_some_and(|r| !r(at, to, self.pos_of(item)));
        self.path_blocked = blocked && !always;
        if self.path_blocked {
            return Value::Int(0);
        }
        let run = self.script_target(item).map(|t| (func.clamp(0, 0xffff) as u16, t, event));
        self.events.push(Event::PathRun { npc, to, run, always });
        // 走到一半才走不下去的，由遊戲端呼叫失敗函式。
        Value::Int((!blocked).into())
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
                let slot = match name {
                    "show_npc_face0" => 0,
                    "show_npc_face1" => 1,
                    _ => -1,
                };
                let arg = p(0);
                let shape = match arg.elem0() {
                    Value::Int(v) => {
                        let s = v.saturating_abs();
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
                    self.events.push(Event::Face { shape, frame: p(1).int(), slot });
                }
                Value::Undef
            }
            "remove_npc_face0" | "remove_npc_face1" => {
                self.events.push(Event::RemoveFaceSlot { slot: usize::from(name == "remove_npc_face1") });
                Value::Undef
            }
            "change_npc_face0" | "change_npc_face1" => {
                self.events.push(Event::FaceFrame { slot: usize::from(name == "change_npc_face1"), frame: p(0).int() });
                Value::Undef
            }
            "remove_npc_face" => {
                let shape = match p(0).elem0() {
                    Value::Int(v) => v.saturating_abs(),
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
            "game_day" => Value::Int(self.day),
            "game_hour" => Value::Int(self.hour),
            "game_minute" => Value::Int(self.minute),
            "part_of_day" => Value::Int(self.hour / 3),
            "get_item_flag" => {
                let f = p(1).int();
                if f == FLAG_SAILOR {
                    return self.sailor_ref();
                }
                if let Some(on) = self.barge_flag(&p(0), f) {
                    return Value::Int(on as i64);
                }
                if let (Some(i), FLAG_TEMPORARY) = (self.obj_of(&p(0)), f) {
                    return Value::Int(self.objs[i].temporary as i64);
                }
                if let Some(on) = self.derived_flag(&p(0), f) {
                    return Value::Int(on as i64);
                }
                Value::Int(self.npc_of(&p(0)).is_some_and(|n| (0..64).contains(&f) && self.npcs[n].flags >> f & 1 != 0) as i64)
            }
            "set_item_flag" | "clear_item_flag" => {
                let f = p(1).int();
                if f == FLAG_SAILOR {
                    self.sailor = (name == "set_item_flag").then(|| self.sailor_of(&p(0))).flatten();
                    return Value::Undef;
                }
                self.drive(&p(0), f, name == "set_item_flag");
                if let (Some(i), FLAG_TEMPORARY) = (self.obj_of(&p(0)), f) {
                    self.objs[i].temporary = name == "set_item_flag";
                }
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
                // 10 是性別（1 是女性），不在屬性表裡。
                Some(n) if p(1).int() == PROP_SEX => Value::Int(i64::from(self.is_female(n))),
                Some(n) => Value::Int(self.npcs[n].props.get(p(1).int() as usize).copied().unwrap_or(0)),
                // 物件只有生命值（蛇島結局的蛇像靠這個）。
                None => Value::Int(match self.obj_of(&p(0)) {
                    Some(i) if p(1).int() == 3 && self.hp_shapes.contains(&self.objs[i].shape) => self.objs[i].quality as i64,
                    _ => 0,
                }),
            },
            "set_npc_prop" => {
                if self.npc_of(&p(0)).is_none() && p(1).int() == 3 {
                    if let Some(i) = self.obj_of(&p(0)) {
                        if self.hp_shapes.contains(&self.objs[i].shape) {
                            self.objs[i].quality = (i64::from(self.objs[i].quality) + p(2).int()).clamp(0, 255) as u8;
                        }
                        return Value::Int(1);
                    }
                }
                if let Some(n) = self.npc_of(&p(0)) {
                    // 性別是直接設定，不是加減（Exult）。
                    if p(1).int() == PROP_SEX {
                        self.set_female(n, p(2).int() != 0);
                        return Value::Int(1);
                    }
                    let i = p(1).int() as usize;
                    let mut delta = p(2).int();
                    if i == 8 {
                        // Exult：經驗值給一半；銀種子的獎勵在原始資料裡是溢位的負數。
                        if delta < 0 {
                            delta = if delta >= i64::from(i16::MIN) { i64::from(delta as u16) } else { 0 };
                        }
                        delta /= 2;
                    }
                    if let Some(&old) = self.npcs[n].props.get(i) {
                        crate::combat::set_prop(&mut self.npcs[n].props, i, old + delta);
                    }
                    return Value::Int(1);
                }
                Value::Undef
            }
            "get_item_shape" => match self.obj_of(&p(0)) {
                Some(i) => Value::Int(self.objs[i].shape as i64),
                None => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].shape)),
            },
            "get_item_frame" => Value::Int(match self.npc_of(&p(0)) {
                Some(n) => self.npcs[n].frame & 31,
                None => self.obj_of(&p(0)).map_or(0, |i| self.objs[i].frame as i64),
            }),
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
                    self.world_changed |= self.objs[i].shape != shape;
                    self.objs[i].shape = shape;
                    if let Some(e) = self.entry_of(i) {
                        e.0 = shape;
                    }
                }
                Value::Int(1)
            }
            "set_item_frame" => {
                // 剛建出、遊戲端還沒生出來的怪物：改它出生時的影格。
                if let Some(n) = self.npc_of(&p(0)) {
                    let to = p(1).int().clamp(0, 255) as u8;
                    let mut unborn = false;
                    for e in &mut self.events {
                        if let Event::Spawn { npc, frame, .. } = e {
                            if *npc == n {
                                (*frame, unborn) = (to, true);
                            }
                        }
                    }
                    if !unborn {
                        self.pose(n, to, false);
                    }
                }
                if let Some(i) = self.obj_of(&p(0)) {
                    let frame = p(1).int().clamp(0, 255) as u8;
                    self.world_changed |= self.objs[i].frame != frame;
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
                    let (dx, dy) = (delta(a.0, b.0) as f64, delta(b.1, a.1) as f64);
                    let ang = dy.atan2(dx).to_degrees(); // 東 = 0°，北 = 90°
                    let oct = (((90.0 - ang) / 45.0).round() as i64).rem_euclid(8);
                    Value::Int(oct)
                }
                _ => Value::Int(0),
            },
            "get_distance" => match (self.pos_of(&p(0)), self.pos_of(&p(1))) {
                (Some(a), Some(b)) => Value::Int(cheb(a, b)),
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
                if let Some(target) = self.script_target(&p(1)).filter(|_| !self.path_blocked) {
                    self.events.push(Event::PathFail { run: (p(0).int().clamp(0, 0xffff) as u16, target, p(2).int()) });
                }
                Value::Undef
            }
            "sprite_effect" => {
                // (特效, tx, ty, dx, dy, 影格, 次數)
                let sprite = crate::effects::Sprite {
                    shape: false,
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
                        shape: false,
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
                    // Exult 當下就換回日程上的活動，同一段劇情接著會查它（蛇島毛皮匠收屍體）。
                    if let Some(info) = self.npcs.get_mut(n) {
                        info.schedule = info.scheduled.unwrap_or(info.schedule);
                    }
                    self.events.push(Event::RunSchedule { npc: n });
                }
                Value::Undef
            }
            // 物品在誰身上：NPC 或容器；地上的東西回 0。袋中袋在這裡是攤平的，直接回持有的人。
            "get_container" => match self.obj_of(&p(0)) {
                Some(i) if self.held == Some(i) => match self.held_by {
                    None => Value::Ptr(0),
                    Some(Ok(n)) => Value::Ptr(n as i32),
                    Some(Err(o)) => Self::obj_ref(o),
                },
                Some(i) => match self.transient.get(&i).map(|t| t.0) {
                    Some(Ok(n)) => Value::Ptr(n as i32),
                    Some(Err(o)) => Self::obj_ref(o),
                    None => Value::Int(0),
                },
                None => Value::Int(0),
            },
            "is_water" => Value::Int(self.is_water(&p(0)) as i64),
            "is_not_blocked" => Value::Int(self.is_not_blocked(&p(0), p(1).int(), p(2).int()) as i64),
            "get_weapon" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.weapon_of(n))),
            "remove_from_area" => {
                self.remove_from_area(p(0).int(), p(1).int(), &p(2), &p(3));
                Value::Undef
            }
            "revert_schedule" => {
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    self.events.push(Event::RevertSchedule { npc: n });
                }
                Value::Undef
            }
            "modify_schedule" => {
                let at = |i: usize| p(3).elem(i).int().clamp(0, 3071) as u16;
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    let (slot, kind) = (p(1).int().clamp(0, 7) as u8, p(2).int().clamp(0, 255) as u8);
                    self.events.push(Event::ModifySchedule { npc: n, slot, kind, at: (at(0), at(1)) });
                }
                Value::Undef
            }
            "set_polymorph" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let shape = p(1).int().clamp(0, 0x3ff) as u16;
                    self.npcs[n].shape = shape as i64;
                    self.events.push(Event::Polymorph { npc: n, shape });
                }
                Value::Undef
            }
            "set_opponent" => {
                if let (Some(n), Some(t)) = (self.npc_of(&p(0)), self.npc_of(&p(1))) {
                    self.events.push(Event::Opponent { npc: n, target: t });
                }
                Value::Undef
            }
            "set_oppressor" => {
                if let (Some(n), Some(t)) = (self.npc_of(&p(0)), self.npc_of(&p(1))) {
                    if n != t {
                        self.npcs[n].oppressor = t as i64;
                    }
                }
                Value::Undef
            }
            "get_oppressor" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].oppressor)),
            "set_attack_mode" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].attack_mode = p(1).int();
                }
                Value::Undef
            }
            "get_attack_mode" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].attack_mode)),
            "set_to_attack" => Value::Int(self.set_to_attack(&p(0), &p(1), p(2).int()) as i64),
            "attack_object" => Value::Int(self.attack_object(&p(0), &p(1), p(2).int()) as i64),
            "apply_damage" => {
                let target = p(3);
                if let Some(n) = self.npc_of(&target) {
                    self.damage(n, p(0).int(), p(1).int(), p(2).int());
                    Value::Int(1)
                } else {
                    // 閃電與靈體傷害打不壞物件（Exult）。
                    if p(1).int() > 0 && !matches!(p(2).int(), 3 | 5) {
                        self.detonate(&target);
                    }
                    Value::Int(self.obj_of(&target).is_some() as i64)
                }
            }
            "call_guards" => {
                self.events.push(Event::CallGuards);
                Value::Int(1)
            }
            "stop_arresting" => {
                self.events.push(Event::StopArresting);
                Value::Int(1)
            }
            "attack_avatar" => {
                self.events.push(Event::AttackAvatar);
                Value::Undef
            }
            "clone" => self.clone_npc(&p(0)),
            "wizard_eye" => {
                self.events.push(Event::WizardEye { ticks: p(0).int() });
                Value::Undef
            }
            "book_mode" => {
                self.open_book(&p(0));
                Value::Undef
            }
            "close_gumps" => {
                self.events.push(Event::CloseGumps);
                Value::Int(1)
            }
            // 影格含旋轉位元（32）。
            "set_item_frame_rot" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.pose(n, p(1).int().clamp(0, 255) as u8, true);
                }
                if let Some(i) = self.obj_of(&p(0)) {
                    let frame = p(1).int().clamp(0, 255) as u8;
                    self.world_changed |= self.objs[i].frame != frame;
                    self.objs[i].frame = frame;
                    if let Some(e) = self.entry_of(i) {
                        e.1 = frame;
                    }
                }
                Value::Undef
            }
            "get_item_frame_rot" => Value::Int(match self.npc_of(&p(0)) {
                Some(n) => self.npcs[n].frame,
                None => self.obj_of(&p(0)).map_or(0, |i| self.objs[i].frame as i64),
            }),
            "set_lift" => {
                let lift = p(1).int();
                if let (Some(i), true) = (self.obj_of(&p(0)), (0..20).contains(&lift)) {
                    self.objs[i].pos.2 = lift;
                }
                Value::Undef
            }
            "a_or_an" => {
                let vowel = matches!(p(0), Value::Str(ref s) if s.starts_with(|c| "aeiouyAEIOUY".contains(c)));
                Value::Str(if vowel { "an" } else { "a" }.into())
            }
            "can_avatar_reach_pos" => Value::Int(self.can_reach(&p(0)) as i64),
            "save_pos" => {
                if let Some(pos) = self.pos_of(&p(0)) {
                    self.saved_pos = Some((pos.0.clamp(0, 3071) as u16, pos.1.clamp(0, 3071) as u16, pos.2.clamp(0, 255) as u8));
                }
                Value::Undef
            }
            "teleport_to_saved_pos" => {
                if self.npc_of(&p(0)) == Some(0) {
                    // 沒記過就用 Exult 的預設地點。
                    let (x, y, z) = self.saved_pos.unwrap_or((719, 2608, 1));
                    self.events.push(Event::MoveParty { to: (x as i64, y as i64, z as i64) });
                }
                Value::Undef
            }
            "reset_conv_face" => {
                self.events.push(Event::ResetFace);
                Value::Undef
            }
            "set_conversation_slot" => {
                self.events.push(Event::FaceSlot { slot: p(0).int().clamp(0, 7) as usize });
                Value::Undef
            }
            "clear_item_say" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.events.push(Event::ClearSay { npc: n });
                }
                Value::Undef
            }
            "display_map" => {
                self.show_map(0);
                Value::Undef
            }
            "si_display_map" => {
                self.show_map(p(0).int());
                Value::Undef
            }
            "display_area" => {
                let v = p(0);
                if v.array_len() >= 3 {
                    let at = |i: usize| v.elem(i).int().clamp(0, 3071) as u16;
                    self.show_picture(Picture::Area { x: at(0), y: at(1) });
                }
                Value::Undef
            }
            "cause_light" => {
                self.events.push(Event::Light { minutes: (p(0).int() / 20).max(0) });
                Value::Undef
            }
            "ambient_light" => {
                self.events.push(Event::Ambient(p(0).int() == 0));
                Value::Undef
            }
            "infravision" => {
                if self.npc_of(&p(0)).is_some_and(|n| n == 0 || self.npcs[n].flags >> FLAG_IN_PARTY & 1 != 0) {
                    self.events.push(Event::Ambient(p(1).int() != 0));
                }
                Value::Undef
            }
            "set_camera" => {
                let target = p(0);
                let npc = self.npc_of(&target);
                if let Some(at) = self.pos_of(&target) {
                    self.events.push(Event::CloseGumps);
                    self.events.push(Event::Camera { npc, at: (at.0.clamp(0, 3071) as u16, at.1.clamp(0, 3071) as u16) });
                }
                Value::Undef
            }
            "view_tile" => {
                let v = p(0);
                if v.array_len() >= 2 {
                    let at = |i: usize| v.elem(i).int().clamp(0, 3071) as u16;
                    self.events.push(Event::Camera { npc: None, at: (at(0), at(1)) });
                }
                Value::Undef
            }
            "stop_time" => {
                self.events.push(Event::StopTime { ms: p(0).int().clamp(0, 10_000) * 250 });
                Value::Undef
            }
            "close_gump" => {
                if let Some(at) = self.obj_of(&p(0)).map(|i| self.objs[i].pos) {
                    self.events.push(Event::CloseGump { at });
                }
                Value::Undef
            }
            "sit_down" => {
                if let (Some(n), Some(at)) = (self.npc_of(&p(0)), self.obj_of(&p(1)).map(|i| self.objs[i].pos)) {
                    self.events.push(Event::Sit { npc: n, at });
                }
                Value::Undef
            }
            "flash_mouse" => {
                self.events.push(Event::Flash { shape: p(0).need_int() });
                Value::Undef
            }
            "armageddon" => {
                self.events.push(Event::Armageddon);
                Value::Undef
            }
            "approach_avatar" => Value::Int(self.approach_avatar(&p(0)) as i64),
            "get_music_track" => Value::Int(self.scene.music),
            "is_pc_inside" => Value::Int(self.scene.indoors as i64),
            "in_gump_mode" => Value::Int(self.scene.gumps as i64),
            "in_usecode" => {
                let busy = match self.npc_of(&p(0)) {
                    Some(n) => self.scene.busy_npcs.contains(&n),
                    None => self.obj_of(&p(0)).is_some_and(|i| self.scene.busy_at.contains(&self.objs[i].pos)),
                };
                Value::Int(busy as i64)
            }
            "get_item_weight" => Value::Int(self.obj_of(&p(0)).map_or(0, |i| self.facts.as_ref().and_then(|f| f.weights.get(self.objs[i].shape as usize)).map_or(0, |&w| w as i64))),
            "get_temperature" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].temperature)),
            "set_temperature" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].temperature = p(1).int();
                }
                Value::Undef
            }
            "mark_virtue_stone" => {
                if let (Some(i), Some(a)) = (self.obj_of(&p(0)), self.npcs.first()) {
                    let at = (a.pos.0.clamp(0, 3071) as u16, a.pos.1.clamp(0, 3071) as u16, a.pos.2.clamp(0, 255) as u8);
                    self.marks.insert(self.objs[i].frame, at);
                }
                Value::Undef
            }
            "recall_virtue_stone" => {
                if let Some((x, y, z)) = self.obj_of(&p(0)).and_then(|i| self.marks.get(&self.objs[i].frame).copied()) {
                    self.events.push(Event::CloseGumps);
                    self.events.push(Event::MoveParty { to: (x as i64, y as i64, z as i64) });
                }
                Value::Undef
            }
            "fire_projectile" => {
                self.fire_projectile(&p(0), p(1).int(), p(3).int(), (p(4).int(), p(2).int()));
                Value::Undef
            }
            "set_orrery" => {
                self.set_orrery(&p(0), p(1).int());
                Value::Undef
            }
            "get_barge" => self.barge_of(&p(0)).and_then(|b| self.barge_object(b)).unwrap_or(Value::Int(0)),
            "on_barge" => {
                let aboard = self
                    .barge_of(&Value::Ptr(0))
                    .and_then(|b| self.scene.barges.get(b))
                    .is_some_and(|b| self.npcs.iter().enumerate().filter(|(i, n)| *i == 0 || n.flags >> FLAG_IN_PARTY & 1 != 0).all(|(_, n)| b.contains(n.pos.0 as i32, n.pos.1 as i32)));
                Value::Int(aboard as i64)
            }
            "set_barge_dir" => {
                if let Some(b) = self.barge_of(&p(0)).and_then(|b| self.scene.barges.get(b)) {
                    self.events.push(Event::BargeTurn { pos: b.pos, dir: (p(1).int().rem_euclid(8) / 2) as u8 });
                }
                Value::Undef
            }
            "telekenesis" => {
                self.events.push(Event::Telekinesis { function: p(0).int().clamp(0, 0xffff) as u16 });
                Value::Undef
            }
            "add_to_keyring" => {
                self.keyring.insert(p(0).int().clamp(0, 0xffff) as u16);
                Value::Undef
            }
            "is_on_keyring" => Value::Int(u16::try_from(p(0).int()).is_ok_and(|k| self.keyring.contains(&k)) as i64),
            "remove_item" => {
                // 角色也能拿掉（聖者除外）。
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n > 0) {
                    self.npcs[n].pos = crate::state::LIMBO;
                    self.events.push(Event::Remove { npc: n });
                }
                if let Some(i) = self.obj_of(&p(0)) {
                    self.world_changed = true;
                    self.objs[i].removed = true;
                    if let Some((owner, at)) = self.transient.get(&i).copied() {
                        if let Some(it) = self.list_mut_of(owner).and_then(|l| l.get_mut(at)) {
                            it.2 = 0;
                        }
                    }
                }
                Value::Int(1)
            }
            "create_new_object" => self.create_object(p(0).int(), None, None, false),
            "create_new_object2" => {
                let at = self.pos_of(&p(1));
                let frame = (parms.len() >= 3).then(|| p(2).int()).filter(|&f| f >= 0);
                self.create_object(p(0).int(), at, frame, true)
            }
            "set_last_created" => {
                self.last_created = self.obj_of(&p(0));
                self.last_monster = None;
                // 劇情可能拿回傳值再呼叫 `remove_item`（清物品法術放不下時）。
                self.last_created.map_or(Value::Int(1), Self::obj_ref)
            }
            "update_last_created" if self.last_monster.is_some() => match (self.last_monster, self.pos_of(&p(0))) {
                (Some(n), Some(to)) => {
                    self.npcs[n].pos = to;
                    self.events.push(Event::MoveNpc { npc: n, to });
                    Value::Int(1)
                }
                _ => Value::Int(0),
            },
            // 用掉就忘掉（Exult 從堆疊取出）：之後的 -358 不能刪到上一次放好的東西。
            "update_last_created" => match (self.last_created.take(), self.pos_of(&p(0))) {
                (Some(i), Some(pos)) => {
                    let count = self.lift_out(i);
                    self.objs[i].pos = pos;
                    self.objs[i].placed = true;
                    if let Some(count) = count {
                        self.pile_up(i, count);
                    }
                    Value::Int(1)
                }
                // 給的不是位置（劇情用 -358）：`set_last_created` 拿起來的那件就這樣消失（Exult）。
                (Some(i), None) => {
                    self.lift_out(i);
                    self.objs[i].removed = true;
                    Value::Int(1)
                }
                _ => Value::Int(0),
            },
            "give_last_created" => {
                // 放進 NPC 或容器：世界裡不再出現。放成功才忘掉（Exult 從堆疊取出）。
                if let Some(i) = self.last_created {
                    let o = &self.objs[i];
                    let (shape, frame, quality, gone) = (o.shape, o.frame as i64, o.quality as i64, o.removed);
                    let owner = self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err));
                    if let (Some(owner), false) = (owner, gone) {
                        // 身上拿起來的要從原主那裡扣掉（蛇島坐牢時把東西收進箱子）；
                        // 地上的一堆，數量記在 quality 低 7 位元。
                        let carried = self.transient.contains_key(&i);
                        let (count, quality) = match self.lift_out(i) {
                            Some(count) => (count, quality),
                            None if !carried && self.stacks.contains(&shape) => ((quality & 0x7f).max(1), 0),
                            None => (1, quality),
                        };
                        // 地上的單件另起一筆，不和同款併成數量：併了就分不出哪個袋子裝著什麼。
                        let single = !carried && !self.stacks.contains(&shape) && shape != crate::state::KEY_SHAPE;
                        if let Some(list) = self.list_mut_of(owner) {
                            if single {
                                list.push((shape, frame.clamp(0, 255) as u8, 1, quality.clamp(0, 255) as u8));
                            } else {
                                add_items(list, count, shape.into(), frame, quality);
                            }
                        }
                        self.objs[i].removed = true;
                        self.last_created = None;
                    }
                }
                Value::Int(1)
            }
            // 走在 `path_run_usecode` 的路上時，Exult 回報假的「走向目的地」日程（32）：蛇島法庭靠它
            // 才不會把還在走的人又重排一次（Exult `get_schedule_type`）。
            "get_schedule_type" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| if self.game == GameKind::SerpentIsle && self.npcs[n].walking { WALK_TO_SCHEDULE } else { self.npcs[n].schedule })),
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
            // 在聖者附近（約一個畫面）且還能行動（Exult `can_act`）；物件只看距離。
            "npc_nearby" => {
                let near = self.apart(&p(0)).is_some_and(|(dx, dy)| dx <= 20 && dy <= 12);
                let can_act = self.npc_of(&p(0)).is_none_or(|n| self.npcs[n].flags & ((1 << 4) | (1 << 1) | (1 << 7)) == 0);
                Value::Int((near && can_act) as i64)
            }
            "npc_nearby2" => Value::Int(self.apart(&p(0)).is_some_and(|(dx, dy)| dx.max(dy) < 40) as i64),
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
                // 遮罩 0x10 才看得到蛋（Exult `Check_mask`）。
                let mut found = self.find_near(c, shape, p(2).int(), mask & 0x10 == 0 || shape == -359, mask & 0x10 != 0);
                // Exult 的遮罩：4 只要 NPC（指定了 shape 時單獨的 4 不算）、8 只要活著的 NPC。
                if mask & 8 != 0 || (mask & 4 != 0 && (shape <= 0 || mask != 4)) {
                    found.retain(|v| matches!(v, Value::Ptr(p) if *p < OBJ_BASE));
                }
                Value::Array(found)
            }
            "find_nearest" => {
                let Some(c) = self.pos_of(&p(0)) else { return Value::Int(0) };
                self.find_near(c, p(1).int(), p(2).int(), false, false).into_iter().next().unwrap_or(Value::Int(0))
            }
            "find_nearby_avatar" => {
                let c = self.npcs.first().map_or((0, 0, 0), |a| a.pos);
                Value::Array(self.find_near(c, p(0).int(), 24, false, false))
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
                    // 身上的東西：清單裡記的（多半是執行前的樣子）、現在的、取出事件時的都停一次，
                    // 熄火把這種先換外形再喊停的才停得到。
                    if let ScriptTarget::Obj(i) = t {
                        self.events.extend(self.listed(i).map(Event::HaltScripts));
                        self.events.extend(self.carried(i).map(Event::HaltScripts));
                    }
                    self.events.push(Event::HaltScripts(t));
                }
                Value::Int(1)
            }
            "init_conversation" | "end_conversation" => {
                self.events.push(Event::RemoveFace { shape: -1 });
                Value::Undef
            }
            // 與畫面、音效、移動、日程排程相關：對話流程不需要，安靜地忽略。
            // 第二種多帶一個發聲的物件；音量不隨距離變。
            "play_sound_effect" | "play_sound_effect2" => {
                self.events.push(Event::Sfx(p(0).int()));
                Value::Int(1)
            }
            // Exult 用這兩個要引擎重算光源和調色盤；我們每次重畫都照當下的物品外形與時鐘算，不用做事。
            "set_time_palette" | "set_light" => Value::Int(1),
            "run_endgame" => {
                self.events.push(Event::Endgame(p(0).int() != 0));
                Value::Int(1)
            }
            "start_speech" | "start_blocking_speech" => {
                let Ok(track) = usize::try_from(p(0).int()) else {
                    self.events.push(Event::RemoveFace { shape: -1 });
                    return Value::Int(0);
                };
                self.speech_track = track as i64;
                self.speech_due = true;
                self.events.push(Event::Speech(track));
                Value::Int(1)
            }
            "get_speech_track" => Value::Int(self.speech_track),
            "set_weather" => {
                self.set_weather = Some(p(0).int());
                Value::Int(1)
            }
            "get_weather" => Value::Int(self.weather),
            "play_music" => {
                // play_music(曲號, 物件)：低 8 位元是曲號（255 = 停止），第 8 位元是要不要重複（同 Exult）。
                // 樂器演奏的短曲沒有這個位元，只播一次。
                let v = p(0).int();
                self.music = Some((v & 0xff, v & 0x100 != 0));
                Value::Undef
            }
            "reduce_health" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    // 怪物資料的免疫、弱點、打不死照算（Exult `reduce_health`）。
                    let info = self.facts.as_ref().and_then(|f| self.npcs.get(n).and_then(|v| f.monsters.get(&u16::try_from(v.shape).ok()?)));
                    let lost = crate::combat::resisted(info, p(1).int(), u8::try_from(p(2).int()).unwrap_or(0));
                    self.lose_health(n, lost);
                    if lost > 0 {
                        self.events.push(Event::Wounded { npc: n, lost, kind: u8::try_from(p(2).int()).unwrap_or(0) });
                    }
                } else if let Some(i) = self.obj_of(&p(0)) {
                    let has_hp = self.hp_shapes.contains(&self.objs[i].shape);
                    let (shape, frame) = (self.objs[i].shape, self.objs[i].frame);
                    let at = self.pos_of(&p(0));
                    if crate::breakable::wound(has_hp, shape, frame, &mut self.objs[i].quality, p(1).int(), p(2).int()) {
                        if let Some((x, y, z)) = at {
                            self.events.push(Event::Destroy { at: (x.clamp(0, 3071) as u16, y.clamp(0, 3071) as u16, z.clamp(0, 255) as u8), shape, frame });
                        }
                    }
                }
                Value::Int(1)
            }
            "click_on_item" => match self.frames.last() {
                // 武器打中時不用點選，目標就是被打中的（Exult `click_on_item` 的 `weapon` 特例）。
                Some(f) if f.eventid == 4 && !matches!(f.caller, Value::Int(0) | Value::Undef) => {
                    let item = f.caller.clone();
                    let at = self.pos_of(&item).unwrap_or_default();
                    click_result(item, at)
                }
                _ => {
                    self.awaiting_target = true;
                    Value::Undef
                }
            },
            "count_objects" => {
                let owners = self.owners_of(&p(0));
                Value::Int(self.count_of(&owners, p(1).int(), p(3).int(), p(2).int()))
            }
            // add_cont_items 回傳「放不下的數量」（Exult）：沒有容量限制，放得進就是 0。
            // 回傳非零的話，蛇島的傳送風暴會以為沒放成，同一件東西再發給主角和隊伍。
            "add_cont_items" => {
                let owner = self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err));
                if let Some(w) = owner {
                    if !self.merge_key(w, p(1).int(), p(2).int(), p(4).int(), p(3).int()) {
                        if let Some(list) = self.list_mut_of(w) {
                            add_items(list, p(1).int(), p(2).int(), p(4).int(), p(3).int());
                        }
                    }
                }
                Value::Int(0)
            }
            // add_party_items 回傳拿到東西的隊員。
            "add_party_items" => {
                let (qty, shape) = (p(0).int(), p(1).int());
                if self.merge_key(Ok(0), qty, shape, p(3).int(), p(2).int()) {
                    return Value::Array(vec![Value::Ptr(0)]);
                }
                match self.list_mut_of(Ok(0)) {
                    Some(list) if qty > 0 && shape >= 0 => {
                        add_items(list, qty, shape, p(3).int(), p(2).int());
                        Value::Array(vec![Value::Ptr(0)])
                    }
                    _ => Value::Array(Vec::new()),
                }
            }
            // remove_cont_items 有多少拿多少、回傳拿掉的數量；全隊版本不夠就不動，回傳成敗。數量 -359 是全部。
            "remove_cont_items" | "remove_party_items" => {
                let o = if name == "remove_cont_items" { 1 } else { 0 };
                let whole_party = o == 0 || p(0).int() == -357;
                let owners = if whole_party { self.party_owners() } else { self.owners_of(&p(0)) };
                let (shape, quality, frame) = (p(o + 1).int(), p(o + 2).int(), p(o + 3).int());
                let have = self.count_of(&owners, shape, frame, quality);
                let want = match p(o).int() {
                    -359 => have,
                    n => n.max(0),
                };
                let take = if whole_party { want } else { want.min(have) };
                let done = take > 0 && self.remove_of(&owners, take, shape, frame, quality);
                Value::Int(match (done, whole_party) {
                    (false, _) => 0,
                    (true, true) => 1,
                    (true, false) => take,
                })
            }
            "get_skin_colour" => Value::Int(0),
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
            "roll_to_win" => {
                let (attack, defend) = (p(0).int(), p(1).int());
                Value::Int(crate::combat::roll_to_win(attack, defend, &mut |n| self.rand(i64::from(n)) as u32) as i64)
            }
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
        vm.hp_shapes = (0..1024).filter(|&s| matches!(infos.get(s).class, 4 | 6)).collect();
        Ok(vm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 劇情裡稱呼聖者用的是 `get_npc_name(-356)`。
    #[test]
    fn object_refs_compare_as_large_numbers() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        for (v, want) in [(Value::Ptr(0), 1 << 24), (Value::Array(vec![Value::Ptr(3)]), (1 << 24) + 3), (Value::Str("12".into()), 12), (Value::Array(Vec::new()), 0)] {
            vm.push(v);
            assert_eq!(vm.popi(), want);
        }
    }

    #[test]
    fn run_schedule_restores_the_activity_at_once() {
        // run_schedule(npc 1)，接著回傳 get_schedule_type(npc 1)。
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        vm.npcs.push(NpcInfo { schedule: 3, scheduled: Some(7), ..Default::default() });
        let call = |vm: &mut Vm, name: &str| {
            let id = (0..0x400).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).expect("intrinsic");
            vm.stack.push(Value::Int(-1));
            vm.call_intrinsic(id, 1)
        };
        call(&mut vm, "run_schedule");
        assert_eq!(call(&mut vm, "get_schedule_type"), Value::Int(7));
    }

    #[test]
    fn an_npc_on_a_usecode_path_reports_the_walking_schedule() {
        // 蛇島法庭靠這個才不會把還在走的人又排一次。
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        vm.npcs.push(NpcInfo { schedule: 15, ..Default::default() });
        let id = (0..0x400).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some("get_schedule_type")).expect("intrinsic");
        vm.stack.push(Value::Int(-1));
        assert_eq!(vm.call_intrinsic(id, 1), Value::Int(15));
        vm.npcs[1].walking = true;
        vm.stack.push(Value::Int(-1));
        assert_eq!(vm.call_intrinsic(id, 1), Value::Int(32));
    }

    #[test]
    fn rotated_frames_still_match() {
        assert!(matches_item(&(892, 7 | 32, 1, 0), 892, 7, -359));
        assert!(!matches_item(&(892, 8 | 32, 1, 0), 892, 7, -359));
    }

    #[test]
    fn approaching_from_far_away_starts_at_the_screen_edge() {
        // 多斯卡獵犬的哨子：遠處的 NPC 要從畫面邊緣出現，近處的照常走過來。
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo { pos: (100, 100, 0), ..Default::default() });
        vm.npcs.push(NpcInfo { pos: (900, 900, 0), ..Default::default() });
        vm.npcs.push(NpcInfo { pos: (120, 100, 0), ..Default::default() });
        assert!(vm.approach_avatar(&Value::Int(-1)));
        assert!(matches!(vm.events[..], [Event::Approach { npc: 1 }]));
        vm.events.clear();
        assert!(vm.approach_avatar(&Value::Int(-2)));
        assert!(matches!(vm.events[..], [Event::PathRun { npc: 2, .. }]));
    }

    #[test]
    fn npcs_without_their_own_function_use_their_shape() {
        // 多斯卡獵犬（編號 269）沒有 0x400 + 269，Exult 讓它走 shape 的函式（0x36a）。
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        for _ in 0..270 {
            vm.npcs.push(NpcInfo { shape: 0x500, ..Default::default() });
        }
        assert_eq!(vm.npc_function(269), 0x500);
        // 編號小的 NPC 永遠用自己的；就算沒有那個函式也不改道。
        assert_eq!(vm.npc_function(3), 0x403);
    }

    #[test]
    fn unreachable_walks_fail_at_once() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo::default());
        let to = (10, 20, 0);
        assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, false), Value::Int(1));
        vm.events.clear();
        vm.set_reach(Box::new(|_, _, _| false));
        assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, false), Value::Int(0));
        assert!(vm.events.is_empty() && vm.path_blocked);
        assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, true), Value::Int(0));
        assert!(matches!(vm.events[..], [Event::PathRun { always: true, .. }]), "照樣要跑失敗函式");
        // 同一段劇情改過世界（開門）之後，舊地圖不算數。
        vm.world_changed = true;
        assert_eq!(vm.path_run(0, to, 0x500, &Value::Int(0), 1, false), Value::Int(1));
        // NPC 的走位不受影響。
        assert_eq!(vm.path_run(1, to, 0x500, &Value::Int(0), 1, false), Value::Int(1));
    }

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
    fn click_results_carry_the_position() {
        let vm = Vm::new(GameKind::BlackGate, &[]);
        for item in [Value::Int(0), Value::Ptr(3)] {
            assert_eq!(vm.pos_of(&click_result(item, (10, 20, 1))), Some((10, 20, 1)));
        }
        assert_eq!(vm.pos_of(&Value::Array(vec![Value::Int(10), Value::Int(20), Value::Int(1)])), Some((10, 20, 1)));
    }

    #[test]
    fn music_repeats_only_when_asked() {
        // play_music(曲號, 物件)：豎琴是 58，只播一次；帶第 8 位元的才重複。
        for (value, want) in [(58u16, (58, false)), (0x100 | 31, (31, true)), (0xff, (255, false))] {
            let [lo, hi] = value.to_le_bytes();
            let uc = one_function(0x500, b"\0", 0, 0, &[0x1f, 0, 0, 0x1f, lo, hi, 0x39, 0x2e, 0, 2, 0x25]);
            let mut vm = Vm::new(GameKind::BlackGate, &uc);
            assert!(vm.start(0x500, Value::Undef, 1, &[]).is_ok());
            vm.run();
            assert_eq!(vm.music, Some(want));
        }
    }

    #[test]
    fn container_items_report_what_exult_reports() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        let mut call = |name: &str, args: &[i64]| {
            let id = (0..1024).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap();
            args.iter().rev().for_each(|&a| vm.pushi(a));
            let r = vm.call_intrinsic(id, args.len());
            (r, vm.inv.iter().filter(|i| i.0 == 419).map(|i| i.2).sum::<u16>())
        };
        // 加成功＝放不下 0 件；不能回傳非零，否則傳送風暴會再發一份。
        assert_eq!(call("add_cont_items", &[-356, 2, 419, -359, -359]), (Value::Int(0), 2));
        assert_eq!(call("add_party_items", &[1, 419, -359, -359]), (Value::Array(vec![Value::Ptr(0)]), 3));
        assert_eq!(call("remove_cont_items", &[-356, 5, 419, -359, -359]), (Value::Int(3), 0));
        assert_eq!(call("remove_cont_items", &[-356, 1, 419, -359, -359]), (Value::Int(0), 0));
        call("add_cont_items", &[-356, 4, 419, -359, -359]);
        assert_eq!(call("remove_party_items", &[5, 419, -359, -359]), (Value::Int(0), 4));
        assert_eq!(call("remove_party_items", &[-359, 419, -359, -359]), (Value::Int(1), 0));
    }

    #[test]
    fn a_key_given_to_someone_with_the_key_ring_joins_the_ring() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        assert!(!vm.merge_key(Ok(0), 1, 641, 0, 63), "沒有鑰匙環就照常拿著");
        add_items(&mut vm.inv, 1, 485, 0, 0);
        assert!(!vm.merge_key(Ok(0), 1, 641, 22, 63), "火、冰、黑岩鑰匙不上環");
        assert!(vm.merge_key(Ok(0), 1, 641, 0, 63));
        assert!(vm.keyring.contains(&63));
        assert!(!vm.merge_key(Ok(0), 1, 641, 0, 63), "已經在環上的鑰匙留成實體");
        assert!(!vm.merge_key(Ok(0), 1, 623, 0, 64), "只有鑰匙");
    }

    #[test]
    fn an_item_in_a_list_can_be_the_target() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo { pos: (5, 6, 0), ..Default::default() });
        add_items(&mut vm.inv, 1, 955, 1, 0);
        add_items(&mut vm.inv, 1, 623, 0, 0);
        vm.awaiting_target = true;
        vm.stack.push(Value::Int(0));
        vm.provide_item_target(Ok(0), 9);
        assert!(vm.awaiting_target, "沒有那一件就繼續等");
        vm.provide_item_target(Ok(0), 1);
        assert!(!vm.awaiting_target);
        let i = vm.objs.len() - 1;
        assert_eq!((vm.objs[i].shape, vm.objs[i].pos), (623, (5, 6, 0)));
        assert_eq!(vm.transient.get(&i), Some(&(Ok(0), 1)));
    }

    #[test]
    fn a_carried_item_keeps_its_identity() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        add_items(&mut vm.inv, 1, 607, 3, 0);
        add_items(&mut vm.inv, 1, 607, 4, 0);
        let first = vm.items_of(Ok(0), 607, 3, -359);
        assert_eq!(vm.items_of(Ok(0), 607, 3, -359), first);
        assert_ne!(vm.items_of(Ok(0), 607, 4, -359), first);
        // 被呼叫的那件（`item`）和在清單裡查到的是同一件。
        vm.load_objects(vec![WorldObj { shape: 607, frame: 4, quality: 0, pos: (0, 0, 0), removed: false, created: false, placed: false, temporary: false }]);
        vm.transient.clear();
        vm.held = Some(0);
        vm.held_at = Some(1);
        assert_eq!(vm.items_of(Ok(0), 607, 4, -359), vec![Vm::obj_ref(0)]);
        assert_eq!(vm.carried(0), Some(ScriptTarget::Carried { owner: Ok(0), shape: 607, frame: 4, quality: 0 }));
        // 排了計時器之後才改 quality 的（火把記剩多久）：照改過的認。
        vm.events.push(Event::Script { target: ScriptTarget::Obj(0), ops: Vec::new(), delay: 20 });
        vm.objs[0].quality = 42;
        let later = ScriptTarget::Carried { owner: Ok(0), shape: 607, frame: 4, quality: 42 };
        assert!(matches!(vm.drain_events().first(), Some(Event::Script { target, .. }) if *target == later));
        vm.objs[0].quality = 0;
        let other = vm.items_of(Ok(0), 607, 3, -359);
        let other = other.first().and_then(|v| vm.obj_of(v));
        assert_eq!(other.and_then(|i| vm.carried(i)), Some(ScriptTarget::Carried { owner: Ok(0), shape: 607, frame: 3, quality: 0 }));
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
    fn created_objects_take_the_given_spot_and_monsters_are_npcs() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        vm.facts = Some(WorldFacts {
            col: Arc::new(Collision::empty()),
            infos: Arc::new(ShapeInfos::default()),
            weapons: Arc::default(),
            armor: Arc::default(),
            immunity: Arc::default(),
            weights: Arc::default(),
            monsters: Arc::new([(495, crate::monsters::MonsterInfo { strength: 7, ..Default::default() })].into()),
        });
        vm.create_object(318, Some((10, 20, 0)), Some(3), true);
        assert!(vm.objs.first().is_some_and(|o| o.placed && o.pos == (10, 20, 0) && o.frame == 3));
        // 有怪物資料的 shape 生出 NPC：鏡頭、行程、變形才有對象。
        let cat = vm.create_object(495, Some((2967, 32, 0)), None, true);
        assert_eq!(vm.npc_of(&cat), Some(1));
        assert!(vm.npcs.get(1).is_some_and(|n| n.shape == 495 && n.schedule == 15 && n.pos == (2967, 32, 0)));
        assert!(matches!(vm.events.last(), Some(Event::Spawn { npc: 1, shape: 495, at: Some((2967, 32, 0)), .. })));
        // 數值上下浮動，生命等於力量；沒寫的最少是 1。
        let p = vm.npcs[1].props;
        assert!((1..=13).contains(&p[0]) && p[3] == p[0]);
        assert_eq!((p[1], p[2], p[4]), (1, 1, 1));
        assert_eq!(vm.objs.len(), 1);
    }

    #[test]
    fn map_queries_use_the_facts_from_the_game() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo::default());
        let at = |x: i64, y: i64, z: i64| Value::Array(vec![Value::Int(x), Value::Int(y), Value::Int(z)]);
        assert!(!vm.is_water(&at(5, 5, 0)) && vm.is_not_blocked(&at(5, 5, 0), 1, 0), "沒給地圖：沒有水、放得下");
        let mut col = Collision::empty();
        col.add_water(5, 5);
        col.add_solid(10, 10, 0, 2);
        vm.facts = Some(WorldFacts {
            col: Arc::new(col),
            infos: Arc::new(ShapeInfos::default()),
            weapons: Arc::new([(623, 5)].into()),
            armor: Arc::default(),
            immunity: Arc::default(),
            weights: Arc::default(),
            monsters: Arc::default(),
        });
        assert!(vm.is_water(&at(5, 5, 0)));
        assert!(!vm.is_water(&at(6, 5, 0)));
        assert!(vm.is_not_blocked(&at(5, 5, 0), 1, 0), "水面不擋");
        assert!(!vm.is_not_blocked(&at(10, 10, 0), 1, 0), "有東西");
        assert!(vm.is_not_blocked(&at(10, 10, 2), 1, 0), "疊在那東西上面");
        assert!(!vm.is_not_blocked(&at(20, 20, 2), 1, 0), "懸空");
        vm.npcs[0].pos = (30, 30, 0);
        assert!(!vm.is_not_blocked(&at(30, 30, 0), 1, 0), "有人站著");

        // 手上拿的武器；火把（不在武器表）不算。
        use crate::monsters::slot;
        vm.worn.insert(0, vec![(slot::LHAND, 595, 0)]);
        assert_eq!(vm.weapon_of(0), 0);
        vm.worn.insert(0, vec![(slot::NECK, 955, 0), (slot::BOTH, 623, 0)]);
        assert_eq!(vm.weapon_of(0), 623);
    }

    #[test]
    fn npc_nearby_needs_to_be_on_screen_and_able_to_act() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        let at = |x: i64, flags: u64| NpcInfo { pos: (x, 100, 0), flags, ..Default::default() };
        vm.npcs.extend([at(100, 0), at(102, 0), at(400, 0), at(101, 1 << 1)]);
        let id = (0..256).find(|&i| GameKind::BlackGate.intrinsic_name(i) == Some("npc_nearby")).unwrap_or(0);
        let mut near = |n: i32| {
            vm.stack.push(Value::Ptr(n));
            vm.call_intrinsic(id, 1).int()
        };
        assert_eq!((near(1), near(2), near(3)), (1, 0, 0));
    }

    #[test]
    fn remove_from_area_marks_only_what_lies_on_the_ground() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo { pos: (12, 12, 0), ..Default::default() });
        add_items(&mut vm.inv, 1, 700, 0, 0);
        let obj = |shape: u16, x: i64| WorldObj { shape, frame: 0, quality: 0, pos: (x, 12, 0), removed: false, created: false, placed: false, temporary: false };
        vm.load_objects(vec![obj(700, 12), obj(700, 90), obj(701, 12)]);
        let carried = vm.items_of(Ok(0), 700, -359, -359);
        assert_eq!(carried.len(), 1);
        let corner = |v: i64| Value::Array(vec![Value::Int(v), Value::Int(v)]);
        vm.remove_from_area(700, 0, &corner(10), &corner(20));
        assert_eq!(vm.objs.iter().map(|o| o.removed).collect::<Vec<_>>(), vec![true, false, false, false]);
        assert_eq!(vm.drain_events(), vec![Event::RemoveArea { shape: 700, frame: 0, from: (10, 10), to: (20, 20) }]);
    }

    #[test]
    fn a_spell_can_delete_a_thing_or_aim_at_it() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        let field = WorldObj { shape: 895, frame: 0, quality: 0, pos: (40, 50, 1), removed: false, created: false, placed: false, temporary: false };
        vm.load_objects(vec![field]);
        let thing = Value::Ptr(OBJ_BASE);
        let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
        vm.stack.push(thing);
        vm.call_intrinsic(id("set_last_created"), 1);
        vm.stack.push(Value::Int(-358));
        vm.call_intrinsic(id("update_last_created"), 1);
        assert!(vm.objs[0].removed);

        // 放好之後的 -358（蛇島 0x998 放不下時）不能把它刪掉。
        vm.objs[0].removed = false;
        vm.stack.push(Value::Ptr(OBJ_BASE));
        vm.call_intrinsic(id("set_last_created"), 1);
        vm.stack.push(Value::Array(vec![Value::Int(41), Value::Int(50), Value::Int(1)]));
        vm.call_intrinsic(id("update_last_created"), 1);
        vm.stack.push(Value::Int(-358));
        vm.call_intrinsic(id("update_last_created"), 1);
        assert!(!vm.objs[0].removed);
    }

    #[test]
    fn sex_is_set_not_added_and_others_things_are_not_takeable() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        vm.npcs.push(NpcInfo::default());
        // 天生是女的：查到女的，設兩次男的結果還是男的。
        vm.born_female.insert(1);
        assert!(vm.is_female(1));
        vm.set_female(1, false);
        vm.set_female(1, false);
        assert!(!vm.is_female(1));
        vm.set_female(1, true);
        assert!(vm.is_female(1) && vm.npcs[1].flags >> FLAG_SEX_CHANGED & 1 == 0);
        vm.set_female(0, true);
        assert!(vm.is_female(0) && vm.female);
        add_items(&mut vm.inv, 1, 700, 0, 0);
        add_items(&mut vm.inv, 1, 701, 0, 0);
        vm.carried_owned.insert((Ok(0), 1));
        let mine = vm.items_of(Ok(0), 700, -359, -359);
        let theirs = vm.items_of(Ok(0), 701, -359, -359);
        assert_eq!(vm.derived_flag(&mine[0], 11), Some(true));
        assert_eq!(vm.derived_flag(&theirs[0], 11), Some(false));
    }

    #[test]
    fn piles_keep_their_count_when_put_into_containers() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        vm.npcs.push(NpcInfo::default());
        vm.stacks.insert(644);
        let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
        let give = |vm: &mut Vm, item: Value| {
            vm.stack.push(item);
            vm.call_intrinsic(id("set_last_created"), 1);
            vm.stack.push(Value::Int(-1));
            vm.call_intrinsic(id("give_last_created"), 1);
        };
        // 地上的一堆（數量在 quality）、和帶 quality 的單件。
        vm.objs.push(WorldObj { shape: 644, frame: 0, quality: 37, pos: (1, 1, 0), removed: false, created: false, placed: false, temporary: false });
        vm.objs.push(WorldObj { shape: 700, frame: 0, quality: 12, pos: (1, 1, 0), removed: false, created: false, placed: false, temporary: false });
        give(&mut vm, Value::Ptr(OBJ_BASE));
        give(&mut vm, Value::Ptr(OBJ_BASE + 1));
        assert_eq!(vm.npcs[1].items.iter().map(|i| (i.0, i.2, i.3)).collect::<Vec<_>>(), [(644, 37, 0), (700, 1, 12)]);
        // 放好之後就忘掉（Exult 取出堆疊）：之後不能再動到它。
        assert!(vm.last_created.is_none());
        // 劇情現做一堆再給人（獎賞、找零）。
        vm.stack.push(Value::Int(644));
        vm.call_intrinsic(id("create_new_object"), 1);
        let made = Value::Ptr(OBJ_BASE + 2);
        vm.stack.push(Value::Int(80));
        vm.stack.push(made);
        vm.call_intrinsic(id("set_item_quantity"), 2);
        vm.stack.push(Value::Int(-1));
        vm.call_intrinsic(id("give_last_created"), 1);
        assert_eq!(vm.npcs[1].items[0].2, 37 + 80);
    }

    #[test]
    fn giving_a_carried_item_away_takes_it_from_the_owner() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        vm.npcs.push(NpcInfo::default());
        add_items(&mut vm.inv, 1, 700, 0, 0);
        let held = vm.items_of(Ok(0), 700, -359, -359);
        let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
        vm.stack.push(held[0].clone());
        vm.call_intrinsic(id("set_last_created"), 1);
        vm.stack.push(Value::Int(-1));
        vm.call_intrinsic(id("give_last_created"), 1);
        assert_eq!(vm.inv[0].2, 0, "身上沒有了");
        assert_eq!(vm.npcs[1].items.iter().map(|i| (i.0, i.2)).collect::<Vec<_>>(), [(700, 1)]);
    }

    #[test]
    fn a_spell_can_knock_things_out_of_someones_hands() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        add_items(&mut vm.inv, 1, 700, 0, 0);
        let held = vm.items_of(Ok(0), 700, -359, -359);
        let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
        vm.stack.push(held[0].clone());
        vm.call_intrinsic(id("set_last_created"), 1);
        vm.stack.push(Value::Array(vec![Value::Int(41), Value::Int(50), Value::Int(1)]));
        vm.call_intrinsic(id("update_last_created"), 1);
        assert_eq!(vm.inv[0].2, 0, "身上沒有了");
        let o = &vm.objs[0];
        assert!(o.created && o.placed && !o.removed && o.pos == (41, 50, 1));
        assert_eq!(vm.take_lifted(), vec![(0, Ok(0), 0)]);
    }

    #[test]
    fn a_big_pile_comes_out_a_hundred_at_a_time() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo::default());
        let mut infos = ShapeInfos::default();
        infos.0.resize_with(1024, Default::default);
        infos.0[644].class = 3;
        vm.facts = Some(WorldFacts {
            col: Arc::new(Collision::empty()),
            infos: Arc::new(infos),
            weapons: Arc::default(),
            armor: Arc::default(),
            immunity: Arc::default(),
            weights: Arc::default(),
            monsters: Arc::default(),
        });
        add_items(&mut vm.inv, 300, 644, 0, 0);
        let held = vm.items_of(Ok(0), 644, -359, -359);
        let id = |name| (0..512).find(|&i| GameKind::SerpentIsle.intrinsic_name(i) == Some(name)).unwrap_or(0);
        vm.stack.push(held[0].clone());
        vm.call_intrinsic(id("set_last_created"), 1);
        vm.stack.push(Value::Array(vec![Value::Int(41), Value::Int(50), Value::Int(1)]));
        vm.call_intrinsic(id("update_last_created"), 1);
        assert_eq!(vm.inv[0].2, 0);
        assert_eq!(vm.objs.iter().map(|o| o.quality).collect::<Vec<_>>(), vec![100, 100, 100], "一個都不能少");
    }

    #[test]
    fn the_sailor_is_remembered_not_flagged() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo::default());
        let id = |name| (0..512).find(|&i| GameKind::BlackGate.intrinsic_name(i) == Some(name)).unwrap_or(0);
        let sails = WorldObj { shape: 251, frame: 5, quality: 14, pos: (10, 10, 5), removed: false, created: false, placed: false, temporary: false };
        vm.objs.push(sails.clone());
        vm.stack.push(Value::Int(20));
        vm.stack.push(Vm::obj_ref(0));
        vm.call_intrinsic(id("set_item_flag"), 2);
        // 下一次執行：船帆排在別的位置。
        vm.objs = vec![WorldObj { shape: 700, ..sails.clone() }, sails];
        assert_eq!(vm.sailor_ref(), Vm::obj_ref(1));
    }

    #[test]
    fn scripted_combat_hurts_and_aims() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::SerpentIsle, &uc);
        vm.npcs.push(NpcInfo { props: [30, 0, 0, 30, 0, 0, 0, 0, 0, 0], ..Default::default() });
        vm.npcs.push(NpcInfo { props: [30, 0, 0, 200, 0, 0, 0, 0, 0, 0], ..Default::default() });
        let (avatar, other) = (Value::Ptr(0), Value::Ptr(1));
        assert!(!vm.set_to_attack(&avatar, &other, 547), "不知道是不是武器就不瞄準");
        vm.facts = Some(WorldFacts {
            col: Arc::new(Collision::empty()),
            infos: Arc::new(ShapeInfos::default()),
            weapons: Arc::new([(547, 10)].into()),
            armor: Arc::default(),
            immunity: Arc::default(),
            weights: Arc::default(),
            monsters: Arc::default(),
        });
        assert!(vm.set_to_attack(&avatar, &other, 547));
        let tile = Value::Array(vec![Value::Int(0), Value::Int(40), Value::Int(50), Value::Int(0)]);
        assert!(vm.set_to_attack(&avatar, &tile, 547));
        vm.load_objects(vec![WorldObj { shape: 431, frame: 0, quality: 0, pos: (60, 70, 5), removed: false, created: false, placed: false, temporary: false }]);
        assert!(vm.set_to_attack(&avatar, &Value::Ptr(OBJ_BASE), 547));
        assert!(vm.attack_object(&avatar, &other, 547));
        // 力量 30 → 1..10，加武器 1..10。
        let hp = vm.npcs[1].props[3];
        assert!((180..=198).contains(&hp), "{hp}");
        assert_eq!(
            vm.drain_events(),
            vec![
                Event::SetToAttack { npc: 0, aim: Aim::Npc(1), weapon: 547 },
                Event::SetToAttack { npc: 0, aim: Aim::Tile(40, 50), weapon: 547 },
                Event::SetToAttack { npc: 0, aim: Aim::Object { at: (60, 70, 5), shape: 431 }, weapon: 547 },
                Event::Wounded { npc: 1, lost: 200 - hp, kind: 0 },
                Event::Bolt { from: (0, 0, 3), to: (0, 0), weapon: 547, missile: None },
            ]
        );
    }

    #[test]
    fn book_mode_collects_text_into_one_book() {
        let uc = one_function(0x500, b"A~B\0", 0, 0, &[0x1c, 0, 0, 0x33, 0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.start(0x500, Value::Int(0), 1, &[]).unwrap();
        vm.open_book(&Value::Int(0));
        assert_eq!(vm.run(), Stop::Click);
        assert_eq!(vm.drain_events(), vec![Event::Book { scroll: false, serpentine: false, text: "A~B".into() }]);
        assert!(matches!(vm.run(), Stop::Done(_)));
    }

    #[test]
    fn clone_adds_a_friendly_copy() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo { shape: 721, ..Default::default() });
        vm.npcs.push(NpcInfo { shape: 500, alignment: 2, ..Default::default() });
        let copy = vm.clone_npc(&Value::Ptr(1));
        assert_eq!(copy, Value::Ptr(2));
        assert_eq!((vm.npcs[2].shape, vm.npcs[2].alignment), (500, 1));
    }

    #[test]
    fn monsters_can_be_found_and_hurt() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo { shape: 721, pos: (10, 10, 0), ..Default::default() });
        let rat = |gone| MonsterState { shape: 523, alignment: 2, schedule: 0, pos: (12, 10, 0), props: [8, 0, 0, 8, 0, 0, 0, 0, 0, 0], gone };
        vm.sync_monsters(1, &[rat(false)]);
        assert_eq!(vm.find_near((10, 10, 0), 523, 5, true, false), vec![Value::Ptr(1)]);
        vm.damage(1, 0, 3, 0);
        assert!(vm.npcs[1].props[3] < 8);
        assert!(vm.events.iter().any(|e| matches!(e, Event::Wounded { npc: 1, lost: 1.., kind: 0 })));
        // `reduce_health` 一樣要回報，遊戲才喊得出痛。
        vm.events.clear();
        let id = (0..0x200).find(|&i| GameKind::BlackGate.intrinsic_name(i) == Some("reduce_health")).unwrap_or_default();
        // 引數由後往前推。
        for v in [Value::Int(0), Value::Int(1), Value::Ptr(1)] {
            vm.stack.push(v);
        }
        vm.call_intrinsic(id, 3);
        assert!(vm.events.iter().any(|e| matches!(e, Event::Wounded { npc: 1, lost: 1, .. })));
        // 傷害是 0 的回報給遊戲播格擋聲。
        vm.damage(1, 0, 0, 0);
        assert!(vm.events.iter().any(|e| matches!(e, Event::Blocked { npc: 1, absorbed: true })));
        // 怪物很多時，代號仍不能指到怪物。
        assert_eq!(vm.npc_of(&Value::Int(-1)), None);
        // 死掉之後搜尋不到。
        vm.sync_monsters(1, &[rat(true)]);
        assert!(vm.find_near((10, 10, 0), 523, 5, true, false).is_empty() && vm.dead(1));
    }

    #[test]
    fn maps_projectiles_and_orrery() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo { shape: 721, pos: (10, 10, 0), ..Default::default() });
        vm.npcs.push(NpcInfo { shape: 500, pos: (15, 10, 0), props: [10, 0, 0, 200, 0, 0, 0, 0, 0, 0], ..Default::default() });
        // 往東飛，打到第一個 NPC 就停。
        vm.fire_projectile(&Value::Ptr(0), 2, 5, (597, 722));
        assert!(vm.npcs[1].props[3] < 200);
        let lost = 200 - vm.npcs[1].props[3];
        assert_eq!(vm.drain_events(), vec![Event::Wounded { npc: 1, lost, kind: 0 }, Event::Bolt { from: (10, 10, 3), to: (15, 10), weapon: 597, missile: Some(722) }]);
        // 沒指定外形的直射照樣傷人，只是看不到。
        let before = vm.npcs[1].props[3];
        vm.fire_projectile(&Value::Ptr(0), 2, 5, (597, -1));
        assert!(vm.npcs[1].props[3] < before && matches!(vm.drain_events()[..], [Event::Wounded { npc: 1, .. }]));
        // 沒有六分儀：地圖不標位置。
        vm.show_map(0);
        vm.show_map(9);
        assert_eq!(vm.drain_events(), vec![Event::Picture(Picture::Sprite { shape: 22, locate: false })]);
        // 天象儀：舊行星拿掉、太陽（影格 8 以上）留著，再排 8 顆。
        let obj = |shape, frame, x| WorldObj { shape, frame, quality: 0, pos: (x, 50, 2), removed: false, created: false, placed: true, temporary: false };
        vm.objs = vec![obj(765, 0, 50), obj(988, 3, 52), obj(988, 8, 53)];
        vm.set_orrery(&Value::Array(vec![Value::Int(50), Value::Int(50), Value::Int(2)]), 0);
        assert!(vm.objs[1].removed && !vm.objs[2].removed);
        assert_eq!(vm.objs.len(), 11);
        assert_eq!(vm.objs[3].pos, (52, 47, 2));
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

    #[test]
    fn some_flags_are_worked_out_when_asked() {
        let uc = one_function(0x500, b"", 0, 0, &[0x32]);
        let mut vm = Vm::new(GameKind::BlackGate, &uc);
        vm.npcs.push(NpcInfo { shape: 721, ..Default::default() });
        vm.female = true;
        vm.objs.push(WorldObj { shape: 377, frame: 0, quality: 0, pos: (5, 6, 0), removed: false, created: false, placed: false, temporary: false });
        let (avatar, food) = (Value::Ptr(0), Vm::obj_ref(0));
        assert_eq!(vm.derived_flag(&food, FLAG_OKAY_TO_TAKE), Some(true));
        vm.scene.owned.insert((5, 6, 0, 377));
        assert_eq!(vm.derived_flag(&food, FLAG_OKAY_TO_TAKE), Some(false));
        vm.scene.in_dungeon = true;
        assert_eq!(vm.derived_flag(&avatar, FLAG_IN_DUNGEON), Some(true));
        assert_eq!(vm.derived_flag(&food, FLAG_IN_DUNGEON), Some(false));
        assert_eq!(vm.derived_flag(&avatar, FLAG_OKAY_TO_TAKE), None);
    }
}
