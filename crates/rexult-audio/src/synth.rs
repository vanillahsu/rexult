//! MIDI → OPL 合成：九個聲道當九個複音聲部，依 `XMIDI.AD` 的音色設定運算子。
//! 作法與 Exult 的 FMOpl 驅動相同（音符到頻率、音量表、聲部分配）。

use crate::opl::{Opl, RATE};
use crate::tvfx;
use crate::xmidi::{Msg, Xmidi};
use std::collections::HashMap;
use std::sync::Arc;

const OPADD: [usize; 9] = [0x00, 0x01, 0x02, 0x08, 0x09, 0x0a, 0x10, 0x11, 0x12];
const FNUMS: [u32; 12] = [0x16b, 0x181, 0x198, 0x1b0, 0x1ca, 0x1e5, 0x202, 0x220, 0x241, 0x263, 0x287, 0x2ae];
const VOL: [u8; 128] = [
    0, 11, 16, 19, 22, 25, 27, 29, 32, 33, 35, 37, 39, 40, 42, 43, 45, 46, 48, 49, 50, 51, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 64, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 75, 76, 77, 78,
    79, 80, 80, 81, 82, 83, 83, 84, 85, 86, 86, 87, 88, 89, 89, 90, 91, 91, 92, 93, 93, 94, 95, 96, 96, 97, 97, 98, 99, 99, 100, 101, 101, 102, 103, 103, 104, 104, 105, 106, 106, 107, 107, 108, 109,
    109, 110, 110, 111, 112, 112, 113, 113, 114, 114, 115, 115, 116, 117, 117, 118, 118, 119, 119, 120, 120, 121, 121, 122, 122, 123, 123, 124, 124, 125, 125, 126, 126, 127,
];

/// 一個 OPL 音色（11 個暫存器值）。
#[derive(Debug, Clone, Copy)]
pub struct Inst {
    pub mod_avekm: u8,
    pub mod_ksl_tl: u8,
    pub mod_ad: u8,
    pub mod_sr: u8,
    pub mod_ws: u8,
    pub fb_c: u8,
    pub car_avekm: u8,
    pub car_ksl_tl: u8,
    pub car_ad: u8,
    pub car_sr: u8,
    pub car_ws: u8,
}

const DEFAULT_INST: Inst = Inst { mod_avekm: 0x21, mod_ksl_tl: 0x8f, mod_ad: 0xf2, mod_sr: 0x45, mod_ws: 0, fb_c: 0x08, car_avekm: 0x21, car_ksl_tl: 0x0c, car_ad: 0xf2, car_sr: 0x76, car_ws: 0 };

/// 解析 `XMIDI.AD`：每 6 bytes 一筆 `(patch, bank, offset:u32)`，`0xff` 結束；offset 處是 `len:u16, 1 byte, 11 bytes 音色`。
pub fn parse_timbres(data: &[u8]) -> HashMap<(u8, u8), Inst> {
    let mut out = HashMap::new();
    let mut i = 0;
    while let Some(e) = data.get(i * 6..i * 6 + 6) {
        i += 1;
        let (patch, bank) = (e[0], e[1]);
        if patch == 255 || bank == 255 {
            break;
        }
        let off = u32::from_le_bytes([e[2], e[3], e[4], e[5]]) as usize;
        // 長度不是 14 的是 TVFX，不能當樂器讀。
        if data.get(off..off + 2) != Some(&[14, 0]) {
            continue;
        }
        let Some(b) = data.get(off + 3..off + 14) else { continue };
        out.insert(
            (bank, patch),
            Inst { mod_avekm: b[0], mod_ksl_tl: b[1], mod_ad: b[2], mod_sr: b[3], mod_ws: b[4], fb_c: b[5], car_avekm: b[6], car_ksl_tl: b[7], car_ad: b[8], car_sr: b[9], car_ws: b[10] },
        );
    }
    out
}

