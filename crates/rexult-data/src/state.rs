//! 初始遊戲狀態：`INITGAME.DAT` 是一個 FLEX，每項前 13 bytes 為檔名，其後為檔案內容。
//!
//! - `npc.dat`：`type1 數量:u16, type2 數量:u16`，之後每個 NPC 是固定 117 bytes 的記錄
//!   （名字在記錄末 16 bytes），若 `iflag1 != 0` 且未停用，記錄後接其隨身物品（IREG 格式，以 0 結尾）。
//! - `u7iregNN`：第 NN 個 superchunk 的可移動物件（IREG 格式）。
//!
//! IREG 項目：`長度:u8` + 內容；0/1 = 結束／略過，2 = 索引 id，253/254 = 擴充（高 lift／2 byte shape），
//! 255 = 特殊資料（`type:u8, len:u16, data`）；一般項目長度為 6/10（簡單）、12/13（容器、屍體）、14/18（法術書）。
//! 容器後面緊跟其內容物，以 0/1 結尾。

use crate::egg::{CRITERIA_EXTERNAL, CRITERIA_SOMETHING_ON};
use crate::flex::Flex;
use crate::forge::{self, Forge};
use crate::game::GameDir;
use crate::map::{FixedObject, ObjKind, ShapeInfos, WorldMap, CHUNKS_PER_SIDE, PATH_MARK_SHAPE};
use crate::patrol::{self, PathMark, Patrol};
use crate::{desk, eat, practice, waiter};
use crate::{fmt_err, Result};
use std::collections::HashMap;

/// 鑰匙的 shape：它的 quality 決定能開哪一道鎖。
pub const KEY_SHAPE: u16 = 641;

/// 隨身物品清單只有 `(shape, frame, q)` 一個數值欄位：堆疊物（class 3）放數量，鑰匙放 quality，
/// 其餘是 1。`qbyte` 是世界物件／IREG 的 quality 位元組。
pub fn carried(class: u8, shape: u16, qbyte: u8) -> u16 {
    if class == 3 {
        (qbyte & 0x7f).max(1) as u16
    } else if shape == KEY_SHAPE {
        qbyte.max(1) as u16
    } else {
        1
    }
}

/// 物品節點要另外記住的 quality（見 [`Item::quality`]）。
pub fn stored_quality(class: u8, shape: u16, qbyte: u8) -> u8 {
    // usecode 比對的是原始位元組（Exult `get_quality`）；只有數量類（那是數量）與旗標類（class 5，
    // 載入時歸零）例外。
    if class == 3 || class == 5 || shape == KEY_SHAPE {
        0
    } else {
        qbyte
    }
}

/// 隨身清單的一筆算幾件（算重量、顯示數量、用掉一件時用）。
pub fn units(shape: u16, q: u16) -> u16 {
    if shape == KEY_SHAPE && q > 0 {
        1
    } else {
        q
    }
}

/// 容器內的一件物品（可再含內容物）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub shape: u16,
    pub frame: u8,
    pub quantity: u16,
    pub children: Vec<Item>,
    /// 法術書：九圈的法術旗標（每圈 8 位元）；其他物品為 `None`。
    pub circles: Option<[u8; 9]>,
    /// IREG 的 quality 位元組（水桶裝什麼、骨灰罈是誰的…）；堆疊物與鑰匙記在 `quantity`，這裡是 0。
    pub quality: u8,
    /// 別人的東西：Exult 沒有 `okay_to_take` 旗標的物品，有人看到你拿會報官。
    pub owned: bool,
    /// 隊友的東西：玩家放在包裡、不穿戴的。沒標記的照 `READY.DAT` 推算。
    pub stowed: bool,
    /// 在容器視窗裡的位置（熱點相對擺放區的像素）；`None` 由畫面排。
    pub pos: Option<(u8, u8)>,
}

impl Item {
    /// 沒有內容物的一件（或一疊）東西。
    pub fn new(shape: u16, frame: u8, quantity: u16) -> Self {
        Self { shape, frame, quantity, children: Vec::new(), circles: None, quality: 0, owned: false, stowed: false, pos: None }
    }
}

#[derive(Debug, Clone)]
pub struct Npc {
    /// 天生是女的（`npc.dat` 的 type flags；usecode 改過的記在虛擬機的旗標裡）。
    pub female: bool,
    pub num: usize,
    pub name: String,
    pub shape: u16,
    pub frame: u8,
    pub tx: u16,
    pub ty: u16,
    pub tz: u8,
    /// `npc.dat` 原本的高度；直接傳送到日程地點時回到這個高度。
    pub home_z: u8,
    pub usecode: u16,
    /// `iflag2 == 0` 表示此 NPC 在遊戲中停用。
    pub unused: bool,
    /// `SCHEDULE.DAT` 的日程（依檔案順序）。
    pub schedule: Vec<ScheduleEntry>,
    /// Exult `Obj_flags` 位元（asleep=1、dead=4、in_party=6、met=28…）。
    pub flags: u64,
    /// 屬性：力量、敏捷、智力、生命、戰鬥、法力、魔力、訓練、經驗、食物（Exult `Actor::Item_properties` 順序）。
    pub props: [i64; 10],
    pub schedule_type: u8,
    pub alignment: u8,
    /// `get_npc_id` 的識別值（`npc.dat` 的 ID#，0~31）。
    pub ident: u8,
    /// 目前所在 tile（模擬走動用；初始 = `npc.dat` 的位置）。
    pub cur: (u16, u16),
    /// 走往 `path_goal` 的剩餘路徑（由近到遠，下一步在最後面）。
    pub path: Vec<(u16, u16)>,
    pub path_goal: Option<(u16, u16)>,
    /// 面向的影格組起點：北 0、南 16、西 32、東 48（Exult `npc_*_framenums`）。
    pub facing: u8,
    /// 走路動畫相位。
    pub phase: u8,
    /// 前方被人擋住，已等待的計時點數。
    pub wait: u8,
    /// 在隊伍中：跟著主角走，不照日程。
    pub follow: bool,
    /// 正在被 usecode 的 script 控制：不照日程走、不擺姿勢。
    pub scripted: bool,
    /// 怪物（蛋孵出的）：不照日程。
    pub monster: bool,
    /// usecode 指定要打的對手（`set_opponent`）。
    pub opponent: Option<usize>,
    /// 再過幾個戰鬥 tick 才能出手。
    pub swing: u8,
    /// 出手動作還沒播的影格（相對面向的偏移，下一格在最後面）。
    pub strike: Vec<u8>,
    /// 隨身物品（`npc.dat` 之後的 IREG 內容）。
    pub items: Vec<Item>,
    /// 剛照隊形走了一步：等聖者停下才站好，日程計時器不要中途打回站姿。
    pub led: bool,
    /// usecode 改過行程或搬過位置：留在原地，到下一個有項目的時段才回到日程。
    pub held: bool,
    /// 走動類行程的中心與狀態。
    pub roam: Option<Roam>,
    /// 目前時段的日程活動類型（抵達後依此擺姿勢）。
    pub action: Option<u8>,
    /// 顯示位置覆寫（睡在床上時對齊床）：tile x、y、lift。
    pub draw: Option<(u16, u16, u8)>,
    /// 手上拿著的東西（畫在手上：武器、工具）；畫面層每回合依穿戴與日程設定，不存檔。
    pub in_hand: Option<u16>,
    /// 施法的樣子（Exult `casting_mode`）：0 沒有、1 剛開始（等第一步動作）、2 顯示施法影格（外形 859 疊在手上）。
    pub cast: u8,
    /// 施法顯示的計時：script 結束後再留幾個 tick。
    pub cast_age: u8,
    /// 施法影格的外形（預設 859；usecode 可以指定別的）。
    pub cast_shape: u16,
    /// 光環：戰鬥中隊友優先打圍攻這個人的敵人（Exult `combat_protected`）。隊上只有一個。
    pub protected: bool,
    /// 吃飽了離開座位：這個日程剩下的時間不再坐回去（Exult `Eat_schedule` 的 wander 狀態）。
    pub stood_up: bool,
    /// 睡著的那張床的被單（tile x、y、z、shape）；起床時要把床鋪好（Exult `Sleep_schedule::ending`）。
    pub bed: Option<(u16, u16, u8, u16)>,
    /// 玩家（或劇情）選的攻擊方式（[`crate::combat::mode`]）。
    pub attack_mode: u8,
    /// 亂挑對手的攻擊方式目前盯上的那一個。
    pub picked: Option<usize>,
    /// 作弊選單的無敵模式：打不倒。
    pub invulnerable: bool,
    /// 比武中的人被打到要倒下了：遊戲端要呼叫他的 usecode（事件 7）。
    pub beaten: bool,
}

/// Exult `Obj_flags::tournament`。
pub const TOURNAMENT: u32 = 29;

impl Npc {
    /// 扣 `amount` 點生命。比武旗標的人不會被打倒（Exult `reduce_health`）：該倒下的那一擊
    /// 不扣血，改記 `beaten` 讓劇情接手，回傳 true。
    pub fn lose_health(&mut self, amount: i64) -> bool {
        let left = self.props[3] - amount;
        if amount > 0 && left <= 0 && self.props[3] > 0 && self.flags >> TOURNAMENT & 1 != 0 && !self.invulnerable {
            self.beaten = true;
            return true;
        }
        self.props[3] = left;
        false
    }

    /// usecode 的 `set_schedule_type`：停下來，在原地做新的活動。隊員仍照常跟隨。
    pub fn set_activity(&mut self, kind: u8, has_frame: &dyn Fn(u16, u8) -> bool) {
        self.schedule_type = kind;
        if self.follow || self.num == 0 {
            return;
        }
        self.action = Some(kind);
        // 劇情重新設定行程（例如再次雙擊 NPC 排入 TALK=3）時，要清除已交談記號，否則他不會再開口。
        if matches!(kind, 3 | 34) {
            if let Some(roam) = &mut self.roam {
                roam.talked = false;
            }
        }
        self.hold();
        self.stand(has_frame);
    }

    /// 隊友（讀檔時 `follow` 還沒依隊伍旗標更新，所以也認跟隨行程 31）。
    pub fn in_party(&self) -> bool {
        self.follow || self.schedule_type == 31
    }

    /// 停在目前位置，暫時不照日程走。
    pub fn hold(&mut self) {
        self.held = true;
        self.path.clear();
        self.path_goal = None;
        self.draw = None;
        self.roam = None;
    }

    /// 聖者與隊友：睡著、麻痺也算不省人事。
    fn can_faint(&self) -> bool {
        self.follow || self.num == 0
    }

    /// 雙擊他沒有反應：睡著了，或不是隊友卻正忙著打鬥（Exult `Actor::activate`）。
    pub fn ignores_talk(&self) -> bool {
        const COMBAT: u8 = 0;
        const SLEEP: u8 = 14;
        let dozing = self.flags & (1 << 1) != 0 || (self.schedule_type == SLEEP && self.frame & 15 == SLEEP_FRAME);
        dozing || (self.schedule_type == COMBAT && !self.follow)
    }

    /// 生命歸零：昏迷（Exult 不分是不是隊友）。
    pub fn knocked_out(&self) -> bool {
        !self.invulnerable && self.props[3] <= 0
    }

    /// 聖者與隊友昏迷、睡著（物件旗標 1）或麻痺（旗標 7）：不能行動。
    pub fn out_cold(&self) -> bool {
        self.knocked_out() || self.can_faint() && self.flags & (1 << 1 | 1 << 7) != 0
    }

    /// 昏迷、睡著（物件旗標 1）或麻痺（旗標 7）：不能走動也不能打。居民照日程睡覺不用這兩個旗標。
    pub fn immobile(&self) -> bool {
        self.knocked_out() || self.flags & (1 << 1 | 1 << 7) != 0
    }

    /// 倒在地上（Exult `Actor::lay_down`）。
    pub fn lie_down(&mut self, has_frame: &dyn Fn(u16, u8) -> bool) {
        let lying = self.facing + SLEEP_FRAME;
        if has_frame(self.shape, lying) {
            self.frame = lying;
        }
    }

    /// 傷重到會死：生命低於 −力量/3（Exult `is_dying`）。
    pub fn is_dying(&self) -> bool {
        !self.invulnerable && self.props[3] < -(self.props[0] / 3)
    }
}

/// 日程項目：每 3 小時一個時段（0 = 午夜～3 點，…，7 = 21～24 點）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleEntry {
    pub slot: u8,
    /// 活動類型（0 戰鬥、3 交談、7 顧店、14 睡覺…，見 Exult `schedule.h`）。
    pub kind: u8,
    pub tx: u16,
    pub ty: u16,
}

/// 被 `remove_npc` 拿掉的 NPC 放在這裡（原版日程資料也用同一格當「不在場」）。
pub const LIMBO: (i64, i64, i64) = (3066, 3066, 0);

/// 活動類型名稱（Exult `Schedule::Schedule_types`）。
const SLEEP_FRAME: u8 = 13;
/// 原地等待的行程（Exult `Schedule::wait`）。
const WAIT: u8 = 15;

/// 日程活動 → 抵達後的姿勢影格（Exult `Actor::Frames`：坐 10、睡 13、雙手向外 15）。
pub fn pose_for(kind: u8) -> Option<u8> {
    match kind {
        14 => Some(13),                    // 睡覺
        5 | 16 | 26 | 30 | 19 => Some(10), // 吃飯、坐著、旅店用餐、辦公、縫紉
        _ => None,
    }
}

/// 走動類行程的狀態。
#[derive(Debug, Clone, Copy)]
pub struct Roam {
    center: (u16, u16),
    /// 開始走動前的日程目的地。
    home: Option<(u16, u16)>,
    /// 到定點後還要歇幾個 tick。
    pause: u8,
    patrol: Patrol,
    /// 「走過來講話」已經開過口了。
    talked: bool,
    /// 耕作、採礦的目標物。
    work: Option<(u16, u16)>,
    /// 已經走到目標旁、正在揮工具。
    swinging: bool,
    /// 打鐵的進度。
    forge: Forge,
    /// 彎腰（拉風箱、淬火）。
    bowing: bool,
    /// 這位農夫催生過幾次作物（Exult 最多四次）。
    grown: u8,
    /// 小偷還要等幾個 tick 才能再下手。
    steal_wait: u8,
}

/// 施法時疊在手上的外形（Exult `Spellbook_object::execute_spell` 的 `begin_casting(859)`）。
pub const CASTING_SHAPE: u16 = 859;

/// Exult `Farmer_schedule`／`Miner_schedule` 的工作對象：還沒割的作物（423，每 4 格影格一組、第 3 格是割過的）、
/// 還沒敲成碎屑的礦石（915／916）。
fn workable(kind: u8, o: &FixedObject) -> bool {
    match kind {
        6 => o.shape == 423 && o.frame % 4 != 3,
        _ => matches!(o.shape, 915 | 916) && o.frame < 3,
    }
}

pub(crate) fn chunk_index(x: u16, y: u16) -> usize {
    (y as usize / 16) * 192 + x as usize / 16
}

/// Exult `Preach_schedule`：17 格內最近的講台，以及該站的位置（直放的 697 站東西側，橫放的 776 站南北側，
/// 看影格 % 6 的奇偶）。回傳 `(站位, 講台位置)`。
pub(crate) fn podium_stand(objects: &[Vec<FixedObject>], shapes: &[u16], from: (u16, u16)) -> Option<((u16, u16), (u16, u16))> {
    const REACH: i32 = 17;
    let cheb = |a: (u16, u16)| crate::map::dist(a, from);
    let o = crate::map::chunks_near(from.0.into(), from.1.into(), REACH)
        .filter_map(|i| objects.get(i))
        .flatten()
        .filter(|o| shapes.contains(&o.shape) && cheb((o.tx, o.ty)) <= REACH)
        .min_by_key(|o| (cheb((o.tx, o.ty)), o.tx, o.ty))?;
    let odd = o.frame % 6 % 2 == 1;
    let (dx, dy): (i32, i32) = if o.shape == 776 { (0, if odd { 1 } else { -1 }) } else { (if odd { 1 } else { -1 }, 0) };
    Some(((crate::map::wrap(i32::from(o.tx) + dx), crate::map::wrap(i32::from(o.ty) + dy)), (o.tx, o.ty)))
}

/// Exult `Eat_at_inn_schedule`：吃掉 2 格內最近的食物（shape 377）。回傳有沒有吃到。
pub(crate) fn eat_food(objects: &mut [Vec<FixedObject>], from: (u16, u16)) -> bool {
    const FOOD: u16 = 377;
    let Some(at) = nearby(objects, from, |o| o.shape == FOOD).into_iter().find(|&p| crate::map::dist(p, from) <= 2) else { return false };
    let Some(list) = objects.get_mut(chunk_index(at.0, at.1)) else { return false };
    let Some(i) = list.iter().position(|o| (o.tx, o.ty) == at && o.shape == FOOD) else { return false };
    list.remove(i);
    true
}

/// Exult `find_closest` 的預設範圍。
const WORK_RANGE: i32 = 24;

/// `from` 周圍 [`WORK_RANGE`] 格內、符合 `wanted` 的物件位置，近的在前。
pub(crate) fn nearby(objects: &[Vec<FixedObject>], from: (u16, u16), wanted: impl Fn(&FixedObject) -> bool) -> Vec<(u16, u16)> {
    let cheb = |a: (u16, u16)| crate::map::dist(a, from);
    let mut found: Vec<(u16, u16)> = crate::map::chunks_near(from.0.into(), from.1.into(), WORK_RANGE)
        .filter_map(|i| objects.get(i))
        .flatten()
        .filter(|o| wanted(o) && cheb((o.tx, o.ty)) <= WORK_RANGE)
        .map(|o| (o.tx, o.ty))
        .collect();
    found.sort_by_key(|&t| (cheb(t), t));
    found
}

/// Exult `Grow_crops`：附近較遠的那一半作物裡，和剛割下的同一組者有 1/4 機會長一級（割過的重新發芽）。
fn grow_crops(objects: &mut [Vec<FixedObject>], from: (u16, u16), group: u8, rand: &mut dyn FnMut(u32) -> u32) {
    let crops = nearby(objects, from, |o| o.shape == 423);
    for &at in crops.iter().skip(crops.len() / 2) {
        if rand(4) != 0 {
            continue;
        }
        let Some(o) = objects.get_mut(chunk_index(at.0, at.1)).and_then(|l| l.iter_mut().find(|o| (o.tx, o.ty) == at && o.shape == 423)) else { continue };
        let growth = ((o.frame & 3) + 1) & 3;
        if o.frame & !3 == group && growth != 3 {
            o.frame = group | growth;
        }
    }
}

/// 揮完一輪：作物有 1/3 機會割下；礦石有 1/6 機會裂開一級，偶爾露出金塊或寶石。
fn strike(objects: &mut [Vec<FixedObject>], kind: u8, at: (u16, u16), rand: &mut dyn FnMut(u32) -> u32) -> Struck {
    let Some(o) = objects.get_mut(chunk_index(at.0, at.1)).and_then(|l| l.iter_mut().find(|o| (o.tx, o.ty) == at && workable(kind, o))) else {
        return Struck::Done;
    };
    if kind == 6 {
        if rand(3) != 0 {
            return Struck::Again;
        }
        let group = o.frame & !3;
        o.frame |= 3;
        return Struck::Harvested(group);
    }
    if rand(6) != 0 {
        return Struck::Again;
    }
    if rand(4 + 2 * o.frame as u32) == 0 {
        // 露出值錢的東西：金塊（第 0 級）或寶石。
        (o.shape, o.frame) = if o.frame == 0 { (645, rand(2) as u8) } else { (760, rand(10) as u8) };
        o.kind = ObjKind::Loose;
        return Struck::Uncovered;
    }
    o.frame += 1;
    if o.frame >= 3 {
        Struck::Done
    } else {
        Struck::Again
    }
}

