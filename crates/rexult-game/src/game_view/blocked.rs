//! 打中了卻沒受傷（Exult `Actor::apply_damage`）：一聲格擋；護甲吃掉的另外描一下紅邊。

use super::{sounds, GameView};

impl GameView {
    /// `absorbed`：護甲吃掉傷害（穿著對這種傷害免疫的防具則只有聲音）。
    pub(super) fn blocked(&mut self, npc: usize, weapon: Option<u16>, shooting: bool, absorbed: bool) {
        // 黑門 5 號；蛇島是 `bgconv` 換過的編號。
        let num = if self.is_si { 61 } else { 5 };
        let wait = self.strike_len(weapon, shooting);
        self.sounds.push(wait, num, sounds::BLOCKED);
        if absorbed {
            self.hurt.outline(npc);
            self.dirty = true;
        }
    }
}