/// `XMIDI.AD` 裡的 TVFX 音色，索引同 [`parse_timbres`]。
pub fn parse_effects(data: &[u8]) -> HashMap<(u8, u8), Arc<tvfx::Timbre>> {
    let mut out = HashMap::new();
    for e in data.as_chunks::<6>().0.iter().take_while(|e| e[0] != 255 && e[1] != 255) {
        let off = u32::from_le_bytes([e[2], e[3], e[4], e[5]]) as usize;
        let len = data.get(off..off + 2).map_or(0, |b| usize::from(u16::from_le_bytes([b[0], b[1]])));
        if let Some(t) = data.get(off..off + len).and_then(tvfx::Timbre::from_library) {
            out.insert((e[1], e[0]), Arc::new(t));
        }
    }
    out
}

/// 解析 `U7VOICE.FLX` 的第 1 項（黑門的 AdLib 音色庫）：首位元組是數量，之後每筆 48 位元組，
/// 前 11 位元組是 FM 暫存器，第 47 位元組是 program 編號；全部放在第 0 組。
pub fn parse_u7voice(entry: &[u8]) -> HashMap<(u8, u8), Inst> {
    let mut out = HashMap::new();
    let n = entry.first().copied().unwrap_or(0) as usize;
    for i in 0..n {
        let Some(r) = entry.get(1 + i * 48..1 + (i + 1) * 48) else { break };
        if r[47] > 127 {
            continue;
        }
        out.insert(
            (0, r[47]),
            Inst { mod_avekm: r[0], mod_ksl_tl: r[1], mod_ad: r[2], mod_sr: r[3], mod_ws: r[4], car_avekm: r[5], car_ksl_tl: r[6], car_ad: r[7], car_sr: r[8], car_ws: r[9], fb_c: r[10] },
        );
    }
    out
}

#[derive(Clone)]
struct MidiCh {
    inst: Inst,
    bank: u8,
    vol: u32,
    expr: u32,
    bend: i32,
    sustain: bool,
}

#[derive(Clone, Copy)]
struct Voice {
    ch: i8,
    note: u8,
    vel: u8,
    counter: u32,
    held: bool,
}

pub struct Player {
    opl: Opl,
    regs: [u8; 256],
    timbres: HashMap<(u8, u8), Inst>,
    ch: Vec<MidiCh>,
    voices: [Voice; 9],
    /// TVFX 音色（`XMIDI.AD` 裡長度不是一般樂器的那些）。
    library: HashMap<(u8, u8), Arc<tvfx::Timbre>>,
    /// 各 MIDI 聲道目前選到的 TVFX 音色。
    channel_fx: [Option<Arc<tvfx::Timbre>>; 16],
    /// 佔用同一編號 OPL 聲部的 TVFX。
    effects: [Option<tvfx::Voice>; 9],
    /// TVFX 照音色寫的長度撐著，不套一次性音效的上限。
    hold: bool,
    /// TVFX 的 60Hz 計時。
    effect_acc: f64,
    song: Option<Xmidi>,
    pos: usize,
    /// 目前時間（tick，含小數）。
    time: f64,
    acc: f64,
    loop_start: Option<usize>,
    repeat: bool,
    due_buf: Vec<Msg>,
    pub playing: bool,
    /// 0.0–1.0 的主音量。
    pub gain: f32,
    /// 除錯用：整體移調（半音）。
    pub transpose: i32,
}

impl Player {
    pub fn new(timbres: HashMap<(u8, u8), Inst>) -> Self {
        let mut p = Player {
            opl: Opl::new(),
            regs: [0; 256],
            timbres,
            ch: vec![MidiCh { inst: DEFAULT_INST, bank: 0, vol: 127, expr: 127, bend: 0x2000, sustain: false }; 16],
            voices: [Voice { ch: -1, note: 0, vel: 0, counter: 0, held: false }; 9],
            library: HashMap::new(),
            channel_fx: Default::default(),
            effects: Default::default(),
            effect_acc: 0.0,
            hold: false,
            song: None,
            pos: 0,
            time: 0.0,
            acc: 0.0,
            loop_start: None,
            repeat: false,
            due_buf: Vec::new(),
            playing: false,
            gain: 0.6,
            transpose: 0,
        };
        p.write(0x01, 0x20);
        p
    }

