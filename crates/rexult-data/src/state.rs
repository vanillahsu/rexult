//! 初始遊戲狀態：`INITGAME.DAT` 是一個 FLEX，每項前 13 bytes 為檔名，其後為檔案內容。
//!
//! - `npc.dat`：`type1 數量:u16, type2 數量:u16`，之後每個 NPC 是固定 117 bytes 的記錄
//!   （名字在記錄末 16 bytes），若 `iflag1 != 0` 且未停用，記錄後接其隨身物品（IREG 格式，以 0 結尾）。
//! - `u7iregNN`：第 NN 個 superchunk 的可移動物件（IREG 格式）。
//!
//! IREG 項目：`長度:u8` + 內容；0/1 = 結束／略過，2 = 索引 id，253/254 = 擴充（高 lift／2 byte shape），
//! 255 = 特殊資料（`type:u8, len:u16, data`）；一般項目長度為 6/10（簡單）、12/13（容器、屍體）、14/18（法術書）。
//! 容器後面緊跟其內容物，以 0/1 結尾。

use crate::flex::Flex;
use crate::game::GameDir;
use crate::map::{FixedObject, ObjKind, ShapeInfos, WorldMap, CHUNKS_PER_SIDE};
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
}

impl Item {
    /// 沒有內容物的一件（或一疊）東西。
    pub fn new(shape: u16, frame: u8, quantity: u16) -> Self {
        Self { shape, frame, quantity, children: Vec::new(), circles: None, quality: 0 }
    }
}

#[derive(Debug, Clone)]
pub struct Npc {
    pub num: usize,
    pub name: String,
    pub shape: u16,
    pub frame: u8,
    pub tx: u16,
    pub ty: u16,
    pub tz: u8,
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
    /// 隨身物品（`npc.dat` 之後的 IREG 內容）。
    pub items: Vec<Item>,
    /// usecode 改過行程或搬過位置：留在原地，到下一個有項目的時段才回到日程。
    pub held: bool,
    /// 目前時段的日程活動類型（抵達後依此擺姿勢）。
    pub action: Option<u8>,
    /// 顯示位置覆寫（睡在床上時對齊床）：tile x、y、lift。
    pub draw: Option<(u16, u16, u8)>,
}

impl Npc {
    /// usecode 的 `set_schedule_type`：停下來，在原地做新的活動。隊員仍照常跟隨。
    pub fn set_activity(&mut self, kind: u8, has_frame: &dyn Fn(u16, u8) -> bool) {
        self.schedule_type = kind;
        if self.follow || self.num == 0 {
            return;
        }
        self.action = Some(kind);
        self.hold();
        self.stand(has_frame);
    }

    /// 停在目前位置，暫時不照日程走。
    pub fn hold(&mut self) {
        self.held = true;
        self.path.clear();
        self.path_goal = None;
        self.draw = None;
    }

    /// 聖者與隊友：生命歸零先昏迷。
    fn can_faint(&self) -> bool {
        self.follow || self.num == 0
    }

    pub fn knocked_out(&self) -> bool {
        self.can_faint() && self.props[3] <= 0
    }

