//! 「圖形與字型」分頁：瀏覽原版 shape／臉譜／介面圖，並預覽「原版點陣字 + 漢字 TrueType」混排。

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{button::*, checkbox::Checkbox, h_flex, v_flex, ActiveTheme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rexult_data::flex::Flex;
use rexult_data::font::{BitmapFont, CjkFont, TextRenderer, TextStyle};
use rexult_data::game::GameDir;
use rexult_data::palette::Palette;
use rexult_data::shape::{parse_shape, Frame};
use std::ops::Range;
use rexult_ui::make_image;
use std::sync::Arc;

const ARCHIVES: &[&str] = &["SHAPES.VGA", "FACES.VGA", "GUMPS.VGA", "SPRITES.VGA", "FONTS.VGA"];
const ROW_H: f32 = 28.0;
const SAMPLE: &str = "Welcome, Avatar!\n@歡迎來到不列顛，旅人！@\n你的名字是什麼？";


pub struct GfxView {
    palettes: Option<Flex>,
    archives: Vec<Option<Flex>>,
    arch: usize,
    index: usize,
    frame: usize,
    pal: usize,
    scale: u32,
    frames: Vec<Frame>,
    image: Option<Arc<RenderImage>>,
    info: SharedString,
    scroll: UniformListScrollHandle,
    // 字型預覽
    latin: Option<BitmapFont>,
    cjk: Option<CjkFont>,
    font_no: usize,
    cjk_px: f32,
    antialias: bool,
    cjk_for_latin: bool,
    text_state: Entity<TextareaState>,
    text_image: Option<Arc<RenderImage>>,
    text_info: SharedString,
    _sub: Subscription,
}

impl GfxView {
    pub fn new(game: &GameDir, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let open = |n: &str| game.file(n).ok().and_then(|p| Flex::open(p).ok());
        let text_state = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx);
            s.set_value(SAMPLE, window, cx);
            s
        });
        let sub = cx.subscribe(&text_state, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.rebuild_text(cx);
            }
        });
        let mut v = Self {
            palettes: open("PALETTES.FLX"),
            archives: ARCHIVES.iter().map(|n| open(n)).collect(),
            arch: 0,
            index: 150,
            frame: 0,
            pal: 0,
            scale: 4,
            frames: Vec::new(),
            image: None,
            info: "".into(),
            scroll: UniformListScrollHandle::new(),
            latin: None,
            cjk: CjkFont::find_system(),
            font_no: 0,
            cjk_px: 16.0,
            antialias: false,
            cjk_for_latin: false,
            text_state,
            text_image: None,
            text_info: "".into(),
            _sub: sub,
        };
        v.load_font();
        v.reload_shape();
        v.rebuild_text(cx);
        v
    }

    fn palette(&self) -> Option<Palette> {
        Palette::from_flex(self.palettes.as_ref()?, self.pal).ok()
    }

    fn reload_shape(&mut self) {
        self.frames.clear();
        self.image = None;
        let Some(Some(flex)) = self.archives.get(self.arch) else {
            self.info = "找不到此檔案".into();
            return;
        };
        let raw = flex.get(self.index);
        self.info = match raw.map(parse_shape) {
            None => format!("{}#{} 是空項目", ARCHIVES[self.arch], self.index),
            Some(Err(e)) => format!("{}#{} 解析失敗：{e}", ARCHIVES[self.arch], self.index),
            Some(Ok(f)) => {
                self.frames = f;
                String::new()
            }
        }
        .into();
        self.frame = self.frame.min(self.frames.len().saturating_sub(1));
        self.rebuild_image();
    }

    fn rebuild_image(&mut self) {
        let (Some(pal), Some(f)) = (self.palette(), self.frames.get(self.frame)) else {
            self.image = None;
            return;
        };
        self.image = make_image(&f.to_rgba(&pal), f.width, f.height, self.scale);
    }

    fn load_font(&mut self) {
        self.latin = self
            .archives
            .last()
            .and_then(|a| a.as_ref())
            .and_then(|f| f.get(self.font_no))
            .and_then(|raw| BitmapFont::from_shape_bytes(raw, -1).ok());
    }

    fn rebuild_text(&mut self, cx: &mut Context<Self>) {
        let Some(pal) = self.palette() else { return };
        let text = self.text_state.read(cx).value().to_string();
        let style = TextStyle { cjk_px: self.cjk_px, antialias: self.antialias, cjk_for_latin: self.cjk_for_latin, ..Default::default() };
        let r = TextRenderer { latin: self.latin.as_ref(), cjk: self.cjk.as_ref(), palette: &pal };
        match r.render(&text, &style) {
            Ok(c) => {
                self.text_info = if self.cjk.is_none() { "⚠ 找不到系統繁中字型，漢字無法顯示".into() } else { format!("{}×{} px", c.width, c.height).into() };
                self.text_image = make_image(&c.rgba, c.width, c.height, 3);
            }
            Err(e) => {
                self.text_info = format!("{e}").into();
                self.text_image = None;
            }
        }
        cx.notify();
    }

    fn set_index(&mut self, i: usize) {
        let n = self.archives[self.arch].as_ref().map_or(0, Flex::len);
        self.index = i.min(n.saturating_sub(1));
        self.frame = 0;
        self.reload_shape();
        self.scroll.scroll_to_item(self.index, ScrollStrategy::Center);
    }
}

