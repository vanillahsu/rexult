//! `USECODE` 檔：函式依序排列，每個函式為
//! `id:u16, len:u16, body[len]`（Exult 擴充格式：`0xFFFE` 開頭為 32 位元 id/len，
//! `0xFFFF` 開頭為 16 位元 id + 32 位元 len）。
//!
//! 函式本體 = `data_len` + 字串資料區（NUL 結尾字串，**所有對話文字都在這裡**）
//! + `num_args` + `num_vars` + `num_externs` + externs 表 + 位元組碼。
//!
//! 我們不執行位元組碼，只做線性掃描，找出每個字串被 `say`／`cmps`／intrinsic 呼叫
//! 等哪種方式使用，讓翻譯者知道哪些是 NPC 台詞、哪些是玩家關鍵字。

use crate::game::GameKind;
use crate::{decode_dos, fmt_err, Result};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Use {
    /// 以 `say`（或 `addsi`）輸出，也就是 NPC 說的話。
    Say,
    /// 與玩家輸入做 `cmps` 比對的關鍵字。
    Match,
    /// 作為 intrinsic 呼叫的參數（例如 `add_answer`）。
    Intrinsic(u16),
    /// 作為外部 usecode 函式（`call`）的參數，值為被呼叫的函式 id（常見於 NPC 的 bark 台詞）。
    Call(u16),
    /// 其他指令使用。
    Other(u8),
}

#[derive(Debug, Clone)]
pub struct UcString {
    /// 在函式資料區內的位移（翻譯 key 的一部分）。
    pub offset: u32,
    pub text: String,
    pub uses: Vec<Use>,
}

impl UcString {
    /// 人類可讀的用途標籤，如 `say`、`match`、`add_answer`、`unused`。
    pub fn roles(&self, game: GameKind) -> Vec<String> {
        if self.uses.is_empty() {
            return vec!["unused".into()];
        }
        let mut out: Vec<String> = Vec::new();
        for u in &self.uses {
            let label = match u {
                Use::Say => "say".to_string(),
                Use::Match => "match".to_string(),
                Use::Intrinsic(id) => game.intrinsic_name(*id as usize).map_or_else(|| format!("intrinsic_{id:#x}"), str::to_string),
                Use::Call(f) => format!("call_{f:#06x}"),
                Use::Other(0x12) => "assign".to_string(),
                Use::Other(0x09) => "concat".to_string(),
                Use::Other(0x22) => "compare".to_string(),
                Use::Other(0x2d) => "return".to_string(),
                Use::Other(op) => format!("op_{op:02x}"),
            };
            if !out.contains(&label) {
                out.push(label);
            }
        }
        out
    }

    /// 是否為 NPC 台詞（可能需要翻譯成整句的文字）。
    pub fn is_dialogue(&self) -> bool {
        self.uses.contains(&Use::Say)
    }
}

#[derive(Debug, Clone)]
pub struct UcFunction {
    pub id: u32,
    pub extended: bool,
    pub num_args: u16,
    pub num_vars: u16,
    pub strings: Vec<UcString>,
    /// 位元組碼是否完整掃描（遇到未知 opcode 會提前結束，用途標記可能不完整）。
    pub scan_complete: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Usecode {
    pub functions: Vec<UcFunction>,
    /// 解析時略過的函式（id, 原因）。
    pub skipped: Vec<(u32, String)>,
}

fn rd16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..)?.first_chunk().map(|s| u16::from_le_bytes(*s))
}
fn rd32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk().map(|s| u32::from_le_bytes(*s))
}

