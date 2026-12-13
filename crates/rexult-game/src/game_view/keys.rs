//! Exult 預設按鍵裡（`data/bg/defaultkeys.txt`）和我們的按鍵不衝突的那些。

use super::*;

/// 懷錶與六分儀。
pub(super) const WATCH: u16 = 159;
pub(super) const SEXTANT: u16 = 650;

/// `shape` 在清單裡的索引路徑（含袋子裡面）。
fn path_of(items: &[Item], shape: u16) -> Option<Vec<usize>> {
    if let Some(i) = items.iter().position(|i| i.shape == shape) {
        return Some(vec![i]);
    }
    items.iter().enumerate().find_map(|(i, it)| {
        let mut p = path_of(&it.children, shape)?;
        p.insert(0, i);
        Some(p)
    })
}

impl GameView {
    /// 使用聖者身上的某樣東西。
    pub(super) fn use_carried(&mut self, shape: u16, cx: &mut Context<Self>) {
        match path_of(&self.inventory, shape) {
            Some(p) => self.use_item(p, cx),
            None => {
                let name = self.object_name(shape, 0, None, 1);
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
        assert_eq!(path_of(&pack, 159), Some(vec![1, 0]));
        assert_eq!(path_of(&pack, 650), None);
    }
}
