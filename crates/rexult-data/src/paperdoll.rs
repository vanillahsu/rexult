//! 蛇島的紙娃娃資料（`PAPERDOL.VGA` 的哪些圖拼成哪個角色、哪件裝備）。
//!
//! 原版資料裡沒有這份對照表，這裡用的是 Exult 專案的 `paperdol_info.txt`（內附一份在
//! `data/si_paperdol_info.txt`）。兩段：`characters`（角色 shape → 身體、頭、手臂圖）與
//! `items`（物品 shape/frame + 欄位 → 紙娃娃圖與影格）。

use std::collections::HashMap;

/// 角色的紙娃娃部件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharInfo {
    pub female: bool,
    pub body_shape: i32,
    pub body_frame: i32,
    pub head_shape: i32,
    pub head_frame: i32,
    pub head_helm: i32,
    pub arms_shape: i32,
    /// 手臂影格：[一般或單手武器, 雙手武器, 法杖]。
    pub arms: [i32; 3],
}

/// 一件裝備在某個欄位的紙娃娃圖。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemInfo {
    /// 世界上的影格；-1 代表全部。
    pub world_frame: i32,
    pub spot: i32,
    /// 頭盔：頭用的影格類型；雙手武器：手臂類型。
    pub kind: i32,
    pub gender: bool,
    /// `PAPERDOL.VGA` 的 shape；-1 代表用世界上的 shape。
    pub shape: i32,
    pub frames: [i32; 4],
}

#[derive(Debug, Default, Clone)]
pub struct Paperdoll {
    pub chars: HashMap<u16, CharInfo>,
    pub items: HashMap<u16, Vec<ItemInfo>>,
}

/// 欄位編號（`paperdol_info.txt` 的 spot）。
pub mod spot {
    pub const HEAD: i32 = 0;
    pub const BACKPACK: i32 = 1;
    pub const BELT: i32 = 2;
    pub const LHAND: i32 = 3;
    pub const LFINGER: i32 = 4;
    pub const LEGS: i32 = 5;
    pub const FEET: i32 = 6;
    pub const RFINGER: i32 = 7;
    pub const RHAND: i32 = 8;
    pub const TORSO: i32 = 9;
    pub const AMULET: i32 = 10;
    pub const QUIVER: i32 = 11;
    pub const EARRINGS: i32 = 14;
    pub const CLOAK: i32 = 15;
    pub const GLOVES: i32 = 16;
    pub const CLOAK_CLASP: i32 = 102;
}

impl Paperdoll {
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        let mut section = "";
        for line in text.lines() {
            let line = line.trim();
            if let Some(s) = line.strip_prefix("%%section ") {
                section = if s.trim() == "characters" {
                    "c"
                } else if s.trim() == "items" {
                    "i"
                } else {
                    ""
                };
                continue;
            }
            if line.starts_with("%%endsection") {
                section = "";
                continue;
            }
            let Some(rest) = line.strip_prefix(':') else { continue };
            let v: Vec<i32> = rest.split('/').map(|f| f.trim()).filter(|f| !f.is_empty()).filter_map(|f| f.parse().ok()).collect();
            match section {
                "c" if v.len() >= 12 => {
                    out.chars.insert(
                        v[0] as u16,
                        CharInfo { female: v[1] != 0, body_shape: v[3], body_frame: v[4], head_shape: v[5], head_frame: v[6], head_helm: v[7], arms_shape: v[8], arms: [v[9], v[10], v[11]] },
                    );
                }
                "i" if v.len() >= 8 => {
                    let f = |i: usize| v.get(i).copied().unwrap_or(-1);
                    let kind = if v[3] != 0 && v[3] != 3 { 0 } else { v[4] };
                    out.items.entry(v[0] as u16).or_default().push(ItemInfo { world_frame: v[1], spot: v[3], kind, gender: v[5] != 0, shape: v[6], frames: [v[7], f(8), f(9), f(10)] });
                }
                _ => {}
            }
        }
        out
    }

    /// 內附的蛇島資料。
    pub fn serpent_isle() -> Self {
        Self::parse(include_str!("../data/si_paperdol_info.txt"))
    }

    /// 找 `shape`/`frame` 在 `spot` 的紙娃娃圖：先找剛好的影格，再找萬用（-1）。
    pub fn item(&self, shape: u16, frame: u8, spot: i32) -> Option<&ItemInfo> {
        let v = self.items.get(&shape)?;
        v.iter().find(|i| i.spot == spot && i.world_frame == frame as i32).or_else(|| v.iter().find(|i| i.spot == spot && i.world_frame == -1))
    }

    pub fn character(&self, shape: u16) -> Option<&CharInfo> {
        self.chars.get(&shape).or_else(|| self.chars.get(&721))
    }
}

/// 疊圖中的一層：`pd` 為真時是 `PAPERDOL.VGA` 的圖，否則是 `SHAPES.VGA` 的世界小圖（以 `(x, y)` 為中心）。
/// 座標相對於紙娃娃區域（gump 左上角右移 26 像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layer {
    pub pd: bool,
    pub shape: u16,
    pub frame: u8,
    pub x: i32,
    pub y: i32,
}

/// 沒有紙娃娃圖時，世界小圖的備用位置（依欄位編號 0–16）。
pub const COORDS: [(i32, i32); 17] =
    [(76, 20), (115, 27), (105, 65), (38, 55), (55, 62), (80, 80), (84, 105), (90, 50), (117, 55), (45, 35), (44, 26), (69, 59), (59, 19), (94, 20), (76, 26), (76, 33), (73, 53)];
