//! XMIDI（Miles Sound System 的 MIDI 變體）解析。
//!
//! 檔案是 IFF：`FORM XDIR` + `CAT XMID` → `FORM XMID` → `TIMB`（用到的音色）與 `EVNT`（事件）。
//! 事件流：小於 0x80 的位元組是「等待幾個 tick」（相加）；`9n` 音符後面接一個變長的音長，
//! 所以不需要 note-off。tick 固定為 1/120 秒。

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Msg {
    On { ch: u8, note: u8, vel: u8 },
    Off { ch: u8, note: u8 },
    Ctrl { ch: u8, ctrl: u8, val: u8 },
    Program { ch: u8, prog: u8 },
    Bend { ch: u8, value: u16 },
    LoopStart,
    LoopEnd,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    pub tick: u32,
    pub msg: Msg,
}

#[derive(Debug, Clone, Default)]
pub struct Xmidi {
    pub events: Vec<Event>,
    /// `TIMB` 列出的 `(patch, bank)`。
    pub timbres: Vec<(u8, u8)>,
}

fn be32(b: &[u8]) -> usize {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize
}

fn find(data: &[u8], tag: &[u8; 4], from: usize) -> Option<usize> {
    (from..data.len().saturating_sub(7)).find(|&i| &data[i..i + 4] == tag)
}

impl Xmidi {
    /// 多曲的 XMIDI 檔（`ENDSCORE.XMI`）裡的第 `n` 首。單一首的標準 MIDI 檔（`INTRORDM.DAT`
    /// 的項目）只有第 0 首。
    pub fn parse_nth(data: &[u8], n: usize) -> Option<Xmidi> {
        if data.starts_with(b"MThd") {
            return if n == 0 { Self::parse(data) } else { None };
        }
        let song = (0..data.len().saturating_sub(12)).filter(|&i| &data[i..i + 4] == b"FORM" && &data[i + 8..i + 12] == b"XMID").nth(n)?;
        Self::parse(&data[song..])
    }

    /// 解析曲目：標準 MIDI 檔（`MThd`，`ADLIBMUS.DAT` 的格式）或 XMIDI（IFF）。
    pub fn parse(data: &[u8]) -> Option<Xmidi> {
        if data.starts_with(b"MThd") {
            return Self::parse_smf(data);
        }
        let mut out = Xmidi::default();
        let first = find(data, b"XMID", 0)?;
        if let Some(t) = find(data, b"TIMB", first) {
            let len = be32(&data[t + 4..]);
            let body = data.get(t + 8..t + 8 + len)?;
            if body.len() >= 2 {
                let n = u16::from_le_bytes([body[0], body[1]]) as usize;
                for i in 0..n {
                    if let Some(p) = body.get(2 + i * 2..4 + i * 2) {
                        out.timbres.push((p[0], p[1]));
                    }
                }
            }
        }
        let e = find(data, b"EVNT", first)?;
        let len = be32(&data[e + 4..]);
        let body = data.get(e + 8..(e + 8 + len).min(data.len()))?;
        let mut p = 0;
        let mut time = 0u32;
        let mut evs: Vec<(u32, u8, Msg)> = Vec::new(); // (tick, 順序鍵：0 = 先處理, 1 = 後)
        while p < body.len() {
            let b = body[p];
            p += 1;
            if b < 0x80 {
                time += b as u32;
                continue;
            }
            let ch = b & 15;
            match b & 0xf0 {
                0x90 => {
                    let (Some(&note), Some(&vel)) = (body.get(p), body.get(p + 1)) else { break };
                    p += 2;
                    let Some(dur) = vlq(body, &mut p) else { break };
                    evs.push((time, 1, Msg::On { ch, note, vel }));
                    evs.push((time.saturating_add(dur.max(1)), 0, Msg::Off { ch, note }));
                }
                0x80 | 0xa0 => p += 2,
                0xb0 => {
                    let (Some(&ctrl), Some(&val)) = (body.get(p), body.get(p + 1)) else { break };
                    p += 2;
                    match ctrl {
                        116 => evs.push((time, 1, Msg::LoopStart)),
                        117 => evs.push((time, 1, Msg::LoopEnd)),
                        _ => evs.push((time, 1, Msg::Ctrl { ch, ctrl, val })),
                    }
                }
                0xc0 => {
                    let Some(&prog) = body.get(p) else { break };
                    p += 1;
                    evs.push((time, 1, Msg::Program { ch, prog }));
                }
                0xd0 => p += 1,
                0xe0 => {
                    let (Some(&lo), Some(&hi)) = (body.get(p), body.get(p + 1)) else { break };
                    p += 2;
                    evs.push((time, 1, Msg::Bend { ch, value: (lo as u16 & 0x7f) | ((hi as u16 & 0x7f) << 7) }));
                }
                0xf0 => {
                    if b == 0xff {
                        let Some(&ty) = body.get(p) else { break };
                        p += 1;
                        let Some(l) = vlq(body, &mut p) else { break };
                        p = p.saturating_add(l as usize);
                        if ty == 0x2f {
                            break;
                        }
                    } else {
                        let Some(l) = vlq(body, &mut p) else { break };
                        p = p.saturating_add(l as usize);
                    }
                }
                _ => {}
            }
        }
        evs.sort_by_key(|e| (e.0, e.1));
        out.events = evs.into_iter().map(|(tick, _, msg)| Event { tick, msg }).collect();
        Some(out)
    }

    /// 曲長（tick）。
    pub fn length(&self) -> u32 {
        self.events.last().map_or(0, |e| e.tick)
    }
}