    fn write(&mut self, reg: usize, val: u8) {
        self.regs[reg] = val;
        self.opl.write(reg, val);
    }

    /// 裝上 TVFX 音色（跟著 [`Self::set_timbres`] 一起換）。
    pub fn set_effect_library(&mut self, library: HashMap<(u8, u8), Arc<tvfx::Timbre>>) {
        self.library = library;
    }

    /// 單獨播一個 TVFX 音色（黑門的音效）。
    pub fn play_effect(&mut self, timbre: Arc<tvfx::Timbre>) {
        self.stop();
        self.start_effect(0, -1, 0, timbre);
    }

    /// 之後起音的 TVFX 要不要一直撐著（環境音用）。
    pub fn set_hold(&mut self, hold: bool) {
        self.hold = hold;
    }

    /// 還有聲音要算（序列沒走完，或 TVFX 還沒放完）。
    pub fn busy(&self) -> bool {
        self.playing || self.effects.iter().any(Option::is_some)
    }

    fn start_effect(&mut self, v: usize, ch: i8, note: u8, timbre: Arc<tvfx::Timbre>) {
        let voice = tvfx::Voice::new(timbre, self.hold);
        // AIL 的驅動打開深度的震音與抖音。
        self.write(0xbd, 0xc0);
        for (reg, val) in voice.registers(v, OPADD[v]) {
            self.write(reg, val);
        }
        // 沒有 MIDI 聲道（黑門直接播）時佔著 `i8::MAX`，免得被當成空聲部。
        self.voices[v] = Voice { ch: if ch < 0 { i8::MAX } else { ch }, note, vel: 0, counter: 0, held: false };
        self.effects[v] = Some(voice);
    }

    fn tick_effects(&mut self) {
        for v in 0..9 {
            let Some(effect) = &mut self.effects[v] else { continue };
            let alive = effect.tick();
            let registers = effect.registers(v, OPADD[v]);
            for (reg, val) in registers {
                self.write(reg, val);
            }
            if !alive {
                self.end_voice(v);
            }
        }
    }

    /// 換音色庫（結局配樂用的和遊戲中不同），下一首起生效。
    pub fn set_timbres(&mut self, timbres: HashMap<(u8, u8), Inst>) {
        self.timbres = timbres;
    }

    pub fn play(&mut self, song: Xmidi, repeat: bool) {
        self.stop();
        self.song = Some(song);
        self.pos = 0;
        self.time = 0.0;
        self.loop_start = None;
        self.repeat = repeat;
        self.playing = true;
        self.channel_fx = Default::default();
        self.ch.fill(MidiCh { inst: DEFAULT_INST, bank: 0, vol: 127, expr: 127, bend: 0x2000, sustain: false });
    }

    pub fn stop(&mut self) {
        for v in 0..9 {
            self.end_voice(v);
        }
        self.playing = false;
        self.song = None;
    }

    fn end_voice(&mut self, v: usize) {
        self.effects[v] = None;
        self.voices[v] = Voice { ch: -1, note: 0, vel: 0, counter: self.voices[v].counter, held: false };
        let b = self.regs[0xb0 + v] & !0x20;
        self.write(0xb0 + v, b);
    }

    fn calc_vol(&self, ch: usize, vel: u8) -> usize {
        let vel = vel as u32 + 128;
        let nv = ((self.ch[ch].vol * self.ch[ch].expr * vel) / (16129 * 2)).min(127);
        VOL[nv as usize] as usize
    }

    fn set_volume(&mut self, v: usize, volume: usize) {
        let vol = (volume * 2) >> 2;
        let tl = (63 - vol.min(63)) as u8;
        if self.regs[0xc0 + v] & 1 == 1 {
            let r = 0x40 + OPADD[v];
            self.write(r, tl | (self.regs[r] & 0xc0));
        }
        let r = 0x43 + OPADD[v];
        self.write(r, tl | (self.regs[r] & 0xc0));
    }

