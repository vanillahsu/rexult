//! `TalkView` 與 `rexult_data::vm::Vm` 之間的同步／橋接方法。
//! 把 VM 擁有權進一步抽回 `rexult-game` 時，只需要替換這個模組的介面。

use super::{CloseTalk, OpenBook, State, TalkView};
use gpui_kit::Context;
use rexult_data::vm::{Event, NumberAsk, Picture, Vm, WorldObj};

impl TalkView {
    /// 唯讀存取內部的 usecode VM。
    pub fn vm(&self) -> Result<&Vm, &str> {
        self.vm.as_ref().map_err(String::as_str)
    }

    /// 可變存取內部的 usecode VM。
    pub fn vm_mut(&mut self) -> Result<&mut Vm, &str> {
        self.vm.as_mut().map_err(|s| s.as_str())
    }

    /// 這個 shape 有沒有 usecode 函式（雙擊時會執行）。
    pub fn has_usecode(&self, shape: u16) -> bool {
        self.has_function(shape as u32)
    }

    /// 見 [`Vm::teleport_targets`]。
    pub fn teleport_targets(&self, fun: u32) -> Vec<(i32, i32)> {
        self.vm.as_ref().map_or_else(|_| Vec::new(), |vm| vm.teleport_targets(fun))
    }

    pub fn has_function(&self, id: u32) -> bool {
        self.vm.as_ref().is_ok_and(|v| v.has_function(id))
    }

    /// 對話框是否正在等玩家操作（需要顯示）。
    pub fn active(&self) -> bool {
        matches!(self.state, State::Click | State::Choice(_) | State::Target | State::Number(..))
    }

    pub fn set_female(&mut self, female: bool) {
        self.female = female;
        if let Ok(vm) = &mut self.vm {
            vm.female = female;
        }
        self.avatar_face = self.face_image(0, 0);
    }

    pub fn set_avatar_name(&mut self, name: &str) {
        self.avatar_name = Some(name.to_string());
        if let Some(a) = self.vm.as_mut().ok().and_then(|vm| vm.npcs.first_mut()) {
            a.name = name.to_string();
        }
    }

    /// 執行 usecode 前後同步聖者的法術書。
    pub fn set_book(&mut self, book: [u8; 9]) {
        if let Ok(vm) = &mut self.vm {
            vm.book = book;
        }
    }

    pub fn book(&self) -> Option<[u8; 9]> {
        self.vm.as_ref().ok().map(|vm| vm.book)
    }

    /// 目前隊伍成員的 NPC 編號（usecode `add_to_party` 加入的）。
    pub fn party(&self) -> Vec<usize> {
        self.vm.as_ref().map_or(Vec::new(), |vm| vm.party_list())
    }

    /// 復活所有陣亡的隊友（只改虛擬機裡的狀態），回傳他們的編號。
    pub fn revive_party(&mut self) -> Vec<usize> {
        let Ok(vm) = &mut self.vm else { return Vec::new() };
        let dead = vm.dead_party();
        for &n in &dead {
            vm.clear_death(n);
        }
        dead
    }

    /// 執行前：蛋孵出的怪物（編號 `base` 以後）也要讓 usecode 看得到、打得到。
    pub fn sync_monsters(&mut self, base: usize, monsters: &[rexult_data::vm::MonsterState]) {
        if let Ok(vm) = &mut self.vm {
            vm.sync_monsters(base, monsters);
        }
    }

    /// 丟掉登記過的怪物（編號 `base` 以後）：它們不寫進存檔，讀檔後編號也不同。
    pub fn forget_monsters(&mut self, base: usize) {
        if let Ok(vm) = &mut self.vm {
            vm.npcs.truncate(base);
        }
    }

    pub fn set_frames(&mut self, frames: &[u8]) {
        if let Ok(vm) = &mut self.vm {
            for (info, &frame) in vm.npcs.iter_mut().zip(frames) {
                info.frame = frame.into();
            }
        }
    }

    pub fn set_oppressor(&mut self, npc: usize, by: usize) {
        if let Ok(vm) = &mut self.vm {
            if let Some(info) = vm.npcs.get_mut(npc) {
                info.oppressor = by as i64;
            }
        }
    }

