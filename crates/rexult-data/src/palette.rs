//! `PALETTES.FLX`：每個項目是 256 色調色盤，VGA 6 位元（0–63）。
//! 768 bytes 為單一調色盤；≥1536 bytes 為「雙調色盤」（交錯存放，取第一組）。

use crate::flex::Flex;
use crate::{fmt_err, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette(pub [[u8; 3]; 256]);

impl Palette {
    pub fn from_entry(raw: &[u8]) -> Result<Self> {
        let get = |i: usize| -> Option<u8> {
            let v = if raw.len() == 768 {
                *raw.get(i)?
            } else if raw.len() >= 1536 {
                *raw.get(i * 2)?
            } else {
                return None;
            };
            // 6 位元 → 8 位元。
            let v = (v & 63) as u32;
            Some((v * 255 / 63) as u8)
        };
        let mut pal = [[0u8; 3]; 256];
        for (i, c) in pal.iter_mut().enumerate() {
            for (k, ch) in c.iter_mut().enumerate() {
                match get(i * 3 + k) {
                    Some(v) => *ch = v,
                    None => return fmt_err("調色盤", format!("長度 {} 不是 768 或 ≥1536", raw.len())),
                }
            }
        }
        Ok(Self(pal))
    }

    pub fn from_flex(flex: &Flex, index: usize) -> Result<Self> {
        match flex.get(index) {
            Some(raw) => Self::from_entry(raw),
            None => fmt_err("調色盤", format!("PALETTES.FLX 沒有第 {index} 項")),
        }
    }

    pub fn rgb(&self, index: u8) -> [u8; 3] {
        self.0[index as usize]
    }

    /// 最接近 `want` 的固定色（0xe0 以後會輪轉，不挑）。
    pub fn nearest(&self, want: [u8; 3]) -> u8 {
        let far = |c: &[u8; 3]| c.iter().zip(want).map(|(&a, b)| (i32::from(a) - i32::from(b)).pow(2)).sum::<i32>();
        (0u8..0xe0).min_by_key(|&i| far(&self.0[usize::from(i)])).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_six_bit() {
        let mut raw = vec![0u8; 768];
        raw[3..6].copy_from_slice(&[63, 0, 31]);
        let p = Palette::from_entry(&raw).unwrap();
        assert_eq!(p.rgb(1), [255, 0, 125]);
        assert!(Palette::from_entry(&raw[..100]).is_err());
    }
}