fn vlq(b: &[u8], p: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for _ in 0..4 {
        let d = *b.get(*p)?;
        *p += 1;
        v = (v << 7) | (d & 0x7f) as u32;
        if d & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

impl Xmidi {
    /// 標準 MIDI 檔（格式 0/1）：合併所有音軌，依速度表轉成 1/120 秒的 tick。
    pub fn parse_smf(data: &[u8]) -> Option<Xmidi> {
        if data.len() < 14 || &data[0..4] != b"MThd" {
            return None;
        }
        let hlen = be32(&data[4..]);
        let ntracks = u16::from_be_bytes([data[10], data[11]]) as usize;
        let division = u16::from_be_bytes([data[12], data[13]]) as f64;
        if division == 0.0 || division >= 32768.0 {
            return None;
        }
        let mut p = 8 + hlen;
        let mut evs: Vec<(u64, u8, Msg)> = Vec::new();
        let mut tempos: Vec<(u64, u32)> = vec![(0, 500_000)];
        for _ in 0..ntracks {
            if data.get(p..p.checked_add(8)?)?.get(..4)? != b"MTrk" {
                break;
            }
            let len = be32(&data[p + 4..]);
            let start = p.checked_add(8)?;
            let end = start.saturating_add(len).min(data.len());
            let body = data.get(start..end)?;
            p = start.saturating_add(len);
            let (mut q, mut t, mut running) = (0usize, 0u64, 0u8);
            while q < body.len() {
                t += vlq(body, &mut q)? as u64;
                let mut st = *body.get(q)?;
                if st < 0x80 {
                    st = running;
                } else {
                    q += 1;
                    if st < 0xf0 {
                        running = st;
                    }
                }
                let ch = st & 15;
                match st & 0xf0 {
                    0x80 => {
                        let (n, _) = (*body.get(q)?, *body.get(q + 1)?);
                        q += 2;
                        evs.push((t, 0, Msg::Off { ch, note: n }));
                    }
                    0x90 => {
                        let (n, v) = (*body.get(q)?, *body.get(q + 1)?);
                        q += 2;
                        if v == 0 {
                            evs.push((t, 0, Msg::Off { ch, note: n }));
                        } else {
                            evs.push((t, 1, Msg::On { ch, note: n, vel: v }));
                        }
                    }
                    0xa0 => q += 2,
                    0xb0 => {
                        let (c, v) = (*body.get(q)?, *body.get(q + 1)?);
                        q += 2;
                        evs.push((
                            t,
                            1,
                            match c {
                                116 => Msg::LoopStart,
                                117 => Msg::LoopEnd,
                                _ => Msg::Ctrl { ch, ctrl: c, val: v },
                            },
                        ));
                    }
                    0xc0 => {
                        evs.push((t, 1, Msg::Program { ch, prog: *body.get(q)? }));
                        q += 1;
                    }
                    0xd0 => q += 1,
                    0xe0 => {
                        let (lo, hi) = (*body.get(q)?, *body.get(q + 1)?);
                        q += 2;
                        evs.push((t, 1, Msg::Bend { ch, value: (lo as u16 & 0x7f) | ((hi as u16 & 0x7f) << 7) }));
                    }
                    _ => {
                        if st == 0xff {
                            let ty = *body.get(q)?;
                            q += 1;
                            let l = vlq(body, &mut q)? as usize;
                            if ty == 0x51 && l == 3 {
                                let us = ((*body.get(q)? as u32) << 16) | ((*body.get(q + 1)? as u32) << 8) | *body.get(q + 2)? as u32;
                                tempos.push((t, us));
                            }
                            q += l;
                            if ty == 0x2f {
                                break;
                            }
                        } else {
                            let l = vlq(body, &mut q)? as usize;
                            q += l;
                        }
                    }
                }
            }
        }
        tempos.sort_by_key(|t| t.0);
        // 絕對 tick → 秒 → 1/120 秒
        let to_tick = |t: u64| -> u32 {
            let (mut secs, mut last_t, mut us) = (0f64, 0u64, 500_000u32);
            for &(tt, tempo) in &tempos {
                if tt >= t {
                    break;
                }
                secs += (tt - last_t) as f64 * us as f64 / division / 1e6;
                last_t = tt;
                us = tempo;
            }
            secs += (t - last_t) as f64 * us as f64 / division / 1e6;
            (secs * 120.0).round() as u32
        };
        evs.sort_by_key(|e| (e.0, e.1));
        Some(Xmidi { events: evs.into_iter().map(|(t, _, msg)| Event { tick: to_tick(t), msg }).collect(), timbres: Vec::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_duration_note_orders_off_after_on() {
        // Minimal XMIDI FORM/EVNT containing a single note-on (ch=0, note=60, vel=100, dur=0) + end-of-track.
        let evnt_body: [u8; 7] = [0x90, 60, 100, 0, 0xff, 0x2f, 0];
        let mut raw = Vec::new();
        raw.extend_from_slice(b"FORM");
        raw.extend_from_slice(&(12u32 + evnt_body.len() as u32).to_be_bytes());
        raw.extend_from_slice(b"XMID");
        raw.extend_from_slice(b"EVNT");
        raw.extend_from_slice(&(evnt_body.len() as u32).to_be_bytes());
        raw.extend_from_slice(&evnt_body);
        let xm = Xmidi::parse(&raw).unwrap();
        assert_eq!(xm.events.len(), 2);
        assert!(matches!(xm.events[0].msg, Msg::On { ch: 0, note: 60, vel: 100 }));
        assert!(matches!(xm.events[1].msg, Msg::Off { ch: 0, note: 60 }));
        assert!(xm.events[1].tick > xm.events[0].tick);
    }
}
