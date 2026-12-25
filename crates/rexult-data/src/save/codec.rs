//! 存檔的二進位讀寫輔助型別（`W`/`R`）與區段編解碼。

use super::*;

pub(super) struct W(pub(super) Vec<u8>);
impl W {
    pub(super) fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub(super) fn u16(&mut self, v: u16) {
        self.0.extend(v.to_le_bytes());
    }
    pub(super) fn u32(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }
    pub(super) fn u64(&mut self, v: u64) {
        self.0.extend(v.to_le_bytes());
    }
}

pub(super) fn write_world(w: &mut W, s: &WorldState) {
    w.u8(1);
    w.u32(s.day);
    w.u32(s.timers.len() as u32);
    for &(id, at) in &s.timers {
        w.u64(id as u64);
        w.u64(at as u64);
    }
    w.u32(s.ids.len() as u32);
    for &(num, ident, temperature) in &s.ids {
        w.u16(num);
        w.u64(ident as u64);
        w.u64(temperature as u64);
    }
    w.u32(s.owned.len() as u32);
    for &(x, y, z, shape) in &s.owned {
        w.u16(x);
        w.u16(y);
        w.u8(z);
        w.u16(shape);
    }
    w.u32(s.light);
    w.u8(u8::from(s.ambient));
    w.u8(u8::from(s.combat));
    let (track, repeat) = s.music.unwrap_or((u16::MAX, false));
    w.u16(track);
    w.u8(u8::from(repeat));
    w.u32(s.eggs.len() as u32);
    for &(egg, criteria, distance) in &s.eggs {
        w.u32(egg);
        w.u8(criteria);
        w.u8(distance);
    }
    w.u32(s.stowed.len() as u32);
    for &(num, at) in &s.stowed {
        w.u16(num);
        w.u16(at);
    }
    w.u32(s.foes.len() as u32);
    for &(num, foe) in &s.foes {
        w.u16(num);
        w.u16(foe);
    }
    w.u32(s.egg_data.len() as u32);
    for &(egg, data1, flags) in &s.egg_data {
        w.u32(egg);
        w.u16(data1);
        w.u8(flags);
    }
}

pub(super) fn read_world(r: &mut R) -> Option<WorldState> {
    if r.u8()? != 1 {
        return None;
    }
    let mut s = WorldState { day: r.u32()?, ..Default::default() };
    for _ in 0..r.u32()? {
        s.timers.push((r.u64()? as i64, r.u64()? as i64));
    }
    for _ in 0..r.u32()? {
        s.ids.push((r.u16()?, r.u64()? as i64, r.u64()? as i64));
    }
    for _ in 0..r.u32()? {
        s.owned.push((r.u16()?, r.u16()?, r.u8()?, r.u16()?));
    }
    s.light = r.u32()?;
    s.ambient = r.u8()? != 0;
    s.combat = r.u8()? != 0;
    let (track, repeat) = (r.u16()?, r.u8()? != 0);
    s.music = (track != u16::MAX).then_some((track, repeat));
    // 舊存檔到這裡就結束。
    for _ in 0..r.u32().unwrap_or(0) {
        s.eggs.push((r.u32()?, r.u8()?, r.u8()?));
    }
    for _ in 0..r.u32().unwrap_or(0) {
        s.stowed.push((r.u16()?, r.u16()?));
    }
    // 舊版寫到這裡為止。
    let Some(n) = r.u32() else { return Some(s) };
    for _ in 0..n {
        s.foes.push((r.u16()?, r.u16()?));
    }
    // 舊版寫到這裡為止。
    for _ in 0..r.u32().unwrap_or(0) {
        s.egg_data.push((r.u32()?, r.u16()?, r.u8()?));
    }
    Some(s)
}

pub(super) struct R<'a>(pub(super) &'a [u8], pub(super) usize);
impl R<'_> {
    pub(super) fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.1.checked_add(n)?;
        let s = self.0.get(self.1..end)?;
        self.1 = end;
        Some(s)
    }
    pub(super) fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    pub(super) fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    pub(super) fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub(super) fn u64(&mut self) -> Option<u64> {
        self.take(8).and_then(|b| b.first_chunk().map(|a| u64::from_le_bytes(*a)))
    }
}

pub(super) fn write_pos(w: &mut W, (x, y, z): (u16, u16, u8)) {
    w.u16(x);
    w.u16(y);
    w.u8(z);
}

