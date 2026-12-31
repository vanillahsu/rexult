//! 死亡、屍體與復活（照 Exult 的 `Actor::die`／`resurrect`）。
//! NPC 的屍體把本人編號記在 `quality`，撿起來、搬去找治療師都認得出是誰。

use super::{place_on_ground, scripts::Call, GameView};
use gpui_kit::Context;
use rexult_data::bodies::body_of;
use rexult_data::game::GameKind;
use rexult_data::map::{FixedObject, ObjKind};
use rexult_data::state::Item;

const DEAD: u64 = 1 << 4;
/// 隱形、睡著、魅惑、詛咒、麻痺、中毒、保護。
const AFFLICTIONS: u64 = 1 | 1 << 1 | 1 << 2 | 1 << 3 | 1 << 7 | 1 << 8 | 1 << 9;

/// 從物品清單（含袋中袋）拿掉第一具 `number` 的屍體，回傳它的內容物。
fn take_body(items: &mut Vec<Item>, shape: u16, number: u8) -> Option<Vec<Item>> {
    if let Some(k) = items.iter().position(|i| i.shape == shape && i.quality == number) {
        return Some(items.remove(k).children);
    }
    items.iter_mut().find_map(|i| take_body(&mut i.children, shape, number))
}

impl GameView {
    fn body_kind(&self) -> GameKind {
        if self.is_si {
            GameKind::SerpentIsle
        } else {
            GameKind::BlackGate
        }
    }

    /// NPC `num` 倒下：留下裝著隨身物品的屍體（沒有屍體外形的就散在地上），讓 usecode 知道他死了。
    pub(super) fn bury(&mut self, num: usize, cx: &mut Context<Self>) {
        let kind = self.body_kind();
        let Ok(l) = &mut self.data else { return };
        // 變形中死掉的先變回原形（Exult 做屍體前同樣如此）。
        if let Some(&original) = l.map.polymorphed.get(&num) {
            l.map.polymorph(num, original);
        }
        let Some(t) = l.map.npcs.get_mut(num).filter(|t| num > 0 && !t.invulnerable) else { return };
        let foe = !t.follow && t.alignment >= 2;
        t.flags |= DEAD;
        t.unused = true;
        t.follow = false;
        let (x, y, z, facing) = (t.cur.0, t.cur.1, t.tz, t.frame & 32);
        let mut items = std::mem::take(&mut t.items);
        if t.monster {
            items.retain(|i| l.weights.get(i.shape as usize).is_some_and(|&w| w > 0));
        }
        let number = u8::try_from(num).ok().filter(|_| !t.monster).unwrap_or(0);
        let (name, body) = (t.name.clone(), body_of(kind, t.shape));
        match body {
            Some((shape, frame)) => {
                // 同一格已有同外形的屍體時換一格，內容物才不會混在一起（跨地圖東緣要環繞）。
                let (x, y) = (0..8i32)
                    .map(|k| (rexult_data::map::wrap(i32::from(x) + k), y))
                    .find(|&(x, y)| !l.map.objects[(y as usize / 16) * 192 + x as usize / 16].iter().any(|o| (o.tx, o.ty, o.tz, o.shape) == (x, y, z, shape)))
                    .unwrap_or((x, y));
                let frame = if l.renderer.has_frame(shape, frame | facing) { frame | facing } else { frame };
                let corpse = FixedObject { kind: ObjKind::Loose, tx: x, ty: y, tz: z, shape, frame, quality: number, temporary: false };
                l.map.objects[(y as usize / 16) * 192 + x as usize / 16].push(corpse);
                std::sync::Arc::make_mut(&mut l.col).move_objects(&[], &[corpse], &l.infos);
                if !items.is_empty() {
                    l.map.contents.entry((x, y, z, shape)).or_default().extend(items);
                }
            }
            None => {
                let ci = (y as usize / 16) * 192 + x as usize / 16;
                let before = l.map.objects[ci].len();
                for it in items {
                    place_on_ground(&mut l.map, &l.infos, it, x, y, z);
                }
                if let Some(added) = l.map.objects[ci].get(before..) {
                    if !added.is_empty() {
                        std::sync::Arc::make_mut(&mut l.col).move_objects(&[], added, &l.infos);
                    }
                }
            }
        }
        l.map.sync_npc_objects();
        self.rt.specials.remove(&num);
        self.scripts.retain(|r| r.target != super::scripts::Target::Npc(num));
        self.calls.retain(|c| c.npc != Some(num));
        self.status = format!("{name}倒下了").into();
        self.talk.update(cx, |t, _| t.set_npc_flag(num, 4));
        self.dirty = true;
        if foe {
            self.foe_died(cx);
        }
    }

