// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::xmidi::{Msg, Xmidi};
use rexult_data::flex::Flex;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let mus = Flex::open(format!("{dir}/static/ADLIBMUS.DAT")).unwrap();
    let mut seen = std::collections::BTreeMap::new();
    for i in 0..mus.len() {
        let Some(x) = mus.get(i).and_then(Xmidi::parse) else { continue };
        for e in &x.events {
            if let Msg::Ctrl { ch, ctrl, val } = e.msg {
                seen.entry((ctrl, if ctrl == 114 || ctrl == 0 || ctrl == 32 { val } else { 0 })).or_insert_with(Vec::new).push((i, ch));
            }
        }
    }
    for ((c, v), l) in &seen {
        let mut tr: Vec<usize> = l.iter().map(|x| x.0).collect();
        tr.dedup();
        println!("控制器 {c} 值 {v}: {} 次，曲 {:?}", l.len(), &tr[..tr.len().min(12)]);
    }
}
