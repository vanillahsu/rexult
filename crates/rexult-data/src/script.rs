//! usecode 的 `script` 序列（`execute_usecode_array`）：一步一步執行的小直譯器，語意照 Exult 的
//! `Usecode_script::exec`。實際怎麼改世界由呼叫端的 [`ScriptWorld`] 決定。

/// 指令陣列的一格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Int(i64),
    Str(String),
}

/// script 作用的那個物件（或 NPC）。
pub trait ScriptWorld {
    fn frame(&self) -> u8;
    fn num_frames(&self) -> u8;
    /// 換影格；沒有該影格就不換。
    fn set_frame(&mut self, frame: u8);
    /// 升降一層。
    fn lift(&mut self, delta: i32);
    /// NPC 走一步（`dir` 0~7、0 = 北；`None` = 原地）並升降 `dz`。
    fn walk(&mut self, dir: Option<u8>, dz: i64);
    fn face(&mut self, dir: u8);
    fn say(&mut self, text: &str);
    fn remove(&mut self);
    fn call(&mut self, function: u16, event: Option<i64>);
    /// 主角是否在 `dist` 格內。
    fn near(&self, dist: i64) -> bool;
    fn music(&mut self, track: i64, repeat: bool);
    fn weather(&mut self, kind: i64);
    fn sfx(&mut self, _num: i64) {}
    /// 念一段語音。
    fn speech(&mut self, _track: i64) {}
    /// `set_to_attack` 之後的出手。
    fn attack(&mut self) {}
    /// 對象受 `hps` 點傷害（`kind` 是傷害種類）。
    fn hit(&mut self, _hps: i64, _kind: i64) {}
    /// 對象是蛋：啟動它。
    fn egg(&mut self) {}
    /// 對象是蛋：改啟動條件與範圍。
    fn set_egg(&mut self, _criteria: i64, _distance: i64) {}
}

/// 指令後面跟著幾格參數（可有可無的那一格不算，它本身讀成指令也無害）。
fn operands(op: i64) -> usize {
    match op {
        0x0c => 3,
        0x0b | 0x49 | 0x53 | 0x78 | 0x80 => 2,
        0x24 | 0x27..=0x29 | 0x2b | 0x46 | 0x52 | 0x54..=0x56 | 0x58..=0x5a => 1,
        _ => 0,
    }
}

/// 一步最多連續執行的指令數（防止原地打轉的迴圈卡住遊戲）。
const STEP_CAP: usize = 500;

#[derive(Debug, Clone)]
pub struct Script {
    /// 迴圈計數器直接改在陣列裡（與 Exult 相同），所以每個 script 持有自己的一份。
    ops: Vec<Cell>,
    ip: usize,
    /// 不受 `halt_scheduled` 與後來的 script 打斷。
    pub no_halt: bool,
    /// 被丟棄前要先跑完。
    pub must_finish: bool,
}

impl Script {
    /// 剩下的內容是否只有說話（沒有動作、呼叫或等待）。
    pub fn speech_only(&self) -> bool {
        let mut rest = self.ops.get(self.ip..).unwrap_or_default();
        let mut said = false;
        loop {
            rest = match rest {
                [Cell::Int(0x23), tail @ ..] => tail,
                [Cell::Int(0x52), Cell::Str(_), tail @ ..] => {
                    said = true;
                    tail
                }
                [] => return said,
                _ => return false,
            };
        }
    }

    /// 剩下的只有「呼叫函式 `f`」一件事（前面可有 `dont_halt` 之類的前綴）：
    /// 角色用它隔一陣子重新呼叫自己的 usecode（蛇島騎士試煉的長矛兵閃爍），是背景動作，不是劇情。
    pub fn only_calls(&self, f: i64) -> bool {
        let mut rest = self.ops.get(self.ip..).unwrap_or_default();
        while let [Cell::Int(0x23 | 0x2c), tail @ ..] = rest {
            rest = tail;
        }
        matches!(rest, [Cell::Int(0x55), Cell::Int(g)] | [Cell::Int(0x55), Cell::Int(g), Cell::Int(0)] if *g == f)
    }

    pub fn new(ops: Vec<Cell>) -> Self {
        let mut s = Script { ops, ip: 0, no_halt: false, must_finish: false };
        for c in &s.ops {
            match c {
                Cell::Int(0x23) => s.no_halt = true,
                Cell::Int(0x2c) => s.must_finish = true,
                _ => break,
            }
        }
        s
    }

