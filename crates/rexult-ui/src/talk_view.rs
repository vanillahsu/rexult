//! 「對話」分頁：用 usecode 虛擬機跑 NPC 對話，可套用目前的譯文即時預覽。
//!
//! 左邊是有對話函式的 NPC 清單；右邊是頭像、對話紀錄，以及「繼續」與答案按鈕。
//! 一切邏輯都在 `rexult_data::vm`；這裡只負責把 [`Stop`] 與 [`Event`] 畫出來。

use crate::make_image;
use gpui_kit::component::{button::*, checkbox::Checkbox, h_flex, v_flex, ActiveTheme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rexult_data::flex::Flex;
use rexult_data::game::GameDir;
use rexult_data::game::GameKind;
use rexult_data::palette::Palette;
use rexult_data::shape::parse_shape;
use rexult_data::vm::{Event, NumberAsk, Picture, ScriptTarget, Stop, Vm, WorldObj};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, PartialEq)]
enum Line {
    Npc(String),
    Avatar(String),
    Note(String),
}

/// 選項裡的「再見」。翻譯是直接改寫 usecode 的字串，所以英文和中譯都要認。
fn goodbye(answers: &[String]) -> Option<usize> {
    answers.iter().position(|a| a == "bye" || a == "再見")
}

#[derive(Clone, PartialEq)]
enum State {
    Idle,
    /// 等玩家按「繼續」。
    Click,
    /// 等玩家選答案。
    Choice(Vec<String>),
    /// 等玩家在世界裡點目標（遊戲內）。
    Target,
    /// 等玩家拉數字（範圍、目前值）。
    Number(NumberAsk, i64),
    Finished(String),
}

/// 亂數種子：現在時刻。
pub fn clock_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64 | 1)
}

/// 遊戲內對話結束，請外層關閉對話框。
pub struct CloseTalk;
impl EventEmitter<CloseTalk> for TalkView {}

/// 對話時周圍的世界：物件、NPC 位置、容器內容。
type Surroundings = (Vec<WorldObj>, Vec<(usize, (i64, i64, i64))>, std::collections::HashMap<usize, Vec<rexult_data::vm::ItemEntry>>);

/// 打開中的書或卷軸。分幾頁由畫面端依字型算（[`TalkView::set_spreads`]）。
#[derive(Debug, Clone)]
pub struct OpenBook {
    pub scroll: bool,
    pub serpentine: bool,
    pub text: String,
    /// 目前翻到第幾面（書一面是左右兩欄）。
    pub page: usize,
    spreads: usize,
}

/// 正在使用的那件東西：快照索引、持有者、在持有者清單裡的位置。
type Held = (usize, Option<Result<usize, usize>>, Option<usize>);

pub struct TalkView {
    game: GameDir,
    vm: Result<Vm, String>,
    /// 有對話函式的 NPC：（編號, 名字）。
    npcs: Vec<(usize, String)>,
    selected: Option<usize>,
    log: Vec<Line>,
    state: State,
    face: Option<Arc<RenderImage>>,
    area_width: f32,
    area_height: f32,
    /// 主角的臉（遊戲內對話畫面左下角）。
    avatar_face: Option<Arc<RenderImage>>,
    female: bool,
    /// 玩家取的名字；usecode 的 `get_npc_name` 對聖者回傳它。
    avatar_name: Option<String>,
    /// 目前這一頁（上次按「繼續」之後）從 `log` 的哪裡開始。
    page_start: usize,
    /// 正在顯示的告示牌（牌子編號、各行、是否蛇文）。
    /// 見 [`Self::set_held`]。
    held: Option<Held>,
    sign: Option<(u16, Vec<String>, bool)>,
    /// 打開中的書或卷軸。
    reading: Option<OpenBook>,
    /// 蓋住畫面的地圖或水晶球影像。
    picture: Option<Picture>,
    speech: Option<usize>,
    cued_speech: Option<usize>,
    endgame: Option<bool>,
    faces: Option<Flex>,
    palette: Option<Palette>,
    patch: Option<Vec<u8>>,
    use_patch: bool,
    hour: i64,
    day: i64,
    /// 遊戲內嵌模式：隱藏 NPC 清單與設定，只留對話。
    compact: bool,
    /// 現有的 VM 不是用目前的補丁建的（要重建，但帶著旗標與 NPC 狀態）。
    vm_stale: bool,
    last_text: String,
    scripts: Vec<Event>,
    fade: Option<(bool, i64)>,
    surroundings: Option<Surroundings>,
    face_frame: Option<(i64, i64)>,
    /// 目前頭像用調色盤輪轉的第幾步；頭像沒有輪轉色就是 `None`（不必重畫）。
    face_step: Option<u32>,
    /// 目前畫面上的頭像與各自的台詞（原版把它們上下並列）。
    faces_on: Faces,
    /// 頭像圖快取，避免每次重畫都重建影像。
    face_cache: std::collections::HashMap<(i64, i64), Option<Arc<RenderImage>>>,
    list_scroll: UniformListScrollHandle,
    log_scroll: ScrollHandle,
}

/// 顯示用文字：`@` 換成引號、`*`（等按鍵標記）移除。
fn pretty(s: &str) -> String {
    s.replace('@', "\"").replace('*', "")
}

