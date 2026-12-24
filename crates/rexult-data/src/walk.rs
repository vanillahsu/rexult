//! NPC 走動用的碰撞與尋路：依 TFA 的 solid／water 旗標建立阻擋資料，再用 A* 找路。
//!
//! 簡化：只考慮 tile 層級的阻擋（不管物件的精確高度剖面），門視為可通行，不處理樓梯與傳送。

use crate::map::{delta, wrap, ObjKind, ShapeInfos, WorldMap, TILES_PER_SIDE};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

/// 座標碰撞表專用的快速雜湊（鍵是打包的 `(x, y)`，不需要密碼學強度）。
#[derive(Default)]
struct TileHasher(u64);

impl Hasher for TileHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517cc1b727220a95);
        }
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = u64::from(i).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517cc1b727220a95);
    }
}

type SolidMap = HashMap<u32, Spans, BuildHasherDefault<TileHasher>>;

#[inline]
fn tile_key(x: u16, y: u16) -> u32 {
    u32::from(x) | (u32::from(y) << 16)
}

/// 單一格子的高度阻擋區間：絕大多數格子只有一個物件，用 inline 避免數十萬次 heap 配置。
#[derive(Clone)]
enum Spans {
    One((i32, i32)),
    Many(Vec<(i32, i32)>),
}

impl Spans {
    #[inline]
    fn as_slice(&self) -> &[(i32, i32)] {
        match self {
            Spans::One(s) => std::slice::from_ref(s),
            Spans::Many(v) => v.as_slice(),
        }
    }

    #[inline]
    fn push(&mut self, s: (i32, i32)) {
        match self {
            Spans::One(first) => *self = Spans::Many(vec![*first, s]),
            Spans::Many(v) => v.push(s),
        }
    }

    /// 移除一個完全相符的區間；回傳是否已空。
    fn remove_one(&mut self, s: (i32, i32)) -> bool {
        match self {
            Spans::One(first) => *first == s,
            Spans::Many(v) => {
                if let Some(k) = v.iter().position(|&x| x == s) {
                    v.swap_remove(k);
                }
                if v.is_empty() {
                    return true;
                }
                if v.len() == 1 {
                    if let Some(&only) = v.first() {
                        *self = Spans::One(only);
                    }
                }
                false
            }
        }
    }
}

/// NPC 身高（lift 單位）：與物件的 z 範圍重疊才算擋住。
const NPC_HEIGHT: i32 = 3;

#[derive(Clone)]
pub struct Collision {
    /// 有阻擋物的 tile（打包 `tile_key(x, y)`）→ 其 z 範圍 `[z0, z1)` 列表。
    solid: SolidMap,
    /// 地形 tile 是否阻擋（solid 或 water），每格一個 bit：索引 `y * TILES_PER_SIDE + x`。
    terrain: Arc<[u64]>,
    /// 水面 tile（同樣的索引）：走不過去，但不擋視線。
    water: Arc<[u64]>,
}

/// 一筆尋路請求（可交給背景執行緒）。
#[derive(Debug, Clone)]
pub struct PathRequest {
    /// `WorldMap::npcs` 的索引。
    pub idx: usize,
    pub from: (u16, u16),
    pub goal: (u16, u16),
    pub z: i32,
}

/// `(x, y)`（折回地圖內）在地形位元圖裡的索引與座標。
fn cell(x: i32, y: i32) -> (usize, (u16, u16)) {
    let at = (wrap(x), wrap(y));
    (usize::from(at.1) * TILES_PER_SIDE + usize::from(at.0), at)
}

impl Collision {
    /// 什麼都不擋的空地（測試用）。
    #[cfg(test)]
    pub(crate) fn open() -> Self {
        let bits: Arc<[u64]> = vec![0; TILES_PER_SIDE * TILES_PER_SIDE / 64].into();
        Self { solid: SolidMap::default(), terrain: bits.clone(), water: bits }
    }

