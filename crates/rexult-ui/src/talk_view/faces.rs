//! 對話畫面同時出現的頭像槽位（仿 Exult `Conversation`）：最多兩格，各自保留最後說的話。

#[derive(Debug, Default)]
pub(super) struct FaceSlot {
    /// 第幾格（原版同時最多兩張臉：0、1）。
    pub(super) slot: usize,
    pub(super) shape: i64,
    pub(super) frame: i64,
    pub(super) lines: Vec<(bool, String)>,
}

/// 同時出現的頭像（仿 Exult `Conversation`）：依出現順序排列，各自保留最後說的話。
#[derive(Debug, Default)]
pub(super) struct Faces {
    pub(super) slots: Vec<FaceSlot>,
    /// 正在說話的頭像。
    pub(super) speaker: Option<i64>,
    /// 這一批事件裡說話的人是否已清掉舊台詞。
    fresh: bool,
}

impl Faces {
    pub(super) fn begin_batch(&mut self) {
        self.fresh = false;
    }

    /// 同時最多兩張臉（Exult `face_info` 只有兩格）。
    const MAX: usize = 2;

    /// `show_npc_face`：已在畫面上就維持原樣；新的臉放進 `slot`（-1 = 下一格）。
    /// 指定的格子本來有人就被換掉；只有在仍然滿格時才拿掉第二格。兩者都讓他成為說話者。
    pub(super) fn show(&mut self, shape: i64, frame: i64, slot: i64) {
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
    pub(super) fn remove_slot(&mut self, slot: usize) {
        self.slots.retain(|f| f.slot != slot);
        if !self.slots.iter().any(|f| Some(f.shape) == self.speaker) {
            self.speaker = self.slots.last().map(|f| f.shape);
        }
    }

    /// `change_npc_face0/1`：換這一格的影格。
    pub(super) fn set_frame(&mut self, slot: usize, frame: i64) {
        if let Some(f) = self.slots.iter_mut().find(|f| f.slot == slot) {
            f.frame = frame;
        }
    }

    /// 蛇島：主角要選話時，兩格都有人的話拿掉第二格，騰出位置給主角（Exult `show_avatar_choices`）。
    pub(super) fn make_room_for_avatar(&mut self) {
        if self.slots.len() >= Self::MAX {
            self.remove_slot(Self::MAX - 1);
        }
    }

    /// `set_conversation_slot`：換第 `slot` 個頭像說話。
    pub(super) fn pick(&mut self, slot: usize) {
        if let Some(shape) = self.slots.iter().find(|f| f.slot == slot).map(|f| f.shape) {
            self.speaker = Some(shape);
            self.fresh = false;
        }
    }

    /// `reset_conv_face`：第 0 格的頭像換回第 0 個影格（Exult `change_face_frame(0, 0)`）。
    pub(super) fn reset(&mut self) {
        if let Some(f) = self.slots.iter_mut().find(|f| f.slot == 0) {
            f.frame = 0;
        }
    }

    /// `remove_npc_face`：拿掉這位（連同台詞）；`shape < 0` 代表全部清掉。
    pub(super) fn remove(&mut self, shape: i64) {
        self.slots.retain(|f| shape >= 0 && f.shape != shape);
        if !self.slots.iter().any(|f| Some(f.shape) == self.speaker) {
            self.speaker = self.slots.last().map(|f| f.shape);
        }
    }

    pub(super) fn say(&mut self, note: bool, text: &str) {
        let speaker = self.speaker;
        let Some(f) = self.slots.iter_mut().find(|f| Some(f.shape) == speaker) else { return };
        if !self.fresh {
            f.lines.clear();
            self.fresh = true;
        }
        f.lines.push((note, text.to_string()));
    }

    /// 正在說話者的（shape, frame）。
    pub(super) fn speaking(&self) -> Option<(i64, i64)> {
        self.slots.iter().find(|f| Some(f.shape) == self.speaker).map(|f| (f.shape, f.frame))
    }
}

#[cfg(test)]
mod tests {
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
    fn replacing_slot_zero_keeps_slot_one() {
        let mut f = Faces::default();
        f.show(12, 0, 0);
        f.show(1, 0, 1);
        f.show(5, 0, 0);
        assert_eq!(f.slots.iter().map(|s| (s.slot, s.shape)).collect::<Vec<_>>(), vec![(0, 5), (1, 1)]);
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
