//! 世界地圖渲染：地形（平面圖磚）→ 物件（依 Exult 的 3D 相依規則排序後由後往前畫）。
//!
//! 螢幕座標：物件錨點 = `(tx*8 + 7 - 4*lift, ty*8 + 7 - 4*lift)`，影格以錨點為基準貼上，
//! 因此高度（lift）會讓物件往左上偏移，形成原作的斜 45° 視覺。

use crate::map::{wrap, FixedObject, ObjKind, ShapeInfos, WorldMap, PATH_MARK_SHAPE, SPAN, TILES_PER_SIDE};
use crate::palette::Palette;
use crate::shape::{parse_shape, Frame, TRANSPARENT};
use crate::{flex::Flex, font::Canvas};
use std::collections::HashMap;

pub struct MapRenderer {
    shapes: Vec<Vec<Frame>>,
    pub infos: ShapeInfos,
    pub palette: Palette,
    xforms: Vec<[u8; 256]>,
    /// `SPRITES.VGA`（畫面特效）。
    sprites: Vec<Vec<Frame>>,
    /// 每個外形原本有幾格（不含反射補出來的）。
    counts: Vec<u8>,
    /// 動畫時間（0.1 秒一格）；0 = 靜止畫面。
    pub phase: u32,
    /// 上次畫出的畫面裡有沒有會動的東西（水、火、動畫物件）。
    live: std::cell::Cell<bool>,
    /// 平滑捲動時主角不跟著畫面移動：`(tx, ty, dx, dy)` 是主角所在的格子與多畫的像素位移。
    pub slide: std::cell::Cell<Option<(u16, u16, i32, i32)>>,
    /// 剛挨打、要描紅邊的人所在的格子。
    pub outlined: std::cell::RefCell<Vec<(u16, u16, Edge)>>,
    /// 各種邊色在調色盤裡的編號。
    edges: [u8; 6],
    /// 這一格改用的整套調色盤（受傷閃紅）。
    pub instead: std::cell::RefCell<Option<Palette>>,
    /// 要不要順便產生每像素高度圖（光影原型用；預設不產生）。
    pub want_height: std::cell::Cell<bool>,
    /// 上一次 [`Self::render_with`] 的高度圖：每像素「離地多少像素」，與畫面同大。
    pub height: std::cell::RefCell<Vec<u8>>,
    /// 只畫哪一部分（3D 模式：地面用貼圖，立起來的東西另外當立牌）。
    pub part: std::cell::Cell<Part>,
}

/// [`MapRenderer::part`]。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Part {
    /// 全部。
    #[default]
    All,
    /// 只畫地形與貼地的東西（地毯、地板、血跡…），立起來的物件不畫。
    Ground,
}

/// 3D 模式的立牌：一個立著的物件，腳底在地面上的 `(x, y)`、離地 `z` 像素，圖已換成 RGBA。
pub struct Billboard {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub width: u32,
    pub height: u32,
    /// 腳底（錨點）在圖內的位置。
    pub xleft: i32,
    pub yabove: i32,
    pub rgba: Vec<u8>,
    /// 外形整個落在它佔的長方體（寬、深、高，世界像素）的斜投影裡（牆、屋頂、方塊）：
    /// 3D 時畫成真正的盒子，圖貼在頂面與南、東兩面。
    pub solid: Option<(f32, f32, f32, u8)>,
}

/// 物件畫上去時順便寫高度圖：`base` 是整個物件的離地高度（lift × 4），`rise` 是從腳底到頂端再升的像素，
/// `bottom` 是影格最下面那一列的螢幕列，`rows` 是影格高度。
struct Depth<'a> {
    buf: &'a mut [u8],
    base: i32,
    rise: i32,
    bottom: i32,
    rows: i32,
}

/// 輪轉的調色盤區段（Exult `rotatecolours`）：水、岩漿、火光、魔法。
const CYCLES: [(u8, u8); 6] = [(0xfc, 3), (0xf8, 4), (0xf4, 4), (0xf0, 4), (0xe8, 8), (0xe0, 8)];

/// 第 `step` 步時，索引 `i` 要用原調色盤的哪一色。
pub fn cycled(i: u8, step: u32) -> u8 {
    CYCLES.iter().find(|&&(first, n)| i >= first && i - first < n).map_or(i, |&(first, n)| {
        let n = u32::from(n);
        first + ((u32::from(i - first) + n - step % n) % n) as u8
    })
}

/// 動畫外形在時間 `phase` 要畫第幾格。`(每輪格數, 每格幾個 0.1 秒)`；預設是整組輪播。
/// 例外取自 Exult `shape_info.txt`（只有蛇島的氣泡和大鐘）。
fn animated_frame(shape: u16, frame: u8, count: u8, phase: u32) -> u8 {
    let (cycle, delay) = match (shape, count) {
        (335, _) => (6, 1),
        (695, _) => (6, 4),
        _ => (count, 1),
    };
    let (turned, f) = (frame & 32, frame & 31);
    if count < 2 || cycle == 0 || f >= count {
        return frame;
    }
    let first = f - f % cycle;
    let len = cycle.min(count - first);
    turned | (first + ((u32::from(f - first) + phase / delay) % u32::from(len)) as u8)
}

