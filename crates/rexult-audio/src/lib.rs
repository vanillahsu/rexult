//! 音訊：自己寫的 OPL2（YM3812，AdLib 音效晶片）模擬器、XMIDI 解析與 MIDI → OPL 合成。
//!
//! 資料流：`ADLIBMUS.DAT` 的曲目（XMIDI）→ [`xmidi::Xmidi`] → [`synth::Player`]（依 `XMIDI.AD` 的音色
//! 把 MIDI 事件轉成 OPL 暫存器寫入）→ [`opl::Opl`] 產生 49716 Hz 的取樣。

pub mod gm;
pub mod opl;
pub mod sample;
pub mod sfx;
pub mod synth;
pub mod tvfx;
pub mod voc;
pub mod xmidi;
