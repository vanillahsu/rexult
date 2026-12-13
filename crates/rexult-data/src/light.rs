//! 光源（Exult `Get_light_strength` 與 `get_final_palette`）。各 shape 的亮度原版寫死在程式裡，
//! 取自 Exult `shape_info.txt` 的 `light_data`。

use crate::game::GameKind;

/// shape 的某個影格有多亮（蠟燭是 1；0 = 不發光）。
pub fn brightness(kind: GameKind, shape: u16, frame: u8) -> u8 {
    let bg = kind == GameKind::BlackGate;
    match (shape, frame) {
        (179, f) if bg && f != 0 => 5,
        (198, _) => 3,
        (289, _) if !bg => 7,
        (338, 3..=6 | 10 | 11) => 5,
        (338, 2 | 7..=9 | 12) => 2,
        (338, _) => 1,
        (435 | 551 | 553 | 701 | 782, _) => 5,
        (526 | 825, _) => 7,
        (549, _) => 5,
        (739, 1 | 5) => 2,
        (739, 2 | 6) => 4,
        (739, 3 | 7) => 6,
        (796 | 998, _) if !bg => 7,
        (926 | 1013, _) if !bg => 5,
        (307, 1) if bg => 1,
        (307, 0) if !bg => 0,
        (664, 1) => 1,
        (668, 1 | 2) if bg => 1,
        (668, 3) if bg => 2,
        (668, 4) if bg => 3,
        (831, _) => {
            if bg {
                2
            } else {
                1
            }
        }
        (157 | 776 | 777 | 779, _) if bg => 1,
        (848, 3..=9) if bg => 1,
        (159, 1 | 2 | 13..=15) if !bg => 3,
        (159, 3 | 12) if !bg => 7,
        (159, 4..=11) if !bg => 5,
        (649, 1) | (864, _) if !bg => 1,
        _ => 0,
    }
}

/// 亮度 `brightness` 的光源離聖者 `(dx, dy)` 格時貢獻多少：越遠越暗。
pub fn strength(brightness: u8, dx: u16, dy: u16) -> u32 {
    let near = 75_i32 - 2 * i32::from(dx) - 3 * i32::from(dy);
    u32::try_from(near).unwrap_or(0) * u32::from(brightness)
}

/// 夜色還剩幾成：沒有光、燭光、一盞燈、很多燈（Exult 換四種調色盤，這裡用一個係數）。
pub fn darkness(total: u32) -> f32 {
    match total {
        0 => 1.0,
        1..224 => 0.55,
        224..640 => 0.35,
        _ => 0.15,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torch_in_hand_counts_as_one_light() {
        let torch = brightness(GameKind::BlackGate, 701, 0);
        assert_eq!(strength(torch, 0, 0), 375);
        assert_eq!(darkness(strength(torch, 0, 0)), 0.35);
        assert_eq!(darkness(strength(1, 0, 0)), 0.55, "蠟燭");
        assert_eq!(strength(torch, 40, 0), 0, "太遠了");
        assert_eq!(brightness(GameKind::BlackGate, 595, 0), 0, "沒點的火把");
    }
}
