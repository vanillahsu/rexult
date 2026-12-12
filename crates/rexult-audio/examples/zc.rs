// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{synth, xmidi::Xmidi};
use rexult_data::flex::Flex;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let mus = Flex::open(format!("{dir}/static/ADLIBMUS.DAT")).unwrap();
    let v = Flex::open(format!("{dir}/static/U7VOICE.FLX")).unwrap();
    let banks = [("U7VOICE", synth::parse_u7voice(v.get(1).unwrap())), ("XMIDI.AD", synth::parse_timbres(&std::fs::read(format!("{dir}/static/XMIDI.AD")).unwrap()))];
    for i in [4usize, 20, 27] {
        for (n, t) in &banks {
            let mut p = synth::Player::new(t.clone());
            p.play(Xmidi::parse(mus.get(i).unwrap()).unwrap(), false);
            let mut pcm = vec![0i16; 49716 * 5];
            p.render(&mut pcm);
            let seg = &pcm[49716..49716 * 3];
            let zc = seg.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f64 / 2.0;
            let rms = (seg.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / seg.len() as f64).sqrt();
            println!("曲{i} {n}: rms {rms:.0} 零交越 {zc:.0} Hz");
        }
    }
}