/// opcode → 運算元位元組數；未知 opcode 回傳 `None`（取自 Exult `uctools.h`）。
pub(crate) fn operand_len(op: u8) -> Option<usize> {
    Some(match op {
        0x02 | 0x5c | 0x5f => 10,
        0x04 | 0x05 | 0x06 | 0x12 | 0x1c | 0x1d | 0x1e | 0x1f | 0x21 | 0x24 | 0x26 | 0x2f | 0x42 | 0x43 | 0x46 | 0x47 | 0x4c | 0x50 | 0x51 | 0x52 | 0x54 | 0x55 | 0x56 | 0x58 | 0x5a | 0x5b | 0x5d
        | 0x5e | 0x61 => 2,
        0x07 | 0x31 | 0x4d | 0x57 => 4,
        0x38 | 0x39 => 3,
        0x44 | 0xd4 => 1,
        0x09..=0x0f
        | 0x10
        | 0x13
        | 0x14
        | 0x16..=0x1a
        | 0x22
        | 0x25
        | 0x2c
        | 0x2d
        | 0x2e
        | 0x30
        | 0x32
        | 0x33
        | 0x3e
        | 0x3f
        | 0x40
        | 0x48
        | 0x4a
        | 0x4b
        | 0x53
        | 0x59
        | 0x60
        | 0x62
        | 0xae
        | 0xbf
        | 0xc2
        | 0xc3 => 0,
        0x82 | 0xdc | 0xdf => 12,
        0x84 | 0x85 | 0x86 | 0x9c | 0x9d | 0x9f | 0xa4 | 0xc7 | 0xe1 => 4,
        0x87 | 0xb1 => 6,
        0xcd => 8,
        _ => return None,
    })
}

fn is_push_like(op: u8) -> bool {
    matches!(op, 0x13 | 0x14 | 0x1d | 0x1e | 0x1f | 0x21 | 0x3e | 0x42 | 0x44 | 0x48 | 0x4a | 0x9d | 0x9f)
}

impl Usecode {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::parse(&std::fs::read(path)?)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut out = Usecode::default();
        let mut pos = 0usize;
        while pos < bytes.len() {
            let (id, len, hdr, extended) = match rd16(bytes, pos) {
                Some(0xfffe) => match (rd32(bytes, pos + 2), rd32(bytes, pos + 6)) {
                    (Some(id), Some(len)) => (id, len as usize, 10, true),
                    _ => return fmt_err("USECODE", format!("0x{pos:x} 處擴充標頭被截斷")),
                },
                Some(0xffff) => match (rd16(bytes, pos + 2), rd32(bytes, pos + 4)) {
                    (Some(id), Some(len)) => (id as u32, len as usize, 8, true),
                    _ => return fmt_err("USECODE", format!("0x{pos:x} 處擴充標頭被截斷")),
                },
                Some(id) => match rd16(bytes, pos + 2) {
                    Some(len) => (id as u32, len as usize, 4, false),
                    None => return fmt_err("USECODE", format!("0x{pos:x} 處標頭被截斷")),
                },
                None => break, // 檔尾殘餘 1 byte，忽略
            };
            let start = pos + hdr;
            let Some(body) = bytes.get(start..start.saturating_add(len)) else {
                return fmt_err("USECODE", format!("函式 {id:#06x} 長度 {len} 超出檔案"));
            };
            match parse_function(id, extended, body) {
                Ok(f) => out.functions.push(f),
                Err(e) => out.skipped.push((id, e)),
            }
            pos = start + len;
        }
        Ok(out)
    }
}

fn parse_function(id: u32, extended: bool, body: &[u8]) -> std::result::Result<UcFunction, String> {
    let (data_len, data_start) = if extended { (rd32(body, 0).ok_or("缺資料區長度")? as usize, 4) } else { (rd16(body, 0).ok_or("缺資料區長度")? as usize, 2) };
    let data = body.get(data_start..data_start + data_len).ok_or("資料區超出函式範圍")?;
    let mut p = data_start + data_len;
    let num_args = rd16(body, p).ok_or("缺 num_args")?;
    let num_vars = rd16(body, p + 2).ok_or("缺 num_vars")?;
    let num_externs = rd16(body, p + 4).ok_or("缺 externs 數")? as usize;
    p += 6 + 2 * num_externs;
    let externs: Vec<u16> = (0..num_externs).map(|i| rd16(body, p - 2 * num_externs + 2 * i).unwrap_or(0)).collect();
    let code = body.get(p..).ok_or("externs 表超出函式範圍")?;

    // 切出字串（略過空字串）。
    let mut strings = Vec::new();
    let mut off = 0usize;
    while off < data.len() {
        let end = data[off..].iter().position(|&b| b == 0).map_or(data.len(), |n| off + n);
        if end > off {
            strings.push(UcString { offset: off as u32, text: decode_dos(&data[off..end]), uses: Vec::new() });
        }
        off = end + 1;
    }

    let scan_complete = scan_uses(code, &externs, &mut strings);
    Ok(UcFunction { id, extended, num_args, num_vars, strings, scan_complete })
}

