//! `MONSTERS.DAT`：怪物的屬性。格式：第 1 byte 為筆數，之後每筆 25 bytes（shape:u16 + 23 bytes）。

use crate::game::{GameDir, GameKind};
use crate::state::Item;
use crate::Result;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, Default)]
pub struct MonsterInfo {
    pub strength: u8,
    pub dexterity: u8,
    pub intelligence: u8,
    pub combat: u8,
    /// 0 中立 1 善良 2 邪惡 3 混沌。
    pub alignment: u8,
    pub armor: u8,
    /// bit：0 飛 1 游泳 2 走 3 幽體 4 不留屍體 6 開始隱形 7 看得見隱形。
    pub flags: u8,
    /// `EQUIP.DAT` 的第幾筆（1 起算；0 = 不配裝）。
    pub equip: u8,
    /// 攻擊時的音效（目前這款遊戲的編號）。
    pub sfx: Option<u16>,
    /// 免疫的物件旗標（睡著 1、麻痺 7、中毒 8 的位元）。
    pub immune_flags: u32,
    /// 徒手打得到的距離。
    pub reach: u8,
    /// 免疫與弱點的傷害種類（位元）。
    pub immune: u8,
    pub vulnerable: u8,
    pub cant_die: bool,
    /// 打鬥時不喊叫、受傷不流血。
    pub cant_yell: bool,
    pub cant_bleed: bool,
    /// 挨打有一半機會分裂（史萊姆）。
    pub splits: bool,
    /// 打倒牠的基本經驗值（Exult `Monster_info::get_base_xp_value`）。
    pub base_xp: u8,
}

impl MonsterInfo {
    /// 剛生出來時的屬性（同 `Npc::props` 的順序）。護甲不是屬性，打的時候直接查表（[`crate::combat::armor_points`]）。
    pub fn props(&self) -> [i64; 10] {
        let hp = i64::from(self.strength).max(1);
        [hp, self.dexterity.into(), self.intelligence.into(), hp, self.combat.into(), 0, 0, 0, 0, 0]
    }

    /// 同上，力量、敏捷、智力、戰鬥上下浮動（Exult `Randomize_initial_stat`）。
    pub fn rolled_props(&self, roll: &mut dyn FnMut(u32) -> u32) -> [i64; 10] {
        let mut p = self.props();
        for k in [0, 1, 2, 4] {
            let Some(v) = p.get_mut(k) else { continue };
            let base = u32::try_from(*v).unwrap_or(0);
            *v = i64::from(match base {
                0 => 1,
                1..=7 => roll(base) + roll(base) + 1,
                _ => base + roll(5) + roll(5) - 4,
            });
        }
        p[3] = p[0];
        p
    }
}

/// 怪物的特殊能力。原版寫死在程式裡，Exult 放在 `shape_info.txt` 的 `actor_flags`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Abilities {
    pub teleport: bool,
    pub summon: bool,
    pub invisible: bool,
}

pub fn abilities(kind: GameKind, shape: u16) -> Abilities {
    let (teleport, summon, invisible) = match kind {
        GameKind::BlackGate => (
            // 法師、巫妖會瞬移。
            matches!(shape, 154 | 354 | 445 | 446 | 519),
            matches!(shape, 154 | 299 | 317 | 354 | 382 | 445 | 446 | 519 | 534),
            matches!(shape, 154 | 299 | 317 | 354 | 445 | 446 | 504 | 511 | 519),
        ),
        GameKind::SerpentIsle => (false, false, matches!(shape, 511 | 981)),
    };
    Abilities { teleport, summon, invisible }
}

/// `EQUIP.DAT` 一筆裡的一個元素。
#[derive(Debug, Clone, Copy)]
pub struct Gear {
    pub shape: u16,
    /// 百分比。
    pub probability: u8,
    pub quantity: u8,
}

