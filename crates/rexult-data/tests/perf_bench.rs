#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! 效能基準測試（`cargo test --release -p rexult-data --test perf_bench -- --ignored --nocapture`）。

use rexult_data::flex::Flex;
use rexult_data::game::GameDir;
use rexult_data::map::{ShapeInfos, WorldMap, ALL_LAYERS};
use rexult_data::palette::Palette;
use rexult_data::render::{MapRenderer, View};
use rexult_data::walk::Collision;
use std::time::Instant;

fn bench_game(label: &str, path: &str, (tx, ty): (i32, i32)) {
    let Ok(g) = GameDir::detect(path, None) else {
        println!("{label}: missing data at {path}");
        return;
    };
    let shapes = Flex::open(g.file("SHAPES.VGA").unwrap()).unwrap();
    let infos = ShapeInfos::load(&g).unwrap();
    let pals = Flex::open(g.file("PALETTES.FLX").unwrap()).unwrap();
    let pal = Palette::from_flex(&pals, 0).unwrap();
    let mut map = WorldMap::load(&g).unwrap();
    map.add_initial_state(&g, &infos).unwrap();
    map.sync_npc_objects();
    let renderer = MapRenderer::new(&shapes, infos.clone(), pal);

    let t = Instant::now();
    let col = Collision::build(&map, &infos);
    println!("[{label}] Collision::build:         {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let _col2 = col.rebuild_solid(&map, &infos);
    println!("[{label}] Collision::rebuild_solid: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);

    let n = 200;
    let t = Instant::now();
    for _ in 0..n {
        map.sync_npc_objects();
    }
    println!("[{label}] sync_npc_objects (avg):   {:.3} ms", t.elapsed().as_secs_f64() * 1000.0 / n as f64);

    let n_doors = 50;
    let mut door_count = 0;
    let t = Instant::now();
    for _ in 0..n_doors {
        door_count = map.closed_door_tiles(&infos).len();
    }
    println!("[{label}] closed_door_tiles (avg):  {:.3} ms ({door_count} tiles)", t.elapsed().as_secs_f64() * 1000.0 / n_doors as f64);

    for (vw, vh) in [(40, 25), (80, 50)] {
        let view = View { tx: tx - vw / 2, ty: ty - vh / 2, w: vw, h: vh, lift_cutoff: 255, layers: ALL_LAYERS };
        let _ = renderer.render_with(&map, view, &[]);
        let iters = 200;
        let t = Instant::now();
        for _ in 0..iters {
            let _ = renderer.render_with(&map, view, &[]);
        }
        println!("[{label}] render_with {}x{} (avg): {:.3} ms", vw * 8, vh * 8, t.elapsed().as_secs_f64() * 1000.0 / iters as f64);
    }
}

#[test]
#[ignore]
fn bench_stages() {
    bench_game("BG", "/Library/Application Support/Exult/blackgate", (935, 1134));
    bench_game("SI", "/Library/Application Support/Exult/serpentisle", (1662, 1656));
}
