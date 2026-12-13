// 整個檔案都是測試。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::{synth, xmidi::Xmidi};
use rexult_data::flex::Flex;

#[test]
fn every_track_parses_and_renders() {
    for game in ["blackgate", "serpentisle"] {
        let dir = format!("/Library/Application Support/Exult/{game}/static");
        let Ok(mus) = Flex::open(format!("{dir}/ADLIBMUS.DAT")) else { continue };
        let ad = std::fs::read(format!("{dir}/XMIDI.AD")).unwrap();
        let timbres = synth::parse_timbres(&ad);
        assert!(timbres.len() > 10, "XMIDI.AD 音色太少：{}", timbres.len());
        let (mut ok, mut loud) = (0, 0);
        for i in 0..mus.len() {
            let Some(raw) = mus.get(i) else { continue };
            let Some(song) = Xmidi::parse(raw) else { continue };
            if song.events.is_empty() {
                continue;
            }
            ok += 1;
            let mut p = synth::Player::new(timbres.clone());
            p.set_effect_library(synth::parse_effects(&ad));
            p.play(song, false);
            let mut pcm = vec![0i16; 49716 * 4];
            p.render(&mut pcm);
            if pcm.iter().any(|s| s.unsigned_abs() > 500) {
                loud += 1;
            }
        }
        eprintln!("DIAG {game}: 曲目 {ok}（4 秒內有聲音 {loud}）音色 {}", timbres.len());
        assert!(ok > 30 && loud * 10 >= ok * 7, "{game}: 能播的曲目太少");
    }
}

#[test]
fn bg_tracks_use_only_known_timbres() {
    let dir = "/Library/Application Support/Exult/blackgate/static";
    let (Ok(mus), Ok(voice)) = (Flex::open(format!("{dir}/ADLIBMUS.DAT")), Flex::open(format!("{dir}/U7VOICE.FLX"))) else { return };
    let timbres = synth::parse_u7voice(voice.get(1).unwrap());
    assert!(timbres.len() >= 50, "音色數 {}", timbres.len());
    let (mut used, mut missing) = (0, std::collections::BTreeSet::new());
    for i in 0..mus.len() {
        let Some(x) = mus.get(i).and_then(Xmidi::parse) else { continue };
        for e in &x.events {
            if let rexult_audio::xmidi::Msg::Program { ch, prog } = e.msg {
                if ch != 9 {
                    used += 1;
                    if !timbres.contains_key(&(0, prog)) {
                        missing.insert(prog);
                    }
                }
            }
        }
    }
    eprintln!("DIAG program change {used} 次，缺的音色 {missing:?}");
    assert!(missing.len() <= 5, "U7VOICE 缺太多音色：{missing:?}");
}