impl TalkView {
    pub fn new(game: &GameDir, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let mut vm = Vm::for_game(game, None).map_err(|e| e.to_string());
        // 骰子要每次開遊戲都不一樣，否則衛兵之類的結果永遠照同一個順序。
        if let Ok(vm) = &mut vm {
            vm.set_seed(clock_seed());
        }
        let npcs = match &vm {
            Ok(vm) => (1..vm.npcs.len()).filter(|&n| vm.has_function(0x400 + n as u32)).map(|n| (n, vm.npcs[n].name.clone())).collect(),
            Err(_) => Vec::new(),
        };
        let faces = game.file("FACES.VGA").ok().and_then(|p| Flex::open(p).ok());
        let palette = game.file("PALETTES.FLX").ok().and_then(|p| Flex::open(p).ok()).and_then(|f| Palette::from_flex(&f, 0).ok());
        let mut me = Self {
            game: game.clone(),
            vm,
            npcs,
            selected: None,
            log: Vec::new(),
            state: State::Idle,
            face: None,
            area_width: 0.0,
            area_height: 0.0,
            avatar_face: None,
            female: false,
            avatar_name: None,
            page_start: 0,
            held: None,
            sign: None,
            reading: None,
            picture: None,
            speech: None,
            cued_speech: None,
            endgame: None,
            faces,
            palette,
            patch: None,
            use_patch: false,
            hour: 9,
            day: 0,
            compact: false,
            vm_stale: true,
            last_text: String::new(),
            scripts: Vec::new(),
            fade: None,
            surroundings: None,
            face_frame: None,
            face_step: None,
            faces_on: Faces::default(),
            face_cache: Default::default(),
            list_scroll: UniformListScrollHandle::new(),
            log_scroll: ScrollHandle::new(),
        };
        me.avatar_face = me.face_image(0, 0);
        me
    }

    /// 由外部（翻譯編輯器）提供依目前譯文產生的 usecode 補丁；下次開始對話時套用。
    pub fn set_patch(&mut self, patch: Option<Vec<u8>>) {
        self.patch = patch;
        self.vm_stale = true;
    }

    /// 放大方式換了：重做留著的影像。
    pub fn refresh_images(&mut self) {
        self.face_cache.clear();
        if self.avatar_face.is_some() {
            self.avatar_face = self.face_image(0, 0);
        }
        if let Some(s) = self.faces_on.speaker {
            let f = self.faces_on.slots.iter().find(|x| x.shape == s).map_or(0, |x| x.frame);
            self.face = self.face_image(s, f);
        }
    }

    /// 遊戲內嵌：隱藏清單，永遠套用譯文（有的話），並以遊戲時間開始對話。
    /// `approached`：是 NPC 走過來開口，不是玩家雙擊他。
    pub fn start_in_game(&mut self, npc: usize, hour: i64, approached: bool) {
        if !self.compact {
            self.compact = true;
            self.face_cache.clear();
            self.avatar_face = self.face_image(0, 0);
        }
        self.use_patch = self.patch.is_some();
        self.hour = hour;
        self.start_with(npc, approached);
    }

    /// 剛執行的 usecode 把 `npc` 排成「交談」行程（要走過來開口）。
    pub fn wants_chat(&self, npc: usize) -> bool {
        const TALK: u8 = 3;
        self.scripts.iter().any(|e| matches!(e, Event::Schedule { npc: n, kind: TALK } if *n == npc))
    }

    pub fn start(&mut self, npc: usize) {
        self.start_with(npc, true);
        // 預覽沒有「走過來開口」這回事：事件 9 沒話說的（如蛇島的 Flicken）改用雙擊（事件 1）。
        if !self.active() && self.log.is_empty() {
            self.start_with(npc, false);
        }
    }

    fn start_with(&mut self, npc: usize, approached: bool) {
        if !self.ensure_vm() {
            return;
        }
        self.selected = Some(npc);
        self.log.clear();
        self.face = None;
        self.last_text.clear();
        self.face_frame = None;
        self.faces_on = Faces::default();
        self.state = State::Idle;
        if let (Some((objs, npc_pos, conts)), Ok(vm)) = (self.surroundings.take(), &mut self.vm) {
            for (n, pos) in npc_pos {
                if let Some(info) = vm.npcs.get_mut(n) {
                    info.pos = pos;
                }
            }
            vm.load_objects(objs);
            vm.cont = conts;
        }
        let started = match &mut self.vm {
            Ok(vm) if approached => vm.start_conversation(npc as i32),
            Ok(vm) => vm.activate_npc(npc as i32),
            Err(_) => return,
        };
        match started {
            Ok(()) => self.advance(),
            Err(e) => self.log.push(Line::Note(e)),
        }
    }

