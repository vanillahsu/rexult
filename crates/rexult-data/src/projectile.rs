//! 飛行物：用 `SHAPES.VGA` 的哪個 shape、哪一格，以及飛行途中的位置（Exult `Projectile_effect`）。

use crate::effects::Sprite;
use crate::game::GameDir;
use crate::map::delta;
use crate::Result;
use std::collections::HashMap;

/// 外形編號的特殊值：「用武器／彈藥自己的 shape」。
const OWN_SHAPE: i16 = -3;
/// 有方向的飛行物：第 8–23 格是由北起順時針的 16 個方向。
const FIRST_DIRECTION: u8 = 8;

#[derive(Debug, Clone, Copy)]
struct Weapon {
    /// 彈藥家族；負數表示不吃彈藥。
    family: i16,
    projectile: i16,
    spin: u8,
    explodes: bool,
}

#[derive(Debug, Clone, Copy)]
struct Ammo {
    family: i16,
    sprite: i16,
    explodes: bool,
    homing: bool,
}

/// `WEAPONS.DAT`、`AMMO.DAT` 裡和飛行物外觀有關的欄位。
#[derive(Debug, Default)]
pub struct Looks {
    weapons: HashMap<u16, Weapon>,
    ammo: HashMap<u16, Ammo>,
}

/// 表頭一個 byte 的筆數，之後每筆 `size` bytes。
fn rows(data: &[u8], size: usize) -> impl Iterator<Item = &[u8]> {
    let (count, rows) = data.split_first().map_or((0, &[][..]), |(&c, r)| (usize::from(c), r));
    rows.chunks_exact(size).take(count)
}

fn word(e: &[u8], at: usize) -> i16 {
    e.get(at..at + 2).and_then(|b| b.try_into().ok()).map_or(0, i16::from_le_bytes)
}

/// 兩個表的旗標都在第 8 個 byte。
fn flag(e: &[u8]) -> u8 {
    e.get(7).copied().unwrap_or(0)
}

fn shape_of(n: i16) -> u16 {
    n as u16 & 0x3ff
}

impl Looks {
    pub fn load(game: &GameDir) -> Result<Self> {
        Ok(Self::parse(&std::fs::read(game.file("WEAPONS.DAT")?)?, &std::fs::read(game.file("AMMO.DAT")?)?))
    }

    fn parse(weapons: &[u8], ammo: &[u8]) -> Self {
        let weapons = rows(weapons, 21)
            .filter(|e| e.last() != Some(&0xff))
            .map(|e| (shape_of(word(e, 0)), Weapon { family: word(e, 2), projectile: word(e, 4), spin: e.get(9).map_or(0, |b| b >> 4), explodes: flag(e) & 2 != 0 }))
            .collect();
        let ammo = rows(ammo, 13).map(|e| (shape_of(word(e, 0)), Ammo { family: word(e, 2), sprite: word(e, 4), explodes: flag(e) & 0x40 != 0, homing: flag(e) & 0x30 == 0x30 })).collect();
        Looks { weapons, ammo }
    }

    /// 拿 `weapon`、射出 `ammo` 時畫哪個 shape；`None` 是看不見。
    pub fn sprite(&self, weapon: u16, ammo: Option<u16>) -> Option<u16> {
        let w = self.weapons.get(&weapon)?;
        let mut shape = if w.projectile == OWN_SHAPE { i32::from(weapon) } else { i32::from(w.projectile) };
        // 吃彈藥的看彈藥，其他看武器自己在 `AMMO.DAT` 的資料。
        let base = ammo.filter(|_| w.family >= 0).unwrap_or(weapon);
        if let Some(a) = self.ammo.get(&base) {
            if a.sprite == OWN_SHAPE {
                shape = i32::from(base);
            } else if a.sprite != -1 && a.sprite != a.family {
                shape = i32::from(a.sprite);
            }
        }
        u16::try_from(shape).ok().filter(|&s| s != 0)
    }