#[derive(Debug, Clone, Copy)]
pub struct View {
    /// 左上角 tile 座標與大小（tile 數）。
    pub tx: i32,
    pub ty: i32,
    pub w: i32,
    pub h: i32,
    /// 只畫 lift 小於此值的物件（用來隱藏屋頂；255 = 全部）。
    pub lift_cutoff: u8,
    /// 顯示的物件層（[`ObjKind::bit`] 的位元遮罩；[`crate::map::ALL_LAYERS`] 為全部）。
    pub layers: u8,
}

#[derive(Clone, Copy)]
struct Placed {
    obj: FixedObject,
    /// 螢幕矩形（世界像素座標）。
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    // 排序用的 tile 範圍。
    xleft: i32,
    xright: i32,
    yfar: i32,
    ynear: i32,
    zbot: i32,
    ztop: i32,
    zs: i32,
    occludes: bool,
}

fn cmp_ranges(f1: i32, t1: i32, f2: i32, t2: i32) -> (i32, bool) {
    if t1 < f2 {
        (-1, false)
    } else if t2 < f1 {
        (1, false)
    } else if f1 < f2 {
        (-1, true)
    } else if f1 > f2 || t1 < t2 {
        (1, true)
    } else if t1 > t2 {
        (-1, true)
    } else {
        (0, true)
    }
}

/// 對應 Exult `Game_object::compare`：1 = a 應晚於 b 繪製，-1 = 較早，0 = 無所謂。
fn compare(a: &Placed, b: &Placed) -> i32 {
    if a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0 {
        return 0;
    }
    let (xcmp, xover) = cmp_ranges(a.xleft, a.xright, b.xleft, b.xright);
    let (ycmp, yover) = cmp_ranges(a.yfar, a.ynear, b.yfar, b.ynear);
    let (zcmp, zover) = cmp_ranges(a.zbot, a.ztop, b.zbot, b.ztop);
    if xcmp == 0 && ycmp == 0 && zcmp == 0 {
        let (aw, ah, bw, bh) = (a.x1 - a.x0, a.y1 - a.y0, b.x1 - b.x0, b.y1 - b.y0);
        return if aw < bw && ah < bh {
            -1
        } else if aw > bw && ah > bh {
            1
        } else {
            0
        };
    }
    if xover && yover && zover {
        if a.zs == 0 {
            return if b.zs == 0 { 0 } else { -1 };
        } else if b.zs == 0 {
            return 1;
        }
        if a.obj.tz == b.obj.tz && a.zs - b.zs > 1 {
            return 1;
        }
    }
    if xcmp >= 0 && ycmp >= 0 && zcmp >= 0 {
        return 1;
    }
    if xcmp <= 0 && ycmp <= 0 && zcmp <= 0 {
        return -1;
    }
    if yover {
        if xover {
            return zcmp;
        } else if zover || zcmp == 0 || xcmp == zcmp {
            return xcmp;
        } else if a.ztop / 5 < b.zbot / 5 && b.occludes {
            return -1;
        } else if b.ztop / 5 < a.zbot / 5 && a.occludes {
            return 1;
        }
        return 0;
    } else if xover {
        if zover || zcmp == 0 {
            return ycmp;
        }
        return if ycmp == zcmp { ycmp } else { 0 };
    }
    if xcmp == -1 {
        if ycmp == -1 {
            return if zover || zcmp <= 0 { -1 } else { 0 };
        }
    } else if ycmp == 1 {
        if zover || zcmp >= 0 {
            return 1;
        } else if a.ztop / 5 < b.zbot / 5 {
            return -1;
        }
        return 0;
    }
    0
}

/// 哪個要後畫：回傳 `(後畫, 先畫)`，無所謂時 `None`。[`compare`] 兩個方向的答案不一定相反，
/// Exult 固定拿「後加入的物件」去比先加入的：地景先載入，接著可移動物件，最後是角色。
fn order((i, a): (usize, &Placed), (j, b): (usize, &Placed)) -> Option<(usize, usize)> {
    let rank = |p: &Placed| match p.obj.kind {
        ObjKind::Fixed => 0,
        ObjKind::Loose => 1,
        ObjKind::Npc => 2,
    };
    let ((i, a), (j, b)) = if rank(b) > rank(a) { ((j, b), (i, a)) } else { ((i, a), (j, b)) };
    match compare(a, b) {
        1 => Some((i, j)),
        -1 => Some((j, i)),
        _ => None,
    }
}

