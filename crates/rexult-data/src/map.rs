//! 世界地圖：12×12 個 superchunk，每個 16×16 chunk，每個 chunk 16×16 tile（共 3072×3072 tiles）。
//!
//! - `U7MAP`：144 個 superchunk × 256 個 `u16`（該 chunk 使用的地形編號），列優先。
//! - `U7CHUNKS`：每個地形 256 tile × 2 bytes：`shape = b0 + 256*(b1&3)`、`frame = (b1>>2)&0x1f`。
//!   （Exult 的 v2 格式有 3 bytes/tile 與檔頭，同樣支援。）
//! - `U7IFIXnn`：每個 superchunk 一個 FLEX，256 項（每 chunk 一項）固定物件，每個 4 bytes：
//!   `tx<<4|ty`、`lift`、`shape low`、`shape high(2 bits)|frame<<2`。
//! - `TFA.DAT`：每個 shape 3 bytes，含 3D 尺寸（排序用）；`OCCLUDE.DAT`：遮蔽旗標位元表。

use crate::flex::Flex;
use crate::game::GameDir;
use crate::{fmt_err, Result};

pub const CHUNKS_PER_SIDE: usize = 192;
pub const TILES_PER_SIDE: usize = CHUNKS_PER_SIDE * 16;

/// 世界是環面（Exult 的 `c_num_tiles`）：走出一邊會從對面回來。存起來的座標一律在 `0..SPAN`。
pub const SPAN: i32 = TILES_PER_SIDE as i32;

/// 任意整數座標折回 `0..SPAN`。
pub fn wrap(v: i32) -> u16 {
    v.rem_euclid(SPAN) as u16
}

/// 從 `from` 到 `to` 走最短那一邊的差（Exult `Tile_coord::delta`），範圍 `[-SPAN/2, SPAN/2)`。
pub fn delta(from: i32, to: i32) -> i32 {
    (to - from + SPAN / 2).rem_euclid(SPAN) - SPAN / 2
}

/// 兩格的 Chebyshev 距離（跨接縫取近的那邊）。
pub fn dist(a: (u16, u16), b: (u16, u16)) -> i32 {
    delta(a.0.into(), b.0.into()).abs().max(delta(a.1.into(), b.1.into()).abs())
}

/// `v` 換成離 `anchor` 最近的那個等價座標（可能超出 `0..SPAN`）；畫面與命中判定用。
pub fn unwrap_near(v: i32, anchor: i32) -> i32 {
    anchor + delta(anchor, v)
}

/// `(x, y)` 周圍 `r` 格碰得到的 chunk 索引（跨接縫），每個只出現一次。
pub fn chunks_near(x: i32, y: i32, r: i32) -> impl Iterator<Item = usize> {
    let side = CHUNKS_PER_SIDE as i32;
    let range = move |v: i32| {
        let first = (v - r).div_euclid(16);
        first..=(v + r).div_euclid(16).min(first + side - 1)
    };
    range(y).flat_map(move |cy| range(x).map(move |cx| (cy.rem_euclid(side) * side + cx.rem_euclid(side)) as usize))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRef {
    pub shape: u16,
    pub frame: u8,
}

/// 物件來源（渲染時可分層開關）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjKind {
    /// `U7IFIX`：牆、地板、樹等固定地景。
    Fixed,
    /// `u7ireg`：可移動物件（箱子、家具、物品…）。
    Loose,
    /// `npc.dat`：角色。
    Npc,
}

impl ObjKind {
    pub const fn bit(self) -> u8 {
        match self {
            ObjKind::Fixed => 1,
            ObjKind::Loose => 2,
            ObjKind::Npc => 4,
        }
    }
}

/// 地形（底層平面圖磚）的圖層位元；物件層見 [`ObjKind::bit`]。
pub const TERRAIN_LAYER: u8 = 8;
pub const ALL_LAYERS: u8 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedObject {
    pub kind: ObjKind,
    /// 絕對 tile 座標。
    pub tx: u16,
    pub ty: u16,
    pub tz: u8,
    pub shape: u16,
    pub frame: u8,
    /// IREG 的品質欄位（鑰匙編號、數量…）；固定地景為 0。
    pub quality: u8,
    /// 暫時物件（usecode 物件旗標 18）：聖者走遠就消失。
    pub temporary: bool,
}

