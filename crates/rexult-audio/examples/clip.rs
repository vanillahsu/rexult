// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{synth, xmidi::Xmidi};
use rexult_data::flex::Flex;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let mus = Flex::open(format!("{dir}/static/ADLIBMUS.DAT")).unwrap();
    let t = synth::parse_timbres(&std::fs::read(format!("{dir}/static/XMIDI.AD")).unwrap());
    for i in [4usize, 10, 20, 22, 27, 40] {
        let Some(raw) = mus.get(i) else { continue };
        let Some(x) = Xmidi::parse(raw) else { continue };
        let mut p = synth::Player::new(t.clone());
        p.play(x, false);
        let mut pcm = vec![0i16; 49716 * 30];
        p.render(&mut pcm);
        let clip = pcm.iter().filter(|s| s.unsigned_abs() >= 32000).count();
        let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap();
        let rms = (pcm.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / pcm.len() as f64).sqrt();
        // 最大的相鄰取樣跳變
        let jump = pcm.windows(2).map(|w| (w[1] as i32 - w[0] as i32).abs()).max().unwrap();
        println!("曲{i}: 峰值 {peak} rms {rms:.0} 削波取樣 {clip} 最大跳變 {jump}");
    }
}