    /// 復活 NPC `num`：屍體（地上、容器裡或背包裡）消失，東西和人都回來。
    fn resurrect(&mut self, num: usize, body: Option<(i64, i64, i64, u16)>) {
        let kind = self.body_kind();
        let Ok(l) = &mut self.data else { return };
        // 沒有屍體外形的人（`resurrect_npc`）直接活過來。
        let shape = l.map.npcs.get(num).and_then(|n| body_of(kind, n.shape)).map(|b| b.0);
        let number = u8::try_from(num).unwrap_or(0);
        type CorpseLoot = (Vec<Item>, Option<(u16, u16, u8)>);
        let mut found: Option<CorpseLoot> = None;
        // 有指定就拿那一具；地圖上原有的屍體可能有相同的 quality。沒指定才全世界找。
        let exact = |o: &FixedObject| body.is_none_or(|b| (o.tx as i64, o.ty as i64, o.tz as i64, o.shape) == b);
        for pass in [true, false] {
            if found.is_some() || shape.is_none() {
                break;
            }
            for list in &mut l.map.objects {
                if let Some(k) = list.iter().position(|o| o.kind != ObjKind::Npc && Some(o.shape) == shape && o.quality == number && (!pass || exact(o))) {
                    let o = list.remove(k);
                    let items = l.map.contents.remove(&(o.tx, o.ty, o.tz, o.shape)).unwrap_or_default();
                    found = Some((items, Some((o.tx, o.ty, o.tz))));
                    break;
                }
            }
        }
        if let Some(shape) = shape {
            if found.is_none() {
                found = l.map.contents.values_mut().find_map(|v| take_body(v, shape, number)).map(|i| (i, None));
            }
            if found.is_none() {
                found = take_body(&mut self.inventory, shape, number).map(|i| (i, None));
                if found.is_some() {
                    self.close_all();
                }
            }
        }
        let Ok(l) = &mut self.data else { return };
        let (items, at) = found.unwrap_or_default();
        let at = at.or_else(|| l.map.npcs.first().map(|a| (a.cur.0, a.cur.1, a.tz)));
        let r = &l.renderer;
        let Some(n) = l.map.npcs.get_mut(num) else { return };
        n.unused = false;
        // 死時身上的狀態一併解除，否則中毒的人復活後繼續扣血、睡著的人爬不起來（Exult `Actor::resurrect`）。
        n.flags &= !(DEAD | AFFLICTIONS);
        n.items.extend(items);
        n.props[3] = n.props[0];
        n.path.clear();
        n.path_goal = None;
        if let Some((x, y, z)) = at {
            n.cur = (x, y);
            n.tz = z;
        }
        n.stand(&|s, f| r.has_frame(s, f));
        self.status = format!("{}復活了", n.name).into();
        l.map.sync_npc_objects();
        self.dirty = true;
    }

    /// usecode 的 `move_object`：整隊或一位 NPC 換地方。
    fn relocate(&mut self, who: Option<usize>, (x, y, z): (i64, i64, i64)) {
        let at = (x.clamp(0, 3071) as u16, y.clamp(0, 3071) as u16, z.clamp(0, 15) as u8);
        let ids: Vec<usize> = match (who, &self.data) {
            (Some(n), _) => vec![n],
            (None, Ok(l)) => std::iter::once(0).chain(l.map.npcs.iter().enumerate().filter(|(_, n)| n.follow && !n.unused).map(|(i, _)| i)).collect(),
            _ => return,
        };
        for (k, i) in ids.into_iter().enumerate() {
            // 第一位站在指定位置，其他人找旁邊的空位。
            let spot = if k == 0 { at } else { self.free_spot((at.0 as i32, at.1 as i32), at.2 as i32, 4).unwrap_or(at) };
            let Ok(l) = &mut self.data else { return };
            let r = &l.renderer;
            if let Some(n) = l.map.npcs.get_mut(i) {
                n.cur = (spot.0, spot.1);
                n.tz = spot.2;
                // 日程不要馬上把他拉回去。
                n.hold();
                n.stand(&|s, f| r.has_frame(s, f));
            }
        }
        if who.is_none_or(|n| n == 0) {
            self.path.clear();
        }
        if let Ok(l) = &mut self.data {
            l.map.sync_npc_objects();
        }
        self.dirty = true;
    }

