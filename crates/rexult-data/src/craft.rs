//! 烘焙與實驗室（Exult `Bake_schedule`、`Lab_schedule` 的簡化版）：在器具之間走動、彎腰、伸手，
//! 攪坩堝、翻書、拿麵粉。不做麵團、麵包和藥水（那要增刪物品，牽涉歸屬）。

use std::collections::HashSet;

use crate::forge::{self, Forge, Tick};
use crate::map::FixedObject;
use crate::state::{facing_toward, nearby, Npc};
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
pub(crate) fn step(
    n: &mut Npc,
    progress: &mut Forge,
    center: (u16, u16),
    objects: &mut [Vec<FixedObject>],
    col: &Collision,
    closed: &HashSet<(u16, u16)>,
    rand: &mut dyn FnMut(u32) -> u32,
) -> Option<Tick> {
    let kind = n.action.unwrap_or(BAKE);
    let bake = kind == BAKE;
    // 實驗室第 0 步是挑下一件事。
    if !bake && progress.step == 0 {
        progress.step = match rand(5) {
            0 => 2,
            1 | 2 => 1,
            _ => 4,
        };
    }
    let steps: &[u8] = if bake { &[0, 1, 2, 3] } else { &[1, 2, 4] };
    let found = |step: u8, objects: &[Vec<FixedObject>]| {
        // 只翻擺在實驗桌上（旁邊）的書，不跑去翻書架。
        let tables = if !bake && matches!(step, 2 | 3) { nearby(objects, center, |o| TABLES.contains(&o.shape)) } else { Vec::new() };
        let on_table = |o: &FixedObject| bake || !matches!(step, 2 | 3) || tables.iter().any(|t| o.tx.abs_diff(t.0).max(o.ty.abs_diff(t.1)) <= 4);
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
    if n.cur.0.abs_diff(target.0).max(n.cur.1.abs_diff(target.1)) > 5 {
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
            progress.step = 2;
            tick(10, true, false)
        }
        (true, 2) => {
            progress.step = 3;
            tick(6, false, true)
        }
        (true, _) => {
            progress.step = 0;
            tick(8, true, false)
        }
        (false, 1) => {
            forge::set_frame(objects, target, CAULDRON, rand(5) as u8);
            progress.step = if rand(3) == 0 { 4 } else { 0 };
            tick(6, false, true)
        }
        (false, 2 | 3) => {
            // 書的影格三個一組：翻開、闔上。
            if let Some((shape, frame)) = shape_at(objects, done) {
                forge::set_frame(objects, target, shape, frame - frame % 3 + u8::from(done == 3));
            }
            progress.step = if done == 2 { 3 } else { 0 };
            tick(if done == 2 { 20 + rand(20) as u8 } else { 3 }, false, false)
        }
        (false, _) => {
            progress.step = 0;
            tick(8, true, false)
        }
    }
}