pub(super) fn read_pos(r: &mut R) -> Option<(u16, u16, u8)> {
    Some((r.u16()?, r.u16()?, r.u8()?))
}

pub(super) fn write_tasks(w: &mut W, tasks: &Tasks) {
    use crate::script::Cell;
    w.u32(tasks.scripts.len() as u32);
    for s in &tasks.scripts {
        match s.target {
            SavedTarget::Npc(n) => {
                w.u8(0);
                w.u32(n);
            }
            SavedTarget::Obj { pos, shape } => {
                w.u8(1);
                write_pos(w, pos);
                w.u16(shape);
            }
            SavedTarget::Virtual { pos, shape, frame } => {
                w.u8(2);
                write_pos(w, pos);
                w.u16(shape);
                w.u8(frame);
            }
            SavedTarget::Carried { owner, shape, frame, quality } => {
                w.u8(3);
                match owner {
                    SavedOwner::Avatar => w.u8(0),
                    SavedOwner::Npc(num) => {
                        w.u8(1);
                        w.u32(num);
                    }
                    SavedOwner::Container { pos, shape } => {
                        w.u8(2);
                        write_pos(w, pos);
                        w.u16(shape);
                    }
                }
                w.u16(shape);
                w.u8(frame);
                w.u8(quality);
            }
        }
        w.u32(s.wait);
        w.u32(s.ip);
        w.u8(u8::from(s.no_halt) | u8::from(s.must_finish) << 1);
        w.u32(s.ops.len() as u32);
        for c in &s.ops {
            match c {
                Cell::Int(v) => {
                    w.u8(0);
                    w.u64(*v as u64);
                }
                Cell::Str(t) => {
                    w.u8(1);
                    w.u32(t.len() as u32);
                    w.0.extend(t.as_bytes());
                }
            }
        }
    }
    w.u32(tasks.calls.len() as u32);
    for c in &tasks.calls {
        w.u16(c.function);
        write_pos(w, c.at);
        w.u16(c.shape);
        w.u8(c.frame);
        w.u8(c.event);
        w.u32(c.npc.unwrap_or(u32::MAX));
    }
}

pub(super) fn read_tasks(r: &mut R) -> Option<Tasks> {
    use crate::script::Cell;
    let mut tasks = Tasks::default();
    for _ in 0..r.u32()? {
        let target = match r.u8()? {
            0 => SavedTarget::Npc(r.u32()?),
            1 => SavedTarget::Obj { pos: read_pos(r)?, shape: r.u16()? },
            2 => SavedTarget::Virtual { pos: read_pos(r)?, shape: r.u16()?, frame: r.u8()? },
            3 => {
                let owner = match r.u8()? {
                    0 => SavedOwner::Avatar,
                    1 => SavedOwner::Npc(r.u32()?),
                    2 => SavedOwner::Container { pos: read_pos(r)?, shape: r.u16()? },
                    _ => return None,
                };
                SavedTarget::Carried { owner, shape: r.u16()?, frame: r.u8()?, quality: r.u8()? }
            }
            _ => return None,
        };
        let (wait, ip, flags) = (r.u32()?, r.u32()?, r.u8()?);
        let mut ops = Vec::new();
        for _ in 0..r.u32()? {
            ops.push(match r.u8()? {
                0 => Cell::Int(r.u64()? as i64),
                _ => {
                    let n = r.u32()? as usize;
                    Cell::Str(String::from_utf8_lossy(r.take(n)?).into_owned())
                }
            });
        }
        tasks.scripts.push(SavedScript { target, wait, ip, no_halt: flags & 1 != 0, must_finish: flags & 2 != 0, ops });
    }
    for _ in 0..r.u32()? {
        let (function, at, shape, frame, event, npc) = (r.u16()?, read_pos(r)?, r.u16()?, r.u8()?, r.u8()?, r.u32()?);
        tasks.calls.push(SavedCall { function, at, shape, frame, event, npc: (npc != u32::MAX).then_some(npc) });
    }
    Some(tasks)
}