    fn load_inst(&mut self, v: usize, i: &Inst) {
        let m = OPADD[v];
        let c = m + 3;
        self.write(0x20 + m, i.mod_avekm);
        self.write(0x40 + m, i.mod_ksl_tl);
        self.write(0x60 + m, i.mod_ad);
        self.write(0x80 + m, i.mod_sr);
        self.write(0xe0 + m, i.mod_ws);
        self.write(0x20 + c, i.car_avekm);
        self.write(0x40 + c, i.car_ksl_tl);
        self.write(0x60 + c, i.car_ad);
        self.write(0x80 + c, i.car_sr);
        self.write(0xe0 + c, i.car_ws);
        self.write(0xc0 + v, i.fb_c);
    }

    fn play_note(&mut self, v: usize, note: i32, volume: usize, bend: i32) {
        let note = note.max(0) as usize;
        let mut freq = FNUMS[note % 12] as f32;
        let mut oct = (note / 12) as i32;
        let b = bend - 0x2000;
        if b != 0 {
            freq *= (2f32).powf(b as f32 / 8192.0 * 2.0 / 12.0);
            while freq >= (FNUMS[0] * 2) as f32 {
                freq /= 2.0;
                oct += 1;
            }
            while freq < FNUMS[0] as f32 {
                freq *= 2.0;
                oct -= 1;
            }
        }
        let freq = freq as u32;
        self.set_volume(v, volume);
        self.write(0xa0 + v, (freq & 0xff) as u8);
        let c = ((freq & 0x300) >> 8) as u8 + ((oct.clamp(0, 7) as u8) << 2) + 0x20;
        self.write(0xb0 + v, c);
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::On { ch, note, vel } => {
                let ch = ch as usize;
                if vel == 0 {
                    for v in 0..9 {
                        if self.voices[v].ch == ch as i8 && self.voices[v].note == note {
                            self.end_voice(v);
                        }
                    }
                    return;
                }
                // 打擊樂（第 10 軌）：音色庫第 127 組以音高當索引；沒有該組或該音就不發聲（與 Exult 相同）。
                let drum = if ch == 9 { self.timbres.get(&(127, note)).copied() } else { None };
                if ch == 9 && drum.is_none() {
                    return;
                }
                for v in 0..9 {
                    if self.voices[v].ch == ch as i8 && self.voices[v].note == note {
                        self.end_voice(v);
                    }
                }
                for v in &mut self.voices {
                    v.counter = v.counter.saturating_add(1);
                }
                let free = (0..9).filter(|&i| self.voices[i].ch == -1).max_by_key(|&i| self.voices[i].counter);
                let v = free.unwrap_or_else(|| (0..9).max_by_key(|&i| self.voices[i].counter).unwrap_or(0));
                if free.is_none() {
                    self.end_voice(v);
                }
                if let Some(timbre) = self.channel_fx[ch].clone() {
                    self.start_effect(v, ch as i8, note, timbre);
                    return;
                }
                let inst = drum.unwrap_or(self.ch[ch].inst);
                self.load_inst(v, &inst);
                let vol = self.calc_vol(ch, vel);
                self.play_note(v, note as i32 - 13 + self.transpose, vol, self.ch[ch].bend);
                self.voices[v] = Voice { ch: ch as i8, note, vel, counter: 0, held: false };
            }
            Msg::Off { ch, note } => {
                for v in 0..9 {
                    if self.voices[v].ch == ch as i8 && self.voices[v].note == note {
                        if let Some(effect) = &mut self.effects[v] {
                            effect.release_soon();
                        } else if self.ch[ch as usize].sustain {
                            self.voices[v].held = true;
                        } else {
                            self.end_voice(v);
                        }
                    }
                }
            }
            Msg::Program { ch, prog } => {
                let bank = self.ch[ch as usize].bank;
                self.channel_fx[ch as usize] = self.library.get(&(bank, prog)).cloned();
                let mut found = None;
                for b in (0..=bank).rev() {
                    if let Some(i) = self.timbres.get(&(b, prog)) {
                        found = Some(*i);
                        break;
                    }
                }
                self.ch[ch as usize].inst = found.unwrap_or_else(|| {
                    // `XMIDI.AD` 沒有的音色：用 GM 的 FM 對應表（與 Exult 相同）。
                    let g = crate::gm::GM_FM[prog as usize & 127];
                    Inst { mod_avekm: g[0], car_avekm: g[1], mod_ksl_tl: g[2], car_ksl_tl: g[3], mod_ad: g[4], car_ad: g[5], mod_sr: g[6], car_sr: g[7], mod_ws: g[8], car_ws: g[9], fb_c: g[10] }
                });
            }
            Msg::Ctrl { ch, ctrl, val } => {
                let c = ch as usize;
                match ctrl {
                    7 => {
                        self.ch[c].vol = val as u32;
                        self.refresh_volume(c);
                    }
                    11 => {
                        self.ch[c].expr = val as u32;
                        self.refresh_volume(c);
                    }
                    64 => {
                        self.ch[c].sustain = val >= 64;
                        if val < 64 {
                            for v in 0..9 {
                                if self.voices[v].ch == ch as i8 && self.voices[v].held {
                                    self.end_voice(v);
                                }
                            }
                        }
                    }
                    114 => self.ch[c].bank = val,
                    120 | 123 => {
                        for v in 0..9 {
                            if self.voices[v].ch == ch as i8 {
                                self.end_voice(v);
                            }
                        }
                    }
                    121 => {
                        self.ch[c].vol = 127;
                        self.ch[c].expr = 127;
                        self.ch[c].bend = 0x2000;
                    }
                    _ => {}
                }
            }
            Msg::Bend { ch, value } => {
                self.ch[ch as usize].bend = value as i32;
                for v in 0..9 {
                    if self.voices[v].ch == ch as i8 && self.effects[v].is_none() {
                        let vol = self.calc_vol(ch as usize, self.voices[v].vel);
                        self.play_note(v, self.voices[v].note as i32 - 13 + self.transpose, vol, value as i32);
                    }
                }
            }
            Msg::LoopStart | Msg::LoopEnd => {}
        }
    }

    fn refresh_volume(&mut self, c: usize) {
        for v in 0..9 {
            if self.voices[v].ch == c as i8 && self.effects[v].is_none() {
                let vol = self.calc_vol(c, self.voices[v].vel);
                self.set_volume(v, vol);
            }
        }
    }

    fn advance(&mut self) {
        let Some(song) = &self.song else { return };
        let events = &song.events;
        let mut due = std::mem::take(&mut self.due_buf);
        due.clear();
        let mut jump = None;
        let mut i = self.pos;
        while i < events.len() && events[i].tick as f64 <= self.time {
            match events[i].msg {
                Msg::LoopStart => self.loop_start = Some(i),
                Msg::LoopEnd => {
                    if let Some(s) = self.loop_start {
                        jump = Some(s);
                        i += 1;
                        break;
                    }
                }
                m => due.push(m),
            }
            i += 1;
        }
        let end = i >= events.len();
        let len = song.length();
        self.pos = i;
        for m in due.drain(..) {
            self.handle(m);
        }
        self.due_buf = due;
        if let Some(s) = jump {
            let t = self.song.as_ref().map_or(0, |x| x.events[s].tick);
            self.pos = s + 1;
            self.time = t as f64;
            for v in 0..9 {
                self.end_voice(v);
            }
        } else if end && self.time > len as f64 + 30.0 {
            if self.repeat {
                self.pos = 0;
                self.time = 0.0;
                self.loop_start = None;
            } else {
                self.playing = false;
            }
        }
    }

    /// 產生 `out.len()` 個單聲道取樣。沒有在播放時填 0。
    pub fn render(&mut self, out: &mut [i16]) {
        let per_tick = RATE as f64 / 120.0;
        for s in out.iter_mut() {
            if self.playing {
                self.acc += 1.0;
                if self.acc >= per_tick {
                    self.acc -= per_tick;
                    self.time += 1.0;
                    self.advance();
                }
            }
            self.effect_acc += 1.0;
            if self.effect_acc >= RATE as f64 / 60.0 {
                self.effect_acc -= RATE as f64 / 60.0;
                self.tick_effects();
            }
            let gain = if self.gain.is_finite() { self.gain.clamp(0.0, 1.0) } else { 0.0 };
            *s = (self.opl.sample() as f32 * gain).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        }
    }
}