/// `EQUIP.DAT`：第 1 byte 為筆數，每筆 10 個元素（shape:u16、機率:u8、數量:u8、2 bytes 未用）。
pub fn read_equip(game: &GameDir) -> Result<Vec<Vec<Gear>>> {
    let data = std::fs::read(game.file("EQUIP.DAT")?)?;
    let Some((&count, rest)) = data.split_first() else { return Ok(Vec::new()) };
    Ok(rest
        .as_chunks::<60>()
        .0
        .iter()
        .take(count as usize)
        .map(|r| r.as_chunks::<6>().0.iter().map(|e| Gear { shape: u16::from_le_bytes([e[0], e[1]]) & 0x3ff, probability: e[2], quantity: e[3] }).filter(|g| g.shape > 0).collect())
        .collect())
}

/// 怪物生成時配到的東西（Exult `Monster_actor::equip`）。`stacks` 表示 shape 是數量類；
/// `roll(n)` 回傳 `0..n`。需要彈藥的武器會附 2～20 發。
pub fn monster_gear(equip: &[Vec<Gear>], index: u8, shots: &HashMap<u16, WeaponShot>, stacks: &dyn Fn(u16) -> bool, roll: &mut dyn FnMut(u32) -> u32) -> Vec<Item> {
    let mut out = Vec::new();
    let Some(record) = (index as usize).checked_sub(1).and_then(|i| equip.get(i)) else { return out };
    for g in record {
        if 1 + roll(100) > g.probability as u32 {
            continue;
        }
        let shot = shots.get(&g.shape);
        let quantity = g.quantity.max(1) as u32;
        if stacks(g.shape) {
            out.push(Item::new(g.shape, 0, (1 + roll(quantity)) as u16));
        } else if shot.is_some_and(|s| s.ammo == -2) {
            // 充能武器：一件就好，表裡的數量是充能數。
            let charges = if shot.is_some_and(|s| s.holds_charges) { g.quantity } else { 0 };
            out.push(Item { quality: charges, ..Item::new(g.shape, 0, 1) });
        } else {
            out.extend((0..quantity.min(10)).map(|_| Item::new(g.shape, 0, 1)));
        }
        if let Some(family) = shot.and_then(|s| u16::try_from(s.ammo).ok()).filter(|&f| f > 0) {
            out.push(Item::new(family, 0, (2 + roll(10) + roll(10)) as u16));
        }
    }
    out
}

/// 一次遠程攻擊用的東西。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangedAttack {
    pub weapon: u16,
    pub range: u8,
    /// 要消耗的彈藥在物品清單裡的位置。
    pub ammo: Option<usize>,
}

/// 敵人能不能遠程攻擊：先找身上有彈藥（或不需彈藥）且傷害最高的遠程或投擲武器，
/// 沒有就看 `natural`（怪物自己的 shape；一般 NPC 傳 `None`，同 Exult 只有 `Monster_actor` 有天生武器）。
/// 隊友的物品裡哪些「穿著」`(欄位, 位置)`：沒被收起來的東西裡，每個欄位取第一件符合 `READY.DAT` 的。
pub fn worn_slots(items: &[Item], ready: &HashMap<u16, u8>) -> Vec<(u8, usize)> {
    let mut used: Vec<(u8, usize)> = Vec::new();
    for (n, it) in items.iter().enumerate() {
        let sl = ready.get(&it.shape).copied().unwrap_or(slot::NONE);
        if sl != slot::NONE && !it.stowed && !used.iter().any(|&(u, _)| slot::clashes(sl, u)) {
            used.push((sl, n));
        }
    }
    used
}

/// 同一份清單，沒穿著的都標成收起來：戰鬥只看穿著的（位置不變，彈藥照樣找得到）。
pub fn readied(items: &[Item], ready: &HashMap<u16, u8>) -> Vec<Item> {
    let worn = worn_slots(items, ready);
    items.iter().enumerate().map(|(n, it)| Item { stowed: !worn.iter().any(|w| w.1 == n), ..it.clone() }).collect()
}