/// 揮完一輪的結果。
enum Struck {
    /// 還沒做完，再揮一輪。
    Again,
    Done,
    /// 割下一株作物（附它的影格組）。
    Harvested(u8),
    /// 礦石露出金塊或寶石：擋路的東西變了。
    Uncovered,
}

/// 從 `from` 看向 `to` 的面向（影格組：北 0、南 16、西 32、東 48）。
pub(crate) fn facing_toward(from: (u16, u16), to: (u16, u16)) -> u8 {
    let (dx, dy) = (crate::map::delta(from.0.into(), to.0.into()), crate::map::delta(from.1.into(), to.1.into()));
    if dy.abs() >= dx.abs() {
        if dy < 0 {
            0
        } else {
            16
        }
    } else if dx > 0 {
        48
    } else {
        32
    }
}

/// Exult `try_proximity_usecode`：做某些行程時，偶爾執行自己的「靠近」usecode。回傳 `1/n` 的 `n`。
fn proximity_odds(kind: u8) -> Option<u32> {
    match kind {
        4 => Some(8),   // 跳舞
        7 => Some(4),   // 顧店：最常開口
        9 => Some(12),  // 跟隨
        11 => Some(12), // 閒逛
        18 => Some(8),  // 烘焙
        19 => Some(12), // 縫紉
        _ => None,
    }
}

/// 照著路徑逐格走，每一格（含終點）都站得住。`find_path` 允許踏進被擋的終點（坐椅子用），
/// 隨意走動時不要停在那種地方。
pub(crate) fn walkable(col: &crate::walk::Collision, z: u8, path: &[(u16, u16)]) -> bool {
    path.iter().try_fold(z as i32, |z, &(x, y)| col.lift_at(x as i32, y as i32, z, 3)).is_some()
}

/// 踱步：沿一個軸走到底（最多 16 格），下次往回走。
fn pace(n: &mut Npc, col: &crate::walk::Collision, closed: &std::collections::HashSet<(u16, u16)>, horizontal: bool) {
    // 影格組起點：北 0、南 16、西 32、東 48。
    let forward = if horizontal {
        if n.facing == 48 {
            -1
        } else {
            1
        }
    } else if n.facing == 16 {
        -1
    } else {
        1
    };
    let mut path = Vec::new();
    let (mut x, mut y) = (n.cur.0 as i32, n.cur.1 as i32);
    let mut z = n.tz as i32;
    for _ in 0..16 {
        let (nx, ny) = if horizontal { (x + forward, y) } else { (x, y + forward) };
        let Some(nz) = col.lift_at(nx, ny, z, 3) else { break };
        if closed.contains(&(crate::map::wrap(nx), crate::map::wrap(ny))) {
            break;
        }
        z = nz;
        (x, y) = (nx, ny);
        path.push((crate::map::wrap(x), crate::map::wrap(y)));
    }
    let Some(&end) = path.last() else {
        // 這個方向走不了，下次換邊。
        n.facing = match n.facing {
            48 => 32,
            32 => 48,
            16 => 0,
            _ => 16,
        };
        return;
    };
    path.reverse();
    n.path = path;
    n.path_goal = Some(end);
}

/// 有動作的日程活動：回傳 `(姿勢序列, 是否轉圈)`。姿勢編號同 Exult `Actor::Frames`
/// （0 站、3 備戰、4 舉、5 伸、6 揮、14 雙手上舉、15 雙手向外、11 鞠躬）。
pub fn anim_for(kind: u8, npc: u8) -> Option<(&'static [u8], bool)> {
    const SWING: &[u8] = &[3, 4, 5, 6, 3];
    match kind {
        4 => Some(match npc % 3 {
            0 => (&[0, 14, 15, 0], true), // 旋轉舞
            1 => (&[14, 15], false),      // 甩手
            _ => (SWING, false),          // 出拳
        }),
        6 | 8 | 13 => Some((SWING, false)),             // 耕作、採礦、打鐵
        21 | 18 => Some((&[0, 0, 5, 0], false)),        // 實驗室、烘焙：不時伸手
        23 => Some((&[3, 4, 3, 4, 0], false)),          // 服務生：備料、擺盤的動作（Exult 的 ready／raise1）
        28 => Some((&[8, 9, 0, 8, 8, 9, 0, 9], false)), // 傳教：雙手揮舞（Exult 的 exhort）
        25 => Some((&[14, 15], false)),                 // 兒童遊戲
        17 => Some((&[14, 14, 15, 15], false)),         // 吃草：低頭
        7 => Some((&[0, 0, 0, 5], false)),              // 顧店：偶爾伸手
        _ => None,
    }
}

pub fn schedule_name(kind: u8) -> &'static str {
    const N: [&str; 32] = [
        "戰鬥",
        "水平踱步",
        "垂直踱步",
        "交談",
        "跳舞",
        "吃飯",
        "耕作",
        "顧店",
        "採礦",
        "跟隨",
        "站立",
        "閒逛",
        "漫遊",
        "打鐵",
        "睡覺",
        "等待",
        "坐著",
        "吃草",
        "烘焙",
        "縫紉",
        "害羞",
        "實驗室",
        "偷竊",
        "服務生",
        "特殊",
        "兒童遊戲",
        "旅店用餐",
        "決鬥",
        "傳教",
        "巡邏",
        "辦公",
        "跟隨主角",
    ];
    N.get(kind as usize).copied().unwrap_or("其他")
}

/// 解析 `SCHEDULE.DAT`（原版 4 bytes/項目）。回傳每個 NPC（index 0 = 主角，空）的日程。
pub fn read_schedules(data: &[u8]) -> Vec<Vec<ScheduleEntry>> {
    let rd16 = |p: usize| data.get(p..p + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let Some(h) = data.get(0..4) else { return vec![] };
    let n = i32::from_le_bytes([h[0], h[1], h[2], h[3]]);
    if n <= 0 {
        return vec![]; // Exult 擴充格式（-1/-2）原始資料檔不會出現。
    }
    let n = n as usize;
    let offs: Vec<usize> = (0..n).map(|i| rd16(4 + 2 * i).unwrap_or(0)).collect();
    let base = 4 + 2 * n;
    let mut out = vec![Vec::new(); n];
    for k in 1..n {
        let (from, to) = (offs[k - 1], offs[k]);
        for e in from..to.max(from) {
            let Some(b) = data.get(base + 4 * e..base + 4 * e + 4) else { break };
            let (sx, sy) = (b[3] as usize % 12, b[3] as usize / 12);
            out[k].push(ScheduleEntry { slot: b[0] & 7, kind: b[0] >> 3, tx: (sx * 256 + b[1] as usize) as u16, ty: (sy * 256 + b[2] as usize) as u16 });
        }
    }
    out
}

#[derive(Debug, Default)]
pub struct StateReport {
    pub loose_objects: usize,
    pub npcs: usize,
    pub unused_npcs: usize,
    /// 解析 IREG 時遇到、已略過的未知項目數。
    pub skipped_entries: usize,
}

/// 讀出 INITGAME.DAT 內所有檔案（名稱小寫）。
pub fn read_initgame(game: &GameDir) -> Result<HashMap<String, Vec<u8>>> {
    let flex = Flex::open(game.file("INITGAME.DAT")?)?;
    let mut files = HashMap::new();
    for raw in flex.raw_entries().flatten() {
        if raw.len() <= 13 {
            continue;
        }
        let name = crate::decode_dos(&raw[..13]);
        let name = name.split('\0').next().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
        files.insert(name, raw[13..].to_vec());
    }
    Ok(files)
}

struct Cur<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.p)?;
        self.p += 1;
        Some(v)
    }
    fn u16(&mut self) -> Option<u16> {
        let s = self.b.get(self.p..self.p + 2)?;
        self.p += 2;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
}

/// `read_ireg` 的輸出收集器。
#[derive(Default)]
struct IregOut<'a> {
    objects: Option<&'a mut Vec<FixedObject>>,
    eggs: Option<&'a mut Vec<crate::egg::Egg>>,
    items: Option<&'a mut Vec<Item>>,
    contents: Option<&'a mut Vec<(crate::map::ContainerKey, Vec<Item>)>>,
    books: Option<&'a mut Vec<(crate::map::ContainerKey, [u8; 9])>>,
    marks: Option<&'a mut Vec<PathMark>>,
    stones: Option<&'a mut Vec<crate::save::Mark>>,
    barges: Option<&'a mut Vec<crate::barge::Barge>>,
    grounds: Option<&'a mut Vec<(u16, u16, u8, u16)>>,
}

/// 讀 IREG 項目。`sink.objects` 為 `Some` 時收集頂層物件；容器內容物只消耗不收集。
fn read_ireg(c: &mut Cur, (scx, scy): (usize, usize), mode: (bool, bool, bool), infos: &ShapeInfos, sink: &mut IregOut<'_>, skipped: &mut usize) {
    // mode = (in_container, aboard, inside_owned)
    // aboard：船的零件清單像容器一樣以結束碼收尾，但東西本身放在世界裡（Exult `Barge_object::add`）。
    // inside_owned：外層容器是別人的，裡面的一般物品跟著算。
    let (in_container, aboard, inside_owned) = mode;
    while let Some(entlen) = c.u8() {
        if entlen <= 1 {
            if in_container || aboard {
                return;
            }
            continue;
        }
        if entlen == 2 {
            c.take(2);
            continue;
        }
        if entlen == 255 {
            let (Some(_), Some(len)) = (c.u8(), c.u16()) else { return };
            c.take(len as usize);
            continue;
        }
        let (mut entlen, mut extended, mut ext_lift) = (entlen as usize, 0usize, false);
        if entlen == 254 || entlen == 253 {
            extended = (entlen == 254) as usize;
            ext_lift = true;
            let Some(l) = c.u8() else { return };
            entlen = l as usize;
        }
        let testlen = entlen.saturating_sub(extended);
        if !matches!(testlen, 6 | 10 | 12 | 13 | 14 | 18) {
            *skipped += 1;
            c.take(entlen);
            continue;
        }
        let Some(raw) = c.take(entlen) else { return };
        let (cx, cy) = ((raw[0] >> 4) as usize, (raw[1] >> 4) as usize);
        let (tilex, tiley) = if in_container { (raw[0] as usize, raw[1] as usize) } else { ((raw[0] & 15) as usize, (raw[1] & 15) as usize) };
        let (shape, frame, e) = if extended == 1 { (raw[2] as u16 | (raw[3] as u16) << 8, raw[4], &raw[1..]) } else { (raw[2] as u16 | ((raw[3] & 3) as u16) << 8, raw[3] >> 2, raw) };
        let lift = |v: u8| -> u8 {
            let swapped = v.rotate_left(4);
            if ext_lift {
                swapped
            } else {
                swapped & 15
            }
        };
        let class = infos.get(shape).class;
        // 607 = 巡邏路徑標記：Exult 也只在編輯模式才畫，遊戲中看不見也不擋路。
        if shape == PATH_MARK_SHAPE && !in_container {
            if let Some(marks) = sink.marks.as_deref_mut() {
                let (x, y) = (((scx + cx) * 16 + tilex) as u16, ((scy + cy) * 16 + tiley) as u16);
                let (z, quality) = if testlen == 12 || testlen == 13 {
                    (lift(e[9 + (testlen == 13) as usize]), e[7])
                } else if testlen >= 14 {
                    (lift(e[9]), 0)
                } else {
                    (lift(e[4]), e[5])
                };
                marks.push(PathMark { pos: (x, y, z), num: frame, quality });
            }
            continue;
        }
        let (tz, children) = if class == 7 {
            // 蛋／陷阱／傳送門：不顯示、無內容物；頂層的蛋記下來。
            if !in_container {
                if let Some(eggs) = sink.eggs.as_deref_mut() {
                    let (x, y) = (((scx + cx) * 16 + tilex) as u16, ((scy + cy) * 16 + tiley) as u16);
                    let z = if testlen >= 12 { lift(e[9]) } else { lift(e[4]) };
                    if let Some(g) = crate::egg::Egg::parse(e, x, y, z, shape, frame, infos) {
                        eggs.push(g);
                    }
                }
            }
            continue;
        } else if testlen == 6 || testlen == 10 {
            (lift(e[4]), false)
        } else if testlen == 12 || testlen == 13 {
            let typ = e[4] as u16 | (e[5] as u16) << 8;
            let l = lift(e[9 + (testlen == 13) as usize]);
            (l, typ != 0 && class != 11)
        } else {
            (lift(e[9]), false)
        };
        // 數量／品質欄位：簡單項目在 e[5]，容器類在 e[7]；有「數量」屬性的 shape 用低 7 位元當數量。
        let qbyte = if testlen == 6 || testlen == 10 {
            e[5]
        } else if testlen == 12 || testlen == 13 {
            e[7]
        } else {
            0
        };
        // 屍體：quality 為 1 才是某位 NPC 的，編號另外記在 e[8]（Exult `read_ireg_objects`）。
        // 這裡統一成「quality = NPC 編號」（和遊戲中死掉留下的屍體一樣）；不是 NPC 的歸零。
        let qbyte = if matches!(shape, 400 | 402 | 414 | 762 | 778 | 892) && matches!(testlen, 12 | 13) {
            let npc = if qbyte != 1 {
                0
            } else if testlen == 13 {
                e[8] as u16 | (e[9] as u16) << 8
            } else if e[8] >= 0x80 || infos.1 {
                u16::from(e[8].wrapping_sub(0x80))
            } else {
                0
            };
            u8::try_from(npc).unwrap_or(0)
        } else {
            qbyte
        };
        let quantity = carried(class, shape, qbyte);
        // `okay_to_take`：容器記在另一個旗標位元組；數量類在 quality 最高位元、旗標類在位元 3。
        let owned = if testlen == 12 || testlen == 13 {
            e[11 + (testlen == 13) as usize] & 8 == 0
        } else if testlen == 6 || testlen == 10 {
            match class {
                3 => qbyte & 0x80 == 0,
                5 => qbyte & 8 == 0,
                _ => inside_owned,
            }
        } else {
            inside_owned
        };
        let mut kids = Vec::new();
        if children && class == 9 && !in_container {
            read_ireg(c, (scx, scy), (false, true, false), infos, sink, skipped);
        } else if children {
            let mut sub = IregOut { items: Some(&mut kids), stones: sink.stones.as_deref_mut(), ..Default::default() };
            read_ireg(c, (scx, scy), (true, false, owned), infos, &mut sub, skipped);
        }
        if class == 9 && testlen == 12 && !in_container {
            if let Some(barges) = sink.barges.as_deref_mut() {
                let pos = (((scx + cx) * 16 + tilex) as u16, ((scy + cy) * 16 + tiley) as u16, tz);
                barges.push(crate::barge::Barge { pos, xtiles: e[4], ytiles: e[5], dir: (e[7] >> 1) & 3, moving: e[7] & 8 != 0 });
            }
        }
        // virtue stone（類別 11）：原版資料本來就記著目的地。
        if class == 11 && testlen == 12 {
            // 目的地全 0 = 還沒記過。
            if let Some(stones) = sink.stones.as_deref_mut().filter(|_| e[4..7] != [0; 3]) {
                let chunk = e[6] as u16;
                stones.push((frame, ((chunk % 12) * 256 + e[4] as u16, (chunk / 12) * 256 + e[5] as u16, e[7])));
            }
        }
        let circles = (shape == 761 && testlen == 18).then(|| {
            let mut c9 = [0u8; 9];
            c9[..5].copy_from_slice(&e[4..9]);
            c9[5..].copy_from_slice(&e[10..14]);
            c9
        });
        if !in_container {
            if let (Some(c9), Some(books)) = (circles, sink.books.as_deref_mut()) {
                books.push(((((scx + cx) * 16 + tilex) as u16, ((scy + cy) * 16 + tiley) as u16, tz, shape), c9));
            }
        }
        if in_container {
            if let Some(items) = sink.items.as_deref_mut() {
                items.push(Item { shape, frame, quantity, children: kids, circles, quality: stored_quality(class, shape, qbyte), owned, stowed: false, pos: Some((raw[0], raw[1])) });
            }
        } else if !kids.is_empty() {
            if let Some(contents) = sink.contents.as_deref_mut() {
                contents.push((((scx + cx) as u16 * 16 + tilex as u16, (scy + cy) as u16 * 16 + tiley as u16, tz, shape), kids));
            }
        }
        if !in_container {
            if let Some(grounds) = sink.grounds.as_deref_mut().filter(|_| owned) {
                grounds.push((((scx + cx) * 16 + tilex) as u16, ((scy + cy) * 16 + tiley) as u16, tz, shape));
            }
            if let Some(out) = sink.objects.as_deref_mut() {
                out.push(FixedObject {
                    kind: ObjKind::Loose,
                    tx: ((scx + cx) * 16 + tilex) as u16,
                    ty: ((scy + cy) * 16 + tiley) as u16,
                    tz,
                    shape,
                    frame,
                    quality: if class == 3 { qbyte & 0x7f } else { qbyte },
                    temporary: false,
                });
            }
        }
    }
}

const NPC_RECORD: usize = 117;

/// 清掉物品（含內容物）的歸屬。
fn disown(items: &mut [Item]) {
    for it in items {
        it.owned = false;
        disown(&mut it.children);
    }
}

