//! 共用的 UI 元件：對話檢視與影像轉換。

use gpui_kit::*;
use std::sync::Arc;

pub mod scale;
pub mod talk_view;

/// RGBA → gpui 的 BGRA `RenderImage`，整數倍放大（方式見 [`scale::set_mode`]，預設最近鄰）。
pub fn make_image(rgba: &[u8], w: u32, h: u32, scale: u32) -> Option<Arc<RenderImage>> {
    make_image_inner(rgba, w, h, scale, false)
}

/// 同 [`make_image`]，但呼叫端保證來源不透明，讓 [`scale::Mode::Smooth`] 略過全圖 alpha 檢查。
pub fn make_image_opaque(rgba: &[u8], w: u32, h: u32, scale: u32) -> Option<Arc<RenderImage>> {
    make_image_inner(rgba, w, h, scale, true)
}

fn make_image_inner(rgba: &[u8], w: u32, h: u32, scale: u32, opaque: bool) -> Option<Arc<RenderImage>> {
    if w == 0 || h == 0 {
        return None;
    }
    let out = scale::upscale_bgra(rgba, w, h, scale, scale::mode(), opaque);
    let buf = image::RgbaImage::from_raw(w * scale, h * scale, out)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}