    /// `(x, y)` 在高度 `[z0, z1)` 之間有沒有擋路的物件（不含地形）。
    pub fn object_within(&self, x: i32, y: i32, z0: i32, z1: i32) -> bool {
        self.solid.get(&tile_key(wrap(x), wrap(y))).is_some_and(|v| v.as_slice().iter().any(|&(a, b)| a < z1 && b > z0))
    }

    /// 物件搬動後就地更新（不必整張重建）。
    pub fn move_objects(&mut self, from: &[crate::map::FixedObject], to: &[crate::map::FixedObject], infos: &ShapeInfos) {
        for (list, add) in [(from, false), (to, true)] {
            for o in list {
                let i = infos.get(o.shape);
                if o.kind == ObjKind::Npc || !i.solid || i.door || i.class == crate::barge::CLASS {
                    continue;
                }
                let (xs, ys, zs) = infos.dims(o.shape, o.frame);
                let span = (o.tz as i32, o.tz as i32 + zs.max(1));
                for dy in 0..ys.max(1) {
                    for dx in 0..xs.max(1) {
                        let key = tile_key(wrap(o.tx as i32 - dx), wrap(o.ty as i32 - dy));
                        if add {
                            self.solid.entry(key).and_modify(|v| v.push(span)).or_insert(Spans::One(span));
                        } else if let std::collections::hash_map::Entry::Occupied(mut e) = self.solid.entry(key) {
                            if e.get_mut().remove_one(span) {
                                e.remove();
                            }
                        }
                    }
                }
            }
        }
    }

    fn build_solid(map: &WorldMap, infos: &ShapeInfos) -> SolidMap {
        let mut solid = SolidMap::with_capacity_and_hasher(262_144, BuildHasherDefault::default());
        for list in &map.objects {
            for o in list {
                if o.kind == ObjKind::Npc {
                    continue;
                }
                let i = infos.get(o.shape);
                if !i.solid || i.door || i.class == crate::barge::CLASS {
                    continue;
                }
                let (xs, ys, zs) = infos.dims(o.shape, o.frame);
                let span = (o.tz as i32, o.tz as i32 + zs.max(1));
                // 物件佔據的 tile 往 -x、-y 方向延伸（與繪製一致）。
                for dy in 0..ys.max(1) {
                    for dx in 0..xs.max(1) {
                        let key = tile_key(wrap(o.tx as i32 - dx), wrap(o.ty as i32 - dy));
                        solid.entry(key).and_modify(|v| v.push(span)).or_insert(Spans::One(span));
                    }
                }
            }
        }
        solid
    }

    /// 沿用既有的地形與水面位元圖（地形在執行期不變），只重建物件阻擋表。
    pub fn rebuild_solid(&self, map: &WorldMap, infos: &ShapeInfos) -> Self {
        Self { solid: Self::build_solid(map, infos), terrain: self.terrain.clone(), water: self.water.clone() }
    }

    pub fn build(map: &WorldMap, infos: &ShapeInfos) -> Self {
        let side = TILES_PER_SIDE;
        let words = (side * side).div_ceil(64);
        let (solid, terrain, water) = std::thread::scope(|s| {
            let solid_task = s.spawn(|| Self::build_solid(map, infos));
            let mut terrain = vec![0u64; words];
            let mut water = vec![0u64; words];
            for y in 0..side {
                for x in 0..side {
                    if let Some(t) = map.tile(x, y) {
                        let i = infos.get(t.shape);
                        if i.solid || i.water {
                            let k = y * side + x;
                            terrain[k / 64] |= 1 << (k % 64);
                            if i.water {
                                water[k / 64] |= 1 << (k % 64);
                            }
                        }
                    }
                }
            }
            let solid = solid_task.join().unwrap_or_else(|_| Self::build_solid(map, infos));
            (solid, terrain, water)
        });
        Self { solid, terrain: terrain.into(), water: water.into() }
    }