    /// 有永遠不會結束的迴圈（次數 255），不能拿去「一口氣跑完」。
    pub fn endless(&self) -> bool {
        let mut i = 0;
        while i < self.ops.len() {
            let op = self.int(i);
            if matches!(op, 0x0b | 0x0c) && self.int(i + 2) == 255 {
                return true;
            }
            i += 1 + operands(op);
        }
        false
    }

    /// 存檔用：指令（迴圈計數也在裡面）、目前位置、兩個旗標。
    pub fn save(&self) -> (&[Cell], usize, bool, bool) {
        (&self.ops, self.ip, self.no_halt, self.must_finish)
    }

    /// 從 [`Self::save`] 的內容接著跑。
    pub fn restore(ops: Vec<Cell>, ip: usize, no_halt: bool, must_finish: bool) -> Self {
        let ip = ip.min(ops.len());
        Script { ops, ip, no_halt, must_finish }
    }

    pub fn done(&self) -> bool {
        self.ip >= self.ops.len()
    }

    fn int(&self, i: usize) -> i64 {
        match self.ops.get(i) {
            Some(Cell::Int(v)) => *v,
            _ => 0,
        }
    }

    /// 執行一步。回傳到下一步要等幾個「影格時間」（Exult 的 std_delay，約 200ms）。
    /// `finish`：一口氣跑完用（不等待、忽略 `reset`）。
    pub fn step(&mut self, w: &mut dyn ScriptWorld, finish: bool) -> u64 {
        let mut delay = 1u64;
        let mut again = true;
        let mut i = self.ip as i64;
        let len = self.ops.len() as i64;
        for _ in 0..STEP_CAP {
            if i >= len {
                break;
            }
            let at = i as usize;
            let op = self.int(at);
            if op != 0x01 && !again {
                break;
            }
            again = finish;
            match op {
                0x01 => again = true,
                0x0a => {
                    if !finish {
                        i = -1;
                    }
                }
                0x0b | 0x0c => {
                    again = true;
                    let count = self.int(at + 2);
                    if count <= 0 {
                        if op == 0x0c {
                            let reset = self.ops.get(at + 3).cloned().unwrap_or(Cell::Int(0));
                            if let Some(c) = self.ops.get_mut(at + 2) {
                                *c = reset;
                            }
                            i += 3;
                        } else {
                            i += 2;
                        }
                    } else {
                        if count != 255 {
                            if let Some(c) = self.ops.get_mut(at + 2) {
                                *c = Cell::Int(count - 1);
                            }
                        }
                        i = i.saturating_add(self.int(at + 1)).saturating_sub(1).max(-1);
                    }
                }
                0x24 | 0x2b => {
                    i += 1;
                    let near = w.near(self.int(at + 1));
                    if !finish && near == (op == 0x24) {
                        i -= 2;
                    }
                }
                0x02 | 0x21 => {}
                0x2c => {
                    self.must_finish = true;
                    again = true;
                }
                0x23 => {
                    self.no_halt = true;
                    again = true;
                }
                0x27..=0x29 => {
                    i += 1;
                    let n = self.int(at + 1).max(0) as u64;
                    delay = n.saturating_mul(match op {
                        0x27 => 1,
                        0x28 => 25,
                        _ => 25 * 60,
                    });
                }
                0x2d => {
                    w.remove();
                    i = len;
                }
                0x39 => w.lift(1),
                0x38 => w.lift(-1),
                0x46 => {
                    i += 1;
                    w.set_frame(self.int(at + 1).clamp(0, 255) as u8);
                }
                0x48 => w.egg(),
                // 改蛋的條件：還沒做。
                0x49 => {
                    i += 2;
                    w.set_egg(self.int(at + 1), self.int(at + 2));
                }
                0x4d..=0x50 => {
                    let (f, n) = (w.frame(), w.num_frames());
                    if n > 0 {
                        let (base, flip) = (f % 32, f & 32);
                        match op {
                            0x4d if base < n - 1 => w.set_frame(flip | base.saturating_add(1)),
                            0x4e => w.set_frame(flip | ((base as u16 + 1) % n as u16) as u8),
                            0x4f if base > 0 => w.set_frame(flip | (base - 1)),
                            0x50 => w.set_frame(flip | ((base as u16 + n as u16 - 1) % n as u16) as u8),
                            _ => {}
                        }
                    }
                }
                0x52 => {
                    i += 1;
                    if let Some(Cell::Str(t)) = self.ops.get(at + 1) {
                        w.say(t);
                    }
                }
                0x53 => {
                    i += 2;
                    let dir = self.int(at + 1);
                    let dz = self.int(at + 2);
                    if (-15..=15).contains(&dz) {
                        w.walk((dir >= 0).then_some((dir & 7) as u8), dz);
                    } else {
                        again = true;
                    }
                }
                0x54 => {
                    i += 1;
                    let mut song = self.int(at + 1);
                    let mut repeat = false;
                    if song < 0 {
                        continue;
                    } else if !(0..=0xff).contains(&song) {
                        repeat = song >> 8 != 0;
                        song &= 0xff;
                    } else if matches!(self.ops.get(at + 2), Some(Cell::Int(0 | 1))) {
                        repeat = self.int(at + 2) != 0;
                        i += 1;
                    }
                    w.music(song, repeat);
                }
                0x55 => {
                    i += 1;
                    let f = self.int(at + 1);
                    // 0xff 以下的函式後面多帶一個 0。
                    if (0..0x100).contains(&f) && matches!(self.ops.get(at + 2), Some(Cell::Int(0))) {
                        i += 1;
                    }
                    w.call(f.clamp(0, 0xffff) as u16, None);
                }
                0x80 => {
                    i += 2;
                    w.call(self.int(at + 1).clamp(0, 0xffff) as u16, Some(self.int(at + 2)));
                }
                0x58 => {
                    i += 1;
                    w.sfx(self.int(at + 1));
                }
                // 語音交給 `speech`（遊戲端會播）；復活沒有參數，兩款遊戲的 usecode 都沒有哪個腳本用到它，所以空著。
                0x56 => {
                    i += 1;
                    let track = self.int(i as usize);
                    if track >= 0 {
                        w.speech(track);
                    }
                }
                0x81 => {}
                0x59 => {
                    i += 1;
                    w.face((self.int(at + 1) & 7) as u8);
                }
                0x5a => {
                    i += 1;
                    w.weather(self.int(at + 1) & 0xff);
                }
                0x78 => {
                    i += 2;
                    w.hit(self.int(at + 1), self.int(at + 2));
                }
                0x7a => w.attack(),
                0x61..=0x70 => {
                    let f = (w.frame() & 48) | (op - 0x61) as u8;
                    w.set_frame(f);
                }
                0x30..=0x37 => {
                    w.walk(Some((op - 0x30) as u8), 0);
                    again = true;
                }
                // 不認得的（包括陣列開頭的空字串）：Exult 只是略過。
                _ => {}
            }
            i += 1;
        }
        self.ip = i.clamp(0, len) as usize;
        delay.max(1)
    }

