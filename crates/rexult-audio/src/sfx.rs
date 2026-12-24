//! 蛇島的音效：`ADLIBSFX.DAT` 的每一項是一段短的 XMIDI，音色在 `XMIDI.AD`（多半是 [`crate::tvfx`]）。
//! 黑門的同名檔案不是序列，每一項直接就是一個 TVFX 音色。

use crate::xmidi::{Msg, Xmidi};

/// 一段音效最長 5 秒（120 tick/秒）。環境音的音符寫的是好幾分鐘，Exult 靠離開聲源停掉，這裡沒有聲源。
const MAX_TICKS: u32 = 120 * 5;

/// 解析一段音效。有些序列（流水、風聲）結尾跳回開頭無限重播，這裡只播一次。
pub fn parse(data: &[u8]) -> Option<Xmidi> {
    let mut song = Xmidi::parse(data)?;
    song.events.retain(|e| e.msg != Msg::LoopEnd);
    // 事件本來就照時間排，截短不會打亂順序。
    song.events.iter_mut().for_each(|e| e.tick = e.tick.min(MAX_TICKS));
    Some(song)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_strips_loop_end_and_caps_duration() {
        // Minimal valid XMIDI (FORM:XDIR + CAT :XMID + FORM:XMID + EVNT):
        // NoteOn(ch 0, note 60, vel 100), LoopEnd (CC 117), long delay, NoteOff.
        let mut evnt = Vec::new();
        evnt.extend_from_slice(&[0x90, 60, 100, 0x00]); // note on, dur 0
        evnt.extend_from_slice(&[0xB0, 117, 0]); // LoopEnd
        evnt.extend_from_slice(&[0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F]); // > 600 ticks
        evnt.extend_from_slice(&[0xB0, 123, 0]); // all notes off
        evnt.extend_from_slice(&[0xFF, 0x2F, 0x00]); // end of track

        let mut form = Vec::new();
        form.extend_from_slice(b"FORM");
        form.extend_from_slice(&(4 + 8 + evnt.len() as u32).to_be_bytes());
        form.extend_from_slice(b"XMID");
        form.extend_from_slice(b"EVNT");
        form.extend_from_slice(&(evnt.len() as u32).to_be_bytes());
        form.extend_from_slice(&evnt);

        let song = parse(&form).unwrap();
        assert!(!song.events.iter().any(|e| e.msg == Msg::LoopEnd));
        assert!(song.events.iter().all(|e| e.tick <= MAX_TICKS));
    }
}
