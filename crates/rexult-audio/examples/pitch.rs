// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{
    synth,
    xmidi::{Event, Msg, Xmidi},
};
fn goertzel(s: &[i16], f: f64, rate: f64) -> f64 {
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
    let ad = std::fs::read(format!("{dir}/static/XMIDI.AD")).unwrap();
    let t = synth::parse_timbres(&ad);
    for (prog, bank) in [(27u8, 0u8), (34, 0), (50, 0), (112, 0), (59, 1)] {
        for note in [57u8, 69, 81] {
            let mut p = synth::Player::new(t.clone());
            let ev = vec![
                Event { tick: 0, msg: Msg::Ctrl { ch: 0, ctrl: 114, val: bank } },
                Event { tick: 0, msg: Msg::Program { ch: 0, prog } },
                Event { tick: 1, msg: Msg::On { ch: 0, note, vel: 100 } },
                Event { tick: 100, msg: Msg::Off { ch: 0, note } },
            ];
            p.play(Xmidi { events: ev, timbres: vec![] }, false);
            let mut pcm = vec![0i16; 24000];
            p.render(&mut pcm);
            let seg = &pcm[2000..14000];
            let exp = 440.0 * 2f64.powf((note as f64 - 69.0) / 12.0);
            let mut best = (0.0, 0.0);
            let mut f = exp / 4.0;
            while f < exp * 5.0 {
                let g = goertzel(seg, f, 49716.0);
                if g > best.0 {
                    best = (g, f);
                }
                f *= 1.002;
            }
            println!("音色({bank},{prog}) 音{note}: 期望 {exp:.1} Hz，最強頻率 {:.1} Hz（{:.2} 倍）", best.1, best.1 / exp);
        }
    }
}