impl Render for GfxView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let count = self.archives[self.arch].as_ref().map_or(0, Flex::len);

        let list = uniform_list(
            "shapes",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| {
                let theme = cx.theme();
                range
                    .map(|i| {
                        let empty = this.archives[this.arch].as_ref().and_then(|f| f.get(i)).is_none();
                        h_flex()
                            .id(("shape", i))
                            .h(px(ROW_H))
                            .px_3()
                            .items_center()
                            .cursor_pointer()
                            .when(i == this.index, |d| d.bg(theme.list_active))
                            .hover(|d| d.bg(theme.accent))
                            .text_sm()
                            .when(empty, |d| d.text_color(theme.muted_foreground))
                            .child(format!("#{i}{}", if empty { "（空）" } else { "" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_index(i);
                                cx.notify();
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();

        let archive_buttons = ARCHIVES.iter().enumerate().map(|(i, name)| {
            Button::new(("arch", i))
                .label(*name)
                .when(i == self.arch, |b| b.primary())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.arch = i;
                    this.set_index(0);
                    cx.notify();
                }))
        });

        let stepper = |id: &'static str, label: String, minus: fn(&mut Self), plus: fn(&mut Self), cx: &mut Context<Self>| {
            h_flex()
                .gap_2()
                .items_center()
                .child(Button::new((id, 0usize)).label("−").on_click(cx.listener(move |this, _, _, cx| {
                    minus(this);
                    cx.notify();
                })))
                .child(div().min_w(px(110.)).child(label))
                .child(Button::new((id, 1usize)).label("＋").on_click(cx.listener(move |this, _, _, cx| {
                    plus(this);
                    cx.notify();
                })))
        };

        let checker = theme.muted;
        let frame_info = self
            .frames
            .get(self.frame)
            .map(|f| format!("{}×{}，錨點 ({}, {})", f.width, f.height, f.xleft, f.yabove))
            .unwrap_or_default();

        h_flex()
            .size_full()
            .child(
                v_flex()
                    .w(px(260.))
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(border)
                    .child(h_flex().flex_wrap().gap_1().p_2().children(archive_buttons))
                    .child(div().px_3().pb_2().text_xs().text_color(muted).child(format!("共 {count} 項")))
                    .child(list),
            )
            .child(
                v_flex()
                    .id("gfx-right")
                    .flex_1()
                    .min_w_0()
                    .p_4()
                    .gap_3()
                    .overflow_y_scroll()
                    .child(
                        h_flex()
                            .gap_5()
                            .flex_wrap()
                            .child(stepper(
                                "frame",
                                format!("影格 {}/{}", self.frame + 1, self.frames.len().max(1)),
                                |t| {
                                    t.frame = t.frame.saturating_sub(1);
                                    t.rebuild_image();
                                },
                                |t| {
                                    t.frame = (t.frame + 1).min(t.frames.len().saturating_sub(1));
                                    t.rebuild_image();
                                },
                                cx,
                            ))
                            .child(stepper(
                                "pal",
                                format!("調色盤 {}", self.pal),
                                |t| {
                                    t.pal = t.pal.saturating_sub(1);
                                    t.reload_shape();
                                },
                                |t| {
                                    t.pal = (t.pal + 1).min(t.palettes.as_ref().map_or(0, |p| p.len().saturating_sub(1)));
                                    t.reload_shape();
                                },
                                cx,
                            ))
                            .child(stepper(
                                "scale",
                                format!("放大 ×{}", self.scale),
                                |t| {
                                    t.scale = t.scale.saturating_sub(1).max(1);
                                    t.rebuild_image();
                                },
                                |t| {
                                    t.scale = (t.scale + 1).min(12);
                                    t.rebuild_image();
                                },
                                cx,
                            )),
                    )
                    .child(div().text_xs().text_color(muted).child(format!("{}#{}　{}　{}", ARCHIVES[self.arch], self.index, frame_info, self.info)))
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .bg(checker)
                            .min_h(px(120.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(self.image.clone(), |d, im| {
                                let (w, h) = self.frames.get(self.frame).map_or((1, 1), |f| (f.width, f.height));
                                d.child(img(im).w(px((w * self.scale) as f32)).h(px((h * self.scale) as f32)))
                            }),
                    )
                    .child(div().h_px().bg(border))
                    .child(div().font_weight(FontWeight::BOLD).child("字型預覽：原版點陣字 + 漢字 TrueType"))
                    .child(Textarea::new(&self.text_state).h(px(96.)))
                    .child(
                        h_flex()
                            .gap_5()
                            .flex_wrap()
                            .items_center()
                            .child(stepper(
                                "cjk",
                                format!("漢字 {}px", self.cjk_px as u32),
                                |t| t.cjk_px = (t.cjk_px - 1.0).max(8.0),
                                |t| t.cjk_px = (t.cjk_px + 1.0).min(48.0),
                                cx,
                            ))
                            .child(stepper(
                                "fontno",
                                format!("原版字型 #{}", self.font_no),
                                |t| {
                                    t.font_no = t.font_no.saturating_sub(1);
                                    t.load_font();
                                },
                                |t| {
                                    t.font_no += 1;
                                    t.load_font();
                                },
                                cx,
                            ))
                            .child(Checkbox::new("aa").label("反鋸齒").checked(self.antialias).on_click(cx.listener(|this, v: &bool, _, cx| {
                                this.antialias = *v;
                                this.rebuild_text(cx);
                            })))
                            .child(Checkbox::new("cl").label("拉丁字母也用 TrueType").checked(self.cjk_for_latin).on_click(cx.listener(
                                |this, v: &bool, _, cx| {
                                    this.cjk_for_latin = *v;
                                    this.rebuild_text(cx);
                                },
                            ))),
                    )
                    .child(div().text_xs().text_color(muted).child(self.text_info.clone()))
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .bg(rgb(0x28282b))
                            .when_some(self.text_image.clone(), |d, im| {
                                // 以文字影像原尺寸顯示（make_image 已放大 3 倍）。
                                let (w, h) = (im.size(0).width.0 as f32, im.size(0).height.0 as f32);
                                d.child(img(im).w(px(w)).h(px(h)))
                            }),
                    ),
            )
    }
}