    pub fn set_props(&mut self, props: &[(usize, [i64; 10])]) {
        if let Ok(vm) = &mut self.vm {
            for &(n, p) in props {
                if let Some(info) = vm.npcs.get_mut(n) {
                    info.props = p;
                }
            }
        }
    }

    /// 正在走 usecode 路徑的 NPC（執行 usecode 前呼叫）。
    pub fn set_walking(&mut self, walking: &[usize]) {
        if let Ok(vm) = &mut self.vm {
            vm.npcs.iter_mut().for_each(|n| n.walking = false);
            for &n in walking {
                if let Some(info) = vm.npcs.get_mut(n) {
                    info.walking = true;
                }
            }
        }
    }

    /// 各 NPC 這個時段在日程表上的活動（執行 usecode 前呼叫）。
    pub fn set_scheduled(&mut self, kinds: &[(usize, u8)]) {
        if let Ok(vm) = &mut self.vm {
            for &(n, kind) in kinds {
                if let Some(info) = vm.npcs.get_mut(n) {
                    info.scheduled = Some(kind.into());
                }
            }
        }
    }

    pub fn npc_met(&self, num: usize) -> bool {
        self.vm.as_ref().is_ok_and(|vm| vm.npcs.get(num).is_some_and(|n| n.flags >> rexult_data::vm::FLAG_MET & 1 != 0))
    }

    /// 身上與容器裡屬於別人的物品、天生是女的 NPC（執行 usecode 前呼叫）。
    pub fn set_item_owners(&mut self, owned: std::collections::HashSet<(Result<usize, usize>, usize)>, born_female: std::collections::HashSet<usize>) {
        if let Ok(vm) = &mut self.vm {
            vm.carried_owned = owned;
            vm.born_female = born_female;
        }
    }

    /// usecode 改過聖者的性別（蛇島和 Petra 互換身體）就回傳新的。
    pub fn take_sex_change(&mut self) -> Option<bool> {
        let female = self.vm.as_ref().ok()?.female;
        (female != self.female).then(|| {
            self.female = female;
            female
        })
    }

    pub fn props(&self) -> Vec<[i64; 10]> {
        self.vm.as_ref().map_or(Vec::new(), |vm| vm.npcs.iter().map(|n| n.props).collect())
    }

    /// 與遊戲同步背包（執行 usecode 前呼叫）。
    pub fn set_inventory(&mut self, inv: Vec<rexult_data::vm::ItemEntry>) {
        if !self.compact {
            self.compact = true;
            self.avatar_face = self.face_image(0, 0);
        }
        self.use_patch = self.patch.is_some();
        if self.ensure_vm() {
            if let Ok(vm) = &mut self.vm {
                vm.inv = inv;
            }
        }
    }

    /// 與遊戲同步各 NPC 的隨身物品（攤平；執行 usecode 前呼叫）。
    pub fn set_npc_items(&mut self, items: Vec<(usize, Vec<rexult_data::vm::ItemEntry>)>) {
        if self.ensure_vm() {
            if let Ok(vm) = &mut self.vm {
                for (n, list) in items {
                    if let Some(npc) = vm.npcs.get_mut(n) {
                        npc.items = list;
                    }
                }
            }
        }
    }

    /// 虛擬機裡某個 NPC 身上的東西（這次執行才生出來的怪物，拿到的只記在這裡）。
    pub fn npc_items(&self, num: usize) -> Vec<rexult_data::vm::ItemEntry> {
        self.vm.as_ref().ok().and_then(|vm| vm.npcs.get(num)).map(|n| n.items.clone()).unwrap_or_default()
    }

    /// 執行後的背包；位置與 `set_inventory` 給的相同，數量 0 表示被拿掉。
    pub fn inventory(&self) -> Option<Vec<rexult_data::vm::ItemEntry>> {
        self.vm.as_ref().ok().map(|vm| vm.inv.clone())
    }

    /// 正在拉數字時：範圍與目前值。
    pub fn number(&self) -> Option<(NumberAsk, i64)> {
        match self.state {
            State::Number(ask, v) => Some((ask, v)),
            _ => None,
        }
    }

