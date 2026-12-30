//! 法術書與施法：`avatar_book`、`open_spellbook`、`toggle_spells`、`cast_spell`、`casting_tick`。

use super::*;

impl GameView {
    /// 身上（含袋子裡）的第一本法術書。
    pub(super) fn avatar_book(&self) -> Option<&Item> {
        flatten(&self.inventory).1.iter().find_map(|p| node(&self.inventory, p).filter(|i| i.shape == 761))
    }

    pub(super) fn avatar_book_mut(&mut self) -> Option<&mut Item> {
        let path = flatten(&self.inventory).1.into_iter().find(|p| node(&self.inventory, p).is_some_and(|i| i.shape == 761))?;
        let (&last, parent) = path.split_last()?;
        list_mut(&mut self.inventory, parent)?.get_mut(last)
    }

    pub(super) fn open_spellbook(&mut self, cx: &mut Context<Self>) {
        if self.avatar_book().is_some() {
            // 與 Exult 相同：打開時翻到書籤那一頁。
            if let Some(b) = self.spell_bookmark {
                self.spell_page = usize::from(b / 8);
            }
            self.show_spells = true;
            self.raise(Win::Spells);
        } else {
            self.status = "身上沒有法術書".into();
        }
        cx.notify();
    }

    pub(super) fn toggle_spells(&mut self, cx: &mut Context<Self>) {
        if self.show_spells {
            self.show_spells = false;
            cx.notify();
        } else {
            self.open_spellbook(cx);
        }
    }

    /// 聖者的性別決定外形、臉與 usecode 的 `is_pc_female`。
    pub(super) fn set_gender(&mut self, female: bool, cx: &mut Context<Self>) {
        self.female = female;
        if let Ok(l) = &mut self.data {
            let r = &l.renderer;
            if let Some(a) = l.map.npcs.first_mut() {
                a.shape = if female { 989 } else { 721 };
                a.stand(&|s, f| r.has_frame(s, f));
            }
            l.map.sync_npc_objects();
        }
        self.talk.update(cx, |t, _| t.set_female(female));
        self.dirty = true;
        cx.notify();
    }

