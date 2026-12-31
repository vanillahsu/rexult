//! 服務生（Exult `Waiter_schedule` 的簡化版）：在旅店裡找「旅店用餐」的客人，走到旁邊把盤子（717）擺上桌，
//! 湊滿 4 位客人（或沒有更多客人）就到備料桌（桌子、爐子、鍋）忙一陣子，再把食物（377）端到各客人的盤子上；
//! 閒下來在櫃檯邊等，不時收走沒人坐的盤子。
//! 空檔會撿附近的瓶、杯、鍋帶著走（最多 4 件），到備料桌或客人的桌子旁放下；日程結束時放回腳邊。
//! 不做：街燈維護、台詞。鈴聲呼叫在 `bell.rs`。

use std::collections::{HashMap, HashSet};

use crate::forge::{approach, Tick};
use crate::map::{FixedObject, ObjKind};
use crate::state::{chunk_index, facing_toward, nearby, Npc};
use crate::walk::Collision;

/// 服務生會撿著走的東西：瓶、杯、鍋（Exult `waiter_shapes`）。
const ITEMS: [u16; 3] = [616, 628, 944];
const PLATE: u16 = 717;
const FOOD: u16 = 377;
const CHAIRS: [u16; 2] = [873, 292];
/// 客人坐的桌子與櫃檯、備料用的桌子、爐子、鍋（Exult `find_tables` 與 `find_prep_tables`）。
const EATING_TABLES: [u16; 5] = [971, 633, 847, 890, 964];
const COUNTERS: [u16; 1] = [847];
const PREP: [u16; 6] = [333, 1018, 1003, 664, 872, 995];
/// 找客人的範圍。
const SIGHT: i32 = 32;
/// 一次最多收幾位客人的點餐才去備料。
const ORDERS: usize = 4;

/// 桌子的佔地：物件座標是東南角，往西、往北延伸 `(x, y)` 格；`z` 是桌面高度。
pub type Dims = HashMap<u16, (i32, i32, i32)>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    GetCustomer,
    GetOrder,
    Prep,
    Bring,
    Serve,
    Counter,
    Cleanup,
}

#[derive(Debug, Clone, Default)]
pub struct Waiter {
    state: State,
    customer: Option<usize>,
    /// 這一輪已經問過的客人。
    visited: Vec<usize>,
    /// 點好餐、等著上菜的客人。
    ordered: Vec<usize>,
    /// 備料桌前已經忙了幾輪。
    prepped: u8,
    /// 要收的盤子。
    plate: Option<(u16, u16)>,
    /// 手上帶著的瓶、杯、鍋（外形、影格、quality、是否屬於別人）。
    carried: Vec<(u16, u8, u8, bool)>,
}

/// 撿起 `from` 附近 `within` 格內同一層的瓶、杯、鍋，離開地圖進到手上（保留 quality 與擁有權）。
fn pick_up(scene: &mut Scene, from: (u16, u16), floor: u8, within: i32) -> Option<(u16, u8, u8, bool)> {
    let at = nearby(scene.objects, from, |o| ITEMS.contains(&o.shape) && o.tz / 5 == floor && !o.temporary).into_iter().find(|&p| crate::map::dist(p, from) <= within)?;
    let list = scene.objects.get_mut(chunk_index(at.0, at.1))?;
    let i = list.iter().position(|o| (o.tx, o.ty) == at && ITEMS.contains(&o.shape) && o.tz / 5 == floor && !o.temporary)?;
    let o = list.remove(i);
    let owned = scene.owned.remove(&(o.tx, o.ty, o.tz, o.shape));
    scene.reshaped = true;
    Some((o.shape, o.frame, o.quality, owned))
}

