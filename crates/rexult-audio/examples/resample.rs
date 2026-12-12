// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{
    opl::RATE,
    synth,
    xmidi::{Event, Msg, Xmidi},
};
use std::collections::VecDeque;
fn goertzel(s: &[f32], f: f64, rate: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * f / rate;
    let (mut a, mut b) = (0.0, 0.0);
    for &x in s {
        let n = x as f64 + 2.0 * w.cos() * a - b;
        b = a;
        a = n;
    }
    (a * a + b * b - 2.0 * w.cos() * a * b).sqrt() / s.len() as f64
}
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let t = synth::parse_timbres(&std::fs::read(format!("{dir}/static/XMIDI.AD")).unwrap());
    let mut p = synth::Player::new(t);
    let ev = vec![Event { tick: 0, msg: Msg::Program { ch: 0, prog: 117 } }, Event { tick: 1, msg: Msg::On { ch: 0, note: 69, vel: 100 } }, Event { tick: 600, msg: Msg::Off { ch: 0, note: 69 } }];
    p.play(Xmidi { events: ev, timbres: vec![] }, false);
    let mut pp = p;
    for rate in [48000.0f64] {
        let step = RATE as f64 / rate;
        let (mut pos, mut last, mut cur) = (1.0f64, 0f32, 0f32);
        let mut pending: VecDeque<f32> = VecDeque::new();
        let mut chunk = vec![0i16; 512];
        let mut out = Vec::new();

        for _ in 0..(rate as usize) {
            while pos >= 1.0 {
                if pending.is_empty() {
                    pp.render(&mut chunk);
                    pending.extend(chunk.iter().map(|&s| s as f32 / 32768.0));
                }
                last = cur;
                cur = pending.pop_front().unwrap_or(0.0);
                pos -= 1.0;
            }
            out.push(last + (cur - last) * pos as f32);
            pos += step;
        }
        let seg = &out[3000..20000];
        let mut best = (0.0, 0.0);
        let mut f = 300.0;
        while f < 600.0 {
            let g = goertzel(seg, f, rate);
            if g > best.0 {
                best = (g, f);
            }
            f += 0.5;
        }
        println!("輸出取樣率 {rate}: 最強頻率 {} Hz（期望約 437.7）", best.1);
    }
}
