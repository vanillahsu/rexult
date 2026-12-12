// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::xmidi::{Msg, Xmidi};
use rexult_data::flex::Flex;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = &a[1];
    let mus = Flex::open(format!("{dir}/static/ADLIBMUS.DAT")).unwrap();
    for i in a[2..].iter().map(|s| s.parse::<usize>().unwrap()) {
        let raw = mus.get(i).unwrap();
        let x = Xmidi::parse(raw).unwrap();
        let last = x.events.last().map_or(0, |e| e.tick);
        let (mut on, mut maxpoly, mut cur) = (0, 0, 0i32);
        let mut chans = std::collections::BTreeMap::new();
        let mut progs = vec![];
        let mut bends: Vec<u16> = vec![];
        let mut ctrls = std::collections::BTreeSet::new();
        for e in &x.events {
            match e.msg {
                Msg::On { ch, vel, .. } if vel > 0 => {
                    on += 1;
                    cur += 1;
                    maxpoly = maxpoly.max(cur);
                    *chans.entry(ch).or_insert(0) += 1;
                }
                Msg::On { .. } | Msg::Off { .. } => cur -= 1,
                Msg::Program { ch, prog } => progs.push((ch, prog)),
                Msg::Ctrl { ctrl, .. } => {
                    ctrls.insert(ctrl);
                }
                Msg::Bend { value, .. } => {
                    bends.push(value);
                }
                _ => {}
            }
        }
        println!("  彎音 {} 個，範圍 {:?}~{:?}", bends.len(), bends.iter().min(), bends.iter().max());
        println!("曲{i}: {} 事件, {:.1}s, 音符{on}, 最大同時{maxpoly}, 聲道{chans:?}, 音色{progs:?}, 控制器{ctrls:?}", x.events.len(), last as f64 / 120.0);
    }
}
