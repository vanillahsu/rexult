//! 打中了卻沒受傷（Exult `Actor::apply_damage`）：一聲格擋；護甲吃掉的另外描一下紅邊。

use super::{sounds, GameView};

impl GameView {
    /// 近身與射擊：等 `wait` 拍（出手動作或飛行）。`absorbed`：護甲吃掉傷害（穿著對這種傷害
    /// 免疫的防具則只有聲音）。
    pub(super) fn blocked(&mut self, npc: usize, wait: u32, absorbed: bool) {
        self.block_after(wait, npc, absorbed);
    }

    /// 陷阱、爆炸、usecode 這類沒有出手動作的：下一拍就播。
    pub(super) fn blocked_now(&mut self, npc: usize, absorbed: bool) {
        self.block_after(1, npc, absorbed);
    }

    fn block_after(&mut self, wait: u32, npc: usize, absorbed: bool) {
        if self.audible(npc) {
            // 黑門 5 號；蛇島是 `bgconv` 換過的編號。
            let num = if self.is_si { 61 } else { 5 };
            self.sounds.push(wait, num, sounds::BLOCKED);
        }
        if absorbed {
            self.hurt.outline(npc);
            self.dirty = true;
        }
    }
}