/// 每個 shape 的 3D 尺寸與旗標。
#[derive(Debug, Clone, Copy, Default)]
pub struct ShapeInfo {
    pub xtiles: u8,
    pub ytiles: u8,
    pub height: u8,
    pub occludes: bool,
    /// TFA 的 shape 類別（低 4 bits）：7 = 蛋/陷阱、6 = 容器、8 = 法術書…
    pub class: u8,
    /// TFA：不能穿過（牆、樹、家具…）。
    pub solid: bool,
    /// TFA：水（NPC 不下水）。
    pub water: bool,
    /// TFA：船的零件（跟著船走、隨船轉向換影格）。
    pub barge_part: bool,
    /// TFA：門（NPC 會自己開，視為可通行）。
    pub door: bool,
    /// 半透明（光暈、玻璃）：高位調色盤值要和底下的顏色混合。
    pub translucent: bool,
    /// TFA：影格會輪播（目前只用來決定環境音的節奏）。
    pub animated: bool,
    /// TFA：碰到會出事。地面圖磚有這一位的是沼澤。
    pub contact: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ShapeInfos(pub Vec<ShapeInfo>, pub bool, pub WeaponOffsets);

/// `WIHH.DAT`：每個 shape、每個影格（0–31）手上拿東西的位置。人物的是「手在哪」，武器／工具的是「握把在哪」，
/// 兩者相減就是武器相對人物畫的位置（Exult `Actor::figure_weapon_pos`）。沒有記錄、或座標是 255 的不畫。
#[derive(Debug, Clone, Default)]
pub struct WeaponOffsets(std::collections::HashMap<u16, [u8; 64]>);

impl WeaponOffsets {
    /// 解析 `WIHH.DAT`：前面是每個 shape 一個 u16 檔案位移（0 = 沒有記錄），記錄是 32 影格 × (x, y)。
    pub fn parse(data: &[u8]) -> Self {
        let mut out = std::collections::HashMap::new();
        for shape in 0..1024u16 {
            let Some(off) = data.get(shape as usize * 2..shape as usize * 2 + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize) else { break };
            // 位移 0、落在位移表裡、或超出檔案的都當作沒有記錄（Exult 同）。
            if off == 0 || off < 2048 || off + 64 > data.len() {
                continue;
            }
            let Some(rec) = data.get(off..off + 64) else { continue };
            let mut pairs = [255u8; 64];
            for (j, p) in rec.as_chunks::<2>().0.iter().enumerate() {
                if p[0] <= 63 && p[1] <= 63 {
                    pairs[j * 2] = p[0];
                    pairs[j * 2 + 1] = p[1];
                }
            }
            out.insert(shape, pairs);
        }
        Self(out)
    }

    /// 這個 shape 的這個影格（0–31）的位置；沒有記錄或不畫回傳 `None`。
    pub fn get(&self, shape: u16, frame: u8) -> Option<(i32, i32)> {
        let r = self.0.get(&shape)?;
        let i = (frame & 0x1f) as usize * 2;
        let (x, y) = (r[i], r[i + 1]);
        (x != 255 && y != 255).then_some((i32::from(x), i32::from(y)))
    }

