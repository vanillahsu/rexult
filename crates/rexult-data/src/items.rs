//! 巢狀的隨身物品（袋中袋）。
//!
//! usecode VM 看到的是攤平的清單（`(shape, frame, q)`），這樣 `count_objects`、`get_cont_items`
//! 之類自然會找到袋子裡的東西（Exult 的 `Container_game_object::count_objects` 也是遞迴的）。
//! 執行前用 [`flatten`] 記下每一筆在樹裡的位置，執行後用 [`reconcile`] 套回。

use crate::game::GameKind;
use crate::state::{units, Item};

pub type Flat = crate::vm::ItemEntry;

/// 前序攤平；回傳清單與每一筆的路徑（各層的索引）。
pub fn flatten(items: &[Item]) -> (Vec<Flat>, Vec<Vec<usize>>) {
    fn walk(items: &[Item], prefix: &mut Vec<usize>, out: &mut (Vec<Flat>, Vec<Vec<usize>>)) {
        for (i, it) in items.iter().enumerate() {
            prefix.push(i);
            out.0.push((it.shape, it.frame, it.quantity, it.quality));
            out.1.push(prefix.clone());
            walk(&it.children, prefix, out);
            prefix.pop();
        }
    }
    let mut out = Default::default();
    walk(items, &mut Vec::new(), &mut out);
    out
}

/// [`flatten`] 出來的清單裡，哪幾個是別人的。
pub fn owned_entries(items: &[Item], paths: &[Vec<usize>]) -> Vec<usize> {
    let owned = |path: &[usize]| {
        let (&last, parents) = path.split_last()?;
        let list = parents.iter().try_fold(items, |list, &i| list.get(i).map(|it| it.children.as_slice()))?;
        list.get(last).map(|it| it.owned)
    };
    paths.iter().enumerate().filter(|(_, p)| owned(p) == Some(true)).map(|(at, _)| at).collect()
}

/// 連容器裡的一起，拿掉外形在 `shapes` 裡的東西；回傳拿掉了幾件。
pub fn strip(items: &mut Vec<Item>, shapes: &std::collections::HashSet<u16>) -> usize {
    let before = items.len();
    items.retain(|it| !shapes.contains(&it.shape));
    before - items.len() + items.iter_mut().map(|it| strip(&mut it.children, shapes)).sum::<usize>()
}

/// 把 VM 改過的攤平清單套回樹：`q == 0` 代表拿掉（容器連內容物一起）、超出原長度的是新增（放最上層）。
pub fn reconcile(items: &mut Vec<Item>, flat: &[Flat], paths: &[Vec<usize>]) {
    // 由後往前：子物件先於父物件、後面的兄弟先於前面的，索引不會跑掉。
    for (path, &(shape, frame, q, quality)) in paths.iter().zip(flat).rev() {
        let Some((&last, parent)) = path.split_last() else { continue };
        let Some(list) = list_mut(items, parent) else { continue };
        if last >= list.len() {
            continue;
        }
        if q == 0 {
            list.remove(last);
        } else {
            let it = &mut list[last];
            (it.shape, it.frame, it.quantity, it.quality) = (shape, frame, q, quality);
        }
    }
    items.extend(flat.iter().skip(paths.len()).filter(|f| f.2 > 0).map(|&(s, f, q, quality)| Item { quality, ..Item::new(s, f, q) }));
}

/// 法術書內容與 quality 掛在物品節點上，而 VM 只看得到 `(shape, frame, 數量)`。usecode 把東西
/// 從一份清單移到另一份時，先收下被拿掉的那件身上的資料（套回清單前呼叫）……
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extra {
    pub shape: u16,
    pub quality: u8,
    pub circles: Option<[u8; 9]>,
    /// 整個容器被移走時，裡面的東西。
    pub children: Vec<Item>,
    /// 被移走的是世界上的容器：它的內容是第幾份清單。
    pub from: Option<usize>,
}

impl Extra {
    pub fn is_empty(&self) -> bool {
        self.quality == 0 && self.circles.is_none() && self.children.is_empty()
    }
}

