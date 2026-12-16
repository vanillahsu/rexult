//! 打中了卻沒受傷（Exult `Actor::apply_damage`）：一聲格擋；護甲吃掉的另外描一下紅邊。

use super::{sounds, GameView};

impl GameView {
    /// 近身與射擊：聲音跟著出手的動作走。`absorbed`：護甲吃掉傷害（穿著對這種傷害免疫的
    /// 防具則只有聲音）。
    pub(super) fn blocked(&mut self, npc: usize, weapon: Option<u16>, shooting: bool, absorbed: bool) {
        let wait = self.strike_len(weapon, shooting);
        self.block_after(wait, npc, absorbed);
    }

    /// 陷阱、爆炸、usecode 這類沒有出手動作的：下一拍就播。
    pub(super) fn blocked_now(&mut self, npc: usize, absorbed: bool) {
        self.block_after(1, npc, absorbed);
    }

    fn block_after(&mut self, wait: u32, npc: usize, absorbed: bool) {
        // 黑門 5 號；蛇島是 `bgconv` 換過的編號。
        let num = if self.is_si { 61 } else { 5 };
        self.sounds.push(wait, num, sounds::BLOCKED);
        if absorbed {
            self.hurt.outline(npc);
            self.dirty = true;
        }
    }
}