fn read_npcs(data: &[u8], infos: &ShapeInfos, game_bg: bool, skipped: &mut usize) -> Result<Vec<Npc>> {
    let mut c = Cur { b: data, p: 0 };
    let (Some(n1), Some(n2)) = (c.u16(), c.u16()) else { return fmt_err("npc.dat", "檔頭被截斷") };
    let total = n1 as usize + n2 as usize;
    let mut npcs = Vec::with_capacity(total);
    for num in 0..total {
        let Some(r) = c.take(NPC_RECORD) else { return fmt_err("npc.dat", format!("第 {num} 個 NPC 被截斷")) };
        let (locx, locy) = (r[0] as usize, r[1] as usize);
        let shape_word = u16::from_le_bytes([r[2], r[3]]);
        let iflag1 = u16::from_le_bytes([r[4], r[5]]);
        let schunk = r[6] as usize;
        let usefun = u16::from_le_bytes([r[8], r[9]]);
        let iflag2 = u16::from_le_bytes([r[14], r[15]]);
        let unused = iflag2 == 0 && num > 0;
        let (scx, scy) = (16 * (schunk % 12), 16 * (schunk / 12));
        // 旗標：rflags 的位元對應到 Exult 的 Obj_flags 編號；met 來自 mana 欄位的 bit0。
        let rflags = u16::from_le_bytes([r[16], r[17]]);
        let mut flags = 0u64;
        for (bit, flag) in [(7, 1), (8, 2), (9, 3), (0xb, 6), (0xc, 7), (0xd, 8), (0xe, 9), (0xf, 4)] {
            if rflags >> bit & 1 != 0 {
                flags |= 1 << flag;
            }
        }
        if num > 0 && r[25] == 0 && r[28] & 1 != 0 {
            flags |= 1 << 28; // met
        }
        let strength = r[18] as i64;
        let props = [
            if game_bg { strength & 0x3f } else { strength & 0x1f },
            r[19] as i64,
            (r[20] & 0x1f) as i64,
            r[10] as i8 as i64,
            (r[21] & 0x7f) as i64,
            0,
            0,
            r[36] as i64,
            u32::from_le_bytes([r[32], r[33], r[34], r[35]]) as i64,
            // 新遊戲一律 18（Exult `read_npc` 的 `fix_first`）；檔案裡是 0。
            18,
        ];
        let name_raw = &r[101..117];
        let name_end = name_raw.iter().position(|&b| b == 0).unwrap_or(16);
        npcs.push(Npc {
            // 新遊戲的資料裡，有設這個位元的是男的（Exult `Actor::read` 的 `fix_first`）。
            female: r[52] & 0x02 == 0,
            num,
            name: crate::decode_dos(&name_raw[..name_end]),
            shape: shape_word & 0x3ff,
            frame: (shape_word >> 10) as u8,
            tx: ((scx + (locx >> 4)) * 16 + (locx & 15)) as u16,
            ty: ((scy + (locy >> 4)) * 16 + (locy & 15)) as u16,
            tz: (usefun >> 12) as u8,
            home_z: (usefun >> 12) as u8,
            usecode: usefun & 0xfff,
            unused,
            schedule: Vec::new(),
            flags,
            props,
            schedule_type: r[22],
            alignment: ((u16::from_le_bytes([r[16], r[17]]) >> 3) & 3) as u8,
            ident: if num > 0 && r[25] == 0 { r[27] & 0x1f } else { 0 },
            cur: (0, 0), // 由 place_npcs 設定
            path: Vec::new(),
            path_goal: None,
            facing: 16,
            phase: 0,
            wait: 0,
            follow: false,
            scripted: false,
            held: false,
            led: false,
            roam: None,
            monster: false,
            opponent: None,
            swing: 0,
            strike: Vec::new(),
            attack_mode: 0,
            picked: None,
            invulnerable: false,
            beaten: false,
            items: Vec::new(),
            action: None,
            draw: None,
            in_hand: None,
            cast: 0,
            cast_age: 0,
            cast_shape: CASTING_SHAPE,
            protected: false,
            stood_up: false,
            bed: None,
        });
        // 隨身物品（新遊戲：iflag1 非 0 且未停用時存在）。
        if iflag1 != 0 && !unused {
            let mut items = Vec::new();
            let mut sub = IregOut { items: Some(&mut items), ..Default::default() };
            read_ireg(&mut c, (scx, scy), (true, false, false), infos, &mut sub, skipped);
            // 身上的東西不算別人的：原版資料裡聖者與隊友的裝備多半沒有 `okay_to_take`。
            disown(&mut items);
            if let Some(n) = npcs.last_mut() {
                n.items = items;
            }
        }
    }
    Ok(npcs)
}

/// 讀 `INITGAME.DAT` 的 `npc.dat` 與 `SCHEDULE.DAT`：初始 NPC 清單（含日程）。回傳 (NPC, 略過的 IREG 項目數)。
pub fn read_initial_npcs(game: &GameDir, infos: &ShapeInfos) -> Result<(Vec<Npc>, usize)> {
    let files = read_initgame(game)?;
    let Some(data) = files.get("npc.dat") else { return fmt_err("INITGAME.DAT", "缺少 npc.dat") };
    let mut skipped = 0;
    let mut npcs = read_npcs(data, infos, game.kind == crate::game::GameKind::BlackGate, &mut skipped)?;
    if let Ok(path) = game.file("SCHEDULE.DAT") {
        for (n, sc) in npcs.iter_mut().zip(read_schedules(&std::fs::read(path)?)) {
            n.schedule = sc;
        }
    }
    Ok((npcs, skipped))
}

/// `INITGAME.DAT` 內的 `flaginit`：全域旗標初值（每個旗標一個位元組）。
pub fn read_flag_init(game: &GameDir) -> Result<Vec<u8>> {
    Ok(read_initgame(game)?.remove("flaginit").unwrap_or_default())
}

impl Npc {
    /// 走一步：轉向移動方向，換下一個走路影格。
    pub fn walk_frame(&mut self, dx: i32, dy: i32, has_frame: &dyn Fn(u16, u8) -> bool) {
        self.turn(dx, dy);
        self.step_pose(has_frame);
    }

    /// 面向 `(dx, dy)` 的移動方向。只有四組走路影格，斜走時照 Exult 的 `frames[dir / 2]`：
    /// 東北用北、東南用東、西南用南、西北用西。
    pub fn turn(&mut self, dx: i32, dy: i32) {
        self.facing = match (dx.signum(), dy.signum()) {
            (0 | 1, -1) => 0,
            (1, 0 | 1) => 48,
            (0 | -1, 1) => 16,
            (-1, 0 | -1) => 32,
            _ => self.facing,
        };
    }

    /// 換下一個走路影格（Exult `Frames_sequence::get_next`）。聖者只在左右兩個跨步影格間交替；
    /// 其他人在兩次跨步之間穿插站姿。停下後的第一步一定是跨步。
    pub fn step_pose(&mut self, has_frame: &dyn Fn(u16, u8) -> bool) {
        let cycle: &[u8] = if self.num == 0 { &[0, 1, 2] } else { &[0, 1, 0, 2, 0] };
        self.phase += 1;
        if usize::from(self.phase) >= cycle.len() {
            self.phase = 1;
        }
        self.led = false;
        let f = self.facing + cycle.get(usize::from(self.phase)).copied().unwrap_or(0);
        if has_frame(self.shape, f) {
            self.frame = f;
        }
    }

    /// 朝 `toward` 出手：轉向它，排好要播的影格。
    pub fn begin_strike(&mut self, toward: (u16, u16), frames: &[u8]) {
        let (dx, dy) = (i32::from(toward.0) - i32::from(self.cur.0), i32::from(toward.1) - i32::from(self.cur.1));
        if dx != 0 || dy != 0 {
            self.facing = match (dx.abs() >= dy.abs(), dx > 0, dy > 0) {
                (true, true, _) => 48,
                (true, false, _) => 32,
                (false, _, true) => 16,
                _ => 0,
            };
        }
        self.strike = frames.iter().rev().copied().collect();
    }

    /// 播出手動作的下一格；沒有這個影格的外形就跳過。回傳是否還在播。
    pub fn step_strike(&mut self, has_frame: &dyn Fn(u16, u8) -> bool) -> bool {
        while let Some(f) = self.strike.pop() {
            let frame = self.facing + f;
            if has_frame(self.shape, frame) {
                self.frame = frame;
                self.phase = 0;
                break;
            }
        }
        !self.strike.is_empty()
    }

    /// 回到站姿（沿用最後面向）。
    pub fn stand(&mut self, has_frame: &dyn Fn(u16, u8) -> bool) {
        self.phase = 0;
        self.led = false;
        if has_frame(self.shape, self.facing) {
            self.frame = self.facing;
        }
    }

    /// 實際顯示的位置（有覆寫就用覆寫）。
    pub fn display_pos(&self) -> (u16, u16, u8) {
        self.draw.unwrap_or((self.cur.0, self.cur.1, self.tz))
    }

    /// 指定時段（`None` = `npc.dat` 初始位置）的 tile 座標：取該時段的日程，否則往前找最近的一筆。
    /// 指定時段採用的日程項目：該時段的，否則往前找最近的一筆。
    pub fn entry_at(&self, slot: Option<u8>) -> Option<&ScheduleEntry> {
        let slot = slot?;
        (0..8u8).map(|d| (slot + 8 - d) % 8).find_map(|s| self.schedule.iter().find(|e| e.slot == s))
    }

    /// 這個時段該做的事。沒有日程表的 NPC 沿用目前的行程（`npc.dat` 或 usecode 設的），同 Exult。
    pub fn kind_at(&self, slot: Option<u8>) -> Option<u8> {
        let own = (self.schedule.is_empty() && !self.monster && self.num != 0).then_some(self.schedule_type);
        self.entry_at(slot).map(|e| e.kind).or(own)
    }

    pub fn position_at(&self, slot: Option<u8>) -> (u16, u16) {
        self.entry_at(slot).map_or((self.tx, self.ty), |e| (e.tx, e.ty))
    }
}

/// `cur` 這一格不只一個人時，挑附近一個沒人又站得上去的格子（先近圈，同圈挑靠 `toward` 的）。
fn step_aside(cur: (u16, u16), toward: (u16, u16), occupied: &HashMap<(u16, u16), u8>, lift: impl Fn(i32, i32) -> Option<i32>) -> Option<((u16, u16), i32)> {
    if occupied.get(&cur).is_none_or(|&c| c < 2) {
        return None;
    }
    (1..=2i32).find_map(|r| {
        (-r..=r)
            .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
            .filter(|&(dx, dy)| dx.abs().max(dy.abs()) == r)
            .filter_map(|(dx, dy)| {
                let (x, y) = (cur.0 as i32 + dx, cur.1 as i32 + dy);
                let tile = (crate::map::wrap(x), crate::map::wrap(y));
                if occupied.get(&tile).is_some_and(|&c| c > 0) {
                    return None;
                }
                Some((tile, lift(x, y)?))
            })
            .min_by_key(|&((x, y), _)| {
                let (dx, dy) = (crate::map::delta(toward.0.into(), x.into()).abs(), crate::map::delta(toward.1.into(), y.into()).abs());
                (dx.max(dy), dx + dy)
            })
    })
}

#[cfg(test)]
mod step_aside_tests {
    use super::*;

    #[test]
    fn stacked_followers_spread_out() {
        let mut occupied = HashMap::from([((10, 10), 3u8), ((12, 10), 1)]);
        let mut spots = Vec::new();
        for _ in 0..3 {
            if let Some((to, _)) = step_aside((10, 10), (12, 10), &occupied, |_, _| Some(0)) {
                *occupied.entry((10, 10)).or_default() -= 1;
                *occupied.entry(to).or_default() += 1;
                spots.push(to);
            }
        }
        // 三個人：兩個挪開、一個留在原格，沒有人再疊在一起。
        assert_eq!(spots.len(), 2);
        assert!(occupied.values().all(|&c| c <= 1), "{occupied:?}");
        // 沒路可站就不動。
        assert_eq!(step_aside((10, 10), (12, 10), &HashMap::from([((10, 10), 2)]), |_, _| None), None);
    }
}

impl WorldMap {
    /// 載入初始遊戲狀態：把可移動物件與 NPC 加進各 chunk 的物件清單。
    pub fn add_initial_state(&mut self, game: &GameDir, infos: &ShapeInfos) -> Result<StateReport> {
        let files = read_initgame(game)?;
        let mut rep = StateReport::default();
        self.bed_shapes = match game.kind {
            crate::game::GameKind::BlackGate => vec![696, 1011, 363, 312],
            crate::game::GameKind::SerpentIsle => vec![696, 1011],
        };
        self.table_dims = [971, 633, 847, 890, 964, 333, 1018, 1003, 1000, 283, 407].into_iter().map(|s| (s, infos.dims(s, 0))).collect();
        self.podium_shapes = if game.kind == crate::game::GameKind::BlackGate { vec![697] } else { vec![697, 776] };
        self.bed_spread = if game.kind == crate::game::GameKind::BlackGate { (3, 16) } else { (7, 20) };
        self.dough = if game.kind == crate::game::GameKind::BlackGate { (658, 0) } else { (863, 16) };

        self.forge_tops = [739, 991].map(|shape| {
            let (x, y, z) = infos.dims(shape, 0);
            (x, y, z)
        });

        let mut eggs = Vec::new();
        let mut contents = Vec::new();
        let mut books = Vec::new();
        let mut marks = Vec::new();
        let mut stones = Vec::new();
        let mut barges = Vec::new();
        let mut grounds = Vec::new();
        for sc in 0..144usize {
            let Some(data) = files.get(&format!("u7ireg{sc:02x}")) else { continue };
            let mut out = Vec::new();
            let mut c = Cur { b: data, p: 0 };
            let mut sink = IregOut {
                objects: Some(&mut out),
                eggs: Some(&mut eggs),
                contents: Some(&mut contents),
                books: Some(&mut books),
                marks: Some(&mut marks),
                stones: Some(&mut stones),
                barges: Some(&mut barges),
                grounds: Some(&mut grounds),
                ..Default::default()
            };
            read_ireg(&mut c, (16 * (sc % 12), 16 * (sc / 12)), (false, false, false), infos, &mut sink, &mut rep.skipped_entries);
            for o in out {
                let (cx, cy) = (o.tx as usize / 16, o.ty as usize / 16);
                if cx < CHUNKS_PER_SIDE && cy < CHUNKS_PER_SIDE {
                    self.objects[cy * CHUNKS_PER_SIDE + cx].push(o);
                    rep.loose_objects += 1;
                }
            }
        }

        self.eggs = eggs;
        self.owned = grounds.into_iter().collect();
        self.path_marks = marks;
        self.virtue_stones = stones;
        self.barges = barges;
        self.contents = contents.into_iter().collect();
        self.books = books.into_iter().collect();
        if game.kind == crate::game::GameKind::SerpentIsle {
            self.fix_silver_seed_lever();
        }
        if files.contains_key("npc.dat") {
            let (npcs, skipped) = read_initial_npcs(game, infos)?;
            rep.skipped_entries += skipped;
            rep.unused_npcs = npcs.iter().filter(|n| n.unused).count();
            self.npcs = npcs;
            rep.npcs = self.place_npcs(None);
        }
        Ok(rep)
    }

