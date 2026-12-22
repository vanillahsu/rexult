//! 辦公（Exult `Desk_schedule` 的簡化版）：坐在桌前，過一陣子站起來走到附近的桌子邊（辦公桌、餐桌…），
//! 面對桌子伸手、把桌上的文具（675）擺上去或收走，再走回座位坐下。
//! 不做：手上拿文具、站起來原地比劃（伸手、鞠躬）、街燈維護。

use std::collections::HashSet;

use crate::forge::approach;
use crate::map::{FixedObject, ObjKind};
use crate::state::{chunk_index, facing_toward, nearby, Npc};
use crate::walk::Collision;

/// 文具（筆、墨水、文件、印章…）。
const ITEM: u16 = 675;
/// 可以放文具的 `frame`（Exult `desk_frames`）。
const FRAMES: [u8; 14] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 13, 14, 15];
/// 辦公時會走去的桌子（Exult `find_tables`）。
const TABLES: [u16; 5] = [890, 633, 1000, 283, 407];
const REACH: i32 = 16;
/// 桌面上最多擺幾件。
const CLUTTER: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Sitting,
    ToTable,
    Working,
    Back,
}

#[derive(Debug, Clone, Default)]
pub struct Desk {
    state: State,
    /// 離下次動作還有幾個 tick。
    timer: u8,
    table: Option<(u16, u16)>,
    /// 站起來前的位置。
    home: (u16, u16),
    /// 還要在桌邊忙幾下。
    chores: u8,
}

pub(crate) struct Scene<'a> {
    pub objects: &'a mut [Vec<FixedObject>],
    pub col: &'a Collision,
    pub closed: &'a HashSet<(u16, u16)>,
    pub dims: &'a crate::waiter::Dims,
    pub rand: &'a mut dyn FnMut(u32) -> u32,
    pub reshaped: bool,
}

/// 這個 tick 要不要伸手（姿勢）。
pub(crate) fn reaching(d: &Desk) -> bool {
    d.state == State::Working && d.timer % 2 == 1
}

fn table_at(objects: &[Vec<FixedObject>], at: (u16, u16)) -> Option<FixedObject> {
    objects.get(chunk_index(at.0, at.1))?.iter().find(|o| (o.tx, o.ty) == at && TABLES.contains(&o.shape)).cloned()
}

/// 桌面上（桌子範圍內）的文具位置。
fn clutter(objects: &[Vec<FixedObject>], table: &FixedObject, dims: &crate::waiter::Dims) -> Vec<(u16, u16)> {
    let (w, h, _) = dims.get(&table.shape).copied().unwrap_or((1, 1, 0));
    let (fx, fy) = (i32::from(table.tx) - w.max(1) + 1, i32::from(table.ty) - h.max(1) + 1);
    nearby(objects, (table.tx, table.ty), |o| o.shape == ITEM)
        .into_iter()
        .filter(|&(x, y)| (fx..=i32::from(table.tx)).contains(&i32::from(x)) && (fy..=i32::from(table.ty)).contains(&i32::from(y)))
        .collect()
}

