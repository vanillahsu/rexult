//! 游標圖（POINTERS.SHP）、GUMP 圖形快取與容器／裝備槽位版面。

use super::{ArtImg, ArtKey};
use crate::gpui::RenderImage;
use rexult_data::flex::Flex;
use rexult_data::game::GameDir;
use rexult_data::palette::Palette;
use rexult_ui::make_image;
use std::sync::Arc;

/// 原版游標圖（`POINTERS.SHP` 整個檔案是一個 shape），以及系統游標的隱藏狀態。
pub(super) struct CursorArt {
    frames: Vec<rexult_data::shape::Frame>,
    pal: Option<Palette>,
    pub(super) cache: std::collections::HashMap<(usize, u32), ArtImg>,
    hidden: bool,
}

impl CursorArt {
    pub(super) fn new(game: &GameDir) -> Self {
        let frames = game.file("POINTERS.SHP").ok().and_then(|p| std::fs::read(p).ok()).and_then(|d| rexult_data::shape::parse_shape(&d).ok());
        let pal = game.file("PALETTES.FLX").ok().and_then(|p| Flex::open(p).ok()).and_then(|f| Palette::from_flex(&f, 0).ok());
        Self { frames: frames.unwrap_or_default(), pal, cache: Default::default(), hidden: false }
    }

    /// `(影像, 寬, 高, 熱點 x, 熱點 y)`，單位是螢幕像素。
    pub(super) fn get(&mut self, frame: usize, scale: u32) -> ArtImg {
        let (frames, pal) = (&self.frames, &self.pal);
        self.cache
            .entry((frame, scale))
            .or_insert_with(|| {
                let (f, pal) = (frames.get(frame)?, pal.as_ref()?);
                let im = make_image(&f.to_rgba(pal), f.width, f.height, scale)?;
                let k = scale as f32;
                Some((im, f.width as f32 * k, f.height as f32 * k, f.xleft as f32 * k, f.yabove as f32 * k))
            })
            .clone()
    }

    pub(super) fn drain_cache(&mut self, stale: &mut Vec<Arc<RenderImage>>) {
        stale.extend(self.cache.drain().filter_map(|(_, v)| v.map(|(img, ..)| img)));
    }

    /// 隱藏或還原系統游標（AppKit 的 hide／unhide 要成對呼叫，所以記住狀態）。
    pub(super) fn hide_system(&mut self, hide: bool) {
        if hide == self.hidden {
            return;
        }
        self.hidden = hide;
        #[cfg(target_os = "macos")]
        if hide {
            objc2_app_kit::NSCursor::hide();
        } else {
            objc2_app_kit::NSCursor::unhide();
        }
    }
}

impl Drop for CursorArt {
    fn drop(&mut self) {
        self.hide_system(false);
    }
}

/// 原版 gump 與物品圖的載入與快取（每個影格轉成 2 倍放大的 `RenderImage`）。
pub(super) struct GumpArt {
    gumps: Option<Flex>,
    shapes: Option<Flex>,
    paperdol: Option<Flex>,
    sprites: Option<Flex>,
    faces: Option<Flex>,
    pal: Option<Palette>,
    pub(super) cache: std::collections::HashMap<ArtKey, ArtImg>,
    scale: u32,
}

impl GumpArt {
    pub(super) fn new(game: &GameDir) -> Self {
        let open = |n: &str| game.file(n).ok().and_then(|p| Flex::open(p).ok());
        let pal = open("PALETTES.FLX").and_then(|f| Palette::from_flex(&f, 0).ok());
        Self { gumps: open("GUMPS.VGA"), shapes: open("SHAPES.VGA"), paperdol: open("PAPERDOL.VGA"), sprites: open("SPRITES.VGA"), faces: open("FACES.VGA"), pal, cache: Default::default(), scale: 2 }
    }

    /// 取影像與（寬、高、xleft、yabove，單位是螢幕像素）。
    pub(super) fn set_scale(&mut self, scale: u32, stale: &mut Vec<Arc<RenderImage>>) {
        if scale != self.scale {
            self.scale = scale;
            self.drain_cache(stale);
        }
    }

    pub(super) fn drain_cache(&mut self, stale: &mut Vec<Arc<RenderImage>>) {
        stale.extend(self.cache.drain().filter_map(|(_, v)| v.map(|(img, ..)| img)));
    }

    pub(super) fn get(&mut self, gump: bool, shape: u16, frame: u8) -> ArtImg {
        self.get_k(u8::from(gump), shape, frame)
    }

    /// `SPRITES.VGA`（布地圖、水晶球外框）。
    pub(super) fn get_sprite(&mut self, shape: u16) -> ArtImg {
        self.get_k(3, shape, 0)
    }