    /// 兩點之間的直線（不含兩端）看不看得過去；遠程攻擊用。牆和物件擋、水面不擋，
    /// `closed` 另外指出擋視線的格子（關著的門不在 `solid` 裡）。
    pub fn clear_line(&self, from: (i32, i32), to: (i32, i32), z: i32, closed: &dyn Fn(i32, i32) -> bool) -> bool {
        let (dx, dy) = (delta(from.0, to.0), delta(from.1, to.1));
        let n = dx.abs().max(dy.abs());
        (1..n).all(|i| {
            let (x, y) = (from.0 + (dx * i * 2 + n).div_euclid(2 * n), from.1 + (dy * i * 2 + n).div_euclid(2 * n));
            !closed(wrap(x).into(), wrap(y).into()) && !self.blocks_sight(x, y, z)
        })
    }

    /// 擋視線的是高到胸口（`z + 2`）以上的物件，以及不是水面的阻擋地形；矮桌、椅子看得過去。
    fn blocks_sight(&self, x: i32, y: i32, z: i32) -> bool {
        let (k, at) = cell(x, y);
        let ground = z == 0 && (self.terrain[k / 64] & !self.water[k / 64]) >> (k % 64) & 1 != 0;
        ground || self.solid.get(&tile_key(at.0, at.1)).is_some_and(|v| v.as_slice().iter().any(|&(a, b)| a < z + NPC_HEIGHT && b > z + 2))
    }

    /// `(x, y)` 在高度 `z` 是否被擋住。
    pub fn blocked(&self, x: i32, y: i32, z: i32) -> bool {
        let (k, at) = cell(x, y);
        if z == 0 && self.terrain[k / 64] >> (k % 64) & 1 != 0 {
            return true;
        }
        self.solid.get(&tile_key(at.0, at.1)).is_some_and(|v| v.as_slice().iter().any(|&(a, b)| a < z + NPC_HEIGHT && b > z))
    }

    /// 空無一物的平地（測試用）。
    pub fn empty() -> Self {
        let words = (TILES_PER_SIDE * TILES_PER_SIDE).div_ceil(64);
        let bits: Arc<[u64]> = vec![0; words].into();
        Self { solid: SolidMap::default(), terrain: bits.clone(), water: bits }
    }

    /// 放一個 `[z0, z1)` 的擋路物（測試用）。
    #[cfg(test)]
    pub(crate) fn add_solid(&mut self, x: u16, y: u16, z0: i32, z1: i32) {
        let span = (z0, z1);
        self.solid.entry(tile_key(x, y)).and_modify(|v| v.push(span)).or_insert(Spans::One(span));
    }

    /// 把 `(x, y)` 設成水面（測試用）。
    #[cfg(test)]
    pub(crate) fn add_water(&mut self, x: usize, y: usize) {
        let k = y * TILES_PER_SIDE + x;
        let mut water = self.water.to_vec();
        let mut terrain = self.terrain.to_vec();
        water[k / 64] |= 1 << (k % 64);
        terrain[k / 64] |= 1 << (k % 64);
        self.water = water.into();
        self.terrain = terrain.into();
    }

    /// `(x, y)` 是不是水面地形。
    pub fn is_water(&self, x: i32, y: i32) -> bool {
        let (k, _) = cell(x, y);
        self.water[k / 64] >> (k % 64) & 1 != 0
    }

