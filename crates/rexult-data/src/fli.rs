//! 結局用的資料：`ENDGAME.DAT`（IFF 容器）裡的 Autodesk FLI 動畫與 VOC 語音。

/// IFF `FORM` 裡的各段：（標籤, 內容）。每段內容開頭的 8 位元組名稱已經去掉。
pub fn sections(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut p = 12;
    while let Some(head) = data.get(p..p + 8) {
        let (Ok(tag), Ok(len)) = (<[u8; 4]>::try_from(&head[..4]), <[u8; 4]>::try_from(&head[4..])) else { break };
        let len = u32::from_be_bytes(len) as usize;
        let Some(body) = data.get(p + 8..(p + 8).saturating_add(len)) else { break };
        out.push((tag, body.get(8..).unwrap_or_default()));
        p += 8 + len + (len & 1);
    }
    out
}

/// 解開的動畫：每一格是 `width × height` 個調色盤索引。
pub struct Fli {
    pub width: usize,
    pub height: usize,
    pub frames: Vec<Vec<u8>>,
    /// 每個分量 0–63。
    pub palette: [[u8; 3]; 256],
}

/// 循序讀取；超出範圍回傳 `None`。
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }
    fn u16(&mut self) -> Option<usize> {
        self.take(2)?.first_chunk().map(|b| u16::from_le_bytes(*b) as usize)
    }
    fn u32(&mut self) -> Option<usize> {
        self.take(4)?.first_chunk().map(|b| u32::from_le_bytes(*b) as usize)
    }
}

impl Fli {
    /// 只解原版結局用到的區塊：調色盤（11）、差分（12）、清黑（13）、整格壓縮（15）、未壓縮（16）。
    pub fn parse(data: &[u8]) -> Option<Fli> {
        let mut r = Reader(data);
        r.u32()?;
        let magic = r.u16()?;
        let (count, width, height) = (r.u16()?, r.u16()?, r.u16()?);
        if magic != 0xaf11 || width == 0 || height == 0 || width > 640 || height > 480 {
            return None;
        }
        let mut fli = Fli { width, height, frames: Vec::with_capacity(count), palette: [[0; 3]; 256] };
        let mut canvas = vec![0u8; width * height];
        let mut pos = 128;
        for _ in 0..count {
            let mut head = Reader(data.get(pos..)?);
            let (size, _magic, chunks) = (head.u32()?, head.u16()?, head.u16()?);
            head.take(8)?;
            for _ in 0..chunks {
                let len = head.u32()?;
                let kind = head.u16()?;
                let mut body = Reader(head.take(len.checked_sub(6)?)?);
                match kind {
                    11 => fli.read_palette(&mut body)?,
                    12 => delta(&mut body, &mut canvas, width)?,
                    13 => canvas.fill(0),
                    15 => run_length(&mut body, &mut canvas, width)?,
                    16 => canvas.copy_from_slice(body.take(width * height)?),
                    _ => return None,
                }
            }
            fli.frames.push(canvas.clone());
            pos = pos.checked_add(size)?;
        }
        Some(fli)
    }

    fn read_palette(&mut self, r: &mut Reader) -> Option<()> {
        let mut at = 0;
        for _ in 0..r.u16()? {
            at += r.u8()? as usize;
            let n = match r.u8()? {
                0 => 256,
                n => n as usize,
            };
            for &rgb in r.take(n * 3)?.as_chunks::<3>().0 {
                *self.palette.get_mut(at)? = rgb;
                at += 1;
            }
        }
        Some(())
    }

    /// 第 `n` 格的 RGBA。
    pub fn rgba(&self, n: usize) -> Option<Vec<u8>> {
        let widen = |v: u8| (v << 2) | (v >> 4);
        Some(self.frames.get(n)?.iter().flat_map(|&i| self.palette.get(i as usize).map_or([0, 0, 0, 255], |c| [widen(c[0]), widen(c[1]), widen(c[2]), 255])).collect())
    }
}

/// 整格逐行壓縮：正的長度是重複一個值，負的是照抄。
fn run_length(r: &mut Reader, canvas: &mut [u8], width: usize) -> Option<()> {
    for row in canvas.chunks_mut(width) {
        let mut x = 0;
        for _ in 0..r.u8()? {
            let n = r.u8()? as i8;
            let len = n.unsigned_abs() as usize;
            let out = row.get_mut(x..x + len)?;
            if n > 0 {
                out.fill(r.u8()?);
            } else {
                out.copy_from_slice(r.take(len)?);
            }
            x += len;
        }
    }
    Some(())
}

/// 只改有變的地方：正負號的意思和整格壓縮相反。
fn delta(r: &mut Reader, canvas: &mut [u8], width: usize) -> Option<()> {
    let first = r.u16()?;
    let lines = r.u16()?;
    for line in first..first + lines {
        let row = canvas.get_mut(line * width..(line + 1) * width)?;
        let mut x = 0;
        for _ in 0..r.u8()? {
            x += r.u8()? as usize;
            let n = r.u8()? as i8;
            let len = n.unsigned_abs() as usize;
            let out = row.get_mut(x..x + len)?;
            if n < 0 {
                out.fill(r.u8()?);
            } else {
                out.copy_from_slice(r.take(len)?);
            }
            x += len;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: u16, body: &[u8]) -> Vec<u8> {
        let chunk = body.len() + 6;
        let mut v = ((16 + chunk) as u32).to_le_bytes().to_vec();
        v.extend([0xfa, 0xf1, 1, 0]);
        v.extend([0; 8]);
        v.extend((chunk as u32).to_le_bytes());
        v.extend(kind.to_le_bytes());
        v.extend(body);
        v
    }

    #[test]
    fn frames_build_on_each_other() {
        let mut data = vec![0u8; 128];
        data[4..12].copy_from_slice(&[0x11, 0xaf, 2, 0, 4, 0, 2, 0]);
        // 第一格：兩行各一個封包——重複 4 個 7、照抄 4 個。
        data.extend(frame(15, &[1, 4, 7, 1, 0xfc, 1, 2, 3, 4]));
        // 第二格：第 1 行起 1 行，跳 1 格後重複 2 個 9。
        data.extend(frame(12, &[1, 0, 1, 0, 1, 1, 0xfe, 9]));
        let fli = Fli::parse(&data).unwrap();
        assert_eq!(fli.frames, vec![vec![7, 7, 7, 7, 1, 2, 3, 4], vec![7, 7, 7, 7, 1, 9, 9, 4]]);
        assert!(Fli::parse(&data[..150]).is_none(), "截斷的檔案");
    }
}
