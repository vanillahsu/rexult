//! 打鐵（Exult `Forge_schedule` 的簡化版）：劍胚放上爐火、拉風箱燒紅、移到鐵砧敲打、到水槽淬火。
//! 不畫鉗子和鐵鎚，也不打水填水槽。

use std::collections::HashSet;

use crate::map::{FixedObject, ObjKind};
use crate::state::{chunk_index, facing_toward, nearby, walkable, Npc};
use crate::walk::Collision;

const BLANK: u16 = 668;
const FIREPIT: u16 = 739;
const ANVIL: u16 = 991;
const BELLOWS: u16 = 431;
const TROUGH: u16 = 719;

/// 拉風箱的次數。
const PUMPS: u8 = 12;

#[derive(Debug, Clone, Copy, Default)]
pub struct Forge {
    pub(crate) step: u8,
    count: u8,
}

/// 這一步之後要停幾個 tick、擺什麼姿勢。
pub(crate) struct Tick {
    pub pause: u8,
    pub swinging: bool,
    pub bowing: bool,
}

/// 爐子與鐵砧的佔地與高度（`(x, y, z)`），放劍胚用。
pub type Tops = [(i32, i32, i32); 2];

struct Smithy {
    firepit: (u16, u16),
    anvil: (u16, u16),
    bellows: (u16, u16),
    trough: (u16, u16),
}

impl Smithy {
    fn find(objects: &[Vec<FixedObject>], center: (u16, u16)) -> Option<Self> {
        let one = |shape| nearby(objects, center, |o| o.shape == shape).first().copied();
        Some(Self { firepit: one(FIREPIT)?, anvil: one(ANVIL)?, bellows: one(BELLOWS)?, trough: one(TROUGH)? })
    }
}

fn object(objects: &mut [Vec<FixedObject>], at: (u16, u16), shape: u16) -> Option<&mut FixedObject> {
    objects.get_mut(chunk_index(at.0, at.1))?.iter_mut().find(|o| (o.tx, o.ty) == at && o.shape == shape)
}

pub(crate) fn set_frame(objects: &mut [Vec<FixedObject>], at: (u16, u16), shape: u16, frame: u8) {
    if let Some(o) = object(objects, at, shape) {
        o.frame = frame;
    }
}

/// Exult 放劍胚的位置：爐子中央偏東、鐵砧西起第三格，都在物件頂面。
fn top_of(objects: &mut [Vec<FixedObject>], at: (u16, u16), shape: u16, (xs, ys, zs): (i32, i32, i32)) -> Option<(u16, u16, u8)> {
    let z = object(objects, at, shape)?.tz as i32 + zs;
    let (left, upper) = (at.0 as i32 - xs + 1, at.1 as i32 - ys + 1);
    let (x, y) = if shape == FIREPIT { (left + xs / 2 + 1, upper + ys / 2) } else { (left + 2, upper) };
    Some((crate::map::wrap(x), crate::map::wrap(y), z.clamp(0, 15) as u8))
}

/// 把附近的劍胚（沒有就做一支）移到 `to`。
fn place_blank(objects: &mut [Vec<FixedObject>], near: (u16, u16), to: (u16, u16, u8)) {
    let found = nearby(objects, near, |o| o.shape == BLANK).first().copied().and_then(|at| {
        let list = objects.get_mut(chunk_index(at.0, at.1))?;
        let i = list.iter().position(|o| (o.tx, o.ty) == at && o.shape == BLANK)?;
        Some(list.remove(i))
    });
    let mut blank = found.unwrap_or(FixedObject { kind: ObjKind::Loose, tx: 0, ty: 0, tz: 0, shape: BLANK, frame: 0, quality: 0, temporary: false });
    (blank.tx, blank.ty, blank.tz) = to;
    if let Some(list) = objects.get_mut(chunk_index(to.0, to.1)) {
        list.push(blank);
    }
}

fn blank_frame(objects: &mut [Vec<FixedObject>], near: (u16, u16), frame: u8) {
    if let Some(at) = nearby(objects, near, |o| o.shape == BLANK).first().copied() {
        set_frame(objects, at, BLANK, frame);
    }
}