pub(super) fn write_items(w: &mut W, items: &[Item]) {
    w.u32(items.len() as u32);
    for it in items {
        // shape 編號小於 0x400，最高位元拿來表示後面跟著法術書內容（舊存檔沒有）。
        // shape 編號遠小於 0x1000：高四位元表示有沒有法術圈、quality、是不是別人的、視窗裡的位置。
        w.u16(it.shape | if it.circles.is_some() { 0x8000 } else { 0 } | if it.quality != 0 { 0x4000 } else { 0 } | if it.owned { 0x2000 } else { 0 } | if it.pos.is_some() { 0x1000 } else { 0 });
        w.u8(it.frame);
        w.u16(it.quantity);
        if let Some(c) = it.circles {
            w.0.extend(c);
        }
        if it.quality != 0 {
            w.u8(it.quality);
        }
        if let Some((x, y)) = it.pos {
            w.u8(x);
            w.u8(y);
        }
        write_items(w, &it.children);
    }
}

pub(super) fn read_items(r: &mut R, depth: usize) -> Option<Vec<Item>> {
    let n = r.u32()? as usize;
    if n > 100_000 || depth > 16 {
        return None;
    }
    let rem = r.0.len().saturating_sub(r.1);
    let mut v = Vec::with_capacity(n.min(rem / 9));
    for _ in 0..n {
        let (shape, frame, quantity) = (r.u16()?, r.u8()?, r.u16()?);
        let circles = if shape & 0x8000 != 0 { Some(r.take(9)?.try_into().ok()?) } else { None };
        let quality = if shape & 0x4000 != 0 { r.u8()? } else { 0 };
        let pos = if shape & 0x1000 != 0 { Some((r.u8()?, r.u8()?)) } else { None };
        v.push(Item { shape: shape & 0x0fff, frame, quantity, children: read_items(r, depth + 1)?, circles, quality, owned: shape & 0x2000 != 0, stowed: false, pos });
    }
    Some(v)
}

const MAX_VALUE_DEPTH: usize = 32;

fn write_value(w: &mut W, v: &crate::vm::Value) {
    use crate::vm::Value;
    match v {
        Value::Undef => w.u8(0),
        Value::Int(n) => {
            w.u8(1);
            w.u64(*n as u64);
        }
        Value::Str(s) => {
            w.u8(2);
            w.u32(s.len() as u32);
            w.0.extend(s.as_bytes());
        }
        Value::Array(items) => {
            w.u8(3);
            w.u32(items.len() as u32);
            for item in items {
                write_value(w, item);
            }
        }
        Value::Ptr(p) => {
            w.u8(4);
            w.u32(*p as u32);
        }
    }
}

fn read_value(r: &mut R, depth: usize) -> Option<crate::vm::Value> {
    use crate::vm::Value;
    if depth > MAX_VALUE_DEPTH {
        return None;
    }
    match r.u8()? {
        0 => Some(Value::Undef),
        1 => Some(Value::Int(r.u64()? as i64)),
        2 => {
            let len = r.u32()? as usize;
            let bytes = r.take(len)?;
            Some(Value::Str(String::from_utf8_lossy(bytes).into_owned()))
        }
        3 => {
            let n = r.u32()? as usize;
            let rem = r.0.len().saturating_sub(r.1);
            let mut items = Vec::with_capacity(n.min(rem));
            for _ in 0..n {
                items.push(read_value(r, depth + 1)?);
            }
            Some(Value::Array(items))
        }
        4 => Some(Value::Ptr(r.u32()? as i32)),
        _ => None,
    }
}

pub(super) fn write_statics(w: &mut W, (global, by_fn): &crate::vm::SavedStatics) {
    w.u32(global.len() as u32);
    for v in global {
        write_value(w, v);
    }
    w.u32(by_fn.len() as u32);
    for (id, vals) in by_fn {
        w.u32(*id);
        w.u32(vals.len() as u32);
        for v in vals {
            write_value(w, v);
        }
    }
}

pub(super) fn read_statics(r: &mut R) -> Option<crate::vm::SavedStatics> {
    let gn = r.u32()? as usize;
    let rem = r.0.len().saturating_sub(r.1);
    let mut global = Vec::with_capacity(gn.min(rem));
    for _ in 0..gn {
        global.push(read_value(r, 0)?);
    }
    let fn_n = r.u32()? as usize;
    let rem = r.0.len().saturating_sub(r.1);
    let mut by_fn = Vec::with_capacity(fn_n.min(rem / 8));
    for _ in 0..fn_n {
        let id = r.u32()?;
        let vn = r.u32()? as usize;
        let rem = r.0.len().saturating_sub(r.1);
        let mut vals = Vec::with_capacity(vn.min(rem));
        for _ in 0..vn {
            vals.push(read_value(r, 0)?);
        }
        by_fn.push((id, vals));
    }
    Some((global, by_fn))
}
