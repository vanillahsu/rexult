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
        if self.rt.blasts.is_empty() || self.session.is_some() || self.drag.is_some() {
            return;
        }
        let mut now = Vec::new();
        self.rt.blasts.retain_mut(|b| {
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
        // 追蹤型的不爆，停在打中的地方。
        if self.release_vortex(d.at, None, d.weapon, d.strength, false) {
            return true;
        }
        let Ok(l) = &self.data else { return false };
        if ![Some(d.weapon), d.ammo].into_iter().flatten().any(|s| l.explosives.contains_key(&s)) {
            return false;
        }
        self.rt.blasts.push(Blast { at: d.at, wait: 2, keg: false, weapon: d.weapon, ammo: d.ammo, strength: d.strength });
        true
    }

    fn explode(&mut self, at: (u16, u16, u8), keg: bool, weapon: u16, ammo: Option<u16>, strength: i64, cx: &mut Context<Self>) {
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let (sprite, sound) = explosion_look(kind, ammo.filter(|&a| explosion_look(kind, a).1.is_some()).unwrap_or(weapon));
        let removed_keg = if keg {
            let Ok(l) = &mut self.data else { return };
            let chunk = (at.1 as usize / 16) * 192 + at.0 as usize / 16;
            let Some(list) = l.map.objects.get_mut(chunk) else { return };
            // 桶子已經被搬走或炸掉了。
            let Some(i) = list.iter().position(|o| o.shape == KEG && (o.tx, o.ty, o.tz) == at) else { return };
            Some(list.remove(i))
        } else {
            None
        };
        let Some(struck) = self.hurt_around(at, sprite, weapon, ammo, strength, false) else { return };
        let rng = &mut self.rng;
        let mut roll = |n: u32| {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % n.max(1) as u64) as u32
        };
        let Ok(l) = &mut self.data else { return };
        let radius = blast_radius(l, sprite);
        let near = |x: u16, y: u16, z: u8| within(at, radius, (x, y, z));
        let (points, damage_type) = shot_power(l, weapon, ammo);
        // 旁邊的桶子跟著炸。
        let span = |v: u16| v.saturating_sub(radius) / 16..=v.saturating_add(radius) / 16;
        for cy in span(at.1) {
            for cx in span(at.0) {
                for o in l.map.objects.get(cy as usize * 192 + cx as usize).into_iter().flatten() {
                    let p = (o.tx, o.ty, o.tz);
                    if o.shape == KEG && near(p.0, p.1, p.2) && !self.rt.blasts.iter().any(|b| b.at == p) {
                        self.rt.blasts.push(Blast::keg(p));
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
        self.rt.broken.extend(broken.iter().map(|c| (c.at.0, c.at.1, c.at.2, c.shape)));
        self.calls.extend(broken);
        if let Some(removed) = removed_keg {
            if l.infos.get(KEG).solid {
                Arc::make_mut(&mut l.col).move_objects(&[removed], &[], &l.infos);
            }
        }
        self.add_effect(Sprite::once(sprite, (at.0 as i32, at.1 as i32, at.2 as i32)));
        if let Some(n) = sound {
            self.music.sfx(i64::from(n));
        }
        self.status = "爆炸！".into();
        self.aftermath(struck, "爆炸！", cx);
        self.dirty = true;
        cx.notify();
    }

    /// 傷到 `at` 周圍（爆炸圖寬度的一半）的人；`spare_party` 時不傷隊伍。
    pub(super) fn hurt_around(&mut self, at: (u16, u16, u8), sprite: u16, weapon: u16, ammo: Option<u16>, strength: i64, spare_party: bool) -> Option<Struck> {
        let worn = self.worn_shapes();
        let rng = &mut self.rng;
        let mut roll = |n: u32| {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % n.max(1) as u64) as u32
        };
        let Ok(l) = &mut self.data else { return None };
        let radius = blast_radius(l, sprite);
        let (points, damage_type) = shot_power(l, weapon, ammo);
        let powers = [Some(weapon), ammo].into_iter().flatten().filter_map(|s| l.powers.get(&s)).fold(0, |a, &b| a | b);
        let mut out = Struck { weapon, ..Struck::default() };
        for i in 0..l.map.npcs.len() {
            let Some(n) = l.map.npcs.get_mut(i) else { continue };
            if n.unused || n.shape == 0 || (spare_party && (i == 0 || n.follow)) || !within(at, radius, (n.cur.0, n.cur.1, n.tz)) {
                continue;
            }
            // 免疫、沒扣到血的也會跑武器的 usecode（Exult `figure_hit_points`）。
            out.reached.push(i);
            let armor = match i {
                0 => combat::armor_of(&l.armor, worn.iter().copied()),
                _ => combat::armor_points(&l.monsters, &l.armor, n.shape, &combat::gear_shapes(n, &l.ready)),
            };
            let kind = u8::try_from(damage_type).unwrap_or(0);
            let warded = match i {
                0 => combat::warded(&l.immunity, worn.iter().copied(), kind),
                _ => combat::warded(&l.immunity, combat::gear_shapes(n, &l.ready).into_iter(), kind),
            };
            let harmless = powers & rexult_data::monsters::power::NO_DAMAGE != 0;
            if warded {
                if !harmless {
                    out.blocked.push((i, false));
                }
                continue;
            }
            let lost = if harmless { 0 } else { combat::usecode_damage(strength, points, damage_type, armor, &mut roll) };
            if !harmless && lost == 0 {
                out.blocked.push((i, true));
            }
            out.afflicted.extend(combat::on_hit(powers, 16, n, &mut roll).into_iter().map(|f| (i, f)));
            let info = l.monsters.get(&n.shape);
            if lost > 0 && combat::weak_to(info, kind) {
                self.rt.seared.insert(i);
            }
            let lost = combat::resisted(info, lost, kind);
            n.lose_health(lost);
            if lost > 0 {
                out.hits.push((i, lost, kind));
                out.wounded.push(i);
            }
            if i == 0 && lost > 0 {
                out.avatar = Some((lost, n.props[3]));
            } else if i != 0 && lost > 0 && n.is_dying() {
                out.dead.push(i);
            }
        }
        Some(out)
    }

    /// 傷人之後：中毒之類的效果、狀態列與倒下的人。
    pub(super) fn aftermath(&mut self, struck: Struck, cause: &str, cx: &mut Context<Self>) {
        for &i in &struck.reached {
            self.weapon_hit(i, None, struck.weapon, cx);
        }
        for (i, absorbed) in struck.blocked {
            self.blocked_now(i, absorbed);
        }
        let drains = self.data.as_ref().is_ok_and(|l| l.powers.get(&struck.weapon).is_some_and(|&p| p & rexult_data::monsters::power::MAGEBANE != 0));
        for (i, lost, kind) in struck.hits {
            self.wounded(i, lost, kind);
            if drains {
                self.magebane(i, cx);
            }
        }
        for (i, flag) in struck.afflicted {
            self.hit_affliction(i, flag, cx);
        }
        if let Some((lost, left)) = struck.avatar {
            self.status = if left <= 0 { "你昏倒了".into() } else { format!("{cause}你受到 {lost} 點傷害（剩 {left}）").into() };
        }
        for n in struck.dead {
            self.bury(n, cx);
        }
    }
}

/// 一次範圍傷害的結果。
#[derive(Default)]
pub(super) struct Struck {
    /// 扣到血的：（誰, 傷害, 傷害種類）。
    hits: Vec<(usize, i64, u8)>,
    afflicted: Vec<(usize, u32)>,
    avatar: Option<(i64, i64)>,
    dead: Vec<usize>,
    /// 實際受傷的人。
    pub(super) wounded: Vec<usize>,
    /// 用什麼打的、波及到誰。
    weapon: u16,
    reached: Vec<usize>,
    /// 沒受傷的：（誰, 是不是護甲吃掉的）。
    blocked: Vec<(usize, bool)>,
}

/// 半徑是爆炸圖寬度的一半（以格計）。
fn blast_radius(l: &Loaded, sprite: u16) -> u16 {
    (l.renderer.sprite_width(sprite) / 16).max(1) as u16
}

fn within(at: (u16, u16, u8), radius: u16, (x, y, z): (u16, u16, u8)) -> bool {
    rexult_data::map::dist((x, y), (at.0, at.1)) <= i32::from(radius) && z.abs_diff(at.2) < 5
}

/// 武器加彈藥的傷害與種類；彈藥有自己的類型就用彈藥的（Exult `figure_hit_points`）。
fn shot_power(l: &Loaded, weapon: u16, ammo: Option<u16>) -> (i64, i64) {
    let base = |s: u16| l.explosives.get(&s).copied().unwrap_or(Explosive { points: l.weapons.get(&s).copied().unwrap_or(0), kind: 0 });
    let extra = ammo.map(base).unwrap_or_default();
    let shot = base(weapon);
    (i64::from(shot.points) + i64::from(extra.points), i64::from(if extra.kind != 0 { extra.kind } else { shot.kind }))
}