    /// 躺在石棺、箱子裡的 NPC 屍體屬於誰（quality = NPC 編號）。屍體還在，屍主就是死的：
    /// 原版資料沒有替格溫諾（死亡神殿石棺裡的那具）立死亡旗標，是屍體在代表這件事。
    pub fn entombed_owners(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.contents.values().flatten().filter(|i| matches!(i.shape, 400 | 402 | 414 | 762 | 778 | 892) && i.quality > 0).map(|i| i.quality as usize).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// 依時段（0..8）重新擺放 NPC；`None` = `npc.dat` 的初始位置。回傳放置的 NPC 數。
    ///
    /// 日程只記錄「該時段之後去哪裡」：取 `slot` 這一格的項目，沒有的話沿用之前最近一個時段。
    /// 原版 4 bytes 的日程沒有樓層資訊，因此保留 NPC 原本的 lift。
    /// 找出覆蓋世界像素 `(px, py)`（tile×8，含 lift 位移）附近的 NPC 編號；多個時取最近者。
    pub fn npc_at_pixel(&self, px: i32, py: i32) -> Option<usize> {
        self.npcs
            .iter()
            // 隱形的點不到（聖者自己除外）。
            .filter(|n| !n.unused && n.shape != 0 && (n.num == 0 || n.flags & 1 == 0))
            .filter_map(|n| {
                let (tx, ty, tz) = n.display_pos();
                let lft = 4 * tz as i32;
                // 身體中心約在錨點（腳）上方、左方各半個 tile 多一點。
                let (cx, cy) = (tx as i32 * 8 + 3 - lft, ty as i32 * 8 - 1 - lft);
                // 游標和人物可能在接縫兩邊：差值折回一圈之內。
                let off = |a: i32, b: i32| (a - b + crate::map::SPAN * 4).rem_euclid(crate::map::SPAN * 8) - crate::map::SPAN * 4;
                let d = off(px, cx).abs().max(off(py, cy).abs());
                (d <= 9).then_some((d, n.num))
            })
            .min()
            .map(|(_, n)| n)
    }

    /// 畫面像素上最前面的人物：`hit` 判斷它的影像在那一點是否不透明。回傳編號與 `(lift, ty, tx)`。
    pub fn npc_hit(&self, px: i32, py: i32, lift_cutoff: u8, hit: &dyn Fn(&FixedObject) -> bool) -> Option<(usize, (u8, u16, u16))> {
        // 人物影像不超過幾格大，先粗略篩掉遠的。
        let (tx, ty) = (px / 8, py / 8);
        self.npcs
            .iter()
            .filter(|n| !n.unused && n.shape != 0 && (n.num == 0 || n.flags & 1 == 0))
            .filter_map(|n| {
                let (x, y, z) = n.display_pos();
                if z >= lift_cutoff || crate::map::delta(tx, x.into()).abs() > 12 || crate::map::delta(ty, y.into()).abs() > 12 {
                    return None;
                }
                let o = FixedObject { kind: ObjKind::Npc, tx: x, ty: y, tz: z, shape: n.shape, frame: n.frame, quality: 0, temporary: false };
                hit(&o).then_some((n.num, (z, y, x)))
            })
            .max_by_key(|&(_, (z, y, x))| (z, x as u32 + y as u32))
    }

    /// 劇情把 NPC 從場上拿掉：退出隊伍、停在 [`LIMBO`]。蛋孵出的怪物直接消失。
    pub fn remove_npc(&mut self, i: usize, monster: bool) {
        let Some(n) = self.npcs.get_mut(i).filter(|n| n.num > 0) else { return };
        if monster {
            n.unused = true;
        } else {
            n.follow = false;
            n.schedule_type = 15;
            n.action = Some(15);
            n.hold();
            (n.cur, n.tz) = ((LIMBO.0 as u16, LIMBO.1 as u16), LIMBO.2 as u8);
        }
        self.sync_npc_objects();
    }

    /// 清掉範圍內（含邊界）shape、frame 相符的地上物，NPC 不動。回傳清掉幾件。
    pub fn remove_from_area(&mut self, shape: i64, frame: i64, from: (i64, i64), to: (i64, i64)) -> usize {
        let clamp = |v: i64| (v.clamp(0, 3071) / 16) as usize;
        let mut gone = Vec::new();
        for cy in clamp(from.1)..=clamp(to.1) {
            for cx in clamp(from.0)..=clamp(to.0) {
                let Some(list) = self.objects.get_mut(cy * 192 + cx) else { continue };
                list.retain(|o| {
                    let inside = (from.0..=to.0).contains(&(o.tx as i64)) && (from.1..=to.1).contains(&(o.ty as i64));
                    let wanted = o.shape as i64 == shape && o.frame as i64 == frame;
                    let remove = o.kind != ObjKind::Npc && inside && wanted;
                    if remove {
                        gone.push((o.tx, o.ty, o.tz, o.shape));
                    }
                    !remove
                });
            }
        }
        for key in &gone {
            self.contents.remove(key);
            self.books.remove(key);
        }
        gone.len()
    }

    /// 劇情換掉 NPC 的日程表。原本那份留著，讀檔時還原。
    pub fn reschedule(&mut self, i: usize, entries: Vec<ScheduleEntry>) {
        let Some(n) = self.npcs.get_mut(i) else { return };
        let old = std::mem::replace(&mut n.schedule, entries);
        self.rescheduled.entry(i).or_insert(old);
    }

    /// 修正原版蛇島資料的錯位（照 Exult `read_ireg_objects`）：銀種子洞穴裡的拉桿卡在底座裡面、
    /// 拉不動，移到底座上。讀舊存檔後也要再做一次。
    pub fn fix_silver_seed_lever(&mut self) {
        const LEVER: u16 = 787;
        const FROM: (u16, u16) = (2936, 2726);
        const TO: (u16, u16, u8) = (2937, 2727, 2);
        let chunk = |x: u16, y: u16| (y as usize / 16) * 192 + x as usize / 16;
        let near = |o: &FixedObject| o.shape == LEVER && o.kind != ObjKind::Npc && crate::map::dist((o.tx, o.ty), FROM) <= 5;
        let Some(list) = self.objects.get_mut(chunk(FROM.0, FROM.1)) else { return };
        let Some(at) = list.iter().position(near) else { return };
        let mut lever = list.remove(at);
        (lever.tx, lever.ty, lever.tz) = TO;
        if let Some(list) = self.objects.get_mut(chunk(TO.0, TO.1)) {
            list.push(lever);
        }
    }

    /// `set_polymorph`：換成別的外形；換回原本的（聖者換成任一種聖者外形也算）就解除。
    /// 回傳之後是否處於變形狀態。
    pub fn polymorph(&mut self, i: usize, shape: u16) -> bool {
        const AVATAR_SHAPES: [u16; 2] = [721, 989];
        let Some(n) = self.npcs.get_mut(i) else { return false };
        let original = self.polymorphed.get(&i).copied().unwrap_or(n.shape);
        let back = shape == original || (i == 0 && AVATAR_SHAPES.contains(&shape));
        n.shape = if back { original } else { shape };
        // 站姿，面向不變。
        n.frame = n.facing;
        if back {
            self.polymorphed.remove(&i);
        } else {
            self.polymorphed.insert(i, original);
        }
        !back
    }

    /// 解除所有變形（讀檔時先還原再套存檔的）。
    pub fn restore_shapes(&mut self) {
        for (i, shape) in std::mem::take(&mut self.polymorphed) {
            if let Some(n) = self.npcs.get_mut(i) {
                n.shape = shape;
            }
        }
    }

    /// 改一個時段的活動與地點（沒有這個時段就新增）。
    pub fn modify_schedule(&mut self, i: usize, entry: ScheduleEntry) {
        let Some(n) = self.npcs.get(i) else { return };
        let mut list = n.schedule.clone();
        match list.iter_mut().find(|e| e.slot == entry.slot) {
            Some(e) => *e = entry,
            None => {
                list.push(entry);
                list.sort_by_key(|e| e.slot);
            }
        }
        self.reschedule(i, list);
    }

    /// 把一個 NPC 的日程還原成資料檔的。
    pub fn revert_schedule(&mut self, i: usize) {
        if let (Some(old), Some(n)) = (self.rescheduled.remove(&i), self.npcs.get_mut(i)) {
            n.schedule = old;
        }
    }

    /// 把劇情換過的日程還原成資料檔的。
    pub fn restore_schedules(&mut self) {
        for (i, old) in std::mem::take(&mut self.rescheduled) {
            if let Some(n) = self.npcs.get_mut(i) {
                n.schedule = old;
            }
        }
    }

    /// 放掉「留在原地」，照 `slot` 時段的日程做事。聖者附近走得到就走過去，否則直接出現在定點。
    pub fn run_schedule(&mut self, i: usize, slot: u8, col: &crate::walk::Collision) {
        const NEAR: i32 = 48;
        let Some(at) = self.npcs.first().map(|a| a.cur) else { return };
        let Some(n) = self.npcs.get_mut(i).filter(|n| n.num > 0 && !n.follow && !n.monster && !n.unused) else { return };
        let Some(kind) = n.kind_at(Some(slot)) else { return };
        let goal = n.position_at(Some(slot));
        let near = |p: (u16, u16)| crate::map::dist(p, at) <= NEAR;
        n.held = false;
        n.roam = None;
        n.draw = None;
        n.path.clear();
        n.path_goal = None;
        n.schedule_type = kind;
        n.action = Some(kind);
        if goal != n.cur {
            match (near(n.cur) || near(goal)).then(|| col.find_path(n.cur, goal, n.tz as i32, 20_000)).flatten() {
                Some(mut p) => {
                    p.reverse();
                    n.path = p;
                    n.path_goal = Some(goal);
                }
                None => (n.cur, n.tz) = (goal, n.home_z),
            }
        }
        self.sync_npc_objects();
    }

    /// 原地等待的 NPC（`npc.dat` 行程 15）留在 `npc.dat` 的位置：日程表上的座標要到換時段才算數。
    /// 蛇島開場船上的三位同伴就是這樣。
    pub fn keep_waiting(&mut self) {
        for n in self.npcs.iter_mut().filter(|n| n.num > 0 && !n.unused && !n.monster && n.schedule_type == WAIT) {
            n.cur = (n.tx, n.ty);
            n.action = Some(WAIT);
            n.hold();
        }
        self.sync_npc_objects();
    }

    /// 依時段重新擺放所有 NPC（瞬間移到該時段的日程位置）。
    pub fn place_npcs(&mut self, slot: Option<u8>) -> usize {
        for n in &mut self.npcs {
            n.cur = n.position_at(slot);
            n.tz = n.home_z;
            n.action = n.kind_at(slot);
            n.held = false;
            n.roam = None;
            n.draw = None;
            n.path.clear();
            n.path_goal = None;
        }
        self.sync_npc_objects()
    }

    /// 日程資料沒有高度（Exult 照放在 0），直接放到定點的 NPC 可能卡在物件裡。腳下那格在目前高度站不住時，
    /// 改到最接近、且能走到旁邊某一格的可站高度；找不到就不動。坐著、睡覺這類行程腳下本來就是家具：
    /// 只有連周圍一圈都站不住時才調整。
    pub fn settle_heights(&mut self, col: &crate::walk::Collision) {
        let mut changed = false;
        for n in &mut self.npcs {
            if n.unused || n.shape == 0 || n.num == 0 || n.monster || (n.held && !n.in_party()) || n.draw.is_some() || !n.path.is_empty() || n.path_goal.is_some_and(|g| g != n.cur) {
                continue;
            }
            let (x, y, z) = (n.cur.0 as i32, n.cur.1 as i32, n.tz as i32);
            if col.lift_at(x, y, z, 3) == Some(z) {
                continue;
            }
            let beside = |h: i32| (-1..=1).any(|dy| (-1..=1).any(|dx| (dx, dy) != (0, 0) && col.lift_at(x + dx, y + dy, h, 3).is_some()));
            if n.action.and_then(pose_for).is_some() && beside(z) {
                continue;
            }
            // 隊友只往下找：往上最近的可站高度常是屋頂。
            let party = n.in_party();
            if let Some(best) = (0..16).filter(|&h| (!party || h <= z) && col.lift_at(x, y, h, 3) == Some(h) && beside(h)).min_by_key(|&h| ((h - z).abs(), h)) {
                n.tz = best as u8;
                changed = true;
            }
        }
        if changed {
            self.sync_npc_objects();
        }
    }

    /// 找出需要（重新）尋路的 NPC：目標與上次不同且尚未到達。呼叫後這些 NPC 先原地等待，
    /// 路徑由 [`Self::apply_path`] 填入（可在背景執行緒計算）。
    pub fn request_paths(&mut self, slot: u8) -> Vec<crate::walk::PathRequest> {
        let mut out = Vec::new();
        let mut cooled = Vec::new();
        let mut waking = Vec::new();
        for (idx, n) in self.npcs.iter_mut().enumerate() {
            if n.unused || n.shape == 0 || n.num == 0 || n.follow || n.monster || n.scripted {
                continue;
            }
            // 原地等待的人換時段也不走（Exult `schedule_npcs` 跳過 `wait`），要等劇情改掉他的活動。
            if n.action == Some(WAIT) {
                continue;
            }
            if n.held {
                // 換時段就回到最近一個日程項目（Exult `update_schedule`）；沒有日程表的、打到一半的留著。
                if n.schedule.is_empty() || (n.action == Some(0) && n.opponent.is_some()) {
                    continue;
                }
                n.held = false;
            }
            let kind = n.kind_at(Some(slot));
            // 沒有日程表就沒有要去的地方（Exult 換時段時不動他們），劇情或追逐把他帶到哪就留在哪。
            if n.schedule.is_empty() {
                if n.action != kind {
                    n.action = kind;
                    n.roam = None;
                }
                continue;
            }
            let goal = n.position_at(Some(slot));
            // 走動中的 NPC 目的地一直在變，要比走動前的日程目的地。
            let current = n.roam.map_or(n.path_goal, |r| r.home);
            if current == Some(goal) && n.action == kind {
                continue;
            }
            if let Some(roam) = n.roam.filter(|_| n.action == Some(13)) {
                cooled.push(roam.center);
            }
            n.roam = None;
            n.path_goal = Some(goal);
            // 換成不是睡覺的日程才起床；要打架的人沒空鋪床。
            if n.draw.is_some() && kind != Some(14) && kind != Some(0) {
                if let Some(bed) = n.bed.take() {
                    waking.push((idx, bed));
                }
            }
            // 決鬥的對手不再是對手了（打完或換了日程）。
            if n.action == Some(27) && kind != Some(27) {
                n.opponent = None;
                self.practice.remove(&idx);
            }
            if matches!(n.action, Some(7 | 23)) && !matches!(kind, Some(7 | 23)) {
                self.bell_calls.remove(&idx);
            }
            if n.action == Some(23) && kind != Some(23) {
                if let Some(mut w) = self.waiters.remove(&idx) {
                    waiter::put_down(&mut self.objects, &mut w, (n.cur.0, n.cur.1, n.tz));
                }
            }
            if n.action == Some(30) && kind != Some(30) {
                self.desks.remove(&idx);
            }
            if n.action == Some(5) && kind != Some(5) {
                if let Some(e) = self.eats.remove(&idx) {
                    eat::finish(&mut self.objects, &e, n.cur);
                    self.reshaped = true;
                }
            }
            n.action = kind;
            n.draw = None;
            n.stood_up = false;
            n.path.clear();
            if n.cur != goal {
                out.push(crate::walk::PathRequest { idx, from: n.cur, goal, z: n.tz as i32 });
            }
        }
        for (idx, bed) in waking {
            self.make_bed(idx, bed);
        }
        for center in cooled {
            forge::cool(&mut self.objects, center);
        }
        out
    }

    /// 填入尋路結果；`path` 為 `None`（找不到路）時直接傳送。結果過期（目標已改）則忽略。
    pub fn apply_path(&mut self, req: &crate::walk::PathRequest, path: Option<Vec<(u16, u16)>>) {
        let Some(n) = self.npcs.get_mut(req.idx) else { return };
        if n.path_goal != Some(req.goal) || n.cur != req.from {
            return;
        }
        match path {
            Some(mut p) => {
                p.reverse();
                n.path = p;
            }
            None => {
                n.cur = req.goal;
                n.tz = n.home_z;
            }
        }
    }

    /// 每位 NPC 沿已有的路徑走 `steps` 格，並換上走路影格（北／南／西／東各有「站、右腳、站、左腳」循環；
    /// 該 shape 沒有這些影格時維持原影格）。回傳尚未到達目標的人數。
    pub fn advance_npcs(&mut self, steps: usize, col: &crate::walk::Collision, has_frame: &dyn Fn(u16, u8) -> bool) -> usize {
        self.anim_tick = self.anim_tick.wrapping_add(1);
        let tick = self.anim_tick;
        let mut moving = 0;
        // 每格有幾個人（含主角）：NPC 不走進有人的格子，等一下；等太久（互相堵住）就硬走過去。
        let mut occupied: HashMap<(u16, u16), u8> = HashMap::new();
        for n in self.npcs.iter().filter(|n| !n.unused && n.shape != 0) {
            *occupied.entry(n.cur).or_default() += 1;
        }
        for n in &mut self.npcs {
            if n.unused || n.shape == 0 || n.num == 0 || n.scripted || !n.strike.is_empty() {
                continue;
            }
            // 閒逛的步伐只有趕路的一半（Exult `2 * std_delay`）。
            // 到定點後每個 tick 都要更新，動作影格才會播。
            if n.roam.is_some() && n.path_goal.is_some_and(|g| g != n.cur) && !matches!(n.action, Some(3 | 9 | 20 | 25 | 29)) && !n.follow && !tick.is_multiple_of(2) {
                continue;
            }
            if n.follow || n.monster || n.knocked_out() {
                // 昏迷的人和中招的怪物躺著（Exult `Actor::sleep_frame`）。隊友好了在這裡站起來；怪物
                // 有些本來就躺著，由 `status_tick` 叫中過招的那些起來。
                if n.immobile() {
                    n.path.clear();
                    n.path_goal = None;
                    n.lie_down(has_frame);
                    continue;
                } else if n.follow && n.frame & 15 == SLEEP_FRAME {
                    n.stand(has_frame);
                }
            } else if n.immobile() {
                // 中招的居民停在原地，路徑留著，好了接著走；躺下和爬起來在 `status_tick`。
                continue;
            }
            let arrived = n.path_goal.is_none_or(|g| g == n.cur);
            let from = n.cur;
            if !arrived {
                moving += 1;
                for _ in 0..steps {
                    let Some(&next) = n.path.last() else { break };
                    if next != n.path_goal.unwrap_or(next) && occupied.get(&next).is_some_and(|&c| c > 0) && n.wait < 12 {
                        n.wait += 1;
                        break;
                    }
                    n.wait = 0;
                    n.path.pop();
                    if let Some(c) = occupied.get_mut(&n.cur) {
                        *c = c.saturating_sub(1);
                    }
                    n.cur = next;
                    // 上下台階（和尋路用同一套判定；踏上椅子之類被擋的終點時高度不變）。
                    if let Some(z) = col.lift_at(next.0 as i32, next.1 as i32, n.tz as i32, 3) {
                        n.tz = z as u8;
                    }
                    *occupied.entry(next).or_default() += 1;
                }
            }
            let (dx, dy) = (crate::map::delta(from.0.into(), n.cur.0.into()), crate::map::delta(from.1.into(), n.cur.1.into()));
            if dx != 0 || dy != 0 {
                n.walk_frame(dx, dy, has_frame);
            } else if !n.led && (n.phase != 0 || (!arrived && n.path.is_empty())) {
                n.stand(has_frame);
            }
            if arrived && n.phase == 0 {
                Self::pose_npc(n, tick, has_frame);
            }
        }
        // 停下來的隊友和敵人不能疊在別人身上：互相堵住時會硬走過去，之後就卡在那裡。
        // 劇情替身等其他角色不動，免得走不到指定的路徑標記。
        if let Some(avatar) = self.npcs.first().map(|a| a.cur) {
            for n in self.npcs.iter_mut().filter(|n| (n.follow || n.monster && n.alignment >= 2) && n.num > 0 && !n.unused && !n.scripted && !n.out_cold() && n.path_goal.is_none_or(|g| g == n.cur)) {
                let z = n.tz as i32;
                let Some((to, nz)) = step_aside(n.cur, avatar, &occupied, |x, y| col.lift_at(x, y, z, 3)) else { continue };
                let (dx, dy) = (crate::map::delta(n.cur.0.into(), to.0.into()), crate::map::delta(n.cur.1.into(), to.1.into()));
                if let Some(c) = occupied.get_mut(&n.cur) {
                    *c = c.saturating_sub(1);
                }
                *occupied.entry(to).or_default() += 1;
                (n.cur, n.tz) = (to, nz.clamp(0, 255) as u8);
                n.path.clear();
                n.path_goal = None;
                n.walk_frame(dx.signum(), dy.signum(), has_frame);
            }
        }
        self.sync_npc_objects();
        moving
    }

    /// 走動類行程（閒逛、顧店、吃草、漫遊、踱步）：到定點後歇一下再挑下一個目的地。
    /// 只處理 `near` 附近的 NPC（遠處的 Exult 也不活動）。`rand(n)` 回傳 `0..n`。
    /// NPC 不會開門，所以不走穿過 `closed`（關著的門）的路。
    /// 回傳走到聖者身邊、想開口的 NPC（開口後用 [`Self::mark_talked`] 記下）。
    pub fn roam_npcs(&mut self, col: &crate::walk::Collision, closed: &std::collections::HashSet<(u16, u16)>, near: (u16, u16), rand: &mut dyn FnMut(u32) -> u32) -> Option<usize> {
        const RANGE: i32 = 48;
        const FOLLOW_LIMIT: i32 = 40;
        /// Exult `Talk_schedule`：這麼近就可以開口。
        const TALK: i32 = 5;
        let near_z = self.npcs.first().map(|a| a.tz);
        let mut wants = None;
        // 打完架的怪物：聖者走遠（超出戰鬥範圍）就回去做原本的事。
        for n in self.npcs.iter_mut().filter(|n| n.monster && n.action.is_none() && moves_about(n.schedule_type)) {
            if (crate::map::dist(n.cur, near) as u16) > crate::combat::RANGE as u16 {
                n.action = Some(n.schedule_type);
                n.roam = None;
            }
        }
        let on_errand = self.on_errand;
        // 只有聖者看得到的範圍才觸發。
        const EARSHOT: i32 = 10;
        self.barkers.clear();
        self.seek_foes(col, closed);
        self.seek_duelists(rand);
        self.practise(col, closed, rand);
        self.answer_bells(col, closed);
        self.walk_off(col, closed, rand);
        // 玩遊戲的孩子彼此追逐。
        // 旅店用餐（Exult `Eat_at_inn_schedule`）：坐在桌邊的人，2 格內的食物（377）每隔 5–17 秒有 1/5 機會被吃掉一份。
        for (i, n) in self.npcs.iter().enumerate() {
            let Some(seat) = n.draw.filter(|_| n.action == Some(26) && !n.unused) else {
                self.meals.remove(&i);
                continue;
            };
            let wait = self.meals.entry(i).or_insert_with(|| 25 + rand(60) as u8);
            *wait = wait.saturating_sub(1);
            if *wait == 0 {
                *wait = 25 + rand(60) as u8;
                if rand(5) == 0 && eat_food(&mut self.objects, (seat.0, seat.1)) {
                    self.reshaped = true;
                }
            }
        }
        // 旅店的客人（坐著的看座位）與所有站著的人（服務生要用）。
        let diners: Vec<(usize, (u16, u16), u8)> =
            self.npcs.iter().enumerate().filter(|(_, n)| !n.unused && n.shape != 0 && n.action == Some(26)).map(|(i, n)| (i, n.draw.map_or(n.cur, |d| (d.0, d.1)), n.tz)).collect();
        let people: Vec<(u16, u16)> =
            if self.npcs.iter().any(|n| n.action == Some(23)) { self.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| n.draw.map_or(n.cur, |d| (d.0, d.1))).collect() } else { Vec::new() };
        let kids: Vec<(usize, (u16, u16), u8)> = self.npcs.iter().enumerate().filter(|(_, n)| !n.unused && n.shape != 0 && n.action == Some(25)).map(|(i, n)| (i, n.cur, n.tz)).collect();
        for (i, n) in self.npcs.iter_mut().enumerate() {
            if n.unused || n.shape == 0 || n.num == 0 || n.follow || n.scripted || (n.draw.is_some() && n.action != Some(30)) || n.immobile() || on_errand == Some(i) {
                continue;
            }
            // 打起來的巡邏者交給戰鬥處理，打完才接著走。
            if self.bell_calls.contains_key(&i) {
                continue;
            }
            if matches!(n.action, Some(27 | 29)) && (n.opponent.is_some() || self.practice.contains_key(&i)) {
                continue;
            }
            let Some(kind) = n.action.filter(|k| matches!(k, 1 | 2 | 3 | 34 | 4 | 6 | 7 | 8 | 9 | 11 | 12 | 13 | 17 | 18 | 19 | 20 | 21 | 22 | 23 | 25 | 27 | 28 | 29 | 30 | 31)) else {
                n.roam = None;
                continue;
            };
            let gap = crate::map::dist(n.cur, near);
            // 跟隨的人被甩得太遠（傳送、飛走）就直接出現在聖者旁邊。
            if kind == 31 && gap > FOLLOW_LIMIT {
                let z = near_z.unwrap_or(n.tz);
                let spot = [(2, 0), (0, 2), (-2, 0), (0, -2), (2, 2), (-2, -2), (3, 0), (0, 3)].into_iter().find_map(|(dx, dy)| {
                    let (x, y) = (near.0 as i32 + dx, near.1 as i32 + dy);
                    let tz = col.lift_at(x, y, z as i32, 3)?;
                    Some(((crate::map::wrap(x), crate::map::wrap(y)), u8::try_from(tz).ok()?))
                });
                if let Some((to, tz)) = spot {
                    (n.cur, n.tz) = (to, tz);
                    n.path.clear();
                    n.path_goal = Some(to);
                }
                continue;
            }
            // 鏡頭看著的那一帶也要動（Exult 的活動範圍跟著 camera actor）。
            if gap > RANGE && self.eye.is_none_or(|e| crate::map::dist(n.cur, e) > RANGE) {
                continue;
            }
            // 吃飯（Exult `Eat_schedule`）：坐著的人桌上擺盤子與食物，隔一陣子吃一份。
            if kind == 5 && n.draw.is_some() {
                let mut eat = self.eats.remove(&i).unwrap_or_default();
                let mut scene = eat::Scene { objects: &mut self.objects, dims: &self.table_dims, rand, reshaped: false };
                eat::step(n, &mut eat, &mut scene);
                self.reshaped |= scene.reshaped;
                // 吃飽了就起身走動，不再坐回去。
                if eat.finished() {
                    n.draw = None;
                    n.stood_up = true;
                }
                self.eats.insert(i, eat);
                continue;
            }
            // 辦公（Exult `Desk_schedule`）：坐著的人隔一陣子走去桌邊整理文具再回來坐下。
            if kind == 30 {
                // 還在趕往座位或正在走。
                if n.path_goal.is_some_and(|g| g != n.cur) && !n.path.is_empty() {
                    continue;
                }
                let mut desk = self.desks.remove(&i).unwrap_or_default();
                let mut scene = desk::Scene { objects: &mut self.objects, col, closed, dims: &self.table_dims, rand, reshaped: false };
                desk::step(n, &mut desk, &mut scene);
                self.reshaped |= scene.reshaped;
                let reach = desk::reaching(&desk);
                self.desks.insert(i, desk);
                let swinging = reach && n.draw.is_none();
                n.roam
                    .get_or_insert(Roam {
                        center: n.cur,
                        home: None,
                        pause: 0,
                        patrol: Patrol::default(),
                        talked: false,
                        work: None,
                        swinging: false,
                        grown: 0,
                        forge: Forge::default(),
                        bowing: false,
                        steal_wait: 0,
                    })
                    .swinging = swinging;
                continue;
            }
            // 34 = 走過來盤問的衛兵。
            if matches!(kind, 3 | 34) {
                let z = near_z.unwrap_or(n.tz);
                let d = crate::map::dist(n.cur, near);
                let roam = n.roam.get_or_insert(Roam {
                    center: n.cur,
                    home: n.path_goal.or(Some(n.cur)),
                    pause: 0,
                    patrol: Patrol::default(),
                    talked: false,
                    work: None,
                    swinging: false,
                    grown: 0,
                    forge: Forge::default(),
                    bowing: false,
                    steal_wait: 0,
                });
                if roam.talked {
                    continue;
                }
                let at = |p: (u16, u16)| (p.0 as i32, p.1 as i32);
                if d <= TALK && z / 5 == n.tz / 5 && col.clear_line(at(n.cur), at(near), n.tz as i32, &|x, y| closed.contains(&(x as u16, y as u16))) {
                    wants = wants.or(Some(i));
                    n.path.clear();
                    n.path_goal = Some(n.cur);
                    continue;
                }
                if roam.pause > 0 {
                    roam.pause -= 1;
                    continue;
                }
                roam.pause = 4;
                // 走向聖者，停在旁邊一格。
                if let Some(mut p) = col.find_path_to(n.cur, near, n.tz as i32, z as i32, 4_000).filter(|p| p.iter().all(|t| !closed.contains(t))) {
                    p.pop();
                    n.path_goal = p.last().copied().or(Some(n.cur));
                    p.reverse();
                    n.path = p;
                }
                continue;
            }
            // 小偷（Exult `Thief_schedule`）：還不到時間就在聖者附近六格內閒晃，到了就貼上去，貼著時三次有兩次偷走一枚錢。
            if kind == 22 {
                let roam = n.roam.get_or_insert(Roam {
                    center: n.cur,
                    home: n.path_goal.or(Some(n.cur)),
                    pause: 0,
                    patrol: Patrol::default(),
                    talked: false,
                    work: None,
                    swinging: false,
                    grown: 0,
                    forge: Forge::default(),
                    bowing: false,
                    steal_wait: 0,
                });
                if roam.pause > 0 {
                    roam.pause -= 1;
                    continue;
                }
                let open = |p: &[(u16, u16)]| p.iter().all(|t| !closed.contains(t));
                let z = near_z.unwrap_or(n.tz);
                let d = crate::map::dist(n.cur, near);
                let path = if roam.steal_wait > 0 {
                    roam.steal_wait -= 1;
                    roam.pause = rand(16) as u8;
                    let mut around = |v: u16| i32::from(crate::map::wrap(v as i32 - 6 + rand(12) as i32));
                    let (x, y) = (around(near.0), around(near.1));
                    col.find_path(n.cur, (x as u16, y as u16), n.tz as i32, 1_000).filter(|p| walkable(col, n.tz, p))
                } else if d <= 1 && z / 5 == n.tz / 5 {
                    if rand(3) != 0 {
                        self.thefts.push(i);
                    }
                    roam.steal_wait = (32 + rand(32)) as u8;
                    roam.pause = 4 + rand(8) as u8;
                    n.facing = facing_toward(n.cur, near);
                    continue;
                } else {
                    roam.pause = 4 + rand(4) as u8;
                    col.find_path_to(n.cur, near, n.tz as i32, z as i32, 4_000).map(|mut p| {
                        p.pop();
                        p
                    })
                };
                match path.filter(|p| !p.is_empty() && open(p)) {
                    Some(mut p) => {
                        n.path_goal = p.last().copied();
                        p.reverse();
                        n.path = p;
                    }
                    None => roam.pause = 8 + rand(8) as u8,
                }
                continue;
            }
            // 跟著聖者（Exult `Hound_schedule`）與怕生（`Shy_schedule`）：隨聖者的位置反應，不等走完。
            // 31 = 跟著聖者走（Exult `Follow_avatar_schedule`）。
            if matches!(kind, 9 | 20 | 31) {
                // 還在趕往日程地點、聖者又沒近到要理會時，不要插手（插手會讓背景算好的路徑作廢）。
                let d = crate::map::dist(n.cur, near);
                let transit = n.roam.is_none() && n.path_goal.is_some_and(|g| g != n.cur);
                if kind != 31 && transit && d > if kind == 20 { 10 } else { 20 } {
                    continue;
                }
                let roam = n.roam.get_or_insert(Roam {
                    center: n.cur,
                    home: n.path_goal.or(Some(n.cur)),
                    pause: 0,
                    patrol: Patrol::default(),
                    talked: false,
                    work: None,
                    swinging: false,
                    grown: 0,
                    forge: Forge::default(),
                    bowing: false,
                    steal_wait: 0,
                });
                if roam.pause > 0 {
                    roam.pause -= 1;
                    continue;
                }
                let open = |p: &[(u16, u16)]| p.iter().all(|t| !closed.contains(t));
                let path = if kind == 31 {
                    roam.pause = 1;
                    if d <= 3 {
                        continue;
                    }
                    let z = near_z.unwrap_or(n.tz) as i32;
                    col.find_path_to(n.cur, near, n.tz as i32, z, 4_000).map(|mut p| {
                        p.truncate(p.len().saturating_sub(2));
                        p
                    })
                } else if kind == 9 {
                    roam.pause = 2 + rand(3) as u8;
                    if d <= EARSHOT && proximity_odds(kind).is_some_and(|o| rand(o) + 1 == o) {
                        self.barkers.push(i);
                        roam.pause = 30 + rand(20) as u8;
                        continue;
                    }
                    if d < 3 {
                        n.facing = facing_toward(n.cur, near);
                        n.path.clear();
                        n.path_goal = Some(n.cur);
                        continue;
                    }
                    if d > 20 {
                        continue;
                    }
                    let z = near_z.unwrap_or(n.tz) as i32;
                    col.find_path_to(n.cur, near, n.tz as i32, z, 4_000).map(|mut p| {
                        // 停在離聖者一兩格的地方。
                        p.truncate(p.len().saturating_sub(1 + rand(2) as usize));
                        p
                    })
                } else if d > 10 {
                    roam.pause = 4 + rand(5) as u8;
                    if rand(3) != 0 {
                        continue;
                    }
                    let mut step = |v: u16| i32::from(crate::map::wrap(v as i32 - 3 + rand(6) as i32));
                    let (x, y) = (step(n.cur.0), step(n.cur.1));
                    col.find_path(n.cur, (x as u16, y as u16), n.tz as i32, 500).filter(|p| walkable(col, n.tz, p))
                } else {
                    roam.pause = 1;
                    // 往反方向躲，靠得越近躲得越遠；被擋住就試短一點或只沿一個軸。
                    let (dx, dy) = (crate::map::delta(near.0.into(), n.cur.0.into()), crate::map::delta(near.1.into(), n.cur.1.into()));
                    let factor = match d {
                        0..2 => 9,
                        2..4 => 4,
                        4..7 => 2,
                        _ => 1,
                    };
                    let (fx, fy) = (dx * factor, dy * factor);
                    [(fx, fy), (dx, dy), (fx, 0), (0, fy)].into_iter().filter(|&v| v != (0, 0)).find_map(|(ox, oy)| {
                        let (x, y) = (i32::from(crate::map::wrap(n.cur.0 as i32 + ox.clamp(-12, 12))), i32::from(crate::map::wrap(n.cur.1 as i32 + oy.clamp(-12, 12))));
                        col.find_path(n.cur, (x as u16, y as u16), n.tz as i32, 1_000).filter(|p| open(p) && walkable(col, n.tz, p))
                    })
                };
                if let Some(mut p) = path.filter(|p| !p.is_empty() && open(p)) {
                    n.path_goal = p.last().copied();
                    p.reverse();
                    n.path = p;
                }
                continue;
            }
            // 還在路上。
            if n.path_goal.is_some_and(|g| g != n.cur) && !n.path.is_empty() {
                continue;
            }
            // 趕往日程地點途中（路徑在背景計算）不要插手。
            if n.roam.is_none() && n.path_goal.is_some_and(|g| g != n.cur) {
                continue;
            }
            let roam = n.roam.get_or_insert(Roam {
                center: n.cur,
                home: n.path_goal.or(Some(n.cur)),
                pause: 0,
                patrol: Patrol::default(),
                talked: false,
                work: None,
                swinging: false,
                grown: 0,
                forge: Forge::default(),
                bowing: false,
                steal_wait: 0,
            });
            if roam.pause > 0 {
                roam.pause -= 1;
                continue;
            }
            let center = roam.center;
            // 蛇島沒有路徑標記可走的巡邏者，Exult 改排閒逛，也照閒逛的機率開口。
            let odds = proximity_odds(if kind == 29 && roam.patrol.lost && self.lost_patrol_loiters { 11 } else { kind });
            if crate::map::dist(n.cur, self.eye.unwrap_or(near)) <= EARSHOT && odds.is_some_and(|o| rand(o) + 1 == o) {
                self.barkers.push(i);
                // 講完停一陣子，免得一直重複（tick 為 0.2 秒）。
                roam.pause = 30 + rand(20) as u8;
                continue;
            }
            if kind == 13 {
                let mut progress = roam.forge;
                // 器具不齊就原地揮鎚。
                let tick = forge::step(n, &mut progress, center, &mut self.objects, col, closed, self.forge_tops).unwrap_or(forge::Tick { pause: 8, swinging: true, bowing: false });
                if let Some(roam) = &mut n.roam {
                    (roam.forge, roam.pause, roam.swinging, roam.bowing) = (progress, tick.pause, tick.swinging, tick.bowing);
                }
                continue;
            }
            if matches!(kind, 18 | 21) {
                let mut progress = roam.forge;
                // 器具不齊就原地伸手。
                let mut ware = crate::craft::Ware { dough: self.dough, dims: &self.table_dims, changed: false, rand: &mut *rand, potion_frames: self.potion_frames };
                let tick = crate::craft::step(n, &mut progress, center, &mut self.objects, col, closed, &mut ware).unwrap_or(forge::Tick { pause: 8, swinging: true, bowing: false });
                self.reshaped |= ware.changed;
                if let Some(roam) = &mut n.roam {
                    (roam.forge, roam.pause, roam.swinging, roam.bowing) = (progress, tick.pause, tick.swinging, tick.bowing);
                }
                continue;
            }
            // 縫紉只在原地做事。
            if kind == 19 {
                roam.pause = 4 + rand(4) as u8;
                continue;
            }
            // 吃草的走到定點後，多半先低頭吃一陣子再換地方。
            if kind == 17 {
                if !roam.swinging && rand(4) != 0 {
                    (roam.swinging, roam.pause) = (true, 6 + rand(10) as u8);
                    continue;
                }
                roam.swinging = false;
            }
            if matches!(kind, 6 | 8) {
                let cheb = |a: (u16, u16), b: (u16, u16)| crate::map::dist(a, b);
                if let Some(at) = roam.work {
                    if cheb(n.cur, at) <= 2 {
                        if roam.swinging {
                            let struck = strike(&mut self.objects, kind, at, rand);
                            self.reshaped |= matches!(struck, Struck::Uncovered);
                            if let Struck::Harvested(group) = struck {
                                if roam.grown < 4 && rand(2) == 0 {
                                    grow_crops(&mut self.objects, n.cur, group, rand);
                                    roam.grown += 1;
                                }
                            }
                            if !matches!(struck, Struck::Again) {
                                (roam.work, roam.swinging, roam.pause) = (None, false, 2 + rand(6) as u8);
                                continue;
                            }
                        }
                        n.facing = facing_toward(n.cur, at);
                        (roam.swinging, roam.pause) = (true, 4);
                        continue;
                    }
                    (roam.work, roam.swinging) = (None, false);
                }
                // 找下一個目標；偶爾（或附近沒得做時）走動一下。
                let targets = nearby(&self.objects, n.cur, |o| workable(kind, o));
                if !targets.is_empty() && rand(5) != 0 {
                    let to = targets[rand(targets.len().min(3) as u32) as usize];
                    if let Some(mut p) = col.find_path(n.cur, to, n.tz as i32, 2_000) {
                        p.pop(); // 停在目標旁邊
                        let end = p.last().copied().unwrap_or(n.cur);
                        if cheb(end, to) <= 2 && p.iter().all(|t| !closed.contains(t)) {
                            p.reverse();
                            n.path = p;
                            n.path_goal = Some(end);
                            roam.work = Some(to);
                            continue;
                        }
                    }
                }
            }
            // 服務生（Exult `Waiter_schedule`）：點餐、擺盤、備料、上菜、收盤子；附近沒有桌子就站著等。
            if kind == 23 {
                let before = *roam;
                let mut waiter = self.waiters.remove(&i).unwrap_or_default();
                let mut scene = waiter::Scene { objects: &mut self.objects, col, closed, diners: &diners, people: &people, dims: &self.table_dims, rand, reshaped: false };
                let tick = waiter::step(n, &mut waiter, &mut scene);
                self.reshaped |= scene.reshaped;
                self.waiters.insert(i, waiter);
                let (pause, swinging) = tick.map_or((8 + rand(8) as u8, false), |t| (t.pause, t.swinging));
                n.roam = Some(Roam { pause, swinging, ..before });
                continue;
            }
            // 傳教（Exult `Preach_schedule`）：走到講台旁面向講台，不時揮舞雙手；附近沒有講台就像閒逛。
            if kind == 28 {
                if let Some((stand, podium)) = podium_stand(&self.objects, &self.podium_shapes, n.cur) {
                    if n.cur != stand {
                        let path = col.find_path(n.cur, stand, n.tz as i32, 2_000).filter(|p| p.iter().all(|t| !closed.contains(t)) && walkable(col, n.tz, p));
                        match path {
                            Some(mut p) => {
                                n.path_goal = Some(stand);
                                p.reverse();
                                n.path = p;
                            }
                            None => roam.pause = 25 + rand(25) as u8,
                        }
                        continue;
                    }
                    n.facing = facing_toward(n.cur, podium);
                    // 一半機會只是站著；其餘有 2/3 揮舞雙手一陣子。
                    roam.swinging = rand(2) == 0 && rand(3) != 0;
                    roam.pause = if roam.swinging { 4 + rand(4) as u8 } else { 8 + rand(10) as u8 };
                    continue;
                }
            }
            if kind == 29 && !roam.patrol.lost {
                let mut progress = roam.patrol;
                let (pause, paced) = patrol::step(n, &mut progress, col, &self.path_marks, rand);
                if std::mem::take(&mut progress.usecode) {
                    self.barkers.push(i);
                }
                if let Some(roam) = &mut n.roam {
                    (roam.pause, roam.patrol) = (pause, progress);
                }
                if let Some(horizontal) = paced {
                    pace(n, col, closed, horizontal);
                }
                continue;
            }
            roam.pause = match kind {
                // 跳舞：到定點後多跳一會（動作由 `anim_for` 播）。
                4 => 6 + rand(6) as u8,
                25 => 1 + rand(3) as u8,
                // 傳道的站得久、侍者端完一桌停一下。
                28 => 10 + rand(10) as u8,
                23 => 4 + rand(8) as u8,
                27 => 1 + rand(4) as u8,
                _ => 2 + rand(8) as u8,
            };
            if kind == 25 {
                // Exult `Kid_games_schedule`：挑 16 格內的另一個孩子追過去。
                let others: Vec<(u16, u16)> = kids.iter().filter(|&&(j, p, z)| j != i && z / 5 == n.tz / 5 && (2..16).contains(&crate::map::dist(p, n.cur))).map(|&(_, p, _)| p).collect();
                let pick = (!others.is_empty()).then(|| rand(others.len() as u32) as usize).and_then(|k| others.get(k).copied());
                if let Some(mut p) = pick.and_then(|to| col.find_path(n.cur, to, n.tz as i32, 2_000)).filter(|p| p.iter().all(|t| !closed.contains(t))) {
                    p.pop(); // 停在對方旁邊
                    if let Some(&end) = p.last() {
                        p.reverse();
                        n.path = p;
                        n.path_goal = Some(end);
                        continue;
                    }
                }
            }
            if matches!(kind, 1 | 2) {
                pace(n, col, closed, kind == 1);
                continue;
            }
            let mut spread = |from: u16, d: i32| from as i32 - d + rand(2 * d as u32) as i32;
            let (x, y) = match kind {
                // 漫遊：從目前位置走一段（±32），離中心最多 128。
                12 => {
                    let (cx, cy) = (crate::map::unwrap_near(center.0.into(), n.cur.0.into()), crate::map::unwrap_near(center.1.into(), n.cur.1.into()));
                    let x = spread(n.cur.0, 32).clamp(cx - 128, cx + 128);
                    let y = spread(n.cur.1, 32).clamp(cy - 128, cy + 128);
                    (x, y)
                }
                _ => {
                    let d = match kind {
                        28 => 3,
                        27 => 5,
                        23 => 6,
                        4 => 4,
                        7 => 3,
                        25 => 10,
                        _ => 12,
                    };
                    (spread(center.0, d), spread(center.1, d))
                }
            };
            let to = (crate::map::wrap(x), crate::map::wrap(y));
            if col.lift_at(x, y, n.tz as i32, 3).is_none() {
                continue;
            }
            // 繞路繞出範圍外的就不去。
            // 孩子追到中心外面時，下次往回走不受範圍限制。
            let limit = match kind {
                12 => 144,
                4 => 7,
                27 | 28 => 7,
                23 => 10,
                25 => i32::MAX,
                7 => 7,
                _ => 16,
            };
            let inside = |&(px, py): &(u16, u16)| !closed.contains(&(px, py)) && crate::map::dist((px, py), center) <= limit;
            if let Some(mut p) = col.find_path(n.cur, to, n.tz as i32, 2_000).filter(|p| p.iter().all(inside) && walkable(col, n.tz, p)) {
                p.reverse();
                n.path = p;
                n.path_goal = Some(to);
            }
        }
        wants
    }

