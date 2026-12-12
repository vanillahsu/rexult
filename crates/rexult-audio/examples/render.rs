//! 把一首曲子轉成 WAV：`render <遊戲目錄> <曲號> <輸出.wav> [秒數]`。
// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{synth, xmidi::Xmidi};
use rexult_data::flex::Flex;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = &a[1];
    let track: usize = a[2].parse().unwrap();
    let secs: usize = a.get(4).map_or(20, |s| s.parse().unwrap());
    let mus = Flex::open(format!("{dir}/static/ADLIBMUS.DAT")).unwrap();
    let raw = mus.get(track).expect("沒有這首");
    let song = Xmidi::parse(raw).expect("XMIDI 解析失敗");
    eprintln!("曲 {track}: {} 個事件, 長 {} tick ({} 秒), 音色 {:?}", song.events.len(), song.length(), song.length() / 120, song.timbres.len());
    let ad = std::fs::read(format!("{dir}/static/XMIDI.AD")).unwrap();
    let mut p = synth::Player::new(synth::parse_timbres(&ad));
    p.play(song, false);
    let n = rexult_audio::opl::RATE as usize * secs;
    let mut pcm = vec![0i16; n];
    p.render(&mut pcm);
    let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    let nonzero = pcm.iter().filter(|s| **s != 0).count();
    eprintln!("峰值 {peak}，非零取樣 {nonzero}/{n}");
    let mut w = Vec::new();
    let rate = rexult_audio::opl::RATE;
    w.extend(b"RIFF");
    w.extend(((36 + n * 2) as u32).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(rate.to_le_bytes());
    w.extend((rate * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(((n * 2) as u32).to_le_bytes());
    for s in &pcm {
        w.extend(s.to_le_bytes());
    }
    std::fs::write(&a[3], w).unwrap();
}