/// 走到 `obj` 旁的站位（`obj + off`；走不到就停在物件旁邊）。開始走回傳 `true`。
pub(crate) fn approach(n: &mut Npc, col: &Collision, closed: &HashSet<(u16, u16)>, obj: (u16, u16), off: (i32, i32)) -> bool {
    let spot = (crate::map::wrap(obj.0 as i32 + off.0), crate::map::wrap(obj.1 as i32 + off.1));
    if n.cur == spot {
        return false;
    }
    let z = n.tz;
    let ok = |p: &Vec<(u16, u16)>| !p.is_empty() && p.iter().all(|t| !closed.contains(t)) && walkable(col, z, p);
    let beside = || {
        let near = crate::map::dist(n.cur, obj) <= 2;
        let mut p = col.find_path(n.cur, obj, z as i32, 2_000).filter(|_| !near)?;
        p.pop();
        Some(p).filter(ok)
    };
    let Some(mut p) = col.find_path(n.cur, spot, z as i32, 2_000).filter(ok).or_else(beside) else { return false };
    n.path_goal = p.last().copied();
    p.reverse();
    n.path = p;
    true
}

/// 站定之後做下一步。附近缺任何一樣器具回傳 `None`。
pub(crate) fn step(n: &mut Npc, forge: &mut Forge, center: (u16, u16), objects: &mut [Vec<FixedObject>], col: &Collision, closed: &HashSet<(u16, u16)>, tops: Tops) -> Option<Tick> {
    let s = Smithy::find(objects, center)?;
    let (target, off) = match forge.step {
        0 | 2 => (s.firepit, (3, 0)),
        1 => (s.bellows, (3, 0)),
        3 => (s.anvil, (0, 1)),
        _ => (s.trough, (0, 2)),
    };
    let rest = |pause| Some(Tick { pause, swinging: false, bowing: false });
    if approach(n, col, closed, target, off) {
        return rest(0);
    }
    n.facing = facing_toward(n.cur, target);
    match forge.step {
        0 => {
            let to = top_of(objects, s.firepit, FIREPIT, tops[0])?;
            place_blank(objects, s.anvil, to);
            blank_frame(objects, s.firepit, 0);
            (forge.step, forge.count) = (1, 0);
            rest(3)
        }
        1 => {
            if crate::map::dist(n.cur, s.bellows) > 4 {
                return rest(1);
            }
            forge.count += 1;
            set_frame(objects, s.bellows, BELLOWS, forge.count % 4);
            set_frame(objects, s.firepit, FIREPIT, (forge.count / 3).min(3));
            blank_frame(objects, s.firepit, (forge.count / 3).min(4));
            if forge.count >= PUMPS {
                set_frame(objects, s.bellows, BELLOWS, 0);
                (forge.step, forge.count) = (2, 0);
            }
            Some(Tick { pause: 1, swinging: false, bowing: forge.count % 2 == 1 })
        }
        2 => {
            let to = top_of(objects, s.anvil, ANVIL, tops[1])?;
            place_blank(objects, s.firepit, to);
            (forge.step, forge.count) = (3, 0);
            rest(3)
        }
        3 => {
            // 敲三輪，劍胚一輪比一輪成形（影格 3、2、1）。
            if forge.count > 0 {
                blank_frame(objects, s.anvil, 4 - forge.count);
                set_frame(objects, s.firepit, FIREPIT, if forge.count >= 3 { 0 } else { 2 });
            }
            if forge.count >= 3 {
                (forge.step, forge.count) = (4, 0);
                return rest(2);
            }
            forge.count += 1;
            Some(Tick { pause: 4, swinging: true, bowing: false })
        }
        _ => {
            blank_frame(objects, s.anvil, 0);
            (forge.step, forge.count) = (0, 0);
            Some(Tick { pause: 8, swinging: false, bowing: true })
        }
    }
}

/// 收工：爐火熄滅、風箱歸位（Exult `Forge_schedule::ending`）。劍胚留在原地。
pub(crate) fn cool(objects: &mut [Vec<FixedObject>], center: (u16, u16)) {
    for shape in [FIREPIT, BELLOWS] {
        if let Some(at) = nearby(objects, center, |o| o.shape == shape).first().copied() {
            set_frame(objects, at, shape, 0);
        }
    }
}