    /// 帶品質旗標 32 的路徑上，善良的巡邏者看到 20 格內的邪惡或混亂者就上前打
    /// （Exult `Schedule::seek_foes`）。對手倒下後放掉。
    fn seek_foes(&mut self, col: &crate::walk::Collision, closed: &std::collections::HashSet<(u16, u16)>) {
        const SIGHT: i32 = 20;
        // Exult 的 `Combat_schedule::is_enemy`：善良對邪惡／混亂、邪惡對善良／混亂、混亂對善良／邪惡，中立誰都不打。
        let enemies = |a: u8, b: u8| match a {
            1 => b == 2 || b == 3,
            2 => b == 1 || b == 3,
            3 => b == 1 || b == 2,
            _ => false,
        };
        let standing = |n: &Npc| !n.unused && n.shape != 0 && !n.scripted && !n.knocked_out();
        let mut found = Vec::new();
        for (i, n) in self.npcs.iter().enumerate() {
            if n.action != Some(29) || !n.roam.is_some_and(|r| r.patrol.seek) {
                continue;
            }
            let beaten = n.opponent.is_some_and(|t| !self.npcs.get(t).is_some_and(standing));
            if beaten {
                found.push((i, None));
            }
            if n.opponent.is_some() || !standing(n) {
                continue;
            }
            let at = |p: (u16, u16)| (i32::from(p.0), i32::from(p.1));
            let foe = self
                .npcs
                .iter()
                .enumerate()
                .filter(|(j, t)| *j != i && enemies(n.alignment, t.alignment) && standing(t) && t.flags & (1 | 1 << crate::combat::ASLEEP) == 0 && t.tz / 5 == n.tz / 5)
                .map(|(j, t)| (crate::map::dist(t.cur, n.cur), j, t.cur))
                .filter(|&(d, _, to)| d <= SIGHT && col.clear_line(at(n.cur), at(to), i32::from(n.tz), &|x, y| closed.contains(&(x as u16, y as u16))))
                .min_by_key(|&(d, j, _)| (d, j));
            if let Some((_, j, _)) = foe {
                found.push((i, Some(j)));
            }
        }
        for (i, foe) in found {
            if let Some(n) = self.npcs.get_mut(i) {
                n.opponent = foe;
                n.path.clear();
                n.path_goal = None;
            }
        }
    }