/// `list` 底下沒有被逐件搬走的東西（逐件搬走的會自己出現在別份清單裡，不能重複帶）。
fn staying(list: &[Item], path: &[usize], flat: &[Flat], paths: &[Vec<usize>]) -> Vec<Item> {
    let gone = |p: &[usize]| paths.iter().zip(flat).any(|(q, f)| q == p && f.2 == 0);
    list.iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let at = [path, &[i]].concat();
            (!gone(&at)).then(|| Item { children: staying(&it.children, &at, flat, paths), ..it.clone() })
        })
        .collect()
}

pub fn removed_extras(tree: &[Item], flat: &[Flat], paths: &[Vec<usize>], pool: &mut Vec<Extra>) {
    let gone = paths.iter().zip(flat).filter(|(_, f)| f.2 == 0).filter_map(|(p, _)| Some((p, node(tree, p)?)));
    pool.extend(gone.map(|(p, i)| Extra { shape: i.shape, quality: i.quality, circles: i.circles, children: staying(&i.children, p, flat, paths), from: None }).filter(|e| !e.is_empty()));
}

/// ……再交給這次新出現的同款物品（套回清單後呼叫）。
pub fn adopt_extras(tree: &mut [Item], flat: &[Flat], paths: &[Vec<usize>], pool: &mut Vec<Extra>) {
    let added = flat.iter().skip(paths.len()).filter(|f| f.2 > 0).count();
    for it in tree.iter_mut().rev().take(added) {
        if let Some(k) = pool.iter().position(|e| e.shape == it.shape) {
            let e = pool.remove(k);
            // VM 給了 quality 就用它的；沒有才沿用舊物品的。
            if it.quality == 0 {
                it.quality = e.quality;
            }
            it.circles = e.circles;
            if it.children.is_empty() {
                it.children = e.children;
            }
        }
    }
}

pub const BOOK_SHAPE: u16 = 761;

/// 雙擊要先跑 usecode、不直接開視窗的容器（Exult `shape_info.txt` 的 `frame_powers`：
/// 蛇島 quality 249–255 的箱子）。
pub fn forces_usecode(kind: GameKind, shape: u16, quality: u8) -> bool {
    kind == GameKind::SerpentIsle && shape == 800 && quality >= 249
}

/// 穿上、脫下時要跑 usecode 的東西（Exult `shape_info.txt` 的 `usecode_events`）：
/// 魔法戒指、點著的光源，蛇島的黑劍等任務物品。
pub fn has_readied_usecode(kind: GameKind, shape: u16) -> bool {
    match kind {
        GameKind::BlackGate => matches!(shape, 296..=298 | 338 | 701),
        GameKind::SerpentIsle => matches!(shape, 209 | 296 | 338 | 701 | 806 | 990 | 996 | 1001 | 1013),
    }
}

/// 上鎖的容器打不開、放不進東西（Exult `shape_info.txt` 的 `locked_containers`）：
/// `locked chest`(522)、黑門的 `sealed box`(798)、蛇島的上鎖骨灰罈(914)。鑰匙的 usecode 會換掉 shape。
pub fn is_locked(kind: GameKind, shape: u16) -> bool {
    shape == 522 || shape == if kind == GameKind::BlackGate { 798 } else { 914 }
}

/// VM 不知道哪些東西能疊：同款的兩件會被併成數量 2。不能疊的拆回一件一件（接在同一份清單後面）。
pub fn split_unstackable(items: &mut Vec<Item>, stackable: &dyn Fn(u16) -> bool) {
    let mut extra = Vec::new();
    for it in items.iter_mut() {
        split_unstackable(&mut it.children, stackable);
        if it.quantity > 1 && !stackable(it.shape) {
            let copies = it.quantity - 1;
            it.quantity = 1;
            extra.extend((0..copies).map(|_| Item { children: Vec::new(), circles: None, ..it.clone() }));
        }
    }
    items.extend(extra);
}

/// 一份清單與它交給 VM 再拿回來的攤平結果。
pub struct Synced {
    pub items: Vec<Item>,
    pub flat: Vec<Flat>,
    pub paths: Vec<Vec<usize>>,
}

