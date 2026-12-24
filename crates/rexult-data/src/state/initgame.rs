//! `INITGAME.DAT` 讀取與解析（`IREG`、`NPC.DAT`、`flaginit`）。

use super::{carried, read_schedules, stored_quality, Item, Npc, CASTING_SHAPE};
use crate::flex::Flex;
use crate::game::GameDir;
use crate::map::{FixedObject, ObjKind, ShapeInfos, PATH_MARK_SHAPE};
use crate::patrol::PathMark;
use crate::{fmt_err, Result};
use std::collections::HashMap;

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

pub(super) struct Cur<'a> {
    pub(super) b: &'a [u8],
    pub(super) p: usize,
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
pub(super) struct IregOut<'a> {
    pub(super) objects: Option<&'a mut Vec<FixedObject>>,
    pub(super) eggs: Option<&'a mut Vec<crate::egg::Egg>>,
    pub(super) items: Option<&'a mut Vec<Item>>,
    pub(super) contents: Option<&'a mut Vec<(crate::map::ContainerKey, Vec<Item>)>>,
    pub(super) books: Option<&'a mut Vec<(crate::map::ContainerKey, [u8; 9])>>,
    pub(super) marks: Option<&'a mut Vec<PathMark>>,
    pub(super) stones: Option<&'a mut Vec<crate::save::Mark>>,
    pub(super) barges: Option<&'a mut Vec<crate::barge::Barge>>,
    pub(super) grounds: Option<&'a mut Vec<(u16, u16, u8, u16)>>,
}

/// 讀 IREG 項目。`sink.objects` 為 `Some` 時收集頂層物件；容器內容物只消耗不收集。
pub(super) fn read_ireg(c: &mut Cur, (scx, scy): (usize, usize), mode: (bool, bool, bool), infos: &ShapeInfos, sink: &mut IregOut<'_>, skipped: &mut usize) {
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

pub(super) fn read_npcs(data: &[u8], infos: &ShapeInfos, game_bg: bool, skipped: &mut usize) -> Result<Vec<Npc>> {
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