pub fn ranged_attack(natural: Option<u16>, items: &[Item], shots: &HashMap<u16, WeaponShot>, damage: &HashMap<u16, u8>, families: &HashMap<u16, u16>) -> Option<RangedAttack> {
    let carried = items.iter().filter(|i| !i.stowed && crate::combat::usable(shots.get(&i.shape), i.quality)).filter_map(|i| {
        // 投擲武器（長矛、飛刀）要射程夠遠才算；不消耗。
        let s = shots.get(&i.shape).filter(|s| s.uses == 3 || (s.uses == 2 && s.range > 3))?;
        let ammo = match u16::try_from(s.ammo) {
            Ok(f) if f > 0 => Some(items.iter().position(|a| a.quantity > 0 && (a.shape == f || families.get(&a.shape) == Some(&f)))?),
            _ => None,
        };
        Some(RangedAttack { weapon: i.shape, range: s.range, ammo })
    });
    carried
        .max_by_key(|a| damage.get(&a.weapon).copied().unwrap_or(0))
        .or_else(|| natural.and_then(|w| shots.get(&w).filter(|s| s.uses == 3).map(|s| RangedAttack { weapon: w, range: s.range, ammo: None })))
}

pub fn read_monsters(game: &GameDir) -> Result<HashMap<u16, MonsterInfo>> {
    let data = std::fs::read(game.file("MONSTERS.DAT")?)?;
    let mut out = HashMap::new();
    let Some(&count) = data.first() else { return Ok(out) };
    for i in 0..count as usize {
        let Some(e) = data.get(1 + i * 25..1 + (i + 1) * 25) else { break };
        if e[22] == 0xff {
            continue; // 刪除的項目
        }
        let shape = u16::from_le_bytes([e[0], e[1]]) & 0x3ff;
        let b = &e[2..];
        out.insert(
            shape,
            MonsterInfo {
                strength: (b[0] >> 2) & 63,
                dexterity: (b[1] >> 2) & 63,
                intelligence: (b[2] >> 2) & 63,
                combat: (b[3] >> 2) & 63,
                alignment: b[3] & 3,
                armor: (b[4] >> 4) & 15,
                flags: b[7],
                equip: b[12],
                sfx: effect_number(game.kind, i16::from(b[15] as i8)),
                // power_safe（第 4 byte 的 bit 2）擋睡眠、麻痺、詛咒、魅惑，不擋毒。
                immune_flags: u32::from(b[0] & 1 != 0 || b[4] & 4 != 0) << crate::combat::ASLEEP
                    | u32::from(b[1] & 2 != 0 || b[4] & 4 != 0) << crate::combat::PARALYZED
                    | u32::from(b[2] & 1 != 0) << crate::combat::POISONED
                    | u32::from(b[0] & 2 != 0 || b[4] & 4 != 0) << crate::combat::CHARMED
                    | u32::from(b[1] & 1 != 0 || b[4] & 4 != 0) << crate::combat::CURSED,
                reach: b[6] & 15,
                immune: b[9],
                vulnerable: b[8],
                cant_die: b[4] & 2 != 0,
                cant_yell: b[10] & 0x20 != 0,
                cant_bleed: b[10] & 0x40 != 0,
                splits: b[4] & 1 != 0,
                base_xp: base_xp(b),
            },
        );
    }
    Ok(out)
}

/// `b` 是 `MONSTERS.DAT` 一筆扣掉 shape 之後的內容。
fn base_xp(b: &[u8]) -> u8 {
    let bit = |byte: usize, mask: u8| u32::from(b.get(byte).is_some_and(|v| v & mask != 0));
    let get = |byte: usize| b.get(byte).copied().unwrap_or(0);
    let armor = u32::from(get(4) >> 4);
    let weapon = u32::from(get(6) >> 4);
    let reach = get(6) & 15;
    let flags = get(7);
    let resists = bit(0, 1) + bit(0, 2) + bit(1, 1) + bit(1, 2) + bit(2, 1) + bit(2, 2) + bit(4, 8) + 8 * bit(4, 4);
    let moves = u32::from(flags & 1) + u32::from(flags >> 1 & 1) + 2 * u32::from(flags >> 3 & 1) + 2 * u32::from(flags >> 5 & 1) + 8 * u32::from(flags >> 6 & 1) + 2 * u32::from(flags >> 7 & 1);
    let reaching = u32::from(reach > 3) + u32::from(reach > 5);
    (armor + weapon + resists + moves + 2 * bit(4, 1) + reaching).min(255) as u8
}

