//! 「地圖」分頁：以原版等角投影渲染世界，拖曳平移、縮放、隱藏屋頂，並有全圖縮圖可點選跳轉。

use rexult_ui::make_image;
use gpui_kit::component::{button::*, checkbox::Checkbox, h_flex, v_flex, ActiveTheme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rexult_data::flex::Flex;
use rexult_data::game::GameDir;
use rexult_data::map::{ObjKind, ShapeInfos, WorldMap, ALL_LAYERS, TERRAIN_LAYER, TILES_PER_SIDE};
use rexult_data::palette::Palette;
use rexult_data::render::{MapRenderer, View};
use std::sync::Arc;

const VIEW_W: f32 = 960.0;
const VIEW_H: f32 = 640.0;
const MINI: f32 = 300.0;

/// 圖層開關：（元件 id、標籤、位元）。
const LAYER_TOGGLES: [(&str, &str, u8); 4] = [
    ("ly-terrain", "地形", TERRAIN_LAYER),
    ("ly-fixed", "固定地景", ObjKind::Fixed.bit()),
    ("ly-loose", "物件", ObjKind::Loose.bit()),
    ("ly-npc", "NPC", ObjKind::Npc.bit()),
];

struct Loaded {
    /// 目前擺放 NPC 所用的時段。
    time: Option<u8>,
    map: WorldMap,
    renderer: MapRenderer,
    col: Arc<rexult_data::walk::Collision>,
    infos: ShapeInfos,
}

/// 在地圖上點了某位 NPC：請外層開啟對話。
pub struct OpenTalk(pub usize);
impl EventEmitter<OpenTalk> for MapView {}

pub struct MapView {
    data: Result<Loaded, String>,
    /// 視窗左上角（tile，含小數以便平順拖曳）。
    tx: f32,
    ty: f32,
    scale: u32,
    /// `255` = 顯示全部；否則只畫 lift 小於此值的物件。
    lift: u8,
    /// 顯示的圖層位元遮罩（[`TERRAIN_LAYER`] 與 [`ObjKind::bit`]）。
    layers: u8,
    /// `None` = `npc.dat` 初始位置；`Some(0..8)` = 依日程的 3 小時時段。
    time: Option<u8>,
    image: Option<Arc<RenderImage>>,
    mini: Option<Arc<RenderImage>>,
    mini_bounds: Bounds<Pixels>,
    surface_bounds: Bounds<Pixels>,
    /// 走動模擬中。
    playing: bool,
    /// 遊戲時鐘（分鐘，0..1440）。
    clock: u32,
    drag: Option<(Point<Pixels>, f32, f32)>,
    last_key: Option<(i32, i32, u32, u8, u8, Option<u8>)>,
}

impl MapView {
    pub fn new(game: &GameDir, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = (|| -> Result<Loaded, String> {
            let e = |e: rexult_data::Error| e.to_string();
            let mut map = WorldMap::load(game).map_err(e)?;
            map.add_initial_state(game, &ShapeInfos::load(game).map_err(e)?).map_err(e)?;
            let pal = Palette::from_flex(&Flex::open(game.file("PALETTES.FLX").map_err(e)?).map_err(e)?, 0).map_err(e)?;
            let shapes = Flex::open(game.file("SHAPES.VGA").map_err(e)?).map_err(e)?;
            let mut renderer = MapRenderer::new(&shapes, ShapeInfos::load(game).map_err(e)?, pal);
            if let Ok(t) = game.file("XFORM.TBL").map_err(e).and_then(|p| Flex::open(p).map_err(e)) {
                renderer.set_xforms(&t);
            }
            let col = Arc::new(rexult_data::walk::Collision::build(&map, &ShapeInfos::load(game).map_err(e)?));
            Ok(Loaded { time: None, map, renderer, col, infos: ShapeInfos::load(game).map_err(e)? })
        })();
        // 全圖縮圖：每 6 tile 取 1 像素 → 512×512。
        let mini = data.as_ref().ok().and_then(|l| {
            let c = l.renderer.overview(&l.map);
            let n = 512u32;
            let mut rgba = Vec::with_capacity((n * n * 4) as usize);
            for y in 0..n {
                for x in 0..n {
                    let at = (((y * 6) * c.width + x * 6) * 4) as usize;
                    rgba.extend_from_slice(&c.rgba[at..at + 4]);
                }
            }
            make_image(&rgba, n, n, 1)
        });
        let mut v = Self {
            data,
            tx: 880.0,
            ty: 1090.0,
            scale: 2,
            lift: 255,
            layers: ALL_LAYERS,
            time: None,
            image: None,
            mini,
            mini_bounds: Bounds::default(),
            surface_bounds: Bounds::default(),
            playing: false,
            clock: 0,
            drag: None,
            last_key: None,
        };
        v.refresh();
        // 走動計時器：播放中每 250ms 推進一步。
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let alive = this
                .update(cx, |t, cx| {
                    if t.playing {
                        t.tick(cx);
                        cx.notify();
                    }
                })
                .is_ok();
            if !alive {
                break;
            }
        })
        .detach();
        v
    }

    /// 時鐘前進 10 分鐘；換時段時把尋路丟到背景執行緒，需要換路的 NPC 先原地等待，算好再出發。
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.clock = (self.clock + 10) % 1440;
        let slot = (self.clock / 180) as u8;
        let Ok(l) = &mut self.data else { return };
        l.time = Some(slot);
        self.time = Some(slot);
        let reqs = l.map.request_paths(slot);
        if !reqs.is_empty() {
            let col = l.col.clone();
            cx.spawn(async move |this, cx| {
                let done = cx
                    .background_executor()
                    .spawn(async move {
                        // 分成幾組平行計算。
                        let n = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
                        let chunk = reqs.len().div_ceil(n).max(1);
                        std::thread::scope(|sc| {
                            let hs: Vec<_> = reqs
                                .chunks(chunk)
                                .map(|c| {
                                    let col = &col;
                                    sc.spawn(move || {
                                        c.iter().map(|r| (r.clone(), col.find_path(r.from, r.goal, r.z, 400_000))).collect::<Vec<_>>()
                                    })
                                })
                                .collect();
                            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect::<Vec<_>>()
                        })
                    })
                    .await;
                this.update(cx, |t, cx| {
                    if let Ok(l) = &mut t.data {
                        for (r, p) in done {
                            l.map.apply_path(&r, p);
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        let r = &l.renderer;
        l.map.advance_npcs(4, &l.col, &|s, f| r.has_frame(s, f));
        l.map.assign_furniture(&l.infos, &|s, f| r.has_frame(s, f));
        self.last_key = None;
        self.refresh();
    }

    fn toggle_play(&mut self) {
        self.playing = !self.playing;
        if self.playing {
            // 從目前顯示的時段開始；「初始位置」視為時段 0。
            let slot = self.time.unwrap_or(0);
            self.clock = slot as u32 * 180;
            if self.time.is_none() {
                self.time = Some(0);
                self.refresh();
            }
        }
    }

    fn tiles(&self) -> (i32, i32) {
        ((VIEW_W / (8 * self.scale) as f32) as i32, (VIEW_H / (8 * self.scale) as f32) as i32)
    }

    fn clamp(&mut self) {
        let (w, h) = self.tiles();
        self.tx = self.tx.clamp(0.0, (TILES_PER_SIDE as i32 - w) as f32);
        self.ty = self.ty.clamp(0.0, (TILES_PER_SIDE as i32 - h) as f32);
    }

    /// 位置、縮放、樓層任一改變才重新渲染。
    fn refresh(&mut self) {
        self.clamp();
        let (w, h) = self.tiles();
        let (time, lift, layers) = (self.time, self.lift, self.layers);
        let Ok(l) = &mut self.data else { return };
        let key = (self.tx as i32, self.ty as i32, self.scale, lift, layers, time);
        if self.last_key == Some(key) && self.image.is_some() {
            return;
        }
        self.last_key = Some(key);
        if l.time != time {
            l.map.place_npcs(time);
            let r = &l.renderer;
            l.map.apply_poses(&|s, f| r.has_frame(s, f));
            l.map.assign_furniture(&l.infos, &|s, f| r.has_frame(s, f));
            l.time = time;
        }
        let c = l.renderer.render(&l.map, View { tx: key.0, ty: key.1, w, h, lift_cutoff: lift, layers });
        self.image = make_image(&c.rgba, c.width, c.height, self.scale);
    }

    fn npc_at(&self, pos: Point<Pixels>) -> Option<usize> {
        let l = self.data.as_ref().ok()?;
        let b = self.surface_bounds;
        let wx = self.tx * 8.0 + f32::from(pos.x - b.origin.x) / self.scale as f32;
        let wy = self.ty * 8.0 + f32::from(pos.y - b.origin.y) / self.scale as f32;
        l.map.npc_at_pixel(wx as i32, wy as i32)
    }

    fn jump(&mut self, tx: f32, ty: f32) {
        let (w, h) = self.tiles();
        self.tx = tx - w as f32 / 2.0;
        self.ty = ty - h as f32 / 2.0;
        self.refresh();
    }

    fn pan(&mut self, dx: f32, dy: f32) {
        self.tx += dx;
        self.ty += dy;
        self.refresh();
    }
}

impl Render for MapView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        if let Err(e) = &self.data {
            return div().p_4().child(format!("載入地圖失敗：{e}")).into_any_element();
        }
        let (w, h) = self.tiles();
        let entity = cx.entity();
        let step = |id: &'static str, label: String, minus: fn(&mut Self), plus: fn(&mut Self), cx: &mut Context<Self>| {
            h_flex()
                .gap_2()
                .items_center()
                .child(Button::new((id, 0usize)).label("−").on_click(cx.listener(move |t, _, _, cx| {
                    minus(t);
                    cx.notify();
                })))
                .child(div().min_w(px(96.)).child(label))
                .child(Button::new((id, 1usize)).label("＋").on_click(cx.listener(move |t, _, _, cx| {
                    plus(t);
                    cx.notify();
                })))
        };
        let pan_btn = |id: &'static str, label: &'static str, dx: f32, dy: f32, cx: &mut Context<Self>| {
            Button::new(id).label(label).on_click(cx.listener(move |t, _, _, cx| {
                let (w, h) = t.tiles();
                t.pan(dx * w as f32 / 4.0, dy * h as f32 / 4.0);
                cx.notify();
            }))
        };

        h_flex()
            .size_full()
            .child(
                v_flex()
                    .w(px(MINI + 24.))
                    .flex_none()
                    .h_full()
                    .p_3()
                    .gap_3()
                    .border_r_1()
                    .border_color(border)
                    .child(div().text_xs().text_color(muted).child("全圖（點選跳轉）"))
                    .child(
                        div()
                            .id("minimap")
                            .relative()
                            .size(px(MINI))
                            .border_1()
                            .border_color(border)
                            .cursor_pointer()
                            .when_some(self.mini.clone(), |d, im| d.child(img(im).size_full()))
                            // 目前視窗範圍框。
                            .child(
                                div()
                                    .absolute()
                                    .left(px(self.tx / TILES_PER_SIDE as f32 * MINI))
                                    .top(px(self.ty / TILES_PER_SIDE as f32 * MINI))
                                    .w(px((w as f32 / TILES_PER_SIDE as f32 * MINI).max(3.0)))
                                    .h(px((h as f32 / TILES_PER_SIDE as f32 * MINI).max(3.0)))
                                    .border_1()
                                    .border_color(rgb(0xffffff)),
                            )
                            .child(canvas(
                                move |bounds, _, cx| entity.update(cx, |t, _| t.mini_bounds = bounds),
                                |_, _, _, _| {},
                            ).absolute().size_full())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|t, ev: &MouseDownEvent, _, cx| {
                                    let b = t.mini_bounds;
                                    let fx = ((ev.position.x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
                                    let fy = ((ev.position.y - b.origin.y) / b.size.height).clamp(0.0, 1.0);
                                    t.jump(fx * TILES_PER_SIDE as f32, fy * TILES_PER_SIDE as f32);
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(step(
                        "scale",
                        format!("放大 ×{}", self.scale),
                        |t| {
                            let c = (t.tx, t.ty, t.tiles());
                            t.scale = t.scale.saturating_sub(1).max(1);
                            let n = t.tiles();
                            t.tx = c.0 + (c.2 .0 - n.0) as f32 / 2.0;
                            t.ty = c.1 + (c.2 .1 - n.1) as f32 / 2.0;
                            t.refresh();
                        },
                        |t| {
                            let c = (t.tx, t.ty, t.tiles());
                            t.scale = (t.scale + 1).min(6);
                            let n = t.tiles();
                            t.tx = c.0 + (c.2 .0 - n.0) as f32 / 2.0;
                            t.ty = c.1 + (c.2 .1 - n.1) as f32 / 2.0;
                            t.refresh();
                        },
                        cx,
                    ))
                    .child(step(
                        "time",
                        match self.time {
                            None => "NPC：初始位置".to_string(),
                            Some(t) => format!("NPC：日程 {:02}–{:02} 時", t * 3, t * 3 + 3),
                        },
                        |t| {
                            t.time = match t.time {
                                None => Some(7),
                                Some(0) => None,
                                Some(n) => Some(n - 1),
                            };
                            t.refresh();
                        },
                        |t| {
                            t.time = match t.time {
                                None => Some(0),
                                Some(7) => None,
                                Some(n) => Some(n + 1),
                            };
                            t.refresh();
                        },
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(Button::new("play").label(if self.playing { "⏸ 暫停" } else { "▶ NPC 走動" }).on_click(cx.listener(
                                |t, _, _, cx| {
                                    t.toggle_play();
                                    cx.notify();
                                },
                            )))
                            .child(div().text_sm().child(format!("{:02}:{:02}", self.clock / 60, self.clock % 60))),
                    )
                    .child(step(
                        "lift",
                        if self.lift == 255 { "樓層：全部".to_string() } else { format!("樓層：< {}", self.lift) },
                        |t| {
                            t.lift = if t.lift == 255 { 16 } else { t.lift.saturating_sub(1).max(1) };
                            t.refresh();
                        },
                        |t| {
                            t.lift = if t.lift >= 16 { 255 } else { t.lift + 1 };
                            t.refresh();
                        },
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .children(LAYER_TOGGLES.iter().map(|&(id, label, bit)| {
                                Checkbox::new(id).label(label).checked(self.layers & bit != 0).on_click(cx.listener(
                                    move |t, v: &bool, _, cx| {
                                        if *v {
                                            t.layers |= bit;
                                        } else {
                                            t.layers &= !bit;
                                        }
                                        t.refresh();
                                        cx.notify();
                                    },
                                ))
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .child(pan_btn("pl", "←", -1.0, 0.0, cx))
                            .child(pan_btn("pu", "↑", 0.0, -1.0, cx))
                            .child(pan_btn("pd", "↓", 0.0, 1.0, cx))
                            .child(pan_btn("pr", "→", 1.0, 0.0, cx))
                            .child(Button::new("home").label("不列顛城堡").on_click(cx.listener(|t, _, _, cx| {
                                t.jump(930.0, 1110.0);
                                cx.notify();
                            }))),
                    )
                    .child(div().text_xs().text_color(muted).child(format!(
                        "tile ({}, {})，視野 {}×{}\n拖曳地圖平移。固定物件（牆、地板、家具、樹）已繪製；可移動物件與 NPC 尚未載入。",
                        self.tx as i32, self.ty as i32, w, h
                    ))),
            )
            .child(
                div().flex_1().min_w_0().p_3().child(
                    div()
                        .id("map-surface")
                        .w(px(VIEW_W))
                        .h(px(VIEW_H))
                        .overflow_hidden()
                        .border_1()
                        .border_color(border)
                        .bg(rgb(0x000000))
                        .cursor(CursorStyle::OpenHand)
                        .when_some(self.image.clone(), |d, im| d.child(img(im).w(px(VIEW_W)).h(px(VIEW_H))))
                        .child({
                            let e = cx.entity();
                            canvas(move |b, _, cx| e.update(cx, |t, _| t.surface_bounds = b), |_, _, _, _| {}).absolute().size_full()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|t, ev: &MouseDownEvent, _, _| t.drag = Some((ev.position, t.tx, t.ty))),
                        )
                        .on_mouse_move(cx.listener(|t, ev: &MouseMoveEvent, _, cx| {
                            if ev.pressed_button != Some(MouseButton::Left) {
                                t.drag = None;
                                return;
                            }
                            if let Some((p0, tx0, ty0)) = t.drag {
                                let px_per_tile = (8 * t.scale) as f32;
                                t.tx = tx0 - (ev.position.x - p0.x) / px(px_per_tile);
                                t.ty = ty0 - (ev.position.y - p0.y) / px(px_per_tile);
                                t.refresh();
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|t, ev: &MouseUpEvent, _, cx| {
                                // 幾乎沒移動 = 點擊：找該位置的 NPC。
                                if let Some((p0, _, _)) = t.drag.take() {
                                    let moved = (ev.position.x - p0.x).abs().max((ev.position.y - p0.y).abs());
                                    if moved < px(4.) {
                                        if let Some(n) = t.npc_at(ev.position) {
                                            cx.emit(OpenTalk(n));
                                        }
                                    }
                                }
                            }),
                        ),
                ),
            )
            .into_any_element()
    }
}