    /// 遊戲內：對世界物件執行 usecode（雙擊事件）。`objs` 是物件快照，`item` 是被點的那個；
    /// `npc_pos` 讓 usecode 看得到 NPC 的位置。執行後用 [`Self::take_world`] 取回變更。
    pub fn start_object(
        &mut self,
        item: usize,
        func: u32,
        event: i64,
        objs: Vec<WorldObj>,
        npc_pos: &[(usize, (i64, i64, i64))],
        hour: i64,
        conts: std::collections::HashMap<usize, Vec<rexult_data::vm::ItemEntry>>,
    ) {
        if !self.compact {
            self.compact = true;
            self.avatar_face = self.face_image(0, 0);
        }
        self.use_patch = self.patch.is_some();
        self.hour = hour;
        if !self.ensure_vm() {
            return;
        }
        self.selected = None;
        self.log.clear();
        self.face = None;
        self.last_text.clear();
        self.face_frame = None;
        self.faces_on = Faces::default();
        self.state = State::Idle;
        let cued = self.cued_speech.take();
        let Ok(vm) = &mut self.vm else { return };
        if let Some(track) = cued {
            vm.set_speech_track(track);
        }
        for &(n, pos) in npc_pos {
            if let Some(info) = vm.npcs.get_mut(n) {
                info.pos = pos;
            }
        }
        vm.load_objects(objs);
        (vm.held, vm.held_by, vm.held_at) = match self.held.take() {
            Some((item, owner, at)) => (Some(item), owner, at),
            None => (None, None, None),
        };
        vm.cont = conts;
        // item >= 2^30：表示 usecode 的 item 是第 `item - 2^30` 號 NPC（例如施法者）。
        let iv = if item >= 1 << 30 { rexult_data::vm::Value::Ptr((item - (1 << 30)) as i32) } else { Vm::obj_ref(item) };
        match vm.start(func, iv, event, &[]) {
            Ok(()) => self.advance(),
            Err(e) => self.log.push(Line::Note(e)),
        }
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

    /// 取走 usecode 的音樂要求。
    pub fn take_music(&mut self) -> Option<(i64, bool)> {
        self.vm.as_mut().ok().and_then(|vm| vm.music.take())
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

    /// 確保有可用的 VM（遊戲內沿用，翻譯變動時重建但保留旗標）。失敗時回傳 false。
    fn ensure_vm(&mut self) -> bool {
        let patch = if self.use_patch { self.patch.as_deref() } else { None };
        // 遊戲內：沿用同一個 VM，旗標與 NPC 狀態（例如「見過面」）才會跨對話保留。
        let reuse = self.compact && !self.vm_stale && self.vm.is_ok();
        if reuse {
            if let Ok(vm) = &mut self.vm {
                vm.hour = self.hour;
                vm.day = self.day;
            }
        } else {
            let old = if self.compact {
                self.vm.as_ref().ok().map(|v| (v.export_flags(), v.npcs.clone(), v.keyring.clone(), v.facts.clone(), v.saved_pos, v.marks.clone(), v.export_timers()))
            } else {
                None
            };
            match Vm::for_game(&self.game, patch) {
                Ok(mut vm) => {
                    vm.set_seed(clock_seed());
                    vm.hour = self.hour;
                    vm.day = self.day;
                    vm.female = self.female;
                    if let Some((flags, npcs, keyring, facts, saved_pos, marks, timers)) = old {
                        vm.load_timers(&timers);
                        vm.load_flags(&flags);
                        vm.npcs = npcs;
                        (vm.keyring, vm.facts, vm.saved_pos, vm.marks) = (keyring, facts, saved_pos, marks);
                    }
                    if let (Some(name), Some(a)) = (&self.avatar_name, vm.npcs.first_mut()) {
                        a.name = name.clone();
                    }
                    self.vm = Ok(vm);
                    self.vm_stale = false;
                }
                Err(e) => {
                    self.vm = Err(e.to_string());
                    return false;
                }
            }
        }
        true
    }

    /// 執行到下一個需要輸入的地方，並把事件轉成畫面狀態。
    fn advance(&mut self) {
        self.page_start = self.log.len();
        self.sign = None;
        self.reading = None;
        self.picture = None;
        let Ok(vm) = &mut self.vm else { return };
        let stop = vm.run();
        let events = vm.drain_events();
        let answers = vm.answers().to_vec();
        let warnings = vm.warnings.len();
        let mut faces_changed = false;
        self.faces_on.begin_batch();
        for e in events {
            match e {
                Event::Say(t) => {
                    self.last_text = t.clone();
                    let text = pretty(&t);
                    self.faces_on.say(false, &text);
                    self.log.push(Line::Npc(text))
                }
                Event::AvatarSays(t) => self.log.push(Line::Avatar(pretty(&t))),
                Event::Face { shape, frame, slot } => {
                    self.faces_on.show(shape, frame, slot);
                    faces_changed = true;
                }
                Event::Sign { gump, lines, serpentine } => {
                    self.log.push(Line::Note(lines.join("\n")));
                    self.sign = Some((gump, lines, serpentine));
                }
                Event::Book { scroll, serpentine, text } => {
                    self.log.push(Line::Note(pretty(&text).replace('~', "\n")));
                    self.reading = Some(OpenBook { scroll, serpentine, text, page: 0, spreads: 1 });
                }
                Event::ResetFace => {
                    self.faces_on.reset();
                    faces_changed = true;
                }
                Event::FaceSlot { slot } => {
                    self.faces_on.pick(slot);
                    faces_changed = true;
                }
                Event::Picture(p) => self.picture = Some(p),
                Event::RemoveFaceSlot { slot } => {
                    self.faces_on.remove_slot(slot);
                    faces_changed = true;
                }
                Event::FaceFrame { slot, frame } => {
                    self.faces_on.set_frame(slot, frame);
                    faces_changed = true;
                }
                Event::RemoveFace { shape } => {
                    self.faces_on.remove(shape);
                    faces_changed = true;
                }
                // 這一輪跑完就沒有對話框了：改成浮在頭上，才看得到。
                Event::Bark { npc, text } if !matches!(stop, Stop::Click | Stop::Choice | Stop::Number(_)) => {
                    self.scripts.push(Vm::say_script(ScriptTarget::Npc(npc.max(0) as usize), text));
                }
                Event::Bark { text, .. } => {
                    let text = pretty(&text);
                    self.faces_on.say(true, &text);
                    self.log.push(Line::Note(text))
                }
                Event::Message(m) => {
                    self.faces_on.say(true, &m);
                    self.log.push(Line::Note(m))
                }
                e @ (Event::Script { .. }
                | Event::HaltScripts(_)
                | Event::Summon { .. }
                | Event::Kill { .. }
                | Event::Beaten { .. }
                | Event::Blocked { .. }
                | Event::Wounded { .. }
                | Event::NpcFrame { .. }
                | Event::Resurrect { .. }
                | Event::MoveParty { .. }
                | Event::MoveNpc { .. }
                | Event::Restart
                | Event::Schedule { .. }
                | Event::Alignment { .. }
                | Event::Nap { .. }
                | Event::AdvanceTime { .. }
                | Event::Remove { .. }
                | Event::Reschedule { .. }
                | Event::RemoveArea { .. }
                | Event::Polymorph { .. }
                | Event::Opponent { .. }
                | Event::SetToAttack { .. }
                | Event::Bolt { .. }
                | Event::AttackAvatar
                | Event::CallGuards
                | Event::StopArresting
                | Event::Clone { .. }
                | Event::Spawn { .. }
                | Event::WizardEye { .. }
                | Event::CloseGumps
                | Event::ClearSay { .. }
                | Event::Light { .. }
                | Event::Ambient(_)
                | Event::Camera { .. }
                | Event::StopTime { .. }
                | Event::CloseGump { .. }
                | Event::Sit { .. }
                | Event::Flash { .. }
                | Event::Armageddon
                | Event::Telekinesis { .. }
                | Event::BargeMove { .. }
                | Event::BargeTurn { .. }
                | Event::RevertSchedule { .. }
                | Event::ModifySchedule { .. }
                | Event::RunSchedule { .. }
                | Event::PathRun { .. }
                | Event::Approach { .. }
                | Event::PathFail { .. }
                | Event::Sprite { .. }
                | Event::Lightning
                | Event::Quake { .. }
                | Event::Explode { .. }
                | Event::Destroy { .. }
                | Event::Sfx(_)) => self.scripts.push(e),
                // 語音和字幕一起出來，由遊戲立刻播。
                Event::Speech(track) => self.speech = Some(track),
                Event::Endgame(won) => self.endgame = Some(won),
                // 淡出淡入不等對話結束。
                Event::Fade { out, cycles } => self.fade = Some((out, cycles)),
            }
        }
        if faces_changed {
            // 插話的人離開後，換回原本那一位。
            match self.faces_on.speaking() {
                Some((shape, frame)) => {
                    self.face_frame = Some((shape, frame));
                    self.face = self.face_image(shape, frame);
                    self.face_step = self.has_cycling_colors(shape, frame).then_some(0);
                }
                None => {
                    self.face_frame = None;
                    self.face_step = None;
                    self.face = None;
                }
            }
        }
        self.state = match stop {
            Stop::Click => State::Click,
            Stop::Choice => {
                if self.game.kind == GameKind::SerpentIsle {
                    self.faces_on.make_room_for_avatar();
                }
                State::Choice(answers)
            }
            Stop::Target => State::Target,
            Stop::Number(ask) => State::Number(ask, ask.default),
            Stop::Done(_) => State::Finished("對話結束".into()),
            Stop::Aborted => State::Finished("對話中止（usecode 以 abort 結束）".into()),
            Stop::StepLimit => State::Finished("超過指令上限，疑似無窮迴圈".into()),
        };
        if matches!(self.state, State::Finished(_)) && warnings > 0 {
            self.log.push(Line::Note(format!("（執行中有 {warnings} 則警告）")));
        }
        self.log_scroll.scroll_to_bottom();
    }

    /// 這張頭像有沒有會輪轉的顏色（調色盤 0xe0–0xfe）。
    fn has_cycling_colors(&self, shape: i64, frame: i64) -> bool {
        let Some(faces) = self.faces.as_ref() else { return false };
        let Some(frames) = faces.get(shape as usize).and_then(|r| parse_shape(r).ok()) else { return false };
        frames.get(frame as usize).or_else(|| frames.first()).is_some_and(|f| f.pixels.iter().any(|&p| (0xe0..=0xfe).contains(&p)))
    }

    /// 對話頭像的輪轉色（頭像裡有 0xe0–0xfe 的顏色，例如混沌之蛇）跟著時間轉，和原版一樣。
    pub fn cycle_face(&mut self, step: u32, cx: &mut Context<Self>) {
        let (Some((shape, frame)), Some(old)) = (self.face_frame, self.face_step) else { return };
        if old == step {
            return;
        }
        self.face_step = Some(step);
        self.face = self.face_image_at(shape, frame, step);
        cx.notify();
    }

    fn face_image(&self, shape: i64, frame: i64) -> Option<Arc<RenderImage>> {
        self.face_image_at(shape, frame, 0)
    }

    fn face_image_at(&self, shape: i64, frame: i64, step: u32) -> Option<Arc<RenderImage>> {
        // 0 號臉是聖者，影格依性別（Exult 的 `avatar_data.txt`）：黑門 0 男 1 女，蛇島相反。
        let female_frame = i64::from(self.game.kind == GameKind::BlackGate);
        let frame = match shape {
            0 if self.female => female_frame,
            0 => 1 - female_frame,
            _ => frame,
        };
        let faces = self.faces.as_ref()?;
        let pal = self.palette.as_ref()?;
        let frames = parse_shape(faces.get(shape as usize)?).ok()?;
        let f = frames.get(frame as usize).or_else(|| frames.first())?;
        let pal = if step == 0 { std::borrow::Cow::Borrowed(pal) } else { std::borrow::Cow::Owned(pal.cycled(step)) };
        make_image(&f.to_rgba(&pal), f.width, f.height, if self.compact { 2 } else { 3 })
    }

    /// 鍵盤操作：空白／Enter 繼續或離開；數字鍵 1–9 選第幾個關鍵字。回傳是否處理了按鍵。
    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if matches!(self.state, State::Click) && (self.sign.is_some() || self.reading.is_some() || self.picture.is_some()) && matches!(key, "space" | "enter") {
            self.dismiss_sign(cx);
            return true;
        }
        let handled = match (&self.state, key) {
            (State::Click, "space" | "enter") => {
                self.advance();
                true
            }
            // Escape 不中斷劇情（Exult）：翻到下一段（書和告示是整本收起）；選項上等於回「再見」。
            (State::Click, "escape") => {
                if self.sign.is_some() || self.reading.is_some() || self.picture.is_some() {
                    if let Some(book) = &mut self.reading {
                        book.page = book.spreads.saturating_sub(1);
                    }
                    self.dismiss_sign(cx);
                } else {
                    self.advance();
                }
                true
            }
            (State::Choice(a), "escape") => {
                if let Some(i) = goodbye(a) {
                    self.choose(i);
                }
                true
            }
            (State::Finished(_), "space" | "enter" | "escape") => {
                cx.emit(CloseTalk);
                true
            }
            (State::Choice(a), k) if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() && k != "0" => {
                let i = (k.as_bytes()[0] - b'1') as usize;
                if i < a.len() {
                    self.choose(i);
                    true
                } else {
                    false
                }
            }
            (State::Number(ask, v), "left" | "down" | "right" | "up" | "home" | "end") => {
                let to = match key {
                    "left" | "down" => v.saturating_sub(ask.step),
                    "right" | "up" => v.saturating_add(ask.step),
                    "home" => ask.min,
                    _ => ask.max,
                };
                self.set_number(to);
                true
            }
            (State::Number(..), "enter" | "space") => {
                self.confirm_number();
                true
            }
            // 原版的拉桿不能取消。
            (State::Number(..), "escape") => true,
            _ => false,
        };
        if handled {
            cx.notify();
        }
        handled
    }

    fn choose(&mut self, i: usize) {
        if let Ok(vm) = &mut self.vm {
            if vm.choose(i).is_ok() {
                self.advance();
            }
        }
    }
}

/// Exult 對話圖層的固定解析度與一行字的高度（font 0）。
const LAYER_W: f32 = 320.0;
const LAYER_H: f32 = 200.0;
const LINE_H: f32 = 9.0;

/// 直接疊在畫面上的字（原版對話沒有底）：四周描一圈黑邊，什麼背景上都看得清楚。
fn outlined(text: impl Into<SharedString>, color: Rgba) -> Div {
    let text: SharedString = text.into();
    let mut d = div().relative();
    for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        d = d.child(div().absolute().top(px(dy)).left(px(dx)).w_full().text_color(rgb(0x000000)).child(text.clone()));
    }
    d.child(div().text_color(color).child(text))
}

