//! 無視窗的重播（測試用）：在 gpui 的測試環境裡建出真正的 `GameView`，用虛擬時鐘與固定亂數種子，
//! 照腳本開始新遊戲、按鍵、點滑鼠、讓時間流逝，每個檢查點把世界與介面狀態壓成雜湊。
//! 同樣的腳本和遊戲資料，雜湊序列一定一樣；改了規則之後雜湊變了就表示行為變了。
//!
//! 腳本是純文字，每行一個指令（`#` 開頭是註解）：
//! ```text
//! game si|bg      用哪一款遊戲（第一行）
//! seed 7          亂數種子
//! start           跳過片頭，開始新遊戲
//! wait 2000       讓時間流逝（毫秒，虛擬時鐘）
//! key up 5        按鍵（gpui 的鍵名，例如 up、enter、space、escape、n），可以接次數
//! click 400 300   在視窗座標按一下左鍵
//! talk            把進行中的對話按到結束（Escape，不行就選第 1 項，最多 300 次）
//! settle [秒]     開場劇情、對話都演完，聖者連續自由行動這麼久（預設 4 秒）才往下（最多 5 分鐘虛擬時間）
//! digest          記一個檢查點
//! ```

use super::GameView;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use rexult_data::game::{GameDir, GameKind};
use std::time::Duration;

/// 虛擬時間每一步的長度（毫秒）：比最短的計時器（10 毫秒）粗，省下重畫的時間。
const STEP_MS: u64 = 50;
/// 單純等待（`wait`、`settle`）用的步長：沒有輸入，粗一點省下大半的重畫。
const IDLE_STEP_MS: u64 = 250;

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Start,
    Wait(u64),
    Key(String, u32),
    Click(f32, f32),
    Talk,
    Settle(u32),
    Digest,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub game: GameKind,
    pub seed: u64,
    pub steps: Vec<Step>,
}

impl Script {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut s = Script { game: GameKind::BlackGate, seed: 1, steps: Vec::new() };
        for (no, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let w: Vec<&str> = line.split_whitespace().collect();
            let bad = || format!("第 {} 行看不懂：{line}", no + 1);
            let num = |i: usize| w.get(i).and_then(|t| t.parse::<u64>().ok()).ok_or_else(bad);
            match w[0] {
                "game" => {
                    s.game = match w.get(1).copied() {
                        Some("bg") => GameKind::BlackGate,
                        Some("si") => GameKind::SerpentIsle,
                        _ => return Err(bad()),
                    }
                }
                "seed" => s.seed = num(1)?.max(1),
                "start" => s.steps.push(Step::Start),
                "wait" => s.steps.push(Step::Wait(num(1)?)),
                "key" => s.steps.push(Step::Key(w.get(1).ok_or_else(bad)?.to_string(), if w.len() > 2 { num(2)? as u32 } else { 1 })),
                "click" => s.steps.push(Step::Click(num(1)? as f32, num(2)? as f32)),
                "talk" => s.steps.push(Step::Talk),
                "settle" => s.steps.push(Step::Settle(if w.len() > 1 { num(1)? as u32 } else { 4 })),
                "digest" => s.steps.push(Step::Digest),
                _ => return Err(bad()),
            }
        }
        Ok(s)
    }
}

struct Fnv(u64);

