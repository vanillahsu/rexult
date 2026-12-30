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

/// 同 [`make_image_opaque`]，但先放大寫入呼叫端提供的 `scratch` 緩衝區以重複使用放大的暫存空間。
///
/// 由於 `gpui_kit::RenderImage` 必須擁有獨立的 `Vec<u8>`，此函式最後仍會以 `scratch.to_vec()`
/// 複製出一份大小剛好的緩衝區交給 `RgbaImage`。若呼叫端要自行上傳或快取原始 BGRA，可直接呼叫
/// [`scale::upscale_bgra_into`]。
pub fn make_image_opaque_with(rgba: &[u8], w: u32, h: u32, scale: u32, scratch: &mut Vec<u8>) -> Option<Arc<RenderImage>> {
    if w == 0 || h == 0 {
        return None;
    }
    scale::upscale_bgra_into(rgba, w, h, scale, scale::mode(), true, scratch);
    let buf = image::RgbaImage::from_raw(w * scale, h * scale, scratch.to_vec())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

fn make_image_inner(rgba: &[u8], w: u32, h: u32, scale: u32, opaque: bool) -> Option<Arc<RenderImage>> {
    if w == 0 || h == 0 {
        return None;
    }
    let out = scale::upscale_bgra(rgba, w, h, scale, scale::mode(), opaque);
    let buf = image::RgbaImage::from_raw(w * scale, h * scale, out)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}