/// `WEAPONS.DAT` 與 `AMMO.DAT`：shape → 傷害種類（一般的不列）。
pub fn read_damage_types(game: &GameDir) -> Result<HashMap<u16, u8>> {
    let mut out = HashMap::new();
    for (file, size, at) in [("WEAPONS.DAT", 21, 7), ("AMMO.DAT", 13, 9)] {
        for (shape, kind) in read_table(game, file, size, at)? {
            if kind >> 4 != 0 {
                out.insert(shape, kind >> 4);
            }
        }
    }
    Ok(out)
}

/// `WEAPONS.DAT`：shape → 傷害（每筆 21 bytes：shape:u16、ammo:u16、projectile:u16、damage:u8…）。
pub fn read_weapons(game: &GameDir) -> Result<HashMap<u16, u8>> {
    read_table(game, "WEAPONS.DAT", 21, 6)
}

/// `WEAPONS.DAT`：shape → 打中目標時要跑的 usecode（沒有的不列）。
pub fn read_weapon_usecode(game: &GameDir) -> Result<HashMap<u16, u16>> {
    let data = std::fs::read(game.file("WEAPONS.DAT")?)?;
    let count = data.first().copied().unwrap_or(0) as usize;
    let rows = data.get(1..).unwrap_or_default().as_chunks::<21>().0.iter().take(count);
    // 最後一個位元組 0xff 代表刪掉這筆。
    Ok(rows.filter(|e| e[20] != 0xff).map(|e| (u16::from_le_bytes([e[0], e[1]]) & 0x3ff, u16::from_le_bytes([e[13], e[14]]))).filter(|&(_, f)| f != 0).collect())
}

/// `WEAPONS.DAT`：shape → 出手時的動作種類（低兩位是近戰、再兩位是射擊／投擲：
/// 0 伸手、1 舉起、2 快揮、3 慢揮）。
pub fn read_swing_styles(game: &GameDir) -> Result<HashMap<u16, u8>> {
    let data = std::fs::read(game.file("WEAPONS.DAT")?)?;
    let mut out = HashMap::new();
    let Some(&count) = data.first() else { return Ok(out) };
    for i in 0..count as usize {
        let Some(e) = data.get(1 + i * 21..1 + (i + 1) * 21) else { break };
        if e[20] != 0xff {
            out.insert(u16::from_le_bytes([e[0], e[1]]) & 0x3ff, e[10] & 15);
        }
    }
    Ok(out)
}

/// 出手時依序擺的動作影格（Exult `Actor::get_attack_frames`，單手）：3 備戰、4 舉、5 伸、6 揮；
/// 最後回到站姿。`style` 是 [`read_swing_styles`] 的值，`shooting` 為射擊或投擲。
pub fn swing_frames(style: u8, shooting: bool) -> &'static [u8] {
    match if shooting { style >> 2 & 3 } else { style & 3 } {
        0 => &[3, 6, 0],
        1 => &[3, 4, 6, 0],
        2 => &[3, 5, 6, 0],
        _ => &[3, 4, 5, 6, 0],
    }
}

/// `AMMO.DAT`：彈藥 shape → 追加的傷害（每筆 13 bytes，傷害和武器一樣在第 6 個）。
pub fn read_ammo_damage(game: &GameDir) -> Result<HashMap<u16, u8>> {
    read_table(game, "AMMO.DAT", 13, 6)
}

/// 資料檔裡的音效編號：黑門的要減 1；減完是負的、或是 255，表示沒有。
fn effect_number(kind: GameKind, raw: i16) -> Option<u16> {
    u16::try_from(raw - i16::from(kind == GameKind::BlackGate)).ok().filter(|&n| n != 255)
}

