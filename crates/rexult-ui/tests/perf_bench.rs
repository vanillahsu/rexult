//! 影像放大效能基準測試（`cargo test --release -p rexult-ui --test perf_bench -- --ignored --nocapture`）。

use rexult_ui::scale::{upscale, Mode};
use std::time::Instant;

fn bench(w: u32, h: u32, k: u32, mode: Mode, iters: u32) {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let v = ((x / 4) * 31 + (y / 4) * 17) as u8;
            let edge = ((x + y) % 9 == 0) as u8 * 80;
            rgba.extend_from_slice(&[v.wrapping_add(edge), v.wrapping_mul(3), v.wrapping_add(40), 255]);
        }
    }
    let _ = upscale(&rgba, w, h, k, mode);
    let t = Instant::now();
    for _ in 0..iters {
        std::hint::black_box(upscale(std::hint::black_box(&rgba), w, h, k, mode));
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    let out_mb = (w as f64 * k as f64 * h as f64 * k as f64 * 4.0) / (1024.0 * 1024.0);
    println!("{w}x{h} k={k} {mode:?}: {ms:.3} ms  (out: {out_mb:.2} MB)");
}

#[test]
#[ignore]
fn bench_upscale() {
    for (w, h) in [(320, 200), (640, 400)] {
        for mode in [Mode::Pixel, Mode::Sharp, Mode::Smooth] {
            for k in [2, 3, 4] {
                bench(w, h, k, mode, 30);
            }
        }
    }
}
