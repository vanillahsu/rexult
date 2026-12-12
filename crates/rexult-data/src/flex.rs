//! FLEX 封存檔：0x50 bytes 標題、`0xFFFF1A00` 魔術數、項目數，
//! 0x80 起為 (offset: u32, size: u32) 的索引表。

use crate::{fmt_err, Result};
use std::path::Path;

const TITLE_LEN: usize = 0x50;
const HEADER_LEN: usize = 0x80;
const MAGIC: u32 = 0xFFFF_1A00;

#[derive(Debug, Clone)]
pub struct Flex {
    pub title: String,
    data: Vec<u8>,
    entries: Vec<(usize, usize)>,
}

fn u32le(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk().map(|s| u32::from_le_bytes(*s))
}

impl Flex {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_bytes(std::fs::read(path)?)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        if data.len() < HEADER_LEN || u32le(&data, TITLE_LEN) != Some(MAGIC) {
            return fmt_err("FLEX", "標頭魔術數不符");
        }
        let title_end = data[..TITLE_LEN].iter().position(|&b| b == 0).unwrap_or(TITLE_LEN);
        let title = crate::decode_dos(&data[..title_end]);
        let Some(count) = u32le(&data, TITLE_LEN + 4) else {
            return fmt_err("FLEX", "標頭被截斷");
        };
        let count = count as usize;
        let mut entries = Vec::with_capacity(count.min(1 << 20));
        for i in 0..count {
            let at = HEADER_LEN + i * 8;
            let (Some(off), Some(size)) = (u32le(&data, at), u32le(&data, at + 4)) else {
                return fmt_err("FLEX", format!("索引表在第 {i} 項被截斷"));
            };
            let (off, size) = (off as usize, size as usize);
            if size > 0 && off.checked_add(size).is_none_or(|end| end > data.len()) {
                return fmt_err("FLEX", format!("第 {i} 項超出檔案範圍"));
            }
            entries.push((off, size));
        }
        Ok(Self { title, data, entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 取得第 `index` 項的內容；不存在或大小為 0 回傳 `None`。
    pub fn raw_entries(&self) -> impl Iterator<Item = Option<&[u8]>> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }

    pub fn get(&self, index: usize) -> Option<&[u8]> {
        let &(off, size) = self.entries.get(index)?;
        (size > 0).then(|| &self.data[off..off + size])
    }
}

/// 寫出 FLEX 檔（空項目以 offset 0、size 0 表示）。
pub fn write_flex<T: AsRef<[u8]>>(title: &str, items: &[T]) -> Vec<u8> {
    let mut out = vec![0u8; HEADER_LEN + items.len() * 8];
    let t = title.as_bytes();
    out[..t.len().min(TITLE_LEN - 1)].copy_from_slice(&t[..t.len().min(TITLE_LEN - 1)]);
    out[TITLE_LEN..TITLE_LEN + 4].copy_from_slice(&MAGIC.to_le_bytes());
    out[TITLE_LEN + 4..TITLE_LEN + 8].copy_from_slice(&(items.len() as u32).to_le_bytes());
    for (i, item) in items.iter().enumerate() {
        let item = item.as_ref();
        if item.is_empty() {
            continue;
        }
        let off = out.len() as u32;
        out[HEADER_LEN + i * 8..][..4].copy_from_slice(&off.to_le_bytes());
        out[HEADER_LEN + i * 8 + 4..][..4].copy_from_slice(&(item.len() as u32).to_le_bytes());
        out.extend_from_slice(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let f = Flex::from_bytes(write_flex("test", &[&b"abc"[..], &b""[..], &b"de"[..]])).unwrap();
        assert_eq!(f.len(), 3);
        assert_eq!(f.title, "test");
        assert_eq!(f.get(0), Some(&b"abc"[..]));
        assert_eq!(f.get(1), None);
        assert_eq!(f.get(2), Some(&b"de"[..]));
        assert_eq!(f.get(3), None);
    }

    #[test]
    fn rejects_garbage() {
        assert!(Flex::from_bytes(vec![0; 200]).is_err());
        let mut bad = write_flex("x", &[&b"abc"[..]]);
        bad[HEADER_LEN + 4] = 0xff; // size 過大
        assert!(Flex::from_bytes(bad).is_err());
    }
}
