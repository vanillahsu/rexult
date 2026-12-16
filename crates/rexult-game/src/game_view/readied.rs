//! 穿上、脫下裝備的 usecode 事件（事件 5／6，Exult `Actor::call_readied_usecode`），聖者與隊友都算。

use std::collections::HashSet;

use gpui_kit::Context;
use rexult_data::{game::GameKind, items};

use super::{ContRef, GameView, Root};

const READIED: i64 = 5;
pub(super) const UNREADIED: i64 = 6;
/// 蛇島的黑劍：不在聖者身上時它的 usecode 會把自己送回來。
pub(super) const BLACK_SWORD: u16 = 806;

impl GameView {
    fn has_readied_event(&self, shape: u16) -> bool {
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        items::has_readied_usecode(kind, shape)
    }

    /// 聖者、隊友，以及穿戴紀錄裡的人現在穿著的（只列有事件的外形）。
    fn wearers(&self) -> Vec<(usize, Vec<u16>)> {
        let mut out = vec![(0, self.worn.iter().map(|w| w.1).filter(|&s| self.has_readied_event(s)).collect())];
        let Ok(l) = &self.data else { return out };
        for n in l.map.npcs.iter().take(l.base_npcs).filter(|n| n.num > 0) {
            let party = n.follow && !n.unused;
            if !party && !self.was_worn.iter().any(|w| w.0 == n.num) {
                continue;
            }
            let worn = if n.unused { Vec::new() } else { self.npc_worn(&n.items).into_iter().filter_map(|(_, i)| n.items.get(i).map(|it| it.shape)).filter(|&s| self.has_readied_event(s)).collect() };
            out.push((n.num, worn));
        }
        out
    }

    /// 比對穿戴的變化；一次處理一件，回傳有沒有呼叫。剛讀檔時紀錄是空的，等於重跑
    /// Exult 的 `init_readied`；之後才入隊的人身上原有的東西不算剛穿上。
    pub(super) fn readied_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let now = self.wearers();
        match &mut self.worn_seen {
            Some(seen) => {
                for (num, shapes) in &now {
                    if seen.insert(*num) {
                        self.was_worn.extend(shapes.iter().map(|&s| (*num, s)));
                    }
                }
            }
            None => self.worn_seen = Some(now.iter().map(|w| w.0).collect::<HashSet<_>>()),
        }
        let worn = |w: (usize, u16)| now.iter().any(|(num, shapes)| *num == w.0 && shapes.contains(&w.1));
        let (who, event) = if let Some(&w) = self.was_worn.iter().find(|&&w| !worn(w)) {
            self.was_worn.retain(|&x| x != w);
            (w, UNREADIED)
        } else if let Some(w) = now.iter().flat_map(|(num, shapes)| shapes.iter().map(|&s| (*num, s))).find(|w| !self.was_worn.contains(w)) {
            self.was_worn.push(w);
            (w, READIED)
        } else {
            return false;
        };
        self.call_readied(who, event, cx)
    }

    /// 清單 `from` 第 `n` 件是穿著的話，從穿戴紀錄拿掉並回傳 `true`。
    pub(super) fn forget_readied(&mut self, from: &ContRef, n: usize) -> bool {
        if !from.path.is_empty() {
            return false;
        }
        let num = match from.root {
            Root::Inv => 0,
            Root::Npc(num) => num,
            Root::World(_) => return false,
        };
        let Some(shape) = self.list(from).get(n).map(|i| i.shape) else { return false };
        // 聖者穿著的是同外形的第一件；隊友照欄位推算。
        let worn = match from.root {
            Root::Npc(_) => self.npc_worn(self.list(from)).iter().any(|w| w.1 == n),
            _ => self.list(from).iter().position(|i| i.shape == shape) == Some(n),
        };
        if !worn || !self.was_worn.contains(&(num, shape)) {
            return false;
        }
        self.was_worn.retain(|&x| x != (num, shape));
        true
    }

    /// 穿在身上的東西要離開前先脫下：usecode 會問它在誰身上，離開後就問不到了，
    /// 隱形戒指之類的效果會拿不掉。
    pub(super) fn unready_before(&mut self, from: &ContRef, n: usize, cx: &mut Context<Self>) {
        let Some(shape) = self.list(from).get(n).map(|i| i.shape) else { return };
        if self.forget_readied(from, n) {
            let num = if let Root::Npc(num) = from.root { num } else { 0 };
            self.call_readied((num, shape), UNREADIED, cx);
        }
    }

    fn call_readied(&mut self, (num, shape): (usize, u16), event: i64, cx: &mut Context<Self>) -> bool {
        if !self.has_readied_event(shape) || !self.talk.read(cx).has_usecode(shape) {
            return false;
        }
        let root = if num == 0 { Root::Inv } else { Root::Npc(num) };
        let Some(n) = self.list(&ContRef::top(root)).iter().position(|i| i.shape == shape) else { return false };
        self.use_item_event(root, vec![n], event, cx);
        true
    }

    /// 黑劍飛回來以後：手空著就握回去（Exult `Actor::add` 先找能穿的位置）。
    pub(super) fn take_back_sword(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.inventory.iter().position(|i| i.shape == BLACK_SWORD) else { return };
        if self.worn.iter().any(|w| w.1 == BLACK_SWORD) {
            return;
        }
        use rexult_data::monsters::slot::{clashes, NONE};
        let Ok(l) = &self.data else { return };
        let slot = l.ready.get(&BLACK_SWORD).copied().unwrap_or(NONE);
        if slot != NONE && !self.worn.iter().any(|w| clashes(slot, w.0)) {
            self.toggle_equip(n, cx);
        }
    }
}