impl MapRenderer {
    pub fn new(shapes_vga: &Flex, infos: ShapeInfos, palette: Palette) -> Self {
        let mut counts = Vec::new();
        let shapes = (0..shapes_vga.len().min(1024))
            .map(|i| {
                let mut v: Vec<Frame> = shapes_vga.get(i).and_then(|r| parse_shape(r).ok()).unwrap_or_default();
                counts.push(v.len().min(32) as u8);
                // 影格編號的 bit 5 = 把 (編號 & 31) 的影格沿 NW–SE 對角線反射（Exult 的作法）。
                // 角色只存了南北兩組，西、東朝向就靠這個反射補出來。
                if i >= 0x96 && !v.is_empty() && v.len() <= 32 {
                    v.resize(32, Frame { width: 0, height: 0, xleft: 0, yabove: 0, pixels: vec![], flat: false });
                    let refl: Vec<Frame> = v.iter().map(transpose).collect();
                    v.extend(refl);
                }
                v
            })
            .collect();
        let edges = Edge::ALL.map(|e| palette.nearest(e.rgb()));
        Self {
            edges,
            shapes,
            infos,
            palette,
            xforms: Vec::new(),
            sprites: Vec::new(),
            counts,
            phase: 0,
            live: Default::default(),
            slide: Default::default(),
            outlined: Default::default(),
            instead: Default::default(),
            want_height: Default::default(),
            part: Default::default(),
            height: Default::default(),
        }
    }

    /// 載入半透明混色表（`XFORM.TBL`：每筆 256 bytes，把底下的顏色索引換成混色後的索引）。
    pub fn set_xforms(&mut self, xform_tbl: &Flex) {
        self.xforms = (0..xform_tbl.len().min(64)).filter_map(|i| xform_tbl.get(i).and_then(|r| r.try_into().ok())).collect();
    }

    /// 載入畫面特效的影格（`SPRITES.VGA`）。
    pub fn set_sprites(&mut self, flex: &Flex) {
        self.sprites = (0..flex.len()).map(|i| flex.get(i).and_then(|r| parse_shape(r).ok()).unwrap_or_default()).collect();
    }

    /// 特效第 0 格的熱點（相對左上角）。
    pub fn sprite_origin(&self, num: u16) -> Option<(i32, i32)> {
        self.sprites.get(num as usize).and_then(|f| f.first()).map(|f| (f.xleft, f.yabove))
    }

    /// 特效放到四分之一時那一格的寬度（像素）；Exult 用它決定爆炸範圍。
    pub fn sprite_width(&self, num: u16) -> i32 {
        self.sprites.get(num as usize).and_then(|f| f.get(f.len() / 4)).map_or(0, |f| f.width as i32)
    }

    /// 某個物件外形有幾格。
    pub fn shape_frames(&self, num: u16) -> usize {
        self.counts.get(num as usize).map_or(0, |&n| n as usize)
    }

    /// 某個特效有幾格。
    pub fn sprite_frames(&self, num: u16) -> i64 {
        self.sprites.get(num as usize).map_or(0, |f| f.len() as i64)
    }

    /// 半透明 shape 裡要混色的像素值：回傳它用的混色表。
    fn xform_of(&self, shape: u16, pixel: u16) -> Option<&[u8; 256]> {
        let k = 0xfeu16.checked_sub(pixel)? as usize;
        self.xforms.get(k).filter(|_| self.infos.get(shape).translucent)
    }

    /// 該 shape 是否有可畫的（非空）影格。
    pub fn has_frame(&self, shape: u16, frame: u8) -> bool {
        self.frame(shape, frame).is_some_and(|f| !f.is_empty())
    }

    /// 物件在世界像素座標裡的外框 `(x0, y0, x1, y1)`（用來做滑鼠點選）。
    pub fn object_bounds(&self, o: &FixedObject) -> Option<(i32, i32, i32, i32)> {
        self.place(*o, (0, 0)).map(|p| (p.x0, p.y0, p.x1, p.y1))
    }

    /// 世界像素 `(wx, wy)` 是否落在物件的不透明像素上（滑鼠點選用）。
    pub fn object_hit(&self, o: &FixedObject, wx: i32, wy: i32) -> bool {
        if o.shape == PATH_MARK_SHAPE {
            return false;
        }
        let Some(f) = self.frame(o.shape, o.frame) else { return false };
        let lft = 4 * o.tz as i32;
        // 游標座標可能在接縫的另一邊：差值折回一圈之內。
        let round = SPAN * 8;
        let (x, y) = ((wx - (o.tx as i32 * 8 + 7 - lft - f.xleft)).rem_euclid(round), (wy - (o.ty as i32 * 8 + 7 - lft - f.yabove)).rem_euclid(round));
        x >= 0
            && y >= 0
            && (x as u32) < f.width
            && (y as u32) < f.height
            && f.pixels.get(y as usize * f.width as usize + x as usize).is_some_and(|&p| p != TRANSPARENT && self.xform_of(o.shape, p).is_none())
    }

