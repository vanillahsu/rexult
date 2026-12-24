//! 怪物的生成與特殊能力（瞬移、召喚、隱形），照 Exult 的 `Combat_schedule`。

use super::{scripts::Call, GameView, Loaded};
use gpui_kit::Context;
use rexult_data::effects::Sprite;
use rexult_data::game::GameKind;
use rexult_data::monsters::{abilities, monster_gear, MonsterInfo};
use rexult_data::text::display_name;

/// 隱形旗標（Exult `Obj_flags::invisible`）與不能施法（`no_spell_casting`）。
const INVISIBLE: u64 = 1;
const NO_SPELLS: u64 = 1 << 31;
/// 召喚法術的 usecode（法術 0x45）。
const SUMMON_SPELL: u16 = 0x640 + 0x45;

/// 每隻怪物的能力計時（單位：250ms 的 tick）。
#[derive(Default, Clone, Copy)]
pub(super) struct Special {
    teleport_wait: u16,
    pub(super) invisible_left: u16,
}

/// 在 `at` 放一隻帶裝備的怪物，回傳它的編號。
pub(super) fn spawn_with_gear(l: &mut Loaded, rng: &mut u64, shape: u16, frame: u8, at: (u16, u16, u8), alignment: u8, info: &MonsterInfo) -> usize {
    let name = l.names.get(shape as usize).map(|n| display_name(n, 1)).unwrap_or_default();
    let num = l.map.spawn_monster(name, shape, frame, at, alignment, info);
    let r = &l.renderer;
    let infos = &l.infos;
    if let Some(n) = l.map.npcs.get_mut(num) {
        n.stand(&|s, f| r.has_frame(s, f));
        let mut roll = |max: u32| {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng % u64::from(max.max(1))) as u32
        };
        n.props = info.rolled_props(&mut roll);
        n.items = monster_gear(&l.equip, info.equip, &l.shots, &|s| infos.get(s).class == 3, &mut roll);
    }
    num
}

impl GameView {
    fn kind_of_game(&self) -> GameKind {
        if self.is_si {
            GameKind::SerpentIsle
        } else {
            GameKind::BlackGate
        }
    }

