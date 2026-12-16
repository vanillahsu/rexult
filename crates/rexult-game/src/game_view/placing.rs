//! 容器視窗裡物品擺在哪（Exult `Gump::paint`、`Gump::add`）。座標是物品熱點相對於擺放區左上角
//! 的像素，和原版 IREG 記的一樣。

use gpui_kit::{Pixels, Point};

use super::{ContRef, GameView, Win};

/// gump 裡放得下東西的矩形（x, y, 寬, 高）。
pub(super) type Area = (i32, i32, i32, i32);

/// 清單裡的一件：（記著的位置, shape, frame）。
type Placed = (Option<(u8, u8)>, u16, u8);

/// 物品圖：熱點左、上、右、下各佔幾像素。
#[derive(Clone, Copy)]
struct Art {
    left: i32,
    above: i32,
    right: i32,
    below: i32,
}

/// 記著的位置整個落在擺放區裡嗎。
fn fits((x, y): (u8, u8), a: Art, (w, h): (i32, i32)) -> bool {
    let (left, top) = (i32::from(x) - a.left + 1, i32::from(y) - a.above + 1);
    (0..w).contains(&left) && left + a.right <= w && (0..h).contains(&top) && top + a.below <= h
}

fn byte(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// 決定每件的位置：記著的照舊，沒有的（或放不進去的）照原版由左到右排，排滿了往下錯開。
fn arrange(items: &[(Option<(u8, u8)>, Art)], (w, h): (i32, i32)) -> Vec<(u8, u8)> {
    // 全部擠在同一點是新遊戲的資料，一律重排（Exult `check_elem_positions`）。
    let stacked = items.len() > 1 && items.windows(2).all(|p| p[0].0 == p[1].0);
    let (mut curx, mut cury, mut pass) = (0, 0, 0);
    items
        .iter()
        .map(|&(pos, a)| {
            if let Some(p) = pos.filter(|&p| !stacked && fits(p, a, (w, h))) {
                return p;
            }
            let (width, height) = (a.left + a.right + 1, a.above + a.below + 1);
            let spot = (byte((curx + width).min(w) - a.right), byte((cury + height).min(h) - a.below));
            curx += (width - 1).max(1);
            if curx >= w {
                (curx, cury) = (0, cury + 8);
                if cury >= h {
                    pass += 1;
                    cury = 2 * pass;
                }
            }
            spot
        })
        .collect()
}

impl GameView {
    fn item_art(&mut self, shape: u16, frame: u8) -> Option<Art> {
        let k = self.scale as f32;
        let (_, w, h, xl, ya) = self.gump_art.get(false, shape, frame)?;
        let px = |v: f32| (v / k).round() as i32;
        Some(Art { left: px(xl), above: px(ya), right: px(w) - px(xl) - 1, below: px(h) - px(ya) - 1 })
    }

    /// 排好清單 `r` 裡要顯示的那幾件（排出來的位置記在物品上），回傳每件圖的中心（相對 gump 熱點）。
    pub(super) fn lay_out(&mut self, r: &ContRef, shown: &[usize], (ax, ay, aw, ah): Area) -> Vec<(i32, i32)> {
        // 空的就別碰清單：`list_of` 會替世界容器補一筆空內容。
        if shown.is_empty() {
            return Vec::new();
        }
        let found: Vec<Placed> = shown.iter().filter_map(|&n| self.list(r).get(n).map(|i| (i.pos, i.shape, i.frame))).collect();
        let items: Vec<(Option<(u8, u8)>, Art)> = found.into_iter().map(|(pos, shape, frame)| (pos, self.item_art(shape, frame).unwrap_or(Art { left: 0, above: 0, right: 0, below: 0 }))).collect();
        let spots = arrange(&items, (aw, ah));
        if let Some(list) = self.list_of(r) {
            for (&n, &spot) in shown.iter().zip(&spots) {
                if let Some(it) = list.get_mut(n) {
                    it.pos = Some(spot);
                }
            }
        }
        spots.iter().zip(&items).map(|(&(x, y), &(_, a))| (ax + i32::from(x) + (a.right - a.left + 1) / 2, ay + i32::from(y) + (a.below - a.above + 1) / 2)).collect()
    }

    /// 滑鼠放在視窗 `win` 的這一點時，物品該記的位置（超出擺放區就往裡推）。
    pub(super) fn gump_spot(&mut self, win: Win, at: Point<Pixels>, shape: u16, frame: u8) -> Option<(u8, u8)> {
        let &(_, hx, hy, (ax, ay, w, h)) = self.areas.iter().find(|a| a.0 == win)?;
        let a = self.item_art(shape, frame)?;
        let (k, o) = (self.scale as f32, self.view_bounds().origin);
        // 拖著的圖以滑鼠為中心。
        let mx = ((f32::from(at.x - o.x) - hx) / k).round() as i32 - ax - (a.right - a.left + 1) / 2;
        let my = ((f32::from(at.y - o.y) - hy) / k).round() as i32 - ay - (a.below - a.above + 1) / 2;
        Some((byte(mx.max(a.left).min(w - a.right)), byte(my.max(a.above).min(h - a.below))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ART: Art = Art { left: 8, above: 8, right: 1, below: 1 };

    #[test]
    fn kept_spots_stay_and_new_items_are_lined_up() {
        let spots = arrange(&[(Some((40, 30)), ART), (None, ART), (Some((200, 200)), ART)], (100, 60));
        assert_eq!(spots[0], (40, 30));
        assert_eq!(spots[1], (9, 9), "沒記過的從左上排起");
        assert_eq!(spots[2], (18, 9), "放不進去的重排");
    }

    #[test]
    fn everything_on_one_spot_is_rearranged() {
        let spots = arrange(&[(Some((40, 30)), ART), (Some((40, 30)), ART)], (100, 60));
        assert_ne!(spots[0], spots[1]);
    }
}
