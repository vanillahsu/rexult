//! OPL2（YM3812）模擬：9 聲道 × 2 運算子（FM 或加成）、四種波形、ADSR 包絡、顫音／震音、回授。
//! 不含節奏模式。取樣率為晶片原生的 49716 Hz。

pub const RATE: u32 = 49716;

const MULT_X2: [u32; 16] = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 20, 24, 24, 30, 30];
/// 鍵盤音階衰減表（單位 0.1875 dB；[八度][fnum 高 4 位]），取自 Exult 的 fmopl（該表在 Exult 內實際被加倍，這裡一併加倍以得到相同音量）。
const KSL_TAB: [[i32; 16]; 8] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 12, 16, 20, 24, 28, 32],
    [0, 0, 0, 0, 0, 12, 20, 28, 32, 40, 44, 48, 52, 56, 60, 64],
    [0, 0, 0, 20, 32, 44, 52, 60, 64, 72, 76, 80, 84, 88, 92, 96],
    [0, 0, 32, 52, 64, 76, 84, 92, 96, 104, 108, 112, 116, 120, 124, 128],
    [0, 32, 64, 84, 96, 108, 116, 124, 128, 136, 140, 144, 148, 152, 156, 160],
    [0, 64, 96, 116, 128, 140, 148, 156, 160, 168, 172, 176, 180, 184, 188, 192],
    [0, 96, 128, 148, 160, 172, 180, 188, 192, 200, 204, 208, 212, 216, 220, 224],
];
/// 運算子位移 → (聲道, 0 = 調變器 / 1 = 載波)；`None` = 該位移沒有運算子。
fn op_slot(off: usize) -> Option<(usize, usize)> {
    if off & 7 > 5 || off > 0x15 {
        return None;
    }
    let n = (off / 8) * 6 + off % 8; // 0..17
    Some(((n / 6) * 3 + n % 3, (n % 6) / 3))
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Off,
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Clone)]
struct Op {
    am: bool,
    vib: bool,
    egt: bool,
    ksr: bool,
    mult: u32,
    ksl: u8,
    tl: u32,
    ar: u32,
    dr: u32,
    sl: u32,
    rr: u32,
    wf: u8,
    phase: u32,
    att: f32,
    stage: Stage,
    out: i32,
    prev: i32,
}

impl Op {
    fn new() -> Self {
        Op { am: false, vib: false, egt: false, ksr: false, mult: 1, ksl: 0, tl: 0, ar: 0, dr: 0, sl: 0, rr: 0, wf: 0, phase: 0, att: 511.0, stage: Stage::Off, out: 0, prev: 0 }
    }
}

#[derive(Clone, Default)]
struct Chan {
    fnum: u32,
    block: u32,
    key: bool,
    fb: u32,
    additive: bool,
}

pub struct Opl {
    logsin: [u16; 256],
    exp: [u16; 256],
    ops: [[Op; 2]; 9],
    ch: Vec<Chan>,
    wave_select: bool,
    nts: bool,
    deep_am: bool,
    deep_vib: bool,
    counter: u32,
}

impl Default for Opl {
    fn default() -> Self {
        Self::new()
    }
}

impl Opl {
    pub fn new() -> Self {
        let mut logsin = [0u16; 256];
        let mut exp = [0u16; 256];
        for i in 0..256 {
            let s = (((i as f64) + 0.5) * std::f64::consts::PI / 2.0 / 256.0).sin();
            logsin[i] = (-s.log2() * 256.0).round() as u16;
            exp[i] = (((2f64).powf((255 - i) as f64 / 256.0) - 1.0) * 1024.0).round() as u16;
        }
        let o = || [Op::new(), Op::new()];
        Opl { logsin, exp, ops: [o(), o(), o(), o(), o(), o(), o(), o(), o()], ch: vec![Chan::default(); 9], wave_select: false, nts: false, deep_am: false, deep_vib: false, counter: 0 }
    }