    /// 決鬥日程（Exult `Duel_schedule::find_opponents`）：24 格內另一位也在決鬥、還沒有對手的人，互相指定對方切磋；
    /// 對方不再決鬥了就放掉。
    fn seek_duelists(&mut self, rand: &mut dyn FnMut(u32) -> u32) {
        const SIGHT: i32 = 24;
        let ready = |n: &Npc| !n.unused && n.shape != 0 && !n.scripted && !n.knocked_out() && n.action == Some(27);
        let linked: Vec<usize> = self.duel_swings.keys().copied().collect();
        for i in linked {
            let partner = self.npcs.get(i).and_then(|n| n.opponent);
            let alive = self.npcs.get(i).is_some_and(ready) && partner.is_some_and(|j| self.npcs.get(j).is_some_and(ready));
            if !alive {
                self.duel_swings.remove(&i);
                if let Some(n) = self.npcs.get_mut(i).filter(|n| n.action == Some(27)) {
                    n.opponent = None;
                }
            }
        }
        for i in 0..self.npcs.len() {
            let free = |n: &Npc| ready(n) && n.opponent.is_none() && n.roam.is_none_or(|r| r.pause == 0);
            let Some(me) = self.npcs.get(i).filter(|n| free(n) && !self.practice.contains_key(&i)) else { continue };
            let mine = (me.cur, me.tz);
            // 先擲骰：三分之一找箭靶、三分之一找劍術假人（有的話），其餘找人切磋。
            let roll = rand(3);
            let target = match roll {
                0 => Some(practice::ARCHERY_TARGET),
                1 => Some(practice::DUMMY),
                _ => None,
            };
            if let Some((shape, at)) = target.and_then(|s| self.practice_target(mine.0, mine.1, s).map(|t| (s, t))) {
                self.practice.insert(i, practice::Practice { target: at, shape, wait: 0, swings: 0 });
                if let Some(n) = self.npcs.get_mut(i) {
                    n.path.clear();
                    n.path_goal = None;
                }
                continue;
            }
            let foe = self
                .npcs
                .iter()
                .enumerate()
                .filter(|&(j, t)| j != i && free(t) && !self.practice.contains_key(&j) && t.tz / 5 == mine.1 / 5 && crate::map::dist(t.cur, mine.0) <= SIGHT)
                .min_by_key(|&(j, t)| (crate::map::dist(t.cur, mine.0), j))
                .map(|(j, _)| j);
            if let Some(j) = foe {
                for (a, b) in [(i, j), (j, i)] {
                    if let Some(n) = self.npcs.get_mut(a) {
                        n.opponent = Some(b);
                        n.path.clear();
                        n.path_goal = None;
                    }
                    self.duel_swings.insert(a, 0);
                }
            }
        }
    }

    /// 收工的決鬥者走去日程位置附近 12 格內隨機一處（Exult：`start` 加上 ±12 格，找得到空位才走），歇完再回來找對手。
    fn walk_off(&mut self, col: &crate::walk::Collision, closed: &std::collections::HashSet<(u16, u16)>, rand: &mut dyn FnMut(u32) -> u32) {
        let mut who: Vec<usize> = self.breakoff.drain().collect();
        who.sort_unstable();
        for i in who {
            let Some(n) = self.npcs.get_mut(i).filter(|n| n.action == Some(27) && !n.unused && !n.scripted) else { continue };
            let home = n.roam.map_or(n.cur, |r| r.center);
            let spot = (crate::map::wrap(i32::from(home.0) + rand(25) as i32 - 12), crate::map::wrap(i32::from(home.1) + rand(25) as i32 - 12));
            forge::approach(n, col, closed, spot, (0, 0));
        }
    }

    /// 服務生手上帶著的瓶、杯、鍋全部放在他腳邊（存檔前呼叫，否則讀檔後東西就消失了）。
    pub fn put_down_carried(&mut self) {
        let mut who: Vec<usize> = self.waiters.keys().copied().collect();
        who.sort_unstable();
        for i in who {
            let Some(n) = self.npcs.get(i) else { continue };
            let at = (n.cur.0, n.cur.1, n.tz);
            if let Some(w) = self.waiters.get_mut(&i) {
                waiter::put_down(&mut self.objects, w, at);
            }
        }
    }

    /// 讓這個人歇 `pause` 個 tick（走動類日程的暫停）。
    pub fn rest(&mut self, who: usize, pause: u8) {
        if let Some(roam) = self.npcs.get_mut(who).and_then(|n| n.roam.as_mut()) {
            roam.pause = pause;
        }
    }

    /// 決鬥的人出了一招；滿 8 招就分開，各自歇 `pause` 個 tick 再找對手（Exult 走開再回來）。
    pub fn duel_swung(&mut self, who: usize, pause: u8) {
        let swings = self.duel_swings.entry(who).or_insert(0);
        *swings += 1;
        if !(*swings).is_multiple_of(8) {
            return;
        }
        let partner = self.npcs.get(who).and_then(|n| n.opponent);
        for i in std::iter::once(who).chain(partner) {
            self.duel_swings.remove(&i);
            let Some(n) = self.npcs.get_mut(i) else { continue };
            n.opponent = None;
            n.roam
                .get_or_insert(Roam {
                    center: n.cur,
                    home: n.path_goal.or(Some(n.cur)),
                    pause: 0,
                    patrol: Patrol::default(),
                    talked: false,
                    work: None,
                    swinging: false,
                    grown: 0,
                    forge: Forge::default(),
                    bowing: false,
                    steal_wait: 0,
                })
                .pause = pause;
            self.breakoff.insert(i);
        }
    }

    /// 已經和這位 NPC 講過話了（不論誰先開口）：「走過來講話」到行程再被設定之前不重複。
    pub fn mark_talked(&mut self, idx: usize) {
        if let Some(n) = self.npcs.get_mut(idx).filter(|n| n.action == Some(3)) {
            let roam = n.roam.get_or_insert(Roam {
                center: n.cur,
                home: n.path_goal.or(Some(n.cur)),
                pause: 0,
                patrol: Patrol::default(),
                talked: false,
                work: None,
                swinging: false,
                grown: 0,
                forge: Forge::default(),
                bowing: false,
                steal_wait: 0,
            });
            roam.talked = true;
        }
    }

    fn pose_npc(n: &mut Npc, tick: u32, has_frame: &dyn Fn(u16, u8) -> bool) {
        const DIRS: [u8; 4] = [0, 48, 16, 32];
        let Some(kind) = n.action else { return };
        // 耕作、採礦、吃草的只在停下來做事時播動作。
        let idle = matches!(kind, 6 | 8 | 13 | 17 | 18 | 21 | 23 | 28) && n.roam.is_some_and(|r| !r.swinging);
        let f = if matches!(kind, 13 | 18 | 21) && n.roam.is_some_and(|r| r.bowing) {
            n.facing + 11
        } else if kind == 5 && n.stood_up {
            n.facing
        } else if kind == 30 && n.draw.is_none() {
            // 辦公的人站起來走動、在桌邊伸手（沒坐著就不擺坐姿）。
            n.facing + if n.roam.is_some_and(|r| r.swinging) { 5 } else { 0 }
        } else if idle {
            n.facing
        } else if let Some((seq, spin)) = anim_for(kind, n.num as u8) {
            let t = tick as usize + n.num;
            let face = if spin { DIRS[(t / seq.len()) % 4] } else { n.facing };
            face + seq[t % seq.len()]
        } else if let Some(pose) = pose_for(kind) {
            n.facing + pose
        } else {
            return;
        };
        if has_frame(n.shape, f) {
            n.frame = f;
        } else if has_frame(n.shape, n.facing) {
            n.frame = n.facing;
        }
    }

    /// 不移動，只依日程活動替已就位的 NPC 擺姿勢（手動切換時段後用）。
    pub fn apply_poses(&mut self, has_frame: &dyn Fn(u16, u8) -> bool) {
        let tick = self.anim_tick;
        for n in &mut self.npcs {
            if n.unused || n.shape == 0 {
                continue;
            }
            Self::pose_npc(n, tick, has_frame);
        }
        self.sync_npc_objects();
    }

    /// 同步版：請求、計算、套用、前進一步。回傳 `(尚未到達的人數, 傳送的人數)`。
    pub fn step_npcs(&mut self, slot: u8, steps: usize, col: &crate::walk::Collision) -> (usize, usize) {
        const BUDGET: usize = 400_000;
        let mut teleported = 0;
        for req in self.request_paths(slot) {
            let p = col.find_path(req.from, req.goal, req.z, BUDGET);
            teleported += p.is_none() as usize;
            self.apply_path(&req, p);
        }
        (self.advance_npcs(steps, col, &|_, _| false), teleported)
    }

    /// 讓已就位的睡覺 NPC 躺到最近的空床上（Exult `Sleep_schedule`：24 格內、東西向 696／363 朝西，其餘朝北）。
    /// 找不到床就維持原位。可重複呼叫；已對齊的不會重做。回傳本次新對齊的人數。
    pub fn assign_beds(&mut self, infos: &ShapeInfos, has_frame: &dyn Fn(u16, u8) -> bool) -> usize {
        let mut taken: std::collections::HashSet<(u16, u16)> = self.npcs.iter().filter_map(|n| n.draw.map(|d| (d.0, d.1))).collect();
        let mut done = 0;
        let mut unmake = Vec::new();
        let mut npcs = std::mem::take(&mut self.npcs);
        for n in &mut npcs {
            if n.unused || n.shape == 0 || n.action != Some(14) || n.draw.is_some() || n.path_goal.is_some_and(|g| g != n.cur) {
                continue;
            }
            let (cx0, cy0) = (n.cur.0 as i32 / 16, n.cur.1 as i32 / 16);
            let mut best: Option<(i32, FixedObject)> = None;
            {
                for ci in crate::map::chunks_near(cx0 * 16 + 8, cy0 * 16 + 8, 32) {
                    for o in &self.objects[ci] {
                        if o.kind == ObjKind::Npc || !self.bed_shapes.contains(&o.shape) || taken.contains(&(o.tx, o.ty)) {
                            continue;
                        }
                        if (o.tz as i32 / 5) != (n.tz as i32 / 5) {
                            continue; // 只找同一樓層的床
                        }
                        let d = crate::map::dist((o.tx, o.ty), n.cur);
                        if d <= 24 && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                            best = Some((d, *o));
                        }
                    }
                }
            }
            if let Some((_, bed)) = best {
                let (_, _, zs) = infos.dims(bed.shape, bed.frame);
                // Exult：真正躺上去的是床上的床單（同 shape、1 格內、影格在床單範圍、同一層）。
                let (lo, hi) = self.bed_spread;
                let sheet = crate::map::chunks_near(bed.tx as i32, bed.ty as i32, 1).flat_map(|ci| self.objects[ci].iter()).find(|o| {
                    o.kind != ObjKind::Npc
                        && o.shape == bed.shape
                        && (lo..=hi).contains(&o.frame)
                        && o.tz as i32 / 5 == bed.tz as i32 / 5
                        && crate::map::delta(o.tx.into(), bed.tx.into()).abs() <= 1
                        && crate::map::delta(o.ty.into(), bed.ty.into()).abs() <= 1
                });
                let top = sheet.copied().unwrap_or(bed);
                // 小個子（孩童）往床頭偏一點，不被被單蓋住（Exult `calculate_bed_offset`）。
                let delta = if n.monster { 0 } else { (infos.dims(n.shape, n.frame).2 - 4).min(0) };
                let pos = (crate::map::wrap(i32::from(top.tx) + delta), crate::map::wrap(i32::from(top.ty) + delta), bed.tz + zs.max(1) as u8);
                let want = if bed.shape == 696 || bed.shape == 363 { 32 } else { 0 };
                // 該方向沒有睡姿影格時試其他方向；都沒有就不對齊（維持原樣）。
                let Some(face) = [want, 0, 16, 32, 48].into_iter().find(|f| has_frame(n.shape, f + 13)) else {
                    continue;
                };
                taken.insert((bed.tx, bed.ty));
                taken.insert((top.tx, top.ty));
                // 躺上去就把鋪好（奇數）的床睡亂：影格加一。
                if sheet.is_some() && top.frame < hi && top.frame % 2 == 1 {
                    unmake.push(top);
                }
                n.bed = Some((top.tx, top.ty, top.tz, top.shape));
                n.facing = face;
                n.frame = face + 13;
                n.draw = Some(pos);
                done += 1;
            }
        }
        self.npcs = npcs;
        for o in unmake {
            self.set_bed_frame((o.tx, o.ty, o.tz, o.shape), o.frame + 1);
        }
        self.sync_npc_objects();
        done
    }

    /// 改床單的影格。
    fn set_bed_frame(&mut self, (x, y, z, shape): (u16, u16, u8, u16), frame: u8) {
        let ci = (y as usize / 16) * 192 + x as usize / 16;
        let (lo, hi) = self.bed_spread;
        if let Some(o) = self.objects.get_mut(ci).and_then(|v| v.iter_mut().find(|o| o.kind != ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == (x, y, z, shape) && (lo..=hi).contains(&o.frame))) {
            o.frame = frame;
        }
    }

    /// 起床後把床鋪好（Exult `Sleep_schedule::ending`）：床上還有別人就不鋪。
    fn make_bed(&mut self, idx: usize, bed: (u16, u16, u8, u16)) {
        if !self.npcs.iter().enumerate().any(|(i, n)| i != idx && n.bed == Some(bed) && n.draw.is_some()) {
            self.tidy_bed(bed);
        }
    }

    /// 睡亂的（偶數）床單影格減一。
    pub fn tidy_bed(&mut self, bed: (u16, u16, u8, u16)) {
        let (lo, hi) = self.bed_spread;
        let ci = (bed.1 as usize / 16) * 192 + bed.0 as usize / 16;
        let frame = self.objects.get(ci).and_then(|v| v.iter().find(|o| o.kind != ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == bed && (lo..=hi).contains(&o.frame))).map(|o| o.frame);
        if let Some(f) = frame.filter(|&f| f % 2 == 0) {
            self.set_bed_frame(bed, f - 1);
        }
    }

    /// 躺上去：鋪好的（奇數）床單影格加一，睡亂它。回傳有沒有動到。
    pub fn rumple_bed(&mut self, bed: (u16, u16, u8, u16)) -> bool {
        let (lo, hi) = self.bed_spread;
        let ci = (bed.1 as usize / 16) * 192 + bed.0 as usize / 16;
        let frame = self.objects.get(ci).and_then(|v| v.iter().find(|o| o.kind != ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == bed && (lo..=hi).contains(&o.frame))).map(|o| o.frame);
        let Some(f) = frame.filter(|&f| f < hi && f % 2 == 1) else { return false };
        self.set_bed_frame(bed, f + 1);
        true
    }

    /// 床與椅子一起處理。回傳本次新對齊的人數。
    pub fn assign_furniture(&mut self, infos: &ShapeInfos, has_frame: &dyn Fn(u16, u8) -> bool) -> usize {
        self.assign_beds(infos, has_frame) + self.assign_seats(has_frame)
    }

    /// 讓坐著（坐、吃飯、辦公、縫紉…）的 NPC 坐到最近的空椅子上。
    /// 椅子 shape 873、292；影格 % 4 = 朝向（0 北、1 東、2 南、3 西），NPC 坐在椅子往該方向偏一格的位置、
    /// 面朝同一方向（Exult `Sit_actor_action`）。12 格內同一樓層找不到就維持原位。
    pub fn assign_seats(&mut self, has_frame: &dyn Fn(u16, u8) -> bool) -> usize {
        const CHAIRS: [u16; 2] = [873, 292];
        const FACING: [u8; 4] = [0, 48, 16, 32];
        let mut taken: std::collections::HashSet<(u16, u16)> = self.npcs.iter().filter_map(|n| n.draw.map(|d| (d.0, d.1))).collect();
        let mut done = 0;
        let mut npcs = std::mem::take(&mut self.npcs);
        for n in &mut npcs {
            let sits = n.action.and_then(pose_for) == Some(10);
            if n.unused || n.shape == 0 || !sits || n.stood_up || n.draw.is_some() || n.path_goal.is_some_and(|g| g != n.cur) {
                continue;
            }
            let (cx0, cy0) = (n.cur.0 as i32 / 16, n.cur.1 as i32 / 16);
            let mut best: Option<(i32, (u16, u16, u8), u8)> = None;
            {
                for ci in crate::map::chunks_near(cx0 * 16 + 8, cy0 * 16 + 8, 16) {
                    for o in &self.objects[ci] {
                        if o.kind == ObjKind::Npc || !CHAIRS.contains(&o.shape) || (o.tz as i32 / 5) != (n.tz as i32 / 5) {
                            continue;
                        }
                        let dir = (o.frame % 4) as usize;
                        let seat = (o.tx, o.ty);
                        let d = crate::map::dist(seat, n.cur);
                        if d <= 12 && !taken.contains(&seat) && best.as_ref().is_none_or(|(bd, _, _)| d < *bd) {
                            best = Some((d, (seat.0, seat.1, o.tz + 1), FACING[dir]));
                        }
                    }
                }
            }
            if let Some((_, pos, face)) = best {
                if !has_frame(n.shape, face + 10) {
                    continue;
                }
                taken.insert((pos.0, pos.1));
                n.facing = face;
                n.frame = face + 10;
                n.draw = Some(pos);
                done += 1;
            }
        }
        self.npcs = npcs;
        self.sync_npc_objects();
        done
    }

    /// 讓每個人手上拿著他穿在左手或雙手欄位的東西（`READY.DAT` 的欄位）；聖者用 `avatar_hand`（他的穿戴不在這裡）。
    pub fn hold_weapons(&mut self, ready: &std::collections::HashMap<u16, u8>, avatar_hand: Option<u16>) {
        use crate::monsters::{slot, worn_slots};
        for (i, n) in self.npcs.iter_mut().enumerate().filter(|(_, n)| !n.unused) {
            // 工作時手上拿工具（Exult `Tool_schedule::get_tool`、`Forge_schedule`）：農夫的耙（618）、礦工的鎬（624）、打鐵敲打時的鎚（623）。
            let practising = self.practice.get(&i).map(|p| if p.shape == practice::ARCHERY_TARGET { practice::BOW } else { practice::SWORD });
            let tool = match n.action {
                _ if practising.is_some() => practising,
                Some(6) => Some(618),
                Some(8) => Some(624),
                Some(13) if n.roam.is_some_and(|r| r.swinging) => Some(623),
                _ => None,
            };
            n.in_hand = if n.cast == 2 {
                Some(n.cast_shape)
            } else if n.num == 0 {
                avatar_hand
            } else if tool.is_some() {
                tool
            } else {
                worn_slots(&n.items, ready).into_iter().find(|w| w.0 == slot::LHAND || w.0 == slot::BOTH).and_then(|w| n.items.get(w.1)).map(|i| i.shape)
            };
        }
    }

    /// 依各 NPC 的 `cur` 重建地圖上的 NPC 物件。
    /// 在 `at` 放一個暫時物件（走遠後會被清掉）。
    pub fn add_temporary(&mut self, shape: u16, frame: u8, at: (u16, u16, u8)) {
        waiter::add(&mut self.objects, shape, frame, at);
        self.reshaped = true;
    }

    /// 拿掉 `add_temporary` 放的物件。
    pub fn remove_temporary(&mut self, shape: u16, at: (u16, u16)) -> bool {
        let gone = waiter::remove(&mut self.objects, shape, at);
        self.reshaped |= gone;
        gone
    }

    pub fn sync_npc_objects(&mut self) -> usize {
        for list in &mut self.objects {
            list.retain(|o| o.kind != ObjKind::Npc);
        }
        let mut placed = 0;
        let mut held = std::collections::HashMap::new();
        for n in &self.npcs {
            // 隱形（旗標 0）的 NPC 不畫；主角本人除外。
            if n.unused || n.shape == 0 || (n.num != 0 && !n.follow && n.flags & 1 != 0) || (n.num == 0 && self.hide_avatar) {
                continue;
            }
            let (tx, ty, tz) = n.display_pos();
            let (cx, cy) = (tx as usize / 16, ty as usize / 16);
            if cx < CHUNKS_PER_SIDE && cy < CHUNKS_PER_SIDE {
                // 隱形的隊員照畫，但畫成半透明（`quality` 1）。
                let quality = u8::from(n.flags & 1 != 0);
                self.objects[cy * CHUNKS_PER_SIDE + cx].push(FixedObject { kind: ObjKind::Npc, tx, ty, tz, shape: n.shape, frame: n.frame, quality, temporary: false });
                if let Some(w) = n.in_hand {
                    held.insert((tx, ty, tz), w);
                }
                placed += 1;
            }
        }
        self.held_draw = held;
        placed
    }
}