/// 把 VM 的結果套回所有清單。一定要先從每一份收下被拿掉的書，再開始套，
/// 書才能從任何一份清單移到任何另一份。`pool` 可以先放世界裡被拿掉的書，剩下的也留在裡面。
pub fn apply_lists(lists: &mut [Synced], pool: &mut Vec<Extra>) {
    for l in lists.iter() {
        removed_extras(&l.items, &l.flat, &l.paths, pool);
    }
    for l in lists.iter_mut() {
        reconcile(&mut l.items, &l.flat, &l.paths);
    }
    // 移走的世界容器：有人接手才把內容拿過去，沒有就原地不動。
    for e in pool.iter_mut() {
        let taken = lists.iter().any(|l| l.flat.iter().skip(l.paths.len()).any(|f| f.0 == e.shape && f.2 > 0));
        if let Some(list) = e.from.filter(|_| taken).and_then(|i| lists.get_mut(i)) {
            e.children = std::mem::take(&mut list.items);
        }
    }
    for l in lists.iter_mut() {
        adopt_extras(&mut l.items, &l.flat, &l.paths, pool);
    }
}

/// `path` 指到的物品的內容清單；空路徑就是最上層。
pub fn list_mut<'a>(items: &'a mut Vec<Item>, path: &[usize]) -> Option<&'a mut Vec<Item>> {
    path.iter().try_fold(items, |list, &i| list.get_mut(i).map(|it| &mut it.children))
}

pub fn list<'a>(items: &'a [Item], path: &[usize]) -> Option<&'a [Item]> {
    path.iter().try_fold(items, |list, &i| list.get(i).map(|it| it.children.as_slice()))
}

pub fn node<'a>(items: &'a [Item], path: &[usize]) -> Option<&'a Item> {
    let (&last, parent) = path.split_last()?;
    list(items, parent)?.get(last)
}

/// 重量（含內容物）。`weights` 是每個 shape 的重量。
pub fn weight(it: &Item, weights: &[u8]) -> i64 {
    if is_hidden(it.shape) {
        return 0;
    }
    let own = weights.get(it.shape as usize).copied().unwrap_or(0) as i64 * units(it.shape, it.quantity).max(1) as i64;
    own + total_weight(&it.children, weights)
}

pub fn total_weight(items: &[Item], weights: &[u8]) -> i64 {
    items.iter().map(|i| weight(i, weights)).sum()
}

/// 有沒有這個 shape（含袋子裡面）。
pub fn contains_shape(items: &[Item], shape: u16) -> bool {
    items.iter().any(|i| i.shape == shape || contains_shape(&i.children, shape))
}

/// 清單 `list_path` 的第 `n` 件被拿走後，另一個路徑 `path` 要怎麼改；
/// 回傳 `None` 表示 `path` 就在被拿走的那件裡面（或就是它）。
pub fn path_after_remove(path: &[usize], list_path: &[usize], n: usize) -> Option<Vec<usize>> {
    let mut out = path.to_vec();
    if path.len() > list_path.len() && path.starts_with(list_path) {
        let k = list_path.len();
        if path[k] == n {
            return None;
        }
        if path[k] > n {
            out[k] -= 1;
        }
    }
    Some(out)
}

/// 能不能放進某個容器（Exult `Container_game_object::add`）：同一種 shape 不能互裝；
/// 體積超過容器上限（0 = 不限）放不下。
pub fn can_put(container: u16, content: &[Item], item: u16, volumes: &[u8]) -> bool {
    let vol = |s: u16| volumes.get(s as usize).copied().unwrap_or(0) as i64;
    let max = vol(container);
    container != item && (max == 0 || content.iter().filter(|i| !is_hidden(i.shape)).map(|i| vol(i.shape)).sum::<i64>() + vol(item) <= max)
}

/// 背包的外形。
pub const BACKPACK_SHAPE: u16 = 801;