    /// 飛彈蛋射出的外形（Exult `Missile_egg`：直接用武器的飛行物欄位）。
    pub fn trap_sprite(&self, weapon: u16) -> u16 {
        /// 資料裡沒寫時的火球。
        const FIREBALL: u16 = 856;
        match self.weapons.get(&weapon).map(|w| w.projectile) {
            Some(OWN_SHAPE) => weapon,
            Some(p) if p > 0 => shape_of(p),
            _ => FIREBALL,
        }
    }

    /// 打出去是一團會追人的東西（爆炸性且彈藥帶追蹤旗標）。
    pub fn homing(&self, weapon: u16) -> bool {
        let explodes = self.weapons.get(&weapon).is_some_and(|w| w.explodes);
        self.ammo.get(&weapon).is_some_and(|a| a.homing && (explodes || a.explodes))
    }

    /// 飛行中每一步轉幾格（斧頭、回力鏢）。
    pub fn spin(&self, weapon: u16) -> u8 {
        self.weapons.get(&weapon).map_or(0, |w| w.spin)
    }
}

/// 從北起順時針的 16 個方向（Exult `Get_direction16`）。
fn direction16(from: (i32, i32), to: (i32, i32)) -> u8 {
    let (dx, dy) = (delta(from.0, to.0), delta(to.1, from.1));
    if dx == 0 {
        return if dy > 0 { 0 } else { 8 };
    }
    let slope = (1024 * dy / dx).abs();
    // 第一象限裡離正北幾個 1/16 圈。
    let angle = match slope {
        s if s < 204 => 4,
        s if s < 684 => 3,
        s if s < 1533 => 2,
        s if s < 5148 => 1,
        _ => 0,
    };
    let angle = match (dx > 0, dy < 0) {
        (true, false) => angle,
        (true, true) => 8 - angle,
        (false, true) => angle + 8,
        (false, false) => 16 - angle,
    };
    angle % 16
}

/// 出發時用哪一格。有 24 格以上的依方向取；只有一格的只有爆炸物看得到；其他不畫。
pub fn first_frame(frames: usize, explosive: bool, from: (i32, i32), to: (i32, i32)) -> Option<u8> {
    if frames >= 24 {
        Some(FIRST_DIRECTION + direction16(from, to))
    } else {
        (frames == 1 && explosive).then_some(0)
    }
}

/// 旋轉的飛行物換下一格：停在 8–23 之間繞。
pub fn spun(frame: u8, spin: u8) -> u8 {
    let next = u16::from(frame) + u16::from(spin);
    let next = if next > 23 { (next - 8) % 16 + 8 } else { next };
    u8::try_from(next).unwrap_or(FIRST_DIRECTION)
}

/// 直線上走了 `k` 格的位置；`to` 在接縫另一邊時走短的那一段。
pub fn along(from: (i32, i32), to: (i32, i32), k: i32) -> (i32, i32) {
    let (dx, dy) = (delta(from.0, to.0), delta(from.1, to.1));
    let n = dx.abs().max(dy.abs()).max(1);
    let k = k.clamp(0, n);
    (from.0 + (dx * k * 2 + n).div_euclid(2 * n), from.1 + (dy * k * 2 + n).div_euclid(2 * n))
}

/// 畫面上 `(x, y, lift)` 的一格 `shape`。
pub fn picture(shape: u16, frame: u8, (x, y): (i32, i32), z: i32) -> Sprite {
    Sprite { shape: true, frame: i64::from(frame), off: (-4 * z, -4 * z), ..Sprite::once(shape, (x, y, 0)) }
}

/// 只管畫面的一發（傷害在出手時就算好了）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    from: (i32, i32),
    to: (i32, i32),
    z: i32,
    shape: u16,
    frame: u8,
    spin: u8,
    /// 每 100ms 前進幾格。
    speed: u8,
    flown: i32,
    /// 到了之後再飛回來（回力鏢）。
    returns: bool,
}