    /// 手上拿的東西（`weapon` 的第 `weapon_frame` 影格）相對人物原點要畫在哪（Exult `figure_weapon_pos`）。
    /// `actor_frame` 的 bit 5 是鏡射，鏡射時 x、y 對調。
    pub fn held_at(&self, actor: u16, actor_frame: u8, weapon: u16) -> Option<((i32, i32), u8)> {
        // 人物影格對應的武器影格：往下／往右／往上揮，施法影格，其餘是「拿在手上」。
        let wf: u8 = match actor_frame & 0x1f {
            4 | 7 | 22 | 25 => 4,
            5 | 8 | 21 | 24 => 3,
            6 | 9 | 20 | 23 => 2,
            14 | 30 => 5,
            15 => 6,
            31 => 7,
            _ => 1,
        } | (actor_frame & 32);
        let (ax, ay) = self.get(actor, actor_frame)?;
        let (wx, wy) = self.get(weapon, wf & 0xf)?;
        let (dx, dy) = (wx - ax, wy - ay);
        Some((if actor_frame & 32 != 0 { (dy, dx) } else { (dx, dy) }, wf))
    }
}

impl ShapeInfos {
    pub fn load(game: &GameDir) -> Result<Self> {
        let tfa = std::fs::read(game.file("TFA.DAT")?)?;
        let mut v: Vec<ShapeInfo> = (0..1024usize)
            .map(|i| match tfa.get(i * 3..i * 3 + 3) {
                Some(t) => ShapeInfo {
                    xtiles: 1 + (t[2] & 7),
                    ytiles: 1 + ((t[2] >> 3) & 7),
                    height: t[0] >> 5,
                    animated: t[0] & 4 != 0,
                    contact: t[1] & 16 != 0,
                    occludes: false,
                    class: t[1] & 15,
                    solid: t[0] & 8 != 0,
                    water: t[0] & 16 != 0,
                    door: t[1] & 32 != 0,
                    barge_part: t[1] & 64 != 0,
                    translucent: t[2] & 0x80 != 0,
                },
                None => ShapeInfo {
                    xtiles: 1,
                    ytiles: 1,
                    height: 0,
                    occludes: false,
                    class: 0,
                    solid: false,
                    water: false,
                    door: false,
                    translucent: false,
                    barge_part: false,
                    animated: false,
                    contact: false,
                },
            })
            .collect();
        if let Ok(p) = game.file("OCCLUDE.DAT") {
            for (i, byte) in std::fs::read(p)?.iter().enumerate() {
                for b in 0..8 {
                    if byte & (1 << b) != 0 {
                        if let Some(s) = v.get_mut(i * 8 + b) {
                            s.occludes = true;
                        }
                    }
                }
            }
        }
        let offsets = game.file("WIHH.DAT").ok().and_then(|p| std::fs::read(p).ok()).map(|d| WeaponOffsets::parse(&d)).unwrap_or_default();
        Ok(Self(v, game.kind == crate::game::GameKind::SerpentIsle, offsets))
    }

    pub fn get(&self, shape: u16) -> ShapeInfo {
        self.0.get(shape as usize).copied().unwrap_or(ShapeInfo {
            xtiles: 1,
            ytiles: 1,
            height: 0,
            occludes: false,
            class: 0,
            solid: false,
            water: false,
            door: false,
            translucent: false,
            barge_part: false,
            animated: false,
            contact: false,
        })
    }