    pub fn set_number(&mut self, value: i64) {
        if let State::Number(ask, v) = &mut self.state {
            *v = ask.clamp(value);
        }
    }

    /// 確定目前的數字，讓劇情繼續。
    pub fn confirm_number(&mut self) {
        let State::Number(_, value) = self.state else { return };
        if let Ok(vm) = &mut self.vm {
            vm.provide_number(value);
            self.advance();
        }
    }

    /// 正在顯示的告示牌（遊戲畫面另外畫）。
    pub fn open_book(&self) -> Option<&OpenBook> {
        self.reading.as_ref()
    }

    pub fn set_spreads(&mut self, spreads: usize) {
        if let Some(b) = &mut self.reading {
            b.spreads = spreads.max(1);
        }
    }

    pub fn sign(&self) -> Option<&(u16, Vec<String>, bool)> {
        self.sign.as_ref()
    }

    /// 執行前：各 NPC 身上穿戴的東西。
    pub fn set_worn(&mut self, worn: std::collections::HashMap<usize, Vec<(u8, u16, u8)>>) {
        if let Ok(vm) = &mut self.vm {
            vm.worn = worn;
        }
    }

    pub fn picture(&self) -> Option<Picture> {
        self.picture
    }

    /// 只有遊戲端知道的畫面狀態；下次執行 usecode 時生效。
    pub fn set_scene(&mut self, scene: rexult_data::vm::Scene) {
        if let Ok(vm) = &mut self.vm {
            vm.scene = scene;
        }
    }

    pub fn marks(&self) -> Vec<(u8, (u16, u16, u8))> {
        self.vm.as_ref().map_or_else(|_| Vec::new(), |vm| vm.marks.iter().map(|(&k, &v)| (k, v)).collect())
    }

    /// 原版資料裡 virtue stone 的目的地；玩家自己記過的不覆蓋。
    pub fn seed_marks(&mut self, marks: &[(u8, (u16, u16, u8))]) {
        if let Ok(vm) = &mut self.vm {
            for &(frame, at) in marks {
                vm.marks.entry(frame).or_insert(at);
            }
        }
    }

    pub fn set_marks(&mut self, marks: &[(u8, (u16, u16, u8))]) {
        if let Ok(vm) = &mut self.vm {
            vm.marks = marks.iter().copied().collect();
        }
    }

    /// 收起告示牌、地圖；之後沒有別的話要說就直接回到遊戲。
    pub fn dismiss_sign(&mut self, cx: &mut Context<Self>) {
        // 書還有下一頁就翻頁。
        if let Some(book) = self.reading.as_mut().filter(|b| b.page + 1 < b.spreads) {
            book.page += 1;
            cx.notify();
            return;
        }
        if self.sign.is_none() && self.picture.is_none() && self.reading.is_none() {
            return;
        }
        self.advance();
        if matches!(self.state, State::Finished(_)) && self.log.len() == self.page_start {
            cx.emit(CloseTalk);
        }
        cx.notify();
    }

    pub fn targeting(&self) -> bool {
        matches!(self.state, State::Target)
    }

    /// 回覆目標點選：點到第 `npc` 號人物。
    pub fn provide_npc_target(&mut self, npc: usize) {
        if let Ok(vm) = &mut self.vm {
            vm.provide_npc_target(npc);
            self.advance();
        }
    }

    /// 目標點到清單裡的一件物品。
    pub fn provide_item_target(&mut self, owner: Result<usize, usize>, at: usize) {
        if let Ok(vm) = &mut self.vm {
            vm.provide_item_target(owner, at);
            self.advance();
        }
    }

    /// 回覆目標點選（物件在快照中的索引，或地面座標；兩者皆無 = 取消）。
    pub fn provide_target(&mut self, obj: Option<usize>, ground: Option<(i64, i64, i64)>) {
        if let Ok(vm) = &mut self.vm {
            vm.provide_target(obj, ground);
            self.advance();
        }
    }

    /// 存檔用：usecode 全域旗標與每位 NPC 的旗標。
    pub fn export_state(&mut self) -> Option<(Vec<u8>, Vec<u64>)> {
        if self.vm.is_err() && !self.ensure_vm() {
            return None;
        }
        let vm = self.vm.as_ref().ok()?;
        Some((vm.export_flags(), vm.npcs.iter().map(|n| n.flags).collect()))
    }

