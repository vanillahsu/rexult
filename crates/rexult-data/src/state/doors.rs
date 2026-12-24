//! 門的開關與佔格判斷（`DoorResult` 與對應的 `WorldMap` 方法）。

use crate::map::WorldMap;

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