    pub fn write(&mut self, reg: usize, val: u8) {
        let v = val as u32;
        match reg {
            0x01 => self.wave_select = v & 0x20 != 0,
            0x08 => self.nts = v & 0x40 != 0,
            0xbd => {
                self.deep_am = v & 0x80 != 0;
                self.deep_vib = v & 0x40 != 0;
            }
            0x20..=0x35 | 0x40..=0x55 | 0x60..=0x75 | 0x80..=0x95 | 0xe0..=0xf5 => {
                let Some((c, s)) = op_slot(reg & 0x1f) else { return };
                let o = &mut self.ops[c][s];
                match reg & 0xe0 {
                    0x20 => {
                        o.am = v & 0x80 != 0;
                        o.vib = v & 0x40 != 0;
                        o.egt = v & 0x20 != 0;
                        o.ksr = v & 0x10 != 0;
                        o.mult = v & 15;
                    }
                    0x40 => {
                        o.ksl = (v >> 6) as u8;
                        o.tl = v & 63;
                    }
                    0x60 => {
                        o.ar = v >> 4;
                        o.dr = v & 15;
                    }
                    0x80 => {
                        o.sl = v >> 4;
                        o.rr = v & 15;
                    }
                    _ => o.wf = (v & 3) as u8,
                }
            }
            0xa0..=0xa8 => {
                let c = &mut self.ch[reg - 0xa0];
                c.fnum = (c.fnum & 0x300) | v;
            }
            0xb0..=0xb8 => {
                let n = reg - 0xb0;
                let key = v & 0x20 != 0;
                let was = self.ch[n].key;
                {
                    let c = &mut self.ch[n];
                    c.fnum = (c.fnum & 0xff) | ((v & 3) << 8);
                    c.block = (v >> 2) & 7;
                    c.key = key;
                }
                if key && !was {
                    for o in &mut self.ops[n] {
                        o.stage = Stage::Attack;
                        o.phase = 0;
                    }
                } else if !key && was {
                    for o in &mut self.ops[n] {
                        if o.stage != Stage::Off {
                            o.stage = Stage::Release;
                        }
                    }
                }
            }
            0xc0..=0xc8 => {
                let c = &mut self.ch[reg - 0xc0];
                c.fb = (v >> 1) & 7;
                c.additive = v & 1 != 0;
            }
            _ => {}
        }
    }

    fn exp_out(&self, x: u32) -> i32 {
        let v = ((self.exp[(x & 0xff) as usize] as i32) | 0x400) << 1;
        let sh = x >> 8;
        if sh >= 14 {
            0
        } else {
            v >> sh
        }
    }

    /// 一個運算子的輸出（約 ±4095）。
    fn calc(&self, c: usize, s: usize, phase_mod: i32, trem: i32, vib: i32) -> (i32, u32) {
        let o = &self.ops[c][s];
        let ch = &self.ch[c];
        let mut fnum = ch.fnum as i32;
        if o.vib {
            fnum += (fnum >> 7) * vib;
        }
        let inc = ((((fnum.max(0) as u32) << ch.block) * MULT_X2[o.mult as usize]) >> 1) & 0xfffff;
        let ph = (((o.phase >> 10) as i32 + phase_mod) & 0x3ff) as u32;
        let att = (o.att as i32 + (o.tl as i32) * 4 + self.ksl_att(o.ksl, ch) + if o.am { trem } else { 0 }).clamp(0, 511);
        let (log, neg) = self.wave(o.wf, ph);
        let x = log + ((att as u32) << 3);
        let v = if log >= 0x1000 { 0 } else { self.exp_out(x) };
        (if neg { -v } else { v }, inc)
    }

    /// 鍵盤音階衰減（高音變小聲）：以每八度 6 dB 為基準，欄位值 1/2/3 分別取 1/4、1/2、全部。
    fn ksl_att(&self, ksl: u8, ch: &Chan) -> i32 {
        if ksl == 0 {
            return 0;
        }
        let base = KSL_TAB[ch.block as usize & 7][(ch.fnum >> 6) as usize & 15];
        base >> match ksl {
            1 => 2,
            2 => 1,
            _ => 0,
        }
    }

    fn wave(&self, wf: u8, ph: u32) -> (u32, bool) {
        let wf = if self.wave_select { wf } else { 0 };
        let idx = if ph & 0x100 != 0 { 255 - (ph & 0xff) } else { ph & 0xff } as usize;
        let l = self.logsin[idx] as u32;
        match wf {
            0 => (l, ph & 0x200 != 0),
            1 => {
                if ph & 0x200 != 0 {
                    (0x1000, false)
                } else {
                    (l, false)
                }
            }
            2 => (l, false),
            _ => {
                if ph & 0x100 != 0 {
                    (0x1000, false)
                } else {
                    (self.logsin[(ph & 0xff) as usize] as u32, false)
                }
            }
        }
    }

    fn rate_speed(rate: u32, ofs: u32) -> f32 {
        if rate == 0 {
            return 0.0;
        }
        let ri = (rate * 4 + ofs).min(63);
        let (hi, lo) = (ri >> 2, ri & 3);
        if hi == 0 {
            return 0.0;
        }
        (1.0 + lo as f32 / 4.0) * (2f32).powi(hi as i32 - 13)
    }