    /// 依影格決定的 x/y tile 數（影格 bit 5 代表鏡射，x/y 對調）。
    pub fn dims(&self, shape: u16, frame: u8) -> (i32, i32, i32) {
        let i = self.get(shape);
        let (x, y) = (i.xtiles as i32, i.ytiles as i32);
        if frame & 0x20 != 0 {
            (y, x, i.height as i32)
        } else {
            (x, y, i.height as i32)
        }
    }
}

/// 世界容器的鍵：`(tx, ty, tz, shape)`。
pub type ContainerKey = (u16, u16, u8, u16);

/// 同一個像素點到好幾個物件時的優先序（大者勝）：先看高度，放在床、桌上的東西要贏過床和桌子
/// （即使床有 usecode 而東西沒有）；同高度再偏好可移動的、有 usecode 的、畫在前面的。
pub fn pick_key(o: &FixedObject, has_usecode: bool) -> (u8, bool, bool, u16, u16) {
    (o.tz, o.kind == ObjKind::Loose, has_usecode, o.ty, o.tx)
}

/// 巡邏路徑標記。劇情 usecode 也會當場生出它來當特效的定位點；和 Exult 一樣，遊戲中一律看不見。
pub const PATH_MARK_SHAPE: u16 = 607;

#[derive(Default)]
pub struct WorldMap {
    /// `chunk_ids[cy * 192 + cx]` → 地形編號。
    pub chunk_ids: Vec<u16>,
    pub terrains: Vec<[TileRef; 256]>,
    /// 依 chunk 分組的固定物件：`objects[cy * 192 + cx]`。
    pub objects: Vec<Vec<FixedObject>>,
    /// 缺少或損壞而略過的 superchunk IFIX 檔案。
    pub missing_ifix: Vec<usize>,
    /// 初始遊戲狀態中的角色（由 [`crate::state`] 載入）。
    pub npcs: Vec<crate::state::Npc>,
    /// 變形中的 NPC → 原本的 shape。
    pub polymorphed: std::collections::HashMap<usize, u16>,
    /// NPC 動作動畫的計數（每次 `advance_npcs` 加一）。
    pub anim_tick: u32,
    /// 睡覺日程要找的床 shape（Exult `Sleep_schedule`；由 `add_initial_state` 依遊戲設定）。
    pub bed_shapes: Vec<u16>,
    /// 傳教用的講台（Exult `Preach_schedule`：黑門 697，蛇島另有橫放的 776）。
    pub podium_shapes: Vec<u16>,
    /// 正在決鬥的人 → 這一回合已經出了幾招（Exult `Duel_schedule::attacks`，滿 8 招分開）。
    pub duel_swings: std::collections::HashMap<usize, u8>,
    /// 在箭靶或劍術假人上練習的決鬥者。
    pub practice: std::collections::HashMap<usize, crate::practice::Practice>,
    /// 這個 tick 練習出的手（畫面層取走：出手動作、射箭、聲音）。
    pub practice_swings: Vec<crate::practice::PracticeSwing>,
    /// 這一輪下手偷東西的小偷（NPC 索引）；聖者的錢包在遊戲那一層，由那邊取走。
    pub thefts: Vec<usize>,
    /// 正在應鈴的人（顧店、服務生）。
    /// 剛收工、要走去附近隨機一處再回來的決鬥者（Exult `Duel_schedule::now_what`）。
    pub breakoff: std::collections::HashSet<usize>,
    pub bell_calls: std::collections::HashMap<usize, crate::bell::Call>,
    /// 服務生的工作進度與桌子的佔地（Exult `Waiter_schedule`）。
    pub waiters: std::collections::HashMap<usize, crate::waiter::Waiter>,
    /// 手上拿著東西的人：NPC 物件的 `(tx, ty, tz)` → 拿的 shape（畫面用；每次 `sync_npc_objects` 重建）。
    pub held_draw: std::collections::HashMap<(u16, u16, u8), u16>,
    /// 上一次 `sync_npc_objects` 寫入 NPC 物件的 chunk 索引（避免每次掃描全部 36,864 個 chunk）。
    pub npc_chunks: Vec<usize>,
    /// 旅店用餐的人 → 離下次吃東西還有幾個 tick。
    pub meals: std::collections::HashMap<usize, u8>,
    /// 辦公的人的工作進度。
    pub desks: std::collections::HashMap<usize, crate::desk::Desk>,
    /// 吃飯的人的進度。
    pub eats: std::collections::HashMap<usize, crate::eat::Eat>,
    pub table_dims: crate::waiter::Dims,
    /// 床單影格範圍（Exult `spread0`、`spread1`：黑門 3–16、蛇島 7–20）；奇數是鋪好的，偶數是睡亂的。
    pub bed_spread: (u8, u8),
    /// 烘焙的麵團外形（Exult：黑門 658 影格 0–2；蛇島 863 影格 16–18）。
    pub dough: (u16, u8),
    /// 藥水（340）的影格數；載入圖形後由遊戲填入。
    pub potion_frames: u8,
    /// NPC 工作改變了擋路的東西（礦石敲開），碰撞資料要重算。
    pub reshaped: bool,
    /// 本輪工作直接替換的實體物件（供呼叫端以 `move_objects` 增量更新碰撞表，免去全圖重建）。
    pub solid_from: Vec<FixedObject>,
    pub solid_to: Vec<FixedObject>,
    /// 這一輪想執行「靠近」usecode（事件 0）的 NPC 索引，由 `roam_npcs` 填入、遊戲端取走。
    pub barkers: Vec<usize>,
    /// 鏡頭被 usecode 移開時看的地方：那一帶的人也會開口。
    pub eye: Option<(u16, u16)>,
    /// 蛇島：找不到路徑標記的巡邏者改成閒逛（會自言自語）；黑門不會。
    pub lost_patrol_loiters: bool,
    /// 劇情換過日程的 NPC → 資料檔原本的日程。
    pub rescheduled: std::collections::BTreeMap<usize, Vec<crate::state::ScheduleEntry>>,
    /// 聖者暫時不畫（黑月之門開場：還沒從月之門出來）。
    pub hide_avatar: bool,
    /// 正在去點燈的人：走路由遊戲端指揮，日程先不管他。
    pub on_errand: Option<usize>,
    /// 爐子與鐵砧的尺寸（打鐵時放劍胚用；由 `add_initial_state` 填入）。
    pub forge_tops: crate::forge::Tops,
    /// 巡邏路徑標記（看不見）。
    pub path_marks: Vec<crate::patrol::PathMark>,
    /// 蛋（看不見的觸發物件）。
    pub eggs: Vec<crate::egg::Egg>,
    /// 載入時的原始蛋清單（讀檔還原差異前的基準）。
    pub base_eggs: Vec<crate::egg::Egg>,
    /// 容器的內容物，鍵為容器的 `(tx, ty, tz, shape)`。
    pub contents: std::collections::HashMap<ContainerKey, Vec<crate::state::Item>>,
    /// 開局時 virtue stone 記著的目的地（依影格）。
    pub virtue_stones: Vec<crate::save::Mark>,
    /// 船、馬車、飛毯（零件是 `objects` 裡的一般物件）。
    pub barges: Vec<crate::barge::Barge>,
    /// 行進中的船上的東西（船的序號, 物件）。
    pub cargo: Option<(usize, Vec<FixedObject>)>,
    /// 放在世界裡（不在容器中）的法術書各自的法術。
    pub books: std::collections::HashMap<ContainerKey, [u8; 9]>,
    /// 地上屬於別人的物品（見 [`crate::state::Item::owned`]）。
    pub owned: std::collections::HashSet<ContainerKey>,
}

impl WorldMap {
    pub fn load(game: &GameDir) -> Result<Self> {
        // 地形。
        let map = std::fs::read(game.file("U7MAP")?)?;
        if map.len() < 144 * 512 {
            return fmt_err("U7MAP", format!("長度 {} 不足 {}", map.len(), 144 * 512));
        }
        let mut chunk_ids = vec![0u16; CHUNKS_PER_SIDE * CHUNKS_PER_SIDE];
        for sc in 0..144 {
            let (scx, scy) = ((sc % 12) * 16, (sc / 12) * 16);
            for i in 0..256 {
                let at = sc * 512 + i * 2;
                chunk_ids[(scy + i / 16) * CHUNKS_PER_SIDE + scx + i % 16] = u16::from_le_bytes([map[at], map[at + 1]]);
            }
        }
        let chunks = std::fs::read(game.file("U7CHUNKS")?)?;
        let v2 = chunks.starts_with(&[0xff, 0xff, 0xff, 0xff, b'e', b'x', b'l', b't']);
        let (hdr, per) = if v2 { (10, 3) } else { (0, 2) };
        let n = chunks.len().saturating_sub(hdr) / (256 * per);
        let terrains: Vec<[TileRef; 256]> = (0..n)
            .map(|c| {
                let mut t = [TileRef { shape: 0, frame: 0 }; 256];
                for (i, tile) in t.iter_mut().enumerate() {
                    let b = &chunks[hdr + (c * 256 + i) * per..][..per];
                    *tile = if v2 { TileRef { shape: b[0] as u16 | (b[1] as u16) << 8, frame: b[2] } } else { TileRef { shape: b[0] as u16 | ((b[1] & 3) as u16) << 8, frame: (b[1] >> 2) & 0x1f } };
                }
                t
            })
            .collect();

        // 固定物件。
        let mut objects = vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE];
        let mut missing_ifix = Vec::new();
        for sc in 0..144usize {
            let name = format!("U7IFIX{sc:02X}");
            let Some(flex) = game.file(&name).ok().and_then(|p| Flex::open(p).ok()) else {
                missing_ifix.push(sc);
                continue;
            };
            let (scx, scy) = ((sc % 12) * 16, (sc / 12) * 16);
            for ci in 0..flex.len().min(256) {
                let Some(raw) = flex.get(ci) else { continue };
                let (cx, cy) = (scx + ci % 16, scy + ci / 16);
                let list = &mut objects[cy * CHUNKS_PER_SIDE + cx];
                for e in raw.as_chunks::<4>().0 {
                    list.push(FixedObject {
                        kind: ObjKind::Fixed,
                        tx: (cx * 16 + ((e[0] >> 4) & 0xf) as usize) as u16,
                        ty: (cy * 16 + (e[0] & 0xf) as usize) as u16,
                        tz: e[1] & 0xf,
                        shape: e[2] as u16 | ((e[3] & 3) as u16) << 8,
                        frame: e[3] >> 2,
                        quality: 0,
                        temporary: false,
                    });
                }
            }
        }
        // 地形資料裡的非平面（RLE）圖磚（牆、柱子、樹幹…）在 Exult 會變成 `Terrain_game_object`，
        // 以物件的方式畫出與擋路（平面圖磚才是真正的地面）。
        if let Some(shapes) = game.file("SHAPES.VGA").ok().and_then(|p| Flex::open(p).ok()) {
            let mut flat: std::collections::HashMap<u16, Vec<bool>> = std::collections::HashMap::new();
            let mut is_flat = |t: TileRef| -> bool {
                let v =
                    flat.entry(t.shape).or_insert_with(|| shapes.get(t.shape as usize).and_then(|d| crate::shape::parse_shape(d).ok()).map_or(Vec::new(), |fr| fr.iter().map(|f| f.flat).collect()));
                v.get(t.frame as usize).copied().unwrap_or(true)
            };
            for cy in 0..CHUNKS_PER_SIDE {
                for cx in 0..CHUNKS_PER_SIDE {
                    let Some(ter) = terrains.get(chunk_ids[cy * CHUNKS_PER_SIDE + cx] as usize) else { continue };
                    for (i, &t) in ter.iter().enumerate() {
                        if !is_flat(t) {
                            objects[cy * CHUNKS_PER_SIDE + cx].push(FixedObject {
                                kind: ObjKind::Fixed,
                                tx: (cx * 16 + i % 16) as u16,
                                ty: (cy * 16 + i / 16) as u16,
                                tz: 0,
                                shape: t.shape,
                                frame: t.frame,
                                quality: 0,
                                temporary: false,
                            });
                        }
                    }
                }
            }
        }
        Ok(Self {
            chunk_ids,
            terrains,
            objects,
            missing_ifix,
            npcs: Vec::new(),
            polymorphed: Default::default(),
            anim_tick: 0,
            bed_shapes: Vec::new(),
            podium_shapes: Vec::new(),
            duel_swings: Default::default(),
            practice: Default::default(),
            practice_swings: Vec::new(),
            thefts: Vec::new(),
            breakoff: Default::default(),
            bell_calls: Default::default(),
            waiters: Default::default(),
            held_draw: Default::default(),
            npc_chunks: Vec::new(),
            meals: Default::default(),
            desks: Default::default(),
            eats: Default::default(),
            table_dims: Default::default(),
            bed_spread: (3, 16),
            dough: (658, 0),
            potion_frames: 8,
            reshaped: false,
            solid_from: Vec::new(),
            solid_to: Vec::new(),
            barkers: Vec::new(),
            eye: None,
            lost_patrol_loiters: false,
            forge_tops: Default::default(),
            hide_avatar: false,
            on_errand: None,
            rescheduled: Default::default(),
            path_marks: Vec::new(),
            eggs: Vec::new(),
            base_eggs: Vec::new(),
            contents: Default::default(),
            virtue_stones: Vec::new(),
            barges: Vec::new(),
            cargo: None,
            books: Default::default(),
            owned: Default::default(),
        })
    }