    /// `FACES.VGA` 的頭像。
    pub(super) fn get_face(&mut self, shape: u16, frame: u8) -> ArtImg {
        self.get_k(4, shape, frame)
    }

    /// `PAPERDOL.VGA`（蛇島的紙娃娃部件）。
    pub(super) fn get_pd(&mut self, shape: u16, frame: u8) -> ArtImg {
        self.get_k(2, shape, frame)
    }

    fn get_k(&mut self, kind: u8, shape: u16, frame: u8) -> ArtImg {
        if let Some(v) = self.cache.get(&(kind, shape, frame)) {
            return v.clone();
        }
        let v = (|| {
            let flex = match kind {
                1 => self.gumps.as_ref()?,
                3 => self.sprites.as_ref()?,
                2 => self.paperdol.as_ref()?,
                4 => self.faces.as_ref()?,
                _ => self.shapes.as_ref()?,
            };
            let frames = rexult_data::shape::parse_shape(flex.get(shape as usize)?).ok()?;
            let f = frames.get(frame as usize).or_else(|| frames.first())?;
            let im = make_image(&f.to_rgba(self.pal.as_ref()?), f.width, f.height, self.scale)?;
            let k = self.scale as f32;
            Some((im, f.width as f32 * k, f.height as f32 * k, f.xleft as f32 * k, f.yabove as f32 * k))
        })();
        self.cache.insert((kind, shape, frame), v.clone());
        v
    }
}

/// 容器物件的 gump 圖樣（原版寫死在程式裡；取自 Exult 的 container.dat）與物件區 `(x, y, w, h)`、關閉鈕位置。
/// 容器 shape 的 gump 編號、放物品的區域、勾號位置。蛇島版面相同、GUMPS.VGA 編號不同
/// （Exult 的 `container.dat`／`gump_info.txt`）。
pub(super) fn container_gump(shape: u16, si: bool) -> (u16, (i32, i32, i32, i32), (i32, i32)) {
    let g = match shape {
        799 => 0,
        800 => 22,
        801 => 10,
        802 => 9,
        803 => 11,
        804 => 1,
        819 => 8,
        405 => 26,
        406 | 407 | 416 | 679 | 283 => 27,
        _ => 53,
    };
    let (area, check) = match g {
        0 => ((46, 28, 74, 32), (24, 44)),
        1 => ((50, 20, 80, 24), (24, 52)),
        8 => ((32, 32, 40, 40), (28, 112)),
        9 => ((48, 20, 66, 44), (24, 54)),
        10 => ((36, 36, 85, 40), (24, 50)),
        11 => ((42, 32, 70, 26), (24, 44)),
        22 => ((40, 18, 60, 37), (24, 34)),
        26 => ((38, 10, 82, 80), (24, 80)),
        27 => ((36, 12, 70, 26), (24, 34)),
        _ => ((36, 46, 84, 40), (24, 58)),
    };
    let g = match g {
        22 if si => 18,
        26 if si => 21,
        27 if si => 22,
        53 if si => 48,
        g => g,
    };
    (g, area, check)
}

/// 主角 gump（GUMPS.VGA 57）上各裝備欄位的物件中心座標。
pub(super) fn actor_slot_pos(slot: u8) -> Option<(i32, i32)> {
    use rexult_data::monsters::slot::*;
    Some(match slot {
        HEAD => (114, 10),
        CLOAK => (115, 24),
        BELT => (115, 37),
        LHAND => (115, 55),
        LFINGER => (115, 71),
        LEGS => (114, 85),
        FEET => (76, 98),
        RFINGER => (35, 70),
        RHAND | BOTH => (37, 56),
        TORSO => (37, 37),
        NECK => (37, 24),
        QUIVER => (37, 11),
        _ => return None,
    })
}

/// `READY.DAT` 的欄位碼 → 紙娃娃欄位編號。
pub(super) fn pd_spot(slot: u8) -> Option<i32> {
    use rexult_data::monsters::slot::*;
    use rexult_data::paperdoll::spot;
    Some(match slot {
        HEAD => spot::HEAD,
        NECK => spot::AMULET,
        TORSO => spot::TORSO,
        LEGS => spot::LEGS,
        FEET => spot::FEET,
        LHAND | BOTH => spot::LHAND,
        RHAND => spot::RHAND,
        LFINGER => spot::LFINGER,
        RFINGER => spot::RFINGER,
        BELT => spot::BELT,
        QUIVER => spot::QUIVER,
        CLOAK => spot::CLOAK,
        GLOVES => spot::GLOVES,
        EARRINGS => spot::EARRINGS,
        _ => return None,
    })
}