/// 聖者的背包還放不放得下 `item`。我們的「背包」清單是背包（801）裡的東西提到最上層再加身上
/// 穿的，所以最上層沒穿著的東西合計不能超過背包的體積。沒有背包時不限。
/// `worn` 是穿著的外形，`stacks` 表示 `item` 能併進現有的一疊（不多佔地方）。
pub fn pack_has_room(items: &[Item], worn: &[u16], item: u16, stacks: bool, volumes: &[u8]) -> bool {
    let vol = |s: u16| volumes.get(s as usize).copied().unwrap_or(0) as i64;
    if !items.iter().any(|i| i.shape == BACKPACK_SHAPE) || stacks && items.iter().any(|i| i.shape == item) {
        return true;
    }
    let mut worn = worn.to_vec();
    let used: i64 = items
        .iter()
        .filter(|i| i.shape != BACKPACK_SHAPE && !is_hidden(i.shape))
        .filter(|i| worn.iter().position(|&w| w == i.shape).map(|k| worn.swap_remove(k)).is_none())
        .map(|i| vol(i.shape))
        .sum();
    used + vol(item) <= vol(BACKPACK_SHAPE)
}

/// 遊戲內部用、畫面上不顯示的東西：usecode 的隱藏容器（486）與巡邏標記（607）。
/// 資料照樣保留（usecode 可能會查），只是不列在視窗裡、不算重量。
pub fn is_hidden(shape: u16) -> bool {
    shape == 486 || shape == crate::map::PATH_MARK_SHAPE
}

