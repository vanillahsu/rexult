//! 作弊選單（Exult 的 cheat keys 與 cheat screen 裡常用的幾項），F2 或 Ctrl-H 打開。

use super::*;
use rexult_data::combat::{level_of, set_prop, ASLEEP, CHARMED, CURSED, PARALYZED, POISONED};

/// 布地圖在 `SPRITES.VGA` 的編號（兩套遊戲相同）。
const MAP_SPRITE: u16 = 22;
const GOLD: u16 = 644;
/// Exult 升級只升到第 10 級。
const TOP_LEVEL: i64 = 10;

#[derive(Default)]
pub(super) struct Cheats {
    pub(super) open: bool,
    /// 正在地圖上挑傳送地點。
    pub(super) map: bool,
    pub(super) god: bool,
    /// 搬不動的東西也能拖。
    pub(super) hack_mover: bool,
    /// 不管晝夜都看得清楚。
    pub(super) infravision: bool,
}

/// 世界座標在布地圖上的位置（原圖像素）。
pub(super) fn map_point(si: bool, x: f32, y: f32) -> (f32, f32) {
    if si {
        (x / 16.0 + 18.0, y / 16.0 + 9.4)
    } else {
        (x / 16.05 + 5.0, y / 15.95 + 4.0)
    }
}

/// [`map_point`] 的反向：點在地圖上的哪裡，就是世界的哪一格。
fn map_tile(si: bool, px: f32, py: f32) -> (u16, u16) {
    let (x, y) = if si { ((px - 18.0) * 16.0, (py - 9.4) * 16.0) } else { ((px - 5.0) * 16.05, (py - 4.0) * 15.95) };
    let clamp = |v: f32| v.round().clamp(0.0, 3071.0) as u16;
    (clamp(x), clamp(y))
}

/// 治好一個人：生命、法力、肚子都補滿，解掉中毒等狀態。
fn restore(n: &mut rexult_data::state::Npc) {
    n.props[3] = n.props[3].max(n.props[0]);
    n.props[5] = n.props[5].max(n.props[6]);
    n.props[9] = 30;
    for flag in [ASLEEP, CHARMED, CURSED, PARALYZED, POISONED] {
        n.flags &= !(1 << flag);
    }
}

fn level_up(n: &mut rexult_data::state::Npc) -> bool {
    let level = level_of(n.props[8]);
    if level >= TOP_LEVEL {
        return false;
    }
    set_prop(&mut n.props, 8, 25 * (2 << level));
    true
}

impl GameView {
    pub(super) fn toggle_cheats(&mut self, cx: &mut Context<Self>) {
        let open = !self.cheats.open;
        self.close_all();
        self.cheats.open = open;
        cx.notify();
    }

    /// 無敵：聖者與隊友打不倒，掉的生命馬上補回。
    pub(super) fn apply_god_mode(&mut self) {
        let god = self.cheats.god;
        let Ok(l) = &mut self.data else { return };
        for (i, n) in l.map.npcs.iter_mut().enumerate() {
            n.invulnerable = god && (i == 0 || n.follow);
            if n.invulnerable {
                n.props[3] = n.props[3].max(n.props[0]);
            }
        }
    }

    /// 聖者與在隊上的人。
    fn for_party(&mut self, mut act: impl FnMut(&mut rexult_data::state::Npc)) {
        let Ok(l) = &mut self.data else { return };
        let r = &l.renderer;
        for (i, n) in l.map.npcs.iter_mut().enumerate() {
            if i == 0 || n.follow && !n.unused {
                act(n);
                if !n.out_cold() {
                    n.stand(&|s, f| r.has_frame(s, f));
                }
            }
        }
        l.map.sync_npc_objects();
        self.dirty = true;
    }

    fn give_gold(&mut self) {
        let coins = Item::new(GOLD, stacks::stack_frame(self.is_si, GOLD, 0, 100, false), 100);
        if let Err(coins) = stacks::merge_into(&mut self.inventory, coins, self.is_si, false) {
            self.inventory.push(coins);
        }
    }

    fn cheat(&mut self, key: &str, cx: &mut Context<Self>) {
        let on = |v: bool| if v { "開" } else { "關" };
        match key {
            "1" => {
                self.cheats.god = !self.cheats.god;
                self.apply_god_mode();
                self.status = format!("無敵模式：{}", on(self.cheats.god)).into();
            }
            "2" => {
                self.cheats.hack_mover = !self.cheats.hack_mover;
                self.status = format!("任意搬物：{}", on(self.cheats.hack_mover)).into();
            }
            "3" => {
                self.cheats.infravision = !self.cheats.infravision;
                self.status = format!("夜視：{}", on(self.cheats.infravision)).into();
                self.dirty = true;
            }
            "4" => {
                self.for_party(restore);
                self.status = "全隊已補滿".into();
            }
            "5" => {
                let mut raised = false;
                self.for_party(|n| raised |= level_up(n));
                self.status = if raised { "全隊升了一級" } else { "已經是最高等級" }.into();
            }
            "6" => {
                self.give_gold();
                self.status = "得到 100 枚金幣".into();
            }
            "7" => {
                self.advance_clock(180 - self.clock % 180, cx);
                self.status = format!("時間快轉到 {:02}:{:02}", self.clock / 60, self.clock % 60).into();
                self.dirty = true;
            }
            "8" => {
                self.cheats.open = false;
                self.cheats.map = true;
            }
            _ => return,
        }
        cx.notify();
    }

