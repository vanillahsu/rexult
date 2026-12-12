// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{
    synth,
    xmidi::{Msg, Xmidi},
};
use rexult_data::flex::Flex;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = &a[1];
    let i: usize = a[2].parse().unwrap();
    let mus = Flex::open(format!("{dir}/static/ADLIBMUS.DAT")).unwrap();
    let v = Flex::open(format!("{dir}/static/U7VOICE.FLX")).unwrap();
    let t = synth::parse_u7voice(v.get(1).unwrap());
    let base = Xmidi::parse(mus.get(i).unwrap()).unwrap();
    for chan in 0..16u8 {
        let mut x = base.clone();
        x.events.retain(|e| match e.msg {
            Msg::On { ch, .. } | Msg::Off { ch, .. } | Msg::Ctrl { ch, .. } | Msg::Program { ch, .. } | Msg::Bend { ch, .. } => ch == chan,
            _ => true,
        });
        if !x.events.iter().any(|e| matches!(e.msg, Msg::On { .. })) {
            continue;
        }
        let mut p = synth::Player::new(t.clone());
        p.play(x, false);
        let mut pcm = vec![0i16; 49716 * 20];
        p.render(&mut pcm);
        let seg = &pcm[49716..];
        let zc = seg.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f64 / 19.0;
        let rms = (seg.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / seg.len() as f64).sqrt();
        println!("聲道{chan}: rms {rms:.0} 零交越 {zc:.0} Hz");
    }
}
