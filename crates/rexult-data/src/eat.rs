//! 吃飯（Exult `Eat_schedule` 的簡化版）：坐在椅子上的人，旁邊沒有盤子就在桌邊放一個小盤子、盤子上擺一份食物（377），
//! 隔一陣子吃掉一份（每次五分之一的機會），吃光了收走自己放的盤子；日程結束時桌上剩的食物與盤子都收掉。
//! 不做：台詞、吃完之後的閒逛。

use crate::map::FixedObject;
use crate::state::{nearby, Npc};
use crate::waiter::{add, find_near, place_plate, remove, Dims};

const PLATE: u16 = 717;
const FOOD: u16 = 377;
/// 吃的是 2 格內的食物。
const REACH: i32 = 2;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    FindPlate,
    Eating,
    Cleanup,
    /// 吃完了，就坐著。
    Done,
}

#[derive(Debug, Clone, Default)]
pub struct Eat {
    state: State,
    timer: u8,
    plate: Option<(u16, u16, u8)>,
    /// 盤子是自己放的（吃完要收）。
    created: bool,
    eaten: bool,
}

pub(crate) struct Scene<'a> {
    pub objects: &'a mut [Vec<FixedObject>],
    pub dims: &'a Dims,
    pub rand: &'a mut dyn FnMut(u32) -> u32,
    pub reshaped: bool,
}

/// 2 格內最近的食物。
fn closest_food(objects: &[Vec<FixedObject>], at: (u16, u16)) -> Option<(u16, u16)> {
    nearby(objects, at, |o| o.shape == FOOD && o.temporary).into_iter().filter(|&p| crate::map::dist(p, at) <= REACH).min_by_key(|&p| crate::map::dist(p, at))
}

impl Eat {
    /// 吃飽、盤子也收了。
    pub fn finished(&self) -> bool {
        self.state == State::Done
    }
}

/// 坐著的人每個 tick 呼叫一次。
pub(crate) fn step(n: &Npc, e: &mut Eat, scene: &mut Scene) {
    if e.timer > 0 {
        e.timer -= 1;
        return;
    }
    // Exult：5 到 17 秒做一件事（一個 tick 約 0.25 秒）。
    e.timer = 20 + (scene.rand)(48) as u8;
    match e.state {
        State::FindPlate => {
            let existing = find_near(scene.objects, n.cur, PLATE, 1, true).map(|p| (p.tx, p.ty, p.tz));
            let found = match existing {
                Some(at) => Some((at, false)),
                None => place_plate(scene.objects, scene.dims, scene.rand, n.cur).map(|at| (at, true)),
            };
            let Some((at, created)) = found else {
                // 附近沒有桌子：過一陣子再看。
                e.timer = 120;
                return;
            };
            (e.plate, e.created) = (Some(at), created);
            let frame = (scene.rand)(31) as u8;
            add(scene.objects, FOOD, frame, (at.0, at.1, at.2.saturating_add(1)));
            scene.reshaped = true;
            e.state = State::Eating;
        }
        State::Eating => match closest_food(scene.objects, n.cur) {
            Some(at) => {
                if (scene.rand)(5) == 0 && remove(scene.objects, FOOD, at) {
                    scene.reshaped = true;
                }
                e.eaten = true;
            }
            None => {
                e.state = State::Cleanup;
                e.timer = 12 + (scene.rand)(32) as u8;
            }
        },
        State::Cleanup => {
            if let Some(at) = e.plate.take().filter(|_| e.created) {
                if remove(scene.objects, PLATE, (at.0, at.1)) {
                    scene.reshaped = true;
                }
            }
            e.created = false;
            e.state = if e.eaten { State::Done } else { State::FindPlate };
            if e.state == State::Done {
                e.timer = u8::MAX;
            }
        }
        State::Done => e.timer = u8::MAX,
    }
}

/// 日程結束：桌上剩下的食物與自己放的盤子收掉（Exult `Eat_schedule::ending`）。
pub(crate) fn finish(objects: &mut [Vec<FixedObject>], e: &Eat, at: (u16, u16)) {
    while let Some(food) = closest_food(objects, at) {
        if !remove(objects, FOOD, food) {
            break;
        }
    }
    if let Some(p) = e.plate.filter(|_| e.created) {
        remove(objects, PLATE, (p.0, p.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::ObjKind;
    use crate::state::chunk_index;

    /// 坐在桌邊的人：自己放盤子、擺食物，吃光了收走自己放的盤子，不留東西。
    #[test]
    fn a_diner_sets_a_plate_eats_and_clears_up() {
        use crate::monsters::MonsterInfo;
        let mut m = crate::map::WorldMap { objects: vec![Vec::new(); 192 * 192], ..Default::default() };
        let put = |m: &mut crate::map::WorldMap, shape: u16, at: (u16, u16)| {
            m.objects[chunk_index(at.0, at.1)].push(FixedObject { kind: ObjKind::Loose, tx: at.0, ty: at.1, tz: 0, shape, frame: 0, quality: 0, temporary: false })
        };
        put(&mut m, 971, (101, 100));
        put(&mut m, 873, (98, 100));
        let who = m.spawn_monster(String::new(), 721, 0, (99, 100, 0), 1, &MonsterInfo::default());
        let dims: Dims = std::collections::HashMap::from([(971, (2, 1, 2))]);
        let mut seed = 5u32;
        let mut rand = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        let count = |m: &crate::map::WorldMap, shape: u16| m.objects.iter().flatten().filter(|o| o.shape == shape).count();
        let (mut e, mut seen) = (Eat::default(), (false, false));
        for _ in 0..4000 {
            let mut scene = Scene { objects: &mut m.objects, dims: &dims, rand: &mut rand, reshaped: false };
            step(&m.npcs[who], &mut e, &mut scene);
            seen = (seen.0 || count(&m, PLATE) > 0, seen.1 || count(&m, FOOD) > 0);
            if e.state == State::Done {
                break;
            }
        }
        assert_eq!(seen, (true, true), "盤子與食物都出現過");
        assert_eq!((count(&m, PLATE), count(&m, FOOD)), (0, 0), "吃完收乾淨");
        assert_eq!(count(&m, 971), 1, "桌子還在");
    }

    #[test]
    fn finishing_clears_the_table() {
        let mut objects: Vec<Vec<FixedObject>> = vec![Vec::new(); 192 * 192];
        let put = |objects: &mut Vec<Vec<FixedObject>>, shape: u16, at: (u16, u16)| {
            objects[chunk_index(at.0, at.1)].push(FixedObject { kind: ObjKind::Loose, tx: at.0, ty: at.1, tz: 3, shape, frame: 0, quality: 0, temporary: true })
        };
        put(&mut objects, FOOD, (100, 100));
        put(&mut objects, FOOD, (101, 100));
        put(&mut objects, PLATE, (100, 100));
        let e = Eat { plate: Some((100, 100, 3)), created: true, ..Default::default() };
        finish(&mut objects, &e, (100, 101));
        assert_eq!(objects.iter().flatten().count(), 0);
    }
}