fn scan_uses(code: &[u8], externs: &[u16], strings: &mut [UcString]) -> bool {
    let mut add = |offset: u32, u: Use| {
        // 字串可能在資料區中間（尾端重疊）被引用；只認起點精確吻合者。
        if let Ok(i) = strings.binary_search_by_key(&offset, |s| s.offset) {
            if !strings[i].uses.contains(&u) {
                strings[i].uses.push(u);
            }
        }
    };
    let mut pending: Vec<u32> = Vec::new();
    let mut ip = 0usize;
    while ip < code.len() {
        let op = code[ip];
        let Some(n) = operand_len(op) else {
            return false;
        };
        if ip + 1 + n > code.len() {
            return false;
        }
        let args = &code[ip + 1..ip + 1 + n];
        match op {
            0x1d => pending.extend(rd16(args, 0).map(u32::from)),
            0x9d => pending.extend(rd32(args, 0)),
            0x1c => {
                if let Some(off) = rd16(args, 0) {
                    add(u32::from(off), Use::Say);
                }
            }
            0x9c => {
                if let Some(off) = rd32(args, 0) {
                    add(off, Use::Say);
                }
            }
            _ if is_push_like(op) => {}
            _ => {
                let u = match op {
                    0x33 => Use::Say,
                    0x07 | 0x87 => Use::Match,
                    0x38 | 0x39 => rd16(args, 0).map_or(Use::Other(op), Use::Intrinsic),
                    0x24 => rd16(args, 0).and_then(|i| externs.get(usize::from(i))).map_or(Use::Other(op), |&f| Use::Call(f)),
                    other => Use::Other(other),
                };
                for off in pending.drain(..) {
                    add(off, u.clone());
                }
            }
        }
        ip += 1 + n;
    }
    for off in pending {
        add(off, Use::Other(0));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 組一個最小函式：資料區 "@Hello@\0name\0"，程式碼：pushs 0; say; pushs 8; callis 5; retz。
    fn sample() -> Vec<u8> {
        let data = b"@Hello@\0name\0";
        let mut body = Vec::new();
        body.extend((data.len() as u16).to_le_bytes());
        body.extend(data);
        body.extend([0, 0, 1, 0, 0, 0]); // args=0 vars=1 externs=0
        body.extend([0x1d, 0, 0, 0x33]); // pushs 0; say
        body.extend([0x1d, 8, 0, 0x38, 5, 0, 1]); // pushs 8; callis add_answer(5) argc=1
        body.push(0x32);
        let mut f = Vec::new();
        f.extend(0x0096u16.to_le_bytes());
        f.extend((body.len() as u16).to_le_bytes());
        f.extend(body);
        f
    }

    #[test]
    fn parses_strings_and_roles() {
        let uc = Usecode::parse(&sample()).unwrap();
        let f = &uc.functions[0];
        assert_eq!(f.id, 0x96);
        assert!(f.scan_complete);
        assert_eq!(f.strings.len(), 2);
        assert_eq!(f.strings[0].text, "@Hello@");
        assert!(f.strings[0].is_dialogue());
        assert_eq!(f.strings[1].offset, 8);
        assert_eq!(f.strings[1].roles(GameKind::BlackGate), ["add_answer"]);
    }

    #[test]
    fn truncated_is_error() {
        let mut s = sample();
        s.truncate(s.len() - 3);
        assert!(Usecode::parse(&s).is_err());
    }
}
