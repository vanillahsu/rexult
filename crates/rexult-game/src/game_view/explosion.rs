//! 火藥桶爆炸（Exult `Explosion_effect`）：爆炸圖、桶子消失、傷到周圍的人，並引爆旁邊的桶子。
//! 炸得壞的門和箱子一併打壞（見 `rexult_data::breakable`）。弓箭與法術的爆裂效果還沒做。

use super::*;
use rexult_data::breakable;
use rexult_data::combat;
use rexult_data::effects::Sprite;

/// 爆炸用的武器就是火藥桶自己（`WEAPONS.DAT` 第 704 號）。
const KEG: u16 = 704;
/// `SPRITES.VGA` 的火藥桶爆炸圖（Exult `shape_info.txt`）。
const BOOM: u16 = 4;

/// 一個等著爆的桶子。
pub(super) struct Blast {
    pub(super) at: (u16, u16, u8),
    /// 還要幾個 tick；連鎖引爆隔一下才炸。
    pub(super) wait: u8,
}

impl GameView {
    pub(super) fn blast_tick(&mut self, cx: &mut Context<Self>) {
        // 對話與拖拉記著物件在清單裡的位置，這時先等著。
        if self.blasts.is_empty() || self.session.is_some() || self.drag.is_some() {
            return;
        }
        let mut now = Vec::new();
        self.blasts.retain_mut(|b| {
            b.wait = b.wait.saturating_sub(1);
            if b.wait == 0 {
                now.push(b.at);
            }
            b.wait > 0
        });
        for at in now {
            self.explode(at, cx);
        }
    }

    fn explode(&mut self, at: (u16, u16, u8), cx: &mut Context<Self>) {
        let worn = self.worn_shapes();
        let rng = &mut self.rng;
        let mut roll = |n: u32| {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % n.max(1) as u64) as u32
        };
        let Ok(l) = &mut self.data else { return };
        let chunk = (at.1 as usize / 16) * 192 + at.0 as usize / 16;
        let Some(list) = l.map.objects.get_mut(chunk) else { return };
        // 桶子已經被搬走或炸掉了。
        let Some(i) = list.iter().position(|o| o.shape == KEG && (o.tx, o.ty, o.tz) == at) else { return };
        list.remove(i);
        // 半徑是爆炸圖寬度的一半（以格計）。
        let radius = (l.renderer.sprite_width(BOOM) / 16).max(1) as u16;
        let near = |x: u16, y: u16, z: u8| x.abs_diff(at.0).max(y.abs_diff(at.1)) <= radius && z.abs_diff(at.2) < 5;
        let strength = l.map.npcs.first().map_or(0, |a| a.props[0]);
        let points = l.weapons.get(&KEG).map_or(0, |&d| d as i64);
        let mut dead = Vec::new();
        let mut hurt = None;
        for i in 0..l.map.npcs.len() {
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            if n.unused || n.shape == 0 || !near(n.cur.0, n.cur.1, n.tz) {
                continue;
            }
            let armor = match i {
                0 => combat::armor_of(&l.armor, worn.iter().copied()),
                _ if n.monster => n.props[6],
                _ => combat::armor_of(&l.armor, n.items.iter().map(|it| it.shape)),
            };
            let lost = combat::usecode_damage(strength, points, 1, armor, &mut roll);
            n.props[3] -= lost;
            if i == 0 && lost > 0 {
                hurt = Some((lost, n.props[3]));
            } else if i != 0 && lost > 0 && n.is_dying() {
                dead.push(i);
            }
        }
        // 旁邊的桶子跟著炸。
        let span = |v: u16| v.saturating_sub(radius) / 16..=v.saturating_add(radius) / 16;
        for cy in span(at.1) {
            for cx in span(at.0) {
                for o in l.map.objects.get(cy as usize * 192 + cx as usize).into_iter().flatten() {
                    let p = (o.tx, o.ty, o.tz);
                    if o.shape == KEG && near(p.0, p.1, p.2) && !self.blasts.iter().any(|b| b.at == p) {
                        self.blasts.push(Blast { at: p, wait: 2 });
                    }
                }
            }
        }
        // 炸得壞的門和箱子。
        let mut broken = Vec::new();
        for cy in span(at.1) {
            for cx in span(at.0) {
                for o in l.map.objects.get_mut(cy as usize * 192 + cx as usize).into_iter().flatten() {
                    if o.shape == KEG || o.kind == rexult_data::map::ObjKind::Npc || !near(o.tx, o.ty, o.tz) {
                        continue;
                    }
                    if breakable::strike(l.infos.get(o.shape).class, o, 0, points, &mut roll) {
                        broken.push(scripts::Call { function: breakable::DESTROY_USECODE, at: (o.tx, o.ty, o.tz), shape: o.shape, frame: o.frame, event: breakable::WEAPON_EVENT, npc: None });
                    }
                }
            }
        }
        self.broken.extend(broken.iter().map(|c| (c.at.0, c.at.1, c.at.2, c.shape)));
        self.calls.extend(broken);
        if l.infos.get(KEG).solid {
            l.col = Arc::new(Collision::build(&l.map, &l.infos));
        }
        self.add_effect(Sprite::once(BOOM, (at.0 as i32, at.1 as i32, at.2 as i32)));
        self.music.sfx(if self.is_si { 42 } else { 9 });
        if let Some((lost, left)) = hurt {
            self.status = if left <= 0 { "你昏倒了".into() } else { format!("爆炸！你受到 {lost} 點傷害（剩 {left}）").into() };
        } else {
            self.status = "爆炸！".into();
        }
        for n in dead {
            self.bury(n, cx);
        }
        self.dirty = true;
        cx.notify();
    }
}
