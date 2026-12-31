//! 船、馬車、飛毯（Exult `Barge_object`）：本身不畫出來，只記涵蓋範圍與方向。
//! 零件是世界裡的一般物件；移動時把範圍內的東西和人一起搬。

use crate::map::{FixedObject, ObjKind, ShapeInfos, WorldMap, CHUNKS_PER_SIDE};
use crate::walk::Collision;

/// 座椅（兩款遊戲同一個 shape）：影格低 2 位元是面向。
pub const SEAT: u16 = 292;
/// 蛇島的冰筏不轉向。
const ICE_RAFT: u16 = 504;

/// 船本體的 shape 類別（黑門、蛇島都只有 961）。
pub const CLASS: u8 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Barge {
    /// 右下角的 tile（和物件座標相同）與高度。
    pub pos: (u16, u16, u8),
    pub xtiles: u8,
    pub ytiles: u8,
    /// 0 北、1 東、2 南、3 西。
    pub dir: u8,
    /// 行進中：滑鼠控制的是它。
    pub moving: bool,
}

impl Barge {
    /// 涵蓋範圍 `(x0, y0, x1, y1)`（含端點）。
    pub fn footprint(&self) -> (i32, i32, i32, i32) {
        let (x, y) = (self.pos.0 as i32, self.pos.1 as i32);
        (x - self.xtiles as i32 + 1, y - self.ytiles as i32 + 1, x, y)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        let (x0, y0, x1, y1) = self.footprint();
        (x0..=x1).contains(&crate::map::unwrap_near(x, (x0 + x1) / 2)) && (y0..=y1).contains(&crate::map::unwrap_near(y, (y0 + y1) / 2))
    }

    fn center(&self) -> (i32, i32) {
        (self.pos.0 as i32 - self.xtiles as i32 / 2, self.pos.1 as i32 - self.ytiles as i32 / 2)
    }
}

/// `(x, y, z)` 所在的船：取它底下最高的那艘（Exult `Get_barge`）。
pub fn barge_at(barges: &[Barge], (x, y, z): (i32, i32, i32)) -> Option<usize> {
    let inside = |b: &(usize, &Barge)| b.1.contains(x, y);
    let under = barges.iter().enumerate().filter(inside).filter(|(_, b)| b.pos.2 as i32 <= z).max_by_key(|(_, b)| b.pos.2);
    under.or_else(|| barges.iter().enumerate().find(inside)).map(|(i, _)| i)
}

/// 右轉 `quads` 個 90 度後的影格（Exult `get_rotated_frame`）。
pub fn rotated_frame(shape: u16, frame: u8, barge_part: bool, quads: u8) -> u8 {
    let q = quads % 4;
    if q == 0 {
        return frame;
    }
    if shape == SEAT {
        let dir = frame % 4;
        return frame - dir + (dir + q) % 4;
    }
    if !barge_part {
        // 鏡射（第 32 位元 = 水平翻轉）。
        return frame ^ ((q % 2) << 5);
    }
    let flipped = frame & 32 != 0;
    match q {
        1 => (frame ^ 32) ^ if flipped { 3 } else { 1 },
        2 => frame ^ 2,
        _ => (frame ^ 32) ^ if flipped { 1 } else { 3 },
    }
}

/// 搬動前後的物件（更新碰撞表用）。
#[derive(Debug, Default)]
pub struct Moved {
    pub from: Vec<FixedObject>,
    pub to: Vec<FixedObject>,
}

fn chunk_of(o: &FixedObject) -> usize {
    (o.ty as usize / 16).min(CHUNKS_PER_SIDE - 1) * CHUNKS_PER_SIDE + (o.tx as usize / 16).min(CHUNKS_PER_SIDE - 1)
}

impl WorldMap {
    /// 目前正在行進的船。
    pub fn moving_barge(&self) -> Option<usize> {
        self.barges.iter().position(|b| b.moving)
    }

