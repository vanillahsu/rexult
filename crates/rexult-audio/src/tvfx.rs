//! TVFX：AIL（Miles Sound System）的「隨時間變化」音效音色。一個音色是八組參數（頻率、兩個運算子的
//! 音量與倍頻、回授、波形、優先度）各配一串指令，以每秒 60 次推進，直接改 OPL 暫存器。
//!
//! 格式依 khedoros 從《Ultima Underworld》重建的 Origin `ALE.INC`
//! （<https://github.com/khedoros/uw-engine>）；Exult 沒有解這個格式。兩種排法：
//! - `XMIDI.AD`（蛇島的音效音色）：`長度, transpose, type, duration, 參數表…`，指令位移從第 2 位元組起算。
//! - 黑門 `ADLIBSFX.DAT` 的每一項：`長度, duration, 參數表…`，指令位移從開頭起算。

/// 參數在表裡的順序。
const F: usize = 0;
const V0: usize = 1;
const V1: usize = 2;
const P: usize = 3;
const FB: usize = 4;
const M0: usize = 5;
const M1: usize = 6;
const WS: usize = 7;

/// 每次取指令最多連做幾個（防止原地跳轉）。
const COMMAND_CAP: usize = 10;
/// 一次性音效最長撐幾個 tick 就放開。環境音（瀑布、火把）寫的是十幾分鐘，要等離開聲源才停；
/// 劇情裡直接播它們時沒有聲源可離開。
const MAX_HOLD: u32 = 60 * 5;
/// 放開後最多再響多久。
const MAX_TAIL: u32 = 60 * 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timbre {
    data: Vec<u8>,
    /// 參數表在 `data` 裡的起點。
    table: usize,
    /// 指令位移要加多少才是 `data` 裡的位置。
    base: usize,
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

impl Timbre {
    /// 黑門 `ADLIBSFX.DAT` 的一項。
    pub fn from_effect_file(entry: &[u8]) -> Option<Self> {
        Self::checked(entry.to_vec(), 4, 0)
    }

    /// `XMIDI.AD` 的一筆（含開頭長度）。只認「音效」型（type 2）；一般樂器只有 14 位元組。
    pub fn from_library(block: &[u8]) -> Option<Self> {
        if block.get(3) != Some(&2) {
            return None;
        }
        Self::checked(block.to_vec(), 6, 2)
    }

    fn checked(data: Vec<u8>, table: usize, base: usize) -> Option<Self> {
        (word(&data, 0).map(usize::from) <= Some(data.len()) && data.len() >= table + 48).then_some(Timbre { data, table, base })
    }

    fn duration(&self) -> u16 {
        word(&self.data, self.table - 2).unwrap_or(0)
    }

    /// 第 `p` 個參數的（初值, 按下時的指令, 放開後的指令）。
    fn entry(&self, p: usize) -> (u16, u16, u16) {
        let at = self.table + 6 * p;
        let get = |o| word(&self.data, at + o).unwrap_or(0);
        (get(0), get(2), get(4))
    }

    /// 參數表後面有沒有自帶的 ADSR（第一段指令緊接著參數表就是沒有）。
    fn adsr(&self, released: bool) -> [u8; 4] {
        const DEFAULT: [u8; 4] = [0x0f, 0xff, 0x0f, 0xff];
        let after = self.table + 48;
        if usize::from(self.entry(F).1) + self.base == after {
            return DEFAULT;
        }
        let at = after + if released { 4 } else { 0 };
        self.data.get(at..at + 4).and_then(|b| b.try_into().ok()).unwrap_or(DEFAULT)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Param {
    value: u16,
    offset: u16,
    counter: u16,
    increment: u16,
}

/// 一個正在響的 TVFX 聲部。
#[derive(Debug, Clone)]
pub struct Voice {
    timbre: std::sync::Arc<Timbre>,
    params: [Param; 8],
    fbc: u8,
    /// 兩個運算子的 KSL/TL、AM/VIB/EG/KSR/MULT 旗標（0 = 調變、1 = 載波）。
    ksltl: [u8; 2],
    avekm: [u8; 2],
    /// `0xB0` 暫存器的 KON 與八度。
    block: u8,
    duration: u32,
    released: bool,
    age: u32,
}

impl Voice {
    /// `hold`：照音色寫的長度撐著（有聲源的環境音，由呼叫端停掉）。
    pub fn new(timbre: std::sync::Arc<Timbre>, hold: bool) -> Self {
        let cap = if hold { u32::MAX } else { MAX_HOLD };
        let duration = (u32::from(timbre.duration()) + 1).min(cap);
        let mut v = Voice { timbre, params: Default::default(), fbc: 0, ksltl: [0; 2], avekm: [0x20; 2], block: 0x28, duration, released: false, age: 0 };
        for p in 0..8 {
            v.params[p].value = v.timbre.entry(p).0;
        }
        v.phase();
        v
    }

    /// 按下或放開：換到該階段的指令；目前的數值保留。
    fn phase(&mut self) {
        self.fbc = 0;
        self.ksltl = [0; 2];
        self.avekm = [0x20; 2];
        self.block = 0x28;
        let base = self.timbre.base as u16;
        for p in 0..8 {
            let (_, on, off) = self.timbre.entry(p);
            let param = &mut self.params[p];
            param.offset = if self.released { off } else { on }.wrapping_add(base);
            param.counter = 1;
            param.increment = 0;
        }
    }

    /// 音符結束：下一個 tick 放開。
    pub fn release_soon(&mut self) {
        if !self.released {
            self.duration = 1;
        }
    }

    fn commands(&mut self, p: usize) {
        for _ in 0..COMMAND_CAP {
            let at = usize::from(self.params[p].offset);
            let (Some(cmd), Some(data)) = (word(&self.timbre.data, at), word(&self.timbre.data, at + 2)) else { break };
            let param = &mut self.params[p];
            if cmd == 0 {
                param.offset = param.offset.wrapping_add(data);
                continue;
            }
            param.offset = param.offset.wrapping_add(4);
            match cmd {
                0xffff => param.value = data,
                0xfffe => {
                    let (high, low) = ((data >> 8) as u8, (data & 0xff) as u8);
                    match p {
                        F => self.block = high,
                        V0 => self.ksltl[0] = low,
                        V1 => self.ksltl[1] = low,
                        M0 => self.avekm[0] = low,
                        M1 => self.avekm[1] = low,
                        FB => self.fbc = high,
                        _ => {}
                    }
                }
                count => {
                    param.counter = count;
                    param.increment = data;
                    return;
                }
            }
        }
        self.params[p].increment = 0;
        self.params[p].counter = u16::MAX;
    }

    /// 推進 1/60 秒。回傳 `false` 表示播完了。
    pub fn tick(&mut self) -> bool {
        self.age += 1;
        for p in [F, FB, M0, M1, V0, V1, WS, P] {
            let param = &mut self.params[p];
            if param.increment != 0 {
                let old = param.value;
                param.value = old.wrapping_add(param.increment);
                // 放開後音量往下減到繞回去時夾在 0。
                let flipped = (param.value ^ old) & 0x8000 != 0;
                if self.released && matches!(p, V0 | V1) && flipped && (param.value ^ param.increment) & 0x8000 == 0 {
                    param.value = 0;
                }
            }
            param.counter = param.counter.wrapping_sub(1);
            if param.counter == 0 {
                self.commands(p);
            }
        }
        if self.released {
            let quiet = self.params[V0].value < 0x400 && self.params[V1].value < 0x400;
            return !quiet && self.age < MAX_TAIL;
        }
        self.duration = self.duration.saturating_sub(1);
        if self.duration == 0 {
            self.released = true;
            self.age = 0;
            self.phase();
        }
        true
    }

    /// 目前要寫進 OPL 第 `channel` 聲道的暫存器；`slot` 是它調變運算子的位移。最後一筆帶著 KON。
    pub fn registers(&self, channel: usize, slot: usize) -> [(usize, u8); 13] {
        let value = |p: usize| self.params[p].value;
        let mult = |op: usize, p: usize| (value(p) >> 12) as u8 | self.avekm[op];
        let level = |op: usize, p: usize| (!(value(p) >> 10) & 0x3f) as u8 | self.ksltl[op];
        let [sr0, ad0, sr1, ad1] = {
            let [a, b, c, d] = self.timbre.adsr(self.released);
            // 表裡的順序是載波 SR、載波 AD、調變 SR、調變 AD。
            [c, d, a, b]
        };
        let fnum = value(F) >> 6;
        let car = slot + 3;
        [
            (0x20 + slot, mult(0, M0)),
            (0x20 + car, mult(1, M1)),
            (0x40 + slot, level(0, V0)),
            (0x40 + car, level(1, V1)),
            (0x60 + slot, ad0),
            (0x60 + car, ad1),
            (0x80 + slot, sr0),
            (0x80 + car, sr1),
            (0xe0 + slot, (value(WS) >> 8) as u8),
            (0xe0 + car, (value(WS) & 0xff) as u8),
            (0xc0 + channel, ((value(FB) >> 12) as u8 & 0x0e) | (self.fbc & 1)),
            (0xa0 + channel, (fnum & 0xff) as u8),
            (0xb0 + channel, (fnum >> 8) as u8 | self.block),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// 黑門排法：響 `duration` 個 tick；放開後兩個音量各一步歸零。
    fn block(duration: u16) -> Vec<u8> {
        let mut table = Vec::new();
        let mut code: Vec<u16> = Vec::new();
        // 指令接在參數表（4 + 48）後面，沒有 ADSR。
        for p in 0..8 {
            let on = 52 + 2 * code.len() as u16;
            match p {
                // 頻率先加 0x40 兩次，之後停住。
                F => code.extend([2, 0x40, 0xffff, 0x1000, 0, (-4i16) as u16]),
                _ => code.extend([0xffff, 0x8000, 100, 0, 0, (-4i16) as u16]),
            }
            let off = 52 + 2 * code.len() as u16;
            code.extend([0xffff, 0, 100, 0, 0, (-4i16) as u16]);
            let init: u16 = if p == F { 0x4000 } else { 0x8000 };
            table.extend([init, on, off]);
        }
        let mut out = vec![0, 0];
        out.extend(duration.to_le_bytes());
        for w in table.into_iter().chain(code) {
            out.extend(w.to_le_bytes());
        }
        let len = out.len() as u16;
        out[..2].copy_from_slice(&len.to_le_bytes());
        out
    }

    #[test]
    fn steps_through_commands_and_releases() {
        let t = Timbre::from_effect_file(&block(3)).map(Arc::new);
        let Some(t) = t else { panic!("讀不出音色") };
        let mut v = Voice::new(t, false);
        let freq = |v: &Voice| v.params[F].value;
        assert_eq!(freq(&v), 0x4000);
        assert!(v.tick());
        assert!(v.tick());
        assert!(v.tick());
        // (2, 0x40) 恰好加兩次，再跳到「設定數值」。
        assert_eq!(freq(&v), 0x1000);
        assert!(v.tick() && v.released);
        // 放開後的指令把音量設成 0，聲部結束。
        assert!(!v.tick());
    }

    #[test]
    fn rejects_ordinary_instruments() {
        assert_eq!(Timbre::from_library(&[14, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]), None);
        assert_eq!(Timbre::from_effect_file(&[8, 0, 1, 0]), None);
    }
}
