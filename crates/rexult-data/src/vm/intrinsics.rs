//! Usecode intrinsic 分派與物件／NPC 查詢輔助。

use super::*;

impl Vm {
    /// 把 usecode 的物件／NPC 參考解成 NPC 編號（Exult `get_item`）。
    pub(super) fn npc_of(&self, v: &Value) -> Option<usize> {
        let e = v.elem0();
        match e {
            Value::Ptr(n) => Some(n as usize).filter(|&n| n < self.npcs.len()),
            Value::Int(0) | Value::Undef => None,
            Value::Int(-356) => (!self.npcs.is_empty()).then_some(0),
            // 負數是真正的 NPC 或代號（-356 聖者、-357 隊伍……），不能指到排在後面的怪物。
            Value::Int(x) if x < 0 && -x < self.monster_base.map_or(self.npcs.len(), |b| b.min(self.npcs.len())) as i64 => Some((-x) as usize),
            Value::Int(x) if (0..0x400).contains(&x) && !matches!(v, Value::Array(_)) => {
                // 特例：值等於呼叫者外形時，指呼叫者本身。
                match self.frames.last().map(|f| &f.caller) {
                    Some(Value::Ptr(n)) if self.npcs.get(*n as usize).is_some_and(|i| i.shape == x) => Some(*n as usize),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// 載入世界物件快照。
    pub fn load_objects(&mut self, objs: Vec<WorldObj>) {
        self.objs = objs;
        self.last_created = None;
        self.last_monster = None;
        self.held = None;
        self.held_by = None;
        self.held_at = None;
    }

    /// 世界物件在 usecode 裡的參考值。
    pub fn obj_ref(index: usize) -> Value {
        Value::Ptr(OBJ_BASE + index as i32)
    }

    /// `v` 和聖者在兩個方向上各差幾格。
    fn apart(&self, v: &Value) -> Option<(i64, i64)> {
        let (x, y, _) = self.pos_of(v)?;
        let (ax, ay, _) = self.pos_of(&Value::Int(-356))?;
        Some((delta(ax, x).abs(), delta(ay, y).abs()))
    }

    pub(super) fn obj_of(&self, v: &Value) -> Option<usize> {
        match v.elem0() {
            Value::Ptr(n) if n >= OBJ_BASE => Some((n - OBJ_BASE) as usize).filter(|&i| i < self.objs.len()),
            _ => None,
        }
    }

    /// 引數若是 `[x, y, z]` 就是位置，否則取物件／NPC 的位置。
    pub(super) fn pos_of(&self, v: &Value) -> Option<(i64, i64, i64)> {
        if let Value::Array(a) = v {
            // `click_on_item` 的結果 `[物件或 0, x, y, z]`（Exult `get_position`）。
            if let [_, x, y, z] = a.as_slice() {
                if matches!((x, y, z), (Value::Int(_), Value::Int(_), Value::Int(_))) {
                    return Some((x.int(), y.int(), z.int()));
                }
            }
            if a.len() >= 2 && a.iter().all(|x| matches!(x, Value::Int(_))) {
                return Some((a[0].int(), a[1].int(), a.get(2).map_or(0, |z| z.int())));
            }
        }
        if let Some(i) = self.obj_of(v) {
            return Some(self.objs[i].pos);
        }
        self.npc_of(v).map(|n| self.npcs[n].pos)
    }

    /// 在 `center` 附近 `dist` 格內找 `shape`（-359 = 任何）的世界物件與 NPC，由近到遠。
    pub(super) fn find_near(&self, center: (i64, i64, i64), shape: i64, dist: i64, include_npcs: bool, include_eggs: bool) -> Vec<Value> {
        let cheb = |p: (i64, i64, i64)| cheb(p, center);
        let mut found: Vec<(i64, Value)> = Vec::new();
        for (i, o) in self.objs.iter().enumerate() {
            // 背包或容器裡的東西（暫存物件）不在地上：Exult 的 `find_nearby` 看不到。
            if o.removed || (o.created && !o.placed) || (shape >= 0 && o.shape as i64 != shape) || self.transient.contains_key(&i) {
                continue;
            }
            if !include_eggs && matches!(o.shape, 200 | 275) {
                continue;
            }
            let d = cheb(o.pos);
            if d <= dist {
                found.push((d, Value::Ptr(OBJ_BASE + i as i32)));
            }
        }
        if include_npcs {
            for (n, info) in self.npcs.iter().enumerate() {
                if info.shape == 0 || (shape >= 0 && info.shape != shape) || info.pos == (0, 0, 0) {
                    continue;
                }
                let d = cheb(info.pos);
                if d <= dist {
                    found.push((d, Value::Ptr(n as i32)));
                }
            }
        }
        found.sort_by_key(|(d, _)| *d);
        found.into_iter().map(|(_, v)| v).collect()
    }

    /// 在 `target` 頭上浮出一句話（用 script 播，不打斷其他 script）。
    pub fn say_script(target: ScriptTarget, text: String) -> Event {
        Event::Script { target, ops: vec![Cell::Int(0x23), Cell::Int(0x52), Cell::Str(text)], delay: 1 }
    }

    pub(super) fn path_run(&mut self, npc: usize, to: (i64, i64, i64), func: i64, item: &Value, event: i64, always: bool) -> Value {
        // Exult 的權宜：蛇島鐵娘子（0x60a）就在旁邊時不必走，否則會一直重來。
        let at = self.npcs.get(npc).map_or((0, 0, 0), |n| n.pos);
        if self.game == GameKind::SerpentIsle && func == 0x60a && cheb(at, to) <= 1 {
            return Value::Int(1);
        }
        // Exult：主角沒有路過去就回傳失敗，劇情才會改試別的位置。
        // `always` 的走位走不到也要照樣呼叫函式（事件換成失敗），所以事件還是要送出。
        let blocked = npc == 0 && !self.world_changed && self.reach.as_ref().is_some_and(|r| !r(at, to, self.pos_of(item)));
        self.path_blocked = blocked && !always;
        if self.path_blocked {
            return Value::Int(0);
        }
        let run = self.script_target(item).map(|t| (func.clamp(0, 0xffff) as u16, t, event));
        self.events.push(Event::PathRun { npc, to, run, always });
        // 走到一半才走不下去的，由遊戲端呼叫失敗函式。
        Value::Int((!blocked).into())
    }

    pub(super) fn script_target(&self, v: &Value) -> Option<ScriptTarget> {
        self.obj_of(v).map(ScriptTarget::Obj).or_else(|| self.npc_of(v).map(ScriptTarget::Npc))
    }

    /// 把累積的 script 事件一口氣套到快照物件上（不看過程時用；NPC 的只保留說話）。
    pub fn finish_scripts(&mut self) {
        let events = std::mem::take(&mut self.events);
        for e in events {
            match e {
                Event::Script { target: ScriptTarget::Obj(i), ops, .. } => self.finish_script(i, ops),
                e => self.events.push(e),
            }
        }
    }

    /// 立刻跑完一個作用在快照物件 `i` 上的 script。
    pub fn finish_script(&mut self, i: usize, ops: Vec<Cell>) {
        if let Some(o) = self.objs.get_mut(i) {
            Script::new(ops).finish(&mut SnapshotObject(o));
        }
    }

    pub(super) fn name_of(&self, v: &Value) -> Option<String> {
        self.npc_of(v).map(|n| self.npcs[n].name.clone())
    }

    pub(super) fn call_intrinsic(&mut self, id: usize, argc: usize) -> Value {
        // parms[i] 是第 i 次 pop 的值，即第 i 個引數。
        let parms: Vec<Value> = (0..argc).map(|_| self.pop()).collect();
        let p = |i: usize| parms.get(i).cloned().unwrap_or(Value::Int(0));
        let name = self.game.intrinsic_name(id).unwrap_or("UNKNOWN");
        if self.trace {
            eprintln!("  [intrinsic {name}({:?})]", parms);
        }
        match name {
            "get_random" => {
                let n = p(0).int();
                Value::Int(if n == 0 { 0 } else { 1 + self.rand(n) })
            }
            "die_roll" => {
                let (mut lo, mut hi) = (p(0).int(), p(1).int());
                if lo > hi {
                    std::mem::swap(&mut lo, &mut hi);
                }
                Value::Int(lo + self.rand(hi - lo + 1))
            }
            "show_npc_face" | "show_npc_face0" | "show_npc_face1" => {
                let slot = match name {
                    "show_npc_face0" => 0,
                    "show_npc_face1" => 1,
                    _ => -1,
                };
                let arg = p(0);
                let shape = match arg.elem0() {
                    Value::Int(v) => {
                        let s = v.saturating_abs();
                        if s == 356 {
                            0
                        } else {
                            s
                        }
                    }
                    other => self.npc_of(&other).map_or(-1, |n| n as i64),
                };
                if shape >= 0 {
                    if self.game == GameKind::BlackGate {
                        if let Some(n) = self.npc_of(&arg) {
                            self.npcs[n].flags |= 1 << FLAG_MET;
                        }
                    }
                    self.events.push(Event::Face { shape, frame: p(1).int(), slot });
                }
                Value::Undef
            }
            "remove_npc_face0" | "remove_npc_face1" => {
                self.events.push(Event::RemoveFaceSlot { slot: usize::from(name == "remove_npc_face1") });
                Value::Undef
            }
            "change_npc_face0" | "change_npc_face1" => {
                self.events.push(Event::FaceFrame { slot: usize::from(name == "change_npc_face1"), frame: p(0).int() });
                Value::Undef
            }
            "remove_npc_face" => {
                let shape = match p(0).elem0() {
                    Value::Int(v) => v.saturating_abs(),
                    other => self.npc_of(&other).map_or(-1, |n| n as i64),
                };
                self.events.push(Event::RemoveFace { shape });
                Value::Undef
            }
            "add_answer" => {
                let items = match p(0) {
                    Value::Array(a) => a,
                    v => vec![v],
                };
                for it in items {
                    if let Some(s) = it.as_str().filter(|s| !s.is_empty() || matches!(it, Value::Str(_))) {
                        let s = s.to_string();
                        self.answers.retain(|a| *a != s);
                        self.answers.push(s);
                    }
                }
                Value::Undef
            }
            "remove_answer" => {
                let items = match p(0) {
                    Value::Array(a) => a,
                    v => vec![v],
                };
                for it in items {
                    if let Some(s) = it.as_str() {
                        if let Some(i) = self.answers.iter().position(|a| a == s) {
                            self.answers.remove(i);
                        }
                    }
                }
                Value::Undef
            }
            "push_answers" => {
                self.answer_stack.push(std::mem::take(&mut self.answers));
                Value::Undef
            }
            "pop_answers" => {
                self.answers = self.answer_stack.pop().unwrap_or_default();
                Value::Undef
            }
            "clear_answers" => {
                self.answers.clear();
                Value::Undef
            }
            "get_npc_name" => match p(0) {
                Value::Array(a) if !a.is_empty() => Value::Array(a.iter().filter_map(|v| self.name_of(v)).map(Value::Str).collect()),
                v => Value::Str(self.name_of(&v).unwrap_or_else(|| "??name??".into())),
            },
            "get_npc_number" => match self.npc_of(&p(0)) {
                Some(0) => Value::Int(-356),
                Some(n) => Value::Int(-(n as i64)),
                None => Value::Int(0),
            },
            "get_npc_object" => match p(0) {
                Value::Array(a) => Value::Array(a.iter().map(|v| self.npc_of(v).map_or(Value::Int(0), |n| Value::Ptr(n as i32))).collect()),
                v => self.npc_of(&v).map_or(Value::Int(0), |n| Value::Ptr(n as i32)),
            },
            "get_avatar_ref" => Value::Ptr(0),
            "is_npc" => Value::Int(self.npc_of(&p(0)).is_some() as i64),
            "is_dead" => Value::Int(self.npc_of(&p(0)).is_some_and(|n| self.npcs[n].flags & (1 << 4) != 0) as i64),
            "get_array_size" => Value::Int(match p(0) {
                Value::Array(a) => a.len() as i64,
                _ => 1,
            }),
            "game_day" => Value::Int(self.day),
            "game_hour" => Value::Int(self.hour),
            "game_minute" => Value::Int(self.minute),
            "part_of_day" => Value::Int(self.hour / 3),
            "get_item_flag" => {
                let f = p(1).int();
                if f == FLAG_SAILOR {
                    return self.sailor_ref();
                }
                if let Some(on) = self.barge_flag(&p(0), f) {
                    return Value::Int(on as i64);
                }
                if let (Some(i), FLAG_TEMPORARY) = (self.obj_of(&p(0)), f) {
                    return Value::Int(self.objs[i].temporary as i64);
                }
                if let Some(on) = self.derived_flag(&p(0), f) {
                    return Value::Int(on as i64);
                }
                Value::Int(self.npc_of(&p(0)).is_some_and(|n| (0..64).contains(&f) && self.npcs[n].flags >> f & 1 != 0) as i64)
            }
            "set_item_flag" | "clear_item_flag" => {
                let f = p(1).int();
                if f == FLAG_SAILOR {
                    self.sailor = (name == "set_item_flag").then(|| self.sailor_of(&p(0))).flatten();
                    return Value::Undef;
                }
                self.drive(&p(0), f, name == "set_item_flag");
                if let (Some(i), FLAG_TEMPORARY) = (self.obj_of(&p(0)), f) {
                    self.objs[i].temporary = name == "set_item_flag";
                }
                if let (Some(n), true) = (self.npc_of(&p(0)), (0..64).contains(&f)) {
                    if name == "set_item_flag" {
                        self.npcs[n].flags |= 1 << f;
                    } else {
                        self.npcs[n].flags &= !(1 << f);
                    }
                }
                Value::Undef
            }
            "get_npc_prop" => match self.npc_of(&p(0)) {
                // 10 是性別（1 是女性），不在屬性表裡。
                Some(n) if p(1).int() == PROP_SEX => Value::Int(i64::from(self.is_female(n))),
                Some(n) => Value::Int(self.npcs[n].props.get(p(1).int() as usize).copied().unwrap_or(0)),
                // 物件只有生命值（蛇島結局的蛇像靠這個）。
                None => Value::Int(match self.obj_of(&p(0)) {
                    Some(i) if p(1).int() == 3 && self.hp_shapes.contains(&self.objs[i].shape) => self.objs[i].quality as i64,
                    _ => 0,
                }),
            },
            "set_npc_prop" => {
                if self.npc_of(&p(0)).is_none() && p(1).int() == 3 {
                    if let Some(i) = self.obj_of(&p(0)) {
                        if self.hp_shapes.contains(&self.objs[i].shape) {
                            self.objs[i].quality = (i64::from(self.objs[i].quality) + p(2).int()).clamp(0, 255) as u8;
                        }
                        return Value::Int(1);
                    }
                }
                if let Some(n) = self.npc_of(&p(0)) {
                    // 性別是直接設定，不是加減（Exult）。
                    if p(1).int() == PROP_SEX {
                        self.set_female(n, p(2).int() != 0);
                        return Value::Int(1);
                    }
                    let i = p(1).int() as usize;
                    let mut delta = p(2).int();
                    if i == 8 {
                        // Exult：經驗值給一半；銀種子的獎勵在原始資料裡是溢位的負數。
                        if delta < 0 {
                            delta = if delta >= i64::from(i16::MIN) { i64::from(delta as u16) } else { 0 };
                        }
                        delta /= 2;
                    }
                    if let Some(&old) = self.npcs[n].props.get(i) {
                        crate::combat::set_prop(&mut self.npcs[n].props, i, old + delta);
                    }
                    return Value::Int(1);
                }
                Value::Undef
            }
            "get_item_shape" => match self.obj_of(&p(0)) {
                Some(i) => Value::Int(self.objs[i].shape as i64),
                None => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].shape)),
            },
            "get_item_frame" => Value::Int(match self.npc_of(&p(0)) {
                Some(n) => self.npcs[n].frame & 31,
                None => self.obj_of(&p(0)).map_or(0, |i| self.objs[i].frame as i64),
            }),
            "get_item_quality" => Value::Int(self.obj_of(&p(0)).map_or(0, |i| self.objs[i].quality as i64)),
            "get_item_quantity" => Value::Int(self.obj_of(&p(0)).map_or(0, |i| match self.entry_of(i).copied() {
                Some(e) if e.0 == crate::state::KEY_SHAPE => 1,
                Some(e) => e.2 as i64,
                // 世界物件：數量類的 quality 位元組是數量，其他就是一件。
                None if self.stacks.is_empty() || self.stacks.contains(&self.objs[i].shape) => self.objs[i].quality as i64,
                None => 1,
            })),
            "set_item_shape" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    let shape = p(1).int().clamp(0, 0x3ff) as u16;
                    self.world_changed |= self.objs[i].shape != shape;
                    self.objs[i].shape = shape;
                    if let Some(e) = self.entry_of(i) {
                        e.0 = shape;
                    }
                }
                Value::Int(1)
            }
            "set_item_frame" => {
                // 剛建出、遊戲端還沒生出來的怪物：改它出生時的影格。
                if let Some(n) = self.npc_of(&p(0)) {
                    let to = p(1).int().clamp(0, 255) as u8;
                    let mut unborn = false;
                    for e in &mut self.events {
                        if let Event::Spawn { npc, frame, .. } = e {
                            if *npc == n {
                                (*frame, unborn) = (to, true);
                            }
                        }
                    }
                    if !unborn {
                        self.pose(n, to, false);
                    }
                }
                if let Some(i) = self.obj_of(&p(0)) {
                    let frame = p(1).int().clamp(0, 255) as u8;
                    self.world_changed |= self.objs[i].frame != frame;
                    self.objs[i].frame = frame;
                    if let Some(e) = self.entry_of(i) {
                        e.1 = frame;
                    }
                }
                Value::Int(1)
            }
            "set_item_quality" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    let q = p(1).int().clamp(0, 255) as u8;
                    self.objs[i].quality = q;
                    if let Some(e) = self.entry_of(i) {
                        if e.0 == crate::state::KEY_SHAPE {
                            e.2 = q.max(1) as u16;
                        } else {
                            e.3 = q;
                        }
                    }
                }
                Value::Int(1)
            }
            "set_item_quantity" => {
                if let Some(i) = self.obj_of(&p(0)) {
                    let n = p(1).int().clamp(0, 255) as u8;
                    match self.entry_of(i) {
                        // 鑰匙的那個欄位是編號，不是數量。
                        Some(e) if e.0 == crate::state::KEY_SHAPE => {}
                        Some(e) => e.2 = n as u16,
                        None => self.objs[i].quality = n,
                    }
                }
                Value::Int(1)
            }
            "get_lift" => Value::Int(self.pos_of(&p(0)).map_or(0, |p| p.2)),
            "find_direction" | "direction_from" => match (self.pos_of(&p(0)), self.pos_of(&p(1))) {
                (Some(a), Some(b)) => {
                    // 0 北、1 東北、2 東、3 東南、4 南、5 西南、6 西、7 西北。
                    let (dx, dy) = (delta(a.0, b.0) as f64, delta(b.1, a.1) as f64);
                    let ang = dy.atan2(dx).to_degrees(); // 東 = 0°，北 = 90°
                    let oct = (((90.0 - ang) / 45.0).round() as i64).rem_euclid(8);
                    Value::Int(oct)
                }
                _ => Value::Int(0),
            },
            "get_distance" => match (self.pos_of(&p(0)), self.pos_of(&p(1))) {
                (Some(a), Some(b)) => Value::Int(cheb(a, b)),
                _ => Value::Int(0),
            },
            "move_object" => {
                // 整隊要先判斷：怪物登記後 `npc_of(-357)` 可能是某隻怪物。
                if let Some(to) = self.pos_of(&p(1)) {
                    if p(0).elem0() == Value::Int(-357) {
                        for n in std::iter::once(0).chain(self.party_list()) {
                            if let Some(info) = self.npcs.get_mut(n) {
                                info.pos = to;
                            }
                        }
                        self.events.push(Event::MoveParty { to });
                    } else if let Some(i) = self.obj_of(&p(0)) {
                        self.objs[i].pos = to;
                    } else if let Some(n) = self.npc_of(&p(0)) {
                        self.npcs[n].pos = to;
                        self.events.push(Event::MoveNpc { npc: n, to });
                    }
                }
                Value::Int(1)
            }
            "path_run_usecode" => {
                // (座標, 函式, 對象, 事件)：主角走過去。
                let Some(to) = self.pos_of(&p(0)) else { return Value::Int(0) };
                self.path_run(0, to, p(1).elem0().int(), &p(2), p(3).int(), false)
            }
            "si_path_run_usecode" => {
                // (NPC, 座標, 事件, 對象, 函式, 走不到也呼叫)。
                let (Some(npc), Some(to)) = (self.npc_of(&p(0)), self.pos_of(&p(1))) else { return Value::Undef };
                self.path_run(npc, to, p(4).elem0().int(), &p(3), p(2).int(), parms.len() > 5 && p(5).int() != 0);
                Value::Undef
            }
            "set_path_failure" => {
                if let Some(target) = self.script_target(&p(1)).filter(|_| !self.path_blocked) {
                    self.events.push(Event::PathFail { run: (p(0).int().clamp(0, 0xffff) as u16, target, p(2).int()) });
                }
                Value::Undef
            }
            "sprite_effect" => {
                // (特效, tx, ty, dx, dy, 影格, 次數)
                let sprite = crate::effects::Sprite {
                    shape: false,
                    num: p(0).int().clamp(0, 0xffff) as u16,
                    at: (p(1).int() as i32, p(2).int() as i32, 0),
                    follow: None,
                    off: (0, 0),
                    delta: (p(3).int() as i32, p(4).int() as i32),
                    frame: p(5).int(),
                    reps: p(6).int(),
                    age: 0,
                };
                self.events.push(Event::Sprite { sprite, on: None });
                Value::Undef
            }
            "obj_sprite_effect" => {
                // (對象, 特效, -x 位移, -y 位移, dx, dy, 影格, 次數)
                if let Some(on) = self.script_target(&p(0)) {
                    let sprite = crate::effects::Sprite {
                        shape: false,
                        num: p(1).int().clamp(0, 0xffff) as u16,
                        at: (0, 0, 0),
                        follow: None,
                        off: (-p(2).int() as i32, -p(3).int() as i32),
                        delta: (p(4).int() as i32, p(5).int() as i32),
                        frame: p(6).int(),
                        reps: p(7).int(),
                        age: 0,
                    };
                    self.events.push(Event::Sprite { sprite, on: Some(on) });
                }
                Value::Undef
            }
            "lightning" => {
                self.events.push(Event::Lightning);
                Value::Undef
            }
            "earthquake" => {
                self.events.push(Event::Quake { len: p(0).int() });
                Value::Undef
            }
            "remove_npc" => {
                // Exult：改成等待、從地圖上拿掉（之後 `move_object` 可以放回來）。
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    self.npcs[n].schedule = 15;
                    self.npcs[n].pos = crate::state::LIMBO;
                    self.events.push(Event::Remove { npc: n });
                }
                Value::Undef
            }
            "set_new_schedules" => {
                let Some(n) = self.npc_of(&p(0)) else { return Value::Undef };
                let list = |v: Value| match v {
                    Value::Array(a) => a.iter().map(Value::int).collect::<Vec<_>>(),
                    v => vec![v.int()],
                };
                let (times, kinds, at) = (list(p(1)), list(p(2)), list(p(3)));
                // 第五個參數非 0 時座標是 (x, y, z) 三個一組。
                let step = if parms.len() > 4 && p(4).int() != 0 { 3 } else { 2 };
                let entries = times
                    .iter()
                    .zip(&kinds)
                    .zip(at.chunks(step))
                    .filter(|(_, c)| c.len() == step)
                    .map(|((&t, &k), c)| (t.clamp(0, 7) as u8, k.clamp(0, 255) as u8, c[0].clamp(0, 3071) as u16, c[1].clamp(0, 3071) as u16))
                    .collect();
                self.events.push(Event::Reschedule { npc: n, entries });
                Value::Undef
            }
            "run_schedule" => {
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    // Exult 當下就換回日程上的活動，同一段劇情接著會查它（蛇島毛皮匠收屍體）。
                    if let Some(info) = self.npcs.get_mut(n) {
                        info.schedule = info.scheduled.unwrap_or(info.schedule);
                    }
                    self.events.push(Event::RunSchedule { npc: n });
                }
                Value::Undef
            }
            // 物品在誰身上：NPC 或容器；地上的東西回 0。袋中袋在這裡是攤平的，直接回持有的人。
            "get_container" => match self.obj_of(&p(0)) {
                Some(i) if self.held == Some(i) => match self.held_by {
                    None => Value::Ptr(0),
                    Some(Ok(n)) => Value::Ptr(n as i32),
                    Some(Err(o)) => Self::obj_ref(o),
                },
                Some(i) => match self.transient.get(&i).map(|t| t.0) {
                    Some(Ok(n)) => Value::Ptr(n as i32),
                    Some(Err(o)) => Self::obj_ref(o),
                    None => Value::Int(0),
                },
                None => Value::Int(0),
            },
            "is_water" => Value::Int(self.is_water(&p(0)) as i64),
            "is_not_blocked" => Value::Int(self.is_not_blocked(&p(0), p(1).int(), p(2).int()) as i64),
            "get_weapon" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.weapon_of(n))),
            "remove_from_area" => {
                self.remove_from_area(p(0).int(), p(1).int(), &p(2), &p(3));
                Value::Undef
            }
            "revert_schedule" => {
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    self.events.push(Event::RevertSchedule { npc: n });
                }
                Value::Undef
            }
            "modify_schedule" => {
                let at = |i: usize| p(3).elem(i).int().clamp(0, 3071) as u16;
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n != 0) {
                    let (slot, kind) = (p(1).int().clamp(0, 7) as u8, p(2).int().clamp(0, 255) as u8);
                    self.events.push(Event::ModifySchedule { npc: n, slot, kind, at: (at(0), at(1)) });
                }
                Value::Undef
            }
            "set_polymorph" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let shape = p(1).int().clamp(0, 0x3ff) as u16;
                    self.npcs[n].shape = shape as i64;
                    self.events.push(Event::Polymorph { npc: n, shape });
                }
                Value::Undef
            }
            "begin_casting_mode" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let shape = if parms.len() > 1 { p(1).int().clamp(0, 0x3ff) as u16 } else { 859 };
                    self.events.push(Event::BeginCasting { npc: n, shape });
                }
                Value::Undef
            }
            "set_opponent" => {
                if let (Some(n), Some(t)) = (self.npc_of(&p(0)), self.npc_of(&p(1))) {
                    self.events.push(Event::Opponent { npc: n, target: t });
                }
                Value::Undef
            }
            "set_oppressor" => {
                if let (Some(n), Some(t)) = (self.npc_of(&p(0)), self.npc_of(&p(1))) {
                    if n != t {
                        self.npcs[n].oppressor = t as i64;
                    }
                }
                Value::Undef
            }
            "get_oppressor" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].oppressor)),
            "set_attack_mode" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].attack_mode = p(1).int();
                }
                Value::Undef
            }
            "get_attack_mode" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].attack_mode)),
            "set_to_attack" => Value::Int(self.set_to_attack(&p(0), &p(1), p(2).int()) as i64),
            "attack_object" => Value::Int(self.attack_object(&p(0), &p(1), p(2).int()) as i64),
            "apply_damage" => {
                let target = p(3);
                if let Some(n) = self.npc_of(&target) {
                    self.damage(n, p(0).int(), p(1).int(), p(2).int());
                    Value::Int(1)
                } else {
                    // 閃電與靈體傷害打不壞物件（Exult）。
                    if p(1).int() > 0 && !matches!(p(2).int(), 3 | 5) {
                        self.detonate(&target);
                    }
                    Value::Int(self.obj_of(&target).is_some() as i64)
                }
            }
            "call_guards" => {
                self.events.push(Event::CallGuards);
                Value::Int(1)
            }
            "stop_arresting" => {
                self.events.push(Event::StopArresting);
                Value::Int(1)
            }
            "attack_avatar" => {
                self.events.push(Event::AttackAvatar);
                Value::Undef
            }
            "clone" => self.clone_npc(&p(0)),
            "wizard_eye" => {
                self.events.push(Event::WizardEye { ticks: p(0).int() });
                Value::Undef
            }
            "book_mode" => {
                self.open_book(&p(0));
                Value::Undef
            }
            "close_gumps" => {
                self.events.push(Event::CloseGumps);
                Value::Int(1)
            }
            // 影格含旋轉位元（32）。
            "set_item_frame_rot" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.pose(n, p(1).int().clamp(0, 255) as u8, true);
                }
                if let Some(i) = self.obj_of(&p(0)) {
                    let frame = p(1).int().clamp(0, 255) as u8;
                    self.world_changed |= self.objs[i].frame != frame;
                    self.objs[i].frame = frame;
                    if let Some(e) = self.entry_of(i) {
                        e.1 = frame;
                    }
                }
                Value::Undef
            }
            "get_item_frame_rot" => Value::Int(match self.npc_of(&p(0)) {
                Some(n) => self.npcs[n].frame,
                None => self.obj_of(&p(0)).map_or(0, |i| self.objs[i].frame as i64),
            }),
            "set_lift" => {
                let lift = p(1).int();
                if let (Some(i), true) = (self.obj_of(&p(0)), (0..20).contains(&lift)) {
                    self.objs[i].pos.2 = lift;
                }
                Value::Undef
            }
            "a_or_an" => {
                let vowel = matches!(p(0), Value::Str(ref s) if s.starts_with(|c| "aeiouyAEIOUY".contains(c)));
                Value::Str(if vowel { "an" } else { "a" }.into())
            }
            "can_avatar_reach_pos" => Value::Int(self.can_reach(&p(0)) as i64),
            "save_pos" => {
                if let Some(pos) = self.pos_of(&p(0)) {
                    self.saved_pos = Some((pos.0.clamp(0, 3071) as u16, pos.1.clamp(0, 3071) as u16, pos.2.clamp(0, 255) as u8));
                }
                Value::Undef
            }
            "teleport_to_saved_pos" => {
                if self.npc_of(&p(0)) == Some(0) {
                    // 沒記過就用 Exult 的預設地點。
                    let (x, y, z) = self.saved_pos.unwrap_or((719, 2608, 1));
                    self.events.push(Event::MoveParty { to: (x as i64, y as i64, z as i64) });
                }
                Value::Undef
            }
            "reset_conv_face" => {
                self.events.push(Event::ResetFace);
                Value::Undef
            }
            "set_conversation_slot" => {
                self.events.push(Event::FaceSlot { slot: p(0).int().clamp(0, 7) as usize });
                Value::Undef
            }
            "clear_item_say" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.events.push(Event::ClearSay { npc: n });
                }
                Value::Undef
            }
            "display_map" => {
                self.show_map(0);
                Value::Undef
            }
            "si_display_map" => {
                self.show_map(p(0).int());
                Value::Undef
            }
            "display_area" => {
                let v = p(0);
                if v.array_len() >= 3 {
                    let at = |i: usize| v.elem(i).int().clamp(0, 3071) as u16;
                    self.show_picture(Picture::Area { x: at(0), y: at(1) });
                }
                Value::Undef
            }
            "cause_light" => {
                self.events.push(Event::Light { minutes: (p(0).int() / 20).max(0) });
                Value::Undef
            }
            "ambient_light" => {
                self.events.push(Event::Ambient(p(0).int() == 0));
                Value::Undef
            }
            "infravision" => {
                if self.npc_of(&p(0)).is_some_and(|n| n == 0 || self.npcs[n].flags >> FLAG_IN_PARTY & 1 != 0) {
                    self.events.push(Event::Ambient(p(1).int() != 0));
                }
                Value::Undef
            }
            "set_camera" => {
                let target = p(0);
                let npc = self.npc_of(&target);
                if let Some(at) = self.pos_of(&target) {
                    self.events.push(Event::CloseGumps);
                    self.events.push(Event::Camera { npc, at: (at.0.clamp(0, 3071) as u16, at.1.clamp(0, 3071) as u16) });
                }
                Value::Undef
            }
            "view_tile" => {
                let v = p(0);
                if v.array_len() >= 2 {
                    let at = |i: usize| v.elem(i).int().clamp(0, 3071) as u16;
                    self.events.push(Event::Camera { npc: None, at: (at(0), at(1)) });
                }
                Value::Undef
            }
            "stop_time" => {
                self.events.push(Event::StopTime { ms: p(0).int().clamp(0, 10_000) * 250 });
                Value::Undef
            }
            "close_gump" => {
                if let Some(at) = self.obj_of(&p(0)).map(|i| self.objs[i].pos) {
                    self.events.push(Event::CloseGump { at });
                }
                Value::Undef
            }
            "sit_down" => {
                if let (Some(n), Some(at)) = (self.npc_of(&p(0)), self.obj_of(&p(1)).map(|i| self.objs[i].pos)) {
                    self.events.push(Event::Sit { npc: n, at });
                }
                Value::Undef
            }
            "flash_mouse" => {
                self.events.push(Event::Flash { shape: p(0).need_int() });
                Value::Undef
            }
            "armageddon" => {
                self.events.push(Event::Armageddon);
                Value::Undef
            }
            "approach_avatar" => Value::Int(self.approach_avatar(&p(0)) as i64),
            "get_music_track" => Value::Int(self.scene.music),
            "is_pc_inside" => Value::Int(self.scene.indoors as i64),
            "in_gump_mode" => Value::Int(self.scene.gumps as i64),
            "in_usecode" => {
                let busy = match self.npc_of(&p(0)) {
                    Some(n) => self.scene.busy_npcs.contains(&n),
                    None => self.obj_of(&p(0)).is_some_and(|i| self.scene.busy_at.contains(&self.objs[i].pos)),
                };
                Value::Int(busy as i64)
            }
            "get_item_weight" => Value::Int(self.obj_of(&p(0)).map_or(0, |i| self.facts.as_ref().and_then(|f| f.weights.get(self.objs[i].shape as usize)).map_or(0, |&w| w as i64))),
            "get_temperature" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].temperature)),
            "set_temperature" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].temperature = p(1).int();
                }
                Value::Undef
            }
            "mark_virtue_stone" => {
                if let (Some(i), Some(a)) = (self.obj_of(&p(0)), self.npcs.first()) {
                    let at = (a.pos.0.clamp(0, 3071) as u16, a.pos.1.clamp(0, 3071) as u16, a.pos.2.clamp(0, 255) as u8);
                    self.marks.insert(self.objs[i].frame, at);
                }
                Value::Undef
            }
            "recall_virtue_stone" => {
                if let Some((x, y, z)) = self.obj_of(&p(0)).and_then(|i| self.marks.get(&self.objs[i].frame).copied()) {
                    self.events.push(Event::CloseGumps);
                    self.events.push(Event::MoveParty { to: (x as i64, y as i64, z as i64) });
                }
                Value::Undef
            }
            "fire_projectile" => {
                self.fire_projectile(&p(0), p(1).int(), p(3).int(), (p(4).int(), p(2).int()));
                Value::Undef
            }
            "set_orrery" => {
                self.set_orrery(&p(0), p(1).int());
                Value::Undef
            }
            "get_barge" => self.barge_of(&p(0)).and_then(|b| self.barge_object(b)).unwrap_or(Value::Int(0)),
            "on_barge" => {
                let aboard = self
                    .barge_of(&Value::Ptr(0))
                    .and_then(|b| self.scene.barges.get(b))
                    .is_some_and(|b| self.npcs.iter().enumerate().filter(|(i, n)| *i == 0 || n.flags >> FLAG_IN_PARTY & 1 != 0).all(|(_, n)| b.contains(n.pos.0 as i32, n.pos.1 as i32)));
                Value::Int(aboard as i64)
            }
            "set_barge_dir" => {
                if let Some(b) = self.barge_of(&p(0)).and_then(|b| self.scene.barges.get(b)) {
                    self.events.push(Event::BargeTurn { pos: b.pos, dir: (p(1).int().rem_euclid(8) / 2) as u8 });
                }
                Value::Undef
            }
            "telekenesis" => {
                self.events.push(Event::Telekinesis { function: p(0).int().clamp(0, 0xffff) as u16 });
                Value::Undef
            }
            "add_to_keyring" => {
                self.keyring.insert(p(0).int().clamp(0, 0xffff) as u16);
                Value::Undef
            }
            "is_on_keyring" => Value::Int(u16::try_from(p(0).int()).is_ok_and(|k| self.keyring.contains(&k)) as i64),
            "remove_item" => {
                // 角色也能拿掉（聖者除外）。
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n > 0) {
                    self.npcs[n].pos = crate::state::LIMBO;
                    self.events.push(Event::Remove { npc: n });
                }
                if let Some(i) = self.obj_of(&p(0)) {
                    self.world_changed = true;
                    self.objs[i].removed = true;
                    if let Some((owner, at)) = self.transient.get(&i).copied() {
                        if let Some(it) = self.list_mut_of(owner).and_then(|l| l.get_mut(at)) {
                            it.2 = 0;
                        }
                    }
                }
                Value::Int(1)
            }
            "create_new_object" => self.create_object(p(0).int(), None, None, false),
            "create_new_object2" => {
                let at = self.pos_of(&p(1));
                let frame = (parms.len() >= 3).then(|| p(2).int()).filter(|&f| f >= 0);
                self.create_object(p(0).int(), at, frame, true)
            }
            "set_last_created" => {
                self.last_created = self.obj_of(&p(0));
                self.last_monster = None;
                // 劇情可能拿回傳值再呼叫 `remove_item`（清物品法術放不下時）。
                self.last_created.map_or(Value::Int(1), Self::obj_ref)
            }
            "update_last_created" if self.last_monster.is_some() => match (self.last_monster, self.pos_of(&p(0))) {
                (Some(n), Some(to)) => {
                    self.npcs[n].pos = to;
                    self.events.push(Event::MoveNpc { npc: n, to });
                    Value::Int(1)
                }
                _ => Value::Int(0),
            },
            // 用掉就忘掉（Exult 從堆疊取出）：之後的 -358 不能刪到上一次放好的東西。
            "update_last_created" => match (self.last_created.take(), self.pos_of(&p(0))) {
                (Some(i), Some(pos)) => {
                    let count = self.lift_out(i);
                    self.objs[i].pos = pos;
                    self.objs[i].placed = true;
                    if let Some(count) = count {
                        self.pile_up(i, count);
                    }
                    Value::Int(1)
                }
                // 給的不是位置（劇情用 -358）：`set_last_created` 拿起來的那件就這樣消失（Exult）。
                (Some(i), None) => {
                    self.lift_out(i);
                    self.objs[i].removed = true;
                    Value::Int(1)
                }
                _ => Value::Int(0),
            },
            "give_last_created" => {
                // 放進 NPC 或容器：世界裡不再出現。放成功才忘掉（Exult 從堆疊取出）。
                if let Some(i) = self.last_created {
                    let o = &self.objs[i];
                    let (shape, frame, quality, gone) = (o.shape, o.frame as i64, o.quality as i64, o.removed);
                    let owner = self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err));
                    if let (Some(owner), false) = (owner, gone) {
                        // 身上拿起來的要從原主那裡扣掉（蛇島坐牢時把東西收進箱子）；
                        // 地上的一堆，數量記在 quality 低 7 位元。
                        let carried = self.transient.contains_key(&i);
                        let (count, quality) = match self.lift_out(i) {
                            Some(count) => (count, quality),
                            None if !carried && self.stacks.contains(&shape) => ((quality & 0x7f).max(1), 0),
                            None => (1, quality),
                        };
                        // 地上的單件另起一筆，不和同款併成數量：併了就分不出哪個袋子裝著什麼。
                        let single = !carried && !self.stacks.contains(&shape) && shape != crate::state::KEY_SHAPE;
                        if let Some(list) = self.list_mut_of(owner) {
                            if single {
                                list.push((shape, frame.clamp(0, 255) as u8, 1, quality.clamp(0, 255) as u8));
                            } else {
                                add_items(list, count, shape.into(), frame, quality);
                            }
                        }
                        self.objs[i].removed = true;
                        self.last_created = None;
                    }
                }
                Value::Int(1)
            }
            // 走在 `path_run_usecode` 的路上時，Exult 回報假的「走向目的地」日程（32）：蛇島法庭靠它
            // 才不會把還在走的人又重排一次（Exult `get_schedule_type`）。
            "get_schedule_type" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| if self.game == GameKind::SerpentIsle && self.npcs[n].walking { WALK_TO_SCHEDULE } else { self.npcs[n].schedule })),
            "set_schedule_type" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let kind = p(1).int().clamp(0, 255);
                    self.npcs[n].schedule = kind;
                    self.events.push(Event::Schedule { npc: n, kind: kind as u8 });
                }
                Value::Undef
            }
            "get_alignment" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].alignment)),
            "set_alignment" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    let value = p(1).int().clamp(0, 3);
                    self.npcs[n].alignment = value;
                    self.events.push(Event::Alignment { npc: n, value: value as u8 });
                }
                Value::Undef
            }
            "get_party_list" => {
                let mut v = vec![Value::Ptr(0)];
                v.extend(self.party_list().into_iter().map(|n| Value::Ptr(n as i32)));
                Value::Array(v)
            }
            "add_to_party" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].flags |= 1 << FLAG_IN_PARTY;
                }
                Value::Undef
            }
            "remove_from_party" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].flags &= !(1 << FLAG_IN_PARTY);
                }
                Value::Undef
            }
            "item_say" => {
                if let Some(t) = p(1).as_str().map(str::to_string) {
                    if let Some(i) = self.obj_of(&p(0)) {
                        self.events.push(Self::say_script(ScriptTarget::Obj(i), t));
                    } else if let Some(n) = self.npc_of(&p(0)) {
                        self.events.push(Event::Bark { npc: n as i32, text: t });
                    }
                }
                Value::Undef
            }
            "error_message" => {
                if let Some(t) = p(0).as_str() {
                    self.events.push(Event::Message(t.to_string()));
                }
                Value::Undef
            }
            "display_runes" => {
                self.show_sign(p(0).int(), &p(1));
                Value::Undef
            }
            "input_numeric_value" => {
                // (最小, 最大, 每格, 預設)
                let ask = NumberAsk { min: p(0).int(), max: p(1).int(), step: p(2).int().max(1), default: p(3).int() };
                self.awaiting_number = Some(NumberAsk { default: ask.clamp(ask.default), ..ask });
                Value::Undef
            }
            "select_from_menu" | "select_from_menu2" => {
                if self.answers.is_empty() {
                    return Value::Int(0);
                }
                self.menu = Some(name == "select_from_menu2");
                self.awaiting_choice = true;
                Value::Undef
            }
            // 在聖者附近（約一個畫面）且還能行動（Exult `can_act`）；物件只看距離。
            "npc_nearby" => {
                let near = self.apart(&p(0)).is_some_and(|(dx, dy)| dx <= 20 && dy <= 12);
                let can_act = self.npc_of(&p(0)).is_none_or(|n| self.npcs[n].flags & ((1 << 4) | (1 << 1) | (1 << 7)) == 0);
                Value::Int((near && can_act) as i64)
            }
            "npc_nearby2" => Value::Int(self.apart(&p(0)).is_some_and(|(dx, dy)| dx.max(dy) < 40) as i64),
            "get_npc_id" => Value::Int(self.npc_of(&p(0)).map_or(0, |n| self.npcs[n].ident)),
            "set_npc_id" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    self.npcs[n].ident = p(1).int();
                }
                Value::Undef
            }
            "get_object_position" => {
                let (x, y, z) = self.pos_of(&p(0)).unwrap_or((0, 0, 0));
                Value::Array(vec![Value::Int(x), Value::Int(y), Value::Int(z)])
            }
            "get_timer" => {
                let now = self.day * 24 + self.hour;
                match self.timers.get(&p(0).int()) {
                    Some(&t) if t > 0 => Value::Int(now - t),
                    _ => Value::Int(self.rand(13)),
                }
            }
            "set_timer" => {
                let now = self.day * 24 + self.hour;
                self.timers.insert(p(0).int(), now.max(1));
                Value::Undef
            }
            "get_party_list2" => {
                let mut v = vec![Value::Ptr(0)];
                v.extend(self.party_list().into_iter().map(|n| Value::Ptr(n as i32)));
                Value::Array(v)
            }
            "find_nearby" => {
                let Some(c) = self.pos_of(&p(0)) else { return Value::Array(vec![]) };
                // shape 給成陣列時取第一項（Exult `find_nearby`：修「閃電鞭獻祭」等銀種子的呼叫）。
                let shape = match p(1) {
                    Value::Array(a) => {
                        let Some(first) = a.first() else { return Value::Array(vec![]) };
                        first.int()
                    }
                    v => v.int(),
                };
                let mask = p(3).int();
                // 遮罩 0x10 才看得到蛋（Exult `Check_mask`）。
                let mut found = self.find_near(c, shape, p(2).int(), mask & 0x10 == 0 || shape == -359, mask & 0x10 != 0);
                // Exult 的遮罩：4 只要 NPC（指定了 shape 時單獨的 4 不算）、8 只要活著的 NPC。
                if mask & 8 != 0 || (mask & 4 != 0 && (shape <= 0 || mask != 4)) {
                    found.retain(|v| matches!(v, Value::Ptr(p) if *p < OBJ_BASE));
                }
                Value::Array(found)
            }
            "find_nearest" => {
                let Some(c) = self.pos_of(&p(0)) else { return Value::Int(0) };
                self.find_near(c, p(1).int(), p(2).int(), false, false).into_iter().next().unwrap_or(Value::Int(0))
            }
            "find_nearby_avatar" => {
                let c = self.npcs.first().map_or((0, 0, 0), |a| a.pos);
                Value::Array(self.find_near(c, p(0).int(), 24, false, false))
            }
            // find_object(容器／-357 全隊／座標／-359 附近, shape, quality, frame) → 一件物品或 0。
            "find_object" => self.find_object(&p(0), p(1).int(), p(2).int(), p(3).int()),
            "get_cont_items" => {
                // 只支援 NPC／主角與容器的物品；物品以暫存物件回傳，改動經 `transient` 寫回清單。
                let owner = self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err));
                Value::Array(owner.map_or_else(Vec::new, |o| self.items_of(o, p(1).int(), p(3).int(), p(2).int())))
            }
            "execute_usecode_array" | "delayed_execute_usecode_array" => {
                let delayed = name == "delayed_execute_usecode_array";
                if let Value::Array(ops) = p(1) {
                    // 黑門的 0x6f7 會無限重排自己（Exult 同樣擋掉）。
                    let looping = delayed && self.game == GameKind::BlackGate && ops.len() == 3 && ops[2].int() == 0x6f7 && self.frames.last().is_some_and(|f| f.eventid == 2);
                    if !looping {
                        if let Some(target) = self.script_target(&p(0)) {
                            let ops = ops
                                .iter()
                                .map(|v| match v {
                                    Value::Str(t) => Cell::Str(t.to_string()),
                                    v => Cell::Int(v.int()),
                                })
                                .collect();
                            let delay = if delayed { p(2).int().clamp(0, 100_000) as u64 } else { 1 };
                            self.events.push(Event::Script { target, ops, delay: delay.max(1) });
                        }
                    }
                }
                Value::Int(1)
            }
            "summon" => {
                let shape = p(0).int().clamp(0, 0x3ff) as u16;
                if shape > 0 {
                    let caster = self.frames.last().and_then(|f| match f.caller.elem0() {
                        Value::Ptr(n) if n >= 0 && (n as usize) < self.npcs.len() => Some(n as usize),
                        _ => None,
                    });
                    self.events.push(Event::Summon { shape, caster });
                }
                Value::Int(1)
            }
            "fade_palette" => {
                self.events.push(Event::Fade { out: p(2).int() == 0, cycles: p(0).int() });
                Value::Int(1)
            }
            "nap_time" => {
                if let Some(o) = self.obj_of(&p(0)).map(|i| &self.objs[i]) {
                    let e = Event::Nap { shape: o.shape, frame: o.frame, pos: o.pos };
                    self.events.push(e);
                }
                Value::Undef
            }
            // 時間單位是 1/25 分鐘（Exult `ticks_per_minute`）。
            "advance_time" => {
                self.events.push(Event::AdvanceTime { minutes: p(0).int() / 25 });
                Value::Undef
            }
            // 睡覺用的淡出淡入，附帶音樂。
            "fade_palette_sleep" => {
                let out = p(2).int() == 0;
                self.music = Some((if out { 33 } else { 31 }, false));
                self.events.push(Event::Fade { out, cycles: p(0).int() });
                Value::Int(1)
            }
            "in_combat" => Value::Int(self.in_combat as i64),
            "restart_game" => {
                self.events.push(Event::Restart);
                Value::Undef
            }
            "kill_npc" => {
                if let Some(n) = self.npc_of(&p(0)).filter(|&n| n > 0 && !self.dead(n)) {
                    self.npcs[n].flags |= 1 << FLAG_DEAD;
                    self.events.push(Event::Kill { npc: n });
                }
                Value::Undef
            }
            "resurrect" => match self.body_owner(&p(0)) {
                Some(n) => {
                    let body = self.obj_of(&p(0));
                    self.revive(n, body)
                }
                None => Value::Int(0),
            },
            "resurrect_npc" => match self.npc_of(&p(0)).filter(|&n| self.dead(n)) {
                Some(n) => self.revive(n, None),
                None => Value::Int(0),
            },
            "get_body_npc" => Value::Int(self.body_owner(&p(0)).map_or(0, |n| -(n as i64))),
            "get_dead_party" => Value::Array((0..self.objs.len()).map(Self::obj_ref).filter(|b| self.body_owner(b).is_some_and(|n| self.npcs[n].flags >> FLAG_IN_PARTY & 1 != 0)).collect()),
            "halt_scheduled" => {
                if let Some(t) = self.script_target(&p(0)) {
                    // 身上的東西：清單裡記的（多半是執行前的樣子）、現在的、取出事件時的都停一次，
                    // 熄火把這種先換外形再喊停的才停得到。
                    if let ScriptTarget::Obj(i) = t {
                        self.events.extend(self.listed(i).map(Event::HaltScripts));
                        self.events.extend(self.carried(i).map(Event::HaltScripts));
                    }
                    self.events.push(Event::HaltScripts(t));
                }
                Value::Int(1)
            }
            "init_conversation" | "end_conversation" => {
                self.events.push(Event::RemoveFace { shape: -1 });
                Value::Undef
            }
            // 與畫面、音效、移動、日程排程相關：對話流程不需要，安靜地忽略。
            // 第二種多帶一個發聲的物件；音量不隨距離變。
            "play_sound_effect" | "play_sound_effect2" => {
                self.events.push(Event::Sfx(p(0).int()));
                Value::Int(1)
            }
            // Exult 用這兩個要引擎重算光源和調色盤；我們每次重畫都照當下的物品外形與時鐘算，不用做事。
            "set_time_palette" | "set_light" => Value::Int(1),
            "run_endgame" => {
                self.events.push(Event::Endgame(p(0).int() != 0));
                Value::Int(1)
            }
            "start_speech" | "start_blocking_speech" => {
                let Ok(track) = usize::try_from(p(0).int()) else {
                    self.events.push(Event::RemoveFace { shape: -1 });
                    return Value::Int(0);
                };
                self.speech_track = track as i64;
                self.speech_due = true;
                self.events.push(Event::Speech(track));
                Value::Int(1)
            }
            "get_speech_track" => Value::Int(self.speech_track),
            "set_weather" => {
                self.set_weather = Some(p(0).int());
                Value::Int(1)
            }
            "get_weather" => Value::Int(self.weather),
            "play_music" => {
                // play_music(曲號, 物件)：低 8 位元是曲號（255 = 停止），第 8 位元是要不要重複（同 Exult）。
                // 樂器演奏的短曲沒有這個位元，只播一次。
                let v = p(0).int();
                self.music = Some((v & 0xff, v & 0x100 != 0));
                Value::Undef
            }
            "reduce_health" => {
                if let Some(n) = self.npc_of(&p(0)) {
                    // 怪物資料的免疫、弱點、打不死照算（Exult `reduce_health`）。
                    let info = self.facts.as_ref().and_then(|f| self.npcs.get(n).and_then(|v| f.monsters.get(&u16::try_from(v.shape).ok()?)));
                    let lost = crate::combat::resisted(info, p(1).int(), u8::try_from(p(2).int()).unwrap_or(0));
                    self.lose_health(n, lost);
                    if lost > 0 {
                        self.events.push(Event::Wounded { npc: n, lost, kind: u8::try_from(p(2).int()).unwrap_or(0) });
                    }
                } else if let Some(i) = self.obj_of(&p(0)) {
                    let has_hp = self.hp_shapes.contains(&self.objs[i].shape);
                    let (shape, frame) = (self.objs[i].shape, self.objs[i].frame);
                    let at = self.pos_of(&p(0));
                    if crate::breakable::wound(has_hp, shape, frame, &mut self.objs[i].quality, p(1).int(), p(2).int()) {
                        if let Some((x, y, z)) = at {
                            self.events.push(Event::Destroy { at: (x.clamp(0, 3071) as u16, y.clamp(0, 3071) as u16, z.clamp(0, 255) as u8), shape, frame });
                        }
                    }
                }
                Value::Int(1)
            }
            "click_on_item" => match self.frames.last() {
                // 武器打中時不用點選，目標就是被打中的（Exult `click_on_item` 的 `weapon` 特例）。
                Some(f) if f.eventid == 4 && !matches!(f.caller, Value::Int(0) | Value::Undef) => {
                    let item = f.caller.clone();
                    let at = self.pos_of(&item).unwrap_or_default();
                    click_result(item, at)
                }
                _ => {
                    self.awaiting_target = true;
                    Value::Undef
                }
            },
            "count_objects" => {
                let owners = self.owners_of(&p(0));
                Value::Int(self.count_of(&owners, p(1).int(), p(3).int(), p(2).int()))
            }
            // add_cont_items 回傳「放不下的數量」（Exult）：沒有容量限制，放得進就是 0。
            // 回傳非零的話，蛇島的傳送風暴會以為沒放成，同一件東西再發給主角和隊伍。
            "add_cont_items" => {
                let owner = self.npc_of(&p(0)).map(Ok).or_else(|| self.obj_of(&p(0)).map(Err));
                if let Some(w) = owner {
                    if !self.merge_key(w, p(1).int(), p(2).int(), p(4).int(), p(3).int()) {
                        if let Some(list) = self.list_mut_of(w) {
                            add_items(list, p(1).int(), p(2).int(), p(4).int(), p(3).int());
                        }
                    }
                }
                Value::Int(0)
            }
            // add_party_items 回傳拿到東西的隊員。
            "add_party_items" => {
                let (qty, shape) = (p(0).int(), p(1).int());
                if self.merge_key(Ok(0), qty, shape, p(3).int(), p(2).int()) {
                    return Value::Array(vec![Value::Ptr(0)]);
                }
                match self.list_mut_of(Ok(0)) {
                    Some(list) if qty > 0 && shape >= 0 => {
                        add_items(list, qty, shape, p(3).int(), p(2).int());
                        Value::Array(vec![Value::Ptr(0)])
                    }
                    _ => Value::Array(Vec::new()),
                }
            }
            // remove_cont_items 有多少拿多少、回傳拿掉的數量；全隊版本不夠就不動，回傳成敗。數量 -359 是全部。
            "remove_cont_items" | "remove_party_items" => {
                let o = if name == "remove_cont_items" { 1 } else { 0 };
                let whole_party = o == 0 || p(0).int() == -357;
                let owners = if whole_party { self.party_owners() } else { self.owners_of(&p(0)) };
                let (shape, quality, frame) = (p(o + 1).int(), p(o + 2).int(), p(o + 3).int());
                let have = self.count_of(&owners, shape, frame, quality);
                let want = match p(o).int() {
                    -359 => have,
                    n => n.max(0),
                };
                let take = if whole_party { want } else { want.min(have) };
                let done = take > 0 && self.remove_of(&owners, take, shape, frame, quality);
                Value::Int(match (done, whole_party) {
                    (false, _) => 0,
                    (true, true) => 1,
                    (true, false) => take,
                })
            }
            "get_skin_colour" => Value::Int(0),
            // is_readied(npc, 欄位, shape, frame)
            "is_readied" => {
                let found = self.npc_of(&p(0)).and_then(|n| self.readied(n, p(1).int(), p(2).int(), p(3).int()));
                Value::Int(found.is_some() as i64)
            }
            // get_readied(npc, 欄位)：回傳那件物品。
            "get_readied" => {
                let found = self.npc_of(&p(0)).and_then(|n| self.readied(n, p(1).int(), -359, -359).map(|w| (n, w)));
                found.and_then(|(n, (shape, frame))| self.items_of(Ok(n), shape as i64, frame as i64, -359).into_iter().next()).unwrap_or(Value::Int(0))
            }
            // 同伴會徽章：頸上 shape 955、frame 1。
            "wearing_fellowship" => {
                let amulet = if self.game == GameKind::BlackGate { 0x16 } else { 3 };
                Value::Int(self.readied(0, amulet, 955, 1).is_some() as i64)
            }
            "roll_to_win" => {
                let (attack, defend) = (p(0).int(), p(1).int());
                Value::Int(crate::combat::roll_to_win(attack, defend, &mut |n| self.rand(i64::from(n)) as u32) as i64)
            }
            "is_pc_female" => Value::Int(self.female as i64),
            // 與 Exult 相同的參數順序：add_spell(法術, ?, 書)，其餘是（書, 法術）。
            "add_spell" => Value::Int(self.set_spell(p(0).int(), true) as i64),
            "remove_spell" => Value::Int(self.set_spell(p(1).int(), false) as i64),
            "has_spell" => {
                let n = p(1).int();
                Value::Int(((0..72).contains(&n) && self.book[n as usize / 8] >> (n % 8) & 1 != 0) as i64)
            }
            "remove_all_spells" => {
                self.book = [0; 9];
                Value::Undef
            }
            "mouse_exists" => Value::Int(1),

            other => {
                *self.unimplemented.entry(other.to_string()).or_default() += 1;
                Value::Int(0)
            }
        }
    }
}
