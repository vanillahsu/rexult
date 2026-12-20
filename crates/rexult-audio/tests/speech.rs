// 整個檔案都是測試。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::voc;
use rexult_data::flex::Flex;

/// 原版兩份語音檔（沒有安裝就略過）：每一項都要能解成有聲音、取樣率合理的單聲道語音。
#[test]
fn every_original_speech_track_decodes_to_audible_speech() {
    for (game, file) in [("blackgate", "U7SPEECH.SPC"), ("serpentisle", "SISPEECH.SPC")] {
        let Ok(flex) = Flex::open(format!("/Library/Application Support/Exult/{game}/STATIC/{file}")) else { continue };
        let (mut decoded, mut total_secs) = (0, 0.0f32);
        for i in 0..flex.len() {
            let Some(raw) = flex.get(i).filter(|r| !r.is_empty()) else { continue };
            let Some(v) = voc::parse(raw) else { panic!("{game} 第 {i} 段解不開") };
            assert!((4_000..=48_000).contains(&v.rate), "{game} 第 {i} 段取樣率不合理：{}", v.rate);
            let peak = v.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(peak > 0.1, "{game} 第 {i} 段幾乎沒有聲音（峰值 {peak}）");
            assert!(v.samples.iter().all(|s| (-1.0..=1.0).contains(s)));
            decoded += 1;
            total_secs += v.samples.len() as f32 / v.rate as f32;
        }
        eprintln!("{game}: {decoded} 段，共 {total_secs:.1} 秒");
        assert!(decoded > 0, "{game} 沒有任何語音");
    }
}