impl TalkView {
    /// 遊戲內對話畫面的大小（由外層在繪製時告知）。
    pub fn set_area_size(&mut self, width: f32, height: f32) {
        self.area_width = width;
        self.area_height = height;
    }

    /// 遊戲內的對話畫面（仿 Exult `Conversation`）：固定 320×200 的透明圖層，等比例縮放置中蓋在遊戲畫面上；
    /// 臉與台詞的位置、間隔照 `set_face_rect`／`show_avatar_choices` 的公式算。
    fn render_compact(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.sign.is_some() || self.reading.is_some() || self.picture.is_some() {
            return div().into_any_element();
        }
        // 原版對話沒有底也沒有框：白字疊在畫面上，選項用淡金色，大張的臉用紅字。
        let ink = rgb(0xffffff);
        let keyword = rgb(0xffe27a);
        let red = rgb(0xff4040);
        let state = self.state.clone();
        let advance_on_click = matches!(state, State::Click);
        // 一張臉一格；沒有臉時（告示、書…）只有一段字。
        type Slot = (usize, Option<(i64, i64)>, Vec<(bool, String)>);
        let slots: Vec<Slot> = if self.faces_on.slots.is_empty() {
            let lines = self.log[self.page_start.min(self.log.len())..]
                .iter()
                .filter_map(|l| match l {
                    Line::Npc(t) => Some((false, t.clone())),
                    Line::Note(t) => Some((true, t.clone())),
                    Line::Avatar(_) => None,
                })
                .collect();
            vec![(0, None, lines)]
        } else {
            self.faces_on.slots.iter().map(|f| (f.slot, Some((f.shape, f.frame)), f.lines.clone())).collect()
        };
        // 圖層 320×200 等比例放進畫面並置中。
        let (aw, ah) = (self.area_width, self.area_height);
        let known = aw > 0.0 && ah > 0.0;
        let k = if known { (aw / LAYER_W).min(ah / LAYER_H) } else { 3.0 };
        let (ox, oy) = if known { ((aw - LAYER_W * k) / 2.0, (ah - LAYER_H * k) / 2.0) } else { (0.0, 0.0) };
        let font = LINE_H * 0.95 * k;
        // 圖層座標 → 畫面像素。
        let rect = |x: f32, y: f32, w: f32| div().absolute().left(px(ox + x * k)).top(px(oy + y * k)).w(px(w * k));
        let text_style = |d: Div| d.text_size(px(font)).line_height(px(LINE_H * k));
        let img_scale = if self.compact { 2.0 } else { 3.0 };
        let mut out: Vec<gpui::AnyElement> = Vec::new();
        // 每一格臉的位置（圖層座標）：臉 (x, y, w, h)、台詞框 (x, y, w, h)。
        let mut placed: Vec<([f32; 4], [f32; 4])> = Vec::new();
        for (idx, (slot, face, lines)) in slots.into_iter().enumerate() {
            let im = match face {
                Some(key) => {
                    if !self.face_cache.contains_key(&key) {
                        let im = self.face_image(key.0, key.1);
                        self.face_cache.insert(key, im);
                    }
                    self.face_cache.get(&key).cloned().flatten()
                }
                None => None,
            };
            let (fw, fh) = im.as_ref().map_or((32.0, 32.0), |i| {
                let z = i.size(0);
                (i32::from(z.width) as f32 / img_scale, i32::from(z.height) as f32 / img_scale)
            });
            let large = fw >= 119.0;
            // 前一格（Exult 的 `prev`）：槽號相鄰才算。
            let prev = if slot > 0 && idx > 0 { placed.get(idx - 1).copied() } else { None };
            let (fx, extra_w) = if large { ((LAYER_W - fw) / 2.0, 0.0) } else { (8.0, 4.0) };
            let (fy, extra_h) = if fh >= 142.0 {
                ((LAYER_H - fh) / 2.0, 0.0)
            } else if let Some((pf, pt)) = prev {
                let y = (pt[1] + pt[3]).max(pf[1] + pf[3]) + 2.0 * LINE_H;
                (if y + fh > LAYER_H - 1.0 { LAYER_H - fh - 1.0 } else { y }, 4.0)
            } else {
                (1.0, 4.0)
            };
            let face_rect = [fx, fy, fw + extra_w, fh + extra_h];
            let text_rect = if large {
                [LAYER_W / 5.0, 3.0 * (LAYER_H / 4.0), LAYER_W - 2.0 * (LAYER_W / 5.0), LAYER_H - 3.0 * (LAYER_H / 4.0) - 4.0]
            } else {
                [face_rect[0] + face_rect[2] + 3.0, face_rect[1] + 3.0, LAYER_W - face_rect[0] - face_rect[2] - 6.0, 4.0 * LINE_H]
            };
            placed.push((face_rect, [text_rect[0], text_rect[1], text_rect[2], 4.0 * LINE_H]));
            if let Some(im) = im {
                out.push(div().absolute().left(px(ox + fx * k)).top(px(oy + fy * k)).child(img(im).w(px(fw * k)).h(px(fh * k))).into_any_element());
            }
            let color = if large { red } else { ink };
            let speech = text_style(rect(text_rect[0], text_rect[1], text_rect[2]))
                .id(("npc-speech", idx))
                .flex()
                .flex_col()
                .when(large, |d| d.text_center())
                .children(lines.into_iter().map(|(note, t)| outlined(if note { format!("（{t}）") } else { t }, color)))
                .when(advance_on_click, |d| {
                    d.cursor_pointer().on_click(cx.listener(|t, _, _, cx| {
                        t.advance();
                        cx.notify();
                    }))
                });
            out.push(speech.into_any_element());
        }
        let choices: gpui::AnyElement = match state {
            State::Idle => div().into_any_element(),
            State::Click => div()
                .id("continue")
                .cursor_pointer()
                .child(outlined("▶ 繼續（點一下）", keyword))
                .on_click(cx.listener(|t, _, _, cx| {
                    t.advance();
                    cx.notify();
                }))
                .into_any_element(),
            // 遊戲畫面另外畫原版的拉桿（見 `GameView`）。
            State::Number(..) => outlined("拉動拉桿選數字，按打勾或 Enter 確定", ink).into_any_element(),
            State::Target => h_flex()
                .gap_2()
                .child(outlined("請在畫面上點選目標…", ink))
                .child(div().id("cancel-target").cursor_pointer().child(outlined("［取消］", keyword)).on_click(cx.listener(|t, _, _, cx| {
                    t.provide_target(None, None);
                    cx.notify();
                })))
                .into_any_element(),
            State::Choice(answers) => h_flex()
                .gap_x(px(4.0 * k))
                .flex_wrap()
                .children(answers.into_iter().enumerate().map(|(i, a)| {
                    div().id(("ans", i)).cursor_pointer().hover(|d| d.underline()).child(outlined(format!("○ {a}"), keyword)).on_click(cx.listener(move |t, _, _, cx| {
                        t.choose(i);
                        cx.notify();
                    }))
                }))
                .into_any_element(),
            State::Finished(_) => div().id("leave").cursor_pointer().child(outlined("▶ 離開對話", keyword)).on_click(cx.listener(|_, _, _, cx| cx.emit(CloseTalk))).into_any_element(),
        };
        // 主角的臉與選項（`show_avatar_choices`）：蛇島在左下；黑門接在最後一張 NPC 臉的下面。
        let avatar = self.avatar_face.clone();
        let (aw_px, ah_px) = avatar.as_ref().map_or((0.0, 0.0), |i| {
            let z = i.size(0);
            (i32::from(z.width) as f32 / img_scale, i32::from(z.height) as f32 / img_scale)
        });
        let serpent = self.game.kind == GameKind::SerpentIsle;
        let last = placed.last().copied();
        let (mut mx, my) = if serpent {
            (8.0, LAYER_H - 2.0 - ah_px)
        } else {
            let x = last.map_or(16.0, |(pf, _)| pf[0] + pf[2] + 4.0);
            let y = match last {
                Some((pf, pt)) => (pt[1] + pt[3]).max(pf[1] + pf[3]) + LINE_H,
                None => LAYER_H - ah_px - 3.0 * LINE_H,
            };
            (x, y)
        };
        mx = mx.min(LAYER_W - aw_px);
        if let Some(im) = avatar {
            out.push(div().absolute().left(px(ox + mx * k)).top(px(oy + my * k)).child(img(im).w(px(aw_px * k)).h(px(ah_px * k))).into_any_element());
        }
        let (tx, ty) = (mx + aw_px + if aw_px > 0.0 { 8.0 } else { 0.0 }, my + 4.0);
        out.push(text_style(rect(tx, ty, LAYER_W - tx - 16.0)).child(choices).into_any_element());
        div().size_full().relative().children(out).into_any_element()
    }
}

