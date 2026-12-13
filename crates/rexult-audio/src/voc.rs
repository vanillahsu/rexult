//! Creative Voice（VOC）語音：`U7SPEECH.SPC`／`SISPEECH.SPC` 的每一項。只支援原版用到的
//! 8 位元無壓縮 PCM。

/// 解出的單聲道語音。
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub samples: Vec<f32>,
    pub rate: u32,
}

const MAGIC: &[u8] = b"Creative Voice File\x1a";
/// 檔頭固定 26 個位元組。檔頭裡另有「資料起點」欄位，但黑門的檔案填錯了，不能用。
const HEADER: usize = 26;

pub fn parse(data: &[u8]) -> Option<Voice> {
    if !data.starts_with(MAGIC) {
        return None;
    }
    let mut blocks = data.get(HEADER..)?;
    let mut samples = Vec::new();
    let mut rate = 0;
    while let Some((&kind, rest)) = blocks.split_first() {
        if kind == 0 {
            break;
        }
        let Some(&[a, b, c]) = rest.first_chunk::<3>() else { break };
        let size = u32::from_le_bytes([a, b, c, 0]) as usize;
        let body = rest.get(3..)?;
        let body = body.get(..size).unwrap_or(body);
        let pcm = match (kind, body) {
            // 聲音資料：時間常數、壓縮方式（0 = PCM）、取樣。
            (1, [constant, 0, pcm @ ..]) => {
                rate = 1_000_000 / (256 - *constant as u32);
                pcm
            }
            // 接續上一段。
            (2, pcm) => pcm,
            _ => &[],
        };
        samples.extend(pcm.iter().map(|&s| (s as f32 - 128.0) / 128.0));
        blocks = rest.get(3 + size..).unwrap_or_default();
    }
    (rate > 0 && !samples.is_empty()).then_some(Voice { samples, rate })
}

#[cfg(test)]
mod tests {
    use super::{parse, Voice, HEADER, MAGIC};

    #[test]
    fn reads_pcm_blocks() {
        let mut data = MAGIC.to_vec();
        data.resize(HEADER, 0xff);
        // 時間常數 156 → 10000 Hz；之後一段接續資料。
        data.extend([1, 4, 0, 0, 156, 0, 128, 192]);
        data.extend([2, 1, 0, 0, 0]);
        data.push(0);
        assert_eq!(parse(&data), Some(Voice { samples: vec![0.0, 0.5, -1.0], rate: 10_000 }));
        assert_eq!(parse(b"nope"), None);
        assert_eq!(parse(&data[..HEADER]), None);
    }
}