    /// 船上的物件 `(chunk, 序號)`（Exult `gather`）：範圍內、在甲板高度附近的。
    fn aboard(&self, i: usize, infos: &ShapeInfos) -> Vec<(usize, usize)> {
        let Some(b) = self.barges.get(i) else { return Vec::new() };
        let (x0, y0, x1, y1) = b.footprint();
        let lift = b.pos.2 as i32;
        let side = CHUNKS_PER_SIDE as i32;
        let chunk = |v: i32| v.div_euclid(16);
        let mut out = Vec::new();
        for cy in chunk(y0)..=chunk(y1) {
            for cx in chunk(x0)..=chunk(x1) {
                let c = (cy.rem_euclid(side) * side + cx.rem_euclid(side)) as usize;
                for (k, o) in self.objects[c].iter().enumerate() {
                    let info = infos.get(o.shape);
                    let z = o.tz as i32;
                    if o.kind == ObjKind::Npc || info.class == CLASS || info.class == 7 || !b.contains(o.tx as i32, o.ty as i32) {
                        continue;
                    }
                    if z + info.height as i32 > lift && ((info.barge_part && z >= lift - 1) || (z >= lift && z < lift + 5)) {
                        out.push((c, k));
                    }
                }
            }
        }
        out
    }

    /// 這次要搬的東西。行進中只在開始時蒐集一次（Exult 同樣如此），才不會把路過的東西帶走。
    fn members(&self, i: usize, infos: &ShapeInfos) -> Vec<(usize, usize)> {
        let moving = self.barges.get(i).is_some_and(|b| b.moving);
        let Some((_, cargo)) = self.cargo.as_ref().filter(|c| moving && c.0 == i) else { return self.aboard(i, infos) };
        let mut out: Vec<(usize, usize)> = Vec::new();
        for o in cargo {
            let c = chunk_of(o);
            // 影格可能被 usecode 換過（收帆、跳板），只比位置和 shape。
            let found = self.objects[c].iter().enumerate().position(|(k, p)| (p.tx, p.ty, p.tz, p.shape) == (o.tx, o.ty, o.tz, o.shape) && !out.contains(&(c, k)));
            out.extend(found.map(|k| (c, k)));
        }
        out
    }

    /// 行進中跟著船走的東西和人：平滑捲動時要和聖者一樣不動，否則船會在他腳下晃。
    pub fn rides(&self, o: &FixedObject) -> bool {
        let Some((i, cargo)) = &self.cargo else { return false };
        if o.kind == ObjKind::Npc {
            return self.barges.get(*i).is_some_and(|b| b.contains(o.tx as i32, o.ty as i32));
        }
        cargo.iter().any(|c| (c.tx, c.ty, c.tz, c.shape) == (o.tx, o.ty, o.tz, o.shape))
    }

    /// 這個座標上的角色是否正在搭航行中的船。
    pub fn rides_tile(&self, tx: i32, ty: i32) -> bool {
        let Some((i, _)) = &self.cargo else { return false };
        self.barges.get(*i).is_some_and(|b| b.contains(tx, ty))
    }

