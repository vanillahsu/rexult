//! 烘焙與實驗室（Exult `Bake_schedule`、`Lab_schedule` 的簡化版）：在器具之間走動、彎腰、伸手，
//! 攪坩堝、翻書、拿麵粉。烘焙的人會在工作桌上揉出麵團、放進烤爐烤成食物（377），再擺到展示桌上，擺滿四個就收掉重擺；
//! 都是暫時物件，不經過手上（Exult 是先拿在手上走過去）。實驗室的人走到實驗桌，桌上有藥水就拿走一瓶、沒有就放一瓶。

use std::collections::HashSet;

use crate::forge::{self, Forge, Tick};
use crate::map::FixedObject;
use crate::state::{chunk_index, facing_toward, nearby, Npc};
use crate::waiter::{add, remove, Dims};
use crate::walk::Collision;

const BAKE: u8 = 18;
const CAULDRON: u16 = 995;
const BOOK: u16 = 642;
const FLOUR: u16 = 863;
const OVENS: [u16; 2] = [831, 664];
const TABLES: [u16; 2] = [1003, 1018];

/// 這一步要找的器具。
fn wanted(kind: u8, step: u8, o: &FixedObject) -> bool {
    match (kind == BAKE, step) {
        // 麵粉袋（863 的其他影格在蛇島是麵團）。
        (true, 0) => o.shape == FLOUR && matches!(o.frame, 0 | 13 | 14),
        (true, 1) => TABLES.contains(&o.shape) || (o.shape == 890 && o.frame == 5),
        (true, 2) => OVENS.contains(&o.shape),
        (true, _) => o.shape == 633 || (o.shape == 1003 && o.frame == 2) || (o.shape == 890 && o.frame == 1),
        (false, 1) => o.shape == CAULDRON,
        (false, 2 | 3) => o.shape == BOOK,
        (false, _) => TABLES.contains(&o.shape),
    }
}

/// 站定之後做下一步。附近什麼器具都沒有回傳 `None`。
pub(crate) fn step(n: &mut Npc, progress: &mut Forge, center: (u16, u16), objects: &mut [Vec<FixedObject>], col: &Collision, closed: &HashSet<(u16, u16)>, ware: &mut Ware<'_, '_>) -> Option<Tick> {
    let kind = n.action.unwrap_or(BAKE);
    let bake = kind == BAKE;
    // 實驗室第 0 步是挑下一件事。
    if !bake && progress.step == 0 {
        progress.step = match (ware.rand)(5) {
            0 => 2,
            1 | 2 => 1,
            _ => 4,
        };
    }
    let steps: &[u8] = if bake { &[0, 1, 2, 3] } else { &[1, 2, 4] };
    let found = |step: u8, objects: &[Vec<FixedObject>]| {
        // 只翻擺在實驗桌上（旁邊）的書，不跑去翻書架。
        let tables = if !bake && matches!(step, 2 | 3) { nearby(objects, center, |o| TABLES.contains(&o.shape)) } else { Vec::new() };
        let on_table = |o: &FixedObject| bake || !matches!(step, 2 | 3) || tables.iter().any(|t| (crate::map::dist((o.tx, o.ty), *t) as u16) <= 4);
        nearby(objects, center, |o| wanted(kind, step, o) && on_table(o)).first().copied()
    };
    let Some(target) = found(progress.step, objects) else {
        // 缺這一樣就換下一步；全部都缺才算做不了。
        let any = steps.iter().any(|&s| found(s, objects).is_some());
        progress.step = if bake { (progress.step + 1) % 4 } else { 0 };
        return any.then_some(Tick { pause: 4, swinging: false, bowing: false });
    };
    let off = if bake && progress.step == 2 { (1, 1) } else { (0, 1) };
    if forge::approach(n, col, closed, target, off) {
        return Some(Tick { pause: 0, swinging: false, bowing: false });
    }
    // 走不到（隔著牆）就跳過，不要隔空做事。
    if (crate::map::dist(n.cur, target) as u16) > 5 {
        progress.step = if bake { (progress.step + 1) % 4 } else { 0 };
        return Some(Tick { pause: 8, swinging: false, bowing: false });
    }
    n.facing = facing_toward(n.cur, target);
    let shape_at = |objects: &[Vec<FixedObject>], step: u8| {
        objects.get(crate::state::chunk_index(target.0, target.1))?.iter().find(|o| (o.tx, o.ty) == target && wanted(kind, step, o)).map(|o| (o.shape, o.frame))
    };
    let tick = |pause, swinging, bowing| Some(Tick { pause, swinging, bowing });
    let done = progress.step;
    match (bake, done) {
        (true, 0) => {
            forge::set_frame(objects, target, FLOUR, 0);
            progress.step = 1;
            tick(4, false, true)
        }
        (true, 1) => {
            ware.changed |= knead(objects, ware, target);
            progress.step = 2;
            tick(10, true, false)
        }
        (true, 2) => {
            ware.changed |= into_oven(objects, ware.dough, center, target, &mut *ware.rand);
            progress.step = 3;
            tick(6, false, true)
        }
        (true, _) => {
            if let Some(oven) = found(2, objects) {
                ware.changed |= display(objects, ware, oven, target);
            }
            progress.step = 0;
            tick(8, true, false)
        }
        (false, 1) => {
            forge::set_frame(objects, target, CAULDRON, (ware.rand)(5) as u8);
            progress.step = if (ware.rand)(3) == 0 { 4 } else { 0 };
            tick(6, false, true)
        }
        (false, 2 | 3) => {
            // 書的影格三個一組：翻開、闔上。
            if let Some((shape, frame)) = shape_at(objects, done) {
                forge::set_frame(objects, target, shape, frame - frame % 3 + u8::from(done == 3));
            }
            progress.step = if done == 2 { 3 } else { 0 };
            tick(if done == 2 { 20 + (ware.rand)(20) as u8 } else { 3 }, false, false)
        }
        (false, _) => {
            ware.changed |= use_potion(objects, ware, target);
            progress.step = 0;
            tick(8, true, false)
        }
    }
}

