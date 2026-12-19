//! 音效包裡的錄音：Exult 的 `jmsfx.flx`／`sqsfxbg.flx` 等，每一項是一個 WAV 或 VOC。

use crate::voc::{self, Voice};

/// 解出單聲道取樣。認得 VOC 和未壓縮的 WAV（8／16 位元，多聲道取平均）；其他格式回傳 `None`。
pub fn parse(data: &[u8]) -> Option<Voice> {
    if data.starts_with(b"RIFF") {
        wav(data)
    } else {
        voc::parse(data)
    }
}

fn wav(data: &[u8]) -> Option<Voice> {
    if data.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut chunks = data.get(12..)?;
    // （聲道數, 取樣率, 位元數）
    let mut format = None;
    while let Some((&[a, b, c, d, e, f, g, h], rest)) = chunks.split_first_chunk::<8>() {
        let size = u32::from_le_bytes([e, f, g, h]) as usize;
        let body = rest.get(..size).unwrap_or(rest);
        match &[a, b, c, d] {
            b"fmt " => {
                let &[1, 0, channels, 0, r0, r1, r2, r3, _, _, _, _, _, _, bits, 0] = body.first_chunk::<16>()? else { return None };
                if channels == 0 {
                    return None;
                }
                format = Some((usize::from(channels), u32::from_le_bytes([r0, r1, r2, r3]), bits));
            }
            b"data" => {
                let (channels, rate, bits) = format?;
                let all: Vec<f32> = match bits {
                    8 => body.iter().map(|&s| (f32::from(s) - 128.0) / 128.0).collect(),
                    16 => body.as_chunks::<2>().0.iter().map(|&s| f32::from(i16::from_le_bytes(s)) / 32768.0).collect(),
                    _ => return None,
                };
                let samples: Vec<f32> = all.chunks_exact(channels.max(1)).map(|f| f.iter().sum::<f32>() / f.len() as f32).collect();
                return (rate > 0 && !samples.is_empty()).then_some(Voice { samples, rate });
            }
            _ => {}
        }
        // 區塊長度是奇數時後面補一個位元組。
        chunks = rest.get(size + (size & 1)..).unwrap_or_default();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{parse, Voice};

    fn wav(channels: u8, bits: u8, pcm: &[u8]) -> Vec<u8> {
        let mut d = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
        d.extend([channels, 0]);
        d.extend(22_050u32.to_le_bytes());
        d.extend([0, 0, 0, 0, 0, 0, bits, 0]);
        // 夾一個用不到、長度是奇數的區塊。
        d.extend(b"LIST\x01\0\0\0x\0data");
        d.extend((pcm.len() as u32).to_le_bytes());
        d.extend(pcm);
        d
    }

    #[test]
    fn reads_pcm_wav() {
        assert_eq!(parse(&wav(1, 8, &[128, 192, 0])), Some(Voice { samples: vec![0.0, 0.5, -1.0], rate: 22_050 }));
        // 16 位元立體聲取兩聲道平均。
        assert_eq!(parse(&wav(2, 16, &[0x00, 0x40, 0x00, 0x00])), Some(Voice { samples: vec![0.25], rate: 22_050 }));
    }

    #[test]
    fn refuses_what_it_cannot_play() {
        assert_eq!(parse(&wav(1, 4, &[1, 2])), None);
        assert_eq!(parse(b"OggS\0\0\0\0"), None);
        assert_eq!(parse(b"RIFF"), None);
    }
}