    fn step_env(o: &mut Op, key_ofs: u32) {
        let ofs = if o.ksr { key_ofs } else { key_ofs >> 2 };
        match o.stage {
            Stage::Off => {}
            Stage::Attack => {
                if o.ar >= 15 {
                    o.att = 0.0;
                } else {
                    let sp = Self::rate_speed(o.ar, ofs);
                    o.att -= o.att * sp * 0.19;
                    if o.att < 0.5 && sp > 0.0 {
                        o.att = 0.0;
                    }
                }
                if o.att <= 0.0 {
                    o.att = 0.0;
                    o.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                o.att += Self::rate_speed(o.dr, ofs);
                let sl = if o.sl == 15 { 496.0 } else { (o.sl << 4) as f32 };
                if o.att >= sl {
                    o.att = sl;
                    o.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => {
                if !o.egt {
                    o.att += Self::rate_speed(o.rr, ofs);
                }
            }
            Stage::Release => o.att += Self::rate_speed(o.rr, ofs),
        }
        if o.att >= 511.0 {
            o.att = 511.0;
            if matches!(o.stage, Stage::Release | Stage::Sustain | Stage::Decay) {
                o.stage = Stage::Off;
            }
        }
    }

    /// 產生一個單聲道取樣（已縮放到 i16 範圍）。
    pub fn sample(&mut self) -> i16 {
        self.counter = self.counter.wrapping_add(1);
        // 震音：三角波 3.7 Hz（13432 個取樣一週期），深度 1 或 4.8 dB；顫音：6.1 Hz 八步。
        let t = (self.counter / 64) % 210; // 0..209
        let tri = if t < 105 { t } else { 209 - t } as i32; // 0..105
        let trem = (tri >> if self.deep_am { 2 } else { 4 }).min(26);
        let vstep = ((self.counter >> 10) & 7) as usize;
        let vib0 = [0, 1, 2, 1, 0, -1, -2, -1][vstep];
        let vib = if self.deep_vib { vib0 } else { vib0 / 2 };
        let mut sum = 0i32;
        for c in 0..9 {
            let (key_ofs, fb, additive) = {
                let ch = &self.ch[c];
                ((ch.block << 1) | ((ch.fnum >> if self.nts { 8 } else { 9 }) & 1), ch.fb, ch.additive)
            };
            let fbmod = if fb == 0 { 0 } else { (self.ops[c][0].out + self.ops[c][0].prev) >> (10 - fb) };
            let (o1, inc1) = self.calc(c, 0, fbmod, trem, vib);
            let (o2, inc2) = self.calc(c, 1, if additive { 0 } else { o1 }, trem, vib);
            {
                let m = &mut self.ops[c][0];
                m.prev = m.out;
                m.out = o1;
                m.phase = (m.phase + inc1) & 0xfffff;
                Self::step_env(m, key_ofs);
                let k = &mut self.ops[c][1];
                k.out = o2;
                k.phase = (k.phase + inc2) & 0xfffff;
                Self::step_env(k, key_ofs);
            }
            sum += if additive { o1 + o2 } else { o2 };
        }
        (sum * 2).clamp(-32768, 32767) as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 設定聲道 0：載波單獨發聲（加成、調變器 TL 最大），回傳前 `n` 個取樣。
    fn tone(fnum: u32, block: u32, tl: u8, n: usize) -> Vec<i16> {
        let mut o = Opl::new();
        o.write(0x01, 0x20);
        o.write(0xc0, 0x01); // 加成、無回授
        o.write(0x20, 0x21);
        o.write(0x40, 0x3f); // 調變器靜音
        o.write(0x60, 0xf0);
        o.write(0x80, 0x0f);
        o.write(0x23, 0x21);
        o.write(0x43, tl);
        o.write(0x63, 0xf0);
        o.write(0x83, 0x0f);
        o.write(0xa0, (fnum & 0xff) as u8);
        o.write(0xb0, 0x20 | ((block as u8) << 2) | ((fnum >> 8) as u8));
        (0..n).map(|_| o.sample()).collect()
    }

    #[test]
    fn frequency_and_amplitude() {
        // fnum 0x241、block 4：f = 577 * 49716 / 2^(20-4) ≈ 437.7 Hz
        let s = tone(0x241, 4, 0, RATE as usize);
        let crossings = s.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((crossings as i32 - 438).abs() <= 3, "頻率不對：{crossings} Hz");
        let peak = s.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!(peak > 8000 && peak <= 32767, "振幅不合理：{peak}");
    }

    #[test]
    fn total_level_attenuates() {
        let loud = tone(0x241, 4, 0, 5000).iter().map(|v| v.unsigned_abs() as u32).max().unwrap();
        let quiet = tone(0x241, 4, 32, 5000).iter().map(|v| v.unsigned_abs() as u32).max().unwrap();
        // TL 每 +1 = 0.75 dB；+32 = 24 dB ≈ 1/16
        let ratio = loud as f32 / quiet as f32;
        assert!(ratio > 10.0 && ratio < 24.0, "衰減比 {ratio}");
    }

    #[test]
    fn key_off_releases_to_silence() {
        let mut o = Opl::new();
        o.write(0xc0, 1);
        o.write(0x40, 0x3f);
        o.write(0x23, 0x01);
        o.write(0x43, 0);
        o.write(0x63, 0xf0);
        o.write(0x83, 0x08);
        o.write(0xa0, 0x41);
        o.write(0xb0, 0x32);
        for _ in 0..1000 {
            o.sample();
        }
        o.write(0xb0, 0x12); // key off
        for _ in 0..(RATE as usize * 3) {
            o.sample();
        }
        let tail = (0..500).map(|_| o.sample().unsigned_abs()).max().unwrap();
        assert!(tail < 50, "放開後沒靜下來：{tail}");
    }
}
