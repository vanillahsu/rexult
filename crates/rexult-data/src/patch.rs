//! 把翻譯檔寫成 Exult 可載入的補丁：
//! - `patch/usecode`：只含有譯文的函式（依 id 覆蓋原函式）
//! - `patch/text.flx`：完整替換的 TEXT.FLX
//!
//! 譯文以 UTF-8 寫入。函式資料區改變長度後，位元組碼裡所有指向字串的位移
//! （`pushs`/`addsi`/`dbgfunc`）都會重新計算；跳躍位移是相對於程式碼本身，不受影響。

use crate::flex::{write_flex, Flex};
use crate::game::GameKind;
use crate::translation::{text_key, usecode_key, Entry, TranslationFile};
use crate::usecode::{operand_len, Usecode};
use crate::Result;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct PatchReport {
    pub functions_patched: usize,
    pub strings_replaced: usize,
    /// 無法安全改寫而放棄的函式（沿用原版）：(函式 id, 原因)。
    pub failed: Vec<(u32, String)>,
}

fn rd16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..)?.first_chunk().map(|s| u16::from_le_bytes(*s))
}

/// 改寫單一（16 位元格式）函式本體。`replace` 為「資料區位移 → 新字串位元組（不含 NUL）」。
pub fn rewrite_function(body: &[u8], replace: &HashMap<u32, Vec<u8>>) -> std::result::Result<Vec<u8>, String> {
    let data_len = rd16(body, 0).ok_or("缺資料區長度")? as usize;
    let data = body.get(2..2 + data_len).ok_or("資料區超出函式範圍")?;
    let rest = &body[2 + data_len..]; // num_args.. externs.. code
    let num_externs = rd16(rest, 4).ok_or("缺 externs 數")? as usize;
    let code_at = 6 + 2 * num_externs;
    if rest.len() < code_at {
        return Err("externs 表超出函式範圍".into());
    }

    // 以 NUL 切段（含空段），逐段決定新內容並記錄位移對照。
    struct Seg {
        old: usize,
        old_len: usize,
        new: usize,
        replaced: bool,
    }
    let mut segs: Vec<Seg> = Vec::new();
    let mut new_data: Vec<u8> = Vec::new();
    let mut off = 0usize;
    while off < data.len() {
        let end = data[off..].iter().position(|&b| b == 0).map_or(data.len(), |n| off + n);
        let has_nul = end < data.len();
        let rep = replace.get(&(off as u32));
        segs.push(Seg { old: off, old_len: end - off, new: new_data.len(), replaced: rep.is_some() });
        match rep {
            Some(bytes) => new_data.extend_from_slice(bytes),
            None => new_data.extend_from_slice(&data[off..end]),
        }
        if has_nul {
            new_data.push(0);
        }
        off = end + 1;
    }
    for k in replace.keys() {
        if !segs.iter().any(|s| s.old == *k as usize && s.old_len > 0) {
            return Err(format!("位移 {k:#06x} 不是字串起點"));
        }
    }
    let map_offset = |o: usize| -> std::result::Result<usize, String> {
        if o > data.len() {
            return Err(format!("字串位移 {o:#06x} 超出資料區"));
        }
        // 找包含 o 的段（o 可指向段尾 NUL）。
        let i = segs.partition_point(|s| s.old <= o);
        if i == 0 {
            return Ok(o); // 資料區為空
        }
        let s = &segs[i - 1];
        if o > s.old + s.old_len {
            return Ok(new_data.len()); // 資料區尾端之後
        }
        if s.replaced && o != s.old {
            return Err(format!("位移 {o:#06x} 指到被翻譯字串的中間"));
        }
        Ok(s.new + (o - s.old))
    };

    // 改寫位元組碼。
    let mut code = rest[code_at..].to_vec();
    let mut ip = 0usize;
    while ip < code.len() {
        let op = code[ip];
        let n = operand_len(op).ok_or_else(|| format!("未知 opcode {op:#04x} @ {ip:#06x}，無法安全改寫"))?;
        if ip + 1 + n > code.len() {
            return Err("位元組碼被截斷".into());
        }
        let fields: &[usize] = match op {
            0x1c | 0x1d => &[0],
            0x4d => &[0, 2],
            0x9c | 0x9d | 0xcd => return Err("32 位元 usecode 不支援".into()),
            _ => &[],
        };
        for &f in fields {
            let at = ip + 1 + f;
            let Some(old) = rd16(&code, at) else {
                return Err(format!("位移 {at:#x} 超出程式碼"));
            };
            let old = old as usize;
            let new = map_offset(old)?;
            let new = u16::try_from(new).map_err(|_| "新資料區超過 64KB".to_string())?;
            code[at..at + 2].copy_from_slice(&new.to_le_bytes());
        }
        ip += 1 + n;
    }

    let new_len = u16::try_from(new_data.len()).map_err(|_| "新資料區超過 64KB".to_string())?;
    let mut out = Vec::with_capacity(2 + new_data.len() + code_at + code.len());
    out.extend(new_len.to_le_bytes());
    out.extend(&new_data);
    out.extend(&rest[..code_at]);
    out.extend(code);
    if out.len() > u16::MAX as usize {
        return Err(format!("函式長度 {} 超過 64KB 上限", out.len()));
    }
    Ok(out)
}