/// `WEAPONS.DAT`：shape → 出手的音效。
pub fn read_weapon_sfx(game: &GameDir) -> Result<HashMap<u16, u16>> {
    let data = std::fs::read(game.file("WEAPONS.DAT")?)?;
    let mut out = HashMap::new();
    let Some(&count) = data.first() else { return Ok(out) };
    for i in 0..count as usize {
        let Some(e) = data.get(1 + i * 21..1 + (i + 1) * 21) else { break };
        if e[20] == 0xff {
            continue;
        }
        if let Some(sfx) = effect_number(game.kind, i16::from_le_bytes([e[15], e[16]])) {
            out.insert(u16::from_le_bytes([e[0], e[1]]) & 0x3ff, sfx);
        }
    }
    Ok(out)
}

/// 武器與彈藥的能力位元（Exult `Weapon_data::Powers`）。
pub mod power {
    pub const SLEEP: u8 = 1;
    pub const CHARM: u8 = 2;
    pub const CURSE: u8 = 4;
    pub const POISON: u8 = 8;
    pub const PARALYZE: u8 = 16;
    pub const MAGEBANE: u8 = 32;
    pub const NO_DAMAGE: u8 = 128;
}

/// `WEAPONS.DAT` 與 `AMMO.DAT`：shape → 能力位元（沒有能力的不列）。
pub fn read_powers(game: &GameDir) -> Result<HashMap<u16, u8>> {
    let mut out = HashMap::new();
    for (file, size, at) in [("WEAPONS.DAT", 21, 11), ("AMMO.DAT", 13, 10)] {
        let data = std::fs::read(game.file(file)?)?;
        let Some((&count, rows)) = data.split_first() else { continue };
        for e in rows.chunks_exact(size).take(count as usize) {
            let (Some(&[lo, hi]), Some(&powers), Some(&last)) = (e.get(..2), e.get(at), e.last()) else { continue };
            // 武器表裡最後一個 byte 是 0xff 的列只是佔位。
            if powers != 0 && !(size == 21 && last == 0xff) {
                out.insert(u16::from_le_bytes([lo, hi]) & 0x3ff, powers);
            }
        }
    }
    Ok(out)
}

/// 命中性質的位元（[`read_hit_flags`]）。
pub mod hit {
    pub const LUCKY: u8 = 1;
    pub const SURE: u8 = 2;
    /// 擋不住的武器（只影響打倒持有者的經驗值）。
    pub const NO_BLOCKING: u8 = 4;
}

/// `WEAPONS.DAT` 與 `AMMO.DAT`：shape → 幸運（命中加成）與必中（Exult `Weapon_info`／`Ammo_info`）。
pub fn read_hit_flags(game: &GameDir) -> Result<HashMap<u16, u8>> {
    let mut out = HashMap::new();
    // （檔案、每筆長度、必中位元所在的 byte 與遮罩）；幸運都在第 8 個 byte 的最低位元。
    for (file, size, at, mask) in [("WEAPONS.DAT", 21, 8, 1), ("AMMO.DAT", 13, 7, 2)] {
        let data = std::fs::read(game.file(file)?)?;
        let Some((&count, rows)) = data.split_first() else { continue };
        for e in rows.chunks_exact(size).take(count as usize) {
            let (Some(&[lo, hi]), Some(&flags), Some(&sure), Some(&last)) = (e.get(..2), e.get(7), e.get(at), e.last()) else { continue };
            if last == 0xff {
                continue;
            }
            let bits = if flags & 1 != 0 { hit::LUCKY } else { 0 } | if sure & mask != 0 { hit::SURE } else { 0 } | if size == 21 && flags & 4 != 0 { hit::NO_BLOCKING } else { 0 };
            if bits != 0 {
                out.insert(u16::from_le_bytes([lo, hi]) & 0x3ff, bits);
            }
        }
    }
    Ok(out)
}

/// `READY.DAT` 裡標成法術的 shape（法杖之類；剋法師的武器打中會讓它們消失）。
pub fn read_spell_items(game: &GameDir) -> Result<HashSet<u16>> {
    let data = std::fs::read(game.file("READY.DAT")?)?;
    let Some((&count, rows)) = data.split_first() else { return Ok(HashSet::new()) };
    Ok(rows.as_chunks::<9>().0.iter().take(count as usize).filter(|e| e[2] & 1 != 0).map(|e| u16::from_le_bytes([e[0], e[1]]) & 0x3ff).collect())
}

