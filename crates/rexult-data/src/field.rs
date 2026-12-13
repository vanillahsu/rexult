//! 地上的危險力場（Exult `Field_object`）：火焰、營火、鐵蒺藜。毒與睡眠力場需要中毒／睡著狀態。

use crate::map::{ShapeInfos, WorldMap, CHUNKS_PER_SIDE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Fire,
    Caltrops,
}

/// `shape`／`frame` 是哪種力場（Exult `shape_info.txt` 的 `field_type`）。
pub fn kind(serpent_isle: bool, shape: u16, frame: u8) -> Option<Field> {
    match shape {
        895 => Some(Field::Fire),
        561 if serpent_isle => Some(Field::Fire),
        // 營火熄了（影格 0）就不燙。
        825 if frame != 0 => Some(Field::Fire),
        756 => Some(Field::Caltrops),
        _ => None,
    }
}

/// 一次傷害。`roll(n)` 回傳 `0..n`。
pub fn damage(field: Field, intelligence: i64, roll: &mut dyn FnMut(u32) -> u32) -> i64 {
    match field {
        Field::Fire => 2 + roll(3) as i64,
        // 夠機靈就避得開。
        Field::Caltrops if intelligence < roll(40) as i64 => 1 + roll(2) as i64,
        Field::Caltrops => 0,
    }
}

/// 站在 `(x, y, z)` 的人踩到哪種力場。
pub fn under(map: &WorldMap, infos: &ShapeInfos, serpent_isle: bool, (x, y, z): (u16, u16, u8)) -> Option<Field> {
    // 物件以右下角定位、往左上延伸，所以要看到右邊與下面的 chunk。
    let chunks = |v: u16| [v as usize / 16, (v as usize + 7) / 16];
    let [cx0, cx1] = chunks(x);
    let [cy0, cy1] = chunks(y);
    for cy in cy0..=cy1.min(CHUNKS_PER_SIDE - 1) {
        for cx in cx0..=cx1.min(CHUNKS_PER_SIDE - 1) {
            for o in map.objects.get(cy * CHUNKS_PER_SIDE + cx).into_iter().flatten() {
                let Some(field) = kind(serpent_isle, o.shape, o.frame) else { continue };
                let (xs, ys, _) = infos.dims(o.shape, o.frame);
                let inside = |p: u16, origin: u16, size: i32| (p as i32) <= origin as i32 && (p as i32) > origin as i32 - size.max(1);
                if o.tz == z && inside(x, o.tx, xs) && inside(y, o.ty, ys) {
                    return Some(field);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_hurt_as_in_exult() {
        assert_eq!(kind(false, 561, 0), None, "黑門的 561 不是火");
        assert_eq!(kind(true, 561, 0), Some(Field::Fire));
        assert_eq!(kind(false, 825, 0), None, "熄掉的營火");
        assert_eq!(damage(Field::Fire, 30, &mut |n| n - 1), 4);
        assert_eq!(damage(Field::Caltrops, 39, &mut |n| n - 1), 0);
        assert_eq!(damage(Field::Caltrops, 10, &mut |n| n - 1), 2);
    }
}