/// 會呼叫 `display_runes` 的函式（告示、墓碑、路牌）：裡面的牌子文字要用符文畫，保持原文。
fn sign_functions(game: GameKind) -> &'static [u16] {
    match game {
        GameKind::BlackGate => &[0x17b, 0x2cb, 0x334],
        GameKind::SerpentIsle => &[0x17b, 0x2c5, 0x334],
    }
}

/// 要寫進補丁的譯文。牌子上的字（直接傳給 `display_runes`，或在告示函式裡先存進變數）略過；
/// 同一函式裡角色喊的話照常翻譯。
fn patch_targets(tr: &TranslationFile) -> HashMap<&str, &str> {
    let signs = sign_functions(tr.game);
    let on_sign = |e: &Entry| !e.roles.is_empty() && e.roles.iter().all(|r| r == "display_runes" || r == "assign") && signs.iter().any(|f| e.key.starts_with(&format!("uc:{f:04x}:")));
    tr.entries.iter().filter(|e| e.is_translated() && !on_sign(e)).map(|e| (e.key.as_str(), e.target.as_str())).collect()
}

/// 由原版 USECODE 與翻譯檔建出補丁 usecode（只含有譯文的函式）。
pub fn build_usecode_patch(original: &[u8], tr: &TranslationFile) -> Result<(Vec<u8>, PatchReport)> {
    let targets = patch_targets(tr);
    let mut report = PatchReport::default();
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let (Some(id), Some(len)) = (rd16(original, pos), rd16(original, pos + 2)) {
        if id == 0xfffe || id == 0xffff {
            return crate::fmt_err("USECODE", "擴充格式（32 位元）原檔不支援補丁");
        }
        let len = len as usize;
        let Some(body) = original.get(pos + 4..pos + 4 + len) else {
            return crate::fmt_err("USECODE", format!("函式 {id:#06x} 超出檔案"));
        };
        pos += 4 + len;

        // 找出此函式的譯文：先解析資料區字串位移。
        let mut replace: HashMap<u32, Vec<u8>> = HashMap::new();
        if let Some(dl) = rd16(body, 0) {
            let data = body.get(2..2 + dl as usize).unwrap_or(&[]);
            let mut off = 0usize;
            while off < data.len() {
                let end = data[off..].iter().position(|&b| b == 0).map_or(data.len(), |n| off + n);
                if end > off {
                    if let Some(t) = targets.get(usecode_key(id as u32, off as u32).as_str()) {
                        if t.contains('\0') {
                            report.failed.push((id as u32, format!("+{off:04x} 譯文含 NUL")));
                            replace.clear();
                            break;
                        }
                        replace.insert(off as u32, t.as_bytes().to_vec());
                    }
                }
                off = end + 1;
            }
        }
        if replace.is_empty() {
            continue;
        }
        match rewrite_function(body, &replace) {
            Ok(new_body) => {
                out.extend(id.to_le_bytes());
                out.extend((new_body.len() as u16).to_le_bytes());
                out.extend(new_body);
                report.functions_patched += 1;
                report.strings_replaced += replace.len();
            }
            Err(e) => report.failed.push((id as u32, e)),
        }
    }
    Ok((out, report))
}