    /// 站在船上的 NPC（含聖者）。
    pub fn riders(&self, i: usize) -> Vec<usize> {
        let Some(b) = self.barges.get(i) else { return Vec::new() };
        let lift = b.pos.2 as i32;
        self.npcs
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.unused && n.shape != 0 && b.contains(n.cur.0 as i32, n.cur.1 as i32) && (n.tz as i32) >= lift - 1 && (n.tz as i32) < lift + 5)
            .map(|(k, _)| k)
            .collect()
    }

    /// 把船和上面的東西搬到新位置。`place` 把舊的 tile 座標（與物件自身大小）換成新的。
    fn relocate_barge(&mut self, i: usize, infos: &ShapeInfos, quads: u8, place: &dyn Fn(i32, i32, i32, (i32, i32)) -> (i32, i32, i32)) -> Moved {
        let mut moved = Moved::default();
        let riders = self.riders(i);
        let mut picked = self.members(i, infos);
        // 由後往前拿，序號才不會跑掉。
        picked.sort_unstable_by(|a, b| b.cmp(a));
        let clamp = crate::map::wrap;
        let mut carried = Vec::new();
        let mut spellbooks = Vec::new();
        let mut owned = Vec::new();
        for (c, k) in picked {
            let o = self.objects[c].remove(k);
            let (w, h, _) = infos.dims(o.shape, o.frame);
            let (x, y, z) = place(o.tx as i32, o.ty as i32, o.tz as i32, (w.max(1), h.max(1)));
            let frame = rotated_frame(o.shape, o.frame, infos.get(o.shape).barge_part, quads);
            let new = FixedObject { tx: clamp(x), ty: clamp(y), tz: z.clamp(0, 15) as u8, frame, ..o };
            // 甲板上的容器與法術書，內容跟著換位置。
            let (old_key, new_key) = ((o.tx, o.ty, o.tz, o.shape), (new.tx, new.ty, new.tz, new.shape));
            if let Some(items) = self.contents.remove(&old_key) {
                carried.push((new_key, items));
            }
            if let Some(book) = self.books.remove(&old_key) {
                spellbooks.push((new_key, book));
            }
            if self.owned.remove(&old_key) {
                owned.push(new_key);
            }
            moved.from.push(o);
            moved.to.push(new);
        }
        for &o in &moved.to {
            self.objects[chunk_of(&o)].push(o);
        }
        self.cargo = self.barges.get(i).is_some_and(|b| b.moving).then(|| (i, moved.to.clone()));
        self.contents.extend(carried);
        self.books.extend(spellbooks);
        self.owned.extend(owned);
        for k in riders {
            let n = &mut self.npcs[k];
            let (x, y, z) = place(n.cur.0 as i32, n.cur.1 as i32, n.tz as i32, (1, 1));
            n.cur = (clamp(x), clamp(y));
            n.tz = z.clamp(0, 15) as u8;
            n.path.clear();
            n.path_goal = None;
            n.draw = None;
        }
        // 船本體。
        let Some(&b) = self.barges.get(i) else { return moved };
        let (x, y, z) = place(b.pos.0 as i32, b.pos.1 as i32, b.pos.2 as i32, (b.xtiles as i32, b.ytiles as i32));
        let new = (clamp(x), clamp(y), z.clamp(0, 15) as u8);
        let old = chunk_of(&FixedObject { kind: ObjKind::Loose, tx: b.pos.0, ty: b.pos.1, tz: b.pos.2, shape: 0, frame: 0, quality: 0, temporary: false });
        if let Some(k) = self.objects[old].iter().position(|o| (o.tx, o.ty, o.tz) == b.pos && infos.get(o.shape).class == CLASS) {
            let o = self.objects[old].remove(k);
            let o = FixedObject { tx: new.0, ty: new.1, tz: new.2, ..o };
            self.objects[chunk_of(&o)].push(o);
        }
        if let Some(b) = self.barges.get_mut(i) {
            b.pos = new;
            if quads % 2 == 1 {
                std::mem::swap(&mut b.xtiles, &mut b.ytiles);
            }
            b.dir = (b.dir + quads) % 4;
        }
        self.sync_npc_objects();
        moved
    }

    /// 新範圍裡原本不屬於船的格子能不能過去。
    fn barge_fits(&self, i: usize, to: &Barge, col: &Collision) -> bool {
        let Some(b) = self.barges.get(i) else { return false };
        let lift = b.pos.2 as i32;
        let (cx, cy) = b.center();
        let boat = lift == 0 && col.is_water(cx, cy);
        let (x0, y0, x1, y1) = to.footprint();
        (y0..=y1).all(|y| {
            (x0..=x1).all(|x| {
                if b.contains(x, y) {
                    true
                } else if lift > 0 {
                    !col.object_within(x, y, lift, lift + 4)
                } else if boat {
                    col.is_water(x, y) && !col.object_within(x, y, 0, 4)
                } else {
                    !col.is_water(x, y) && !col.blocked(x, y, 0)
                }
            })
        })
    }

    /// 轉向後新增的格子（新範圍扣掉舊範圍）有沒有擋路物件。Exult `okay_to_rotate` 用「走或游」都算的移動方式，水面、地形不擋，只看物件。
    fn rotation_clear(&self, i: usize, to: &Barge, col: &Collision) -> bool {
        let Some(b) = self.barges.get(i) else { return false };
        let lift = b.pos.2 as i32;
        let (x0, y0, x1, y1) = to.footprint();
        (y0..=y1).all(|y| (x0..=x1).all(|x| b.contains(x, y) || !col.object_within(x, y, lift, lift + 4)))
    }

    /// 往 `(dx, dy)` 走一格；被擋住回 `None`。
    pub fn step_barge(&mut self, i: usize, (dx, dy): (i32, i32), col: &Collision, infos: &ShapeInfos) -> Option<Moved> {
        let b = *self.barges.get(i)?;
        let to = Barge { pos: (crate::map::wrap(b.pos.0 as i32 + dx), crate::map::wrap(b.pos.1 as i32 + dy), b.pos.2), ..b };
        if !self.barge_fits(i, &to, col) {
            return None;
        }
        Some(self.relocate_barge(i, infos, 0, &|x, y, z, _| (x + dx, y + dy, z)))
    }

    /// 升降（飛毯）。
    pub fn lift_barge(&mut self, i: usize, dz: i32, infos: &ShapeInfos) -> Moved {
        self.relocate_barge(i, infos, 0, &|x, y, z, _| (x, y, z + dz))
    }

    /// 繞中心轉到面向 `dir`（0 北、1 東、2 南、3 西）；轉不過去回 `None`。
    pub fn turn_barge(&mut self, i: usize, dir: u8, col: &Collision, infos: &ShapeInfos) -> Option<Moved> {
        let b = *self.barges.get(i)?;
        let quads = (4 + dir % 4 - b.dir % 4) % 4;
        if quads == 0 || self.aboard(i, infos).iter().any(|&(c, k)| self.objects[c][k].shape == ICE_RAFT) {
            return None;
        }
        let (cx, cy) = b.center();
        let place = move |x: i32, y: i32, z: i32, (w, h): (i32, i32)| {
            let (rx, ry) = (crate::map::delta(cx, x), crate::map::delta(y, cy));
            // 熱點在右下角：轉完後要換成原本另一個角（配合 `center()` 的取整，與 Exult 一致）。
            match quads {
                1 => (cx + ry + h, cy + rx, z),
                2 => (cx - rx + w, cy + ry + h, z),
                _ => (cx - ry, cy - rx + w, z),
            }
        };
        let (x, y, _) = place(b.pos.0 as i32, b.pos.1 as i32, 0, (b.xtiles as i32, b.ytiles as i32));
        let (xtiles, ytiles) = if quads % 2 == 1 { (b.ytiles, b.xtiles) } else { (b.xtiles, b.ytiles) };
        let to = Barge { pos: (crate::map::wrap(x), crate::map::wrap(y), b.pos.2), xtiles, ytiles, ..b };
        // Exult：轉 90 度只看新增的那幾排格子有沒有擋路物件（不分水陸，也不准升降）；轉 180 度（`turn_around`）完全不檢查。
        if quads != 2 && !self.rotation_clear(i, &to, col) {
            return None;
        }
        Some(self.relocate_barge(i, infos, quads, &place))
    }

    /// 全隊（聖者與隊友）都在這艘船上。
    pub fn party_aboard(&self, i: usize) -> bool {
        let Some(b) = self.barges.get(i) else { return false };
        self.npcs.iter().enumerate().filter(|(k, n)| (*k == 0 || n.follow) && !n.unused).all(|(_, n)| b.contains(n.cur.0 as i32, n.cur.1 as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_turn_full_circle() {
        for (shape, part) in [(SEAT, true), (840, true), (500, false)] {
            for frame in [0u8, 1, 5, 33, 34] {
                let turned = (0..4).fold(frame, |f, _| rotated_frame(shape, f, part, 1));
                assert_eq!(turned, frame, "{shape} {frame}");
                assert_eq!(rotated_frame(shape, rotated_frame(shape, frame, part, 1), part, 3), frame);
            }
        }
    }

    #[test]
    fn barge_under_a_point() {
        let b = |z| Barge { pos: (20, 20, z), xtiles: 6, ytiles: 4, dir: 0, moving: false };
        let list = [b(0), b(5)];
        assert_eq!(barge_at(&list, (15, 17, 0)), Some(0));
        assert_eq!(barge_at(&list, (20, 20, 6)), Some(1));
        assert_eq!(barge_at(&list, (14, 17, 0)), None);
    }

    /// 黑門地圖四周是海：船和飛毯開出去要從對面回來。
    #[test]
    fn a_barge_sails_across_the_seam() {
        let cargo = FixedObject { kind: ObjKind::Loose, tx: 3070, ty: 100, tz: 1, shape: 500, frame: 0, quality: 0, temporary: false };
        let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..WorldMap::default() };
        map.barges.push(Barge { pos: (3070, 100, 0), xtiles: 4, ytiles: 4, dir: 1, moving: true });
        map.objects[chunk_of(&cargo)].push(cargo);
        let (col, infos) = (Collision::empty(), ShapeInfos::default());
        for _ in 0..4 {
            assert!(map.step_barge(0, (1, 0), &col, &infos).is_some());
        }
        assert_eq!(map.barges[0].pos, (2, 100, 0));
        let moved = FixedObject { tx: 2, ..cargo };
        assert!(map.objects[chunk_of(&moved)].iter().any(|o| (o.tx, o.ty, o.tz, o.shape) == (2, 100, 1, 500)));
        assert!(map.barges[0].contains(3071, 100) && map.barges[0].contains(1, 100) && !map.barges[0].contains(5, 100));
    }

    #[test]
    fn cargo_and_riders_ride_only_while_sailing() {
        let deck = FixedObject { kind: ObjKind::Loose, tx: 10, ty: 10, tz: 1, shape: 500, frame: 0, quality: 0, temporary: false };
        let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..WorldMap::default() };
        map.barges.push(Barge { pos: (10, 10, 0), xtiles: 4, ytiles: 4, dir: 1, moving: true });
        map.objects[chunk_of(&deck)].push(deck);
        let rider = FixedObject { kind: ObjKind::Npc, tx: 9, ..deck };
        assert!(!map.rides(&rider), "還沒開動");
        assert!(map.step_barge(0, (1, 0), &Collision::empty(), &ShapeInfos::default()).is_some());
        assert!(map.rides(&FixedObject { tx: 11, ..deck }) && map.rides(&rider));
        assert!(!map.rides(&FixedObject { tx: 20, ..rider }));
    }

    /// Exult `okay_to_rotate`：轉 90 度只被新增格子上的擋路物件擋住，水面不擋；轉 180 度完全不檢查。
    #[test]
    fn rotation_only_cares_about_objects_and_half_turns_are_unchecked() {
        let setup = || {
            let mut map = WorldMap { objects: vec![Vec::new(); CHUNKS_PER_SIDE * CHUNKS_PER_SIDE], ..WorldMap::default() };
            map.barges.push(Barge { pos: (30, 30, 0), xtiles: 2, ytiles: 6, dir: 0, moving: true });
            map
        };
        let infos = ShapeInfos::default();
        // 新增的格子是水面：照樣能轉。
        let mut col = Collision::empty();
        for y in 20..40 {
            for x in 20..40 {
                col.add_water(x, y);
            }
        }
        assert!(setup().turn_barge(0, 1, &col, &infos).is_some());
        // 新增的格子有擋路物件：90 度轉不動，180 度照轉。
        let mut col = Collision::empty();
        for (x, y) in [(25, 27), (26, 27), (27, 27), (28, 27), (29, 27), (30, 27)] {
            col.add_solid(x, y, 0, 4);
        }
        let (mut a, mut b) = (setup(), setup());
        assert!(a.turn_barge(0, 1, &col, &infos).is_none());
        assert!(b.turn_barge(0, 2, &col, &infos).is_some());
    }
}
