//! 裝備、防護、光源、攻擊模式與亂數輔助方法。

use super::*;

impl GameView {
    /// 主角的防護值：背包裡最好的 4 件護甲相加（簡化的自動穿戴）。
    pub(super) fn avatar_prot(&self) -> i64 {
        let Ok(l) = &self.data else { return 0 };
        armor_of(&l.armor, self.worn_shapes().into_iter())
    }

    /// 聖者頭上是山（Exult `is_in_dungeon`）。
    pub(super) fn avatar_in_dungeon(&self) -> bool {
        let Ok(l) = &self.data else { return false };
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        self.lift_cutoff != 255 && l.map.npcs.first().is_some_and(|a| l.map.in_dungeon(kind, &l.infos, (a.cur.0, a.cur.1, a.tz)))
    }

    /// 聖者周圍的亮度：隊伍身上點著的東西，加上附近地上的燈和火。
    pub(super) fn light_around(&self, l: &Loaded, (ax, ay): (u16, u16), lift_cutoff: u8, dungeon: bool) -> u32 {
        use rexult_data::light::{brightness, strength};
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let lit = |shape: u16, frame: u8, x: u16, y: u16| {
            strength(brightness(kind, shape, frame), rexult_data::map::delta(ax.into(), x.into()).unsigned_abs() as u16, rexult_data::map::delta(ay.into(), y.into()).unsigned_abs() as u16)
        };
        // 隊伍裡的人只算拿著、穿著的；掛在腰帶上的不算（Exult `refigure_gear`）。
        let mine: u32 =
            self.worn.iter().filter(|w| w.0 != rexult_data::monsters::slot::BELT).filter_map(|w| self.inventory.iter().find(|i| i.shape == w.1)).map(|i| lit(i.shape, i.frame, ax, ay)).sum();
        let party: u32 = l
            .map
            .npcs
            .iter()
            .skip(1)
            .filter(|n| n.follow && !n.unused)
            .flat_map(|n| {
                self.npc_worn(&n.items).into_iter().filter(|w| w.0 != rexult_data::monsters::slot::BELT).filter_map(|(_, at)| n.items.get(at)).map(|i| lit(i.shape, i.frame, n.cur.0, n.cur.1))
            })
            .sum();
        let (cx, cy) = (ax as usize / 16, ay as usize / 16);
        let ground: u32 = rexult_data::map::chunks_near(cx as i32 * 16 + 8, cy as i32 * 16 + 8, 32)
            .flat_map(|c| l.map.objects.get(c).into_iter().flatten())
            .filter(|o| o.kind != rexult_data::map::ObjKind::Npc && o.tz < lift_cutoff)
            // 地城裡只算地城裡的燈，外面只算外面的；燈只看平面位置，掛多高不管（Exult `is_dungeon`）。
            .filter(|o| brightness(kind, o.shape, o.frame) > 0 && l.map.in_dungeon(kind, &l.infos, (o.tx, o.ty, 0)) == dungeon)
            .map(|o| lit(o.shape, o.frame, o.tx, o.ty))
            .sum();
        mine + party + ground
    }

    /// 仍在背包裡的穿戴物 shape。
    pub(super) fn worn_shapes(&self) -> Vec<u16> {
        self.worn.iter().filter(|w| self.inventory.iter().any(|i| i.shape == w.1)).map(|w| w.1).collect()
    }

    /// 依 `READY.DAT` 自動穿戴：每個欄位挑防護／傷害最高的；雙手武器與單手互斥。
    pub(super) fn auto_equip(&mut self) {
        use rexult_data::monsters::slot::*;
        let Ok(l) = &self.data else { return };
        let mut cand: Vec<(i64, u8, u16)> = self
            .inventory
            .iter()
            .filter_map(|i| {
                let s = i.shape;
                let sl = *l.ready.get(&s)?;
                (sl != NONE).then(|| (l.weapons.get(&s).copied().unwrap_or(0).max(l.armor.get(&s).copied().unwrap_or(0)) as i64, sl, s))
            })
            .collect();
        cand.sort_by_key(|a| std::cmp::Reverse(a.0));
        self.worn.clear();
        for (_, sl, s) in cand {
            let busy = |w: &[(u8, u16)], x: u8| w.iter().any(|e| e.0 == x);
            let ok = match sl {
                BOTH => !busy(&self.worn, LHAND) && !busy(&self.worn, RHAND) && !busy(&self.worn, BOTH),
                LHAND | RHAND => !busy(&self.worn, sl) && !busy(&self.worn, BOTH),
                _ => !busy(&self.worn, sl),
            };
            if ok {
                self.worn.push((sl, s));
            }
        }
    }