/// 由原版 TEXT.FLX 與翻譯檔建出補丁 text.flx（有譯文的項目改為 UTF-8 + NUL，其餘原樣保留）。
pub fn build_text_flx(original: &Flex, tr: &TranslationFile) -> (Vec<u8>, usize) {
    let targets: HashMap<&str, &str> = tr.entries.iter().filter(|e| e.is_translated()).map(|e| (e.key.as_str(), e.target.as_str())).collect();
    let mut replaced = 0;
    let items: Vec<Vec<u8>> = original
        .raw_entries()
        .enumerate()
        .map(|(i, raw)| match targets.get(text_key(i).as_str()) {
            Some(t) if !t.contains('\0') => {
                replaced += 1;
                let mut v = t.as_bytes().to_vec();
                v.push(0);
                v
            }
            _ => raw.map(<[u8]>::to_vec).unwrap_or_default(),
        })
        .collect();
    (write_flex(&original.title, &items), replaced)
}

/// 重新解析補丁並與原版比對：每個被改寫函式的字串數量、用途標籤須一致，
/// 譯文字串內容須等於譯文、未翻譯字串須逐位元組相同。回傳問題清單（空 = 通過）。
pub fn verify_usecode_patch(original: &[u8], patch: &[u8], tr: &TranslationFile) -> Result<Vec<String>> {
    let orig = Usecode::parse(original)?;
    let new = Usecode::parse(patch)?;
    let by_id: HashMap<u32, &crate::usecode::UcFunction> = orig.functions.iter().map(|f| (f.id, f)).collect();
    let targets = patch_targets(tr);
    let mut problems = Vec::new();
    for nf in &new.functions {
        let Some(of) = by_id.get(&nf.id) else {
            problems.push(format!("補丁含原版沒有的函式 {:#06x}", nf.id));
            continue;
        };
        if nf.strings.len() != of.strings.len() || nf.num_args != of.num_args || nf.num_vars != of.num_vars {
            problems.push(format!("函式 {:#06x} 結構改變", nf.id));
            continue;
        }
        for (o, n) in of.strings.iter().zip(&nf.strings) {
            let expect: Vec<u8> = match targets.get(usecode_key(nf.id, o.offset).as_str()) {
                Some(t) => t.as_bytes().to_vec(),
                None => crate::encode_dos(&o.text).unwrap_or_default(),
            };
            if crate::encode_dos(&n.text).as_deref() != Some(expect.as_slice()) {
                problems.push(format!("{} 內容不符", usecode_key(nf.id, o.offset)));
            }
            if o.uses != n.uses {
                problems.push(format!("{} 用途改變：{:?} → {:?}", usecode_key(nf.id, o.offset), o.uses, n.uses));
            }
        }
        if !nf.scan_complete {
            problems.push(format!("函式 {:#06x} 補丁位元組碼掃描不完整", nf.id));
        }
    }
    Ok(problems)
}

#[derive(Debug, Default)]
pub struct PatchSummary {
    pub report: PatchReport,
    pub text_replaced: usize,
}

