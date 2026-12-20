//! 小偷日程偷東西（Exult `Thief_schedule::steal`）：貼上聖者時，從金幣、金塊、金條裡隨機一種挑起，
//! 身上有就整疊移到小偷身上。

use super::*;

/// 金幣、金塊、金條的外形（連號）。
const LOOT: u16 = 644;

impl GameView {
    /// 這一輪下手的小偷（`WorldMap::thefts`）各偷一次。
    pub(super) fn steal_from_avatar(&mut self, thieves: Vec<usize>, cx: &mut Context<Self>) {
        for thief in thieves {
            let first = self.rand(3) as u16;
            let found = (0..3).find_map(|i| {
                let shape = LOOT + (first + i) % 3;
                keys::path_of(&self.inventory, (shape, None))
            });
            let Some(path) = found else { continue };
            let Some((&n, parent)) = path.split_last() else { continue };
            let Some(item) = self.take_item(&ContRef { root: Root::Inv, path: parent.to_vec() }, n) else { continue };
            let name = self.counted_name(item.shape, item.quantity);
            let Ok(l) = &mut self.data else { continue };
            let who = l.map.npcs.get(thief).map(|t| t.name.clone()).filter(|n| !n.is_empty());
            if let Some(t) = l.map.npcs.get_mut(thief) {
                t.items.push(item);
            }
            self.status = format!("{}偷走了你的{name}！", who.unwrap_or_else(|| "小偷".into())).into();
            self.dirty = true;
        }
        cx.notify();
    }
}