    fn frame(&self, shape: u16, frame: u8) -> Option<&Frame> {
        let f = self.shapes.get(shape as usize)?;
        // 平面圖磚只用低 5 位元當影格編號。
        let idx = if shape < 0x96 { (frame & 31) as usize } else { frame as usize };
        f.get(idx)
    }

    /// 地形格要畫的平面圖磚。
    ///
    /// 與 Exult 相同：地形資料裡的 RLE（非平面）shape 不會被當成地形畫出，
    /// 改用同 chunk 內鄰近的平面圖磚填底（略過循環調色的 void 圖磚 12:0），
    /// 找不到鄰居時取 chunk 內第一個平面圖磚。
    fn terrain_flat(&self, map: &WorldMap, tx: usize, ty: usize) -> Option<&Frame> {
        let flat_at = |x: usize, y: usize| -> Option<&Frame> {
            let t = map.tile(x, y)?;
            self.frame(t.shape, t.frame).filter(|f| f.flat)
        };
        if let Some(f) = flat_at(tx, ty) {
            return Some(f);
        }
        // 與 Exult 一樣只在目前這格是 RLE shape 時才找替代（空 shape 不補）。
        let t = map.tile(tx, ty)?;
        if !self.frame(t.shape, t.frame).is_some_and(|f| !f.flat) {
            return None;
        }
        let (cx, cy) = (tx / 16 * 16, ty / 16 * 16);
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (x, y) = (tx as i32 + dx, ty as i32 + dy);
                if x < cx as i32 || x >= cx as i32 + 16 || y < cy as i32 || y >= cy as i32 + 16 {
                    continue;
                }
                let Some(n) = map.tile(x as usize, y as usize) else { continue };
                if n.shape == 12 && n.frame == 0 {
                    continue;
                }
                if let Some(f) = flat_at(x as usize, y as usize) {
                    return Some(f);
                }
            }
        }
        (0..256).find_map(|i| flat_at(cx + i % 16, cy + i / 16))
    }

    /// `shift`：畫在平移幾格的位置（跨接縫時）。
    fn place(&self, o: FixedObject, shift: (i32, i32)) -> Option<Placed> {
        // 船本體只是記範圍用的，看不到的是它的零件。
        if self.infos.get(o.shape).class == crate::barge::CLASS || o.shape == PATH_MARK_SHAPE {
            return None;
        }
        let f = self.frame(o.shape, o.frame)?;
        let lft = 4 * o.tz as i32;
        let (tx, ty, tz) = (o.tx as i32 + shift.0, o.ty as i32 + shift.1, o.tz as i32);
        let (ax, ay) = (tx * 8 + 7 - lft, ty * 8 + 7 - lft);
        let (x0, y0) = (ax - f.xleft, ay - f.yabove);
        let (xs, ys, zs) = self.infos.dims(o.shape, o.frame);
        Some(Placed {
            obj: o,
            x0,
            y0,
            x1: x0 + f.width as i32,
            y1: y0 + f.height as i32,
            xleft: tx - xs + 1,
            xright: tx,
            yfar: ty - ys + 1,
            ynear: ty,
            zbot: if zs == 0 { tz - 1 } else { tz },
            ztop: tz + zs - 1,
            zs,
            occludes: self.infos.get(o.shape).occludes,
        })
    }

    /// `under` 是目前畫面的調色盤索引（[`TRANSPARENT`] = 還沒畫過）。
    fn blit(&self, under: &mut [u16], size: (u32, u32), shape: u16, f: &Frame, at: (i32, i32), depth: Option<Depth>) {
        self.paint(under, size, f, at, |p| self.xform_of(shape, p), depth);
    }

    fn paint<'a>(&self, under: &mut [u16], (w, h): (u32, u32), f: &Frame, (x0, y0): (i32, i32), blend: impl Fn(u16) -> Option<&'a [u8; 256]>, mut depth: Option<Depth>) {
        for (i, &p) in f.pixels.iter().enumerate() {
            if p == TRANSPARENT {
                continue;
            }
            let (x, y) = (x0 + (i as u32 % f.width) as i32, y0 + (i as u32 / f.width) as i32);
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                continue;
            }
            let at = (y as u32 * w + x as u32) as usize;
            match blend(p) {
                Some(t) if under[at] != TRANSPARENT => under[at] = t[under[at] as usize] as u16,
                Some(_) => {}
                None => {
                    under[at] = p;
                    if let Some(d) = depth.as_mut() {
                        let above = (d.bottom - y).max(0);
                        d.buf[at] = (d.base + d.rise * above / (d.rows - 1).max(1)).clamp(0, 255) as u8;
                    }
                }
            }
        }
    }

    /// 渲染 `view` 範圍；回傳 `view.w*8 × view.h*8` 像素。
    pub fn render(&self, map: &WorldMap, view: View) -> Canvas {
        self.render_with(map, view, &[])
    }

    /// 同 [`Self::render`]，最後再蓋上畫面特效。
    pub fn render_with(&self, map: &WorldMap, view: View, effects: &[crate::effects::Sprite]) -> Canvas {
        let (w, h) = ((view.w * 8).max(1) as u32, (view.h * 8).max(1) as u32);
        let mut under = vec![TRANSPARENT; (w * h) as usize];
        let mut height = self.want_height.get().then(|| vec![0u8; (w * h) as usize]);
        let (ox, oy) = (view.tx * 8, view.ty * 8);

        // 1. 地形。
        let terrain_on = view.layers & crate::map::TERRAIN_LAYER != 0;
        for ty in view.ty..view.ty + view.h {
            if !terrain_on {
                break;
            }
            for tx in view.tx..view.tx + view.w {
                let (x, y) = (usize::from(wrap(tx)), usize::from(wrap(ty)));
                if let Some(f) = self.terrain_flat(map, x, y) {
                    let shape = map.tile(x, y).map_or(0, |t| t.shape);
                    self.blit(&mut under, (w, h), shape, f, (tx * 8 - ox, ty * 8 - oy), None);
                }
            }
        }

        // 2. 收集可能進入畫面的物件（chunk 範圍外擴 3 個 chunk 以涵蓋高物件與 lift 位移）。
        let chunks = |from: i32, size: i32| (from.div_euclid(16) - 3)..=((from + size).div_euclid(16) + 3);
        let (cx0, cx1) = chunks(view.tx, view.w).into_inner();
        let (cy0, cy1) = chunks(view.ty, view.h).into_inner();
        let mut objs: Vec<Placed> = Vec::new();
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                // 超出地圖的 chunk 是對面那一塊，畫的時候整塊平移過來。
                let shift = (cx.div_euclid(192) * SPAN, cy.div_euclid(192) * SPAN);
                for &o in &map.objects[(cy.rem_euclid(192) * 192 + cx.rem_euclid(192)) as usize] {
                    if o.tz >= view.lift_cutoff || o.kind.bit() & view.layers == 0 {
                        continue;
                    }
                    if let Some(p) = self.place(o, shift) {
                        if p.x1 > ox && p.x0 < ox + w as i32 && p.y1 > oy && p.y0 < oy + h as i32 && !(self.part.get() == Part::Ground && p.zs > 0 && !self.lies_flat(&p.obj)) {
                            objs.push(p);
                        }
                    }
                }
            }
        }
        objs.sort_by_key(|p| (p.ynear, p.xright, p.obj.tz));

        // 3. 相依關係：以 64px 格子做空間分桶，只比較螢幕上重疊的物件。
        const CELL: i32 = 64;
        let mut buckets: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, p) in objs.iter().enumerate() {
            for cy in p.y0.div_euclid(CELL)..=(p.y1 - 1).div_euclid(CELL) {
                for cx in p.x0.div_euclid(CELL)..=(p.x1 - 1).div_euclid(CELL) {
                    buckets.entry((cx, cy)).or_default().push(i);
                }
            }
        }
        let mut deps: Vec<Vec<usize>> = vec![Vec::new(); objs.len()];
        let mut seen = vec![usize::MAX; objs.len()];
        for i in 0..objs.len() {
            let p = &objs[i];
            for cy in p.y0.div_euclid(CELL)..=(p.y1 - 1).div_euclid(CELL) {
                for cx in p.x0.div_euclid(CELL)..=(p.x1 - 1).div_euclid(CELL) {
                    for &j in &buckets[&(cx, cy)] {
                        if j <= i || seen[j] == i {
                            continue;
                        }
                        seen[j] = i;
                        if let Some((after, before)) = order((i, &objs[i]), (j, &objs[j])) {
                            deps[after].push(before);
                        }
                    }
                }
            }
        }

        // 4. 先畫相依物件再畫自己（迭代 DFS；state 0=未訪、1=展開中、2=已畫）。
        let mut moving = false;
        let mut state = vec![0u8; objs.len()];
        let mut stack: Vec<(usize, usize)> = Vec::new();
        for start in 0..objs.len() {
            if state[start] != 0 {
                continue;
            }
            state[start] = 1;
            stack.push((start, 0));
            while let Some(&mut (i, ref mut next)) = stack.last_mut() {
                if let Some(&d) = deps[i].get(*next) {
                    *next += 1;
                    if state[d] == 0 {
                        state[d] = 1;
                        stack.push((d, 0));
                    }
                } else {
                    stack.pop();
                    state[i] = 2;
                    let o = objs[i].obj;
                    let mut frame = o.frame;
                    let count = self.counts.get(o.shape as usize).copied().unwrap_or(0);
                    // 人物的影格是姿勢和走路，不照動畫旗標輪播。
                    if count > 1 && o.kind != ObjKind::Npc && self.infos.get(o.shape).animated {
                        moving = true;
                        if self.phase != 0 {
                            frame = animated_frame(o.shape, o.frame, count, self.phase);
                        }
                    }
                    if let Some(f) = self.frame(o.shape, frame) {
                        let lft = 4 * o.tz as i32;
                        let mut at = (objs[i].xright * 8 + 7 - lft - f.xleft - ox, objs[i].ynear * 8 + 7 - lft - f.yabove - oy);
                        if let Some((_, _, dx, dy)) = self.slide.get().filter(|s| o.kind == ObjKind::Npc && (s.0, s.1) == (o.tx, o.ty) || map.rides(&o)) {
                            at = (at.0 + dx, at.1 + dy);
                        }
                        let edge = (o.kind == ObjKind::Npc).then(|| self.outlined.borrow().iter().find(|e| (e.0, e.1) == (o.tx, o.ty)).map(|e| self.edges[e.2 as usize])).flatten();
                        let edged = edge.map(|color| outline(f, color));
                        let f = edged.as_ref().unwrap_or(f);
                        if o.kind == ObjKind::Npc && o.quality == 1 {
                            // 隱形的隊員：隔一點畫一點。
                            let pixels = f
                                .pixels
                                .iter()
                                .enumerate()
                                .map(|(i, &p)| if (i as u32 % f.width + i as u32 / f.width).is_multiple_of(2) || edge.is_some_and(|c| p == u16::from(c)) { p } else { TRANSPARENT })
                                .collect();
                            let depth = height.as_deref_mut().map(|buf| Depth { buf, base: lft, rise: 4 * objs[i].zs.max(0), bottom: at.1 + f.height as i32 - 1, rows: f.height as i32 });
                            self.blit(&mut under, (w, h), o.shape, &Frame { pixels, ..f.clone() }, at, depth);
                        } else {
                            let depth = height.as_deref_mut().map(|buf| Depth { buf, base: lft, rise: 4 * objs[i].zs.max(0), bottom: at.1 + f.height as i32 - 1, rows: f.height as i32 });
                            self.blit(&mut under, (w, h), o.shape, f, at, depth);
                        }
                    }
                }
            }
        }
        for s in effects {
            let found = if s.shape { u8::try_from(s.frame).ok().and_then(|n| self.frame(s.num, n)) } else { self.sprites.get(s.num as usize).and_then(|v| v.get(s.frame.max(0) as usize)) };
            let Some(f) = found else { continue };
            let (px, py) = s.pixel();
            // 換到畫面中心旁邊的那一份。
            let beside = |p: i32, anchor: i32| anchor + (p - anchor + SPAN * 4).rem_euclid(SPAN * 8) - SPAN * 4;
            let (px, py) = (beside(px, ox + w as i32 / 2), beside(py, oy + h as i32 / 2));
            // 特效的半透明像素一律混色（Exult 同樣如此）。
            let at = (px - f.xleft - ox, py - f.yabove - oy);
            if s.shape {
                self.blit(&mut under, (w, h), s.num, f, at, None);
            } else {
                self.paint(&mut under, (w, h), f, at, |p| self.xforms.get(0xfeu16.wrapping_sub(p) as usize).filter(|_| p <= 0xfe), None);
            }
        }
        let mut canvas = Canvas { width: w, height: h, rgba: vec![0; (w * h * 4) as usize] };
        let instead = self.instead.borrow();
        let palette = instead.as_ref().unwrap_or(&self.palette);
        for (px, &p) in canvas.rgba.as_chunks_mut::<4>().0.iter_mut().zip(&under) {
            if p != TRANSPARENT {
                moving |= (0xe0..=0xfe).contains(&p);
                let [r, g, b] = palette.rgb(cycled(p as u8, self.phase / 2));
                *px = [r, g, b, 255];
            }
        }
        self.live.set(moving);
        if let Some(hb) = height {
            *self.height.borrow_mut() = hb;
        }
        canvas
    }

    /// 3D 模式：又矮又寬的東西（床、長椅、矮桌）整個畫在地上，立起來的話它的頂面會變成一片牆、穿出屋外。
    fn lies_flat(&self, o: &FixedObject) -> bool {
        let (xs, ys, zs) = self.infos.dims(o.shape, o.frame);
        o.kind != ObjKind::Npc && zs <= 3 && xs * ys >= 3
    }

    /// 3D 模式用：`view` 範圍內所有立起來的物件（高度大於 0），換成立牌。座標是世界像素（一格 8 像素）。
    pub fn upright(&self, map: &WorldMap, view: View) -> Vec<Billboard> {
        let (ox, oy) = (view.tx * 8 - 24, view.ty * 8 - 24);
        let (rx, ry) = (ox + view.w * 8 + 48, oy + view.h * 8 + 48);
        let chunks = |from: i32, size: i32| (from.div_euclid(16) - 3)..=((from + size).div_euclid(16) + 3);
        let mut out = Vec::new();
        for cy in chunks(view.ty, view.h) {
            for cx in chunks(view.tx, view.w) {
                let shift = (cx.div_euclid(192) * SPAN, cy.div_euclid(192) * SPAN);
                for &o in &map.objects[(cy.rem_euclid(192) * 192 + cx.rem_euclid(192)) as usize] {
                    if o.tz >= view.lift_cutoff || o.kind.bit() & view.layers == 0 {
                        continue;
                    }
                    let Some(p) = self.place(o, shift) else { continue };
                    if p.zs <= 0 || self.lies_flat(&o) {
                        continue;
                    }
                    let (hx, hy) = (p.xright * 8 + 7, p.ynear * 8 + 7);
                    if hx < ox || hx > rx || hy < oy || hy > ry + 64 {
                        continue;
                    }
                    let mut frame = o.frame;
                    let count = self.counts.get(o.shape as usize).copied().unwrap_or(0);
                    if count > 1 && o.kind != ObjKind::Npc && self.infos.get(o.shape).animated && self.phase != 0 {
                        frame = animated_frame(o.shape, o.frame, count, self.phase);
                    }
                    let Some(f) = self.frame(o.shape, frame) else { continue };
                    let mut rgba = vec![0u8; (f.width * f.height * 4) as usize];
                    for (px, &c) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(&f.pixels) {
                        if c != TRANSPARENT {
                            let [r, g, b] = self.palette.rgb(cycled(c as u8, self.phase / 2));
                            *px = [r, g, b, 255];
                        }
                    }
                    // 長方體的斜投影：點 (x, y, z)（相對腳底右下角）落在 (x - z, y - z)。
                    // 每個不透明像素可能是頂面、南面或東面上的點；找最少的面蓋住 97% 以上的像素。
                    let (bw, bd, bh) = (((p.xright - p.xleft + 1) * 8 - 1) as f32, ((p.ynear - p.yfar + 1) * 8 - 1) as f32, (4 * p.zs) as f32);
                    let within = |v: f32, lo: f32, hi: f32| v >= lo - 1.0 && v <= hi + 1.0;
                    // 每個影格格子可能落在哪些面上；`opaque` 的才算被圖佔住。
                    let cells: Vec<(u8, bool)> = f
                        .pixels
                        .iter()
                        .enumerate()
                        .map(|(i, &c)| {
                            let (dx, dy) = ((i as u32 % f.width) as f32 - f.xleft as f32, (i as u32 / f.width) as f32 - f.yabove as f32);
                            let mut m = 0u8;
                            if within(dx + bh, -bw, 0.0) && within(dy + bh, -bd, 0.0) {
                                m |= 1; // 頂面
                            }
                            if within(-dy, 0.0, bh) && within(dx - dy, -bw, 0.0) {
                                m |= 2; // 南面
                            }
                            if within(-dx, 0.0, bh) && within(dy - dx, -bd, 0.0) {
                                m |= 4; // 東面
                            }
                            (m, c != TRANSPARENT)
                        })
                        .collect();
                    let opaque = cells.iter().filter(|c| c.1).count();
                    // 蓋住 97% 以上的像素，而且圖要把這些面的投影區填得夠滿（門、窗板這種薄片不會被當成整個盒子）。
                    let fits = |mask: u8| {
                        let covered = cells.iter().filter(|c| c.1 && c.0 & mask != 0).count();
                        let area = cells.iter().filter(|c| c.0 & mask != 0).count();
                        covered * 100 >= opaque * 97 && covered * 100 >= area * 55
                    };
                    let mask = [1u8, 2, 4, 3, 5, 6, 7].into_iter().find(|&m| fits(m));
                    let solid = mask.filter(|_| o.kind != ObjKind::Npc && opaque > 0).map(|m| (bw, bd, bh, m));
                    out.push(Billboard { x: hx as f32, y: hy as f32, z: 4.0 * o.tz as f32, width: f.width, height: f.height, xleft: f.xleft, yabove: f.yabove, rgba, solid });
                }
            }
        }
        out
    }

    /// 上次畫出的畫面需不需要跟著時間重畫。
    pub fn live(&self) -> bool {
        self.live.get()
    }

    /// 全圖縮圖：每個 tile 1 像素（取該圖磚的平均色），用來找座標。
    pub fn overview(&self, map: &WorldMap) -> Canvas {
        let n = TILES_PER_SIDE as u32;
        let mut mean: HashMap<(u16, u8), [u8; 3]> = HashMap::new();
        let mut canvas = Canvas { width: n, height: n, rgba: vec![255; (n * n * 4) as usize] };
        for ty in 0..TILES_PER_SIDE {
            for tx in 0..TILES_PER_SIDE {
                let Some(t) = map.tile(tx, ty) else { continue };
                let c = *mean.entry((t.shape, t.frame)).or_insert_with(|| {
                    let Some(f) = self.frame(t.shape, t.frame) else { return [0, 0, 0] };
                    let (mut s, mut k) = ([0u32; 3], 0u32);
                    for &p in f.pixels.iter().filter(|&&p| p != TRANSPARENT) {
                        let rgb = self.palette.rgb(p as u8);
                        (0..3).for_each(|i| s[i] += rgb[i] as u32);
                        k += 1;
                    }
                    let k = k.max(1);
                    [(s[0] / k) as u8, (s[1] / k) as u8, (s[2] / k) as u8]
                });
                canvas.rgba[(ty * TILES_PER_SIDE + tx) * 4..][..3].copy_from_slice(&c);
            }
        }
        canvas
    }
}