    /// 穿上或脫下背包第 `n` 件。
    pub(super) fn toggle_equip(&mut self, n: usize, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        use rexult_data::monsters::slot::{clashes, NAMES, NONE};
        let Some((shape, frame, quality)) = self.inventory.get(n).map(|i| (i.shape, i.frame, i.quality)) else { return };
        let name = self.object_name(shape, frame, Some(quality), 1);
        // 同款有好幾件時，要穿的那件排到最前面（`worn` 只記 shape，取第一件）。
        let first = self.inventory.iter().position(|i| i.shape == shape).unwrap_or(n);
        let Ok(l) = &self.data else { return };
        let sl = l.ready.get(&shape).copied().unwrap_or(NONE);
        if sl == NONE {
            self.status = format!("{name}不能穿戴").into();
        } else if n == first && self.worn.iter().any(|w| w.1 == shape) {
            self.worn.retain(|w| w.1 != shape);
            self.status = format!("脫下了{name}").into();
        } else {
            self.worn.retain(|w| !clashes(sl, w.0));
            self.worn.retain(|w| w.1 != shape);
            self.worn.push((sl, shape));
            // 容器不換位置：開著的袋子視窗是用索引記的。
            if l.infos.get(shape).class != 6 {
                self.inventory.swap(first, n);
            }
            self.status = format!("裝備了{name}（{}）", NAMES[sl as usize]).into();
        }
        cx.notify();
    }

    pub(super) fn hp_text(&self) -> String {
        self.data
            .as_ref()
            .ok()
            .and_then(|l| l.map.npcs.first())
            .map_or(String::new(), |a| format!("HP {}/{}　MP {}/{}　防護 {}", a.props[3], a.props[0].max(a.props[3]), a.props[5], a.props[6], self.avatar_prot()))
    }

    pub(super) fn rand(&mut self, n: u32) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % n.max(1) as u64) as u32
    }

    /// 換編號 `num` 的攻擊方式。usecode 虛擬機的那份為準，NPC 身上的給戰鬥和按鈕看。
    pub(super) fn set_mode(&mut self, num: usize, mode: u8, cx: &mut Context<Self>) {
        self.talk.update(cx, |t, _| t.set_attack_mode(num, mode));
        if let Some(n) = self.data.as_mut().ok().and_then(|l| l.map.npcs.iter_mut().find(|n| n.num == num)) {
            n.attack_mode = mode;
        }
    }

    /// 人物視窗上的戰鬥模式按鈕（`GUMPS.VGA` 12，影格就是模式）。按一下換下一個；手動只有聖者能選。
    pub(super) fn mode_button(&mut self, num: usize, origin: (f32, f32), cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let at = if self.is_si { (75.0, 140.0) } else { (48.0, 132.0) };
        self.mode_button_xy(num, at, origin, cx)
    }

    /// 同 [`Self::mode_button`]，按鈕放在 gump 內 `(ax, ay)`。
    pub(super) fn mode_button_xy(&mut self, num: usize, (ax, ay): (f32, f32), (ox, oy): (f32, f32), cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let k = self.scale as f32;
        let mode = self.data.as_ref().ok()?.map.npcs.iter().find(|n| n.num == num)?.attack_mode;
        let (im, w, h, xl, ya) = self.gump_art.get(true, 12, mode)?;
        let count = if num == 0 { 10 } else { 9 };
        let button = div()
            .id(("combat-mode", num * 16 + self.cur_win.num()))
            .absolute()
            .left(px(ox + ax * k - xl))
            .top(px(oy + ay * k - ya))
            .w(px(w))
            .h(px(h))
            .cursor_pointer()
            .child(img(im).w(px(w)).h(px(h)))
            .on_click(cx.listener(move |t, _, _, cx| {
                let next = (mode + 1) % count;
                t.set_mode(num, next, cx);
                t.status = format!("攻擊方式：{}", MODE_NAMES.get(usize::from(next)).copied().unwrap_or("")).into();
                cx.notify();
            }));
        Some(button.into_any_element())
    }

    /// 手上最強的武器能打多遠；遠程武器要有彈藥。
    pub(super) fn weapon_reach(&self) -> Option<Reach> {
        let l = self.data.as_ref().ok()?;
        let best = self.wielded_weapon();
        let mut reach = Reach { range: 2, ammo: None, thrown: None };
        if let Some(ws) = best {
            let bomb = l.explosives.contains_key(&ws);
            if let Some(sh) = l.shots.get(&ws).filter(|s| (1..=2).contains(&s.uses) && (s.range > 2 || bomb)) {
                reach.thrown = self.inventory.iter().position(|i| i.shape == ws);
                if reach.thrown.is_some() {
                    reach.range = (sh.range as i32).clamp(2, 12);
                    // 爆炸性的投擲物資料裡射程是 0：照 Exult 用力量與戰鬥值的較小者算（好投擲的加倍）。
                    if bomb {
                        let arm = l.map.npcs.first().map_or(0, |a| a.props[0].min(a.props[4]));
                        let thrown = arm * i64::from(sh.uses);
                        reach.range = thrown.clamp(2, 31).max(i64::from(sh.range)) as i32;
                    }
                }
            }
            // 法杖之類不用彈藥的遠程武器，射程照表。
            if let Some(sh) = l.shots.get(&ws).filter(|s| s.uses == 3 && s.ammo == -2) {
                reach.range = (sh.range as i32).clamp(2, 16);
            }
            if let Some(sh) = l.shots.get(&ws).filter(|s| s.uses == 3 && s.ammo > 0) {
                let fam = sh.ammo as u16;
                reach.ammo = self.inventory.iter().position(|i| l.ammo_family.get(&i.shape) == Some(&fam));
                if reach.ammo.is_some() {
                    reach.range = (sh.range as i32).clamp(2, 16);
                }
            }
        }
        Some(reach)
    }
}
