//! 打得壞的物件（上鎖的門與箱子、火藥桶）。原版寫死在程式裡，數值取自 Exult `shape_info.txt`
//! 的 `effective_hps` 與 `Game_object::reduce_health`。

use crate::map::FixedObject;

/// TFA shape 類別：自己帶耐久（存在 quality）的兩種。
const HAS_HP: u8 = 4;
const CONTAINER: u8 = 6;

/// 損毀物件的 usecode 函式（Exult `DestroyObjectsUsecode`），事件是「武器」。
pub const DESTROY_USECODE: u16 = 0x626;
pub const WEAPON_EVENT: i64 = 4;

/// 沒有自帶耐久的物件查表；0 = 打不壞。
fn table(shape: u16, frame: u8, quality: u8) -> u8 {
    match shape {
        522 if quality == 0 || quality == 255 => 4,
        270 | 376 if quality == 0 && matches!(frame, 0..=2 | 8..=10 | 16..=18) => 6,
        432 | 433 if quality == 0 && matches!(frame, 0..=2 | 4..=6) => 6,
        704 => 4,
        _ => 0,
    }
}

/// 還要多少傷害才會壞；0 = 打不壞。
pub fn hit_points(class: u8, o: &FixedObject) -> u8 {
    if matches!(class, HAS_HP | CONTAINER) && o.quality > 0 {
        o.quality
    } else {
        table(o.shape, o.frame, o.quality)
    }
}

/// 閃電與靈體傷害不傷物件（Exult `reduce_health`）。
const HARMLESS: [i64; 2] = [3, 4];

/// usecode／script 直接扣物件的生命：`has_hp` 是自己帶耐久（存在 quality）的類別。
/// 回傳 `true` 代表壞了，呼叫端要跑損毀 usecode。
pub fn wound(has_hp: bool, shape: u16, frame: u8, quality: &mut u8, amount: i64, kind: i64) -> bool {
    let hp = if has_hp && *quality > 0 { *quality } else { table(shape, frame, *quality) };
    if hp == 0 || amount <= 0 || HARMLESS.contains(&kind) {
        return false;
    }
    if amount >= i64::from(hp) {
        return true;
    }
    if has_hp {
        *quality = (i64::from(hp) - amount) as u8;
    }
    false
}

/// 打 `o` 一下；回傳它是不是壞了。自帶耐久的會累積傷害，其他的要一下就打穿。
pub fn strike(class: u8, o: &mut FixedObject, strength: i64, weapon: i64, roll: &mut dyn FnMut(u32) -> u32) -> bool {
    let hp = i64::from(hit_points(class, o));
    if hp == 0 {
        return false;
    }
    let mut up_to = |n: i64| if n > 0 { 1 + i64::from(roll(n.min(1000) as u32)) } else { 0 };
    let damage = if weapon >= 127 { 127 } else { up_to(strength / 3) + up_to(weapon) };
    if damage >= hp {
        return true;
    }
    if matches!(class, HAS_HP | CONTAINER) && damage > 0 {
        o.quality = (hp - damage) as u8;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wounds_wear_down_objects_that_keep_their_own_health() {
        let mut q = 30;
        assert!(!wound(true, 1, 0, &mut q, 10, 0));
        assert_eq!(q, 20);
        assert!(!wound(true, 1, 0, &mut q, 50, 3));
        assert!(wound(true, 1, 0, &mut q, 20, 0));
        let mut none = 0;
        assert!(!wound(false, 1, 0, &mut none, 99, 0));
    }
    use crate::map::ObjKind;

    fn object(shape: u16, frame: u8, quality: u8) -> FixedObject {
        FixedObject { kind: ObjKind::Loose, tx: 0, ty: 0, tz: 0, shape, frame, quality, temporary: false }
    }

    #[test]
    fn doors_need_one_blow_but_chests_wear_down() {
        let mut max = |n: u32| n - 1;
        let mut door = object(376, 2, 0);
        assert!(!strike(2, &mut door, 3, 2, &mut max), "1 + 2 打不穿 6");
        assert_eq!(hit_points(2, &door), 6, "門不累積傷害");
        assert!(strike(2, &mut door, 9, 3, &mut max));
        let mut chest = object(522, 0, 0);
        assert!(!strike(6, &mut chest, 3, 2, &mut max));
        assert_eq!(hit_points(6, &chest), 1);
        assert!(strike(6, &mut chest, 0, 1, &mut max));
        // 騎士試煉入口的箱子 quality 241 是耐久不是鎖：要打很多下才破，每下都累積。
        let mut tough = object(522, 1, 241);
        assert_eq!(hit_points(6, &tough), 241);
        let mut blows = 0;
        while !strike(6, &mut tough, 30, 10, &mut max) {
            blows += 1;
            assert!(blows < 100, "最後總會打破");
        }
        assert!(blows > 5, "不是一兩下就破");
        // 要鑰匙的門（quality 是鑰匙編號）和魔法鎖的打不壞。
        assert_eq!(hit_points(2, &object(376, 2, 7)), 0);
        assert_eq!(hit_points(2, &object(376, 3, 0)), 0);
    }
}