/// `ARMOR.DAT`：防具 shape → 免疫的傷害種類（位元位置同 [`read_damage_types`] 的值）。
pub fn read_armor_immunity(game: &GameDir) -> Result<HashMap<u16, u8>> {
    let mut out = read_table(game, "ARMOR.DAT", 10, 4)?;
    out.retain(|_, immune| *immune != 0);
    Ok(out)
}

/// 打中會爆炸的武器或彈藥。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Explosive {
    pub points: u8,
    /// 傷害類型（Exult `Weapon_data::Damage_type`；0 一般、3 閃電、4 靈體…）。
    pub kind: u8,
}

/// `WEAPONS.DAT` 與 `AMMO.DAT` 裡有爆炸位元的 shape。
pub fn read_explosives(game: &GameDir) -> Result<HashMap<u16, Explosive>> {
    let mut out = HashMap::new();
    // （檔案、每筆長度、爆炸位元、傷害類型所在的 byte）
    for (file, size, bit, type_at) in [("WEAPONS.DAT", 21, 2, 7), ("AMMO.DAT", 13, 64, 9)] {
        let data = std::fs::read(game.file(file)?)?;
        let Some((&count, rows)) = data.split_first() else { continue };
        for e in rows.chunks_exact(size).take(count as usize) {
            let (Some(&[lo, hi]), Some(&points), Some(&flags), Some(&types), Some(&last)) = (e.get(..2), e.get(6), e.get(7), e.get(type_at), e.last()) else { continue };
            if flags & bit != 0 && !(size == 21 && last == 0xff) {
                out.insert(u16::from_le_bytes([lo, hi]) & 0x3ff, Explosive { points, kind: types >> 4 });
            }
        }
    }
    Ok(out)
}

/// 爆炸用哪張 `SPRITES.VGA` 圖與哪個音效（原版寫死，取自 Exult `shape_info.txt`）。
pub fn explosion_look(kind: GameKind, shape: u16) -> (u16, Option<u16>) {
    let (sprite, sfx) = match (kind, shape) {
        (GameKind::SerpentIsle, 32) => (4, 41),
        (_, 399) => (13, 65),
        (_, 856) => (5, 65),
        (GameKind::BlackGate, 639) => (8, 63),
        (GameKind::SerpentIsle, 639) => (8, 128),
        (GameKind::BlackGate, 554) => (19, 7),
        (GameKind::SerpentIsle, 554) => (19, 40),
        (GameKind::BlackGate, 621 | 702 | 704) => (4, 9),
        (GameKind::SerpentIsle, 621 | 704) => (4, 42),
        (GameKind::BlackGate, 78) => (4, 8),
        (GameKind::BlackGate, 565) => (18, 7),
        (GameKind::BlackGate, 287) => (23, 65),
        (GameKind::SerpentIsle, 287) => (23, 20),
        _ => return (5, None),
    };
    (sprite, Some(sfx))
}

/// `ARMOR.DAT`：shape → 防護值（每筆 10 bytes：shape:u16、prot:u8…）。
pub fn read_armor(game: &GameDir) -> Result<HashMap<u16, u8>> {
    read_table(game, "ARMOR.DAT", 10, 2)
}

/// 武器的射擊屬性（`WEAPONS.DAT`）。
#[derive(Debug, Clone, Copy, Default)]
pub struct WeaponShot {
    /// 0 近戰 1 勉強可投擲 2 適合投擲 3 遠程。
    pub uses: u8,
    /// 有效距離（格）。
    pub range: u8,
    /// 消耗的彈藥：>0 是彈藥家族（見 [`read_ammo_family`]）；負數是特殊（-1 武器本身、-2 耐久、-3 數量）。
    pub ammo: i16,
    /// 飛彈每 100ms 前進幾格（Exult `missile_speed`）。
    pub speed: u8,
    /// 丟出去會自己飛回來（魔法回力鏢之類）。
    pub returns: bool,
    /// 耗充能的武器（`ammo` −2）：充能用完就消失。
    pub deplete: bool,
    /// 這個外形的物件有 quality，充能記在那裡（[`mark_charged`]）。
    pub holds_charges: bool,
}

