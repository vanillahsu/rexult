//! 施法條件（Exult 的 `Spellbook_object::can_do_spell`／`do_spell`）：法力、等級與藥材。

use crate::game::GameKind;
use crate::items::{flatten, list_mut, node};
use crate::state::{units, Item};

/// 藥材的 shape；影格就是藥材種類（下面旗標的 bit 順序）。
pub const REAGENT_SHAPE: u16 = 842;

const BP: u16 = 1; // 黑珍珠
const BM: u16 = 2; // 血苔
const NS: u16 = 4; // 龍葵
const MR: u16 = 8; // 曼德拉草根
const GR: u16 = 16; // 大蒜
const GN: u16 = 32; // 人參
const SS: u16 = 64; // 蜘蛛絲
const SA: u16 = 128; // 硫磺灰
const BS: u16 = 256; // 血卵
const SC: u16 = 512; // 蛇鱗
const WH: u16 = 1024; // 蠕蟲之心

#[rustfmt::skip]
const BG: [u16; 72] = [
    0, 0, 0, 0, 0, 0, 0, 0,
    GR|GN|MR, GR|GN, NS|SS, GR|SS, SA|SS, SA, NS, GR|GN,
    BM|SA, BP|MR, BP|SA, MR|SA, GR|GN|MR, GR|GN|SA, BP|BM|MR, BM|NS|MR|SA|BP|SS,
    GR|NS|SA, GR|GN|SS, NS|MR|BM, SA|GN|GR|MR, NS|SS, NS|MR, BP|NS|BM, NS|SS|BP,
    SS|MR, BP|SA|MR, MR|BP|BM, GR|MR|NS|SA, MR|BP|BM, BM|SA, BM|MR|NS|SS|SA, BM|SA,
    BP|NS|SS, MR|GR|BM, GR|BP|SA|SS, BM|BP|MR|SA, GN|SS|MR|GR, NS|BM, BP|SA|SS, GN|NS|SS,
    GR|MR|NS, SA|SS|BM|GN|NS|MR, BP|MR|SS|SA, SA|BP|BM, MR|NS|SA|BM, NS|SS|BP, GN|SS|BP, BM|SA|MR,
    MR|SS, BP|NS|SA, BM|BP|MR|SS|SA, BP|MR|SS|SA, BM|MR|NS|SA, BP|NS|SS|MR, BP|GN|MR, GR|GN|MR|SS,
    BP|BM|GR|GN|MR|NS|SS|SA, BM|MR|NS|SA, GR|GN|MR|NS|BM, MR|NS|BM|BP, GR|GN|SS|SA, BM|GR|MR, BP|MR|NS, BM|GR|MR,
];

#[rustfmt::skip]
const SI: [u16; 72] = [
    GR|GN|MR, GR|GN, NS|SS, GR|SS, SA|SS, SA, NS, BP|BM|MR,
    GR|GN, BM|SA, NS|SA, BP|SA|WH, MR|SA, GR|GN|SS, GR|GN|MR, GR|GN|SA,
    GR|GN|WH, GR|NS|SA, BP|MR, BP|GR, GR|GN|MR|SA, NS|SS, BP|NS|SS, BP|MR|SA,
    BM|MR, GR|SS, MR|SA, SA|BM|GR|MR|SS|SC, GR|MR|NS|SA, BM|SA, BP|SS, BM|SA,
    MR|SS, BP|GR|SS|SA, BM|BP|MR|SA, GR|GN|MR|SS, BM|NS, GN|NS|SS, SA|BM|MR|NS|SS, BP|GR|MR|SA,
    BP|NS|SS, GR|MR|NS, GR|MR|NS, BP|WH|SS|SA, BP|WH|MR|SS|SA, BM|BP|WH|SA, BM|GN|SA, MR|SA|SS|SC,
    BP|MR|SS|SA, BM|MR|NS|SA, GR|GN, BP|GN|MR, BM|NS|SA, GR|GN|MR|SS, BP|BM|MR|SS, BP|MR|SA,
    WH|SS, BS|BP|NS|SA, BM|BP|MR|SS|SA, BM|BP|MR, BM|GR|SS|WH|SC, BM|BP|GR|SS|WH|SC, GR|MR|SA, BP|BS|MR|NS,
    BM|MR|NS|SA, BM|BS|GR|GN|MR|NS, BP|BM|MR|NS, BM|BS|BP|NS|SA, BP|GR|MR|SS|SA, BM|GR|MR|SS, BM|GR|MR, NS|SA|WH|SC|BS,
];

/// 法力消耗：黑門 = 圈數（第 0 圈免費），蛇島 = 圈數 + 1。
pub fn mana_cost(kind: GameKind, spell: usize) -> i64 {
    (spell / 8) as i64 + i64::from(kind == GameKind::SerpentIsle)
}

