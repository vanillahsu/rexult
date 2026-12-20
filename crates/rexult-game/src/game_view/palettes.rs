//! Exult 的日夜與天氣調色盤（`Game_clock::set_time_palette`）：`PALETTES.FLX` 的第 0–12 個調色盤依時間、天氣、光源挑選，
//! 每個整點之間兩個調色盤逐色混合。預設關閉（Ctrl-Alt-L 切換），關閉時用 [`super::night_level`] 的簡化色調。

use super::{GameView, Loaded};
use rexult_data::game::GameKind;
use rexult_data::palette::Palette;

const DAY: usize = 0;
const DUSK: usize = 1;
const NIGHT: usize = 2;
const INVISIBLE: usize = 3;
const OVERCAST: usize = 4;
const FOG: usize = 5;
const SPELL: usize = 6;
const CANDLE: usize = 7;
const SINGLE_LIGHT: usize = 11;
const MANY_LIGHTS: usize = 12;

/// 這個整點該用的基本調色盤（Exult `get_time_palette`；0–4 點夜、5 點黎明、6–19 點白天、20 點黃昏、21 點起夜）。
fn base(hour: u32, dungeon: bool) -> usize {
    match hour % 24 {
        _ if dungeon => NIGHT,
        0..=4 => NIGHT,
        5 => DUSK,
        6..=19 => DAY,
        20 => DUSK,
        _ => NIGHT,
    }
}

/// 套上天氣、光源、隱形（Exult `get_final_palette`）。`light` 是光源總量，`special` 是光明法術。
fn finish(pal: usize, cloudy: bool, foggy: bool, light: u32, special: bool, invisible: bool) -> usize {
    let dark = matches!(pal, DUSK | NIGHT);
    if invisible {
        INVISIBLE
    } else if (light > 0 || special) && dark {
        match () {
            _ if special => SPELL,
            _ if light < 224 => CANDLE,
            _ if light < 640 => SINGLE_LIGHT,
            _ => MANY_LIGHTS,
        }
    } else if !dark && foggy {
        FOG
    } else if !dark && cloudy {
        OVERCAST
    } else {
        pal
    }
}

/// 兩個調色盤逐色混合，`t` 是 0 到 256 的比例。
fn blend(a: &Palette, b: &Palette, t: u32) -> Palette {
    let mut out = a.clone();
    for (o, (x, y)) in out.0.iter_mut().zip(a.0.iter().zip(&b.0)) {
        for k in 0..3 {
            o[k] = ((u32::from(x[k]) * (256 - t) + u32::from(y[k]) * t) / 256) as u8;
        }
    }
    out
}

impl GameView {
    /// 現在這一刻畫面該用的調色盤；調色盤沒讀到時回傳 `None`（照舊用簡化色調）。
    pub(super) fn time_palette(&self, l: &Loaded, avatar: (u16, u16), lift_cutoff: u8) -> Option<Palette> {
        if l.palettes.len() < 13 {
            return None;
        }
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let indoors = lift_cutoff != 255;
        let (ax, ay) = avatar;
        let dungeon = indoors && l.map.in_dungeon(kind, &l.infos, (ax, ay, 0));
        let (hour, minute) = (self.clock / 60, self.clock % 60);
        // 照 Exult：4–6 是陰天與多雲，霧另算；夜裡沒有霧（Exult 20 點後關掉）。
        let foggy = self.weather.0 == 4 && (6..=20).contains(&hour);
        let cloudy = matches!(self.weather.0, 5 | 6);
        let invisible = l.map.npcs.first().is_some_and(|a| a.flags & 1 != 0);
        // 光源只有天黑的調色盤才會用到；身邊有燈或環境光時（`ambient`）算很亮。
        let light = if self.cheats.infravision {
            0
        } else if self.ambient {
            u32::MAX / 2
        } else if matches!(base(hour, dungeon), DUSK | NIGHT) || matches!(base(hour + 1, dungeon), DUSK | NIGHT) {
            self.light_around(l, avatar, lift_cutoff, dungeon)
        } else {
            0
        };
        let special = self.light > 0 && !self.cheats.infravision;
        let pick = |h: u32| {
            if self.cheats.infravision {
                DAY
            } else {
                finish(base(h, dungeon), cloudy, foggy, light, special, invisible)
            }
        };
        let (now, next) = (pick(hour), pick(hour + 1));
        let (a, b) = (l.palettes.get(now)?, l.palettes.get(next)?);
        Some(if now == next || self.cheats.infravision || special { a.clone() } else { blend(a, b, minute * 256 / 60) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_picks_the_palette_like_exult() {
        assert_eq!([0, 4, 5, 6, 12, 19, 20, 21, 23].map(|h| base(h, false)), [NIGHT, NIGHT, DUSK, DAY, DAY, DAY, DUSK, NIGHT, NIGHT]);
        assert_eq!(base(12, true), NIGHT, "地城裡永遠是夜");
    }

    #[test]
    fn lights_weather_and_invisibility_override_the_time() {
        assert_eq!(finish(NIGHT, false, false, 100, false, false), CANDLE);
        assert_eq!(finish(NIGHT, false, false, 300, false, false), SINGLE_LIGHT);
        assert_eq!(finish(NIGHT, false, false, 900, false, false), MANY_LIGHTS);
        assert_eq!(finish(NIGHT, false, false, 0, true, false), SPELL);
        assert_eq!(finish(DAY, true, false, 0, false, false), OVERCAST);
        assert_eq!(finish(DAY, true, true, 0, false, false), FOG);
        assert_eq!(finish(NIGHT, true, true, 0, false, false), NIGHT, "夜裡不看天氣");
        assert_eq!(finish(DAY, false, false, 999, true, true), INVISIBLE);
    }

    #[test]
    fn blending_goes_from_one_palette_to_the_other() {
        let (a, b) = (Palette([[0, 0, 0]; 256]), Palette([[200, 100, 40]; 256]));
        assert_eq!(blend(&a, &b, 0).0[5], [0, 0, 0]);
        assert_eq!(blend(&a, &b, 128).0[5], [100, 50, 20]);
        assert_eq!(blend(&a, &b, 256).0[5], [200, 100, 40]);
    }
}