/// 外形類別決定物件有沒有 quality（Exult `has_quality`）。
pub fn mark_charged(shots: &mut HashMap<u16, WeaponShot>, class: &dyn Fn(u16) -> u8) {
    for (&shape, s) in shots {
        s.holds_charges = matches!(class(shape), 2 | 6 | 7 | 11 | 12 | 13);
    }
}

pub fn read_weapon_shots(game: &GameDir) -> Result<HashMap<u16, WeaponShot>> {
    let data = std::fs::read(game.file("WEAPONS.DAT")?)?;
    let mut out = HashMap::new();
    let Some(&count) = data.first() else { return Ok(out) };
    for i in 0..count as usize {
        let Some(e) = data.get(1 + i * 21..1 + (i + 1) * 21) else { break };
        if e[20] == 0xff {
            continue;
        }
        let shape = u16::from_le_bytes([e[0], e[1]]) & 0x3ff;
        let r = e[2 + 6];
        let speed = match ((e[9] >> 2) & 3, e[10] >> 5) {
            (0, 0) => 3,
            (0, 1 | 2) => 2,
            (0, _) => 1,
            _ => 4,
        };
        out.insert(shape, WeaponShot { uses: (r >> 1) & 3, range: r >> 3, ammo: i16::from_le_bytes([e[2], e[3]]), speed, returns: e[9] & 1 != 0, deplete: e[7] & 8 != 0, holds_charges: false });
    }
    Ok(out)
}

/// `AMMO.DAT`：彈藥 shape → 家族 shape（每筆 13 bytes）。
pub fn read_ammo_family(game: &GameDir) -> Result<HashMap<u16, u16>> {
    let data = std::fs::read(game.file("AMMO.DAT")?)?;
    let mut out = HashMap::new();
    let Some(&count) = data.first() else { return Ok(out) };
    for i in 0..count as usize {
        let Some(e) = data.get(1 + i * 13..1 + (i + 1) * 13) else { break };
        if e.last() == Some(&0xff) {
            continue;
        }
        out.insert(u16::from_le_bytes([e[0], e[1]]) & 0x3ff, u16::from_le_bytes([e[2], e[3]]));
    }
    Ok(out)
}

/// 裝備欄位（我們自己的編號）。
pub mod slot {
    pub const NONE: u8 = 0; // 只能放背包
    pub const HEAD: u8 = 1;
    pub const NECK: u8 = 2;
    pub const TORSO: u8 = 3;
    pub const LEGS: u8 = 4;
    pub const FEET: u8 = 5;
    pub const LHAND: u8 = 6;
    pub const RHAND: u8 = 7;
    pub const BOTH: u8 = 8;
    pub const LFINGER: u8 = 9;
    pub const RFINGER: u8 = 10;
    pub const BELT: u8 = 11;
    pub const QUIVER: u8 = 12;
    pub const CLOAK: u8 = 13;
    pub const GLOVES: u8 = 14;
    pub const EARRINGS: u8 = 15;
    /// 兩個欄位能不能同時穿（雙手的佔掉左右手）。
    pub fn clashes(a: u8, b: u8) -> bool {
        match (a, b) {
            (BOTH, x) | (x, BOTH) => matches!(x, LHAND | RHAND | BOTH),
            _ => a == b,
        }
    }
    pub const NAMES: [&str; 16] = ["背包", "頭", "頸", "身體", "腿", "腳", "左手", "右手", "雙手", "左指", "右指", "腰帶", "箭袋", "披風", "手套", "耳環"];
}