/// 站定之後做下一步。`n` 已經在原地（走路中由呼叫的人跳過）。
pub(crate) fn step(n: &mut Npc, d: &mut Desk, scene: &mut Scene) {
    // 坐下了（座位由 `assign_seats` 排）：等一陣子再動。
    if n.draw.is_some() {
        if d.state != State::Sitting {
            (d.state, d.timer) = (State::Sitting, 15 + (scene.rand)(10) as u8);
        }
        if d.timer > 0 {
            d.timer -= 1;
            return;
        }
        d.timer = 15 + (scene.rand)(10) as u8;
        // 7 成的機會走去桌子那邊（Exult：身上的文具越多越常走動）。
        if (scene.rand)(10) >= 7 {
            return;
        }
        let floor = n.tz / 5;
        let tables: Vec<(u16, u16)> = nearby(scene.objects, n.cur, |o| TABLES.contains(&o.shape) && o.tz / 5 == floor).into_iter().filter(|&t| crate::map::dist(t, n.cur) <= REACH).collect();
        let Some(&table) = tables.get((scene.rand)(tables.len().clamp(1, 4) as u32) as usize).or(tables.first()) else { return };
        let home = n.cur;
        // 先確定走得到，才站起來。
        let seat = n.draw;
        n.draw = None;
        if approach(n, scene.col, scene.closed, table, (0, 1)) {
            (d.state, d.table, d.home, d.chores) = (State::ToTable, Some(table), home, 3 + (scene.rand)(4) as u8);
        } else {
            n.draw = seat;
        }
        return;
    }
    match d.state {
        State::Sitting => {}
        State::ToTable | State::Working => {
            let Some(table) = d.table.and_then(|t| table_at(scene.objects, t)) else {
                d.state = State::Back;
                return;
            };
            n.facing = facing_toward(n.cur, (table.tx, table.ty));
            d.state = State::Working;
            if d.timer > 0 {
                d.timer -= 1;
                return;
            }
            d.timer = 5 + (scene.rand)(4) as u8;
            if d.chores == 0 || (scene.rand)(3) == 0 {
                d.state = State::Back;
                return;
            }
            d.chores -= 1;
            // 桌面不擠就擺一件，擠了或偶爾就收走一件。
            let on_top = clutter(scene.objects, &table, scene.dims);
            let (w, h, top) = scene.dims.get(&table.shape).copied().unwrap_or((1, 1, 0));
            if on_top.len() < CLUTTER && (scene.rand)(6) != 0 {
                let (w, h) = (w.max(1), h.max(1));
                let x = crate::map::wrap(i32::from(table.tx) - (scene.rand)(w as u32) as i32);
                let y = crate::map::wrap(i32::from(table.ty) - (scene.rand)(h as u32) as i32);
                let frame = FRAMES.get((scene.rand)(FRAMES.len() as u32) as usize % FRAMES.len()).copied().unwrap_or(0);
                if let Some(list) = scene.objects.get_mut(chunk_index(x, y)) {
                    list.push(FixedObject { kind: ObjKind::Loose, tx: x, ty: y, tz: table.tz.saturating_add(top.clamp(0, 255) as u8), shape: ITEM, frame, quality: 0, temporary: true });
                    scene.reshaped = true;
                }
            } else if let Some(&at) = on_top.get((scene.rand)(on_top.len().max(1) as u32) as usize) {
                if let Some(list) = scene.objects.get_mut(chunk_index(at.0, at.1)) {
                    if let Some(i) = list.iter().position(|o| (o.tx, o.ty) == at && o.shape == ITEM && o.temporary) {
                        list.remove(i);
                        scene.reshaped = true;
                    }
                }
            }
        }
        State::Back => {
            if n.cur != d.home && approach(n, scene.col, scene.closed, d.home, (0, 0)) {
                return;
            }
            // 到了：`assign_seats` 會讓他坐回椅子。
            (d.state, d.table, d.timer) = (State::Sitting, None, 15 + (scene.rand)(10) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monsters::MonsterInfo;

    /// 坐著的人隔一陣子站起來走到桌邊、擺幾件文具，然後走回去。
    #[test]
    fn a_clerk_walks_to_a_table_arranges_items_and_returns() {
        let mut m = crate::map::WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        let table = FixedObject { kind: ObjKind::Loose, tx: 108, ty: 100, tz: 0, shape: 890, frame: 0, quality: 0, temporary: false };
        m.objects[chunk_index(108, 100)].push(table);
        let who = m.spawn_monster(String::new(), 721, 0, (100, 100, 0), 1, &MonsterInfo::default());
        m.npcs[who].draw = Some((100, 100, 1));
        let dims: crate::waiter::Dims = std::collections::HashMap::from([(890, (3, 2, 2))]);
        let (col, closed) = (Collision::open(), HashSet::new());
        let mut d = Desk::default();
        let mut seed = 3u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        let (mut stood, mut items, mut worked) = (false, 0, false);
        for _ in 0..600 {
            let mut n = m.npcs[who].clone();
            let mut scene = Scene { objects: &mut m.objects, col: &col, closed: &closed, dims: &dims, rand: &mut rand, reshaped: false };
            if n.path.is_empty() || n.path_goal == Some(n.cur) {
                step(&mut n, &mut d, &mut scene);
            }
            // 不走路：路徑一設好就直接到；回到原位就坐下。
            if let Some(g) = n.path_goal.filter(|_| !n.path.is_empty()) {
                n.cur = g;
                n.path.clear();
            }
            if n.cur == (100, 100) && n.draw.is_none() && stood {
                n.draw = Some((100, 100, 1));
            }
            stood |= n.draw.is_none();
            worked |= d.state == State::Working;
            m.npcs[who] = n;
            items = items.max(m.objects.iter().flatten().filter(|o| o.shape == ITEM && o.temporary).count());
        }
        assert!(stood && worked, "站起來去桌邊忙");
        assert!((1..=CLUTTER).contains(&items), "桌上擺了 {items} 件");
        assert!(m.objects.iter().flatten().filter(|o| o.shape == ITEM).all(|o| (106..=108).contains(&o.tx) && (99..=100).contains(&o.ty) && o.tz == 2), "文具都在桌面上");
    }
}
