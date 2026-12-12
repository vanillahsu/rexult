//! 共用的 UI 元件：對話檢視與影像轉換。

use gpui_kit::*;
use std::sync::Arc;

pub mod talk_view;

/// RGBA → gpui 的 BGRA `RenderImage`，並以最近鄰整數放大（保持像素風）。
pub fn make_image(rgba: &[u8], w: u32, h: u32, scale: u32) -> Option<Arc<RenderImage>> {
    if w == 0 || h == 0 {
        return None;
    }
    let (sw, sh) = (w * scale, h * scale);
    let mut out = vec![0u8; (sw * sh * 4) as usize];
    for y in 0..sh {
        for x in 0..sw {
            let src = (((y / scale) * w + x / scale) * 4) as usize;
            let dst = ((y * sw + x) * 4) as usize;
            out[dst] = rgba[src + 2];
            out[dst + 1] = rgba[src + 1];
            out[dst + 2] = rgba[src];
            out[dst + 3] = rgba[src + 3];
        }
    }
    let buf = image::RgbaImage::from_raw(sw, sh, out)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}