/// 開關門的結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoorResult {
    Opened,
    Closed,
    Locked,
    MagicLocked,
}

impl WorldMap {
    /// 門佔的 tile（往 -x、-y 延伸，與繪製一致）。
    pub fn door_footprint(infos: &crate::map::ShapeInfos, o: &crate::map::FixedObject) -> Vec<(u16, u16)> {
        let (xs, ys, _) = infos.dims(o.shape, o.frame);
        let mut v = Vec::new();
        for dy in 0..ys.max(1) {
            for dx in 0..xs.max(1) {
                v.push((crate::map::wrap(o.tx as i32 - dx), crate::map::wrap(o.ty as i32 - dy)));
            }
        }
        v
    }

    /// 門的狀態由 `frame % 4` 決定：0 沒鎖（關著）、1 開著、2 上鎖、3 魔法鎖。除了開著的，其餘都擋路。
    pub fn door_is_closed(o: &crate::map::FixedObject) -> bool {
        o.frame % 4 != 1
    }

    /// 目前所有門佔的 tile（主角不能穿過；開門是 usecode 把門轉開、移出門口。NPC 會自己開門，所以尋路不看這個）。
    pub fn closed_door_tiles(&self, infos: &crate::map::ShapeInfos) -> std::collections::HashSet<(u16, u16)> {
        let mut set = std::collections::HashSet::new();
        for list in &self.objects {
            for o in list {
                if o.kind != crate::map::ObjKind::Npc && infos.get(o.shape).door {
                    set.extend(Self::door_footprint(infos, o));
                }
            }
        }
        set
    }

    /// 擋住聖者的門格子：只算附近、同一層樓的門（樓上的門不擋樓下的路）。
    pub fn door_tiles_near(&self, infos: &crate::map::ShapeInfos, (x, y, z): (u16, u16, u8), r: i32) -> std::collections::HashSet<(u16, u16)> {
        let mut set = std::collections::HashSet::new();
        for (ci, i) in self.doors_near(infos, x, y, r) {
            let o = &self.objects[ci][i];
            if o.tz.abs_diff(z) < 5 {
                set.extend(Self::door_footprint(infos, o));
            }
        }
        set
    }

    /// 聖者規劃路徑時要繞開的門格子（Exult `check_blocking`）：上鎖的門、開著的門板整個避開，
    /// 沒鎖的關著的門只能走中間、不走兩端。
    pub fn door_path_blocks(&self, infos: &crate::map::ShapeInfos, (x, y, z): (u16, u16, u8), r: i32) -> std::collections::HashSet<(u16, u16)> {
        let mut set = std::collections::HashSet::new();
        for (ci, i) in self.doors_near(infos, x, y, r) {
            let o = &self.objects[ci][i];
            // 只看同一層樓的門。
            if o.tz.abs_diff(z) >= 5 {
                continue;
            }
            let tiles = Self::door_footprint(infos, o);
            match (tiles.first(), tiles.last()) {
                (Some(&a), Some(&b)) if o.frame.is_multiple_of(4) && tiles.len() > 2 => set.extend([a, b]),
                _ if !o.frame.is_multiple_of(4) => set.extend(tiles),
                _ => {}
            }
        }
        set
    }

    /// 以 (chunk 索引, 物件索引) 找出附近（Chebyshev 距離 <= `r`）的門。
    pub fn doors_near(&self, infos: &crate::map::ShapeInfos, x: u16, y: u16, r: i32) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        {
            for ci in crate::map::chunks_near(x.into(), y.into(), r + 8) {
                for (i, o) in self.objects[ci].iter().enumerate() {
                    if o.kind != crate::map::ObjKind::Npc && infos.get(o.shape).door {
                        out.push((ci, i));
                    }
                }
            }
        }
        out
    }

    /// 開或關一扇門；上鎖的門不動。
    pub fn toggle_door(&mut self, ci: usize, i: usize) -> DoorResult {
        let o = &mut self.objects[ci][i];
        match o.frame % 4 {
            0 => {
                o.frame += 1;
                DoorResult::Opened
            }
            1 => {
                o.frame -= 1;
                DoorResult::Closed
            }
            2 => DoorResult::Locked,
            _ => DoorResult::MagicLocked,
        }
    }
}

/// 啟動蛋的結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EggEvent {
    /// 傳送主角到 `(x, y, z)`。
    Teleport(u16, u16, u8),
    /// 執行 usecode 函式 `fun`；`egg` 是蛋的位置與外形（當作 usecode 裡的 item）。
    Usecode { fun: u16, x: u16, y: u16, z: u8, shape: u16, frame: u8 },
    /// 怪物蛋孵化：原始的 data1/2/3 與位置（黑門／蛇島的解讀不同，由遊戲端處理）。
    Monster { data: (u16, u16, u16), x: u16, y: u16, z: u8 },
    /// 點唱機蛋：播放曲號 `track`。
    Music(u8),
    /// 音效蛋：播一次第幾號音效（只有蛇島地圖有）。
    Sfx(u8),
    /// 天氣蛋：種類（1 雪 2 雨 …）與持續分鐘數。
    Weather(u8, u8),
    /// 飛彈蛋（陷阱）開始運作；值是它在 `eggs` 的索引。
    Missile(usize),
    /// 語音蛋：念第 `track` 段語音；`at` 是蛋的位置。
    Voice { track: u8, x: u16, y: u16, z: u8 },
}

/// 怪物蛋指定的行程裡會讓怪物自己走動的（來回踱步、跳舞、耕作、顧店、採礦、跟隨、閒逛、漫遊、
/// 吃草、怕生、玩耍、巡邏）。
pub fn moves_about(schedule: u8) -> bool {
    matches!(schedule, 1 | 2 | 4 | 6 | 7 | 8 | 9 | 11 | 12 | 17 | 18 | 20 | 21 | 22 | 23 | 25 | 27 | 28 | 29 | 31)
}

impl WorldMap {
    /// 在 `(x, y, z)` 放一隻怪物（新增一個 NPC）；回傳它的編號。
    pub fn spawn_monster(&mut self, name: String, shape: u16, frame: u8, (x, y, z): (u16, u16, u8), alignment: u8, info: &crate::monsters::MonsterInfo) -> usize {
        let num = self.npcs.len();
        self.npcs.push(Npc {
            female: false,
            num,
            name,
            shape,
            frame,
            tx: x,
            ty: y,
            tz: z,
            home_z: z,
            usecode: 0,
            unused: false,
            schedule: Vec::new(),
            flags: 0,
            props: info.props(),
            schedule_type: 0,
            alignment,
            ident: 0,
            cur: (x, y),
            path: Vec::new(),
            path_goal: None,
            facing: 16,
            phase: 0,
            wait: 0,
            follow: false,
            scripted: false,
            held: false,
            led: false,
            roam: None,
            monster: true,
            opponent: None,
            swing: 0,
            strike: Vec::new(),
            attack_mode: 0,
            picked: None,
            invulnerable: false,
            beaten: false,
            items: Vec::new(),
            action: None,
            draw: None,
            in_hand: None,
            cast: 0,
            cast_age: 0,
            cast_shape: CASTING_SHAPE,
            protected: false,
            stood_up: false,
            bed: None,
        });
        num
    }

    /// 聖者從 `old` 走到 `new` 換了 chunk 後，移除離開周圍 5×5 chunk 的怪物（Exult 的怪物是暫時物件）。
    /// 編號 `base` 以後是怪物；只標成 `unused`，清單不縮短，別處記的編號才不會錯位。回傳移除的編號。
    pub fn cull_monsters(&mut self, base: usize, old: (u16, u16), new: (u16, u16)) -> Vec<usize> {
        let chunk = |v: u16| v as usize / 16 % CHUNKS_PER_SIDE;
        if (chunk(old.0), chunk(old.1)) == (chunk(new.0), chunk(new.1)) {
            return Vec::new();
        }
        // 世界是環狀的。
        let far = |a: u16, b: u16| {
            let d = chunk(a).abs_diff(chunk(b));
            d.min(CHUNKS_PER_SIDE - d) > 2
        };
        let mut gone = Vec::new();
        for (i, n) in self.npcs.iter_mut().enumerate().skip(base) {
            if n.monster && !n.unused && !n.follow && (far(n.cur.0, new.0) || far(n.cur.1, new.1)) {
                n.unused = true;
                gone.push(i);
            }
        }
        gone
    }

    /// 主角從 `from` 走到 `to`（含高度）之後檢查附近的蛋；回傳要處理的事件。
    /// `roll` 提供 1..=100 的亂數（機率判斷）。
    pub fn check_eggs(&mut self, to: (i32, i32, i32), from: (i32, i32), hour: i64, roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        self.check_eggs_except(&[], to, from, hour, roll)
    }

    /// 被傳送到 `to`：不論多遠都啟動那裡的蛋，但不再傳送一次、也不放音樂（Exult `try_all_eggs`）。
    pub fn check_eggs_arriving(&mut self, to: (i32, i32, i32), from: (i32, i32), hour: i64, roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        self.check_eggs_except(&[crate::egg::TYPE_JUKEBOX, crate::egg::TYPE_TELEPORT], to, from, hour, roll)
    }

    fn check_eggs_except(&mut self, skip: &[u8], to: (i32, i32, i32), from: (i32, i32), hour: i64, mut roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        let mut events = Vec::new();
        for i in 0..self.eggs.len() {
            let g = &self.eggs[i];
            // 離開範圍的蛋，若會自動重設就重新武裝。
            let inside = g.contains(to.0, to.1);
            if g.hatched && g.auto_reset && !inside {
                self.eggs[i].hatched = false;
                continue;
            }
            if !inside && g.criteria != 3 {
                continue;
            }
            if skip.contains(&g.kind) || !g.is_active(to, from, hour) {
                continue;
            }
            if g.prob < 100 && roll() > g.prob {
                continue;
            }
            self.hatch(i, &mut events, &mut roll);
        }
        events
    }

    /// 一件東西放到 `at` 或從那裡拿起（Exult `something_on`）：踩不到、只認物品的機關。
    pub fn check_eggs_under(&mut self, (x, y, z): (i32, i32, i32), hour: i64, mut roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        let mut events = Vec::new();
        for i in 0..self.eggs.len() {
            let Some(g) = self.eggs.get(i) else { continue };
            let under = g.criteria == CRITERIA_SOMETHING_ON && (z - g.tz as i32) / 4 == 0 && g.contains(x, y);
            let spent = g.removed || g.hatched && !g.auto_reset;
            let asleep = g.nocturnal && (5..21).contains(&hour);
            if under && !spent && !asleep && (g.prob >= 100 || roll() <= g.prob) {
                self.hatch(i, &mut events, &mut roll);
            }
        }
        // 傳送只帶得走隊伍，東西觸發的傳送蛋沒有作用。
        events.retain(|e| !matches!(e, EggEvent::Teleport(..)));
        events
    }

    /// 劇情把蛋拿掉（Exult `remove_this`）。
    pub fn remove_egg(&mut self, i: usize) {
        if let Some(g) = self.eggs.get_mut(i) {
            (g.removed, g.changed) = (true, true);
        }
    }

    /// `at` 上外形、影格相符、還在的蛋。
    pub fn egg_at(&self, at: (u16, u16, u8), shape: u16, frame: u8) -> Option<usize> {
        self.eggs.iter().position(|g| !g.gone() && (g.tx, g.ty, g.tz, g.shape, g.frame) == (at.0, at.1, at.2, shape, frame))
    }

    /// script 的 `set_egg` 指令。
    pub fn set_egg(&mut self, at: (u16, u16, u8), shape: u16, frame: u8, criteria: u8, distance: u8, infos: &crate::map::ShapeInfos) {
        if let Some(g) = self.eggs.iter_mut().find(|g| !g.gone() && (g.tx, g.ty, g.tz, g.shape, g.frame) == (at.0, at.1, at.2, shape, frame)) {
            g.set(criteria, distance, infos);
        }
    }

    /// script 的 `egg` 指令：啟動 `at` 上的怪物、飛彈或按鈕蛋（Exult `activate_egg`）。
    /// 不管啟動條件、機率；孵化過的也再孵，只孵一次的除外。
    pub fn activate_egg(&mut self, at: (u16, u16, u8), shape: u16, frame: u8, mut roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        let mut events = Vec::new();
        let found = self.eggs.iter().position(|g| !g.gone() && (g.tx, g.ty, g.tz, g.shape, g.frame) == (at.0, at.1, at.2, shape, frame) && matches!(g.kind, 1 | 6 | 10));
        if let Some(i) = found {
            self.hatch(i, &mut events, &mut roll);
        }
        events
    }