    /// 傷重到會死：聖者與隊友要低於 −力量/3（Exult `is_dying`），其他人歸零就死。
    pub fn is_dying(&self) -> bool {
        if self.can_faint() {
            self.props[3] < -(self.props[0] / 3)
        } else {
            self.props[3] <= 0
        }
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

/// 活動類型名稱（Exult `Schedule::Schedule_types`）。
const SLEEP_FRAME: u8 = 13;

/// 日程活動 → 抵達後的姿勢影格（Exult `Actor::Frames`：坐 10、睡 13、雙手向外 15）。
pub fn pose_for(kind: u8) -> Option<u8> {
    match kind {
        14 => Some(13),                 // 睡覺
        5 | 16 | 26 | 30 | 19 => Some(10), // 吃飯、坐著、旅店用餐、辦公、縫紉
        28 => Some(15),                 // 傳教
        _ => None,
    }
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
        6 | 8 | 13 => Some((SWING, false)), // 耕作、採礦、打鐵
        21 | 18 => Some((&[0, 0, 5, 0], false)), // 實驗室、烘焙：不時伸手
        25 => Some((&[14, 15], false)),     // 兒童遊戲
        7 => Some((&[0, 0, 0, 5], false)),  // 顧店：偶爾伸手
        _ => None,
    }
}

pub fn schedule_name(kind: u8) -> &'static str {
    const N: [&str; 32] = [
        "戰鬥", "水平踱步", "垂直踱步", "交談", "跳舞", "吃飯", "耕作", "顧店", "採礦", "跟隨", "站立", "閒逛", "漫遊", "打鐵",
        "睡覺", "等待", "坐著", "吃草", "烘焙", "縫紉", "害羞", "實驗室", "偷竊", "服務生", "特殊", "兒童遊戲", "旅店用餐",
        "決鬥", "傳教", "巡邏", "辦公", "跟隨主角",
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
            out[k].push(ScheduleEntry {
                slot: b[0] & 7,
                kind: b[0] >> 3,
                tx: (sx * 256 + b[1] as usize) as u16,
                ty: (sy * 256 + b[2] as usize) as u16,
            });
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

/// 讀 IREG 項目。`out` 為 `Some` 時收集頂層物件；容器內容物只消耗不收集。
fn read_ireg(
    c: &mut Cur,
    (scx, scy): (usize, usize),
    in_container: bool,
    infos: &ShapeInfos,
    mut out: Option<&mut Vec<FixedObject>>,
    mut eggs: Option<&mut Vec<crate::egg::Egg>>,
    mut items: Option<&mut Vec<Item>>,
    mut contents: Option<&mut Vec<((u16, u16, u8, u16), Vec<Item>)>>,
    mut books: Option<&mut Vec<((u16, u16, u8, u16), [u8; 9])>>,
    skipped: &mut usize,
) {
    while let Some(entlen) = c.u8() {
        if entlen <= 1 {
            if in_container {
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
        let (shape, frame, e) = if extended == 1 {
            (raw[2] as u16 | (raw[3] as u16) << 8, raw[4], &raw[1..])
        } else {
            (raw[2] as u16 | ((raw[3] & 3) as u16) << 8, raw[3] >> 2, raw)
        };
        let lift = |v: u8| -> u8 {
            let swapped = v.rotate_left(4);
            if ext_lift { swapped } else { swapped & 15 }
        };
        let class = infos.get(shape).class;
        // 607 = 巡邏路徑標記：Exult 也只在編輯模式才畫，遊戲中看不見也不擋路。
        if shape == 607 && !in_container {
            continue;
        }
        let (tz, children) = if class == 7 {
            // 蛋／陷阱／傳送門：不顯示、無內容物；頂層的蛋記下來。
            if !in_container {
                if let Some(eggs) = eggs.as_deref_mut() {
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
        let qbyte = if testlen == 6 || testlen == 10 { e[5] } else if testlen == 12 || testlen == 13 { e[7] } else { 0 };
        let quantity = carried(class, shape, qbyte);
        let mut kids = Vec::new();
        if children {
            read_ireg(c, (scx, scy), true, infos, None, None, Some(&mut kids), None, None, skipped);
        }
        let circles = (shape == 761 && testlen == 18).then(|| {
            let mut c9 = [0u8; 9];
            c9[..5].copy_from_slice(&e[4..9]);
            c9[5..].copy_from_slice(&e[10..14]);
            c9
        });
        if !in_container {
            if let (Some(c9), Some(books)) = (circles, books.as_deref_mut()) {
                books.push(((((scx + cx) * 16 + tilex) as u16, ((scy + cy) * 16 + tiley) as u16, tz, shape), c9));
            }
        }
        if in_container {
            if let Some(items) = items.as_deref_mut() {
                items.push(Item { shape, frame, quantity, children: kids, circles, quality: stored_quality(class, shape, qbyte) });
            }
        } else if !kids.is_empty() {
            if let Some(contents) = contents.as_deref_mut() {
                contents.push((((scx + cx) as u16 * 16 + tilex as u16, (scy + cy) as u16 * 16 + tiley as u16, tz, shape), kids));
            }
        }
        if !in_container {
            if let Some(out) = out.as_deref_mut() {
                out.push(FixedObject {
                    kind: ObjKind::Loose,
                    tx: ((scx + cx) * 16 + tilex) as u16,
                    ty: ((scy + cy) * 16 + tiley) as u16,
                    tz,
                    shape,
                    frame,
                    quality: if class == 3 { qbyte & 0x7f } else { qbyte },
                });
            }
        }
    }
}

const NPC_RECORD: usize = 117;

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
            num,
            name: crate::decode_dos(&name_raw[..name_end]),
            shape: shape_word & 0x3ff,
            frame: (shape_word >> 10) as u8,
            tx: ((scx + (locx >> 4)) * 16 + (locx & 15)) as u16,
            ty: ((scy + (locy >> 4)) * 16 + (locy & 15)) as u16,
            tz: (usefun >> 12) as u8,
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
            follow: false, scripted: false, held: false,
            monster: false,
            items: Vec::new(),
            action: None,
            draw: None,
        });
        // 隨身物品（新遊戲：iflag1 非 0 且未停用時存在）。
        if iflag1 != 0 && !unused {
            let mut items = Vec::new();
            read_ireg(&mut c, (scx, scy), true, infos, None, None, Some(&mut items), None, None, skipped);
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
    /// 走了 `(dx, dy)` 一步：更新面向與走路相位，換上走路影格（沒有該影格就維持原樣）。
    pub fn walk_frame(&mut self, dx: i32, dy: i32, has_frame: &dyn Fn(u16, u8) -> bool) {
        const CYCLE: [u8; 4] = [1, 0, 2, 0];
        self.facing = if dy.abs() >= dx.abs() {
            if dy < 0 { 0 } else { 16 }
        } else if dx > 0 {
            48
        } else {
            32
        };
        self.phase = (self.phase + 1) % 4;
        let f = self.facing + CYCLE[self.phase as usize];
        if has_frame(self.shape, f) {
            self.frame = f;
        }
    }

    /// 回到站姿（沿用最後面向）。
    pub fn stand(&mut self, has_frame: &dyn Fn(u16, u8) -> bool) {
        self.phase = 0;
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

    pub fn position_at(&self, slot: Option<u8>) -> (u16, u16) {
        self.entry_at(slot).map_or((self.tx, self.ty), |e| (e.tx, e.ty))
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

        let mut eggs = Vec::new();
        let mut contents = Vec::new();
        let mut books = Vec::new();
        for sc in 0..144usize {
            let Some(data) = files.get(&format!("u7ireg{sc:02x}")) else { continue };
            let mut out = Vec::new();
            let mut c = Cur { b: data, p: 0 };
            read_ireg(&mut c, (16 * (sc % 12), 16 * (sc / 12)), false, infos, Some(&mut out), Some(&mut eggs), None, Some(&mut contents), Some(&mut books), &mut rep.skipped_entries);
            for o in out {
                let (cx, cy) = (o.tx as usize / 16, o.ty as usize / 16);
                if cx < CHUNKS_PER_SIDE && cy < CHUNKS_PER_SIDE {
                    self.objects[cy * CHUNKS_PER_SIDE + cx].push(o);
                    rep.loose_objects += 1;
                }
            }
        }

        self.eggs = eggs;
        self.contents = contents.into_iter().collect();
        self.books = books.into_iter().collect();
        if files.contains_key("npc.dat") {
            let (npcs, skipped) = read_initial_npcs(game, infos)?;
            rep.skipped_entries += skipped;
            rep.unused_npcs = npcs.iter().filter(|n| n.unused).count();
            self.npcs = npcs;
            rep.npcs = self.place_npcs(None);
        }
        Ok(rep)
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
                let d = (px - cx).abs().max((py - cy).abs());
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
                if z >= lift_cutoff || (x as i32 - tx).abs() > 12 || (y as i32 - ty).abs() > 12 {
                    return None;
                }
                let o = FixedObject { kind: ObjKind::Npc, tx: x, ty: y, tz: z, shape: n.shape, frame: n.frame, quality: 0 };
                hit(&o).then_some((n.num, (z, y, x)))
            })
            .max_by_key(|&(_, (z, y, x))| (z, x as u32 + y as u32))
    }

    /// 依時段重新擺放所有 NPC（瞬間移到該時段的日程位置）。
    pub fn place_npcs(&mut self, slot: Option<u8>) -> usize {
        for n in &mut self.npcs {
            n.cur = n.position_at(slot);
            n.action = n.entry_at(slot).map(|e| e.kind);
            n.held = false;
            n.draw = None;
            n.path.clear();
            n.path_goal = None;
        }
        self.sync_npc_objects()
    }

    /// 找出需要（重新）尋路的 NPC：目標與上次不同且尚未到達。呼叫後這些 NPC 先原地等待，
    /// 路徑由 [`Self::apply_path`] 填入（可在背景執行緒計算）。
    pub fn request_paths(&mut self, slot: u8) -> Vec<crate::walk::PathRequest> {
        let mut out = Vec::new();
        for (idx, n) in self.npcs.iter_mut().enumerate() {
            if n.unused || n.shape == 0 || n.num == 0 || n.follow || n.monster || n.scripted {
                continue;
            }
            if n.held {
                if !n.schedule.iter().any(|e| e.slot == slot) {
                    continue;
                }
                n.held = false;
            }
            let goal = n.position_at(Some(slot));
            if n.path_goal == Some(goal) {
                continue;
            }
            n.path_goal = Some(goal);
            n.action = n.entry_at(Some(slot)).map(|e| e.kind);
            n.draw = None;
            n.path.clear();
            if n.cur != goal {
                out.push(crate::walk::PathRequest { idx, from: n.cur, goal, z: n.tz as i32 });
            }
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
            None => n.cur = req.goal,
        }
    }

    /// 每位 NPC 沿已有的路徑走 `steps` 格，並換上走路影格（北／南／西／東各有「站、右腳、站、左腳」循環；
    /// 該 shape 沒有這些影格時維持原影格）。回傳尚未到達目標的人數。
    pub fn advance_npcs(&mut self, steps: usize, has_frame: &dyn Fn(u16, u8) -> bool) -> usize {
        self.anim_tick = self.anim_tick.wrapping_add(1);
        let tick = self.anim_tick;
        let mut moving = 0;
        // 每格有幾個人（含主角）：NPC 不走進有人的格子，等一下；等太久（互相堵住）就硬走過去。
        let mut occupied: HashMap<(u16, u16), u8> = HashMap::new();
        for n in self.npcs.iter().filter(|n| !n.unused && n.shape != 0) {
            *occupied.entry(n.cur).or_default() += 1;
        }
        for n in &mut self.npcs {
            if n.unused || n.shape == 0 || n.num == 0 || n.scripted {
                continue;
            }
            if n.follow {
                // 昏迷的隊友躺著（Exult `Actor::sleep_frame`）；醒來就站起來。
                if n.knocked_out() {
                    n.path.clear();
                    n.path_goal = None;
                    let lying = n.facing + SLEEP_FRAME;
                    if has_frame(n.shape, lying) {
                        n.frame = lying;
                    }
                    continue;
                } else if n.frame & 15 == SLEEP_FRAME {
                    n.stand(has_frame);
                }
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
                    *occupied.entry(next).or_default() += 1;
                }
            }
            let (dx, dy) = (n.cur.0 as i32 - from.0 as i32, n.cur.1 as i32 - from.1 as i32);
            if dx != 0 || dy != 0 {
                n.walk_frame(dx, dy, has_frame);
            } else if n.phase != 0 || (!arrived && n.path.is_empty()) {
                n.stand(has_frame);
            }
            if arrived && n.phase == 0 {
                Self::pose_npc(n, tick, has_frame);
            }
        }
        self.sync_npc_objects();
        moving
    }

    fn pose_npc(n: &mut Npc, tick: u32, has_frame: &dyn Fn(u16, u8) -> bool) {
        const DIRS: [u8; 4] = [0, 48, 16, 32];
        let Some(kind) = n.action else { return };
        let f = if let Some((seq, spin)) = anim_for(kind, n.num as u8) {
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
        (self.advance_npcs(steps, &|_, _| false), teleported)
    }

    /// 讓已就位的睡覺 NPC 躺到最近的空床上（Exult `Sleep_schedule`：24 格內、東西向 696／363 朝西，其餘朝北）。
    /// 找不到床就維持原位。可重複呼叫；已對齊的不會重做。回傳本次新對齊的人數。
    pub fn assign_beds(&mut self, infos: &ShapeInfos, has_frame: &dyn Fn(u16, u8) -> bool) -> usize {
        let mut taken: std::collections::HashSet<(u16, u16)> = self.npcs.iter().filter_map(|n| n.draw.map(|d| (d.0, d.1))).collect();
        let mut done = 0;
        let mut npcs = std::mem::take(&mut self.npcs);
        for n in &mut npcs {
            if n.unused || n.shape == 0 || n.action != Some(14) || n.draw.is_some() || n.path_goal.is_some_and(|g| g != n.cur) {
                continue;
            }
            let (cx0, cy0) = (n.cur.0 as i32 / 16, n.cur.1 as i32 / 16);
            let mut best: Option<(i32, FixedObject)> = None;
            for cy in (cy0 - 2).max(0)..=(cy0 + 2).min(CHUNKS_PER_SIDE as i32 - 1) {
                for cx in (cx0 - 2).max(0)..=(cx0 + 2).min(CHUNKS_PER_SIDE as i32 - 1) {
                    for o in &self.objects[cy as usize * CHUNKS_PER_SIDE + cx as usize] {
                        if o.kind == ObjKind::Npc || !self.bed_shapes.contains(&o.shape) || taken.contains(&(o.tx, o.ty)) {
                            continue;
                        }
                        if (o.tz as i32 / 5) != (n.tz as i32 / 5) {
                            continue; // 只找同一樓層的床
                        }
                        let d = (o.tx as i32 - n.cur.0 as i32).abs().max((o.ty as i32 - n.cur.1 as i32).abs());
                        if d <= 24 && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                            best = Some((d, *o));
                        }
                    }
                }
            }
            if let Some((_, bed)) = best {
                let (xs, ys, zs) = infos.dims(bed.shape, bed.frame);
                // 與 Exult 一樣躺在床的錨點格（床的 +x、+y 端），高度在床面上；
                // 床的短邊朝向另一軸，所以只有長邊方向的中央偏移 (長-1)/2 格。
                let _ = (xs, ys);
                let pos = (bed.tx, bed.ty, bed.tz + zs.max(1) as u8);
                let want = if bed.shape == 696 || bed.shape == 363 { 32 } else { 0 };
                // 該方向沒有睡姿影格時試其他方向；都沒有就不對齊（維持原樣）。
                let Some(face) = [want, 0, 16, 32, 48].into_iter().find(|f| has_frame(n.shape, f + 13)) else {
                    continue;
                };
                taken.insert((bed.tx, bed.ty));
                n.facing = face;
                n.frame = face + 13;
                n.draw = Some(pos);
                done += 1;
            }
        }
        self.npcs = npcs;
        self.sync_npc_objects();
        done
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
            if n.unused || n.shape == 0 || !sits || n.draw.is_some() || n.path_goal.is_some_and(|g| g != n.cur) {
                continue;
            }
            let (cx0, cy0) = (n.cur.0 as i32 / 16, n.cur.1 as i32 / 16);
            let mut best: Option<(i32, (u16, u16, u8), u8)> = None;
            for cy in (cy0 - 1).max(0)..=(cy0 + 1).min(CHUNKS_PER_SIDE as i32 - 1) {
                for cx in (cx0 - 1).max(0)..=(cx0 + 1).min(CHUNKS_PER_SIDE as i32 - 1) {
                    for o in &self.objects[cy as usize * CHUNKS_PER_SIDE + cx as usize] {
                        if o.kind == ObjKind::Npc || !CHAIRS.contains(&o.shape) || (o.tz as i32 / 5) != (n.tz as i32 / 5) {
                            continue;
                        }
                        let dir = (o.frame % 4) as usize;
                        let seat = (o.tx, o.ty);
                        let d = (seat.0 as i32 - n.cur.0 as i32).abs().max((seat.1 as i32 - n.cur.1 as i32).abs());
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

    /// 依各 NPC 的 `cur` 重建地圖上的 NPC 物件。
    pub fn sync_npc_objects(&mut self) -> usize {
        for list in &mut self.objects {
            list.retain(|o| o.kind != ObjKind::Npc);
        }
        let mut placed = 0;
        for n in &self.npcs {
            // 隱形（旗標 0）的 NPC 不畫；主角本人除外。
            if n.unused || n.shape == 0 || (n.num != 0 && n.flags & 1 != 0) {
                continue;
            }
            let (tx, ty, tz) = n.display_pos();
            let (cx, cy) = (tx as usize / 16, ty as usize / 16);
            if cx < CHUNKS_PER_SIDE && cy < CHUNKS_PER_SIDE {
                self.objects[cy * CHUNKS_PER_SIDE + cx].push(FixedObject {
                    kind: ObjKind::Npc,
                    tx,
                    ty,
                    tz,
                    shape: n.shape,
                    frame: n.frame,
                    quality: 0,
                });
                placed += 1;
            }
        }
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
                let (x, y) = (o.tx as i32 - dx, o.ty as i32 - dy);
                if x >= 0 && y >= 0 {
                    v.push((x as u16, y as u16));
                }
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

    /// 以 (chunk 索引, 物件索引) 找出附近（Chebyshev 距離 <= `r`）的門。
    pub fn doors_near(&self, infos: &crate::map::ShapeInfos, x: u16, y: u16, r: i32) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let (cx0, cx1) = (((x as i32 - r - 8) / 16).max(0), ((x as i32 + r + 8) / 16).min(191));
        let (cy0, cy1) = (((y as i32 - r - 8) / 16).max(0), ((y as i32 + r + 8) / 16).min(191));
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                let ci = cy as usize * 192 + cx as usize;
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
    /// 天氣蛋：種類（1 雪 2 雨 …）與持續分鐘數。
    Weather(u8, u8),
}

impl WorldMap {
    /// 在 `(x, y, z)` 放一隻怪物（新增一個 NPC）；回傳它的編號。
    pub fn spawn_monster(&mut self, name: String, shape: u16, frame: u8, (x, y, z): (u16, u16, u8), alignment: u8, info: &crate::monsters::MonsterInfo) -> usize {
        let num = self.npcs.len();
        let hp = (info.strength as i64).max(1);
        self.npcs.push(Npc {
            num,
            name,
            shape,
            frame,
            tx: x,
            ty: y,
            tz: z,
            usecode: 0,
            unused: false,
            schedule: Vec::new(),
            flags: 0,
            props: [hp, info.dexterity as i64, info.intelligence as i64, hp, info.combat as i64, 0, info.armor as i64, 0, 0, 0],
            schedule_type: 0,
            alignment,
            ident: 0,
            cur: (x, y),
            path: Vec::new(),
            path_goal: None,
            facing: 16,
            phase: 0,
            wait: 0,
            follow: false, scripted: false, held: false,
            monster: true,
            items: Vec::new(),
            action: None,
            draw: None,
        });
        num
    }

    /// 主角從 `from` 走到 `to`（含高度）之後檢查附近的蛋；回傳要處理的事件。
    /// `roll` 提供 1..=100 的亂數（機率判斷）。
    pub fn check_eggs(&mut self, to: (i32, i32, i32), from: (i32, i32), hour: i64, mut roll: impl FnMut() -> u8) -> Vec<EggEvent> {
        let mut events = Vec::new();
        for i in 0..self.eggs.len() {
            let g = &self.eggs[i];
            let (x0, y0, x1, y1) = g.area;
            // 離開範圍的蛋，若會自動重設就重新武裝。
            let inside = to.0 >= x0 && to.0 <= x1 && to.1 >= y0 && to.1 <= y1;
            if g.hatched && g.auto_reset && !inside {
                self.eggs[i].hatched = false;
                continue;
            }
            if !inside && g.criteria != 3 {
                continue;
            }
            if !g.is_active(to, from, hour) {
                continue;
            }
            if g.prob < 100 && roll() > g.prob {
                continue;
            }
            self.eggs[i].hatched = true;
            let g = &self.eggs[i];
            if let Some((x, y, z)) = g.teleport_dest(&self.eggs) {
                events.push(EggEvent::Teleport(x, y, z));
            } else if g.kind == 2 {
                events.push(EggEvent::Music((g.data1 & 0xff) as u8));
            } else if g.kind == 1 {
                events.push(EggEvent::Monster { data: (g.data1, g.data2, g.data3), x: g.tx, y: g.ty, z: g.tz });
            } else if g.kind == 8 {
                events.push(EggEvent::Weather((g.data1 & 0xff) as u8, (g.data1 >> 8) as u8));
            } else if g.kind == 5 && g.data2 != 0 {
                events.push(EggEvent::Usecode { fun: g.data2, x: g.tx, y: g.ty, z: g.tz, shape: g.shape, frame: g.frame });
            }
        }
        events
    }
}