    pub fn tile(&self, tx: usize, ty: usize) -> Option<TileRef> {
        if tx >= TILES_PER_SIDE || ty >= TILES_PER_SIDE {
            return None;
        }
        let id = self.chunk_ids[(ty / 16) * CHUNKS_PER_SIDE + tx / 16] as usize;
        self.terrains.get(id).map(|t| t[(ty % 16) * 16 + tx % 16])
    }

    /// 這格地面是沼澤（Exult `Actor::get_tile_info`）：踩上去會中毒。只看平面圖磚。
    pub fn swamp(&self, infos: &ShapeInfos, (x, y): (u16, u16)) -> bool {
        self.tile(usize::from(x), usize::from(y)).is_some_and(|t| t.shape < 150 && infos.get(t.shape).contact)
    }

    /// 容器搬家或換 shape（例如上鎖的箱子解鎖後變成另一個 shape）：內容物跟著換鍵。
    /// 先全部取出再放入，互換位置也不會蓋掉。
    pub fn rekey_contents(&mut self, moves: &[(ContainerKey, ContainerKey)]) {
        let books: Vec<_> = moves.iter().filter(|m| m.0 != m.1).filter_map(|&(from, to)| self.books.remove(&from).map(|b| (to, b))).collect();
        self.books.extend(books);
        let taken: Vec<_> = moves.iter().filter(|m| m.0 != m.1).filter_map(|&(from, to)| self.contents.remove(&from).map(|v| (to, v))).collect();
        for (to, v) in taken {
            self.contents.entry(to).or_default().extend(v);
        }
    }