/// 這個法術要哪幾種藥材（影格編號）。
pub fn reagents(kind: GameKind, spell: usize) -> Vec<u8> {
    let table = if kind == GameKind::SerpentIsle { &SI } else { &BG };
    let flags = table.get(spell).copied().unwrap_or(0);
    (0..11u8).filter(|r| flags >> r & 1 != 0).collect()
}

/// 這個法術還能放幾次（Exult `Spellbook_gump::set_avail`）：需要的藥材裡存量最少的那一種；
/// 不需要藥材或戴著藥材戒指就是 [`UNLIMITED`]。
pub fn castable(kind: GameKind, items: &[Item], spell: usize, ring: bool) -> u32 {
    if ring {
        return UNLIMITED;
    }
    let count = |frame: u8| flatten(items).1.iter().filter_map(|p| node(items, p)).filter(|i| i.shape == REAGENT_SHAPE && i.frame == frame).map(|i| u32::from(units(i.shape, i.quantity))).sum::<u32>();
    reagents(kind, spell).into_iter().map(count).min().unwrap_or(UNLIMITED)
}

/// 「無限」：Exult 用 10000，顯示到 1000 以上就算無限。
pub const UNLIMITED: u32 = 10_000;

/// 蛇島的藥材戒指（shape 296 影格 3）戴在手指上時不需要、也不消耗藥材；法力與等級照算。
/// 依 Exult `shape_info.txt` 的 `:296/3/-1/…/1`，黑門沒有這種裝備。
pub fn reagent_ring(kind: GameKind, worn: Option<(u16, u8)>) -> bool {
    kind == GameKind::SerpentIsle && worn == Some((296, 3))
}

fn find(items: &[Item], shape: u16, frame: u8) -> Option<Vec<usize>> {
    flatten(items).1.into_iter().find(|p| node(items, p).is_some_and(|i| i.shape == shape && i.frame == frame && units(i.shape, i.quantity) > 0))
}

/// 身上（含袋子裡）缺的藥材。
pub fn missing(items: &[Item], need: &[u8]) -> Vec<u8> {
    need.iter().copied().filter(|&f| find(items, REAGENT_SHAPE, f).is_none()).collect()
}

/// 扣掉一份藥材；整疊用完時回傳（所在清單的路徑, 原本的索引）。
pub fn take_one(items: &mut Vec<Item>, frame: u8) -> Option<(Vec<usize>, usize)> {
    let path = find(items, REAGENT_SHAPE, frame)?;
    let (&last, parent) = path.split_last()?;
    let list = list_mut(items, parent)?;
    if list[last].quantity > 1 {
        list[last].quantity -= 1;
        None
    } else {
        list.remove(last);
        Some((parent.to_vec(), last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reagent_ring_only_in_serpent_isle() {
        assert!(reagent_ring(GameKind::SerpentIsle, Some((296, 3))));
        assert!(!reagent_ring(GameKind::SerpentIsle, Some((296, 0))));
        assert!(!reagent_ring(GameKind::BlackGate, Some((296, 3))));
        assert!(!reagent_ring(GameKind::SerpentIsle, None));
    }

    #[test]
    fn reagents_are_found_in_bags_and_consumed() {
        let bag = Item { children: vec![Item::new(REAGENT_SHAPE, 4, 1)], ..Item::new(802, 0, 1) };
        let mut inv = vec![Item::new(REAGENT_SHAPE, 5, 2), bag];
        let need = reagents(GameKind::BlackGate, 9); // 大蒜、人參
        assert_eq!(need, [4, 5]);
        assert!(missing(&inv, &need).is_empty());
        assert_eq!(take_one(&mut inv, 5), None);
        assert_eq!(take_one(&mut inv, 4), Some((vec![1], 0)));
        assert_eq!(missing(&inv, &need), [4]);
        assert_eq!(inv[0].quantity, 1);
    }

    #[test]
    fn castable_counts_the_scarcest_reagent() {
        let inv = vec![Item::new(REAGENT_SHAPE, 4, 5), Item::new(REAGENT_SHAPE, 5, 2)];
        // 第 1 圈的 `GR|GN`（大蒜 4、人參 5）：人參只有 2。
        assert_eq!(castable(GameKind::BlackGate, &inv, 9, false), 2);
        assert_eq!(castable(GameKind::BlackGate, &inv, 9, true), UNLIMITED);
        assert_eq!(castable(GameKind::BlackGate, &inv, 0, false), UNLIMITED);
        assert_eq!(castable(GameKind::BlackGate, &[], 9, false), 0);
    }

    #[test]
    fn costs_differ_between_games() {
        assert_eq!(mana_cost(GameKind::BlackGate, 0), 0);
        assert!(reagents(GameKind::BlackGate, 0).is_empty());
        assert_eq!(mana_cost(GameKind::SerpentIsle, 0), 1);
        assert!(!reagents(GameKind::SerpentIsle, 0).is_empty());
    }
}