/// 人物描邊的種類（Exult `Pixel_colors`）；同時有幾種時排前面的優先。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Hit,
    Charmed,
    Paralyzed,
    Protected,
    Cursed,
    Poisoned,
}

impl Edge {
    const ALL: [Edge; 6] = [Edge::Hit, Edge::Charmed, Edge::Paralyzed, Edge::Protected, Edge::Cursed, Edge::Poisoned];

    /// Exult 的 6 位元顏色換成 8 位元。
    fn rgb(self) -> [u8; 3] {
        let six = match self {
            Edge::Hit => [63, 4, 4],
            Edge::Charmed => [30, 40, 63],
            Edge::Paralyzed => [49, 27, 49],
            Edge::Protected => [62, 62, 55],
            Edge::Cursed => [62, 62, 5],
            Edge::Poisoned => [4, 63, 4],
        };
        six.map(|v: u32| (v * 255 / 63) as u8)
    }
}

/// Exult `paint_rle_outline`：每一段的兩端，以及最上、最下一列，改成 `color`。
fn outline(f: &Frame, color: u8) -> Frame {
    let w = f.width as usize;
    let mut out = f.clone();
    if w == 0 || f.pixels.len() != w * f.height as usize {
        return out;
    }
    let solid = |y: usize| f.pixels[y * w..(y + 1) * w].iter().any(|&p| p != TRANSPARENT);
    let rows = f.height as usize;
    let (first, last) = ((0..rows).find(|&y| solid(y)), (0..rows).rev().find(|&y| solid(y)));
    for (i, p) in out.pixels.iter_mut().enumerate() {
        if *p == TRANSPARENT {
            continue;
        }
        let (x, y) = (i % w, i / w);
        let open = |at: usize| f.pixels[at] == TRANSPARENT;
        if Some(y) == first || Some(y) == last || x == 0 || x + 1 == w || open(i - 1) || open(i + 1) {
            *p = color.into();
        }
    }
    out
}

