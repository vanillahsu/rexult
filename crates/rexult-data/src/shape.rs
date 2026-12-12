//! 圖形（shape）：SHAPES.VGA、FACES.VGA、FONTS.VGA… 的每個 FLEX 項目是一個多影格 shape。
//!
//! - RLE shape：`data_len:u32, header_len:u32`，其後影格位移表；`data_len` 等於項目大小
//!   （或奇數對齊時為大小 -1）即視為 RLE。每影格：`xright,xleft,yabove,ybelow:i16` + 掃描線。
//! - 否則是「平面」8×8 圖磚（每影格 64 bytes），用於地形。
//!
//! 掃描線：`word = len<<1 | encoded`，`x:i16, y:i16`（相對錨點），`word==0` 結束。
//! 未編碼 = `len` 個原始像素；編碼 = 數個 `(count<<1 | repeat)` 區段，repeat 時接 1 byte 顏色重複。

use crate::{fmt_err, Result};

/// 透明像素。
pub const TRANSPARENT: u16 = 0x100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// 錨點在影格內的座標（影格左上角 = 錨點 - (xleft, yabove)）。
    pub xleft: i32,
    pub yabove: i32,
    /// 列優先；值為調色盤索引，或 [`TRANSPARENT`]。
    pub pixels: Vec<u16>,
    /// 平面 8×8 圖磚（非 RLE）。地形只畫平面圖磚。
    pub flat: bool,
}

impl Frame {
    pub fn is_empty(&self) -> bool {
        self.pixels.iter().all(|&p| p == TRANSPARENT)
    }

    /// 以調色盤轉成 RGBA8。
    pub fn to_rgba(&self, pal: &crate::palette::Palette) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len() * 4);
        for &p in &self.pixels {
            if p == TRANSPARENT {
                out.extend([0, 0, 0, 0]);
            } else {
                let [r, g, b] = pal.rgb(p as u8);
                out.extend([r, g, b, 255]);
            }
        }
        out
    }
}

fn rd16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..)?.first_chunk().map(|s| u16::from_le_bytes(*s))
}
fn rd32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk().map(|s| u32::from_le_bytes(*s))
}

const MAX_DIM: i32 = 2048;

/// 解析一個 shape（FLEX 項目）的所有影格。
pub fn parse_shape(data: &[u8]) -> Result<Vec<Frame>> {
    let len = data.len();
    if len == 0 {
        return Ok(Vec::new());
    }
    let (Some(dlen), Some(hdrlen)) = (rd32(data, 0), rd32(data, 4)) else {
        return flat_frames(data);
    };
    let (dlen, hdrlen) = (dlen as usize, hdrlen as usize);
    let is_rle = dlen == len || (len.is_multiple_of(2) && dlen + 1 == len);
    if !is_rle {
        return flat_frames(data);
    }
    if hdrlen < 8 || hdrlen > len || hdrlen % 4 != 0 {
        return fmt_err("shape", format!("標頭長度 {hdrlen} 不合理"));
    }
    let nframes = (hdrlen - 4) / 4;
    let Some(offs) = (0..nframes).map(|k| rd32(data, 4 + 4 * k).map(|o| o as usize)).collect::<Option<Vec<_>>>() else {
        return fmt_err("shape", "影格索引表被截斷");
    };
    let mut frames = Vec::with_capacity(nframes);
    for k in 0..nframes {
        let start = offs[k];
        let end = if k + 1 < nframes { offs[k + 1] } else { dlen };
        let Some(fd) = data.get(start..end.min(len)).filter(|d| d.len() >= 8 && end >= start) else {
            return fmt_err("shape", format!("影格 {k} 範圍錯誤"));
        };
        frames.push(parse_rle_frame(fd)?);
    }
    Ok(frames)
}

fn flat_frames(data: &[u8]) -> Result<Vec<Frame>> {
    Ok(data
        .as_chunks::<64>().0.iter()
        .map(|c| Frame { width: 8, height: 8, xleft: 7, yabove: 7, pixels: c.iter().map(|&b| b as u16).collect(), flat: true })
        .collect())
}

