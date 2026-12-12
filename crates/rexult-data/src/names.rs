//! 依影格（外觀）區分的物品名稱：藥材、食物、桌上雜物…（Exult 的 `Game_object::get_name`）。
//! 對照表取自 Exult 的 `shape_info.txt`，名稱本身在 `TEXT.FLX` 第 0x500 筆之後。

use std::collections::HashMap;

use crate::game::GameKind;
use crate::text::display_name;

/// `TEXT.FLX` 裡「雜項名稱」的起點。
pub const MISC_BASE: usize = 0x500;

#[derive(Debug, Clone, Copy)]
struct Entry {
    frame: i32,
    quality: i32,
    kind: i32,
    msg: i32,
    other: i32,
}

/// 查名稱時需要的文字來源。
pub struct NameSources<'a> {
    /// shape 本身的名稱。
    pub shape: &'a str,
    /// 雜項名稱第 n 筆。
    pub misc: &'a dyn Fn(usize) -> Option<String>,
    /// NPC 編號 → 名字（不存在或沒名字回 `None`）。
    pub npc: &'a dyn Fn(usize) -> Option<String>,
}

pub struct FrameNames(HashMap<u16, Vec<Entry>>);

impl FrameNames {
    pub fn for_game(kind: GameKind) -> Self {
        Self::parse(match kind {
            GameKind::BlackGate => include_str!("../data/bg_frame_names.txt"),
            GameKind::SerpentIsle => include_str!("../data/si_frame_names.txt"),
        })
    }

    fn parse(text: &str) -> Self {
        let mut map: HashMap<u16, Vec<Entry>> = HashMap::new();
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix(':') else { continue };
            let v: Vec<i32> = rest.split('/').filter_map(|f| f.trim().parse().ok()).collect();
            let [shape, frame, quality, kind, ..] = v[..] else { continue };
            let entry = Entry { frame, quality, kind, msg: v.get(4).copied().unwrap_or(-255), other: v.get(5).copied().unwrap_or(-255) };
            map.entry(shape as u16).or_default().push(entry);
        }
        Self(map)
    }

    /// 比對順序同 Exult：(影格, 品質) → (影格, 任意) → (任意, 品質) → (任意, 任意)。
    fn find(&self, shape: u16, frame: u8, quality: i32) -> Option<Entry> {
        let list = self.0.get(&shape)?;
        let f = frame as i32;
        [(f, quality), (f, -1), (-1, quality), (-1, -1)].iter().find_map(|&(f, q)| list.iter().find(|e| e.frame == f && e.quality == q).copied())
    }

    /// 物品顯示名稱。`quality` 是 `None` 代表沒有品質欄位或不知道；回傳空字串代表不顯示。
    pub fn name(&self, shape: u16, frame: u8, quality: Option<u8>, quantity: u16, src: &NameSources) -> String {
        let plain = |raw: &str| display_name(raw, quantity);
        let Some(e) = self.find(shape, frame, quality.map_or(-1, i32::from)) else { return plain(src.shape) };
        let misc = |i: i32| usize::try_from(i).ok().and_then(|i| (src.misc)(i));
        match e.kind {
            -255 => plain(src.shape),
            k if k < 0 => String::new(),
            0 => misc(e.msg).map_or_else(|| plain(src.shape), |m| plain(&m)),
            1 | 2 => {
                let Some(msg) = misc(e.msg) else { return plain(src.shape) };
                let other = misc(e.other).unwrap_or_else(|| src.shape.to_string());
                if e.kind == 1 {
                    other + &msg
                } else {
                    msg + &other
                }
            }
            _ => {
                // 3、4：接上 NPC 的名字（骨灰罈）。屍體（沒有預設名稱的）不知道會復活成誰，用種類名稱。
                let who = if e.other == -255 { None } else { quality.and_then(|q| (src.npc)(q as usize)) };
                match (who, misc(e.msg)) {
                    (Some(who), Some(msg)) => {
                        if e.kind == 3 {
                            who + &msg
                        } else {
                            msg + &who
                        }
                    }
                    _ if e.other == -1 => String::new(),
                    _ => misc(e.other).map_or_else(|| plain(src.shape), |m| plain(&m)),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_names_follow_exult() {
        let t = FrameNames::parse(":842/0/-1/0/0\n:912/-1/-1/-1\n:912/0/-1/-255\n:914/0/-1/3/350/306\n");
        let misc = |i: usize| [(0, "/黑珍珠//s"), (306, "骨灰罈"), (350, "的骨灰")].iter().find(|m| m.0 == i).map(|m| m.1.to_string());
        let npc = |n: usize| (n == 3).then(|| "Dupre".to_string());
        let name = |shape, frame, q, n| t.name(shape, frame, q, n, &NameSources { shape: "藥材", misc: &misc, npc: &npc });
        assert_eq!(name(842, 0, None, 3), "3 黑珍珠");
        assert_eq!(name(842, 7, None, 1), "藥材");
        assert_eq!(name(912, 0, None, 1), "藥材");
        assert_eq!(name(912, 5, None, 1), "");
        assert_eq!(name(914, 0, Some(3), 1), "Dupre的骨灰");
        assert_eq!(name(914, 0, None, 1), "骨灰罈");
    }
}