    /// 聖者從 `old` 走到 `new`（tile）時，清掉落到附近範圍外的暫時物件（Exult `emulate_cache`）：
    /// 原本在前後兩 chunk 以內、現在不在的那些 chunk。回傳清掉的東西。
    pub fn cull_temporary(&mut self, old: (u16, u16), new: (u16, u16)) -> Vec<FixedObject> {
        let chunk = |p: (u16, u16)| (p.0 as usize / 16 % CHUNKS_PER_SIDE, p.1 as usize / 16 % CHUNKS_PER_SIDE);
        let (old, new) = (chunk(old), chunk(new));
        let mut gone = Vec::new();
        if old == new {
            return gone;
        }
        let near = |a: (usize, usize), b: (usize, usize)| {
            let axis = |a: usize, b: usize| a.abs_diff(b).min(CHUNKS_PER_SIDE - a.abs_diff(b));
            axis(a.0, b.0) <= 2 && axis(a.1, b.1) <= 2
        };
        // 世界是環狀的：以 CHUNKS_PER_SIDE 取餘數。
        let around = |c: usize| (0..5).map(move |d| (c + CHUNKS_PER_SIDE + d - 2) % CHUNKS_PER_SIDE);
        for cy in around(old.1) {
            for cx in around(old.0) {
                if near((cx, cy), new) {
                    continue;
                }
                let Some(list) = self.objects.get_mut(cy * CHUNKS_PER_SIDE + cx) else { continue };
                list.retain(|o| {
                    let cull = o.temporary && o.kind != ObjKind::Npc;
                    if cull {
                        gone.push(*o);
                    }
                    !cull
                });
            }
        }
        for o in &gone {
            let key = (o.tx, o.ty, o.tz, o.shape);
            self.contents.remove(&key);
            self.books.remove(&key);
            self.owned.remove(&key);
        }
        gone
    }

