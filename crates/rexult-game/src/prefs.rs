//! 顯示偏好（亮度、畫面倍率、頭像列版式、Exult 調色盤）：存成資料夾裡的 `prefs.txt`，每行 `名稱 值`，下次開遊戲接著用。
//! 測試時不讀不寫，免得動到使用者的檔案。

use std::path::PathBuf;

/// 頭像列的樣子有幾種（0 是關）。
pub const FACE_MODES: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    pub gamma: f32,
    pub zoom: i32,
    pub face_stats: u8,
    pub exult_palette: bool,
    /// 上次是不是全螢幕。
    pub fullscreen: bool,
    /// 獨立音量倍率（0.0–1.0）。
    pub music_vol: f32,
    pub sfx_vol: f32,
    pub voice_vol: f32,
    /// 像素放大模式（0=Pixel, 1=Sharp, 2=Smooth）。
    pub scale_mode: u8,
    /// 靜音狀態。
    pub muted: bool,
    /// HD-2D 氛圍模式（0=關, 1=柔和, 2=濃郁）。
    pub hd2d: u8,
    /// HD-2D 移軸景深（預設開）。
    pub hd2d_dof: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { gamma: 1.0, zoom: 0, face_stats: 0, exult_palette: false, fullscreen: false, music_vol: 1.0, sfx_vol: 1.0, voice_vol: 1.0, scale_mode: 1, muted: false, hd2d: 0, hd2d_dof: true }
    }
}

fn path() -> PathBuf {
    crate::paths::data_dir().join("prefs.txt")
}

impl Prefs {
    /// 讀檔；沒有檔、讀不懂的行都用預設值，數值夾在合理範圍內。
    pub fn parse(text: &str) -> Prefs {
        let mut p = Prefs::default();
        let unit = |v: &str| v.parse::<f32>().ok().filter(|x| x.is_finite()).map_or(1.0, |x| x.clamp(0.0, 1.0));
        for line in text.lines() {
            let mut it = line.split_whitespace();
            let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
            match k {
                "gamma" => p.gamma = v.parse::<f32>().ok().filter(|g| g.is_finite()).map_or(1.0, |g| g.clamp(0.4, 2.5)),
                "zoom" => p.zoom = v.parse::<i32>().map_or(0, |z| z.clamp(-6, 6)),
                "face_stats" => p.face_stats = v.parse::<u8>().map_or(0, |f| f.min(FACE_MODES - 1)),
                "exult_palette" => p.exult_palette = v == "1",
                "fullscreen" => p.fullscreen = v == "1",
                "music_vol" => p.music_vol = unit(v),
                "sfx_vol" => p.sfx_vol = unit(v),
                "voice_vol" => p.voice_vol = unit(v),
                "scale_mode" => p.scale_mode = v.parse::<u8>().map_or(1, |m| m.min(2)),
                "muted" => p.muted = v == "1",
                "hd2d" => p.hd2d = v.parse::<u8>().map_or(0, |m| m.min(2)),
                "hd2d_dof" => {
                    p.hd2d_dof = match v {
                        "1" => true,
                        "0" => false,
                        _ => p.hd2d_dof,
                    };
                }
                _ => {}
            }
        }
        p
    }

    pub fn render(&self) -> String {
        format!(
            "gamma {:.1}\nzoom {}\nface_stats {}\nexult_palette {}\nfullscreen {}\nmusic_vol {:.2}\nsfx_vol {:.2}\nvoice_vol {:.2}\nscale_mode {}\nmuted {}\nhd2d {}\nhd2d_dof {}\n",
            self.gamma,
            self.zoom,
            self.face_stats,
            u8::from(self.exult_palette),
            u8::from(self.fullscreen),
            self.music_vol,
            self.sfx_vol,
            self.voice_vol,
            self.scale_mode,
            u8::from(self.muted),
            self.hd2d,
            u8::from(self.hd2d_dof),
        )
    }

    pub fn load() -> Prefs {
        if cfg!(test) {
            return Prefs::default();
        }
        std::fs::read_to_string(path()).map(|t| Prefs::parse(&t)).unwrap_or_default()
    }

    /// 寫檔失敗就算了（偏好不重要）。
    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, self.render());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_junk_falls_back() {
        let p =
            Prefs { gamma: 1.3, zoom: -2, face_stats: 3, exult_palette: true, fullscreen: true, music_vol: 0.7, sfx_vol: 0.5, voice_vol: 0.9, scale_mode: 2, muted: true, hd2d: 2, hd2d_dof: false };
        assert_eq!(Prefs::parse(&p.render()), p);
        assert!(Prefs::parse(&Prefs { hd2d_dof: true, ..p }.render()).hd2d_dof);
        let q = Prefs::parse("gamma 99\nzoom x\nface_stats 200\nfoo\nexult_palette 0\nmusic_vol 5\nsfx_vol -1\nvoice_vol nan\nscale_mode 9\nmuted 0\nhd2d 9\nhd2d_dof junk\n");
        assert_eq!(
            q,
            Prefs {
                gamma: 2.5,
                zoom: 0,
                face_stats: FACE_MODES - 1,
                exult_palette: false,
                fullscreen: false,
                music_vol: 1.0,
                sfx_vol: 0.0,
                voice_vol: 1.0,
                scale_mode: 2,
                muted: false,
                hd2d: 2,
                hd2d_dof: true
            }
        );
    }
}