    /// 佔地 `size = (x, y, z)` 的東西能不能放在 `at`（佔地往 -x、-y 延伸）：不和東西重疊，而且腳下有支撐。
    /// 照 Exult `is_not_blocked`：任何地形移動方式都算，所以水面不擋。
    pub fn fits(&self, size: (i32, i32, i32), at: (i32, i32, i32)) -> bool {
        let ((xs, ys, zs), (tx, ty, z)) = (size, at);
        let mut supported = z == 0;
        for y in ty - ys.max(1) + 1..=ty {
            for x in tx - xs.max(1) + 1..=tx {
                let (k, _) = cell(x, y);
                if z == 0 && (self.terrain[k / 64] & !self.water[k / 64]) >> (k % 64) & 1 != 0 {
                    return false;
                }
                let iv = self.intervals(x, y);
                if iv.iter().any(|&(a, b)| a < z + zs.max(1) && b > z) {
                    return false;
                }
                supported |= iv.iter().any(|&(_, b)| b == z);
            }
        }
        supported
    }

    /// 在 `lift` 放下佔地 `size` 的東西會停在哪個高度：往下最多掉 5 格找支撐
    /// （Exult `Game_window::drop_at_lift`）；中途卡到東西或沒有支撐回傳 `None`。
    pub fn drop_lift(&self, size: (i32, i32, i32), (x, y): (i32, i32), lift: i32) -> Option<i32> {
        for z in (lift.saturating_sub(5).max(0)..=lift).rev() {
            if self.fits(size, (x, y, z)) {
                return Some(z);
            }
            let (xs, ys, zs) = size;
            let overlaps = (y - ys.max(1) + 1..=y).any(|y| (x - xs.max(1) + 1..=x).any(|x| self.intervals(x, y).iter().any(|&(a, b)| a < z + zs.max(1) && b > z)));
            if overlaps {
                return None;
            }
        }
        None
    }

    /// 站在 `from` 的人伸手拿不拿得到佔地 `size`、位在 `at` 的東西（Exult `Fast_pathfinder_client::is_grabable`
    /// 的簡化版）：相鄰一定拿得到；`max` 格以內要直線沒有牆或關著的門擋著（矮桌、櫃台不算），
    /// 或是繞一小段路就走得到旁邊。
    /// `max` 是最遠幾格。
    pub fn can_reach(&self, from: (i32, i32, i32), size: (i32, i32, i32), at: (i32, i32, i32), max: i32, closed: &dyn Fn(i32, i32) -> bool) -> bool {
        if (from.2 - at.2).abs() > 5 {
            return false;
        }
        // 佔地裡離自己最近的那一格（佔地往 -x、-y 延伸）。
        let near = |p: i32, edge: i32, len: i32| edge + delta(edge, p).clamp(1 - len.max(1), 0);
        let (tx, ty) = (near(from.0, at.0, size.0), near(from.1, at.1, size.1));
        let d = delta(from.0, tx).abs().max(delta(from.1, ty).abs());
        // 目標自己佔的格子（雙開門）不算擋住。
        let own = |x: i32, y: i32| (0..size.0.max(1)).contains(&delta(x, at.0)) && (0..size.1.max(1)).contains(&delta(y, at.1));
        let shut = |x: i32, y: i32| !own(x, y) && closed(x, y);
        // Exult 尋路的代價上限是直線距離的兩倍（至少 8 步）。
        let around = || {
            let tile = |x: i32, y: i32| (wrap(x), wrap(y));
            let path = self.search(tile(from.0, from.1), tile(tx, ty), from.2, from.2, 400, &|x, y| shut(x, y));
            path.is_some_and(|p| p.len() as i32 <= (2 * d).max(8))
        };
        d <= 1 || (d <= max && (self.clear_line((from.0, from.1), (tx, ty), from.2.max(at.2), &shut) || around()))
    }

    fn intervals(&self, x: i32, y: i32) -> &[(i32, i32)] {
        let (_, (wx, wy)) = cell(x, y);
        self.solid.get(&tile_key(wx, wy)).map_or(&[], Spans::as_slice)
    }

