//! usecode 虛擬機對外回報的暫停原因與事件型別（`Stop`、`NumberAsk`、`Event`、`Aim`、`ScriptTarget`）。

#[allow(unused_imports)]
use super::Vm;
use super::{Picture, Value};
use crate::script::Cell;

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
    /// 開始施法（`begin_casting_mode`）：之後第一個動作 script 起，手上疊出施法影格（外形 `shape`，預設 859）。
    BeginCasting {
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
