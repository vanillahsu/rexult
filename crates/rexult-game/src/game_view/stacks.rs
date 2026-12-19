//! 堆疊物品（金幣、藥材、箭…）：拖走一疊時用拉桿決定拿幾個（Exult `Dragging_info::drop`），
//! 放到同一種東西上會併成一疊（`Game_object::drop`，一疊最多 100）。

use super::*;

pub(super) const MAX_STACK: u16 = 100;

/// 正在決定拿幾個：原本的拖拉與放開的位置。
pub(super) struct Split {
    pub(super) drag: Drag,
    pub(super) pos: Point<Pixels>,
    pub(super) value: i64,
    pub(super) max: i64,
}

/// 影格跟著數量變的外形（Exult `shape_info.txt` 的 `quantity_frames`）。
fn counted_frames(si: bool, shape: u16) -> bool {
    matches!(shape, 417 | 554 | 556 | 558 | 560 | 568 | 627 | 644 | 722 | 723 | 948) || if si { matches!(shape, 591 | 951 | 952) } else { shape == 581 }
}

/// `count` 個時要用哪一格（Exult `modify_quantity`）；`ammo` 是彈藥（影格從 24 起）。
pub(super) fn stack_frame(si: bool, shape: u16, frame: u8, count: u16, ammo: bool) -> u8 {
    if !counted_frames(si, shape) {
        return frame;
    }
    let step = match count {
        13.. => 7,
        7..=12 => 6,
        n => n.saturating_sub(1) as u8,
    };
    if ammo {
        24 + step
    } else {
        step
    }
}

/// 把 `item` 併進清單裡同一種且裝得下的那一疊，回傳那一疊的位置；併不進去就原樣還回來。
pub(super) fn merge_into(list: &mut [Item], item: Item, si: bool, ammo: bool) -> Result<usize, Item> {
    let same = |i: &Item| i.shape == item.shape && (counted_frames(si, i.shape) || i.frame == item.frame) && i.owned == item.owned && i.quantity + item.quantity <= MAX_STACK;
    let Some((at, into)) = list.iter_mut().enumerate().find(|(_, i)| same(i)) else { return Err(item) };
    into.quantity += item.quantity;
    into.frame = stack_frame(si, into.shape, into.frame, into.quantity, ammo);
    Ok(at)
}

/// 清單（含袋子裡面）有沒有鑰匙環。
pub(super) fn holds_ring(list: &[Item]) -> bool {
    const KEYRING: u16 = 485;
    list.iter().any(|i| i.shape == KEYRING || holds_ring(&i.children))
}

impl GameView {
    /// 拉桿按勾勾（`ok`）或 Esc。拿 0 個等於取消。
    pub(super) fn finish_split(&mut self, ok: bool, cx: &mut Context<Self>) {
        let Some(split) = self.split.take() else { return };
        if ok && split.value > 0 {
            let amount = Some(split.value.min(split.max) as u16);
            self.drop_drag(Drag { amount, ..split.drag }, split.pos, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{merge_into, stack_frame, Item};

    #[test]
    fn coins_change_shape_with_the_count_and_stacks_cap_at_a_hundred() {
        assert_eq!([1, 3, 9, 40].map(|n| stack_frame(false, 644, 0, n, false)), [0, 2, 6, 7]);
        assert_eq!(stack_frame(false, 100, 5, 40, false), 5);
        let coins = |n| Item::new(644, 0, n);
        let mut list = vec![Item::new(801, 0, 1), coins(95), Item::new(595, 0, 1)];
        assert_eq!(merge_into(&mut list, coins(5), false, false).ok(), Some(1));
        assert_eq!((list[1].quantity, list[1].frame), (100, 7));
        assert!(merge_into(&mut list, coins(1), false, false).is_err());
    }
}