/// 把手上的東西放到桌面上（桌子範圍內隨機一格，桌面高度，保留 quality 與擁有權）。
fn drop_on(scene: &mut Scene, table: (u16, u16), item: (u16, u8, u8, bool)) -> bool {
    let Some(t) = scene.objects.get(chunk_index(table.0, table.1)).and_then(|l| l.iter().find(|o| (o.tx, o.ty) == table && scene.dims.contains_key(&o.shape))).cloned() else { return false };
    let (w, h, top) = scene.dims.get(&t.shape).copied().unwrap_or((1, 1, 0));
    let x = crate::map::wrap(i32::from(t.tx) - (scene.rand)(w.max(1) as u32) as i32);
    let y = crate::map::wrap(i32::from(t.ty) - (scene.rand)(h.max(1) as u32) as i32);
    let z = t.tz.saturating_add(top.clamp(0, 255) as u8);
    if let Some(list) = scene.objects.get_mut(chunk_index(x, y)) {
        list.push(FixedObject { kind: ObjKind::Loose, tx: x, ty: y, tz: z, shape: item.0, frame: item.1, quality: item.2, temporary: false });
    }
    if item.3 {
        scene.owned.insert((x, y, z, item.0));
    }
    scene.reshaped = true;
    true
}

/// 日程結束：手上的東西放在腳邊（Exult 是直接刪掉；這裡不讓東西憑空消失，並保留 quality 與擁有權）。
pub(crate) fn put_down(objects: &mut [Vec<FixedObject>], owned: &mut HashSet<crate::map::ContainerKey>, w: &mut Waiter, at: (u16, u16, u8)) {
    for (shape, frame, quality, is_owned) in w.carried.drain(..) {
        if let Some(list) = objects.get_mut(chunk_index(at.0, at.1)) {
            list.push(FixedObject { kind: ObjKind::Loose, tx: at.0, ty: at.1, tz: at.2, shape, frame, quality, temporary: false });
        }
        if is_owned {
            owned.insert((at.0, at.1, at.2, shape));
        }
    }
}

/// 這一步需要的世界資訊。
pub(crate) struct Scene<'a> {
    pub objects: &'a mut [Vec<FixedObject>],
    pub owned: &'a mut HashSet<crate::map::ContainerKey>,
    pub col: &'a Collision,
    pub closed: &'a HashSet<(u16, u16)>,
    /// 在旅店用餐的客人：（編號、位置、樓層）。
    pub diners: &'a [(usize, (u16, u16), u8)],
    /// 所有站著的人（含聖者）的位置，判斷盤子有沒有人在用。
    pub people: &'a [(u16, u16)],
    pub dims: &'a Dims,
    pub rand: &'a mut dyn FnMut(u32) -> u32,
    /// 動了物件（要重畫）。
    pub reshaped: bool,
}

fn rest(pause: u8) -> Option<Tick> {
    Some(Tick { pause, swinging: false, bowing: false })
}

fn gesture(pause: u8) -> Option<Tick> {
    Some(Tick { pause, swinging: true, bowing: false })
}

fn chair_near(objects: &[Vec<FixedObject>], at: (u16, u16)) -> bool {
    !nearby(objects, at, |o| CHAIRS.contains(&o.shape)).iter().all(|&c| crate::map::dist(c, at) > 3)
}

/// 附近（24 格內）符合 `shapes` 的桌子，`seated` 指定要旁邊有椅子的（客人桌）還是沒有的（備料桌、櫃檯）。
fn tables(objects: &[Vec<FixedObject>], from: (u16, u16), shapes: &[u16], seated: bool) -> Vec<(u16, u16)> {
    nearby(objects, from, |o| shapes.contains(&o.shape)).into_iter().filter(|&t| chair_near(objects, t) == seated).collect()
}

/// 盤子 `at` 旁邊（1 格內）有沒有 `shape`。
pub(crate) fn find_near(objects: &[Vec<FixedObject>], at: (u16, u16), shape: u16, within: i32, on_table: bool) -> Option<FixedObject> {
    nearby(objects, at, |o| o.shape == shape && (!on_table || o.tz % 5 != 0)).into_iter().find(|&p| crate::map::dist(p, at) <= within).and_then(|p| {
        let list = objects.get(chunk_index(p.0, p.1))?;
        list.iter().find(|o| (o.tx, o.ty) == p && o.shape == shape && (!on_table || o.tz % 5 != 0)).cloned()
    })
}

pub(crate) fn add(objects: &mut [Vec<FixedObject>], shape: u16, frame: u8, at: (u16, u16, u8)) {
    add_object(objects, shape, frame, at, true);
}

