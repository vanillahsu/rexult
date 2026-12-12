// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::xmidi::{Msg, Xmidi};
use rexult_data::flex::Flex;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mus = Flex::open(format!("{}/static/ADLIBMUS.DAT", a[1])).unwrap();
    for i in 0..mus.len() {
        let Some(raw) = mus.get(i) else { continue };
        let Some(x) = Xmidi::parse(raw) else { continue };
        let (mut lo, mut hi) = (255u8, 0u8);
        let mut hist = [0u32; 11];
        for e in &x.events {
            if let Msg::On { ch, note, vel } = e.msg {
                if vel > 0 && ch != 9 {
                    lo = lo.min(note);
                    hi = hi.max(note);
                    hist[(note / 12) as usize] += 1;
                }
            }
        }
        println!("曲{i}: 音域 {lo}..{hi}  各八度 {hist:?}");
    }
}