    /// 一口氣跑完（存檔前、或不需要看過程時）。無限迴圈到上限為止。
    pub fn finish(&mut self, w: &mut dyn ScriptWorld) {
        for _ in 0..20 {
            if self.done() {
                break;
            }
            self.step(w, true);
        }
        self.ip = self.ops.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        frame: u8,
        log: Vec<String>,
    }

    impl ScriptWorld for Fake {
        fn frame(&self) -> u8 {
            self.frame
        }
        fn num_frames(&self) -> u8 {
            4
        }
        fn set_frame(&mut self, frame: u8) {
            self.frame = frame;
            self.log.push(format!("f{frame}"));
        }
        fn lift(&mut self, delta: i32) {
            self.log.push(format!("lift{delta}"));
        }
        fn walk(&mut self, dir: Option<u8>, dz: i64) {
            self.log.push(format!("walk{dir:?}{dz}"));
        }
        fn face(&mut self, dir: u8) {
            self.log.push(format!("face{dir}"));
        }
        fn say(&mut self, text: &str) {
            self.log.push(text.to_string());
        }
        fn remove(&mut self) {
            self.log.push("remove".into());
        }
        fn call(&mut self, function: u16, event: Option<i64>) {
            self.log.push(format!("call{function}{event:?}"));
        }
        fn near(&self, dist: i64) -> bool {
            dist > 3
        }
        fn music(&mut self, track: i64, repeat: bool) {
            self.log.push(format!("music{track}{repeat}"));
        }
        fn weather(&mut self, kind: i64) {
            self.log.push(format!("weather{kind}"));
        }
        fn hit(&mut self, hps: i64, kind: i64) {
            self.log.push(format!("hit{hps},{kind}"));
        }
        fn egg(&mut self) {
            self.log.push("egg".into());
        }
    }

    fn ints(v: &[i64]) -> Script {
        Script::new(v.iter().map(|&i| Cell::Int(i)).collect())
    }

    fn run(mut s: Script) -> (Vec<String>, Vec<u64>) {
        let mut w = Fake::default();
        let mut delays = Vec::new();
        while !s.done() && delays.len() < 50 {
            delays.push(s.step(&mut w, false));
        }
        (w.log, delays)
    }