impl Render for TalkView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.compact && self.vm.is_ok() {
            return self.render_compact(cx);
        }
        let theme = cx.theme();
        let (border, muted, accent, primary, list_active) = (theme.border, theme.muted_foreground, theme.accent, theme.primary, theme.list_active);
        if let Err(e) = &self.vm {
            return div().p_4().child(format!("載入 usecode 失敗：{e}")).into_any_element();
        }
        let count = self.npcs.len();
        let state = self.state.clone();
        let selected = self.selected;

        h_flex()
            .size_full()
            .child(
                v_flex()
                    .w(px(300.))
                    .when(self.compact, |d| d.hidden())
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(border)
                    .child(
                        v_flex()
                            .p_3()
                            .gap_2()
                            .child(Checkbox::new("use-patch").label("套用目前的譯文").checked(self.use_patch).on_click(cx.listener(|t, v: &bool, _, cx| {
                                t.use_patch = *v;
                                if let Some(n) = t.selected {
                                    t.start(n);
                                }
                                cx.notify();
                            })))
                            .child(div().text_xs().text_color(muted).child(if self.patch.is_none() {
                                "（尚無譯文可套用；先在「翻譯」分頁填寫）".to_string()
                            } else {
                                "譯文來自翻譯分頁目前的內容".to_string()
                            }))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(Button::new("h-").label("−").on_click(cx.listener(|t, _, _, cx| {
                                        t.hour = (t.hour + 23) % 24;
                                        cx.notify();
                                    })))
                                    .child(div().min_w(px(90.)).child(format!("遊戲時間 {:02}:00", self.hour)))
                                    .child(Button::new("h+").label("＋").on_click(cx.listener(|t, _, _, cx| {
                                        t.hour = (t.hour + 1) % 24;
                                        cx.notify();
                                    }))),
                            )
                            .child(div().text_xs().text_color(muted).child(format!("{count} 位 NPC 有對話"))),
                    )
                    .child(
                        uniform_list(
                            "npcs",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                range
                                    .map(|pos| {
                                        let (n, name) = this.npcs[pos].clone();
                                        let on = this.selected == Some(n);
                                        h_flex()
                                            .id(("npc", n))
                                            .px_3()
                                            .gap_2()
                                            .h(px(30.))
                                            .items_center()
                                            .cursor_pointer()
                                            .when(on, |d| d.bg(list_active))
                                            .hover(|d| d.bg(accent))
                                            .on_click(cx.listener(move |t, _, _, cx| {
                                                t.start(n);
                                                cx.notify();
                                            }))
                                            .child(div().w(px(36.)).flex_none().text_xs().text_color(muted).child(format!("#{n}")))
                                            .child(div().child(name))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.list_scroll)
                        .flex_1(),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_4()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(match &self.face {
                                Some(im) => div().flex_none().child(img(im.clone())).into_any_element(),
                                None => div().w(px(120.)).h(px(120.)).flex_none().border_1().border_color(border).into_any_element(),
                            })
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().font_weight(FontWeight::BOLD).child(match selected {
                                        Some(n) => format!("#{n} {}", self.npcs.iter().find(|(i, _)| *i == n).map(|(_, s)| s.as_str()).unwrap_or("")),
                                        None => "請從左邊選一位 NPC 開始對話".to_string(),
                                    }))
                                    .child(div().text_xs().text_color(muted).child("原文仍是英文時顯示原版文字；套用譯文後會顯示你填寫的繁體中文。@ 顯示為引號。")),
                            ),
                    )
                    .child(v_flex().id("talk-log").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.log_scroll).gap_2().p_3().rounded_md().border_1().border_color(border).children(
                        self.log.iter().map(|l| match l {
                            Line::Npc(t) => div().child(t.clone()).into_any_element(),
                            Line::Avatar(t) => div().text_color(primary).child(format!("› {t}")).into_any_element(),
                            Line::Note(t) => div().text_sm().text_color(muted).child(format!("（{t}）")).into_any_element(),
                        }),
                    ))
                    .child(match state {
                        State::Idle => div().into_any_element(),
                        State::Click => h_flex()
                            .child(Button::new("continue").primary().label("繼續 ▶").on_click(cx.listener(|t, _, _, cx| {
                                t.advance();
                                cx.notify();
                            })))
                            .into_any_element(),
                        State::Target => h_flex()
                            .gap_2()
                            .child(div().child("請在地圖上點選目標…"))
                            .child(Button::new("cancel-target").label("取消").on_click(cx.listener(|t, _, _, cx| {
                                t.provide_target(None, None);
                                cx.notify();
                            })))
                            .into_any_element(),
                        State::Number(_, value) => h_flex()
                            .gap_2()
                            .child(Button::new("num-less").label("◀").on_click(cx.listener(|t, _, _, cx| {
                                t.key("left", cx);
                            })))
                            .child(div().child(value.to_string()))
                            .child(Button::new("num-more").label("▶").on_click(cx.listener(|t, _, _, cx| {
                                t.key("right", cx);
                            })))
                            .child(Button::new("num-ok").label("確定").on_click(cx.listener(|t, _, _, cx| {
                                t.key("enter", cx);
                            })))
                            .into_any_element(),
                        State::Choice(answers) => h_flex()
                            .gap_2()
                            .flex_wrap()
                            .children(answers.into_iter().enumerate().map(|(i, a)| {
                                Button::new(("ans", i)).label(a).on_click(cx.listener(move |t, _, _, cx| {
                                    t.choose(i);
                                    cx.notify();
                                }))
                            }))
                            .into_any_element(),
                        State::Finished(why) => h_flex()
                            .gap_3()
                            .items_center()
                            .child(div().text_color(muted).child(why))
                            .when(self.compact, |d| d.child(Button::new("leave").primary().label("離開對話").on_click(cx.listener(|_, _, _, cx| cx.emit(CloseTalk)))))
                            .when_some(selected.filter(|_| !self.compact), |d, n| {
                                d.child(Button::new("again").label("重新開始").on_click(cx.listener(move |t, _, _, cx| {
                                    t.start(n);
                                    cx.notify();
                                })))
                            })
                            .into_any_element(),
                    }),
            )
            .into_any_element()
    }
}