pub(crate) fn add_object(objects: &mut [Vec<FixedObject>], shape: u16, frame: u8, at: (u16, u16, u8), temporary: bool) {
    if let Some(list) = objects.get_mut(chunk_index(at.0, at.1)) {
        list.push(FixedObject { kind: ObjKind::Loose, tx: at.0, ty: at.1, tz: at.2, shape, frame, quality: 0, temporary });
    }
}

pub(crate) fn remove(objects: &mut [Vec<FixedObject>], shape: u16, at: (u16, u16)) -> bool {
    let Some(list) = objects.get_mut(chunk_index(at.0, at.1)) else { return false };
    let Some(i) = list.iter().position(|o| (o.tx, o.ty) == at && o.shape == shape && o.temporary) else { return false };
    list.remove(i);
    true
}

/// Exult `create_customer_plate`：客人旁邊那張桌子靠近客人的邊緣放一個小盤子（影格 4 或 5，暫時物件）。
fn put_plate(scene: &mut Scene, customer: (u16, u16)) -> bool {
    if place_plate(scene.objects, scene.dims, scene.rand, customer).is_some() {
        scene.reshaped = true;
        return true;
    }
    false
}

/// 同 `put_plate`，回傳盤子放的位置（含桌面高度）。
pub(crate) fn place_plate(objects: &mut [Vec<FixedObject>], dims: &Dims, rand: &mut dyn FnMut(u32) -> u32, customer: (u16, u16)) -> Option<(u16, u16, u8)> {
    for t in tables(objects, customer, &EATING_TABLES, true) {
        let Some(&(w, h, top)) = objects.get(chunk_index(t.0, t.1)).and_then(|l| l.iter().find(|o| (o.tx, o.ty) == t && EATING_TABLES.contains(&o.shape))).and_then(|o| dims.get(&o.shape)) else {
            continue;
        };
        let tz = objects.get(chunk_index(t.0, t.1)).and_then(|l| l.iter().find(|o| (o.tx, o.ty) == t && EATING_TABLES.contains(&o.shape))).map_or(0, |o| o.tz);
        let (fw, fh) = (w.max(1), h.max(1));
        let (dx, dy) = (crate::map::delta(i32::from(t.0), i32::from(customer.0)), crate::map::delta(i32::from(t.1), i32::from(customer.1)));
        let (lo_x, lo_y) = (-(fw - 1), -(fh - 1));
        // 離桌子超過 2 格就不是這一桌。
        let gap = (lo_x - dx).max(0).max(dx).max((lo_y - dy).max(0).max(dy));
        if gap > 2 {
            continue;
        }
        let sx = dx.clamp(lo_x, 0);
        let sy = dy.clamp(lo_y, 0);
        let frame = 4 + rand(2) as u8;
        let at = (crate::map::wrap(i32::from(t.0) + sx), crate::map::wrap(i32::from(t.1) + sy), tz.saturating_add(top.clamp(0, 255) as u8));
        add(objects, PLATE, frame, at);
        return Some(at);
    }
    None
}

/// 走到 `to` 旁邊；開始走回傳 `true`。
fn go(n: &mut Npc, scene: &Scene, to: (u16, u16)) -> bool {
    approach(n, scene.col, scene.closed, to, (0, 0))
}

