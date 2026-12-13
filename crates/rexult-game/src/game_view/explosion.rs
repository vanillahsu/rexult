//! 爆炸（Exult `Explosion_effect`）：爆炸圖、傷到周圍的人與門箱，並引爆旁邊的火藥桶。
//! 火藥桶、爆裂箭和爆炸性的武器、法術共用。

use super::*;
use rexult_data::breakable;
use rexult_data::combat;
use rexult_data::effects::Sprite;
use rexult_data::monsters::{explosion_look, Explosive};

/// 爆炸用的武器就是火藥桶自己（`WEAPONS.DAT` 第 704 號）。
const KEG: u16 = 704;

/// 一個等著爆的地方。
pub(super) struct Blast {
    pub(super) at: (u16, u16, u8),
    /// 還要幾個 tick；連鎖引爆和飛彈抵達前隔一下。
    pub(super) wait: u8,
    /// 火藥桶：爆的時候桶子要還在，力量算聖者的。
    keg: bool,
    /// 引爆的武器。
    weapon: u16,
    ammo: Option<u16>,
    strength: i64,
}

impl Blast {
    /// 火藥桶。
    pub(super) fn keg(at: (u16, u16, u8)) -> Self {
        Blast { at, wait: 2, keg: true, weapon: KEG, ammo: None, strength: 0 }
    }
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
                now.push((b.at, b.keg, b.weapon, b.ammo, b.strength));
            }
            b.wait > 0
        });
        for (at, keg, weapon, ammo, strength) in now {
            let strength = if keg { self.data.as_ref().ok().and_then(|l| l.map.npcs.first()).map_or(0, |a| a.props[0]) } else { strength };
            self.explode(at, keg, weapon, ammo, strength, cx);
        }
    }

    /// 這次攻擊會爆炸的話排進爆炸清單（傷害由爆炸處理），回傳 `true`。
    pub(super) fn detonate(&mut self, d: combat::Detonation) -> bool {
        let Ok(l) = &self.data else { return false };
        if ![Some(d.weapon), d.ammo].into_iter().flatten().any(|s| l.explosives.contains_key(&s)) {
            return false;
        }
        self.blasts.push(Blast { at: d.at, wait: 2, keg: false, weapon: d.weapon, ammo: d.ammo, strength: d.strength });
        true
    }

    fn explode(&mut self, at: (u16, u16, u8), keg: bool, weapon: u16, ammo: Option<u16>, strength: i64, cx: &mut Context<Self>) {
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let (sprite, sound) = explosion_look(kind, ammo.filter(|&a| explosion_look(kind, a).1.is_some()).unwrap_or(weapon));
        let worn = self.worn_shapes();
        let rng = &mut self.rng;
        let mut roll = |n: u32| {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % n.max(1) as u64) as u32
        };
        let Ok(l) = &mut self.data else { return };
        if keg {
            let chunk = (at.1 as usize / 16) * 192 + at.0 as usize / 16;
            let Some(list) = l.map.objects.get_mut(chunk) else { return };
            // 桶子已經被搬走或炸掉了。
            let Some(i) = list.iter().position(|o| o.shape == KEG && (o.tx, o.ty, o.tz) == at) else { return };
            list.remove(i);
        }
        // 半徑是爆炸圖寬度的一半（以格計）。
        let radius = (l.renderer.sprite_width(sprite) / 16).max(1) as u16;
        let near = |x: u16, y: u16, z: u8| x.abs_diff(at.0).max(y.abs_diff(at.1)) <= radius && z.abs_diff(at.2) < 5;
        // 武器加彈藥的傷害；彈藥有自己的類型就用彈藥的（Exult `figure_hit_points`）。
        let base = |s: u16| l.explosives.get(&s).copied().unwrap_or(Explosive { points: l.weapons.get(&s).copied().unwrap_or(0), kind: 0 });
        let extra = ammo.map(base).unwrap_or_default();
        let shot = base(weapon);
        let points = i64::from(shot.points) + i64::from(extra.points);
        let damage_type = i64::from(if extra.kind != 0 { extra.kind } else { shot.kind });
        let powers = [Some(weapon), ammo].into_iter().flatten().filter_map(|s| l.powers.get(&s)).fold(0, |a, &b| a | b);
        let mut afflicted = Vec::new();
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
                _ => combat::armor_of(&l.armor, combat::gear_shapes(n, &l.ready).into_iter()),
            };
            let kind = u8::try_from(damage_type).unwrap_or(0);
            let warded = match i {
                0 => combat::warded(&l.immunity, worn.iter().copied(), kind),
                _ => combat::warded(&l.immunity, combat::gear_shapes(n, &l.ready).into_iter(), kind),
            };
            if warded {
                continue;
            }
            let harmless = powers & rexult_data::monsters::power::NO_DAMAGE != 0;
            let lost = if harmless { 0 } else { combat::usecode_damage(strength, points, damage_type, armor, &mut roll) };
            afflicted.extend(combat::on_hit(powers, 16, n, &mut roll).into_iter().map(|f| (i, f)));
            let info = n.monster.then(|| l.monsters.get(&n.shape)).flatten();
            if lost > 0 && combat::weak_to(info, kind) {
                self.seared.insert(i);
            }
            let lost = combat::resisted(info, lost, kind);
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
                        self.blasts.push(Blast::keg(p));
                    }
                }
            }
        }
        // 炸得壞的門和箱子（閃電、靈體不傷物件）。
        let mut broken = Vec::new();
        for cy in span(at.1) {
            for cx in span(at.0) {
                for o in l.map.objects.get_mut(cy as usize * 192 + cx as usize).into_iter().flatten() {
                    if o.shape == KEG || o.kind == rexult_data::map::ObjKind::Npc || !near(o.tx, o.ty, o.tz) {
                        continue;
                    }
                    if !matches!(damage_type, 3 | 4) && breakable::strike(l.infos.get(o.shape).class, o, strength, points, &mut roll) {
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
        self.add_effect(Sprite::once(sprite, (at.0 as i32, at.1 as i32, at.2 as i32)));
        if let Some(n) = sound {
            self.music.sfx(i64::from(n));
        }
        for (i, flag) in afflicted {
            self.hit_affliction(i, flag, cx);
        }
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