/// 開局整理：背包（801）裡的東西提到最上層（我們的「背包」視窗顯示的就是這一層），
/// 其他袋子保持原樣。
pub fn lift_backpack(items: Vec<Item>) -> Vec<Item> {
    let mut out = Vec::new();
    for mut it in items {
        if it.shape == 801 {
            let kids = std::mem::take(&mut it.children);
            out.push(it);
            out.extend(lift_backpack(kids));
        } else {
            out.push(it);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backpack_has_a_volume_limit() {
        let mut volumes = vec![0; 1024];
        (volumes[usize::from(BACKPACK_SHAPE)], volumes[592], volumes[644]) = (150, 100, 2);
        let items = [Item::new(BACKPACK_SHAPE, 0, 1), Item::new(592, 0, 1), Item::new(644, 0, 5)];
        assert!(!pack_has_room(&items, &[], 592, false, &volumes), "兩件大的放不下");
        assert!(pack_has_room(&items, &[592], 592, false, &volumes), "穿著的不佔背包");
        assert!(pack_has_room(&items[1..], &[], 592, false, &volumes), "沒有背包不限");
        assert!(pack_has_room(&items, &[], 644, true, &volumes));
    }

    #[test]
    fn merged_unstackables_are_split() {
        let mut v = vec![Item::new(644, 0, 5), Item { circles: Some([1; 9]), ..Item::new(BOOK_SHAPE, 0, 3) }];
        split_unstackable(&mut v, &|s| s == 644);
        assert_eq!(v.iter().map(|i| (i.shape, i.quantity)).collect::<Vec<_>>(), [(644, 5), (BOOK_SHAPE, 1), (BOOK_SHAPE, 1), (BOOK_SHAPE, 1)]);
        assert_eq!(v[1].circles, Some([1; 9]));
    }

    #[test]
    fn book_keeps_spells_when_usecode_moves_it() {
        let chest = vec![Item { circles: Some([3; 9]), quality: 7, ..Item::new(BOOK_SHAPE, 0, 1) }];
        let (mut cflat, cpaths) = flatten(&chest);
        cflat[0].2 = 0;
        // 背包排在箱子前面處理，和遊戲一樣。
        let mut lists = [Synced { items: Vec::new(), flat: vec![(BOOK_SHAPE, 0, 1, 0)], paths: Vec::new() }, Synced { items: chest, flat: cflat, paths: cpaths }];
        let mut pool = Vec::new();
        apply_lists(&mut lists, &mut pool);
        assert!(lists[1].items.is_empty() && pool.is_empty());
        assert_eq!((lists[0].items[0].circles, lists[0].items[0].quality), (Some([3; 9]), 7));
    }

    #[test]
    fn containers_keep_their_contents_when_usecode_moves_them() {
        let held = vec![Item::new(644, 0, 30), Item::new(641, 0, 1)];
        // 地上的袋子給了人：內容在另一份清單（從世界上的袋子來的）。
        let (hflat, hpaths) = flatten(&held);
        let mut lists = [Synced { items: Vec::new(), flat: vec![(802, 0, 1, 0)], paths: Vec::new() }, Synced { items: held.clone(), flat: hflat, paths: hpaths }];
        let mut pool = vec![Extra { shape: 802, from: Some(1), ..Default::default() }];
        apply_lists(&mut lists, &mut pool);
        assert_eq!(lists[0].items[0].children, held);
        assert!(lists[1].items.is_empty());
        // 沒有人接手（只是被拿掉）：內容留在原處。
        let (hflat, hpaths) = flatten(&held);
        let mut lists = [Synced { items: held.clone(), flat: hflat, paths: hpaths }];
        apply_lists(&mut lists, &mut vec![Extra { shape: 802, from: Some(0), ..Default::default() }]);
        assert_eq!(lists[0].items, held);
        // 身上的袋子整個交出去；裡面有一件另外搬走了，不能變成兩件。
        let pack = vec![bag(802, held.clone())];
        let (mut pflat, ppaths) = flatten(&pack);
        (pflat[0].2, pflat[2].2) = (0, 0);
        let mut lists = [Synced { items: pack, flat: pflat, paths: ppaths }, Synced { items: Vec::new(), flat: vec![(802, 0, 1, 0), (641, 0, 1, 0)], paths: Vec::new() }];
        apply_lists(&mut lists, &mut Vec::new());
        assert!(lists[0].items.is_empty());
        let got: Vec<_> = lists[1].items.iter().map(|i| (i.shape, i.children.iter().map(|c| c.shape).collect::<Vec<_>>())).collect();
        assert_eq!(got, [(802, vec![644]), (641, vec![])]);
    }

    fn bag(shape: u16, children: Vec<Item>) -> Item {
        Item { children, ..Item::new(shape, 0, 1) }
    }

    fn sample() -> Vec<Item> {
        vec![Item::new(644, 0, 5), bag(802, vec![Item::new(641, 0, 253), bag(801, vec![Item::new(595, 0, 1)])]), Item::new(377, 0, 1)]
    }

    #[test]
    fn reconcile_edits_in_place_removes_and_appends() {
        let mut items = sample();
        let (mut flat, paths) = flatten(&items);
        assert_eq!(flat.iter().map(|f| f.0).collect::<Vec<_>>(), [644, 802, 641, 801, 595, 377]);
        reconcile(&mut items, &flat, &paths);
        assert_eq!(items, sample(), "沒改就不變");
        flat[2].2 = 0; // 袋裡的鑰匙被拿走
        flat[4].1 = 3; // 袋中袋裡的東西換影格
        flat.push((700, 0, 2, 0));
        reconcile(&mut items, &flat, &paths);
        assert_eq!(items[1].children, vec![bag(801, vec![Item::new(595, 3, 1)])]);
        assert_eq!(items.last(), Some(&Item::new(700, 0, 2)));
        // 整個袋子被拿走，內容物一起沒了。
        let (mut flat, paths) = flatten(&items);
        flat[1].2 = 0;
        reconcile(&mut items, &flat, &paths);
        assert_eq!(items.iter().map(|i| i.shape).collect::<Vec<_>>(), [644, 377, 700]);
    }

    #[test]
    fn weight_rules_and_paths() {
        let mut w = vec![0u8; 1024];
        w[644] = 1;
        w[802] = 4;
        w[641] = 1;
        assert_eq!(total_weight(&sample(), &w), 5 + 4 + 1);
        assert!(contains_shape(&sample(), 595));
        assert!(!can_put(802, &[], 802, &w), "同 shape 不能互裝");
        assert!(can_put(801, &[], 802, &[0u8; 1024]));
        assert_eq!(path_after_remove(&[2, 0], &[], 1), Some(vec![1, 0]));
        assert_eq!(path_after_remove(&[1, 0], &[], 1), None);
        assert_eq!(path_after_remove(&[1, 0], &[1], 0), None);
        assert_eq!(path_after_remove(&[0], &[], 1), Some(vec![0]));
    }

    #[test]
    fn usecode_changes_keep_what_the_player_put_away() {
        let mut items = vec![Item { stowed: true, ..Item::new(604, 0, 1) }];
        let (flat, paths) = flatten(&items);
        reconcile(&mut items, &flat, &paths);
        assert!(items[0].stowed);
    }
}