/// 各欄位的點擊熱區中心。
pub const HOT: [(i32, i32); 17] =
    [(76, 20), (94, 27), (92, 61), (38, 55), (55, 62), (80, 80), (84, 105), (90, 50), (117, 55), (83, 43), (76, 41), (69, 59), (59, 19), (94, 20), (76, 26), (76, 33), (73, 53)];

impl Paperdoll {
    /// 依 Exult `Paperdoll_gump::paint` 的順序算出角色與裝備的疊圖。
    /// `worn` 是（欄位編號 [`spot`], shape, frame）；`both` 為手上拿的是雙手武器；`has_weapon` 為左手拿著武器（箭袋用）。
    pub fn layers(&self, char_shape: u16, worn: &[(i32, u16, u8)], both: bool, has_weapon: bool) -> Vec<Layer> {
        use spot::*;
        let Some(info) = self.character(char_shape).copied() else { return Vec::new() };
        let male = !info.female;
        let ready: HashMap<i32, (u16, u8)> = worn.iter().map(|&(sp, sh, fr)| (sp, (sh, fr))).collect();
        let mut out: Vec<Layer> = Vec::new();
        let raw = |out: &mut Vec<Layer>, shape: i32, frame: i32, x: i32, y: i32| {
            if shape >= 0 && frame >= 0 {
                out.push(Layer { pd: true, shape: shape as u16, frame: frame as u8, x, y });
            }
        };
        let obj = |out: &mut Vec<Layer>, sp: i32, x: i32, y: i32, frame: usize, itemtype: Option<i32>| {
            let Some(&(sh, fr)) = ready.get(&sp) else { return };
            match self.item(sh, fr, itemtype.unwrap_or(sp)) {
                Some(it) if it.shape >= 0 && it.frames[0] >= 0 => {
                    let mut f = it.frames[frame.min(3)];
                    if sp == QUIVER && frame == 0 && has_weapon {
                        f = it.frames[1];
                    }
                    if f >= 0 && it.gender && male {
                        f += 1;
                    }
                    raw(out, it.shape, f, x, y);
                }
                None if itemtype.is_none() => {
                    let (cx, cy) = COORDS[sp as usize];
                    out.push(Layer { pd: false, shape: sh, frame: fr, x: cx, y: cy });
                }
                _ => {}
            }
        };
        let arm = if both { ready.get(&LHAND).and_then(|&(sh, fr)| self.item(sh, fr, LHAND)).map_or(0, |i| i.kind.clamp(0, 2) as usize) } else { 0 };
        let (body, headp, legsp, feetp, hands, lhandp, ammo) = ((46, 33), (46, 22), (57, 66), (46, 99), (68, 44), (34, 65), (28, 59));
        let (beltp, neck) = if male { ((57, 55), (46, 44)) } else { ((58, 52), (46, 47)) };
        obj(&mut out, CLOAK, body.0, body.1, 0, None);
        raw(&mut out, info.body_shape, info.body_frame, body.0, body.1);
        obj(&mut out, LEGS, legsp.0, legsp.1, 0, None);
        obj(&mut out, FEET, feetp.0, feetp.1, 0, None);
        obj(&mut out, QUIVER, ammo.0, ammo.1, 0, Some(-1));
        obj(&mut out, TORSO, body.0, body.1, 0, None);
        raw(&mut out, 10, i32::from(male), beltp.0, beltp.1);
        let helm = ready.get(&HEAD).and_then(|&(sh, fr)| self.item(sh, fr, HEAD)).is_some_and(|i| i.kind != 0);
        raw(&mut out, info.head_shape, if helm { info.head_helm } else { info.head_frame }, headp.0, headp.1);
        obj(&mut out, AMULET, neck.0, neck.1, 0, None);
        obj(&mut out, BELT, beltp.0, beltp.1, 0, None);
        raw(&mut out, info.arms_shape, info.arms[arm], body.0, body.1);
        obj(&mut out, TORSO, body.0, body.1, 1 + arm, Some(TORSO));
        obj(&mut out, EARRINGS, headp.0, headp.1, 0, None);
        obj(&mut out, HEAD, headp.0, headp.1, 0, None);
        obj(&mut out, AMULET, body.0, body.1, 0, Some(CLOAK_CLASP));
        obj(&mut out, RFINGER, lhandp.0, lhandp.1, arm, None);
        obj(&mut out, LFINGER, hands.0, hands.1, arm, None);
        obj(&mut out, GLOVES, hands.0, hands.1, arm, None);
        obj(&mut out, LHAND, lhandp.0, lhandp.1, 0, None);
        obj(&mut out, RHAND, hands.0, hands.1, 0, None);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bundled_table() {
        let p = Paperdoll::serpent_isle();
        assert!(p.chars.len() >= 20 && p.items.len() >= 100, "{} {}", p.chars.len(), p.items.len());
        let a = p.character(721).unwrap();
        assert_eq!((a.female, a.body_shape, a.head_shape), (false, 14, 128));
        let torch = p.item(595, 3, spot::LHAND).unwrap();
        assert_eq!(torch.shape, 113);
        // 鼻環等沒有的 shape 回傳 None。
        assert!(p.item(1, 0, spot::HEAD).is_none());
    }
}
