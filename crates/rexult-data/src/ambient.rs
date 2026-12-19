//! 物件的環境音（時鐘、噴泉、浪聲…）。原版寫死在程式裡，這張表取自 Exult 的
//! `shape_info.txt`（`shape_sfx` 段）；整點報時的鐘聲沒有收，欄位對不上的 900、902、726 三項略過。
//! 389、391 兩列在 Exult 的檔案裡多了一欄，照字面讀會變成音量 -1、只在第 80 格播（等於永遠不響）；
//! 這裡當成筆誤，照 5% 機率、音量 80 收。其餘每一列都逐欄對過 Exult。

use crate::game::GameKind;

/// （shape, 第一個音效, 每次觸發機率 %, 連續幾個音效, 隨機挑, 音量 %, 只在這個影格）。
type Row = (u16, u16, u8, u8, bool, u8, Option<u8>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ambient {
    pub sfx: u16,
    pub chance: u8,
    pub range: u8,
    pub random: bool,
    pub volume: u8,
    pub frame: Option<u8>,
}

impl Ambient {
    /// 一直響著的聲音（Exult `set_looping`：只有一個音效、機率 100%）。
    pub fn looping(&self) -> bool {
        self.range == 1 && self.chance == 100
    }

    /// 第 `turn` 次要播哪一個；`roll` 是隨機挑時用的亂數。
    pub fn pick(&self, turn: u32, roll: u32) -> u16 {
        let k = if self.random { roll } else { turn };
        self.sfx + (k % u32::from(self.range.max(1))) as u16
    }
}

/// 外形 `shape` 的環境音。
pub fn of(game: GameKind, shape: u16) -> Option<Ambient> {
    let table: &[Row] = match game {
        GameKind::BlackGate => &BLACK_GATE,
        GameKind::SerpentIsle => &SERPENT_ISLE,
    };
    let i = table.binary_search_by_key(&shape, |r| r.0).ok()?;
    table.get(i).map(|&(_, sfx, chance, range, random, volume, frame)| Ambient { sfx, chance, range, random, volume, frame })
}

const BLACK_GATE: [Row; 57] = [
    (157, 77, 100, 1, false, 80, None),
    (230, 79, 100, 1, false, 100, None),
    (234, 80, 100, 1, false, 80, None),
    (235, 80, 100, 1, false, 80, None),
    (236, 80, 100, 1, false, 80, None),
    (238, 82, 100, 1, false, 80, None),
    (239, 82, 100, 1, false, 80, None),
    (240, 82, 100, 1, false, 80, None),
    (242, 81, 100, 1, false, 60, None),
    (243, 81, 100, 1, false, 60, None),
    (244, 81, 100, 1, false, 60, None),
    (252, 17, 100, 2, false, 100, None),
    (305, 78, 100, 1, false, 80, None),
    (334, 54, 100, 5, true, 50, None),
    (335, 54, 100, 5, true, 50, None),
    (389, 103, 5, 1, false, 80, None),
    (391, 103, 5, 1, false, 80, None),
    (494, 113, 100, 1, false, 70, None),
    (529, 54, 100, 5, true, 100, None),
    (547, 104, 100, 1, false, 50, None),
    (548, 104, 100, 1, false, 50, None),
    (559, 104, 100, 1, false, 50, None),
    (562, 104, 100, 1, false, 50, None),
    (612, 49, 100, 1, false, 20, None),
    (613, 49, 100, 1, false, 20, None),
    (632, 49, 100, 1, false, 20, None),
    (685, 114, 100, 1, false, 60, None),
    (695, 17, 100, 2, false, 100, None),
    (699, 49, 100, 1, false, 20, None),
    (711, 26, 100, 1, false, 50, None),
    (736, 49, 100, 1, false, 20, None),
    (737, 49, 100, 1, false, 20, None),
    (748, 52, 100, 1, false, 60, Some(1)),
    (751, 49, 100, 1, false, 20, None),
    (767, 114, 100, 1, false, 100, None),
    (768, 11, 20, 1, false, 20, None),
    (769, 52, 100, 1, false, 100, None),
    (776, 77, 100, 1, false, 80, None),
    (777, 77, 100, 1, false, 80, None),
    (779, 77, 100, 1, false, 80, None),
    (786, 79, 100, 1, false, 70, None),
    (794, 50, 100, 1, false, 30, None),
    (808, 49, 100, 1, false, 20, None),
    (834, 49, 100, 1, false, 20, None),
    (875, 49, 100, 1, false, 20, None),
    (893, 48, 100, 1, false, 40, None),
    (907, 49, 100, 1, false, 20, None),
    (911, 49, 100, 1, false, 20, None),
    (918, 49, 100, 1, false, 20, None),
    (942, 59, 100, 1, false, 80, None),
    (951, 59, 100, 1, false, 80, None),
    (968, 81, 100, 1, false, 60, None),
    (981, 81, 100, 1, false, 60, None),
    (1010, 11, 100, 1, false, 60, None),
    (1012, 49, 100, 1, false, 20, None),
    (1020, 49, 100, 1, false, 20, None),
    (1022, 49, 100, 1, false, 20, None),
];

const SERPENT_ISLE: [Row; 29] = [
    (153, 50, 100, 1, false, 40, None),
    (252, 117, 100, 2, false, 100, None),
    (301, 71, 100, 1, false, 80, None),
    (326, 50, 100, 1, false, 40, None),
    (335, 110, 100, 5, true, 50, None),
    (389, 103, 5, 1, false, 80, None),
    (391, 103, 5, 1, false, 80, None),
    (529, 110, 100, 5, true, 100, None),
    (612, 109, 100, 1, false, 20, None),
    (613, 109, 100, 1, false, 20, None),
    (632, 109, 100, 1, false, 20, None),
    (695, 117, 100, 2, false, 100, None),
    (699, 109, 100, 1, false, 20, None),
    (728, 75, 100, 1, false, 80, Some(0)),
    (736, 109, 100, 1, false, 20, None),
    (737, 109, 100, 1, false, 20, None),
    (748, 75, 100, 1, false, 80, Some(10)),
    (751, 109, 100, 1, false, 20, None),
    (768, 71, 20, 1, false, 20, None),
    (808, 109, 100, 1, false, 20, None),
    (834, 109, 100, 1, false, 20, None),
    (864, 55, 100, 1, false, 80, None),
    (875, 109, 100, 1, false, 20, None),
    (907, 109, 100, 1, false, 20, None),
    (911, 109, 100, 1, false, 20, None),
    (918, 109, 100, 1, false, 20, None),
    (1012, 109, 100, 1, false, 20, None),
    (1020, 109, 100, 1, false, 20, None),
    (1022, 109, 100, 1, false, 20, None),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_sorted_and_clocks_alternate() {
        assert!(BLACK_GATE.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(SERPENT_ISLE.windows(2).all(|w| w[0].0 < w[1].0));
        // 噴泉一直響；時鐘不是。
        assert_eq!(of(GameKind::BlackGate, 893).map(|a| a.looping()), Some(true));
        assert_eq!(of(GameKind::BlackGate, 252).map(|a| a.looping()), Some(false));
        let clock = of(GameKind::BlackGate, 252);
        assert_eq!(clock.map(|a| (a.pick(0, 9), a.pick(1, 9), a.pick(2, 9))), Some((17, 18, 17)));
    }
}