/// 畫面上的一個頭像與它目前的台詞（`(是否為旁白, 文字)`）。
#[derive(Debug, Default)]
struct FaceSlot {
    /// 第幾格（原版同時最多兩張臉：0、1）。
    slot: usize,
    shape: i64,
    frame: i64,
    lines: Vec<(bool, String)>,
}

/// 同時出現的頭像（仿 Exult `Conversation`）：依出現順序排列，各自保留最後說的話。
#[derive(Debug, Default)]
struct Faces {
    slots: Vec<FaceSlot>,
    /// 正在說話的頭像。
    speaker: Option<i64>,
    /// 這一批事件裡說話的人是否已清掉舊台詞。
    fresh: bool,
}

impl Faces {
    fn begin_batch(&mut self) {
        self.fresh = false;
    }

    /// 同時最多兩張臉（Exult `face_info` 只有兩格）。
    const MAX: usize = 2;

    /// `show_npc_face`：已在畫面上就維持原樣；新的臉放進 `slot`（-1 = 下一格）。兩格都滿了先拿掉第二格；
    /// 指定的格子本來有人就被換掉。兩者都讓他成為說話者。
    fn show(&mut self, shape: i64, frame: i64, slot: i64) {
        match self.slots.iter_mut().find(|f| f.shape == shape) {
            // 已在畫面上的臉不換影格，要換用 `change_npc_face0/1`（Exult `show_face`）。
            Some(_) => {}
            None => {
                let slot = usize::try_from(slot).map_or(self.slots.len().min(Self::MAX - 1), |s| s.min(Self::MAX - 1));
                self.slots.retain(|f| f.slot != slot);
                if self.slots.len() >= Self::MAX {
                    self.slots.retain(|f| f.slot != Self::MAX - 1);
                }
                self.slots.push(FaceSlot { slot, shape, frame, lines: Vec::new() });
                self.slots.sort_by_key(|f| f.slot);
            }
        }
        self.speaker = Some(shape);
        self.fresh = false;
    }