impl Shot {
    pub fn new(shape: u16, frame: u8, from: (i32, i32), to: (i32, i32), z: i32) -> Self {
        Shot { from, to, z, shape, frame, spin: 0, speed: 4, flown: 0, returns: false }
    }

    pub fn flying(mut self, speed: u8, spin: u8, returns: bool) -> Self {
        (self.speed, self.spin, self.returns) = (speed.max(1), spin, returns);
        self
    }

    /// 前進一步；回傳還要不要繼續畫。
    pub fn advance(&mut self) -> bool {
        let length = delta(self.from.0, self.to.0).abs().max(delta(self.from.1, self.to.1).abs());
        if self.flown >= length {
            if !self.returns {
                return false;
            }
            (self.from, self.to, self.flown, self.returns) = (self.to, self.from, 0, false);
        }
        self.flown += i32::from(self.speed);
        if self.spin > 0 && self.frame >= FIRST_DIRECTION {
            self.frame = spun(self.frame, self.spin);
        }
        true
    }

    pub fn picture(&self) -> Sprite {
        picture(self.shape, self.frame, along(self.from, self.to, self.flown), self.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[&[i16]], size: usize) -> Vec<u8> {
        let mut out = vec![rows.len() as u8];
        for row in rows {
            let mut e: Vec<u8> = row.iter().flat_map(|w| w.to_le_bytes()).collect();
            e.resize(size, 0);
            out.extend(e);
        }
        out
    }

    #[test]
    fn picks_the_sprite_like_exult() {
        // 弓吃家族 722 的箭；飛斧畫自己。
        let weapons = table(&[&[597, 722, 0], &[552, -1, -3]], 21);
        let ammo = table(&[&[722, 722, -3], &[554, 722, 856]], 13);
        let looks = Looks::parse(&weapons, &ammo);
        assert_eq!(looks.sprite(597, Some(722)), Some(722));
        assert_eq!(looks.sprite(597, Some(554)), Some(856));
        assert_eq!(looks.sprite(552, None), Some(552));
        assert_eq!(looks.sprite(1, None), None);
        assert!(!looks.homing(552));
    }

    #[test]
    fn homing_needs_both_flags() {
        let mut weapons = table(&[&[639, -1, 639], &[566, -1, 566]], 21);
        let mut ammo = table(&[&[639, 639, 639], &[566, 566, 566]], 13);
        // 第一筆武器會爆炸；兩筆彈藥都帶追蹤旗標。
        weapons[1 + 7] = 2;
        ammo[1 + 7] = 0x30;
        ammo[1 + 13 + 7] = 0x30;
        let looks = Looks::parse(&weapons, &ammo);
        assert!(looks.homing(639) && !looks.homing(566));
    }

    #[test]
    fn sixteen_directions_start_north_and_go_clockwise() {
        let from = (100, 100);
        for (to, dir) in [((100, 90), 0), ((110, 90), 2), ((110, 100), 4), ((110, 110), 6), ((100, 110), 8), ((90, 110), 10), ((90, 100), 12), ((90, 90), 14)] {
            assert_eq!(direction16(from, to), dir, "{to:?}");
        }
        assert_eq!(direction16((3070, 100), (5, 100)), 4);
    }

    #[test]
    fn a_boomerang_comes_back_and_then_is_gone() {
        let mut shot = Shot::new(1, 8, (3070, 10), (2, 10), 0).flying(4, 2, true);
        let mut seen = Vec::new();
        while shot.advance() && seen.len() < 20 {
            seen.push((shot.picture().at.0, shot.frame));
        }
        assert_eq!(seen, [(3074, 10), (-2, 12)]);
    }

    #[test]
    fn spinning_stays_inside_the_direction_frames() {
        assert_eq!(spun(23, 1), 8);
        assert_eq!(spun(8, 3), 11);
    }
}
