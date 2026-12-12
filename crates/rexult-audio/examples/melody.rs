// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{
    synth,
    xmidi::{Msg, Xmidi},
};
use rexult_data::flex::Flex;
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
    let a: Vec<String> = std::env::args().collect();
    let dir = &a[1];
    let (track, chan): (usize, u8) = (a[2].parse().unwrap(), a[3].parse().unwrap());
    let mus = Flex::open(format!("{dir}/static/ADLIBMUS.DAT")).unwrap();
    let t = synth::parse_timbres(&std::fs::read(format!("{dir}/static/XMIDI.AD")).unwrap());
    let mut x = Xmidi::parse(mus.get(track).unwrap()).unwrap();
    let keep = |m: &Msg| match *m {
        Msg::On { ch, .. } | Msg::Off { ch, .. } | Msg::Ctrl { ch, .. } | Msg::Program { ch, .. } | Msg::Bend { ch, .. } => ch == chan,
        _ => true,
    };
    x.events.retain(|e| keep(&e.msg));
    // 時間 → (音, 彎音)
    let evs = x.events.clone();
    let mut p = synth::Player::new(t);
    p.play(x, false);
    let win = 2400usize; // ~48ms
    let (mut bad, mut total) = (0, 0);
    let mut shown = 0;
    for w in 0..(49716 * 40 / win) {
        let mut pcm = vec![0i16; win];
        p.render(&mut pcm);
        let tick = ((w * win + win / 2) as f64 * 120.0 / 49716.0) as u32;
        let (mut note, mut on, mut bend) = (0u8, false, 8192i32);
        for e in evs.iter().filter(|e| e.tick <= tick) {
            match e.msg {
                Msg::On { note: n, vel, .. } if vel > 0 => {
                    note = n;
                    on = true;
                }
                Msg::Off { note: n, .. } if n == note => on = false,
                Msg::Bend { value, .. } => bend = value as i32,
                _ => {}
            }
        }
        let rms = (pcm.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / win as f64).sqrt();
        if !on || rms < 300.0 {
            continue;
        }
        let exp = 440.0 * 2f64.powf((note as f64 - 69.0 + (bend - 8192) as f64 / 4096.0) / 12.0) * (437.7 / 440.0);
        let mut best = (0.0, 0.0);
        let mut f = 60.0;
        while f < 4000.0 {
            let g = goertzel(&pcm, f, 49716.0);
            if g > best.0 {
                best = (g, f);
            }
            f *= 1.003;
        }
        let r = best.1 / exp;
        total += 1;
        if !(0.97..1.03).contains(&r) && !((0.49..0.51).contains(&r)) && !((1.97..2.03).contains(&r)) {
            bad += 1;
            if shown < 12 {
                shown += 1;
                println!("  tick {tick}: 音 {note} 彎 {bend} 期望 {exp:.0} Hz，量到 {:.0} Hz（{r:.2}）", best.1);
            }
        }
    }
    println!("曲{track} 聲道{chan}: 有聲視窗 {total}，音高不符 {bad}");
}
