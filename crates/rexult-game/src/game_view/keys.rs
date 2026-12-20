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
pub(super) fn path_of(items: &[Item], wanted: (u16, Option<u8>)) -> Option<Vec<usize>> {
    if let Some(i) = items.iter().position(|i| i.shape == wanted.0 && wanted.1.is_none_or(|f| i.frame == f)) {
        return Some(vec![i]);
    }
    items.iter().enumerate().find_map(|(i, it)| {
        let mut p = path_of(&it.children, wanted)?;
        p.insert(0, i);
        Some(p)
    })
}

/// 按了 `T`／`K` 之後，下一次點擊要做的事（Exult 的 `ActionTarget`、`ActionTryKeys`）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Pick {
    /// 當成對那裡雙擊。
    Target,
    /// 用身上品質吻合的鑰匙去開那個東西。
    Keys,
}

/// 食物與飲料的外形（Exult `ActionUseFood`）。
/// 蛇島 F 鍵呼叫的 usecode 函式。
const FEED_FUNCTION: u32 = 1557;
const FOOD: u16 = 377;
const DRINK: u16 = 616;
/// 算盤與開鎖器。
pub(super) const ABACUS: (u16, Option<u8>) = (675, Some(11));
pub(super) const LOCKPICK: (u16, Option<u8>) = (627, None);
pub(super) const MAP: (u16, Option<u8>) = (178, None);
pub(super) const JAWBONE: (u16, Option<u8>) = (555, None);
pub(super) const KEYRING: (u16, Option<u8>) = (485, None);
pub(super) const ORB: (u16, Option<u8>) = (785, None);

/// 第一把品質吻合的鑰匙（含袋子裡面）。
fn key_path(items: &[Item], quality: u8) -> Option<Vec<usize>> {
    if let Some(i) = items.iter().position(|i| i.shape == rexult_data::state::KEY_SHAPE && i.quality == quality) {
        return Some(vec![i]);
    }
    items.iter().enumerate().find_map(|(i, it)| {
        let mut p = key_path(&it.children, quality)?;
        p.insert(0, i);
        Some(p)
    })
}

impl GameView {
    /// `F`：吃一份東西，沒有食物就喝飲料（Exult `activate_item(377) || activate_item(616)`）。
    pub(super) fn use_food(&mut self, cx: &mut Context<Self>) {
        // 蛇島：Exult 的 F 是 `call_usecode 1557 0`（餵食），沒有對應物品、事件 0。
        if self.is_si && self.talk.read(cx).has_function(FEED_FUNCTION) {
            let Some(at) = self.data.as_ref().ok().and_then(|l| l.map.npcs.first().map(|a| (a.cur.0, a.cur.1, a.tz))) else { return };
            self.run_function(FEED_FUNCTION as u16, at, (0, 0), 0, super::Caller::Egg, cx);
            return;
        }
        match path_of(&self.inventory, (FOOD, None)).or_else(|| path_of(&self.inventory, (DRINK, None))) {
            Some(p) => self.use_item(p, cx),
            None => {
                self.status = "身上沒有食物".into();
                cx.notify();
            }
        }
    }

    /// `T`／`K`：等下一次點擊。
    pub(super) fn start_pick(&mut self, what: Pick, cx: &mut Context<Self>) {
        self.pick = Some(what);
        self.status = if what == Pick::Keys { "要用鑰匙開哪一個？" } else { "點選目標" }.into();
        cx.notify();
    }

    /// 點在 `pos` 的東西：品質相同的鑰匙才開得了（Exult `ActionTryKeys`）；沒有就閃紅叉。
    pub(super) fn try_keys_at(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (wx, wy) = self.world_px(pos);
        let quality = self.object_under((wx, wy), None, cx).and_then(|(ci, i)| self.data.as_ref().ok()?.map.objects.get(ci)?.get(i).map(|o| o.quality));
        let Some(path) = quality.and_then(|q| key_path(&self.inventory, q)) else {
            self.refuse(super::refusal::Refusal::No, "沒有吻合的鑰匙", cx);
            return;
        };
        self.use_item(path, cx);
        // 鑰匙的 usecode 會問要開哪一個：直接回答是剛才點的那個。
        if self.talking && self.talk.read(cx).targeting() {
            self.resolve_target(pos, cx);
        }
    }

    /// 使用聖者身上的某樣東西。
    pub(super) fn use_carried(&mut self, wanted: (u16, Option<u8>), cx: &mut Context<Self>) {
        match path_of(&self.inventory, wanted) {
            Some(p) => {
                // 容器（蛇島的下顎骨、鑰匙圈）是打開來看。
                let container = node(&self.inventory, &p).map(|i| i.shape).filter(|&sh| self.is_container(sh));
                match (container, p.split_last()) {
                    (Some(shape), Some((&n, parent))) => self.activate_container(ContRef { root: Root::Inv, path: parent.to_vec() }, n, shape, cx),
                    _ => self.use_item(p, cx),
                }
            }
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