    /// 聖者重傷：照 Exult `Main_actor::die`，交給死亡 usecode。
    pub(super) fn check_avatar_death(&mut self) {
        if self.rt.dying.is_some() {
            return;
        }
        let kind = self.body_kind();
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first().filter(|a| a.is_dying()) else { return };
        let (function, event) = match kind {
            GameKind::BlackGate => (0x60e, 4),
            GameKind::SerpentIsle => (0x400, 7),
        };
        let call = Call { function, at: (a.cur.0, a.cur.1, a.tz), shape: a.shape, frame: a.frame, event, npc: Some(0) };
        self.get_up();
        self.combat = false;
        self.rt.battle = 0;
        self.rt.auto = Default::default();
        self.path.clear();
        self.close_all();
        self.calls.push(call);
        self.rt.dying = Some(0);
        self.status = "你倒下了……".into();
    }

    /// 昏迷或瀕死的聖者躺著；死亡流程結束後站起來。
    pub(super) fn avatar_posture(&mut self) {
        let scripted = self.scripts.iter().any(|r| r.on_avatar());
        let waiting = !self.calls.is_empty() || scripted;
        let Ok(l) = &mut self.data else { return };
        let r = &l.renderer;
        let Some(a) = l.map.npcs.first_mut() else { return };
        if let Some(ticks) = self.rt.dying {
            if a.props[3] > 0 && !waiting {
                self.rt.dying = None;
            } else if ticks > 200 && !waiting {
                // 死亡 usecode 沒把人救回來（不該發生）：原地恢復。
                a.props[3] = a.props[0].max(10);
                self.rt.dying = None;
            } else {
                self.rt.dying = Some(ticks.saturating_add(1));
            }
        }
        let lying = a.facing + 13;
        if self.rt.dying.is_some() || a.out_cold() {
            self.fainted = true;
            if a.frame != lying && r.has_frame(a.shape, lying) {
                a.frame = lying;
                l.map.sync_npc_objects();
                self.dirty = true;
            }
        } else if std::mem::take(&mut self.fainted) {
            a.stand(&|s, f| r.has_frame(s, f));
            l.map.sync_npc_objects();
            self.dirty = true;
        }
    }

    /// 聖者現在能不能行動。
    pub(super) fn avatar_down(&self) -> bool {
        self.rt.dying.is_some() || self.napping.is_some() || self.data.as_ref().is_ok_and(|l| l.map.npcs.first().is_some_and(|a| a.out_cold()))
    }

    /// usecode 執行完後處理死亡與復活（物品清單套回之後才能動）。
    pub(super) fn settle_deaths(&mut self, cx: &mut Context<Self>) {
        for num in std::mem::take(&mut self.rt.deaths) {
            self.bury(num, cx);
        }
        let revived = std::mem::take(&mut self.rt.revivals);
        if !revived.is_empty() {
            for (num, body) in revived {
                self.resurrect(num, body);
            }
            self.sync_party(cx);
        }
        for minutes in std::mem::take(&mut self.rt.slept) {
            self.pass_time(minutes, cx);
        }
        for (who, to) in std::mem::take(&mut self.moves) {
            let avatar = who.is_none_or(|n| n == 0);
            let from = self.data.as_ref().ok().and_then(|l| l.map.npcs.first().map(|a| (a.cur.0 as i32, a.cur.1 as i32)));
            self.relocate(who, to);
            let Some(from) = from.filter(|_| avatar) else { continue };
            let Ok(l) = &mut self.data else { continue };
            let Some(at) = l.map.npcs.first().map(|a| (a.cur.0 as i32, a.cur.1 as i32, a.tz as i32)) else { continue };
            // 傳送到遠處：原地的怪物跟著區塊丟掉（Exult 的暫時物件）。
            if rexult_data::map::delta(from.0, at.0).abs().max(rexult_data::map::delta(from.1, at.1).abs()) > 48 {
                for n in l.map.npcs.iter_mut().skip(l.base_npcs) {
                    if rexult_data::map::delta(at.0, n.cur.0.into()).abs().max(rexult_data::map::delta(at.1, n.cur.1.into()).abs()) > 48 {
                        n.unused = true;
                    }
                }
            }
            self.arrive_eggs(at, from, cx);
        }
        if std::mem::take(&mut self.guards_wanted) {
            self.call_guards(None, false, cx);
        }
        self.start_walks();
        for npc in std::mem::take(&mut self.runs) {
            let slot = self.slot;
            if let Ok(l) = &mut self.data {
                l.map.run_schedule(npc, slot, &l.col);
                self.dirty = true;
            }
        }
        if std::mem::take(&mut self.restart) {
            // Exult 回到標題畫面重新開始；這裡回到這次遊戲剛開始的狀態，不動存檔。
            if let Some(start) = self.opening.clone() {
                self.apply_save(start, cx);
                if self.opening_needs_setup {
                    self.begin_opening_scene(cx);
                }
                self.status = "你在離開 Trinsic 前死去，遊戲重新開始".into();
            }
        }
    }
}
