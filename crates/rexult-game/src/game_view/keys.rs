//! Exult 預設按鍵裡（`data/bg/defaultkeys.txt`）和我們的按鍵不衝突的那些。

use super::*;

/// 懷錶（蛇島的和算盤同一個外形，靠影格分）與六分儀。
const BG_WATCH: (u16, Option<u8>) = (159, None);
const SI_WATCH: (u16, Option<u8>) = (675, Some(21));
pub(super) const SEXTANT: (u16, Option<u8>) = (650, None);

pub(super) fn watch(is_si: bool) -> (u16, Option<u8>) {
    if is_si {
        SI_WATCH
    } else {
        BG_WATCH
    }
}

/// 外形（和影格）相符的東西在清單裡的索引路徑（含袋子裡面）。
fn path_of(items: &[Item], wanted: (u16, Option<u8>)) -> Option<Vec<usize>> {
    if let Some(i) = items.iter().position(|i| i.shape == wanted.0 && wanted.1.is_none_or(|f| i.frame == f)) {
        return Some(vec![i]);
    }
    items.iter().enumerate().find_map(|(i, it)| {
        let mut p = path_of(&it.children, wanted)?;
        p.insert(0, i);
        Some(p)
    })
}

impl GameView {
    /// 使用聖者身上的某樣東西。
    pub(super) fn use_carried(&mut self, wanted: (u16, Option<u8>), cx: &mut Context<Self>) {
        match path_of(&self.inventory, wanted) {
            Some(p) => self.use_item(p, cx),
            None => {
                let name = self.object_name(wanted.0, wanted.1.unwrap_or(0), None, 1);
                self.status = format!("你身上沒有{name}").into();
                cx.notify();
            }
        }
    }

    /// 數字鍵：1 是聖者的物品，2 以後是第幾位隊友（依 NPC 編號）。再按一次關掉。
    pub(super) fn show_member(&mut self, k: usize, cx: &mut Context<Self>) {
        if k == 0 {
            self.show_inventory = !self.show_inventory;
        } else {
            let Ok(l) = &self.data else { return };
            let Some(num) = l.map.npcs.iter().take(l.base_npcs).filter(|n| n.num > 0 && n.follow && !n.unused).map(|n| n.num).nth(k - 1) else { return };
            self.npc_view = (self.npc_view != Some(num)).then_some(num);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{path_of, Item};

    #[test]
    fn finds_things_inside_bags() {
        let mut bag = Item::new(801, 0, 1);
        bag.children.push(Item::new(159, 0, 1));
        let pack = [Item::new(595, 0, 1), bag];
        assert_eq!(path_of(&pack, (159, None)), Some(vec![1, 0]));
        assert_eq!(path_of(&pack, (650, None)), None);
    }
}