    /// 鑰匙圈（存檔用）。
    pub fn keyring(&self) -> Vec<u16> {
        self.vm.as_ref().map_or_else(|_| Vec::new(), |vm| vm.keyring.iter().copied().collect())
    }

    /// 鑰匙 `quality` 還沒上環就併進去；回傳有沒有併。
    pub fn add_to_keyring(&mut self, quality: u16) -> bool {
        self.vm.as_mut().is_ok_and(|vm| vm.keyring.insert(quality))
    }

    pub fn set_keyring(&mut self, keys: &[u16]) {
        if let Ok(vm) = &mut self.vm {
            vm.keyring = keys.iter().copied().collect();
        }
    }

    pub fn saved_pos(&self) -> Option<(u16, u16, u8)> {
        self.vm.as_ref().ok().and_then(|vm| vm.saved_pos)
    }

    pub fn set_saved_pos(&mut self, pos: Option<(u16, u16, u8)>) {
        if let Ok(vm) = &mut self.vm {
            vm.saved_pos = pos;
        }
    }

    /// 讓 usecode 看到 NPC 目前的外形與是否變形中：`(編號, shape, 變形)`。
    pub fn set_shapes(&mut self, shapes: &[(usize, u16, bool)]) {
        if let Ok(vm) = &mut self.vm {
            for &(n, shape, polymorphed) in shapes {
                if let Some(info) = vm.npcs.get_mut(n) {
                    info.shape = shape as i64;
                    // Exult `Obj_flags::polymorph`。
                    info.flags = info.flags & !(1 << 32) | u64::from(polymorphed) << 32;
                }
            }
        }
    }

    /// 查地圖用的資料；下次執行 usecode 時生效。
    pub fn set_facts(&mut self, facts: rexult_data::vm::WorldFacts) {
        if let Ok(vm) = &mut self.vm {
            vm.facts = Some(facts);
        }
    }

    /// 快照中代表背包物品的索引，在下一次 [`Self::start_object`] 生效。
    pub fn set_held(&mut self, item: usize, owner: Option<Result<usize, usize>>, at: Option<usize>) {
        self.held = Some((item, owner, at));
    }

    /// 讀檔用：還原旗標；之後的對話都沿用這個 VM。
    pub fn import_state(&mut self, flags: &[u8], npc_flags: &[u64]) {
        if !self.compact {
            self.compact = true;
            self.avatar_face = self.face_image(0, 0);
        }
        self.use_patch = self.patch.is_some();
        if !self.ensure_vm() {
            return;
        }
        if let Ok(vm) = &mut self.vm {
            vm.load_flags(flags);
            // 讀檔時 forget_monsters 已截斷怪物項目；這裡先補足長度（shape 預設 0），
            // 後續 sync_monsters 見 shape == 0 就不會清空剛剛還原的怪物旗標。
            if npc_flags.len() > vm.npcs.len() {
                vm.npcs.resize_with(npc_flags.len(), Default::default);
            }
            for (n, &f) in npc_flags.iter().enumerate() {
                if let Some(info) = vm.npcs.get_mut(n) {
                    info.flags = f;
                }
            }
        }
        self.state = State::Idle;
    }

    /// 第幾天（劇情計時器和 `game_day` 用）。
    pub fn set_day(&mut self, day: i64) {
        self.day = day;
        if let Ok(vm) = &mut self.vm {
            vm.day = day;
        }
    }

    pub fn set_minute(&mut self, minute: i64) {
        self.minute = minute;
        if let Ok(vm) = &mut self.vm {
            vm.minute = minute;
        }
    }

    /// 存檔用：劇情計時器。
    pub fn timers(&self) -> Vec<(i64, i64)> {
        self.vm.as_ref().map_or_else(|_| Vec::new(), |vm| vm.export_timers())
    }

    /// 存檔用：前 `count` 個 NPC 的 `(編號, id, 體溫)`。
    pub fn npc_ids(&self, count: usize) -> Vec<(u16, i64, i64)> {
        self.vm.as_ref().map_or_else(|_| Vec::new(), |vm| vm.npcs.iter().take(count).enumerate().map(|(i, n)| (i as u16, n.ident, n.temperature)).collect())
    }