    /// `(x, y)` 周圍由近到遠第一個站得上去、沒有人的位置。
    pub(super) fn free_spot(&self, (x, y): (i32, i32), z: i32, radius: i32) -> Option<(u16, u16, u8)> {
        let Ok(l) = &self.data else { return None };
        for r in 0..=radius {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let (px, py) = (x + dx, y + dy);
                    let at = (rexult_data::map::wrap(px), rexult_data::map::wrap(py));
                    if self.closed_doors.contains(&at) || l.map.npcs.iter().any(|n| !n.unused && n.shape != 0 && n.cur == at) {
                        continue;
                    }
                    if let Some(nz) = l.col.lift_at(px, py, z, 3) {
                        return Some((at.0, at.1, nz.clamp(0, 255) as u8));
                    }
                }
            }
        }
        None
    }

    /// usecode 的 `summon`：怪物出現在聖者附近；聖者一方召喚的是善良陣營。
    pub(super) fn summon(&mut self, shape: u16, caster: Option<usize>) {
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let (at, z) = ((a.cur.0 as i32, a.cur.1 as i32), a.tz as i32);
        let alignment = caster.filter(|&n| n != 0).and_then(|n| l.map.npcs.get(n)).filter(|n| !n.follow).map_or(1, |n| n.alignment);
        if let Some(spot) = self.free_spot(at, z, 5) {
            if let Ok(l) = &mut self.data {
                if let Some(info) = l.monsters.get(&shape).copied() {
                    spawn_with_gear(l, &mut self.rng, shape, 0, spot, alignment, &info);
                    l.map.sync_npc_objects();
                    self.dirty = true;
                }
            }
        }
    }

    /// usecode 建出的怪物：VM 已經把它排在清單最後面，這裡生出同一個編號的 NPC。
    pub(super) fn spawn_created(&mut self, num: usize, shape: u16, frame: u8, at: Option<(i64, i64, i64)>, equip: bool) {
        let Ok(l) = &mut self.data else { return };
        let info = l.monsters.get(&shape).copied().unwrap_or_default();
        let off = rexult_data::state::LIMBO;
        let (x, y, z) = at.unwrap_or(off);
        let spot = (x.clamp(0, 3071) as u16, y.clamp(0, 3071) as u16, z.clamp(0, 15) as u8);
        // 編號對不上（中途又生了蛋怪）時不要生，免得後面的事件改到別人。
        if l.map.npcs.len() != num {
            return;
        }
        spawn_with_gear(l, &mut self.rng, shape, frame, spot, 0, &info);
        self.rt.conjured.push(num);
        let r = &l.renderer;
        // 還沒放上世界的先待在場外，`update_last_created` 會移過去。
        if let Some(n) = l.map.npcs.get_mut(num) {
            n.set_activity(15, &|s, f| r.has_frame(s, f));
            if !equip {
                n.items.clear();
            }
        }
        l.map.sync_npc_objects();
        self.dirty = true;
    }

    /// 暫時的怪物（物件旗標 18，例如水晶球用的替身）：原本在聖者或鏡頭附近、視線移開後離遠了就消失。
    /// 照 Exult `emulate_cache`，剛建在遠處、鏡頭還沒移過去的不動。
    pub(super) fn drop_temporaries(&mut self, cx: &mut Context<Self>) {
        const TEMPORARY: u32 = 18;
        /// Exult 保留中心前後兩個區塊。
        const KEPT: i32 = 40;
        let watched = self.rt.camera.and_then(|(npc, ..)| npc);
        let Ok(l) = &mut self.data else { return };
        let Some(center) = watched.and_then(|n| l.map.npcs.get(n)).or_else(|| l.map.npcs.first()).map(|n| n.cur) else { return };
        let Some(before) = self.cache_center.replace(center).filter(|&b| b != center) else { return };
        let talk = self.talk.read(cx);
        let mut gone = false;
        for (i, n) in l.map.npcs.iter_mut().enumerate().skip(l.base_npcs) {
            let near = |at: (u16, u16)| rexult_data::map::dist(n.cur, at) <= KEPT;
            if !n.unused && near(before) && !near(center) && talk.npc_flag(i, TEMPORARY) {
                n.unused = true;
                gone = true;
            }
        }
        if gone {
            l.map.sync_npc_objects();
            self.dirty = true;
        }
    }

    /// usecode 的 `clone`：分身出現在本尊附近，屬性照抄、站在聖者這邊。
    pub(super) fn clone_npc(&mut self, num: usize) {
        let Ok(l) = &self.data else { return };
        let Some(n) = l.map.npcs.get(num) else { return };
        let (shape, frame, props, z) = (n.shape, n.frame, n.props, n.tz);
        let at = (n.cur.0 as i32, n.cur.1 as i32);
        // VM 已經把分身排在清單最後面，沒有空地也要佔住那個編號。
        let spot = self.free_spot(at, z as i32, 5).unwrap_or((at.0 as u16, at.1 as u16, z));
        let Ok(l) = &mut self.data else { return };
        let info = l.monsters.get(&shape).copied().unwrap_or_default();
        let name = l.names.get(shape as usize).map(|n| display_name(n, 1)).unwrap_or_default();
        let copy = l.map.spawn_monster(name, shape, frame, spot, 1, &info);
        if let Some(c) = l.map.npcs.get_mut(copy) {
            c.props = props;
        }
        l.map.sync_npc_objects();
        self.dirty = true;
    }

    /// 史萊姆掉血時有一半機會分出一隻（Exult `Actor::reduce_health`）。打中弱點（黑門與蛇島的史萊姆是火）不分裂。
    /// 例外：usecode 的 `apply_damage` 看不出傷害種類，仍可能分裂。
    pub(super) fn split_slimes(&mut self) {
        let Ok(l) = &self.data else { return };
        let mut hurt = Vec::new();
        for (i, n) in l.map.npcs.iter().enumerate() {
            if !n.monster || n.unused || !l.monsters.get(&n.shape).is_some_and(|m| m.splits) {
                continue;
            }
            let hp = n.props[3];
            if self.rt.slime_hp.insert(i, hp).is_some_and(|old| hp < old) && hp > 0 && !self.rt.seared.contains(&i) {
                hurt.push(i);
            }
        }
        self.rt.seared.clear();
        for i in hurt {
            if self.rand(2) != 0 {
                continue;
            }
            let Ok(l) = &self.data else { return };
            let Some(n) = l.map.npcs.get(i) else { continue };
            // 和怪物蛋一樣的上限。
            if l.map.npcs.iter().filter(|n| n.monster && !n.unused).count() >= 100 {
                return;
            }
            let (shape, frame, props, alignment, schedule) = (n.shape, n.frame, n.props, n.alignment, n.schedule_type);
            let Some(spot) = self.free_spot((n.cur.0 as i32, n.cur.1 as i32), n.tz as i32, 3) else { continue };
            let Ok(l) = &mut self.data else { return };
            let info = l.monsters.get(&shape).copied().unwrap_or_default();
            let name = l.names.get(shape as usize).map(|n| display_name(n, 1)).unwrap_or_default();
            let copy = l.map.spawn_monster(name, shape, frame, spot, alignment, &info);
            if let Some(c) = l.map.npcs.get_mut(copy) {
                (c.props, c.schedule_type, c.action) = (props, schedule, Some(schedule));
            }
            self.rt.slime_hp.insert(copy, props[3]);
            l.map.sync_npc_objects();
            self.dirty = true;
        }
    }

    /// 自己施放的隱形會消退（60～80 秒）；瞬移的冷卻時間往下數。
    /// 劇情設定成隱形的 NPC 沒有計時，維持隱形。
    pub(super) fn wear_off(&mut self) {
        let Ok(l) = &mut self.data else { return };
        let mut appeared = false;
        let mut fading = false;
        self.rt.fires.retain_mut(|(shape, at, left)| {
            *left = left.saturating_sub(1);
            if *left == 0 {
                fading |= l.map.remove_temporary(*shape, *at);
            }
            *left > 0
        });
        if fading {
            self.dirty = true;
        }
        for (i, n) in l.map.npcs.iter_mut().enumerate().skip(1) {
            let Some(s) = self.rt.specials.get_mut(&i) else { continue };
            s.teleport_wait = s.teleport_wait.saturating_sub(1);
            if s.invisible_left > 0 {
                s.invisible_left -= 1;
                if s.invisible_left == 0 {
                    n.flags &= !INVISIBLE;
                    appeared = true;
                }
            }
        }
        if appeared {
            l.map.sync_npc_objects();
            self.dirty = true;
        }
    }

    /// 瞬移的怪物在原地留下的火場；不怕火的永遠燒（Exult `Fire_field_effect`）。壽命到了由 [`Self::wear_off`] 收掉。
    fn leave_fire(&mut self, i: usize, at: (u16, u16), z: u8, int: u32) {
        let shape = if self.is_si { 561 } else { 895 };
        let safe = self.data.as_ref().ok().and_then(|l| l.map.npcs.get(i).map(|n| l.monsters.get(&n.shape).is_some_and(|m| m.immune & 2 != 0))).unwrap_or(false);
        // Exult 的一個計時點是 3–5 秒；這裡的 tick 是 0.25 秒。
        let life = if safe || int == 0 { 40_000 } else { self.rand(int).saturating_add(int).saturating_add(10).saturating_mul(16) };
        if let Some(existing) = self.rt.fires.iter_mut().find(|(s, p, _)| *s == shape && *p == at) {
            existing.2 = life;
        } else {
            let Ok(l) = &mut self.data else { return };
            l.map.add_temporary(shape, 0, (at.0, at.1, z));
            self.rt.fires.push((shape, at, life));
        }
        self.dirty = true;
    }

    /// 戰鬥中的怪物試著用特殊能力；用了就回傳 true（這一輪不做別的）。
    pub(super) fn use_ability(&mut self, i: usize) -> bool {
        let kind = self.kind_of_game();
        let Ok(l) = &self.data else { return false };
        let (Some(n), Some(a)) = (l.map.npcs.get(i), l.map.npcs.first()) else { return false };
        let can = abilities(kind, n.shape);
        // 同一輪裡可能已被召喚物打倒。
        if n.unused || (!can.teleport && !can.summon && !can.invisible) || n.flags & NO_SPELLS != 0 {
            return false;
        }
        let (src, target) = ((n.cur.0 as i32, n.cur.1 as i32), (a.cur.0 as i32, a.cur.1 as i32));
        let (z, hidden, int, shape, frame) = (n.tz, n.flags & INVISIBLE != 0, n.props[2].max(0) as u32, n.shape, n.frame);
        let closed = &self.closed_doors;
        let sight = l.col.clear_line(src, target, z as i32, &|x, y| closed.contains(&(rexult_data::map::wrap(x), rexult_data::map::wrap(y))));
        let distance = rexult_data::map::delta(src.0, target.0).abs().max(rexult_data::map::delta(src.1, target.1).abs());
        let cooling = self.rt.specials.get(&i).is_some_and(|s| s.teleport_wait > 0);

        // 瞬移：離得遠時跳到聖者附近（4 次判定約每秒一次，各 1/4）。
        if can.teleport && distance > 1 && !cooling && sight && self.rand(16) == 0 {
            let wait = 8 + self.rand(8) as u16;
            self.rt.specials.entry(i).or_default().teleport_wait = wait;
            let aim = (target.0 + self.rand(8) as i32 - 4, target.1 + self.rand(8) as i32 - 4);
            let Some(spot) = self.free_spot(aim, z as i32, 3) else { return false };
            // 跳得太遠有一半機率失敗，讓玩家有機會逃。
            if rexult_data::map::delta(src.0, spot.0.into()).abs().max(rexult_data::map::delta(src.1, spot.1.into()).abs()) > 7 && self.rand(2) != 0 {
                return false;
            }
            // Exult `Combat_schedule::teleport`：原地留下一塊火場、怪異的聲音，到了新地方冒出星星。
            self.leave_fire(i, (src.0 as u16, src.1 as u16), z, int);
            self.music.sfx(43);
            if let Ok(l) = &mut self.data {
                if let Some(n) = l.map.npcs.get_mut(i) {
                    n.cur = (spot.0, spot.1);
                    n.tz = spot.2;
                    n.path.clear();
                    n.path_goal = None;
                }
                l.map.sync_npc_objects();
            }
            self.dirty = true;
            self.add_effect(Sprite { follow: Some(i), ..Sprite::once(7, (spot.0.into(), spot.1.into(), spot.2.into())) });
            return true;
        }
        // 隱形與召喚：大約每秒一次出手機會，機率依智力。
        if self.rand(4) != 0 {
            return false;
        }
        if can.invisible && !hidden && self.rand(300) < int {
            let left = 240 + self.rand(80) as u16;
            self.rt.specials.entry(i).or_default().invisible_left = left;
            if let Ok(l) = &mut self.data {
                if let Some(n) = l.map.npcs.get_mut(i) {
                    n.flags |= INVISIBLE;
                }
                l.map.sync_npc_objects();
            }
            self.dirty = true;
            self.music.sfx(44);
            self.add_effect(Sprite { follow: Some(i), ..Sprite::once(12, (src.0, src.1, z.into())) });
            return true;
        }
        if can.summon && sight && self.rand(600) < int {
            if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.get_mut(i)) {
                (n.cast, n.cast_age, n.cast_shape) = (1, 0, rexult_data::state::CASTING_SHAPE);
            }
            self.calls.push(Call { function: SUMMON_SPELL, at: (src.0 as u16, src.1 as u16, z), shape, frame, event: 1, npc: Some(i) });
            return true;
        }
        false
    }
}