/// 烘焙要的資料：麵團的外形（黑門 658；蛇島 863 影格 16–18）與桌子的尺寸。
pub struct Ware<'a, 'r> {
    pub dough: (u16, u8),
    pub dims: &'a Dims,
    /// 這一步動到了物件（要重算）。
    pub changed: bool,
    pub rand: &'r mut dyn FnMut(u32) -> u32,
    /// 藥水（340）有幾個影格（最後一格不用）。
    pub potion_frames: u8,
}

const FOOD: u16 = 377;
const POTION: u16 = 340;
/// 展示桌上最多擺幾個。
const SHELF: usize = 4;

/// 桌面的高度（桌子的 z 加上它的高）；查不到尺寸用 2。
fn top_of(objects: &[Vec<FixedObject>], ware: &Ware<'_, '_>, at: (u16, u16)) -> (u8, i32, i32) {
    let Some(o) = objects.get(chunk_index(at.0, at.1)).and_then(|l| l.iter().find(|o| (o.tx, o.ty) == at)) else { return (2, 1, 1) };
    let (w, h, top) = ware.dims.get(&o.shape).copied().unwrap_or((1, 1, 2));
    (o.tz.saturating_add(top.clamp(0, 255) as u8), w.max(1), h.max(1))
}

fn is_dough(ware: &Ware<'_, '_>, o: &FixedObject) -> bool {
    o.temporary && o.shape == ware.dough.0 && (ware.dough.1..=ware.dough.1 + 2).contains(&o.frame)
}

/// 工作桌：沒有麵團就放一塊；有了就揉一下（影格 +1，最多 +2）。
fn knead(objects: &mut [Vec<FixedObject>], ware: &Ware<'_, '_>, table: (u16, u16)) -> bool {
    let (z, ..) = top_of(objects, ware, table);
    let Some(list) = objects.get_mut(chunk_index(table.0, table.1)) else { return false };
    if let Some(d) = list.iter_mut().find(|o| (o.tx, o.ty) == table && is_dough(ware, o)) {
        if d.frame < ware.dough.1 + 2 {
            d.frame += 1;
            return true;
        }
        return false;
    }
    add(objects, ware.dough.0, ware.dough.1, (table.0, table.1, z));
    true
}