impl Fnv {
    fn put(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn text(&mut self, s: &str) {
        s.bytes().for_each(|b| self.put(u64::from(b)));
        self.put(0xff);
    }
}

/// 介面與世界目前的狀態：世界（NPC、物件）、聖者、時間、背包、狀態列、對話與劇情是否進行中。
fn digest(view: &Entity<GameView>, cx: &mut VisualTestContext) -> u64 {
    view.update(cx, |t, cx| {
        let mut h = Fnv(0xcbf2_9ce4_8422_2325);
        if let Ok(l) = &t.data {
            h.put(rexult_data::replay::digest(&l.map));
            if let Some(a) = l.map.npcs.first() {
                h.put(u64::from(a.cur.0) | u64::from(a.cur.1) << 16 | u64::from(a.tz) << 32 | u64::from(a.facing) << 40 | u64::from(a.frame) << 48);
                h.put(a.props[3] as u64);
            }
        }
        h.put(u64::from(t.clock) | u64::from(t.day) << 32);
        h.put(t.inventory.iter().fold(0u64, |acc, i| acc.wrapping_mul(31).wrapping_add(u64::from(i.shape) << 8 | u64::from(i.frame))));
        h.text(&t.status);
        h.put(u64::from(t.talking) | u64::from(t.frozen(cx)) << 1 | u64::from(t.choosing) << 2 | (t.scripts.len() as u64) << 8);
        h.0
    })
}

/// 讓時間流逝 `ms` 毫秒（虛擬）：時鐘和 gpui 的計時器一起走。
fn advance(cx: &mut VisualTestContext, ms: u64) {
    advance_by(cx, ms, STEP_MS);
}

fn advance_by(cx: &mut VisualTestContext, ms: u64, step: u64) {
    let mut left = ms;
    while left > 0 {
        let d = left.min(step);
        crate::clock::advance(Duration::from_millis(d));
        cx.executor().advance_clock(Duration::from_millis(d));
        cx.run_until_parked();
        left -= d;
    }
}

/// 跑一遍腳本，回傳每個檢查點的 `(第幾個檢查點, 雜湊)`。找不到遊戲資料回傳 `None`。
pub fn run(cx: &mut TestAppContext, script: &Script) -> Option<Vec<(u32, u64)>> {
    let dir = match script.game {
        GameKind::BlackGate => "/Library/Application Support/Exult/blackgate",
        GameKind::SerpentIsle => "/Library/Application Support/Exult/serpentisle",
    };
    let game = GameDir::detect(dir, None).ok()?;
    crate::audio::SILENT.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::clock::use_virtual();
    rexult_ui::talk_view::fix_seed(script.seed);
    cx.update(gpui_kit::init);
    let (view, vcx) = cx.add_window_view(|window, cx| GameView::new(&game, window, cx));
    vcx.update(|window, cx| {
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    let mut out = Vec::new();
    for step in &script.steps {
        match step {
            Step::Start => {
                view.update(vcx, |t, cx| {
                    t.ending = None;
                    t.start_game(false, cx);
                });
            }
            Step::Wait(ms) => advance_by(vcx, *ms, IDLE_STEP_MS),
            Step::Key(k, n) => {
                for _ in 0..*n {
                    vcx.simulate_keystrokes(k);
                    advance(vcx, STEP_MS);
                }
            }
            Step::Click(x, y) => {
                vcx.simulate_click(gpui_kit::point(gpui_kit::px(*x), gpui_kit::px(*y)), gpui_kit::Modifiers::default());
                advance(vcx, STEP_MS);
            }
            Step::Talk => end_talk(&view, vcx),
            Step::Settle(secs) => {
                // 連續 4 秒既沒凍結也沒在對話才算演完（劇情之間會有短暫的空檔）。
                let mut free = 0;
                for _ in 0..600 {
                    if view.read_with(vcx, |t, _| t.talking) {
                        end_talk(&view, vcx);
                        free = 0;
                    } else if view.update(vcx, |t, cx| t.frozen(cx)) {
                        free = 0;
                    } else {
                        free += 1;
                        if free >= secs * 2 {
                            break;
                        }
                    }
                    advance_by(vcx, 500, IDLE_STEP_MS);
                }
            }
            Step::Digest => {
                if std::env::var_os("REXULT_TRACE").is_some() {
                    let (tk, st, pos) = view.read_with(vcx, |t, _| (t.talking, t.status.to_string(), t.avatar()));
                    let fz = view.update(vcx, |t, cx| t.frozen(cx));
                    eprintln!("digest {}: talking={tk} frozen={fz} pos={pos:?} {st}", out.len() + 1);
                }
                out.push((out.len() as u32 + 1, digest(&view, vcx)))
            }
        }
    }
    Some(out)
}

/// 把進行中的對話按到結束：先 Escape（選項上等於「再見」），沒用就選第 1 項。
fn end_talk(view: &Entity<GameView>, cx: &mut VisualTestContext) {
    for i in 0..300 {
        if !view.read_with(cx, |t, _| t.talking) {
            break;
        }
        cx.simulate_keystrokes(if i % 2 == 0 { "escape" } else { "1" });
        advance(cx, 250);
    }
}

pub fn render(trace: &[(u32, u64)]) -> String {
    trace.iter().map(|(i, h)| format!("{i} {h:016x}\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_parse_and_reject_garbage() {
        let s = Script::parse("# 註解\ngame si\nseed 9\nstart\nwait 500\nkey up 3\nkey enter\nclick 10 20\ntalk\nsettle\ndigest # 記一個\n").unwrap();
        assert_eq!((s.game, s.seed), (GameKind::SerpentIsle, 9));
        assert_eq!(s.steps, vec![Step::Start, Step::Wait(500), Step::Key("up".into(), 3), Step::Key("enter".into(), 1), Step::Click(10.0, 20.0), Step::Talk, Step::Settle(4), Step::Digest]);
        assert!(Script::parse("game moon").is_err());
        assert!(Script::parse("wait soon").is_err());
        assert!(Script::parse("jump").is_err());
    }

    /// 腳本在真正的 `GameView` 上跑兩次，每個檢查點的雜湊都一樣；也和 `tests/golden` 的基準一樣。
    /// 確定是有意的改動，就用 `REXULT_BLESS=1 cargo test -p rexult-game replay` 重新取得基準。
    #[gpui_kit::test]
    fn replays_are_deterministic_and_match_the_golden_traces(cx: &mut TestAppContext) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut names: Vec<String> = std::fs::read_dir(root.join("replay")).map(|d| d.filter_map(|e| e.ok()?.path().file_stem()?.to_str().map(String::from)).collect()).unwrap_or_default();
        names.sort();
        for name in names {
            let text = std::fs::read_to_string(root.join(format!("replay/{name}.txt"))).unwrap_or_default();
            let script = Script::parse(&text).unwrap_or_else(|e| panic!("{name}：{e}"));
            let Some(first) = run(cx, &script) else { continue };
            assert!(first.windows(2).any(|w| w[0].1 != w[1].1), "{name}：畫面與世界完全沒變");
            let golden = root.join(format!("golden/{name}.txt"));
            if std::env::var_os("REXULT_BLESS").is_some() {
                let _ = std::fs::create_dir_all(root.join("golden"));
                let _ = std::fs::write(&golden, render(&first));
            }
            let want = std::fs::read_to_string(&golden).unwrap_or_else(|_| panic!("{name}：沒有基準（tests/golden/{name}.txt），用 REXULT_BLESS=1 產生"));
            assert_eq!(render(&first), want, "{name}：和基準不同");
        }
    }

    /// 診斷：把使用者存檔（只讀進記憶體，不寫回）套進遊戲，看隊友讀檔後站在哪、什麼高度。
    /// `cargo test -p rexult-game party_after_load -- --ignored --nocapture`
    #[gpui_kit::test]
    #[ignore = "診斷：讀使用者存檔（只讀）"]
    fn party_after_load(cx: &mut TestAppContext) {
        let home = std::env::var("HOME").unwrap_or_default();
        for (name, dir) in [
            ("bg.sav", "/Library/Application Support/Exult/blackgate"),
            ("si.sav", "/Library/Application Support/Exult/serpentisle"),
            ("si.sav.bak-before-orb-fix", "/Library/Application Support/Exult/serpentisle"),
        ] {
            let Ok(bytes) = std::fs::read(format!("{home}/Library/Application Support/rexult/{name}")) else { continue };
            let Ok(sd) = rexult_data::save::SaveData::from_bytes(&bytes) else { continue };
            let Ok(game) = GameDir::detect(dir, None) else { continue };
            crate::audio::SILENT.store(true, std::sync::atomic::Ordering::Relaxed);
            crate::clock::use_virtual();
            cx.update(gpui_kit::init);
            let (view, vcx) = cx.add_window_view(|window, cx| GameView::new(&game, window, cx));
            view.update(vcx, |t, cx| {
                t.ending = None;
                t.start_game(false, cx);
            });
            advance_by(vcx, 3000, IDLE_STEP_MS);
            view.update(vcx, |t, cx| t.apply_save(sd.clone(), cx));
            for round in 0..6 {
                view.read_with(vcx, |t, _| {
                    if let Ok(l) = &t.data {
                        let a = &l.map.npcs[0];
                        eprintln!("{name} r{round}: 聖者 {:?} tz {}", a.cur, a.tz);
                        for (i, n) in l.map.npcs.iter().enumerate().skip(1).take(10).filter(|(_, n)| n.follow) {
                            eprintln!("   #{i} {:?} tz {} 動作 {:?} held {}", n.cur, n.tz, n.action, n.held);
                        }
                    }
                });
                advance_by(vcx, 1000, STEP_MS);
            }
        }
    }
}