/// 產生並驗證補丁後寫入 `out`（`usecode`、`text.flx`）。
/// 驗證失敗時回傳 `Err` 且不寫出任何檔案；個別函式無法改寫則記在 `report.failed`（仍寫出其餘部分）。
pub fn write_patch_dir(game: &crate::game::GameDir, tr: &TranslationFile, out: &std::path::Path) -> Result<PatchSummary> {
    let orig = std::fs::read(game.file("USECODE")?)?;
    let (bytes, report) = build_usecode_patch(&orig, tr)?;
    let problems = verify_usecode_patch(&orig, &bytes, tr)?;
    if !problems.is_empty() {
        return crate::fmt_err("補丁驗證", format!("{}（共 {} 項）", problems[0], problems.len()));
    }
    let flex = Flex::open(game.file("TEXT.FLX")?)?;
    let (text_bytes, text_replaced) = build_text_flx(&flex, tr);
    std::fs::create_dir_all(out)?;
    std::fs::write(out.join("usecode"), &bytes)?;
    if text_replaced > 0 {
        std::fs::write(out.join("text.flx"), text_bytes)?;
    } else {
        let stale = out.join("text.flx");
        if stale.exists() {
            let _ = std::fs::remove_file(&stale);
        }
    }
    Ok(PatchSummary { report, text_replaced })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::GameKind;
    use crate::translation::Entry;
    use crate::usecode::Usecode;

    /// 資料區 "@Hi@\0name\0"；碼：pushs 0; say; pushs 5; callis 5/1; retz
    fn func() -> Vec<u8> {
        let data = b"@Hi@\0name\0";
        let mut b = Vec::new();
        b.extend((data.len() as u16).to_le_bytes());
        b.extend(data);
        b.extend([0, 0, 1, 0, 0, 0]);
        b.extend([0x1d, 0, 0, 0x33, 0x1d, 5, 0, 0x38, 5, 0, 1, 0x32]);
        b
    }

    fn file(body: &[u8], id: u16) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend(id.to_le_bytes());
        f.extend((body.len() as u16).to_le_bytes());
        f.extend(body);
        f
    }

    fn tr(entries: &[(&str, &str)]) -> TranslationFile {
        TranslationFile::new(GameKind::BlackGate, entries.iter().map(|(k, t)| Entry { key: k.to_string(), source: String::new(), target: t.to_string(), roles: vec![] }).collect())
    }

    #[test]
    fn shifts_following_offsets() {
        let orig = file(&func(), 0x10);
        let t = tr(&[("uc:0010:0000", "@你好，旅人！@")]);
        let (patch, rep) = build_usecode_patch(&orig, &t).unwrap();
        assert_eq!((rep.functions_patched, rep.strings_replaced, rep.failed.len()), (1, 1, 0));
        let uc = Usecode::parse(&patch).unwrap();
        let f = &uc.functions[0];
        assert_eq!(f.id, 0x10);
        assert!(f.scan_complete);
        let texts: Vec<_> = f.strings.iter().map(|s| (s.text.as_str(), s.is_dialogue())).collect();
        // Latin-1 解碼 UTF-8 位元組不等於原字串，所以改用位元組比對。
        assert_eq!(f.strings.len(), 2);
        assert_eq!(f.strings[1].text, "name");
        assert_eq!(f.strings[1].roles(GameKind::BlackGate), ["add_answer"]);
        assert!(texts[0].1, "say 用途應保留");
        assert_eq!(crate::encode_dos(&f.strings[0].text).unwrap(), "@你好，旅人！@".as_bytes());
    }

    #[test]
    fn untranslated_function_is_omitted() {
        let orig = file(&func(), 0x10);
        let (patch, rep) = build_usecode_patch(&orig, &tr(&[])).unwrap();
        assert!(patch.is_empty() && rep.functions_patched == 0);
    }

    #[test]
    fn interior_reference_is_rejected() {
        let mut body = func();
        // 把第二個 pushs 改成指到 "@Hi@" 內部（位移 2）。
        let at = body.iter().position(|&b| b == 0x1d).unwrap();
        let second = body[at + 1..].iter().position(|&b| b == 0x1d).unwrap() + at + 1;
        body[second + 1] = 2;
        let r = rewrite_function(&body, &HashMap::from([(0u32, b"x".to_vec())]));
        assert!(r.is_err());
    }

    #[test]
    fn text_flx_patch() {
        let f = Flex::from_bytes(write_flex("T", &[&b"Sword\0"[..], &b""[..], &b"Axe\0"[..]])).unwrap();
        let (bytes, n) = build_text_flx(&f, &tr(&[("text:0000", "劍")]));
        let p = Flex::from_bytes(bytes).unwrap();
        assert_eq!(n, 1);
        assert_eq!(p.get(0), Some("劍\0".as_bytes()));
        assert_eq!(p.get(1), None);
        assert_eq!(p.get(2), Some(&b"Axe\0"[..]));
    }
}
