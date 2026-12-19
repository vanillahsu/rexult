//! 地城：頭上被山頂蓋住的地方（Exult `Map_chunk::setup_dungeon_levels`）。哪些 shape 是山頂
//! 原版寫死在程式裡，取自 Exult `shape_info.txt` 的 `mountain_tops`。

use crate::game::GameKind;
use crate::map::{ShapeInfos, WorldMap};

/// 蛇島的冰洞頂（類型 2）和一般山頂一樣算。
pub fn is_mountain_top(kind: GameKind, shape: u16) -> bool {
    match shape {
        180 | 182 | 183 | 324 | 969 | 983 => true,
        394 | 941 | 436 | 437 | 444 | 448 | 466 | 477 => kind == GameKind::SerpentIsle,
        _ => false,
    }
}

impl WorldMap {
    /// `(x, y)`、高度 `z` 的上方有沒有山頂。
    pub fn in_dungeon(&self, kind: GameKind, infos: &ShapeInfos, (x, y, z): (u16, u16, u8)) -> bool {
        let (cx, cy) = (x / 16, y / 16);
        // 物件座標是佔地的右下角，蓋到這格的可能放在東邊或南邊的 chunk。
        let chunks = (cy..=cy + 1).flat_map(|b| (cx..=cx + 1).map(move |a| (a % 192, b % 192)));
        chunks.into_iter().any(|(a, b)| {
            self.objects.get(usize::from(b) * 192 + usize::from(a)).into_iter().flatten().any(|o| {
                if o.tz <= z || !is_mountain_top(kind, o.shape) {
                    return false;
                }
                // 蛇島 941 的第 0 影格蓋住整個 chunk。
                if o.shape == 941 && o.frame == 0 {
                    return (a, b) == (cx, cy);
                }
                let (xs, ys, _) = infos.dims(o.shape, o.frame);
                let covers = |v: u16, far: u16, tiles: i32| (0..tiles.max(1)).contains(&crate::map::delta(v.into(), far.into()));
                covers(x, o.tx, xs) && covers(y, o.ty, ys)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{FixedObject, ObjKind};

    #[test]
    fn serpent_isle_adds_its_own_mountain_tops() {
        assert!(is_mountain_top(GameKind::BlackGate, 969));
        assert!(!is_mountain_top(GameKind::BlackGate, 941));
        assert!(is_mountain_top(GameKind::SerpentIsle, 941));
    }

    #[test]
    fn only_what_lies_under_a_mountain_top_is_in_a_dungeon() {
        // 右下角在 (17, 17)、查不到尺寸就當一格大。
        let top = FixedObject { kind: ObjKind::Fixed, tx: 17, ty: 17, tz: 5, shape: 969, frame: 0, quality: 0, temporary: false };
        let mut map = WorldMap { objects: vec![Vec::new(); 192 * 192], ..WorldMap::default() };
        map.objects[193].push(top);
        let infos = ShapeInfos::default();
        assert!(map.in_dungeon(GameKind::BlackGate, &infos, (17, 17, 0)));
        assert!(!map.in_dungeon(GameKind::BlackGate, &infos, (16, 17, 0)), "旁邊那格");
        assert!(!map.in_dungeon(GameKind::BlackGate, &infos, (17, 17, 5)), "站在山頂上");
    }
}
