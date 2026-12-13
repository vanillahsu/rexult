// 整個檔案都是測試。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{opl::RATE, sfx, synth, tvfx};
use rexult_data::flex::Flex;
use std::sync::Arc;

/// 算到放完為止：（秒數, 最大振幅）。超過 12 秒就放棄。
fn render(p: &mut synth::Player) -> (f32, u16) {
    let mut buf = vec![0i16; RATE as usize / 10];
    let (mut tenths, mut peak) = (0, 0);
    while p.busy() && tenths < 120 {
        p.render(&mut buf);
        peak = buf.iter().fold(peak, |m: u16, s| m.max(s.unsigned_abs()));
        tenths += 1;
    }
    (tenths as f32 / 10.0, peak)
}

/// `empty`：資料本身就是空白的項目。
fn check(name: &str, results: &[(f32, u16)], empty: &[usize]) {
    let silent: Vec<usize> = (0..results.len()).filter(|&i| results[i].1 < 200).collect();
    let endless: Vec<usize> = (0..results.len()).filter(|&i| results[i].0 >= 12.0).collect();
    eprintln!("DIAG {name}: 音效 {}，沒聲音 {silent:?}，停不下來 {endless:?}", results.len());
    assert!(endless.is_empty(), "{name}: {endless:?}");
    assert_eq!(silent, empty, "{name}");
}

#[test]
fn black_gate_effects_sound_and_stop() {
    let Ok(flex) = Flex::open("/Library/Application Support/Exult/blackgate/static/ADLIBSFX.DAT") else { return };
    let results: Vec<_> = (0..flex.len())
        .map(|i| {
            let timbre = flex.get(i).and_then(tvfx::Timbre::from_effect_file).unwrap();
            let mut p = synth::Player::new(Default::default());
            p.play_effect(Arc::new(timbre));
            render(&mut p)
        })
        .collect();
    check("blackgate", &results, &[92, 93, 94, 95, 96, 115]);
}

#[test]
fn serpent_isle_effects_sound_and_stop() {
    let dir = "/Library/Application Support/Exult/serpentisle/static";
    let Ok(flex) = Flex::open(format!("{dir}/ADLIBSFX.DAT")) else { return };
    let ad = std::fs::read(format!("{dir}/XMIDI.AD")).unwrap();
    let results: Vec<_> = (0..flex.len())
        .map(|i| {
            let mut p = synth::Player::new(synth::parse_timbres(&ad));
            p.set_effect_library(synth::parse_effects(&ad));
            p.play(flex.get(i).and_then(sfx::parse).unwrap(), false);
            render(&mut p)
        })
        .collect();
    check("serpentisle", &results, &[]);
}

/// 環境音（噴泉、流水）要一直響到被停掉，不套一次性音效的 5 秒上限。
#[test]
fn looping_sources_keep_sounding() {
    let still_busy = |p: &mut synth::Player| {
        let mut buf = vec![0i16; RATE as usize];
        (0..12).for_each(|_| p.render(&mut buf));
        p.busy() && buf.iter().any(|s| s.unsigned_abs() > 50)
    };
    if let Ok(flex) = Flex::open("/Library/Application Support/Exult/blackgate/static/ADLIBSFX.DAT") {
        let mut p = synth::Player::new(Default::default());
        p.set_hold(true);
        p.play_effect(Arc::new(flex.get(48).and_then(tvfx::Timbre::from_effect_file).unwrap()));
        assert!(still_busy(&mut p), "blackgate");
    }
    let dir = "/Library/Application Support/Exult/serpentisle/static";
    if let Ok(flex) = Flex::open(format!("{dir}/ADLIBSFX.DAT")) {
        let ad = std::fs::read(format!("{dir}/XMIDI.AD")).unwrap();
        for num in [50, 109] {
            let mut p = synth::Player::new(synth::parse_timbres(&ad));
            p.set_effect_library(synth::parse_effects(&ad));
            p.set_hold(true);
            p.play(rexult_audio::xmidi::Xmidi::parse(flex.get(num).unwrap()).unwrap(), true);
            assert!(still_busy(&mut p), "serpentisle {num}");
        }
    }
}
