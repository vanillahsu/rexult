//! 存檔欄位的面板（Exult 的 `Newfile_gump`）。第 1 欄就是 F5／F9 用的快速存檔。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::*;

const SLOTS: usize = 10;

/// 一個欄位裡現有的東西。
struct Slot {
    /// 遊戲裡的時間與角色名字；讀不懂的檔案另外註明。
    summary: String,
    /// 多久以前存的。
    age: String,
    /// 旁邊是否有自動備份（`.bak`）。
    has_bak: bool,
}

#[derive(Default)]
pub(super) struct Saves {
    open: Option<Vec<Option<Slot>>>,
    /// 按過一次「存」、等著確認覆蓋的欄位。
    overwrite: Option<usize>,
    /// 按過一次「刪」、等著確認刪除的欄位。
    delete_confirm: Option<usize>,
}

impl Saves {
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// 第 `n`（0 起算）欄的檔案：第一欄是原本的存檔，其餘在旁邊加編號。
fn slot_path(quick: &Path, n: usize) -> PathBuf {
    if n == 0 {
        return quick.to_path_buf();
    }
    let stem = quick.file_stem().and_then(|s| s.to_str()).unwrap_or("save");
    quick.with_file_name(format!("{stem}-{}.sav", n + 1))
}

fn age(since: SystemTime) -> String {
    let secs = SystemTime::now().duration_since(since).map_or(0, |d| d.as_secs());
    match secs {
        0..60 => "剛剛".to_string(),
        60..3600 => format!("{} 分鐘前", secs / 60),
        3600..86400 => format!("{} 小時前", secs / 3600),
        _ => format!("{} 天前", secs / 86400),
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut bak = path.as_os_str().to_os_string();
    bak.push(".bak");
    PathBuf::from(bak)
}

fn format_summary(sd: &rexult_data::save::SaveData) -> String {
    let day = sd.world.as_ref().map_or(0, |w| w.day);
    let in_party = 1u64 << rexult_data::vm::FLAG_IN_PARTY;
    let dead = 1u64 << rexult_data::vm::FLAG_DEAD;
    let party = 1 + sd.npc_flags.iter().skip(1).filter(|&&f| f & in_party != 0 && f & dead == 0).count();
    format!("{}　第 {} 天 {:02}:{:02}　({}, {})　{} 人", sd.name.as_deref().unwrap_or_default(), day + 1, sd.clock % 1440 / 60, sd.clock % 60, sd.avatar.0, sd.avatar.1, party)
}

fn describe(path: &Path) -> Option<Slot> {
    let meta = std::fs::metadata(path).ok()?;
    let summary = match std::fs::read(path).ok().and_then(|b| rexult_data::save::SaveData::from_bytes(&b).ok()) {
        Some(sd) => format_summary(&sd),
        None => "（無法讀取）".to_string(),
    };
    Some(Slot { summary, age: meta.modified().map_or_else(|_| String::new(), age), has_bak: backup_path(path).exists() })
}

impl GameView {
    pub(super) fn saves_open(&self) -> bool {
        self.saves.open.is_some()
    }

    pub(super) fn has_saves(&self) -> bool {
        (0..SLOTS).any(|n| slot_path(&self.save_path, n).exists())
    }

    pub(super) fn close_saves(&mut self) {
        self.saves = Default::default();
    }

    pub(super) fn toggle_saves(&mut self, cx: &mut Context<Self>) {
        if self.saves_open() {
            self.close_saves();
        } else {
            self.list_saves();
        }
        cx.notify();
    }

    fn list_saves(&mut self) {
        self.saves.open = Some((0..SLOTS).map(|n| describe(&slot_path(&self.save_path, n))).collect());
    }

    /// 對第 `n` 欄存檔或讀檔：暫時把快速存檔的路徑換成那一欄。
    fn use_slot(&mut self, n: usize, save: bool, cx: &mut Context<Self>) {
        if save && self.saves.overwrite != Some(n) && slot_path(&self.save_path, n).exists() {
            self.saves.overwrite = Some(n);
            cx.notify();
            return;
        }
        let path = slot_path(&self.save_path, n);
        let quick = std::mem::replace(&mut self.save_path, path);
        self.close_saves();
        if save {
            self.save_game(cx);
        } else {
            self.load_game(cx);
        }
        self.save_path = quick;
    }

    /// 從第 `n` 欄的 `.bak` 備份讀檔（不會覆蓋目前存檔）。
    fn load_backup(&mut self, n: usize, cx: &mut Context<Self>) {
        let bak = backup_path(&slot_path(&self.save_path, n));
        let quick = std::mem::replace(&mut self.save_path, bak);
        self.close_saves();
        self.load_game(cx);
        self.save_path = quick;
    }

    /// 刪除第 `n` 欄存檔（兩段確認）。
    fn delete_slot(&mut self, n: usize, cx: &mut Context<Self>) {
        if self.saves.delete_confirm != Some(n) {
            self.saves.delete_confirm = Some(n);
            cx.notify();
            return;
        }
        let path = slot_path(&self.save_path, n);
        match std::fs::remove_file(&path) {
            Ok(()) => {
                let bak = backup_path(&path);
                if bak.exists() {
                    let _ = std::fs::remove_file(&bak);
                }
                self.status = format!("已刪除存檔欄位 {}", n + 1).into();
                self.saves.delete_confirm = None;
                self.list_saves();
            }
            Err(e) => self.status = format!("刪除失敗：{e}").into(),
        }
        cx.notify();
    }

    pub(super) fn saves_panel(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let slots = self.saves.open.as_ref()?;
        let rows = slots.iter().enumerate().map(|(n, slot)| {
            let confirm = self.saves.overwrite == Some(n);
            let del_confirm = self.saves.delete_confirm == Some(n);
            let has_bak = slot.as_ref().is_some_and(|s| s.has_bak);
            let text = slot.as_ref().map_or_else(|| "（空的）".to_string(), |s| format!("{}　{}", s.summary, s.age));
            h_flex()
                .gap_2()
                .items_center()
                .child(div().w(px(70.)).text_sm().text_color(rgb(theme::PARCHMENT_MUTED)).child(if n == 0 { "快速".to_string() } else { format!("欄位 {}", n + 1) }))
                .child(div().w(px(380.)).text_sm().child(text))
                // 還在主選單時沒有可存的進度。
                .when(!self.choosing, |d| d.child(theme::parchment_btn(("save", n), if confirm { "確定覆蓋？" } else { "存" }).on_click(cx.listener(move |t, _, _, cx| t.use_slot(n, true, cx)))))
                .when(slot.is_some(), |d| d.child(theme::parchment_btn(("load", n), "讀").on_click(cx.listener(move |t, _, _, cx| t.use_slot(n, false, cx)))))
                .when(has_bak, |d| d.child(theme::parchment_btn(("bak", n), "備份").on_click(cx.listener(move |t, _, _, cx| t.load_backup(n, cx)))))
                .when(slot.is_some(), |d| d.child(theme::parchment_btn(("del", n), if del_confirm { "刪除含備份？" } else { "刪" }).on_click(cx.listener(move |t, _, _, cx| t.delete_slot(n, cx)))))
        });
        let panel = v_flex()
            .gap_2()
            .p_5()
            .bg(rgb(theme::PARCHMENT_BG))
            .border_2()
            .border_color(rgb(theme::PARCHMENT_BORDER))
            .rounded_sm()
            .text_color(rgb(theme::PARCHMENT_INK))
            .child(div().text_lg().font_weight(FontWeight::BOLD).child("存檔／讀檔"))
            .children(rows)
            .child(h_flex().pt_1().child(theme::parchment_btn("saves-close", "關閉（O / Esc）").on_click(cx.listener(|t, _, _, cx| {
                t.close_saves();
                cx.notify();
            }))));
        Some(
            div()
                .id("saves-overlay")
                .occlude()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(theme::BACKDROP))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|t, _, _, cx| {
                        t.close_saves();
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{backup_path, format_summary, slot_path};
    use std::path::Path;

    #[test]
    fn first_slot_is_the_quick_save() {
        let quick = Path::new("/a/bg.sav");
        assert_eq!(slot_path(quick, 0), quick);
        assert_eq!(slot_path(quick, 2), Path::new("/a/bg-3.sav"));
        assert_eq!(backup_path(quick), Path::new("/a/bg.sav.bak"));
    }

    #[test]
    fn format_summary_shows_coords_and_living_party_count() {
        let mut sd = rexult_data::save::SaveData { name: Some("聖者".into()), clock: 12 * 60 + 30, avatar: (935, 1134, 0), ..Default::default() };
        let in_party = 1u64 << rexult_data::vm::FLAG_IN_PARTY;
        let dead = 1u64 << rexult_data::vm::FLAG_DEAD;
        sd.npc_flags = vec![0, in_party, in_party | dead, in_party];
        let s = format_summary(&sd);
        assert_eq!(s, "聖者　第 1 天 12:30　(935, 1134)　3 人");
    }
}