    /// 蛋 `i` 孵化（Exult `Egg_object::hatch_now`）。按鈕蛋會再孵化附近等外部啟動的蛋。
    fn hatch(&mut self, i: usize, events: &mut Vec<EggEvent>, roll: &mut impl FnMut() -> u8) {
        let Some(g) = self.eggs.get_mut(i) else { return };
        g.hatched = true;
        let Some(g) = self.eggs.get(i) else { return };
        if let Some((x, y, z)) = g.teleport_dest(&self.eggs) {
            events.push(EggEvent::Teleport(x, y, z));
            return;
        }
        match g.kind {
            1 => events.push(EggEvent::Monster { data: (g.data1, g.data2, g.data3), x: g.tx, y: g.ty, z: g.tz }),
            2 => events.push(EggEvent::Music((g.data1 & 0xff) as u8)),
            3 => events.push(EggEvent::Sfx((g.data1 & 0xff) as u8)),
            6 => events.push(EggEvent::Missile(i)),
            4 => events.push(EggEvent::Voice { track: (g.data1 & 0xff) as u8, x: g.tx, y: g.ty, z: g.tz }),
            5 if g.data2 != 0 => events.push(EggEvent::Usecode { fun: g.data2, x: g.tx, y: g.ty, z: g.tz, shape: g.shape, frame: g.frame }),
            8 => events.push(EggEvent::Weather((g.data1 & 0xff) as u8, (g.data1 >> 8) as u8)),
            10 => {
                let (x, y, dist) = (g.tx, g.ty, g.data1 & 0xff);
                let wired: Vec<usize> = (0..self.eggs.len())
                    .filter(|&j| {
                        let e = &self.eggs[j];
                        j != i
                            && matches!(e.shape, 200 | 275)
                            && e.criteria == CRITERIA_EXTERNAL
                            && crate::map::delta(x.into(), e.tx.into()).unsigned_abs() <= u32::from(dist)
                            && crate::map::delta(y.into(), e.ty.into()).unsigned_abs() <= u32::from(dist)
                    })
                    .collect();
                for j in wired {
                    // 連鎖中可能已被別的按鈕蛋孵化過。
                    let Some(e) = self.eggs.get(j).filter(|e| !e.hatched && !e.removed) else { continue };
                    if e.prob >= 100 || roll() <= e.prob {
                        self.hatch(j, events, roll);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod egg_tests {
    use super::EggEvent;
    use crate::egg::Egg;
    use crate::map::WorldMap;

    fn egg(tx: u16, kind: u8, criteria: u8, data1: u16, data2: u16) -> Egg {
        let area = if criteria == 7 { (0, 0, -1, -1) } else { (tx as i32, 100, tx as i32, 100) };
        Egg {
            tx,
            ty: 100,
            tz: 0,
            shape: 275,
            frame: 0,
            kind,
            criteria,
            distance: 0,
            prob: 100,
            nocturnal: false,
            once: true,
            hatched: false,
            auto_reset: false,
            data1,
            data2,
            data3: 0,
            removed: false,
            changed: false,
            area,
        }
    }

    #[test]
    fn a_removed_egg_never_fires_again() {
        let mut map = WorldMap::default();
        map.eggs.push(egg(100, 2, 1, 0, 0));
        map.eggs[0].auto_reset = true;
        map.remove_egg(0);
        assert!(map.check_eggs((3000, 100, 0), (100, 100), 12, || 1).is_empty());
        assert!(map.check_eggs((100, 100, 0), (3000, 100), 12, || 1).is_empty());
        assert_eq!(map.egg_at((100, 100, 0), map.eggs[0].shape, map.eggs[0].frame), None);
        // 按鈕蛋也叫不醒拿掉的蛋。
        let mut map = WorldMap { eggs: vec![egg(100, 10, 2, 3, 0), egg(102, 5, 7, 0, 0x500)], ..Default::default() };
        map.remove_egg(1);
        assert!(map.check_eggs((100, 100, 0), (99, 100), 12, || 1).is_empty());
    }

    #[test]
    fn script_activation_hatches_only_some_kinds() {
        let again = Egg { once: false, ..egg(102, 1, 7, 0, 5) };
        let mut map = WorldMap { eggs: vec![egg(100, 3, 7, 0x0028, 0), egg(101, 1, 7, 0, 5), again], ..Default::default() };
        let mut fire = |x| map.activate_egg((x, 100, 0), 275, 0, || 0).len();
        assert_eq!(fire(100), 0);
        assert_eq!((fire(101), fire(101)), (1, 0));
        assert_eq!((fire(102), fire(102)), (1, 1));
    }

    #[test]
    fn arriving_skips_teleport_and_jukebox_eggs() {
        // 蛋型 2 是音樂、7 是傳送、3 是音效；條件 0：靠近就觸發。
        let fresh = || WorldMap { eggs: [2, 7, 3].map(|kind| egg(100, kind, 0, 0, 0)).to_vec(), ..Default::default() };
        let hatched = |map: &WorldMap| map.eggs.iter().map(|g| g.hatched).collect::<Vec<_>>();
        let (mut walked, mut arrived) = (fresh(), fresh());
        walked.check_eggs((100, 100, 0), (99, 100), 12, || 0);
        arrived.check_eggs_arriving((100, 100, 0), (99, 100), 12, || 0);
        assert_eq!(hatched(&walked), [true, true, true]);
        assert_eq!(hatched(&arrived), [false, false, true]);
    }

    #[test]
    fn sound_eggs_report_their_effect() {
        // 條件 0：靠近就觸發。
        let mut map = WorldMap { eggs: vec![egg(100, 3, 0, 0x0028, 0)], ..Default::default() };
        let mut events = Vec::new();
        map.hatch(0, &mut events, &mut || 0);
        assert_eq!(events, vec![EggEvent::Sfx(40)]);
    }

    #[test]
    fn egg_monsters_go_back_to_wandering_after_a_fight() {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 500, 0, (10, 10, 0), 0, &info);
        let m = map.spawn_monster(String::new(), 500, 0, (100, 100, 0), 2, &info);
        map.npcs[m].set_activity(12, &|_, _| true);
        // 戰鬥接手時清掉行程。
        map.npcs[m].action = None;
        let col = crate::walk::Collision::open();
        let none = Default::default();
        map.roam_npcs(&col, &none, (105, 100), &mut |_| 0);
        assert_eq!(map.npcs[m].action, None, "聖者還在旁邊");
        map.roam_npcs(&col, &none, (130, 100), &mut |_| 0);
        assert_eq!(map.npcs[m].action, Some(12));
    }

    #[test]
    fn monsters_left_far_behind_are_removed() {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        let near = map.spawn_monster(String::new(), 500, 0, (150, 100, 0), 2, &info);
        let far = map.spawn_monster(String::new(), 500, 0, (100, 100, 0), 2, &info);
        // 同一個 chunk 內走動不清。
        assert!(map.cull_monsters(0, (160, 100), (161, 100)).is_empty());
        assert_eq!(map.cull_monsters(0, (161, 100), (176, 100)), vec![far]);
        assert!(!map.npcs[near].unused && map.npcs[far].unused);
        assert_eq!(map.npcs.len(), 2);
    }

    #[test]
    fn eggs_under_things_fire_when_something_is_put_there() {
        let mut lamp = egg(100, 5, 6, 0, 0x500);
        lamp.auto_reset = true;
        let mut map = WorldMap { eggs: vec![egg(100, 5, 6, 0, 0x501), lamp], ..Default::default() };
        // 走過去不算；放東西上去才算，一次性的只算一次。
        assert!(map.check_eggs((100, 100, 0), (99, 100), 12, || 1).is_empty());
        assert!(map.check_eggs_under((100, 100, 4), 12, || 1).is_empty(), "太高");
        assert_eq!(map.check_eggs_under((100, 100, 1), 12, || 1).len(), 2);
        assert_eq!(map.check_eggs_under((100, 100, 0), 12, || 1).len(), 1);
    }

    #[test]
    fn button_eggs_fire_the_eggs_wired_to_them() {
        // 按鈕（距離 3）→ 範圍內的外部按鈕 → 再遠一點的 usecode 蛋；太遠的與非外部的不動。
        let eggs = vec![egg(100, 10, 2, 3, 0), egg(103, 10, 7, 2, 0), egg(105, 5, 7, 0, 0x500), egg(110, 5, 7, 0, 0x501), egg(102, 2, 1, 7, 0)];
        let mut map = WorldMap { eggs, ..Default::default() };
        let events = map.check_eggs((100, 100, 0), (99, 100), 12, || 1);
        assert!(matches!(events.as_slice(), [EggEvent::Usecode { fun: 0x500, .. }]), "{events:?}");
        assert_eq!(map.eggs.iter().map(|e| e.hatched).collect::<Vec<_>>(), [true, true, true, false, false]);
    }
}

#[cfg(test)]
mod walk_frame_tests {
    use super::*;
    use crate::monsters::MonsterInfo;

    #[test]
    fn a_tournament_fighter_is_beaten_without_losing_health() {
        let mut n = walker(1);
        (n.props[3], n.flags) = (5, 1 << TOURNAMENT);
        assert!(!n.lose_health(3));
        assert!(n.lose_health(2), "該倒下的那一擊交給劇情");
        assert_eq!((n.props[3], n.beaten), (2, true));
        n.flags = 0;
        assert!(!n.lose_health(2));
        assert_eq!(n.props[3], 0);
    }

    #[test]
    fn a_strike_turns_toward_the_target_and_ends_standing() {
        let mut n = walker(1);
        n.cur = (100, 100);
        n.shape = 5;
        n.begin_strike((90, 101), &[3, 5, 6, 0]);
        assert_eq!(n.facing, 32, "目標在西邊");
        let has = |_: u16, _: u8| true;
        let mut seen = Vec::new();
        while n.step_strike(&has) {
            seen.push(n.frame);
        }
        seen.push(n.frame);
        assert_eq!(seen, [35, 37, 38, 32]);
        assert!(n.strike.is_empty());
        // 沒有這個影格的外形直接跳過。
        n.begin_strike((100, 90), &[3, 4]);
        assert!(!n.step_strike(&|_, f| f == 4));
        assert_eq!(n.frame, 4);
    }

    fn walker(num: usize) -> Npc {
        let mut map = WorldMap::default();
        map.spawn_monster(String::new(), 721, 0, (10, 10, 0), 0, &MonsterInfo::default());
        let mut n = map.npcs.swap_remove(map.npcs.len() - 1);
        n.num = num;
        n
    }

    fn frames(n: &mut Npc, steps: usize) -> Vec<u8> {
        (0..steps)
            .map(|_| {
                n.walk_frame(0, -1, &|_, _| true);
                n.frame
            })
            .collect()
    }

    #[test]
    fn waiting_npcs_stay_until_a_script_moves_them() {
        let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..Default::default() };
        let mut n = walker(1);
        (n.monster, n.cur, n.tx, n.ty, n.schedule_type) = (false, (10, 10), 10, 10, WAIT);
        n.schedule = vec![ScheduleEntry { slot: 4, kind: 11, tx: 40, ty: 40 }];
        map.npcs.push(n);
        map.keep_waiting();
        assert!(map.request_paths(4).is_empty());
        if let Some(n) = map.npcs.first_mut() {
            n.set_activity(11, &|_, _| true);
        }
        assert_eq!(map.request_paths(4).len(), 1);
    }

    #[test]
    fn patrollers_on_seek_paths_engage_enemies() {
        let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..Default::default() };
        let (mut guard, mut foe) = (walker(1), walker(2));
        (guard.monster, guard.alignment, guard.action, guard.cur) = (false, 1, Some(29), (10, 10));
        (foe.alignment, foe.cur) = (2, (14, 10));
        let mut patrol = crate::patrol::Patrol::default();
        patrol.seek = true;
        guard.roam = Some(Roam { center: guard.cur, home: None, pause: 0, patrol, talked: false, work: None, swinging: false, grown: 0, forge: Forge::default(), bowing: false, steal_wait: 0 });
        map.npcs.extend([guard, foe]);
        let col = crate::walk::Collision::empty();
        map.seek_foes(&col, &Default::default());
        assert_eq!(map.npcs.first().and_then(|n| n.opponent), Some(1));
        // 邪惡的巡邏者也一樣會找善良的對象；中立的誰都不打。
        for (mine, theirs, hit) in [(2, 1, true), (3, 1, true), (0, 1, false), (1, 1, false)] {
            (map.npcs[0].alignment, map.npcs[0].opponent, map.npcs[1].alignment) = (mine, None, theirs);
            map.seek_foes(&col, &Default::default());
            assert_eq!(map.npcs[0].opponent.is_some(), hit, "{mine} vs {theirs}");
        }
    }

    #[test]
    fn diagonal_steps_face_like_exult() {
        let mut n = walker(0);
        for (dx, dy, facing) in [(0, -1, 0), (1, -1, 0), (1, 0, 48), (1, 1, 48), (0, 1, 16), (-1, 1, 16), (-1, 0, 32), (-1, -1, 32)] {
            n.walk_frame(dx, dy, &|_, _| true);
            assert_eq!(n.facing, facing, "({dx}, {dy})");
        }
    }

    #[test]
    fn the_avatar_strides_and_others_pass_through_standing() {
        assert_eq!(frames(&mut walker(0), 6), [1, 2, 1, 2, 1, 2]);
        let mut npc = walker(3);
        assert_eq!(frames(&mut npc, 6), [1, 0, 2, 0, 1, 0]);
        npc.stand(&|_, _| true);
        assert_eq!(frames(&mut npc, 1), [1], "停下後第一步就跨出去");
    }
}

#[cfg(test)]
mod bed_tests {
    use super::*;
    use crate::map::ShapeInfos;
    use crate::monsters::MonsterInfo;

    fn sheet(m: &WorldMap) -> u8 {
        m.objects.iter().flatten().find(|o| o.shape == 696 && o.frame >= 3).map_or(0, |o| o.frame)
    }

    /// 睡著把床單睡亂（影格加一變偶數），起床換日程時鋪回去；床上還有別人就不鋪。
    #[test]
    fn a_sleeper_rumples_the_bed_and_makes_it_on_waking() {
        let mut m = WorldMap { bed_shapes: vec![696], bed_spread: (3, 16), objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        let ci = (100 / 16) * 192 + 100 / 16;
        let obj = |shape, frame| FixedObject { kind: ObjKind::Fixed, tx: 100, ty: 100, tz: 0, shape, frame, quality: 0, temporary: false };
        m.objects[ci].push(obj(696, 0));
        m.objects[ci].push(obj(696, 5));
        let who = m.spawn_monster(String::new(), 721, 0, (98, 100, 0), 0, &MonsterInfo::default());
        m.npcs[who].action = Some(14);
        assert_eq!(m.assign_beds(&ShapeInfos::default(), &|_, _| true), 1);
        assert_eq!(sheet(&m), 6, "躺上去：奇數的鋪好影格變成偶數");
        assert_eq!(m.npcs[who].bed, Some((100, 100, 0, 696)));
        m.make_bed(who, (100, 100, 0, 696));
        assert_eq!(sheet(&m), 5, "起床：鋪回去");
        m.make_bed(who, (100, 100, 0, 696));
        assert_eq!(sheet(&m), 5, "鋪好的不會再動");
    }
}

#[cfg(test)]
mod hall_tests {
    use super::*;

    fn put(objects: &mut [Vec<FixedObject>], shape: u16, frame: u8, at: (u16, u16)) {
        objects[chunk_index(at.0, at.1)].push(FixedObject { kind: ObjKind::Fixed, tx: at.0, ty: at.1, tz: 0, shape, frame, quality: 0, temporary: false });
    }

    /// 直放的講台（697）站東西側、橫放的（776）站南北側，影格 % 6 偶數取小邊；17 格外的不算。
    #[test]
    fn the_preacher_stands_beside_the_nearest_podium() {
        let mut objects = vec![Vec::new(); 192 * 192];
        put(&mut objects, 697, 1, (100, 100));
        put(&mut objects, 776, 2, (105, 100));
        put(&mut objects, 697, 0, (140, 100));
        assert_eq!(podium_stand(&objects, &[697], (101, 100)), Some(((101, 100), (100, 100))));
        assert_eq!(podium_stand(&objects, &[697, 776], (106, 100)), Some(((105, 99), (105, 100))));
        assert_eq!(podium_stand(&objects, &[697], (115, 100)), Some(((101, 100), (100, 100))), "17 格內");
        assert_eq!(podium_stand(&objects, &[697], (118, 100)), None);
        assert_eq!(podium_stand(&objects, &[], (100, 100)), None);
    }

    /// 旅店用餐的人只吃 2 格內的食物（377），一次一份，最近的先吃。
    #[test]
    fn a_diner_eats_the_nearest_food_within_two_tiles() {
        let mut objects = vec![Vec::new(); 192 * 192];
        put(&mut objects, 377, 0, (52, 50));
        put(&mut objects, 377, 0, (51, 50));
        put(&mut objects, 377, 0, (55, 50));
        put(&mut objects, 400, 0, (50, 51));
        assert!(eat_food(&mut objects, (50, 50)));
        assert!(eat_food(&mut objects, (50, 50)));
        assert!(!eat_food(&mut objects, (50, 50)), "剩下的在 5 格外");
        let left: Vec<_> = objects.iter().flatten().map(|o| (o.shape, o.tx)).collect();
        assert_eq!(left.len(), 2);
        assert!(left.contains(&(377, 55)) && left.contains(&(400, 50)));
    }
}

#[cfg(test)]
mod duel_pairing_tests {
    use super::*;
    use crate::monsters::MonsterInfo;

    fn duelist(m: &mut WorldMap, at: (u16, u16, u8)) -> usize {
        let i = m.spawn_monster(String::new(), 721, 0, at, 1, &MonsterInfo::default());
        m.npcs[i].action = Some(27);
        i
    }

    /// 分開的決鬥者各自走到原位附近 12 格內的另一處，不是呆站在原地。
    #[test]
    fn parted_duellists_walk_off_to_a_nearby_spot() {
        let mut m = WorldMap::default();
        let (a, b) = (duelist(&mut m, (100, 100, 0)), duelist(&mut m, (105, 100, 0)));
        m.seek_duelists(&mut |_| 2);
        for _ in 0..8 {
            m.duel_swung(a, 20);
        }
        assert_eq!(m.breakoff.len(), 2, "兩個都要走開");
        let mut seed = 1u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        m.walk_off(&crate::walk::Collision::open(), &Default::default(), &mut rand);
        assert!(m.breakoff.is_empty());
        for i in [a, b] {
            let goal = m.npcs[i].path_goal.expect("有目的地");
            assert!(crate::map::dist(goal, m.npcs[i].cur) <= 12 + 12 && goal != m.npcs[i].cur, "{goal:?}");
        }
    }

    /// 24 格內還沒有對手的決鬥者兩兩配對；滿 8 招分開、歇一陣子；換了日程對手就放掉。
    #[test]
    fn duellists_pair_up_spar_eight_times_and_part() {
        let mut m = WorldMap::default();
        let (a, b, c) = (duelist(&mut m, (100, 100, 0)), duelist(&mut m, (105, 100, 0)), duelist(&mut m, (400, 100, 0)));
        m.seek_duelists(&mut |_| 2);
        assert_eq!((m.npcs[a].opponent, m.npcs[b].opponent, m.npcs[c].opponent), (Some(b), Some(a), None));
        for _ in 0..7 {
            m.duel_swung(a, 40);
        }
        assert_eq!(m.npcs[a].opponent, Some(b), "7 招還在打");
        m.duel_swung(a, 40);
        assert_eq!((m.npcs[a].opponent, m.npcs[b].opponent), (None, None), "第 8 招兩個一起分開");
        assert!(m.duel_swings.is_empty());
        // 剛分開時還在休息（pause = 40），不能立刻重新配對。
        m.seek_duelists(&mut |_| 2);
        assert_eq!((m.npcs[a].opponent, m.npcs[b].opponent), (None, None), "休息期間不重新配對");
        for i in [a, b] {
            if let Some(roam) = &mut m.npcs[i].roam {
                roam.pause = 0;
            }
        }
        // 休息結束後重新配對；一個換了日程，另一個的對手就放掉。
        m.seek_duelists(&mut |_| 2);
        assert_eq!(m.npcs[a].opponent, Some(b));
        m.npcs[a].action = Some(11);
        m.seek_duelists(&mut |_| 2);
        assert_eq!((m.npcs[a].opponent.is_some(), m.npcs[b].opponent), (true, None), "離開日程的人由換日程那一步放掉；留下的馬上放掉");
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;
    use crate::monsters::MonsterInfo;

    /// 施法影格蓋過手上的東西；工具蓋過身上的武器；沒事的人手上是空的。
    #[test]
    fn casting_tools_and_weapons_take_turns_in_hand() {
        let mut m = WorldMap::default();
        let ready = HashMap::from([(602u16, crate::monsters::slot::LHAND)]);
        let who = m.spawn_monster(String::new(), 721, 0, (100, 100, 0), 1, &MonsterInfo::default());
        m.npcs[who].num = 5;
        m.npcs[who].items.push(Item::new(602, 0, 1));
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(602), "身上的劍");
        m.npcs[who].action = Some(8);
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(624), "礦工的鎬");
        m.npcs[who].cast = 2;
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(CASTING_SHAPE), "施法影格");
        (m.npcs[who].cast, m.npcs[who].action) = (1, None);
        m.hold_weapons(&ready, None);
        assert_eq!(m.npcs[who].in_hand, Some(602), "剛開始施法還沒顯示");
    }
}

#[cfg(test)]
mod thief_tests {
    use super::*;

    /// 小偷（日程 22）在聖者附近閒晃，貼上去就下手；下手後要等一陣子才再偷。
    #[test]
    fn a_thief_walks_up_to_the_avatar_and_steals_then_waits() {
        let mut map = WorldMap::default();
        let info = crate::monsters::MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        let thief = map.spawn_monster(String::new(), 721, 0, (108, 100, 0), 2, &info);
        map.npcs[thief].action = Some(22);
        let col = crate::walk::Collision::open();
        let none = Default::default();
        // 固定回傳 1：隨機的三分之一「不下手」不會發生。
        let mut stolen = 0;
        let mut first = None;
        for tick in 0..400 {
            map.roam_npcs(&col, &none, (100, 100), &mut |_| 1);
            // 沒有路徑計算器：路徑一設好就直接走到。
            let n = &mut map.npcs[thief];
            if let Some(g) = n.path_goal.filter(|_| !n.path.is_empty()) {
                n.cur = g;
                n.path.clear();
            }
            let hits = std::mem::take(&mut map.thefts);
            if !hits.is_empty() {
                first.get_or_insert(tick);
                stolen += hits.len();
                assert_eq!(hits, vec![thief]);
                assert!(crate::map::dist(map.npcs[thief].cur, (100, 100)) <= 1, "貼著聖者才下手");
            }
        }
        assert!(stolen >= 1, "下手過");
        // 等待期間（至少 32 個 tick）不會連續下手。
        assert!(stolen <= 400 / 32 + 1, "偷了 {stolen} 次");
    }
}