/// 烤爐：附近揉好的麵團放進去烤成食物（影格 0–6），留在烤爐上。
fn into_oven(objects: &mut [Vec<FixedObject>], dough: (u16, u8), center: (u16, u16), oven: (u16, u16), rand: &mut dyn FnMut(u32) -> u32) -> bool {
    let is_ready = |o: &FixedObject| o.temporary && o.shape == dough.0 && o.frame == dough.1 + 2;
    let Some(&found) = nearby(objects, center, is_ready).first() else { return false };
    // 烤爐上已經有烤好的就不再放（展示桌上的不算）。
    let ready = nearby(objects, oven, |o| o.shape == FOOD && o.temporary && crate::map::dist((o.tx, o.ty), oven) <= 1);
    if !ready.is_empty() {
        return false;
    }
    remove(objects, dough.0, found);
    let z = objects.get(chunk_index(oven.0, oven.1)).and_then(|l| l.iter().find(|o| (o.tx, o.ty) == oven)).map_or(0, |o| o.tz.saturating_add(3));
    add(objects, FOOD, rand(7) as u8, (oven.0, oven.1, z));
    true
}

/// 展示桌：把烤好的食物擺上去；擺滿了就全收掉（Exult `clear_display`）。
fn display(objects: &mut [Vec<FixedObject>], ware: &Ware<'_, '_>, oven: (u16, u16), table: (u16, u16)) -> bool {
    let (z, w, h) = top_of(objects, ware, table);
    let on_table = |o: &FixedObject| {
        o.shape == FOOD && o.temporary && (0..w).contains(&crate::map::delta(i32::from(o.tx), i32::from(table.0))) && (0..h).contains(&crate::map::delta(i32::from(o.ty), i32::from(table.1)))
    };
    let shown = nearby(objects, table, on_table);
    if shown.len() >= SHELF {
        let mut gone = false;
        for at in shown {
            gone |= remove(objects, FOOD, at);
        }
        return gone;
    }
    // 只取烤爐 2 格內的食物，避免拿走客人盤子上的東西。
    let Some(&baked) = nearby(objects, oven, |o| o.shape == FOOD && o.temporary && !on_table(o) && crate::map::dist((o.tx, o.ty), oven) <= 2).first() else { return false };
    let k = shown.len() as i32;
    let spot = (crate::map::wrap(table.0 as i32 - k % w), crate::map::wrap(table.1 as i32 - (k / w) % h));
    let frame = objects.get(chunk_index(baked.0, baked.1)).and_then(|l| l.iter().find(|o| (o.tx, o.ty) == baked && o.shape == FOOD)).map_or(0, |o| o.frame);
    remove(objects, FOOD, baked);
    add(objects, FOOD, frame, (spot.0, spot.1, z));
    true
}

