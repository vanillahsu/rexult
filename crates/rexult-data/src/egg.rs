//! 蛋（egg）：看不見的觸發物件。這裡實作 Exult `Egg_object::is_active` 的啟動條件，
//! 以及傳送蛋的目的地；其他種類（怪物、音效、usecode…）先只讀進來。

use crate::map::ShapeInfos;

pub const TYPE_JUKEBOX: u8 = 2;
pub const TYPE_TELEPORT: u8 = 7;
pub const TYPE_PATH: u8 = 9;
/// 啟動條件「外部」：只由按鈕蛋或劇情啟動。
pub const CRITERIA_EXTERNAL: u8 = 7;
/// 啟動條件「有東西放上」：由拖放物品啟動，走過去不算。
pub const CRITERIA_SOMETHING_ON: u8 = 6;

#[derive(Debug, Clone)]
pub struct Egg {
    pub tx: u16,
    pub ty: u16,
    pub tz: u8,
    pub shape: u16,
    pub frame: u8,
    /// 種類：1 怪物 2 音樂 3 音效 4 語音 5 usecode 6 飛彈 7 傳送 8 天氣 9 路徑 10 按鈕 11 跨地圖。
    pub kind: u8,
    /// 啟動條件：0 載入 1 隊伍靠近 2 主角靠近 3 主角離開 4 主角踩上 5 隊伍踩上 6 有東西放上 7 外部。
    pub criteria: u8,
    pub distance: u8,
    pub prob: u8,
    pub nocturnal: bool,
    pub once: bool,
    pub hatched: bool,
    pub auto_reset: bool,
    pub data1: u16,
    pub data2: u16,
    pub data3: u16,
    /// 觸發範圍（含）：`(x0, y0, x1, y1)`。
    pub area: (i32, i32, i32, i32),
    /// 劇情拿掉了（Exult `remove_this`），不再啟動（要存檔）。
    pub removed: bool,
    /// 劇情改過啟動條件（要存檔）。
    pub changed: bool,
}

impl Egg {
    /// 由 IREG 項目欄位建立（`e` 為去掉長度前綴、對齊成標準排列的項目）。
    pub fn parse(e: &[u8], tx: u16, ty: u16, tz: u8, shape: u16, frame: u8, infos: &ShapeInfos) -> Option<Egg> {
        let u16at = |i: usize| e.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let itype = u16at(4)?;
        let mut kind = (itype & 0xf) as u8;
        if kind == TYPE_TELEPORT && frame == 6 && shape == 275 {
            kind = TYPE_PATH; // 維斯帕北方山脈的傳送目的地
        }
        let criteria = ((itype >> 4) & 7) as u8;
        let distance = ((itype >> 10) & 0x1f) as u8;
        let mut egg = Egg {
            tx,
            ty,
            tz,
            shape,
            frame,
            kind,
            criteria,
            distance,
            prob: *e.get(6)?,
            nocturnal: itype >> 7 & 1 != 0,
            once: itype >> 8 & 1 != 0,
            hatched: kind != 6 && itype >> 9 & 1 != 0,
            auto_reset: itype >> 15 & 1 != 0,
            data1: u16at(7)?,
            data2: u16at(10).unwrap_or(0),
            data3: u16at(12).unwrap_or(0),
            area: (0, 0, -1, -1),
            removed: false,
            changed: false,
        };
        // 隊伍靠近與自動重設不相容，改成主角靠近。
        if egg.criteria == 1 && egg.auto_reset {
            egg.criteria = 2;
        }
        egg.area = egg.compute_area(infos);
        Some(egg)
    }

    /// Exult `Egg_object::set`。
    pub fn set(&mut self, criteria: u8, distance: u8, infos: &ShapeInfos) {
        (self.criteria, self.distance, self.changed) = (criteria, distance, true);
        self.area = self.compute_area(infos);
    }