    /// `remove_npc_face0/1`：拿掉這一格的臉。
    fn remove_slot(&mut self, slot: usize) {
        self.slots.retain(|f| f.slot != slot);
        if !self.slots.iter().any(|f| Some(f.shape) == self.speaker) {
            self.speaker = self.slots.last().map(|f| f.shape);
        }
    }

    /// `change_npc_face0/1`：換這一格的影格。
    fn set_frame(&mut self, slot: usize, frame: i64) {
        if let Some(f) = self.slots.iter_mut().find(|f| f.slot == slot) {
            f.frame = frame;
        }
    }

    /// 蛇島：主角要選話時，兩格都有人的話拿掉第二格，騰出位置給主角（Exult `show_avatar_choices`）。
    fn make_room_for_avatar(&mut self) {
        if self.slots.len() >= Self::MAX {
            self.remove_slot(Self::MAX - 1);
        }
    }

    /// `set_conversation_slot`：換第 `slot` 個頭像說話。
    fn pick(&mut self, slot: usize) {
        if let Some(shape) = self.slots.iter().find(|f| f.slot == slot).map(|f| f.shape) {
            self.speaker = Some(shape);
            self.fresh = false;
        }
    }

    /// `reset_conv_face`：第 0 格的頭像換回第 0 個影格（Exult `change_face_frame(0, 0)`）。
    fn reset(&mut self) {
        if let Some(f) = self.slots.iter_mut().find(|f| f.slot == 0) {
            f.frame = 0;
        }
    }