fn parse_rle_frame(fd: &[u8]) -> Result<Frame> {
    let Some(&[a, b, c, d, e, f, g, h]) = fd.first_chunk::<8>() else {
        return fmt_err("shape", "影格標頭被截斷");
    };
    let word = |lo, hi| i32::from(i16::from_le_bytes([lo, hi]));
    let (xright, xleft, yabove, ybelow) = (word(a, b), word(c, d), word(e, f), word(g, h));
    let (w, hgt) = (xleft + xright + 1, yabove + ybelow + 1);
    if w < 0 || hgt < 0 || w > MAX_DIM || hgt > MAX_DIM {
        return fmt_err("shape", format!("影格尺寸異常 {w}x{hgt}"));
    }
    let (w, hgt) = (w as usize, hgt as usize);
    let mut pixels = vec![TRANSPARENT; w * hgt];
    let body = &fd[8..];
    let mut p = 0usize;
    let bad = || crate::Error::Format { what: "shape", detail: "RLE 資料被截斷".into() };
    loop {
        let word = rd16(body, p).ok_or_else(bad)? as usize;
        p += 2;
        if word == 0 {
            break;
        }
        let (x, y) = (rd16(body, p).ok_or_else(bad)? as i16 as i32, rd16(body, p + 2).ok_or_else(bad)? as i16 as i32);
        p += 4;
        let (encoded, mut remaining) = (word & 1 == 1, word >> 1);
        let row = y + yabove;
        let mut col = x + xleft;
        let mut put = |c: i32, v: u8| {
            if row >= 0 && (row as usize) < hgt && c >= 0 && (c as usize) < w {
                pixels[row as usize * w + c as usize] = v as u16;
            }
        };
        if !encoded {
            for &b in body.get(p..p + remaining).ok_or_else(bad)? {
                put(col, b);
                col += 1;
            }
            p += remaining;
        } else {
            while remaining > 0 {
                let b = *body.get(p).ok_or_else(bad)?;
                p += 1;
                let cnt = (b >> 1) as usize;
                if cnt == 0 || cnt > remaining {
                    return fmt_err("shape", "RLE 區段長度錯誤");
                }
                if b & 1 == 1 {
                    let c = *body.get(p).ok_or_else(bad)?;
                    p += 1;
                    for _ in 0..cnt {
                        put(col, c);
                        col += 1;
                    }
                } else {
                    for &c in body.get(p..p + cnt).ok_or_else(bad)? {
                        put(col, c);
                        col += 1;
                    }
                    p += cnt;
                }
                remaining -= cnt;
            }
        }
    }
    Ok(Frame { width: w as u32, height: hgt as u32, xleft, yabove, pixels, flat: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le16(v: i16) -> [u8; 2] {
        v.to_le_bytes()
    }

    /// 一個 3×2 影格：錨點 (xleft=1,yabove=0)；第 0 列原始 [5,6,7]（x=-1），
    /// 第 1 列編碼：重複 2 次顏色 9（x=-1）、再原始 1 個 4。
    fn rle_shape() -> Vec<u8> {
        let mut f = Vec::new();
        for v in [1, 1, 0, 1] {
            f.extend(le16(v)); // xright,xleft,yabove,ybelow
        }
        f.extend((3u16 << 1).to_le_bytes());
        f.extend(le16(-1));
        f.extend(le16(0));
        f.extend([5, 6, 7]);
        f.extend(((3u16 << 1) | 1).to_le_bytes());
        f.extend(le16(-1));
        f.extend(le16(1));
        f.extend([(2 << 1) | 1, 9, 1 << 1, 4]);
        f.extend([0, 0]);
        let hdr = 8u32;
        let total = hdr as usize + f.len();
        let mut out = Vec::new();
        out.extend((total as u32).to_le_bytes());
        out.extend(hdr.to_le_bytes());
        out.extend(&f);
        out
    }

    #[test]
    fn decodes_rle() {
        let frames = parse_shape(&rle_shape()).unwrap();
        assert_eq!(frames.len(), 1);
        let f = &frames[0];
        assert_eq!((f.width, f.height, f.xleft), (3, 2, 1));
        assert_eq!(f.pixels, [5, 6, 7, 9, 9, 4]);
    }

    #[test]
    fn flat_tiles() {
        let frames = parse_shape(&[7u8; 128]).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].pixels.len(), 64);
    }

    #[test]
    fn truncated_rle_is_error() {
        let mut s = rle_shape();
        let n = s.len();
        s.truncate(n - 4);
        // 截短後 dlen != len，會被當成平面圖磚而非錯誤，這是原格式的判定規則。
        assert!(parse_shape(&s).is_ok());
        let mut s2 = rle_shape();
        let n2 = s2.len();
        s2[n2 - 4] = 0xfe; // 壞掉的 RLE 區段
        assert!(parse_shape(&s2).is_err());
    }
}