    fn compute_area(&self, infos: &ShapeInfos) -> (i32, i32, i32, i32) {
        if self.prob == 0 || self.kind == TYPE_PATH {
            return (0, 0, -1, -1);
        }
        let (tx, ty, d) = (self.tx as i32, self.ty as i32, self.distance as i32);
        let (x0, y0, x1, y1) = match self.criteria {
            0 => (tx - 32, ty - 32, tx + 31, ty + 31),
            4 | 5 => {
                let (xs, ys, _) = infos.dims(self.shape, self.frame);
                (tx - xs + 1, ty - ys + 1, tx, ty)
            }
            3 => (tx - d - 1, ty - d - 1, tx + d + 1, ty + d + 1),
            _ => {
                let mut w = 2 * d + 1;
                if d <= 1 && self.criteria == 7 {
                    w += 2;
                }
                (tx - d, ty - d, tx - d + w - 1, ty - d + w - 1)
            }
        };
        // 範圍可能跨過接縫，所以不裁切；比對時把座標換到範圍旁邊。
        (x0, y0, x1, y1)
    }

    /// 只孵一次的蛋孵過就沒了（Exult `remove_this`）。
    pub fn gone(&self) -> bool {
        self.removed || self.once && self.hatched
    }

    /// `(x, y)` 換成離啟動範圍最近的等價座標。
    fn beside(&self, x: i32, y: i32) -> (i32, i32) {
        let (x0, y0, x1, y1) = self.area;
        (crate::map::unwrap_near(x, (x0 + x1) / 2), crate::map::unwrap_near(y, (y0 + y1) / 2))
    }

    /// `(x, y)` 在啟動範圍裡嗎（跨接縫也算）。
    pub(crate) fn contains(&self, x: i32, y: i32) -> bool {
        let (x0, y0, x1, y1) = self.area;
        let (x, y) = self.beside(x, y);
        x >= x0 && x <= x1 && y >= y0 && y <= y1
    }

    /// 主角踏上 `(tx, ty, tz)`（從 `from` 走來）時是否啟動。`hour` 為遊戲小時。
    pub fn is_active(&self, (tx, ty, tz): (i32, i32, i32), from: (i32, i32), hour: i64) -> bool {
        if self.removed || self.hatched && !self.auto_reset {
            return false;
        }
        if self.nocturnal && hour < 21 && hour > 4 {
            return false;
        }
        let deltaz = tz - self.tz as i32;
        match self.criteria {
            0 => self.contains(tx, ty) && (!self.hatched || !self.contains(from.0, from.1)),
            1 | 2 => {
                if self.kind == TYPE_TELEPORT || self.kind == 11 {
                    deltaz == 0 && self.contains(tx, ty)
                } else if matches!(self.kind, 2..=4) {
                    self.contains(tx, ty)
                } else {
                    deltaz / 2 == 0 && self.contains(tx, ty) && !self.contains(from.0, from.1)
                }
            }
            3 => {
                let (x0, y0, x1, y1) = self.area;
                let inside = (x0 + 1, y0 + 1, x1 - 1, y1 - 1);
                let ins = |x: i32, y: i32| {
                    let (x, y) = self.beside(x, y);
                    x >= inside.0 && x <= inside.2 && y >= inside.1 && y <= inside.3
                };
                self.contains(tx, ty) && ins(from.0, from.1) && !ins(tx, ty)
            }
            4 | 5 => deltaz == 0 && self.contains(tx, ty),
            _ => false,
        }
    }

    /// 傳送蛋的目的地 `(x, y, z)`；`eggs` 用來找「路徑」目的蛋。
    pub fn teleport_dest(&self, eggs: &[Egg]) -> Option<(u16, u16, u8)> {
        if self.kind != TYPE_TELEPORT {
            return None;
        }
        let schunk = (self.data1 >> 8) as usize;
        let quality = (self.data1 & 0xff) as u8;
        if quality == 255 {
            let x = (schunk % 12) * 256 + (self.data2 & 0xff) as usize;
            let y = (schunk / 12) * 256 + (self.data2 >> 8) as usize;
            return Some((x as u16, y as u16, (self.data3 & 0xff) as u8));
        }
        // 找品質相同的路徑蛋（shape 275、frame 6），取最近的。
        eggs.iter()
            .filter(|g| !g.removed && g.kind == TYPE_PATH && g.shape == 275 && g.frame == 6 && (g.data1 & 0xff) as u8 == quality)
            .min_by_key(|g| crate::map::dist((g.tx, g.ty), (self.tx, self.ty)))
            .map(|g| (g.tx, g.ty, g.tz))
    }
}