    /// 選單或地圖開著時的按鍵。
    pub(super) fn cheat_key(&mut self, key: &str, cx: &mut Context<Self>) {
        if matches!(key, "escape" | "f2") {
            self.cheats.open = false;
            self.cheats.map = false;
            cx.notify();
        } else if self.cheats.open {
            self.cheat(key, cx);
        }
    }

    pub(super) fn teleport(&mut self, (x, y): (u16, u16), cx: &mut Context<Self>) {
        self.cheats.map = false;
        // 點到水面或牆裡就找附近能站的地方。
        let (x, y, z) = self.free_spot((x.into(), y.into()), 0, 12).unwrap_or((x, y, 0));
        self.path.clear();
        self.moves.push((None, (x.into(), y.into(), z.into())));
        self.settle_deaths(cx);
        self.status = format!("傳送到 ({x}, {y})").into();
        cx.notify();
    }

    fn cheat_map(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (map, w, h, ..) = self.gump_art.get_sprite(MAP_SPRITE)?;
        let (left, top) = (((self.view_w - w) / 2.0).floor(), ((self.view_h - h) / 2.0).floor());
        let k = self.scale as f32;
        let chart = div().id("cheat-map").absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).cursor_pointer().child(img(map).w(px(w)).h(px(h))).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                let origin = t.view_bounds().origin;
                let (rx, ry) = (f32::from(ev.position.x - origin.x), f32::from(ev.position.y - origin.y));
                let tile = map_tile(t.is_si, (rx - left) / k, (ry - top) / k);
                t.teleport(tile, cx);
            }),
        );
        // 紅點是現在的位置。
        let here = self.avatar().map(|(ax, ay)| {
            let (x, y) = map_point(self.is_si, ax as f32, ay as f32);
            div().absolute().left(px(left + (x.round() - 1.0) * k)).top(px(top + (y.round() - 1.0) * k)).w(px(3.0 * k)).h(px(3.0 * k)).bg(rgb(0xe01818))
        });
        let hint = div().absolute().left_0().right_0().top(px(top + h + 4.0)).flex().justify_center().text_color(rgb(0xf0e0b0)).child("點地圖傳送，Esc 取消");
        let layer = div().id("cheat-map-layer").occlude().absolute().top_0().bottom_0().left_0().right_0().bg(gpui::rgba(0x000000cc));
        Some(layer.child(chart).children(here).child(hint).into_any_element())
    }

    pub(super) fn cheat_ui(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.cheats.map {
            return self.cheat_map(cx);
        }
        if !self.cheats.open {
            return None;
        }
        let on = |v: bool| if v { "（開）" } else { "（關）" };
        let items = [
            ("1", format!("無敵模式{}", on(self.cheats.god))),
            ("2", format!("任意搬物{}", on(self.cheats.hack_mover))),
            ("3", format!("夜視{}", on(self.cheats.infravision))),
            ("4", "全隊補滿".to_string()),
            ("5", "全隊升一級".to_string()),
            ("6", "金幣 +100".to_string()),
            ("7", "時間快轉到下一時段".to_string()),
            ("8", "地圖傳送".to_string()),
        ];
        let rows = items.into_iter().map(|(key, label)| {
            div()
                .id(("cheat", key.parse::<usize>().unwrap_or(0)))
                .px_3()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0xd0bc80)))
                .child(format!("{key}　{label}"))
                .on_click(cx.listener(move |t, _, _, cx| t.cheat(key, cx)))
        });
        let panel = v_flex()
            .gap_1()
            .p_4()
            .min_w(px(260.0))
            .bg(rgb(0xe8dab0))
            .border_2()
            .border_color(rgb(0x6b4a1c))
            .rounded_md()
            .text_color(rgb(0x2b1a0a))
            .child(div().font_weight(FontWeight::BOLD).child("作弊選單"))
            .children(rows)
            .child(div().text_sm().child(self.status.clone()))
            .child(div().text_sm().child("按數字鍵選擇，Esc 關閉"));
        Some(div().id("cheats").occlude().absolute().top_0().bottom_0().left_0().right_0().flex().items_center().justify_center().child(panel).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{map_point, map_tile};

    #[test]
    fn clicking_the_map_lands_where_the_marker_would_be_drawn() {
        for si in [false, true] {
            for tile in [(100u16, 200u16), (1024, 2048), (2900, 2900)] {
                let (px, py) = map_point(si, tile.0.into(), tile.1.into());
                let back = map_tile(si, px, py);
                assert!(back.0.abs_diff(tile.0) <= 1 && back.1.abs_diff(tile.1) <= 1, "{si} {tile:?} → {back:?}");
            }
        }
    }
}