/// 站定之後做下一步。回傳 `None` 表示這裡什麼都做不了（沒有桌子可用），交給一般的走動。
pub(crate) fn step(n: &mut Npc, w: &mut Waiter, scene: &mut Scene) -> Option<Tick> {
    let floor = n.tz / 5;
    let me = n.cur;
    // 客人不見了或不再用餐就換下一位。
    let customer_at = |scene: &Scene, c: usize| scene.diners.iter().find(|d| d.0 == c).map(|d| d.1);
    match w.state {
        State::GetCustomer => {
            let pick = scene
                .diners
                .iter()
                .filter(|d| d.2 / 5 == floor && crate::map::dist(d.1, me) <= SIGHT && !w.visited.contains(&d.0) && !w.ordered.contains(&d.0))
                .min_by_key(|d| (crate::map::dist(d.1, me), d.0))
                .map(|d| d.0);
            match pick {
                Some(c) => {
                    w.customer = Some(c);
                    w.state = State::GetOrder;
                }
                None => {
                    w.visited.clear();
                    w.prepped = 0;
                    w.state = State::Prep;
                }
            }
            rest(0)
        }
        State::GetOrder => {
            let Some((c, at)) = w.customer.and_then(|c| customer_at(scene, c).map(|p| (c, p))) else {
                w.state = State::GetCustomer;
                return rest(4);
            };
            if crate::map::dist(me, at) > 2 {
                if go(n, scene, at) {
                    return rest(0);
                }
                // 走不過去就放棄這一位。
                w.visited.push(c);
                w.state = State::GetCustomer;
                return rest(8);
            }
            n.facing = facing_toward(me, at);
            w.visited.push(c);
            let has_plate = find_near(scene.objects, at, PLATE, 2, true).is_some();
            let has_food = find_near(scene.objects, at, FOOD, 2, true).is_some();
            let mut tick = rest(3 + (scene.rand)(5) as u8);
            if !has_food && (has_plate || put_plate(scene, at)) {
                w.ordered.push(c);
                tick = gesture(3);
            }
            let more = scene.diners.iter().any(|d| d.2 / 5 == floor && crate::map::dist(d.1, me) <= SIGHT && !w.visited.contains(&d.0));
            w.state = if w.ordered.len() >= ORDERS || !more { State::Prep } else { State::GetCustomer };
            w.prepped = 0;
            tick
        }
        State::Prep => {
            let spots = tables(scene.objects, me, &PREP, false);
            if w.ordered.is_empty() && scene.diners.is_empty() {
                w.state = State::Counter;
                return rest(2);
            }
            let Some(&table) = spots.get((scene.rand)(spots.len().clamp(1, 3) as u32) as usize).or_else(|| spots.first()) else {
                // 附近沒有備料的地方：直接去上菜。
                w.state = State::Bring;
                return rest(6);
            };
            if crate::map::dist(me, table) > 2 {
                if go(n, scene, table) {
                    return rest(0);
                }
                w.state = State::Bring;
                return rest(6);
            }
            n.facing = facing_toward(me, table);
            // 帶著的東西常放在備料桌上；手上不滿又有東西就撿起來。
            if !w.carried.is_empty() && (scene.rand)(3) != 0 {
                if let Some(item) = w.carried.pop() {
                    if !drop_on(scene, table, item) {
                        w.carried.push(item);
                    }
                }
            } else if w.carried.len() < 4 && (scene.rand)(2) == 0 {
                if let Some(item) = pick_up(scene, me, floor, 4) {
                    w.carried.push(item);
                }
            }
            w.prepped += 1;
            // 忙個 2–4 輪（Exult 隨機決定要不要再多弄一點）。
            if w.prepped >= 2 && (scene.rand)(3) != 0 {
                w.state = State::Bring;
            }
            gesture(4 + (scene.rand)(4) as u8)
        }
        State::Bring => {
            w.state = match w.ordered.pop() {
                Some(c) => {
                    w.customer = Some(c);
                    State::Serve
                }
                None => State::Counter,
            };
            rest(2)
        }
        State::Serve => {
            let Some(at) = w.customer.and_then(|c| customer_at(scene, c)) else {
                w.state = State::Bring;
                return rest(2);
            };
            if crate::map::dist(me, at) > 2 {
                if go(n, scene, at) {
                    return rest(0);
                }
                w.state = State::Bring;
                return rest(6);
            }
            n.facing = facing_toward(me, at);
            if let Some(plate) = find_near(scene.objects, at, PLATE, 2, true) {
                if find_near(scene.objects, at, FOOD, 2, true).is_none() {
                    // 食物的樣子照附近現成的（沒有就用第一格）。
                    let frame = nearby(scene.objects, me, |o| o.shape == FOOD)
                        .first()
                        .and_then(|&p| scene.objects.get(chunk_index(p.0, p.1))?.iter().find(|o| (o.tx, o.ty) == p && o.shape == FOOD).map(|o| o.frame))
                        .unwrap_or(0);
                    add(scene.objects, FOOD, frame, (plate.tx, plate.ty, plate.tz.saturating_add(1)));
                    scene.reshaped = true;
                }
            }
            // 上完菜隨手把帶著的東西放在客人的桌上，或撿起旁邊的一件。
            if (scene.rand)(2) == 0 {
                let table = tables(scene.objects, at, &EATING_TABLES, true).into_iter().next();
                if let (Some(table), Some(item)) = (table, w.carried.last().copied()) {
                    if drop_on(scene, table, item) {
                        w.carried.pop();
                    }
                }
            } else if w.carried.len() < 4 {
                if let Some(item) = pick_up(scene, me, floor, 4) {
                    w.carried.push(item);
                }
            }
            w.state = State::Bring;
            gesture(5 + (scene.rand)(5) as u8)
        }
        State::Counter => {
            let counters = tables(scene.objects, me, &COUNTERS, false);
            let post = counters.get((scene.rand)(counters.len().max(1) as u32) as usize).copied();
            if let Some(post) = post.filter(|&p| crate::map::dist(me, p) > 2) {
                if go(n, scene, post) {
                    return rest(0);
                }
            }
            // 手上不滿，附近 12 格內有瓶杯鍋就走過去撿（Exult `walk_to_random_item(12)`）。
            if w.carried.len() < 3 && (scene.rand)(2) == 0 {
                let found = nearby(scene.objects, me, |o| ITEMS.contains(&o.shape) && o.tz / 5 == floor && !o.temporary).into_iter().find(|&p| crate::map::dist(p, me) <= 12);
                if let Some(item) = found {
                    if crate::map::dist(me, item) > 3 && go(n, scene, item) {
                        return rest(0);
                    }
                    if let Some(got) = pick_up(scene, me, floor, 3) {
                        w.carried.push(got);
                        return gesture(4);
                    }
                }
            }
            // 有沒人坐的盤子（客人走了）就去收。
            let strays: Vec<(u16, u16)> =
                nearby(scene.objects, me, |o| o.shape == PLATE && o.temporary).into_iter().filter(|&p| scene.people.iter().all(|&q| q == me || crate::map::dist(p, q) > 2)).collect();
            if let Some(&plate) = strays.first().filter(|_| (scene.rand)(2) == 0) {
                w.plate = Some(plate);
                w.state = State::Cleanup;
            } else if (scene.rand)(3) == 0 {
                w.visited.clear();
                w.state = State::GetCustomer;
            }
            rest(10 + (scene.rand)(10) as u8)
        }
        State::Cleanup => {
            let Some(plate) = w.plate else {
                w.state = State::Counter;
                return rest(2);
            };
            if crate::map::dist(me, plate) > 1 && go(n, scene, plate) {
                return rest(0);
            }
            n.facing = facing_toward(me, plate);
            // 盤子和上面的暫時食物一起收走（避開附近正在用餐的人）。
            let occupied = scene.people.iter().any(|&q| q != me && crate::map::dist(plate, q) <= 2);
            if !occupied {
                let food = nearby(scene.objects, plate, |o| o.shape == FOOD && o.temporary).into_iter().find(|&p| crate::map::dist(p, plate) <= 2);
                if let Some(food) = food {
                    remove(scene.objects, FOOD, food);
                }
            }
            remove(scene.objects, PLATE, plate);
            scene.reshaped = true;
            w.plate = None;
            w.state = State::Counter;
            gesture(6)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monsters::MonsterInfo;

    fn put(objects: &mut [Vec<FixedObject>], shape: u16, at: (u16, u16, u8)) {
        objects[chunk_index(at.0, at.1)].push(FixedObject { kind: ObjKind::Loose, tx: at.0, ty: at.1, tz: at.2, shape, frame: 0, quality: 0, temporary: false });
    }

    fn shapes(objects: &[Vec<FixedObject>], shape: u16) -> usize {
        objects.iter().flatten().filter(|o| o.shape == shape).count()
    }

    /// 一位客人坐在桌邊：服務生先點餐擺盤子，再去備料桌，端食物上桌，最後把客人走後的盤子連食物收掉。
    #[test]
    fn a_waiter_sets_the_plate_serves_the_food_and_clears_up() {
        let mut m = crate::map::WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        // 桌子 2×1 佔 (100..101, 100)，物件座標在東南角 (101, 100)，桌面高 2；客人坐在西邊的椅子。
        put(&mut m.objects, 971, (101, 100, 0));
        put(&mut m.objects, 873, (98, 100, 0));
        put(&mut m.objects, 333, (110, 100, 0));
        let guest = m.spawn_monster(String::new(), 721, 0, (99, 100, 0), 1, &MonsterInfo::default());
        let host = m.spawn_monster(String::new(), 721, 0, (103, 101, 0), 1, &MonsterInfo::default());
        let dims: Dims = HashMap::from([(971, (2, 1, 2)), (333, (1, 1, 2))]);
        let (col, closed) = (Collision::open(), HashSet::new());
        let mut w = Waiter::default();
        let mut seed = 7u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        let mut served = false;
        for _ in 0..400 {
            let diners = [(guest, m.npcs[guest].cur, m.npcs[guest].tz)];
            let people: Vec<(u16, u16)> = vec![m.npcs[guest].cur, m.npcs[host].cur];
            let mut scene = Scene { objects: &mut m.objects, owned: &mut m.owned, col: &col, closed: &closed, diners: &diners, people: &people, dims: &dims, rand: &mut rand, reshaped: false };
            let mut n = m.npcs[host].clone();
            // 這個測試不走路：路徑一設好就直接到。
            let _ = step(&mut n, &mut w, &mut scene);
            if let Some(g) = n.path_goal.filter(|_| !n.path.is_empty()) {
                n.cur = g;
                n.path.clear();
            }
            m.npcs[host] = n;
            if shapes(&m.objects, FOOD) > 0 {
                served = true;
                break;
            }
        }
        assert!(served, "食物端上桌了");
        assert_eq!(shapes(&m.objects, PLATE), 1);
        let plate = m.objects.iter().flatten().find(|o| o.shape == PLATE).cloned();
        assert!(plate.is_some_and(|p| p.temporary && matches!(p.frame, 4 | 5) && p.tz == 2 && (p.tx, p.ty) == (100, 100)), "盤子在客人那一側的桌面上");
        // 客人走了：盤子沒人用，服務生過去收掉。
        m.npcs[guest].cur = (300, 300);
        for _ in 0..600 {
            let people: Vec<(u16, u16)> = vec![m.npcs[host].cur];
            let mut scene = Scene { objects: &mut m.objects, owned: &mut m.owned, col: &col, closed: &closed, diners: &[], people: &people, dims: &dims, rand: &mut rand, reshaped: false };
            let mut n = m.npcs[host].clone();
            let _ = step(&mut n, &mut w, &mut scene);
            if let Some(g) = n.path_goal.filter(|_| !n.path.is_empty()) {
                n.cur = g;
                n.path.clear();
            }
            m.npcs[host] = n;
            if shapes(&m.objects, PLATE) == 0 {
                break;
            }
        }
        assert_eq!((shapes(&m.objects, PLATE), shapes(&m.objects, FOOD)), (0, 0), "盤子與食物都收了");
    }
}

#[cfg(test)]
mod carry_tests {
    use super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    /// 存檔前放下手上的東西：東西回到服務生腳邊，不會憑空消失，也不會放兩次。
    #[test]
    fn carried_items_are_put_down_before_saving() {
        let mut m = WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        let who = m.spawn_monster(String::new(), 721, 0, (100, 100, 0), 1, &MonsterInfo::default());
        m.owned.insert((100, 100, 0, 616));
        m.waiters.insert(who, Waiter { carried: vec![(616, 1, 7, true), (944, 0, 3, false)], ..Default::default() });
        m.put_down_carried();
        m.put_down_carried();
        let mut on_floor: Vec<_> = m.objects.iter().flatten().map(|o| (o.shape, o.frame, o.quality, (o.tx, o.ty), o.temporary)).collect();
        on_floor.sort();
        assert_eq!(on_floor, vec![(616, 1, 7, (100, 100), false), (944, 0, 3, (100, 100), false)]);
        assert!(m.owned.contains(&(100, 100, 0, 616)));
        assert!(m.waiters[&who].carried.is_empty());
    }
}