    pub fn object_count(&self) -> usize {
        self.objects.iter().map(Vec::len).sum()
    }
}

#[cfg(test)]
mod cull_tests {
    use super::{FixedObject, ObjKind, WorldMap, CHUNKS_PER_SIDE};

    #[test]
    fn temporary_objects_vanish_once_left_behind() {
        let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..Default::default() };
        let at = |tx: u16, temporary: bool| FixedObject { kind: ObjKind::Loose, tx, ty: 1600, tz: 0, shape: 895, frame: 0, quality: 0, temporary };
        for o in [at(1600, true), at(1600, false), at(1650, true)] {
            map.objects[o.ty as usize / 16 * CHUNKS_PER_SIDE + o.tx as usize / 16].push(o);
        }
        // 同一個 chunk 內移動、或仍在兩 chunk 以內：都還在。
        assert!(map.cull_temporary((1600, 1600), (1601, 1600)).is_empty());
        assert!(map.cull_temporary((1600, 1600), (1632, 1600)).is_empty());
        // 走到 chunk 103：chunk 100 落在範圍外，chunk 103 的那件還在。
        assert_eq!(map.cull_temporary((1632, 1600), (1650, 1600)), vec![at(1600, true)]);
        assert_eq!(map.object_count(), 2);
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::*;

