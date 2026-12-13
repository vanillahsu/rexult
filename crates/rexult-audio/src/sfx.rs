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