    /// 單擊／設書籤時顯示該法術的名稱、法力消耗與藥材明細。
    pub(super) fn describe_spell(&mut self, spell: usize) {
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let circle = spell / 8 + 1;
        let cost = spells::mana_cost(kind, spell);
        let ring = self.worn.iter().any(|w| w.1 == 296).then(|| self.inventory.iter().find(|i| i.shape == 296).map(|i| (i.shape, i.frame))).flatten();
        let need = if spells::reagent_ring(kind, ring) { Vec::new() } else { spells::reagents(kind, spell) };
        let name = self.data.as_ref().ok().and_then(|l| l.misc_names.get(spell).filter(|s| !s.is_empty()).cloned()).unwrap_or_else(|| format!("第 {circle} 圈法術 #{}", spell % 8 + 1));
        let reagents = if need.is_empty() {
            "無需藥材".to_string()
        } else {
            let parts: Vec<String> = need.iter().map(|&f| self.object_name(spells::REAGENT_SHAPE, f, None, 1)).collect();
            format!("藥材：{}", parts.join("、"))
        };
        let missing = spells::missing(&self.inventory, &need);
        let lack = if missing.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = missing.iter().map(|&f| self.object_name(spells::REAGENT_SHAPE, f, None, 1)).collect();
            format!("（缺：{}）", parts.join("、"))
        };
        self.status = format!("{name}｜第 {circle} 圈｜MP {cost}｜{reagents}{lack}").into();
    }

    /// 施法（條件與消耗同 Exult）：等級、法力、藥材都夠才放得出來。
    pub(super) fn cast_spell(&mut self, spell: usize, cx: &mut Context<Self>) {
        if self.avatar_down() {
            return;
        }
        if self.weather.0 == 3 {
            self.status = "魔法風暴：法術失效".into();
            cx.notify();
            return;
        }
        if self.talking || self.session.is_some() {
            return;
        }
        let kind = if self.is_si { GameKind::SerpentIsle } else { GameKind::BlackGate };
        let circle = (spell / 8) as i64;
        let cost = spells::mana_cost(kind, spell);
        // `worn` 只記 shape：戴的是背包裡第一個同款的（`toggle_equip` 保證）。
        let ring = self.worn.iter().any(|w| w.1 == 296).then(|| self.inventory.iter().find(|i| i.shape == 296).map(|i| (i.shape, i.frame))).flatten();
        let need = if spells::reagent_ring(kind, ring) { Vec::new() } else { spells::reagents(kind, spell) };
        let Ok(l) = &self.data else { return };
        let Some(a) = l.map.npcs.first() else { return };
        let (mana, level) = (a.props[5], combat::level_of(a.props[8]));
        let (x, y, z) = (a.cur.0, a.cur.1, a.tz);
        let missing = spells::missing(&self.inventory, &need);
        let problem = if !contains_shape(&self.inventory, 761) {
            Some("需要法術書（背包裡沒有）".to_string())
        } else if level < circle {
            Some(format!("等級不夠（第 {circle} 圈需要 {circle} 級，現在 {level} 級）"))
        } else if mana < cost {
            Some(format!("法力不足（需要 {cost}，現有 {mana}）"))
        } else if !self.talk.read(cx).has_function(0x640 + spell as u32) {
            // 放不出來就不扣藥材與法力。
            Some("這個法術無法施放".to_string())
        } else if !missing.is_empty() {
            let names: Vec<String> = missing.iter().map(|&f| self.object_name(spells::REAGENT_SHAPE, f, None, 1)).collect();
            Some(format!("缺少藥材：{}", names.join("、")))
        } else {
            None
        };
        if let Some(p) = problem {
            self.status = p.into();
            cx.notify();
            return;
        }
        // 施法時闔上法術書（Exult），不然等目標時它會擋在前面。
        self.show_spells = false;
        for &f in &need {
            if let Some((parent, n)) = spells::take_one(&mut self.inventory, f) {
                fix_open(&mut self.open, &ContRef { root: Root::Inv, path: parent }, n);
            }
        }
        if let Ok(l) = &mut self.data {
            if let Some(a) = l.map.npcs.first_mut() {
                a.props[5] -= cost;
            }
        }
        // Exult 施法時會把視窗全部收起來。
        self.close_all();
        self.status = format!("施放第 {} 圈法術 #{}", circle, spell % 8 + 1).into();
        // 施法的樣子：第一步動作開始就在手上疊出施法影格，script 跑完再留一下（Exult `begin_casting`）。
        if let Ok(l) = &mut self.data {
            if let Some(a) = l.map.npcs.first_mut() {
                (a.cast, a.cast_age, a.cast_shape) = (1, 0, rexult_data::state::CASTING_SHAPE);
            }
        }
        self.run_function(0x640 + spell as u16, (x, y, z), (0, 0), 1, Caller::Npc(0), cx);
    }

    /// 施法影格的進退（Exult `Usecode_script::handle_event`、`Actor::end_casting_mode`）：
    /// 有 script 在跑就顯示；script 結束後再留 2 個 tick；開始後 8 個 tick 都沒有 script（法術沒有動作）就放棄。
    pub(super) fn casting_tick(&mut self) {
        let Ok(l) = &mut self.data else { return };
        for (i, n) in l.map.npcs.iter_mut().enumerate().filter(|(_, n)| n.cast != 0) {
            let busy = self.scripts.iter().any(|r| r.target == scripts::Target::Npc(i) && !r.script.done());
            match (n.cast, busy) {
                (1, true) => (n.cast, n.cast_age) = (2, 0),
                (2, true) => n.cast_age = 0,
                (_, false) => {
                    n.cast_age += 1;
                    if n.cast_age > if n.cast == 2 { 2 } else { 8 } {
                        (n.cast, n.cast_age) = (0, 0);
                    }
                }
                _ => {}
            }
        }
    }

    /// 執行 script 排定的 usecode 呼叫。
    pub(crate) fn run_call(&mut self, c: scripts::Call, cx: &mut Context<Self>) {
        let who = match (c.npc, &self.data) {
            (Some(n), _) => Caller::Npc(n),
            (None, Ok(l)) => {
                let (x, y, z) = c.at;
                let ci = (y as usize / 16) * 192 + x as usize / 16;
                let found = l.map.objects[ci].iter().position(|o| o.kind != rexult_data::map::ObjKind::Npc && (o.tx, o.ty, o.tz, o.shape) == (x, y, z, c.shape));
                found.map_or(Caller::Egg, |i| Caller::Object(ci, i))
            }
            _ => Caller::Egg,
        };
        // 排隊等著的時候怪物可能已經死了。
        if let (Some(n), Ok(l)) = (c.npc, &self.data) {
            // 打死的那一下照樣要跑武器的 usecode（Exult 在扣血之後才呼叫）。
            if n >= l.base_npcs && l.map.npcs.get(n).is_none_or(|m| m.unused && c.event != scripts::WEAPON_HIT) {
                return;
            }
        }
        self.run_function(c.function, c.at, (c.shape, c.frame), c.event, who, cx);
    }

    pub(super) fn run_function(&mut self, fun: u16, (x, y, z): (u16, u16, u8), (shape, frame): (u16, u8), event: i64, who: Caller, cx: &mut Context<Self>) {
        use rexult_data::map::ObjKind;
        if self.talking || self.session.is_some() || !self.talk.read(cx).has_function(fun as u32) {
            return;
        }
        let Ok(l) = &self.data else { return };
        let far = self.talk.read(cx).teleport_targets(fun as u32);
        let (map_objs, mut base) = snapshot(&l.map, (x as i32, y as i32), &far);
        let mut map = map_objs;
        let object = match who {
            Caller::Object(ci, i) => map.iter().position(|&(c, j, _)| (c, j) == (ci, i)),
            _ => None,
        };
        // 蛋本身：放在快照最後，對應的世界位置用 Npc 當作「不套回」的記號。
        let egg_idx = if let Some(k) = object {
            k
        } else if let Caller::Npc(n) = who {
            (1 << 30) + n
        } else {
            // usecode 蛋的 quality 是 data1 低位元組，傳送陷阱靠它找目的地。
            let data1 = l.map.eggs.iter().find(|g| (g.tx, g.ty, g.tz, g.shape, g.data2) == (x, y, z, shape, fun)).map_or(0, |g| g.data1);
            let me = egg_object((x, y, z), shape, frame, data1);
            // 快照裡已經有這顆蛋就用它，免得附近搜尋找到兩顆。
            let same = |o: &rexult_data::vm::WorldObj, m: &(usize, usize, ObjKind)| m.2 == ObjKind::Npc && (o.pos, o.shape, o.frame) == (me.pos, me.shape, me.frame);
            let exact = base.iter().zip(&map).position(|(o, m)| same(o, m) && o.quality == me.quality);
            exact.or_else(|| base.iter().zip(&map).position(|(o, m)| same(o, m))).unwrap_or_else(|| {
                map.push((0, 0, ObjKind::Npc));
                base.push(me);
                base.len() - 1
            })
        };
        let mut npc_pos: Vec<(usize, (i64, i64, i64))> = l.map.npcs.iter().filter(|n| !n.unused && n.shape != 0).map(|n| (n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64))).collect();
        // 剛被打死的目標也要讓 usecode 查得到位置。
        if let Caller::Npc(n) = who {
            if let Some(n) = l.map.npcs.get(n).filter(|n| n.unused) {
                npc_pos.push((n.num, (n.cur.0 as i64, n.cur.1 as i64, n.tz as i64)));
            }
        }
        let hour = (self.clock / 60) as i64;
        self.session = Some(ObjSession { inv: None, inv_item: None, map, base: base.clone(), chained: self.from_script });
        let conts = self.push_items(cx);
        self.push_props(cx);
        if let Some(reach) = self.reach_check() {
            self.talk.update(cx, |t, _| t.set_reach(reach));
        }
        let minute = i64::from(self.clock % 60);
        self.talk.update(cx, |t, _| {
            t.set_minute(minute);
            t.start_object((egg_idx, fun as u32, event), base, &npc_pos, hour, conts);
        });
        if self.talk.read(cx).active() {
            self.talking = true;
            if self.talk.read(cx).targeting() {
                self.status = "請在地圖上點選目標（Esc 取消）".into();
            }
        } else {
            self.finish_object(cx);
        }
        cx.notify();
    }
}