    #[test]
    fn coordinates_wrap_around_the_world() {
        assert_eq!((wrap(-1), wrap(SPAN), wrap(5)), (3071, 0, 5));
        assert_eq!((delta(3070, 2), delta(2, 3070), delta(10, 20)), (4, -4, 10));
        assert_eq!(dist((3071, 0), (1, 3070)), 2);
        assert_eq!((unwrap_near(2, 3070), unwrap_near(3070, 2)), (3074, -2));
        let mut c: Vec<usize> = chunks_near(0, 0, 4).collect();
        c.sort_unstable();
        assert_eq!(c, vec![0, 191, 191 * 192, 192 * 192 - 1]);
    }
}

#[cfg(test)]
mod swamp_tests {
    use super::*;

    #[test]
    fn only_flat_terrain_with_the_contact_bit_is_swamp() {
        let mut terrain = [TileRef { shape: 0, frame: 0 }; 256];
        terrain[1].shape = 22;
        terrain[2].shape = 200;
        let map = WorldMap { chunk_ids: vec![0; 192 * 192], terrains: vec![terrain], ..WorldMap::default() };
        let mut infos = ShapeInfos(vec![ShapeInfo::default(); 256], false, WeaponOffsets::default());
        for shape in [22, 200] {
            if let Some(s) = infos.0.get_mut(shape) {
                s.contact = true;
            }
        }
        assert!(map.swamp(&infos, (1, 0)));
        assert!(!map.swamp(&infos, (0, 0)), "一般地面");
        assert!(!map.swamp(&infos, (2, 0)), "不是平面圖磚");
    }
}

#[cfg(test)]
mod weapon_offset_tests {
    use super::WeaponOffsets;

    /// 做一個只有 shape 1（人物）與 shape 2（武器）有記錄的 WIHH.DAT。
    fn data() -> Vec<u8> {
        let mut d = vec![0u8; 2048];
        d[2..4].copy_from_slice(&2048u16.to_le_bytes());
        d[4..6].copy_from_slice(&(2048u16 + 64).to_le_bytes());
        let mut actor = [255u8; 64];
        actor[0..2].copy_from_slice(&[5, 14]); // 影格 0（站）
        actor[8..10].copy_from_slice(&[15, 25]); // 影格 4（舉起）
        let mut weapon = [255u8; 64];
        weapon[2..4].copy_from_slice(&[8, 16]); // 影格 1（拿在手上）
        weapon[8..10].copy_from_slice(&[10, 30]); // 影格 4（往南揮）
        weapon[0] = 64; // 超過 63：不畫
        d.extend_from_slice(&actor);
        d.extend_from_slice(&weapon);
        d
    }

    #[test]
    fn weapons_are_placed_by_the_difference_of_the_two_grips() {
        let o = WeaponOffsets::parse(&data());
        assert_eq!(o.get(1, 0), Some((5, 14)));
        assert_eq!(o.get(2, 0), None, "64 以上的座標視為不畫");
        assert_eq!(o.get(3, 0), None, "沒有記錄");
        // 站著：武器影格 1，手在 (5,14)，握把在 (8,16) → 往右下 (3,2)。
        assert_eq!(o.held_at(1, 0, 2), Some(((3, 2), 1)));
        // 舉起（影格 4）用武器影格 4。
        assert_eq!(o.held_at(1, 4, 2), Some(((10 - 15, 30 - 25), 4)));
        // 人物那個影格沒有手的位置（躺著）就不畫。
        assert_eq!(o.held_at(1, 13, 2), None);
    }

    #[test]
    fn a_mirrored_actor_swaps_the_offsets() {
        // 鏡射影格（bit 5）用同一份 0–31 的記錄；武器影格也帶 bit 5，但查的時候只看低位。
        let o = WeaponOffsets::parse(&data());
        assert_eq!(o.held_at(1, 32, 2), Some(((2, 3), 33)));
    }

    #[test]
    fn a_file_with_bad_offsets_is_ignored() {
        let mut d = vec![0u8; 2048];
        d[2..4].copy_from_slice(&100u16.to_le_bytes()); // 落在位移表裡
        d[4..6].copy_from_slice(&60000u16.to_le_bytes()); // 超出檔案
        let o = WeaponOffsets::parse(&d);
        assert_eq!((o.get(1, 0), o.get(2, 0)), (None, None));
        assert!(WeaponOffsets::parse(&[]).get(1, 0).is_none());
    }
}