    /// 站在 `(x, y)`、目前高度 `lift` 的角色（身高 `height`）走上這格後的新高度；擋住回傳 `None`。
    /// 照 Exult 的 `Chunk_cache::is_blocked`：可以往上踏 1 階（樓梯、平台）、往下掉最多 1 階。
    pub fn lift_at(&self, x: i32, y: i32, lift: i32, height: i32) -> Option<i32> {
        let iv = self.intervals(x, y);
        let blocked_at = |l: i32| iv.iter().any(|&(a, b)| a <= l && l < b);
        // 高度 >= l 的最低被擋位置。
        let lowest_ge = |l: i32| iv.iter().filter(|&&(_, b)| b > l).map(|&(a, _)| a.max(l)).min();
        // 高度 < l 的最高被擋位置，沒有回傳 -1。
        let highest_lt = |l: i32| iv.iter().filter(|&&(a, _)| a < l).map(|&(_, b)| (b - 1).min(l - 1)).max().unwrap_or(-1);
        let max_lift = (lift + 1).min(255);
        let mut nl = lift;
        let mut found = false;
        while nl <= max_lift {
            if !blocked_at(nl) && lowest_ge(nl).is_none_or(|h| h >= nl + height) {
                found = true;
                break;
            }
            nl += 1;
        }
        if !found {
            nl = highest_lt(lift) + 1;
            if nl >= lift {
                return None;
            }
            if lowest_ge(nl).is_some_and(|h| h < nl + height) {
                return None;
            }
        }
        if nl <= lift {
            nl = highest_lt(lift) + 1;
            if lift - nl > 1 {
                return None;
            }
            if lowest_ge(nl).is_some_and(|h| h < nl + height) {
                return None;
            }
        }
        if nl == 0 {
            let (k, _) = cell(x, y);
            if self.terrain[k / 64] >> (k % 64) & 1 != 0 {
                return None;
            }
        }
        Some(nl)
    }

    /// 頭上有東西（屋頂、樓板）時，回傳它的最低高度；用來決定要隱藏哪些樓層。
    /// 照 Exult 的 `Map_chunk::is_roof`：從高於站立處 4 的位置往上找最低的被擋位置。
    pub fn ceiling(&self, x: i32, y: i32, lift: i32) -> Option<i32> {
        let from = lift + 4;
        self.intervals(x, y).iter().filter(|&&(_, b)| b > from).map(|&(a, _)| a.max(from)).min()
    }

    /// A* 找路（八方向，不穿越斜角）。起點與終點本身即使被擋也允許（坐椅子、躺床）。
    /// 途中可以照 [`Self::lift_at`] 一階一階上下；終點要和起點在同一層樓。
    /// 最多展開 `budget` 個節點；找不到回傳 `None`。路徑不含起點。
    pub fn find_path(&self, from: (u16, u16), to: (u16, u16), z: i32, budget: usize) -> Option<Vec<(u16, u16)>> {
        self.find_path_to(from, to, z, z, budget)
    }

    /// 同 [`Self::find_path`]，但終點在 `goal_z` 那一層（經樓梯換樓層）。
    pub fn find_path_to(&self, from: (u16, u16), to: (u16, u16), z: i32, goal_z: i32, budget: usize) -> Option<Vec<(u16, u16)>> {
        self.search(from, to, z, goal_z, budget, &|_, _| false)
    }

    /// 同 [`Self::find_path_to`]，但不走 `avoid` 裡的格子（終點除外）。
    pub fn find_path_avoiding(&self, from: (u16, u16), to: (u16, u16), z: i32, goal_z: i32, budget: usize, avoid: &HashSet<(u16, u16)>) -> Option<Vec<(u16, u16)>> {
        self.search(from, to, z, goal_z, budget, &|x, y| avoid.contains(&(x as u16, y as u16)))
    }

    /// 高度 `lift` 上有沒有可以站的地板：地面，或腳下正好是某個東西的頂面，而且頭上淨空。
    pub fn floor_at(&self, x: i32, y: i32, lift: i32) -> bool {
        if lift == 0 {
            return !self.blocked(x, y, 0);
        }
        let iv = self.intervals(x, y);
        iv.iter().any(|&(_, b)| b == lift) && !iv.iter().any(|&(a, b)| a < lift + NPC_HEIGHT && b > lift)
    }