    #[test]
    fn hit_and_egg_reach_the_world() {
        assert_eq!(run(ints(&[0x23, 0x78, 50, 2])).0, ["hit50,2"]);
        // `egg` 沒有參數：後面的指令照常讀。
        assert_eq!(run(ints(&[0x48, 0x61])).0, ["egg", "f0"]);
    }

    #[test]
    fn one_op_per_step_and_delays() {
        let (log, delays) = run(ints(&[0x61, 0x27, 3, 0x62]));
        assert_eq!(log, ["f0", "f1"]);
        assert_eq!(delays, [1, 3, 1]);
        // `cont` 讓下一個指令同一步做完。
        assert_eq!(run(ints(&[0x46, 2, 0x01, 0x39])).1.len(), 1);
    }

    #[test]
    fn repeat_loops_and_repeat2_restores_its_counter() {
        // 兩次額外的迴圈：共做三次 rise。
        let (log, _) = run(ints(&[0x39, 0x0b, -1, 2]));
        assert_eq!(log, ["lift1", "lift1", "lift1"]);
        // 外層再繞一次，內層的計數要回到原值。
        let (log, _) = run(ints(&[0x39, 0x0c, -1, 1, 1, 0x38, 0x0b, -7, 1]));
        assert_eq!(log, ["lift1", "lift1", "lift-1", "lift1", "lift1", "lift-1"]);
    }

    #[test]
    fn reset_loops_until_finished() {
        let s = ints(&[0x39, 0x0a]);
        assert_eq!(run(s.clone()).1.len(), 50);
        let mut s = s;
        let mut w = Fake::default();
        s.finish(&mut w);
        assert!(s.done());
        assert_eq!(w.log, ["lift1"]);
    }

    #[test]
    fn a_script_that_only_calls_one_function_is_recognised() {
        assert!(ints(&[0x23, 0x55, 228, 0]).only_calls(228));
        assert!(ints(&[0x55, 228]).only_calls(228));
        assert!(!ints(&[0x23, 0x55, 228, 0]).only_calls(229));
        // 先做別的事再呼叫，就是劇情。
        assert!(!ints(&[0x39, 0x55, 228]).only_calls(228));
        assert!(!ints(&[0x55, 228, 0x39]).only_calls(228));
    }

    #[test]
    fn endless_means_a_255_loop() {
        assert!(ints(&[0x39, 0x0b, -1, 255]).endless());
        assert!(!ints(&[0x39, 0x0b, -1, 3]).endless());
        // 參數裡剛好出現的 11 不算迴圈指令。
        assert!(!ints(&[0x46, 0x0b, 0x46, 255]).endless());
        assert!(!ints(&[0x39, 0x0a]).endless());
    }

    #[test]
    fn remove_stops_and_unknown_ops_are_skipped() {
        let mut s = Script::new(vec![Cell::Str(String::new()), Cell::Int(0x52), Cell::Str("hi".into()), Cell::Int(0x2d), Cell::Int(0x39)]);
        let mut w = Fake::default();
        s.finish(&mut w);
        assert_eq!(w.log, ["hi", "remove"]);
    }

    #[test]
    fn operands_of_calls_steps_and_flags() {
        let (log, _) = run(ints(&[0x55, 0x10, 0, 0x55, 0x6f7, 0x53, 2, 1, 0x80, 5, 3]));
        assert_eq!(log, ["call16None", "call1783None", "walkSome(2)1", "call5Some(3)"]);
        let s = ints(&[0x23, 0x2c, 0x39]);
        assert!(s.no_halt && s.must_finish);
        assert!(!ints(&[0x39, 0x23]).no_halt);
    }

    #[test]
    fn recognises_speech_only_scripts() {
        let say = |ops: Vec<Cell>| Script::new(ops).speech_only();
        let line = || Cell::Str("@28 East@".into());
        assert!(say(vec![Cell::Int(0x23), Cell::Int(0x52), line()]));
        assert!(!say(vec![Cell::Int(0x23)]));
        assert!(!say(vec![Cell::Int(0x52), line(), Cell::Int(0x55), Cell::Int(0x60e)]));
    }

    #[test]
    fn waits_while_near_or_far() {
        // 假世界：距離 > 3 視為在範圍內。
        assert_eq!(run(ints(&[0x24, 5, 0x39])).0, Vec::<String>::new());
        assert_eq!(run(ints(&[0x2b, 5, 0x39])).0, ["lift1"]);
    }
}