/// 實驗桌：桌上已經有藥水就拿走一瓶，沒有就放一瓶（隨機影格，不用最後一格；Exult `Lab_schedule::use_potion`）。
fn use_potion(objects: &mut [Vec<FixedObject>], ware: &mut Ware<'_, '_>, table: (u16, u16)) -> bool {
    let (z, w, h) = top_of(objects, ware, table);
    let on_table = |o: &FixedObject| {
        o.shape == POTION && o.temporary && (0..w).contains(&crate::map::delta(i32::from(o.tx), i32::from(table.0))) && (0..h).contains(&crate::map::delta(i32::from(o.ty), i32::from(table.1)))
    };
    if let Some(&at) = nearby(objects, table, on_table).first() {
        return remove(objects, POTION, at);
    }
    // 桌面上隨便挑一格。
    let spot = (crate::map::wrap(table.0 as i32 - (ware.rand)(w as u32) as i32), crate::map::wrap(table.1 as i32 - (ware.rand)(h as u32) as i32));
    let frame = (ware.rand)(u32::from(ware.potion_frames.saturating_sub(1)).max(1)) as u8;
    add(objects, POTION, frame, (spot.0, spot.1, z));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{ObjKind, WorldMap};
    use crate::monsters::MonsterInfo;

    /// 麵粉、工作桌、烤爐與展示桌齊全的廚房：烘焙的人揉出麵團、烤成食物、擺上展示桌，擺滿四個就收掉。
    #[test]
    fn a_baker_kneads_bakes_and_displays_then_clears_the_shelf() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        let put = |m: &mut WorldMap, shape: u16, frame: u8, at: (u16, u16)| {
            m.objects[chunk_index(at.0, at.1)].push(FixedObject { kind: ObjKind::Loose, tx: at.0, ty: at.1, tz: 0, shape, frame, quality: 0, temporary: false })
        };
        put(&mut m, 863, 0, (100, 100));
        put(&mut m, 1018, 0, (103, 100));
        put(&mut m, 831, 0, (106, 100));
        put(&mut m, 633, 0, (109, 100));
        let who = m.spawn_monster(String::new(), 721, 0, (104, 102, 0), 1, &MonsterInfo::default());
        m.npcs[who].action = Some(BAKE);
        let dims: Dims = std::collections::HashMap::from([(1018, (1, 1, 2)), (633, (2, 1, 2))]);
        let mut seed = 3u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        let mut ware = Ware { dough: (658, 0), dims: &dims, changed: false, rand: &mut rand, potion_frames: 8 };
        let (col, closed) = (Collision::open(), HashSet::new());
        let mut progress = Forge::default();
        let count = |m: &WorldMap, shape: u16| m.objects.iter().flatten().filter(|o| o.shape == shape).count();
        let (mut dough, mut shelved, mut cleared) = (false, 0usize, false);
        for _ in 0..4000 {
            let mut n = m.npcs[who].clone();
            let _ = step(&mut n, &mut progress, (104, 102), &mut m.objects, &col, &closed, &mut ware);
            // 不走路：路徑一設好就直接到。
            if let Some(g) = n.path_goal.filter(|_| !n.path.is_empty()) {
                n.cur = g;
                n.path.clear();
            }
            m.npcs[who] = n;
            dough |= count(&m, 658) > 0;
            let now = m.objects.iter().flatten().filter(|o| o.shape == FOOD && o.tx <= 109 && o.tx >= 108).count();
            cleared |= shelved >= SHELF && now < shelved;
            shelved = shelved.max(now);
        }
        assert!(dough, "揉出過麵團");
        assert!((1..=SHELF).contains(&shelved), "展示桌上擺過食物但不超過 {SHELF}：{shelved}");
        assert!(cleared || shelved < SHELF);
    }

    /// 實驗室的人走到實驗桌：桌上沒有藥水就放一瓶，有就拿走，所以桌上最多一瓶。
    #[test]
    fn a_lab_worker_sets_and_takes_potions_on_the_table() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        m.objects[chunk_index(103, 100)].push(FixedObject { kind: ObjKind::Loose, tx: 103, ty: 100, tz: 0, shape: 1018, frame: 0, quality: 0, temporary: false });
        let who = m.spawn_monster(String::new(), 721, 0, (104, 102, 0), 1, &MonsterInfo::default());
        m.npcs[who].action = Some(21);
        let dims: Dims = std::collections::HashMap::from([(1018, (1, 1, 2))]);
        let (col, closed) = (Collision::open(), HashSet::new());
        let mut progress = Forge::default();
        let mut seed = 9u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        let mut ware = Ware { dough: (658, 0), dims: &dims, changed: false, rand: &mut rand, potion_frames: 8 };
        let (mut placed, mut taken, mut last) = (false, false, 0usize);
        for _ in 0..3000 {
            let mut n = m.npcs[who].clone();
            let _ = step(&mut n, &mut progress, (104, 102), &mut m.objects, &col, &closed, &mut ware);
            if let Some(g) = n.path_goal.filter(|_| !n.path.is_empty()) {
                n.cur = g;
                n.path.clear();
            }
            m.npcs[who] = n;
            let now = m.objects.iter().flatten().filter(|o| o.shape == POTION).count();
            assert!(now <= 1, "桌上不會堆藥水：{now}");
            (placed, taken, last) = (placed || now > last, taken || now < last, now);
        }
        assert!(placed && taken, "放過也拿過：{placed} {taken}");
    }
}