    /// 畫面上世界像素 `(wx, wy)` 那一點看得到的最上層地板（高度不超過 `top`）。
    /// 高處畫在左上方，每階 4 像素。回傳 tile 與高度。
    pub fn floor_under(&self, wx: i32, wy: i32, top: i32) -> Option<(i32, i32, i32)> {
        (0..=top).rev().map(|l| ((wx + 4 * l).div_euclid(8), (wy + 4 * l).div_euclid(8), l)).find(|&(x, y, l)| self.floor_at(x, y, l))
    }

    fn search(&self, from: (u16, u16), to: (u16, u16), z: i32, goal_z: i32, budget: usize, avoid: &dyn Fn(i32, i32) -> bool) -> Option<Vec<(u16, u16)>> {
        /// 走一格的代價；換高度多一點，免得為了抄近路爬到矮東西上。
        const STEP: i32 = 10;
        /// 斜走稍貴一點：步數一樣時走直線，不會先斜向一邊再斜回來。
        const SLANT: i32 = 1;
        const CLIMB: i32 = 3;
        let floor = goal_z.div_euclid(5);
        if from == to && z.div_euclid(5) == floor {
            return Some(Vec::new());
        }
        // 搜尋時用不折返的座標（終點取離起點最近的那一個），輸出路徑時才折回來。
        let start = (from.0 as i32, from.1 as i32, z);
        let goal = (start.0 + delta(start.0, to.0.into()), start.1 + delta(start.1, to.1.into()));
        let h = |p: (i32, i32, i32)| STEP * (p.0 - goal.0).abs().max((p.1 - goal.1).abs());
        let mut open = BinaryHeap::new();
        let mut g: HashMap<(i32, i32, i32), i32> = HashMap::new();
        let mut came: HashMap<(i32, i32, i32), (i32, i32, i32)> = HashMap::new();
        g.insert(start, 0);
        open.push(Reverse((h(start), 0, start)));
        let mut expanded = 0;
        while let Some(Reverse((_, cost, cur))) = open.pop() {
            if (cur.0, cur.1) == goal && cur.2.div_euclid(5) == floor {
                let mut path = vec![(wrap(cur.0), wrap(cur.1))];
                let mut c = cur;
                while let Some(&p) = came.get(&c) {
                    if p == start {
                        break;
                    }
                    path.push((wrap(p.0), wrap(p.1)));
                    c = p;
                }
                path.reverse();
                return Some(path);
            }
            if g.get(&cur).is_some_and(|&best| cost > best) {
                continue;
            }
            expanded += 1;
            if expanded > budget {
                return None;
            }
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let (x, y) = (cur.0 + dx, cur.1 + dy);
                let shunned = |x: i32, y: i32| avoid(wrap(x).into(), wrap(y).into());
                if (x, y) != goal && shunned(x, y) {
                    continue;
                }
                // 終點被擋著（椅子、床）時維持原高度踏上去。
                let Some(lift) = self.lift_at(x, y, cur.2, NPC_HEIGHT).or(((x, y) == goal).then_some(cur.2)) else { continue };
                // 斜走時兩側也要能過（走路時會檢查，避開的格子同樣不能擦過）。
                let side = |x: i32, y: i32| !shunned(x, y) && self.lift_at(x, y, cur.2, NPC_HEIGHT).is_some();
                if dx != 0 && dy != 0 && !(side(cur.0 + dx, cur.1) && side(cur.0, cur.1 + dy)) {
                    continue;
                }
                let n = (x, y, lift);
                let nc = cost + STEP + if lift == cur.2 { 0 } else { CLIMB } + if dx != 0 && dy != 0 { SLANT } else { 0 };
                if g.get(&n).is_none_or(|&old| nc < old) {
                    g.insert(n, nc);
                    came.insert(n, cur);
                    open.push(Reverse((nc + h(n), nc, n)));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;

    #[test]
    fn wall_blocks_the_line() {
        let mut col = Collision::empty();
        let open = |_: i32, _: i32| false;
        assert!(col.clear_line((10, 10), (16, 13), 0, &open));
        col.add_solid(13, 12, 0, 5);
        col.add_solid(13, 11, 0, 5);
        assert!(!col.clear_line((10, 10), (16, 13), 0, &open));
        assert!(!col.clear_line((16, 13), (10, 10), 0, &open));
        // 兩端自己佔的格子不算。
        col.solid.clear();
        col.add_solid(10, 10, 0, 5);
        col.add_solid(16, 13, 0, 5);
        assert!(col.clear_line((10, 10), (16, 13), 0, &open));
        // 水面走不過去但看得過去；關著的門擋視線。
        col.add_water(13, 12);
        assert!(col.blocked(13, 12, 0) && col.clear_line((10, 10), (16, 13), 0, &open));
        // 高度 2 的桌子看得過去。
        col.add_solid(13, 12, 0, 2);
        col.add_solid(13, 11, 0, 2);
        assert!(col.clear_line((10, 10), (16, 13), 0, &open));
        assert!(!col.clear_line((10, 10), (16, 13), 0, &|x, y| (x, y) == (13, 12) || (x, y) == (13, 11)));
    }

    #[test]
    fn paths_go_around_avoided_tiles() {
        let col = Collision::empty();
        // 直線上擋一排，終點即使在清單裡也到得了。
        let avoid: HashSet<(u16, u16)> = (18..=22).map(|y| (12, y)).chain([(15, 20)]).collect();
        let path = col.find_path_avoiding((10, 20), (15, 20), 0, 0, 4_000, &avoid).unwrap();
        assert_eq!(path.last(), Some(&(15, 20)));
        assert!(path.iter().take(path.len() - 1).all(|p| !avoid.contains(p)));
        // 斜走不擦過避開的格子：右邊那格被避開，就不能斜著走到右下。
        let corner: HashSet<(u16, u16)> = [(11, 20)].into();
        assert_eq!(col.find_path_avoiding((10, 20), (11, 21), 0, 0, 4_000, &corner).unwrap(), vec![(10, 21), (11, 21)]);
    }

    #[test]
    fn paths_climb_steps_and_report_floors() {
        let mut col = Collision::empty();
        // 東邊是一片高 1 的台座（x >= 20）。
        for x in 20..30u16 {
            for y in 0..40u16 {
                col.solid.insert(tile_key(x, y), Spans::One((0, 1)));
            }
        }
        let path = col.find_path((10, 20), (25, 20), 0, 4_000).unwrap();
        assert_eq!(path.last(), Some(&(25, 20)));
        // 高 3 的台座一步上不去。
        for x in 20..30u16 {
            for y in 0..40u16 {
                col.solid.insert(tile_key(x, y), Spans::One((0, 3)));
            }
        }
        assert!(col.find_path((10, 20), (25, 20), 0, 4_000).is_none());
        // 中間加階梯就上得去。
        col.solid.insert(tile_key(19, 20), Spans::One((0, 1)));
        col.solid.insert(tile_key(20, 20), Spans::One((0, 2)));
        assert!(col.find_path((10, 20), (25, 20), 0, 4_000).is_some());
        // 目標在二樓時，只有走到那一層才算。
        assert!(col.find_path_to((10, 20), (25, 20), 0, 5, 4_000).is_none());
    }
}

#[cfg(test)]
mod floor_tests {
    use super::*;

    #[test]
    fn clicks_pick_the_floor_that_is_drawn_there() {
        let mut col = Collision::open();
        // 二樓地板：佔高度 4，站上去是 5。
        col.add_solid(20, 20, 4, 5);
        assert!(col.floor_at(20, 20, 5) && !col.floor_at(20, 20, 4));
        // 地板畫在左上方 5 × 4 像素。
        let (wx, wy) = (20 * 8 - 20, 20 * 8 - 20);
        assert_eq!(col.floor_under(wx, wy, 15), Some((20, 20, 5)));
        // 樓層被藏起來（在屋裡）時看到的是地面。
        assert_eq!(col.floor_under(wx, wy, 4).map(|f| f.2), Some(0));
        // 旁邊沒有地板的地方是地面。
        assert_eq!(col.floor_under(400, 400, 15), Some((50, 50, 0)));
    }
}

#[cfg(test)]
mod straight_path_tests {
    use super::*;

    #[test]
    fn paths_do_not_weave() {
        let col = Collision::open();
        let north = col.find_path((100, 100), (100, 88), 0, 20_000).unwrap_or_default();
        assert_eq!(north.len(), 12);
        assert!(north.iter().all(|p| p.0 == 100), "{north:?}");
        // 要偏一邊時，x 只往那一邊走，不來回。
        let slant = col.find_path((100, 100), (106, 88), 0, 20_000).unwrap_or_default();
        assert_eq!(slant.len(), 12);
        assert!(slant.windows(2).all(|w| w[1].0 >= w[0].0), "{slant:?}");
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::*;

    #[test]
    fn paths_and_sight_cross_the_seam() {
        let mut col = Collision::empty();
        assert_eq!(col.find_path((3070, 100), (2, 100), 0, 100), Some(vec![(3071, 100), (0, 100), (1, 100), (2, 100)]));
        assert_eq!(col.find_path((100, 3071), (100, 1), 0, 100).map(|p| p.len()), Some(2));
        assert!(col.clear_line((3070, 100), (2, 100), 0, &|_, _| false));
        col.add_solid(3071, 100, 0, 10);
        assert_eq!(col.lift_at(-1, 100, 0, 3), col.lift_at(3071, 100, 0, 3));
        assert!(col.blocked(-1, 100, 0) && !col.clear_line((3070, 100), (2, 100), 0, &|_, _| false));
    }

    #[test]
    fn walls_block_reaching_but_low_counters_do_not() {
        let open = |_: i32, _: i32| false;
        let mut c = Collision::empty();
        let from = (10, 10, 0);
        assert!(c.can_reach(from, (1, 1, 1), (15, 10, 0), 5, &open));
        assert!(!c.can_reach(from, (1, 1, 1), (16, 10, 0), 5, &open), "超過距離");
        assert!(!c.can_reach(from, (1, 1, 1), (11, 10, 6), 5, &open), "別層樓");
        c.add_solid(12, 10, 0, 2);
        assert!(c.can_reach(from, (1, 1, 1), (14, 10, 0), 5, &open), "矮櫃台");
        c.add_solid(12, 10, 0, 5);
        assert!(c.can_reach(from, (1, 1, 1), (14, 10, 0), 5, &open), "繞得過去的柱子");
        (0..=20).for_each(|y| c.add_solid(12, y, 0, 5));
        assert!(!c.can_reach(from, (1, 1, 1), (14, 10, 0), 5, &open), "牆");
        assert!(c.can_reach(from, (4, 1, 1), (14, 10, 0), 5, &open), "大東西伸過來的那一端相鄰");
    }

    #[test]
    fn dropped_things_fall_onto_their_support() {
        let mut c = Collision::empty();
        c.add_solid(10, 10, 0, 2);
        assert_eq!(c.drop_lift((1, 1, 1), (10, 10), 2), Some(2), "桌面");
        assert_eq!(c.drop_lift((1, 1, 1), (10, 10), 4), Some(2), "掉下來");
        assert_eq!(c.drop_lift((1, 1, 1), (10, 10), 0), None, "卡在桌子裡");
        assert_eq!(c.drop_lift((1, 1, 1), (11, 10), 3), Some(0));
    }
}