    /// `remove_npc_face`：拿掉這位（連同台詞）；`shape < 0` 代表全部清掉。
    fn remove(&mut self, shape: i64) {
        self.slots.retain(|f| shape >= 0 && f.shape != shape);
        if !self.slots.iter().any(|f| Some(f.shape) == self.speaker) {
            self.speaker = self.slots.last().map(|f| f.shape);
        }
    }

    fn say(&mut self, note: bool, text: &str) {
        let speaker = self.speaker;
        let Some(f) = self.slots.iter_mut().find(|f| Some(f.shape) == speaker) else { return };
        if !self.fresh {
            f.lines.clear();
            self.fresh = true;
        }
        f.lines.push((note, text.to_string()));
    }

    /// 正在說話者的（shape, frame）。
    fn speaking(&self) -> Option<(i64, i64)> {
        self.slots.iter().find(|f| Some(f.shape) == self.speaker).map(|f| (f.shape, f.frame))
    }
}

#[cfg(test)]
mod face_tests {
    use super::Faces;

    fn text(f: &Faces, shape: i64) -> Vec<&str> {
        f.slots.iter().find(|s| s.shape == shape).map_or(Vec::new(), |s| s.lines.iter().map(|l| l.1.as_str()).collect())
    }

    #[test]
    fn only_two_faces_fit_and_a_third_replaces_the_second() {
        let mut f = Faces::default();
        f.show(12, 0, -1);
        f.show(1, 0, -1);
        f.show(5, 0, -1);
        assert_eq!(f.slots.iter().map(|s| (s.slot, s.shape)).collect::<Vec<_>>(), vec![(0, 12), (1, 5)]);
        assert_eq!(f.speaking(), Some((5, 0)));
    }

    #[test]
    fn showing_a_face_again_keeps_its_frame() {
        let mut f = Faces::default();
        f.show(14, 1, 0);
        f.show(14, 0, 0);
        assert_eq!(f.speaking(), Some((14, 1)));
        f.set_frame(0, 0);
        assert_eq!(f.speaking(), Some((14, 0)));
    }

    #[test]
    fn faces_go_where_the_usecode_puts_them() {
        let mut f = Faces::default();
        f.show(1, 0, 1); // show_npc_face1 先出現：留下第 0 格的空位
        f.show(12, 0, 0);
        assert_eq!(f.slots.iter().map(|s| (s.slot, s.shape)).collect::<Vec<_>>(), vec![(0, 12), (1, 1)]);
        f.remove_slot(0);
        assert_eq!(f.slots.iter().map(|s| s.shape).collect::<Vec<_>>(), vec![1]);
        f.set_frame(1, 3);
        assert_eq!(f.slots[0].frame, 3);
        f.show(7, 2, 0);
        f.make_room_for_avatar();
        assert_eq!(f.slots.iter().map(|s| s.shape).collect::<Vec<_>>(), vec![7]);
    }

    #[test]
    fn interjection_stacks_and_keeps_each_text() {
        let mut f = Faces::default();
        f.begin_batch();
        f.show(12, 0, -1);
        f.say(false, "市長");
        f.begin_batch();
        f.show(1, 0, -1); // Iolo 插話：排在下面，市長的話還在
        f.say(false, "伊奧羅");
        assert_eq!(f.slots.iter().map(|s| s.shape).collect::<Vec<_>>(), vec![12, 1]);
        assert_eq!((text(&f, 12), text(&f, 1)), (vec!["市長"], vec!["伊奧羅"]));
        f.begin_batch();
        f.show(12, 0, -1); // 換回市長：順序不變，只換他的台詞
        f.say(false, "市長又說");
        assert_eq!(f.speaking(), Some((12, 0)));
        assert_eq!((text(&f, 12), text(&f, 1)), (vec!["市長又說"], vec!["伊奧羅"]));
        f.begin_batch();
        f.remove(1);
        assert_eq!((f.slots.len(), f.speaking()), (1, Some((12, 0))));
        f.remove(-1);
        assert!(f.slots.is_empty() && f.speaking().is_none());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn escape_picks_goodbye_in_either_language() {
        let list = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::goodbye(&list(&["加入", "再見"])), Some(1));
        assert_eq!(super::goodbye(&list(&["bye", "name"])), Some(0));
        assert_eq!(super::goodbye(&list(&["是", "否"])), None);
    }
}