/// `READY.DAT`：shape → 可裝備的欄位（見 [`slot`]）。格式：第 1 byte 為筆數，每筆 9 bytes：
/// shape:u16、旗標:u8（高 5 位是欄位碼，黑門與蛇島的編碼不同）、其餘 6 bytes 未用。
pub fn read_ready(game: &GameDir) -> Result<HashMap<u16, u8>> {
    use crate::game::GameKind;
    use slot::*;
    let data = std::fs::read(game.file("READY.DAT")?)?;
    let mut out = HashMap::new();
    let Some(&count) = data.first() else { return Ok(out) };
    let bg = game.kind == GameKind::BlackGate;
    for i in 0..count as usize {
        let Some(e) = data.get(1 + i * 9..1 + (i + 1) * 9) else { break };
        let shape = u16::from_le_bytes([e[0], e[1]]) & 0x3ff;
        let code = e[2] >> 3;
        let s = if bg {
            match code {
                0x01 | 0x12 => LHAND,
                0x02 => RHAND,
                0x03 => BELT,
                0x04 | 0x16 => NECK,
                0x05 => TORSO,
                0x06 => LFINGER,
                0x07 => RFINGER,
                0x08 | 0x0f => QUIVER,
                0x09 => HEAD,
                0x0a => LEGS,
                0x0b => FEET,
                0x0d => CLOAK,
                0x0e | 0x15 => GLOVES,
                0x10 => EARRINGS,
                0x14 | 0x13 => BOTH,
                _ => NONE,
            }
        } else {
            match code {
                0x00 => RHAND,
                0x01 => LHAND,
                0x02 => CLOAK,
                0x03 | 0x16 => NECK,
                0x04 => HEAD,
                0x05 | 0x15 => GLOVES,
                0x07 => RFINGER,
                0x08 => LFINGER,
                0x09 => EARRINGS,
                0x0a | 0x12 => QUIVER,
                0x0b => BELT,
                0x0c => TORSO,
                0x0d => FEET,
                0x0e => LEGS,
                0x14 => BOTH,
                _ => NONE,
            }
        };
        out.insert(shape, s);
    }
    Ok(out)
}

fn read_table(game: &GameDir, file: &str, size: usize, at: usize) -> Result<HashMap<u16, u8>> {
    let data = std::fs::read(game.file(file)?)?;
    let mut out = HashMap::new();
    let Some(&count) = data.first() else { return Ok(out) };
    for i in 0..count as usize {
        let Some(e) = data.get(1 + i * size..1 + (i + 1) * size) else { break };
        out.insert(u16::from_le_bytes([e[0], e[1]]) & 0x3ff, e[at]);
    }
    Ok(out)
}

#[cfg(test)]
mod swing_tests {
    use super::swing_frames;

    #[test]
    fn swings_follow_the_weapon_style() {
        assert_eq!(swing_frames(0, false), [3, 6, 0]);
        assert_eq!(swing_frames(1, false), [3, 4, 6, 0]);
        assert_eq!(swing_frames(2, false), [3, 5, 6, 0]);
        assert_eq!(swing_frames(3, false), [3, 4, 5, 6, 0]);
        // 射擊看的是高兩位。
        assert_eq!(swing_frames(0b0100, true), [3, 4, 6, 0]);
        assert_eq!(swing_frames(0b0100, false), [3, 6, 0]);
    }
}

#[cfg(test)]
mod worn_tests {
    use super::{readied, slot, worn_slots, HashMap, Item};

    #[test]
    fn one_thing_per_slot_and_stowed_ones_are_skipped() {
        let ready = HashMap::from([(1, slot::HEAD), (2, slot::HEAD), (3, slot::BOTH), (4, slot::LHAND)]);
        let mut items = vec![Item::new(1, 0, 1), Item::new(2, 0, 1), Item::new(3, 0, 1), Item::new(4, 0, 1), Item::new(9, 0, 1)];
        assert_eq!(worn_slots(&items, &ready), [(slot::HEAD, 0), (slot::BOTH, 2)]);
        items[2].stowed = true;
        assert_eq!(worn_slots(&items, &ready), [(slot::HEAD, 0), (slot::LHAND, 3)]);
        assert_eq!(readied(&items, &ready).iter().map(|i| i.stowed).collect::<Vec<_>>(), [false, true, true, false, true]);
    }
}
