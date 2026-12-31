//! 戰鬥模式雙擊上鎖的門或箱子：聖者一直打到它壞掉，或自己走開為止（Exult `set_target`）。

use super::traps::next;
use super::*;
use rexult_data::breakable;
use rexult_data::map::FixedObject;

/// 聖者正在打的物件。
pub(super) struct Bash {
    at: (u16, u16, u8),
    shape: u16,
    /// 開始打時聖者站的位置；走開就停手。
    from: (u16, u16),
    wait: u8,
}

/// 兩次出手之間隔幾個 tick。
const SWING: u8 = 4;
/// 搆得到的距離（格）。
const REACH: u16 = 2;

/// 聖者到物件佔地最近一格的距離（物件座標是佔地的右下角）。
fn gap(infos: &ShapeInfos, o: &FixedObject, (x, y): (u16, u16)) -> u16 {
    let i = infos.get(o.shape);
    let off = |v: u16, far: u16, tiles: u8| far.saturating_sub(u16::from(tiles.max(1)) - 1).saturating_sub(v).max(v.saturating_sub(far));
    off(x, o.tx, i.xtiles).max(off(y, o.ty, i.ytiles))
}

impl GameView {
    /// 戰鬥模式雙擊 `o`：打得壞就動手，回傳 `true`。開著的門和沒鎖的箱子照常使用。
    pub(super) fn start_bash(&mut self, o: FixedObject, name: &str, cx: &mut Context<Self>) -> bool {
        let locked = self.locked(o.shape);
        let Ok(l) = &self.data else { return false };
        let info = l.infos.get(o.shape);
        if !self.combat || (info.door && o.frame % 4 < 2) || (info.class == 6 && !locked) || o.shape == 704 || breakable::hit_points(info.class, &o) == 0 {
            return false;
        }
        let Some(at) = l.map.npcs.first().map(|a| a.cur) else { return false };
        // Exult：空手對物件不造成傷害。
        if !self.worn.iter().any(|w| l.weapons.contains_key(&w.1) && self.inventory.iter().any(|i| i.shape == w.1)) {
            self.status = format!("空手打不壞{name}").into();
        } else if gap(&l.infos, &o, at) > REACH {
            self.status = format!("{name}太遠了，走近一點").into();
        } else {
            self.rt.bash = Some(Bash { at: (o.tx, o.ty, o.tz), shape: o.shape, from: at, wait: 0 });
            self.status = format!("攻擊{name}").into();
        }
        cx.notify();
        true
    }

    /// 劇情直接扣物件的生命（script `hit`）。
    pub(super) fn wound_object(&mut self, at: (u16, u16, u8), shape: u16, amount: i64, kind: i64) {
        let Ok(l) = &mut self.data else { return };
        let chunk = (at.1 as usize / 16) * 192 + at.0 as usize / 16;
        let Some(o) = l.map.objects.get_mut(chunk).and_then(|v| v.iter_mut().find(|o| o.shape == shape && (o.tx, o.ty, o.tz) == at)) else {
            // 地圖上沒有物件的（蛋）沒有生命可扣。
            return;
        };
        let has_hp = matches!(l.infos.get(shape).class, 4 | 6);
        // 影格以物件現在的為準（呼叫端拿不到時給 0）。
        let frame = o.frame;
        self.dirty = true;
        if breakable::wound(has_hp, shape, frame, &mut o.quality, amount, kind) {
            self.destroy_object(at, shape, frame);
        }
    }

    /// 物件壞了：排入原版的損毀 usecode（蛇像壞掉就是蛇島結局）。
    pub(super) fn destroy_object(&mut self, at: (u16, u16, u8), shape: u16, frame: u8) {
        let call = scripts::Call { function: breakable::DESTROY_USECODE, at, shape, frame, event: breakable::WEAPON_EVENT, npc: None };
        self.rt.broken.push((at.0, at.1, at.2, shape));
        self.calls.push(call);
    }

    /// 打壞的箱子清掉後，裡面的東西倒在原地（Exult 移除容器時 `extract_contents`）。
    /// usecode `0x626` 只移除箱子本身。
    fn spill_broken(&mut self) {
        if self.rt.broken.is_empty() || !self.calls.is_empty() || self.session.is_some() || self.drag.is_some() {
            return;
        }
        let Ok(l) = &mut self.data else { return };
        for key in std::mem::take(&mut self.rt.broken) {
            let (x, y, z, _) = key;
            let chunk = (y as usize / 16) * 192 + x as usize / 16;
            // 還在的話（usecode 沒有移除它）就別動。
            if l.map.objects.get(chunk).is_some_and(|v| v.iter().any(|o| (o.tx, o.ty, o.tz, o.shape) == key)) {
                continue;
            }
            self.open.retain(|o| !matches!(o.r.root, Root::World(k) if k == key));
            let before = l.map.objects[chunk].len();
            for it in l.map.contents.remove(&key).into_iter().flatten() {
                place_on_ground(&mut l.map, &l.infos, it, x, y, z);
            }
            if let Some(added) = l.map.objects[chunk].get(before..) {
                if !added.is_empty() {
                    std::sync::Arc::make_mut(&mut l.col).move_objects(&[], added, &l.infos);
                }
            }
            self.dirty = true;
        }
    }

    pub(super) fn bash_tick(&mut self, cx: &mut Context<Self>) {
        self.spill_broken();
        let Some(mut b) = self.rt.bash.take() else { return };
        let here = self.data.as_ref().ok().and_then(|l| l.map.npcs.first().map(|a| a.cur));
        if !self.combat || self.avatar_down() || here != Some(b.from) {
            return;
        }
        if b.wait > 0 || self.session.is_some() || self.drag.is_some() {
            b.wait = b.wait.saturating_sub(1);
            self.rt.bash = Some(b);
            return;
        }
        b.wait = SWING;
        let wielded = self.data.as_ref().ok().and_then(|l| self.worn.iter().filter(|w| self.inventory.iter().any(|i| i.shape == w.1)).filter_map(|w| l.weapons.get(&w.1).map(|&dm| (dm, w.1))).max());
        if let Some(num) = self.swing_sound(0, wielded.map(|w| w.1)) {
            self.queue_swing(num, wielded.map(|w| w.1), false);
        }
        let rng = &mut self.rng;
        let Ok(l) = &mut self.data else { return };
        let strength = l.map.npcs.first().map_or(0, |a| a.props[0]);
        let chunk = (b.at.1 as usize / 16) * 192 + b.at.0 as usize / 16;
        let Some(o) = l.map.objects.get_mut(chunk).and_then(|v| v.iter_mut().find(|o| o.shape == b.shape && (o.tx, o.ty, o.tz) == b.at)) else { return };
        let class = l.infos.get(o.shape).class;
        // 打到一半把武器卸下了。
        let Some(points) = wielded.map(|w| i64::from(w.0)) else { return };
        if breakable::strike(class, o, strength, points, &mut |n| next(rng, n)) {
            let call = scripts::Call { function: breakable::DESTROY_USECODE, at: b.at, shape: o.shape, frame: o.frame, event: breakable::WEAPON_EVENT, npc: None };
            self.rt.broken.push((b.at.0, b.at.1, b.at.2, b.shape));
            self.calls.push(call);
            self.status = "打破了！".into();
        } else {
            self.status = "砰！".into();
            self.rt.bash = Some(b);
        }
        self.dirty = true;
        cx.notify();
    }
}