/// 沿 NW–SE 對角線反射影格（x、y 互換，錨點也互換）。
fn transpose(f: &Frame) -> Frame {
    let (w, h) = (f.width as usize, f.height as usize);
    let mut pixels = vec![TRANSPARENT; w * h];
    if f.pixels.len() == w * h {
        for y in 0..h {
            for x in 0..w {
                pixels[x * h + y] = f.pixels[y * w + x];
            }
        }
    }
    Frame { width: f.height, height: f.width, xleft: f.yabove, yabove: f.xleft, pixels, flat: false }
}

#[cfg(test)]
mod order_tests {
    use super::*;

    #[test]
    fn outlines_recolor_the_ends_of_every_run() {
        let t = TRANSPARENT;
        let mut pixels = vec![5; 5 * 4];
        pixels[5 + 4] = t;
        let f = Frame { width: 5, height: 4, xleft: 0, yabove: 0, pixels, flat: false };
        let o = outline(&f, 9).pixels;
        assert_eq!(o[..5], [9; 5]);
        assert_eq!(o[5..10], [9, 5, 5, 9, t]);
        assert_eq!(o[10..15], [9, 5, 5, 5, 9]);
        assert_eq!(o[15..], [9; 5]);
    }

    fn placed(kind: ObjKind, (x0, x1, y0, y1, z1): (i32, i32, i32, i32, i32)) -> Placed {
        let obj = FixedObject { kind, tx: x1 as u16, ty: y1 as u16, tz: 0, shape: 1, frame: 0, quality: 0, temporary: false };
        Placed { obj, x0: 0, y0: 0, x1: 8, y1: 8, xleft: x0, xright: x1, yfar: y0, ynear: y1, zbot: 0, ztop: z1, zs: z1 + 1, occludes: false }
    }

    #[test]
    fn a_body_lying_against_a_wall_is_drawn_over_it() {
        // 特林西克馬廄的石像鬼屍體：3×4×1，北牆 1×1×5，佔地重疊。
        let wall = placed(ObjKind::Fixed, (10, 10, 20, 20, 4));
        let body = placed(ObjKind::Loose, (10, 12, 19, 22, 0));
        assert_eq!(order((0, &wall), (1, &body)), Some((1, 0)));
        assert_eq!(order((0, &body), (1, &wall)), Some((0, 1)));
    }
}
