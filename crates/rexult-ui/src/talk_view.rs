//! 「對話」分頁：用 usecode 虛擬機跑 NPC 對話，可套用目前的譯文即時預覽。
//!
//! 左邊是有對話函式的 NPC 清單；右邊是頭像、對話紀錄，以及「繼續」與答案按鈕。
//! 一切邏輯都在 `rexult_data::vm`；這裡只負責把 [`Stop`] 與 [`Event`] 畫出來。

mod compact;
mod faces;
mod vm_host;
use faces::Faces;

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

/// 固定的亂數種子（0 = 沒固定）。重播與測試用，讓每次開遊戲的骰子都一樣。
static FIXED_SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 固定亂數種子；`0` 恢復用現在時刻。
pub fn fix_seed(seed: u64) {
    FIXED_SEED.store(seed, std::sync::atomic::Ordering::Relaxed);
}

/// 亂數種子：固定過就用固定的，否則是現在時刻。
pub fn clock_seed() -> u64 {
    let fixed = FIXED_SEED.load(std::sync::atomic::Ordering::Relaxed);
    if fixed != 0 {
        return fixed;
    }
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
    minute: i64,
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
    /// 等著呼叫端以 `drop_image` 釋放的舊頭像影像。
    stale_images: Vec<Arc<RenderImage>>,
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
            minute: 0,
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
            stale_images: Vec::new(),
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

    /// 放大方式換了：重做留著的影像，回傳被替換掉的舊影像供呼叫端釋放。
    pub fn refresh_images(&mut self) -> Vec<Arc<gpui::RenderImage>> {
        let mut stale: Vec<Arc<gpui::RenderImage>> = self.face_cache.drain().filter_map(|(_, v)| v).collect();
        if self.avatar_face.is_some() {
            let next = self.face_image(0, 0);
            if let Some(old) = std::mem::replace(&mut self.avatar_face, next) {
                stale.push(old);
            }
        }
        if let Some(s) = self.faces_on.speaker {
            let f = self.faces_on.slots.iter().find(|x| x.shape == s).map_or(0, |x| x.frame);
            let next = self.face_image(s, f);
            if let Some(old) = std::mem::replace(&mut self.face, next) {
                stale.push(old);
            }
        }
        stale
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
        self.set_face(None);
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

    /// 遊戲內：對世界物件執行 usecode（雙擊事件）。`call` 為 `(item, func, event)`，`objs` 是物件快照；
    /// `npc_pos` 讓 usecode 看得到 NPC 的位置。執行後用 [`Self::take_world`] 取回變更。
    pub fn start_object(
        &mut self,
        (item, func, event): (usize, u32, i64),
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
        self.set_face(None);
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

    /// 確保有可用的 VM（遊戲內沿用，翻譯變動時重建但保留旗標）。失敗時回傳 false。
    fn ensure_vm(&mut self) -> bool {
        let patch = if self.use_patch { self.patch.as_deref() } else { None };
        // 遊戲內：沿用同一個 VM，旗標與 NPC 狀態（例如「見過面」）才會跨對話保留。
        let reuse = self.compact && !self.vm_stale && self.vm.is_ok();
        if reuse {
            if let Ok(vm) = &mut self.vm {
                vm.hour = self.hour;
                vm.minute = self.minute;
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
                    vm.minute = self.minute;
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
                | Event::BeginCasting { .. }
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
                    let next = self.face_image(shape, frame);
                    self.set_face(next);
                    self.face_step = self.has_cycling_colors(shape, frame).then_some(0);
                }
                None => {
                    self.face_frame = None;
                    self.face_step = None;
                    self.set_face(None);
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
    /// 回傳被替換掉的舊影像供呼叫端以 `drop_image` 釋放。
    pub fn cycle_face(&mut self, step: u32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let (Some((shape, frame)), Some(old)) = (self.face_frame, self.face_step) else { return None };
        if old == step {
            return None;
        }
        self.face_step = Some(step);
        let next = self.face_image_at(shape, frame, step);
        let prev = std::mem::replace(&mut self.face, next);
        cx.notify();
        prev
    }

    /// 取出等待呼叫端呼叫 `drop_image` 釋放的舊影像。
    pub fn take_stale_images(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.stale_images)
    }

    fn set_face(&mut self, next: Option<Arc<RenderImage>>) {
        if let Some(old) = std::mem::replace(&mut self.face, next) {
            self.stale_images.push(old);
        }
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

impl Render for TalkView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.stale_images.drain(..) {
            cx.drop_image(old, Some(window));
        }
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