    /// 讀檔用：還原計時器和 NPC 的 id、體溫。
    pub fn restore_story(&mut self, timers: &[(i64, i64)], ids: &[(u16, i64, i64)]) {
        let Ok(vm) = &mut self.vm else { return };
        vm.load_timers(timers);
        for &(num, ident, temperature) in ids {
            if let Some(n) = vm.npcs.get_mut(usize::from(num)) {
                (n.ident, n.temperature) = (ident, temperature);
            }
        }
    }

    /// 存檔用：匯出 usecode VM 的全域與函式級 `static` 變數。
    pub fn statics(&self) -> rexult_data::vm::SavedStatics {
        self.vm.as_ref().map_or_else(|_| (Vec::new(), Vec::new()), |vm| vm.export_statics())
    }

    /// 讀檔用：還原 usecode VM 的全域與函式級 `static` 變數。
    pub fn restore_statics(&mut self, statics: &rexult_data::vm::SavedStatics) {
        if let Ok(vm) = &mut self.vm {
            vm.load_statics(statics);
        }
    }

    /// 取走 usecode 的音樂要求。
    pub fn take_music(&mut self) -> Option<(i64, bool)> {
        self.vm.as_mut().ok().and_then(|vm| vm.music.take())
    }

    /// 取走 usecode 這陣子設起來的全域旗標。
    pub fn take_flags_set(&mut self) -> Vec<usize> {
        self.vm.as_mut().ok().map(|vm| std::mem::take(&mut vm.flags_set)).unwrap_or_default()
    }

    /// 劇情以外要念的語音（語音蛋）：接下來啟動的字幕函式也念同一段。
    pub fn cue_speech(&mut self, track: usize) {
        self.speech = Some(track);
        self.cued_speech = Some(track);
    }

    /// usecode 宣告的結局。
    pub fn take_endgame(&mut self) -> Option<bool> {
        self.endgame.take()
    }

    /// 要念的語音。
    pub fn take_speech(&mut self) -> Option<usize> {
        self.speech.take()
    }

    /// usecode 排定／中止的 script（依發生順序），交給遊戲世界分步播放。
    /// 尚未套用的畫面淡出／淡入。
    pub fn take_fade(&mut self) -> Option<(bool, i64)> {
        self.fade.take()
    }

    pub fn set_in_combat(&mut self, combat: bool) {
        if let Ok(vm) = &mut self.vm {
            vm.in_combat = combat;
        }
    }

    /// 讓 `get_schedule_type`、`get_alignment` 回傳 NPC 目前的行程與陣營：`(編號, 行程, 陣營)`。
    pub fn set_schedules(&mut self, now: &[(usize, u8, u8)]) {
        if let Ok(vm) = &mut self.vm {
            for &(n, kind, alignment) in now {
                if let Some(info) = vm.npcs.get_mut(n) {
                    info.schedule = kind as i64;
                    info.alignment = alignment as i64;
                }
            }
        }
    }

    pub fn take_scripts(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.scripts)
    }

    /// 讀檔時清掉殘留的對話狀態與待取輸出／事件，避免舊對話結果套到讀回的世界。
    pub fn reset_interaction(&mut self) {
        self.state = State::Idle;
        self.held = None;
        self.sign = None;
        self.reading = None;
        self.picture = None;
        self.speech = None;
        self.cued_speech = None;
        self.endgame = None;
        self.scripts.clear();
        self.fade = None;
        self.surroundings = None;
        self.faces_on = Default::default();
        self.set_face(None);
        self.face_frame = None;
        self.face_step = None;
        self.log.clear();
        self.page_start = 0;
        self.last_text.clear();
        if let Ok(vm) = &mut self.vm {
            vm.clear_pending_events();
        }
    }

    /// 立刻跑完作用在快照物件上的 script（背包裡的物品：快照一結束就沒有東西可以播給它了）。
    pub fn finish_script(&mut self, item: usize, ops: Vec<rexult_data::script::Cell>) {
        if let Ok(vm) = &mut self.vm {
            vm.finish_script(item, ops);
        }
    }

    pub fn take_weather(&mut self) -> Option<i64> {
        self.vm.as_mut().ok().and_then(|vm| vm.set_weather.take())
    }

    pub fn put_weather(&mut self, w: i64) {
        if let Ok(vm) = &mut self.vm {
            vm.weather = w;
        }
    }

    /// 標記 NPC 的旗標（例如死亡 = 4），讓 usecode 看得到。
    /// 下一次對話開始時交給 VM 的周圍物件、NPC 位置與容器內容。
    pub fn set_surroundings(&mut self, objs: Vec<WorldObj>, npc_pos: Vec<(usize, (i64, i64, i64))>, conts: std::collections::HashMap<usize, Vec<rexult_data::vm::ItemEntry>>) {
        self.surroundings = Some((objs, npc_pos, conts));
    }

    /// 見 [`rexult_data::vm::Reach`]。
    pub fn set_reach(&mut self, reach: rexult_data::vm::Reach) {
        if self.ensure_vm() {
            if let Ok(vm) = &mut self.vm {
                vm.set_reach(reach);
            }
        }
    }

    /// usecode 全域旗標。
    pub fn global_flag(&self, n: usize) -> bool {
        self.vm.as_ref().is_ok_and(|vm| vm.flag(n))
    }

    /// 蛇島的體溫（0 是暖和，最高 63）。
    pub fn temperature(&self, npc: usize) -> i64 {
        self.vm.as_ref().ok().and_then(|vm| vm.npcs.get(npc)).map_or(0, |n| n.temperature)
    }

    pub fn set_temperature(&mut self, npc: usize, value: i64) {
        if let Some(n) = self.vm.as_mut().ok().and_then(|vm| vm.npcs.get_mut(npc)) {
            n.temperature = value;
        }
    }

    pub fn npc_flag(&self, npc: usize, flag: u32) -> bool {
        self.vm.as_ref().is_ok_and(|vm| vm.npcs.get(npc).is_some_and(|n| n.flags >> flag & 1 != 0))
    }

    pub fn clear_npc_flag(&mut self, npc: usize, flag: u32) {
        if let Some(n) = self.vm.as_mut().ok().and_then(|vm| vm.npcs.get_mut(npc)) {
            n.flags &= !(1 << flag);
        }
    }

    pub fn attack_mode(&self, npc: usize) -> u8 {
        self.vm.as_ref().ok().and_then(|vm| vm.npcs.get(npc)).map_or(0, |n| u8::try_from(n.attack_mode).unwrap_or(0))
    }

    pub fn set_attack_mode(&mut self, npc: usize, mode: u8) {
        if self.vm.is_ok() || self.ensure_vm() {
            if let Some(n) = self.vm.as_mut().ok().and_then(|vm| vm.npcs.get_mut(npc)) {
                n.attack_mode = i64::from(mode);
            }
        }
    }

    pub fn set_npc_flag(&mut self, npc: usize, flag: u32) {
        if let Ok(vm) = &mut self.vm {
            if let Some(n) = vm.npcs.get_mut(npc) {
                n.flags |= 1 << flag;
            }
        }
    }

    /// 執行後：取回容器內容與各 NPC 的隨身物品。
    pub fn take_items(&mut self) -> (std::collections::HashMap<usize, Vec<rexult_data::vm::ItemEntry>>, Vec<Vec<rexult_data::vm::ItemEntry>>) {
        match &mut self.vm {
            Ok(vm) => {
                vm.finish_items();
                (std::mem::take(&mut vm.cont), vm.npcs.iter().map(|n| n.items.clone()).collect())
            }
            Err(_) => Default::default(),
        }
    }

    /// 取回從清單拿到世界上的東西。
    pub fn take_lifted(&mut self) -> Vec<(usize, Result<usize, usize>, usize)> {
        self.vm.as_mut().map_or_else(|_| Vec::new(), |vm| vm.take_lifted())
    }

    /// 取回 usecode 改過的世界物件。
    pub fn take_world(&mut self) -> Vec<WorldObj> {
        match &mut self.vm {
            Ok(vm) => std::mem::take(&mut vm.objs),
            Err(_) => Vec::new(),
        }
    }
}
