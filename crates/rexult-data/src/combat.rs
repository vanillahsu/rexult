//! 戰鬥中的 NPC 行為（照 Exult 的 `Combat_schedule`）：敵方追打聖者與友方，
//! 善良陣營的怪物（例如聖者召喚來的）和戰鬥模式中的隊友反過來打敵方。
//!
//! 生命歸零是昏迷（[`Npc::knocked_out`]），再重傷才會死（[`Npc::is_dying`]）。

use crate::monsters::{hit, power, Explosive, MonsterInfo};
use crate::monsters::{ranged_attack, readied, WeaponShot};
use crate::state::{Item, Npc};
use crate::walk::Collision;
use std::collections::{HashMap, HashSet};

const DEAD: u64 = 1 << 4;
const INVISIBLE: u64 = 1;
/// `MONSTERS.DAT` 旗標：看得見隱形的。
const SEES_INVISIBLE: u8 = 1 << 7;
const GOOD: u8 = 1;
/// 只模擬聖者附近的戰鬥。
pub(crate) const RANGE: i32 = 10;
/// 衝著聖者來的人（呼救叫來的衛兵、還手的居民）從多遠就追過來。
const CHASE: i32 = 24;

/// 戰鬥要用到的地形與武器資料。
pub struct Field<'a> {
    pub col: &'a Collision,
    pub closed: &'a HashSet<(u16, u16)>,
    pub shots: &'a HashMap<u16, WeaponShot>,
    pub weapons: &'a HashMap<u16, u8>,
    pub armor: &'a HashMap<u16, u8>,
    /// 各外形穿在哪個欄位（`READY.DAT`）。
    pub ready: &'a HashMap<u16, u8>,
    pub ammo_family: &'a HashMap<u16, u16>,
    /// 彈藥追加的傷害。
    pub ammo_damage: &'a HashMap<u16, u8>,
    /// 武器與彈藥的能力位元（[`crate::monsters::read_powers`]）。
    pub powers: &'a HashMap<u16, u8>,
    /// 打中會爆炸的武器與彈藥。
    pub explosive: &'a HashMap<u16, Explosive>,
    /// 戰鬥模式：隊友會出手。
    pub party_fights: bool,
    /// 聖者在地城裡（Exult `is_in_dungeon`）：哥布林村的規則不適用。
    pub in_dungeon: bool,
    /// 怪物資料（依外形）：免疫、弱點、攻擊距離、經驗值。
    pub monsters: &'a HashMap<u16, MonsterInfo>,
    /// 非一般的傷害種類（[`crate::monsters::read_damage_types`]）。
    pub damage_types: &'a HashMap<u16, u8>,
    /// 幸運、必中（[`crate::monsters::read_hit_flags`]）。
    pub hit_flags: &'a HashMap<u16, u8>,
    /// 防具擋掉的傷害種類（[`crate::monsters::read_armor_immunity`]）。
    pub immunity: &'a HashMap<u16, u8>,
    /// 聖者穿在身上的東西。
    pub avatar_worn: &'a [u16],
}

impl<'a> Field<'a> {
    pub fn arsenal(&self) -> Arsenal<'a> {
        Arsenal {
            monsters: self.monsters,
            weapons: self.weapons,
            armor: self.armor,
            immunity: self.immunity,
            powers: self.powers,
            hit_flags: self.hit_flags,
            explosive: self.explosive,
            shots: self.shots,
        }
    }
}

/// 算經驗值要看的資料。
#[derive(Clone, Copy)]
pub struct Arsenal<'a> {
    pub monsters: &'a HashMap<u16, MonsterInfo>,
    pub weapons: &'a HashMap<u16, u8>,
    pub armor: &'a HashMap<u16, u8>,
    pub immunity: &'a HashMap<u16, u8>,
    pub powers: &'a HashMap<u16, u8>,
    pub hit_flags: &'a HashMap<u16, u8>,
    pub explosive: &'a HashMap<u16, Explosive>,
    pub shots: &'a HashMap<u16, WeaponShot>,
}

/// 經驗等級（Exult `Actor::get_level`）。
pub fn level_of(exp: i64) -> i64 {
    1 + i64::from((exp / 50).max(1).ilog2())
}

/// 改一項屬性，照 Exult `Actor::set_property` 的上下限；經驗值升級時給訓練點。
pub fn set_prop(props: &mut [i64; 10], prop: usize, value: i64) {
    let value = match prop {
        4 | 6 => value.min(30),
        8 => value.min(999_999),
        9 => value.clamp(0, 31),
        _ => value,
    };
    let before = level_of(props[8]);
    let Some(slot) = props.get_mut(prop) else { return };
    *slot = value;
    let levels = level_of(props[8]) - before;
    if prop == 8 && levels > 0 {
        props[7] = (props[7] + 3 * levels).min(255);
    }
}

pub fn gain_exp(n: &mut Npc, amount: i64) {
    if amount > 0 {
        let total = n.props[8] + amount;
        set_prop(&mut n.props, 8, total);
    }
}

/// 打倒 `victim` 得到的經驗值（Exult `Actor::reduce_health`）。打死睡著的沒有。
pub fn kill_exp(victim: &Npc, arms: &Arsenal) -> i64 {
    if victim.flags >> ASLEEP & 1 != 0 {
        return 0;
    }
    let p = &victim.props;
    let mut exp = p[0] + p[4] + (p[1] + 1) / 3 + p[2] / 5;
    let info = arms.monsters.get(&victim.shape);
    let (mut immune, vulnerable) = info.map_or((0, 0), |m| (m.immune, m.vulnerable));
    exp += info.map_or(0, |m| i64::from(m.base_xp));
    for item in &victim.items {
        let s = item.shape;
        exp += arms.armor.get(&s).map_or(0, |&a| i64::from(a));
        immune |= arms.immunity.get(&s).copied().unwrap_or(0);
        let Some(&damage) = arms.weapons.get(&s) else { continue };
        exp += i64::from(damage) + 2 * i64::from(arms.powers.get(&s).map_or(0, |p| p.count_ones()));
        exp += i64::from(arms.explosive.contains_key(&s));
        let traits = arms.hit_flags.get(&s).copied().unwrap_or(0);
        exp += if traits & hit::SURE != 0 { 10 } else { 0 } + i64::from(traits & hit::NO_BLOCKING != 0);
        exp += arms.shots.get(&s).map_or(0, |w| match w.uses {
            0 => i64::from(w.range > 3) + i64::from(w.range > 5),
            1 => p[4] / 5,
            2 => p[4] / 3,
            3 => i64::from(w.range) / 2,
            _ => 0,
        });
    }
    exp += i64::from(immune.count_ones()) - i64::from((vulnerable & !immune).count_ones());
    (exp / 2).max(0)
}

/// 怪物的免疫和弱點：回傳實際扣的生命。
pub fn resisted(info: Option<&MonsterInfo>, damage: i64, kind: u8) -> i64 {
    let Some(m) = info else { return damage };
    let bit = 1u8.checked_shl(u32::from(kind)).unwrap_or(0);
    if m.cant_die || m.immune & bit != 0 {
        0
    } else if m.vulnerable & bit != 0 {
        damage * 2
    } else {
        damage
    }
}

/// 遠程攻擊射出去的一發（畫面用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bolt {
    /// 出手的 NPC 索引。
    pub shooter: usize,
    pub to: (u16, u16),
    pub weapon: u16,
    pub ammo: Option<u16>,
}

/// 一次出手（沒中也算）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swing {
    pub npc: usize,
    /// 用的武器 shape。
    pub weapon: Option<u16>,
    /// 對準的位置。
    pub to: (u16, u16),
    /// 是射擊或投擲。
    pub shooting: bool,
    /// 決鬥的切磋（不傷人，也不算開戰）。
    pub duel: bool,
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// 附近有敵人（播戰鬥音樂）。
    pub engaged: bool,
    /// 聖者這一輪受到的傷害（由呼叫端扣）。
    pub hurt: i64,
    /// 這一輪打中的：（目標, 出手的 NPC, 武器 shape, 是否遠射）；武器的 usecode 與打中聲由呼叫端處理。
    pub struck: Vec<(usize, usize, u16, bool)>,
    /// 實際扣到血的：（目標, 傷害, 傷害種類）。
    pub wounds: Vec<(usize, i64, u8)>,
    /// 打中卻沒受傷的：（目標, 出手的 NPC, 是不是護甲吃掉的）；否則是防具免疫。
    pub blocked: Vec<(usize, usize, bool)>,
    /// 這一輪在逃命的。
    pub fled: Vec<usize>,
    /// 這一輪被打中弱點的怪物。
    pub seared: Vec<usize>,
    /// 射出的彈道。
    pub bolts: Vec<Bolt>,
    /// 這一輪可以使用特殊能力的敵方。
    pub casters: Vec<usize>,
    /// 倒下的 NPC（聖者除外）；已標成死亡，掉落物由呼叫端處理。
    pub fallen: Vec<usize>,
    /// 這一輪忙著打鬥的隊友（不要拉回聖者身邊）。
    pub busy: Vec<usize>,
    /// 這一輪被打昏的隊友。
    pub downed: Vec<usize>,
    /// 這一輪出手的：（NPC, 用的武器 shape）；沒中也算。
    pub swings: Vec<Swing>,
    /// 這一輪被打到中毒、睡著或麻痺的 NPC：（NPC, 物件旗標）。
    pub afflictions: Vec<(usize, u32)>,
    /// 爆炸性的攻擊：傷害由爆炸處理。
    pub blasts: Vec<Detonation>,
    /// 被剋法師的武器打中、法力歸零的人（Exult `magebane`）。
    pub drained: Vec<usize>,
}

/// 一次爆炸性的攻擊。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detonation {
    pub at: (u16, u16, u8),
    pub weapon: u16,
    pub ammo: Option<u16>,
    pub strength: i64,
}

/// 物件旗標：睡著、麻痺、中毒。
pub const ASLEEP: u32 = 1;
pub const PARALYZED: u32 = 7;
pub const POISONED: u32 = 8;

/// Exult `Actor::roll_to_win`：30 面骰，1 必輸、30 必贏。
pub fn roll_to_win(attacker: i64, defender: i64, roll: &mut dyn FnMut(u32) -> u32) -> bool {
    let r = i64::from(roll(30));
    r != 0 && (r == 29 || r + attacker - defender >= 14)
}

/// Exult `Obj_flags::protection`：防禦值加 3。
const PROTECTION: u32 = 9;

/// 兩次出手間隔幾個 250ms 的 tick。Exult `Combat_schedule`：每 200ms 累積一次敏捷到 30 才能出手，
/// 加上揮擊與收手的 4 格動畫。
pub fn swing_ticks(dexterity: i64) -> u8 {
    let dex = dexterity.clamp(1, 1000);
    // ceil((30 / dex + 4) * 200 / 250)
    ((4 * (30 + 4 * dex) + 5 * dex - 1) / (5 * dex)).clamp(1, 255) as u8
}

/// 遠程的命中加成（Exult `attack_target`）：加 6；丟出去的武器（`uses` 1 差、2 好）越遠越難中。
pub fn ranged_bonus(uses: u8, distance: i32) -> i64 {
    6 - i64::from(match uses {
        1 => distance,
        2 => distance / 2,
        _ => 0,
    })
}

/// 物件旗標：被魅惑、被詛咒、神力。
pub const CHARMED: u32 = 2;
pub const CURSED: u32 = 3;
pub const MIGHT: u32 = 12;

fn has(n: &Npc, flag: u32) -> bool {
    n.flags >> flag & 1 != 0
}

/// 狀態影響下的屬性（Exult `Actor::get_effective_prop`）：`prop` 0 力量、1 敏捷、2 智力、4 戰鬥。
pub fn effective(n: &Npc, prop: usize) -> i64 {
    let mut v = n.props.get(prop).copied().unwrap_or(0);
    if matches!(prop, 1 | 4) && (has(n, ASLEEP) || has(n, PARALYZED) || n.knocked_out()) {
        return i64::from(prop == 4);
    }
    if matches!(prop, 1 | 2 | 4) && (has(n, CHARMED) || has(n, ASLEEP)) {
        v -= 1;
    }
    if matches!(prop, 0 | 1 | 2 | 4) {
        if has(n, MIGHT) {
            v += v.min(15);
        }
        if has(n, CURSED) {
            v -= 3;
        }
    }
    v
}

/// 守方的防禦值：戰鬥值，有保護狀態的加 3。
pub fn defence_of(n: &Npc) -> i64 {
    effective(n, 4) + if has(n, PROTECTION) { 3 } else { 0 }
}

/// 睡著或麻痺的人，護甲擋掉了也還是會受傷（Exult `Actor::apply_damage`）。
pub fn through_guard(dealt: i64, victim: &Npc, strength: i64, roll: &mut dyn FnMut(u32) -> u32) -> i64 {
    let helpless = victim.flags & (1 << ASLEEP | 1 << PARALYZED) != 0 || victim.knocked_out();
    if dealt > 0 || !helpless || strength / 3 < 1 {
        return dealt;
    }
    1 + i64::from(roll((strength / 3).min(1000) as u32))
}

/// 這次出手的武器與彈藥帶來的命中修正（Exult `Actor::attack_target`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HitBonus {
    /// 幸運武器、幸運彈藥各加 3。
    pub add: i64,
    /// 必中，不擲命中。
    pub sure: bool,
}

pub fn hit_bonus(flags: &HashMap<u16, u8>, used: impl IntoIterator<Item = Option<u16>>) -> HitBonus {
    used.into_iter().flatten().filter_map(|s| flags.get(&s)).fold(HitBonus::default(), |b, &f| HitBonus { add: b.add + if f & hit::LUCKY != 0 { 3 } else { 0 }, sure: b.sure || f & hit::SURE != 0 })
}

/// 身上算數的東西：只有穿著的（Exult 只看各欄位上的）。
pub fn gear_shapes(n: &Npc, ready: &HashMap<u16, u8>) -> Vec<u16> {
    readied(&n.items, ready).iter().filter(|i| !i.stowed).map(|i| i.shape).collect()
}

/// 護甲值（Exult `Actor::apply_damage`）：這個外形在 `MONSTERS.DAT` 的護甲（不分是不是怪物）加上穿著的防具。
pub fn armor_points(monsters: &HashMap<u16, MonsterInfo>, armor: &HashMap<u16, u8>, shape: u16, gear: &[u16]) -> i64 {
    monsters.get(&shape).map_or(0, |m| i64::from(m.armor)) + armor_of(armor, gear.iter().copied())
}

/// 這種傷害是不是打中弱點（史萊姆打中弱點不分裂）。
pub fn weak_to(info: Option<&MonsterInfo>, kind: u8) -> bool {
    1u8.checked_shl(u32::from(kind)).is_some_and(|bit| info.is_some_and(|m| m.vulnerable & bit != 0))
}

/// 穿著的防具裡有沒有擋掉這種傷害的（Exult `Actor::apply_damage`：整下無效，附帶能力也不生效）。
pub fn warded(immunity: &HashMap<u16, u8>, mut worn: impl Iterator<Item = u16>, kind: u8) -> bool {
    let bit = 1u8.checked_shl(u32::from(kind)).unwrap_or(0);
    worn.any(|s| immunity.get(&s).is_some_and(|&i| i & bit != 0))
}

/// 出一次手：先擲命中（`try_to_hit`），中了再算傷害（`apply_damage`，可能被護甲全擋掉）。
/// 沒中回 `None`。
pub fn strike(bonus: HitBonus, attack: i64, defence: i64, strength: i64, weapon: i64, armor: i64, roll: &mut dyn FnMut(u32) -> u32) -> Option<i64> {
    (bonus.sure || roll_to_win(attack + bonus.add, defence, roll)).then(|| usecode_damage(strength, weapon, 0, armor, roll))
}

pub fn armor_of(table: &HashMap<u16, u8>, shapes: impl Iterator<Item = u16>) -> i64 {
    shapes.filter_map(|s| table.get(&s)).map(|&a| a as i64).sum()
}

fn distance(a: (u16, u16), b: (u16, u16)) -> i32 {
    crate::map::dist(a, b)
}

fn alive(n: &Npc) -> bool {
    !n.unused && n.shape != 0 && n.flags & DEAD == 0 && !n.scripted
}

/// 帶能力的一擊打在 `victim` 身上：回傳擲贏而生效的物件旗標。`attacker_int` 只有不傷人的武器才看。
pub fn on_hit(powers: u8, attacker_int: i64, victim: &Npc, roll: &mut dyn FnMut(u32) -> u32) -> Vec<u32> {
    // 一般武器的攻方智力固定算 16。
    let attack = if powers & power::NO_DAMAGE != 0 { attacker_int } else { 16 };
    let (body, mind) = (effective(victim, 0), effective(victim, 2));
    [(power::POISON, POISONED, body), (power::CURSE, CURSED, mind), (power::CHARM, CHARMED, mind), (power::SLEEP, ASLEEP, mind), (power::PARALYZE, PARALYZED, body)]
        .into_iter()
        .filter(|&(bit, _, defence)| powers & bit != 0 && roll_to_win(attack, defence, roll))
        .map(|(_, flag, _)| flag)
        .collect()
}

/// 攻擊方式（Exult `Actor::Attack_mode`，順序也是按鈕影格）。
pub mod mode {
    pub const NEAREST: u8 = 0;
    pub const WEAKEST: u8 = 1;
    pub const STRONGEST: u8 = 2;
    pub const BERSERK: u8 = 3;
    pub const DEFEND: u8 = 5;
    pub const FLEE: u8 = 7;
    pub const RANDOM: u8 = 8;
    /// 只有聖者能選：不自己找對手。
    pub const MANUAL: u8 = 9;
}

/// 依 `me` 的攻擊方式從 `foes`（距離, 編號）裡挑一個。保護與側擊需要的資訊這裡沒有，照最近的挑。
fn choose(npcs: &[Npc], me: &Npc, foes: &[(i32, usize)], roll: &mut dyn FnMut(u32) -> u32) -> Option<usize> {
    let nearest = || foes.iter().min().map(|f| f.1);
    let strength = |j: usize| npcs.get(j).map_or(0, |n| n.props[0]);
    let weakest = || foes.iter().min_by_key(|&&(d, j)| (strength(j), d)).map(|f| f.1);
    // 亂挑的挑定了就打到底。
    let kept = me.picked.filter(|p| foes.iter().any(|f| f.1 == *p));
    let any = |roll: &mut dyn FnMut(u32) -> u32| kept.or_else(|| foes.get(roll(foes.len().max(1) as u32) as usize).map(|f| f.1));
    match me.attack_mode {
        mode::WEAKEST => weakest(),
        mode::STRONGEST => foes.iter().min_by_key(|&&(d, j)| (-strength(j), d)).map(|f| f.1),
        // 生命過半打最近的，否則挑軟的。
        mode::DEFEND if me.props[3] * 2 < me.props[0] => weakest(),
        mode::RANDOM => any(roll),
        mode::BERSERK => {
            if kept.is_some() || roll(2) == 0 {
                any(roll)
            } else {
                nearest()
            }
        }
        _ => nearest(),
    }
}

/// 蛇島哥布林（Exult `shape_info.txt` 的 goblin 欄）。
pub const GOBLINS: [u16; 5] = [354, 478, 691, 725, 744];

/// 哥布林村的範圍（Exult `in_goblin_village`：x 576–831、y 1200–1535）。
pub fn in_goblin_village(pos: (u16, u16)) -> bool {
    (576..832).contains(&pos.0) && (1200..1536).contains(&pos.1)
}

/// Exult `get_effective_alignment`：哥布林在自己的村子裡一律當邪惡（隊友與地城裡不算）。睡著或等著的不會出手。
pub fn effective_alignment(n: &Npc, in_dungeon: bool) -> u8 {
    if !n.follow && !in_dungeon && GOBLINS.contains(&n.shape) && in_goblin_village(n.cur) && !matches!(n.action, Some(14 | 15)) {
        2
    } else {
        n.alignment
    }
}

/// 敵方：邪惡或混亂陣營，或劇情叫它來打聖者的路人。被魅惑的倒戈：敵人幫我方、隊友打自己人。
fn hostile(n: &Npc, in_dungeon: bool) -> bool {
    let evil = effective_alignment(n, in_dungeon) >= 2 || n.opponent == Some(0);
    alive(n) && if n.follow { has(n, CHARMED) } else { evil && !has(n, CHARMED) }
}

/// 敵方會打的對象：善良陣營的怪物與沒昏倒的隊友。其他善良 NPC（居民）不算。
fn friendly(n: &Npc, in_dungeon: bool) -> bool {
    let charmed = has(n, CHARMED);
    alive(n) && if n.follow { !n.knocked_out() && !charmed } else { n.monster && if charmed { effective_alignment(n, in_dungeon) >= 2 } else { n.alignment == GOOD } }
}

/// 戰鬥模式下聖者要打誰：原本指定的對象還在就繼續（可以是任何人），
/// 否則照他的攻擊方式挑附近看得見的敵人；手動和逃跑不自己找。
/// 光環找圍攻者的範圍（Exult：四個 chunk）。
const PROTECT_REACH: i32 = 64;

pub fn avatar_target(npcs: &[Npc], current: Option<usize>, in_dungeon: bool, roll: &mut dyn FnMut(u32) -> u32) -> Option<usize> {
    let a = npcs.first()?;
    let near = |n: &Npc| distance(n.cur, a.cur) <= RANGE && (n.tz as i32 - a.tz as i32).abs() <= 3;
    let chosen = current.filter(|&i| i != 0 && npcs.get(i).is_some_and(|n| alive(n) && !n.knocked_out() && !n.follow && n.flags & INVISIBLE == 0 && near(n)));
    chosen.or_else(|| {
        if matches!(a.attack_mode, mode::MANUAL | mode::FLEE) {
            return None;
        }
        let foes: Vec<(i32, usize)> =
            npcs.iter().enumerate().skip(1).filter(|(_, n)| hostile(n, in_dungeon) && !n.knocked_out() && n.flags & INVISIBLE == 0 && near(n)).map(|(i, n)| (distance(n.cur, a.cur), i)).collect();
        choose(npcs, a, &foes, roll)
    })
}

/// usecode 的 `apply_damage` 傷害（Exult `Actor::apply_damage`）。`kind` 3 以上（閃電、毒、靈體、音波）無視護甲。
pub fn usecode_damage(strength: i64, weapon: i64, kind: i64, armor: i64, roll: &mut dyn FnMut(u32) -> u32) -> i64 {
    if weapon >= 127 {
        return 127;
    }
    let mut up_to = |n: i64| if n > 0 { 1 + roll(n.min(1000) as u32) as i64 } else { 0 };
    let mut damage = up_to(weapon);
    if kind != 3 {
        damage += up_to(strength / 3);
    }
    if !(3..=5).contains(&kind) {
        damage -= up_to(armor);
    }
    damage.max(0)
}

fn info_reach(field: &Field, n: &Npc, weapon: Option<u16>) -> i32 {
    let unarmed = n.monster && weapon.is_none();
    unarmed.then(|| field.monsters.get(&n.shape)).flatten().map_or(1, |m| i32::from(m.reach).max(1))
}

/// 耗充能的武器還有沒有充能可用；其他武器一律可用。
pub fn usable(shot: Option<&WeaponShot>, quality: u8) -> bool {
    shot.is_none_or(|s| s.ammo != -2 || !s.holds_charges || quality > 0)
}

/// 出手一次扣掉充能（Exult `Combat_schedule::attack_target`）；回傳這一件是不是該消失了。
pub fn spend_charge(shot: Option<&WeaponShot>, item: &mut Item) -> bool {
    let Some(s) = shot.filter(|s| s.ammo == -2) else { return false };
    if s.holds_charges {
        item.quality = item.quality.saturating_sub(1);
    }
    s.deplete && (!s.holds_charges || item.quality == 0)
}

/// 要另外裝彈藥的遠程武器（弓、弩、火槍）。
pub fn needs_ammo(shots: &HashMap<u16, WeaponShot>, weapon: u16) -> bool {
    shots.get(&weapon).is_some_and(|s| s.uses == 3 && s.ammo > 0)
}

/// 身上有沒有這把武器吃的彈藥。
fn has_ammo(items: &[Item], weapon: u16, shots: &HashMap<u16, WeaponShot>, families: &HashMap<u16, u16>) -> bool {
    let Some(family) = shots.get(&weapon).and_then(|s| u16::try_from(s.ammo).ok()) else { return false };
    items.iter().any(|a| a.quantity > 0 && (a.shape == family || families.get(&a.shape) == Some(&family)))
}

/// `n` 身上正在用的那把 `weapon` 是第幾件（天生的爪牙沒有）。
fn gear_index(n: &Npc, field: &Field, weapon: u16) -> Option<usize> {
    let gear = if n.follow { std::borrow::Cow::Owned(readied(&n.items, field.ready)) } else { std::borrow::Cow::Borrowed(n.items.as_slice()) };
    gear.iter().position(|it| it.shape == weapon && !it.stowed && usable(field.shots.get(&weapon), it.quality))
}

/// 每 250ms 一輪。`npcs[0]` 是聖者；`avatar_armor` 是聖者穿戴的防禦值；`roll(n)` 回傳 `0..n`。
pub fn tick(npcs: &mut [Npc], field: &Field, avatar_armor: i64, roll: &mut dyn FnMut(u32) -> u32) -> Outcome {
    let mut out = Outcome::default();
    let Some(a) = npcs.first() else { return out };
    let (apos, az) = (a.cur, a.tz);
    for i in 1..npcs.len() {
        let Some(n) = npcs.get(i) else { continue };
        let foe = hostile(n, field.in_dungeon);
        // 劇情指定的對手：不論陣營都打它，直到它倒下。
        let forced = n.opponent.filter(|&t| t != i && alive(n) && npcs.get(t).is_some_and(|v| alive(v) && !v.knocked_out()));
        if n.immobile() {
            continue;
        }
        if forced.is_none() && !foe && (!friendly(n, field.in_dungeon) || (n.follow && !field.party_fights)) {
            continue;
        }
        let (pos, z) = (n.cur, n.tz);
        let d_avatar = distance(pos, apos);
        let range = if n.opponent == Some(0) { CHASE } else { RANGE };
        if d_avatar > range || (z as i32 - az as i32).abs() > 3 {
            continue;
        }
        // 隱形的對象看不見，除非怪物天生看得到。
        let sees = field.monsters.get(&n.shape).is_some_and(|m| m.flags & SEES_INVISIBLE != 0);
        let visible = |t: &Npc| sees || t.flags & INVISIBLE == 0;
        // 挑對手：敵方打最近的聖者或友方生物；友方生物打看得見的敵方，隊友照各自的攻擊方式挑。
        let mut foes: Vec<(i32, usize)> = npcs
            .iter()
            .enumerate()
            .skip(1)
            .filter(|&(j, t)| {
                j != i && (t.tz as i32 - z as i32).abs() <= 3 && visible(t) && if foe { friendly(t, field.in_dungeon) } else { hostile(t, field.in_dungeon) && distance(t.cur, apos) <= RANGE }
            })
            .map(|(j, t)| (distance(pos, t.cur), j))
            .collect();
        // 有醒著的就不打昏倒的（Exult `find_opponents`）。
        let awake = |f: &(i32, usize)| npcs.get(f.1).is_some_and(|t| !t.knocked_out());
        if foes.iter().any(awake) {
            foes.retain(awake);
        }
        // 盯上的打到底（Exult 的 target）：還活著、醒著、在附近就不換。
        let kept = npcs.get(i).and_then(|me| me.picked).and_then(|p| foes.iter().find(|f| f.1 == p && f.0 <= RANGE && npcs.get(p).is_some_and(|t| !t.knocked_out())).copied());
        // 光環（Exult `find_protected_attacker`）：隊友先打 64 格內圍攻被保護者的最近的敵人。
        let guard = npcs
            .get(i)
            .filter(|me| me.follow)
            .and_then(|_| npcs.iter().position(|p| p.protected && !p.unused && (p.follow || p.num == 0)))
            .and_then(|p| foes.iter().filter(|f| f.1 != p && f.0 < PROTECT_REACH && npcs.get(f.1).is_some_and(|t| t.picked == Some(p))).min().copied());
        let nearest = guard.or(kept).or_else(|| match npcs.get(i).filter(|n| n.follow) {
            Some(me) => choose(npcs, me, &foes, roll).and_then(|c| foes.iter().find(|f| f.1 == c).copied()),
            None => foes.iter().min().copied(),
        });
        let avatar_seen = npcs.first().is_some_and(visible);
        let avatar_up = avatar_seen && npcs.first().is_some_and(|a| !a.knocked_out());
        let on_avatar = npcs.get(i).is_some_and(|me| me.picked == Some(0));
        let target = match nearest {
            _ if forced.is_some() => forced,
            _ if foe && avatar_up && on_avatar && d_avatar <= RANGE => Some(0),
            Some((d, j)) if !foe || kept.is_some() || d < d_avatar || !avatar_up => Some(j),
            _ if foe && avatar_up => Some(0),
            // 沒有醒著的對手了，才打昏倒的（Exult 同樣如此），重傷到一定程度就會死。
            _ if foe && avatar_seen => Some(
                npcs.iter()
                    .enumerate()
                    .skip(1)
                    .filter(|&(j, t)| j != i && alive(t) && t.knocked_out() && (t.tz as i32 - z as i32).abs() <= 3)
                    .map(|(j, t)| (distance(pos, t.cur), j))
                    .min()
                    .filter(|&(d, _)| d < d_avatar)
                    .map_or(0, |(_, j)| j),
            ),
            _ => None,
        };
        // 決鬥（Exult `Duel_schedule`）：兩個都在決鬥日程、互相指定對方，只是切磋，不傷人。
        let dueling = npcs.get(i).is_some_and(|m| m.action == Some(27)) && target.is_some() && target == forced && target.and_then(|t| npcs.get(t)).is_some_and(|v| v.action == Some(27));
        let Some(n) = npcs.get_mut(i) else { continue };
        let Some(t) = target else {
            // 附近沒有敵人：召喚物原地待著，隊友照常跟隨。
            if !n.follow {
                n.path.clear();
                n.path_goal = None;
            }
            continue;
        };
        if !dueling {
            n.action = None;
        }
        n.picked = Some(t);
        // 重傷的逃跑（Exult `approach_foe`）：選了逃跑、或只剩不到 3 點（死戰與打不死的除外）。
        let cant_die = field.monsters.get(&n.shape).is_some_and(|m| m.cant_die);
        let flees = !cant_die && (n.attack_mode == mode::FLEE || n.attack_mode != mode::BERSERK && n.props[3] < 3);
        if flees && n.follow {
            out.busy.push(i);
        }
        if flees {
            out.fled.push(i);
            // 躲開正在對付的人。
            let threat = npcs.get(t).map_or(apos, |v| v.cur);
            let Some(n) = npcs.get_mut(i) else { continue };
            let gap = distance(pos, threat);
            let mut best: Option<(i32, (u16, u16))> = None;
            for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                let (x, y) = (pos.0 as i32 + dx, pos.1 as i32 + dy);
                if field.col.lift_at(x, y, z as i32, 3).is_none() {
                    continue;
                }
                let to = (crate::map::wrap(x), crate::map::wrap(y));
                let away = distance(to, threat);
                if away > gap && best.is_none_or(|b| away > b.0) {
                    best = Some((away, to));
                }
            }
            n.path.clear();
            n.path_goal = None;
            if let Some((_, to)) = best {
                n.path = vec![to];
            }
            continue;
        }
        out.engaged |= foe || forced.is_some() && !dueling;
        if foe {
            out.casters.push(i);
        } else if n.follow {
            out.busy.push(i);
        }
        let Some(victim) = npcs.get(t) else { continue };
        let (tpos, tz) = (victim.cur, victim.tz);
        let prot = match t {
            0 => avatar_armor,
            _ => armor_points(field.monsters, field.armor, victim.shape, &gear_shapes(victim, field.ready)),
        };
        let defence = defence_of(victim);
        let d = distance(pos, tpos);
        let Some(n) = npcs.get_mut(i) else { continue };
        let strength = effective(n, 0);
        let (skill, dexterity) = (effective(n, 4), effective(n, 1));
        n.swing = n.swing.saturating_sub(1);
        // 身上傷害最高的武器；沒有就看這個外形本身是不是武器（怪物的爪牙）。
        // 隊友只用穿著的武器；其他人身上的都能用。
        let gear = if n.follow { std::borrow::Cow::Owned(readied(&n.items, field.ready)) } else { std::borrow::Cow::Borrowed(n.items.as_slice()) };
        // 沒有彈藥的弓弩跳過，換下一把（Exult `Swap_weapons`）；都沒有就空手。
        let loaded = |w: u16| !needs_ammo(field.shots, w) || has_ammo(&gear, w, field.shots, field.ammo_family);
        let weapon_shape = gear
            .iter()
            .filter(|it| !it.stowed && loaded(it.shape) && usable(field.shots.get(&it.shape), it.quality))
            .filter_map(|it| field.weapons.get(&it.shape).map(|&w| (w, it.shape)))
            .max()
            .map(|w| w.1)
            .or_else(|| field.weapons.contains_key(&n.shape).then_some(n.shape));
        // 弓弩貼身也照射不誤（Exult `not_in_melee_range`）。天生的遠程攻擊不吃彈藥。
        let bow = weapon_shape.is_some_and(|w| needs_ammo(field.shots, w) && has_ammo(&gear, w, field.shots, field.ammo_family));
        // 射得到（射程內、中間沒有牆）就站定了射。
        let shot = (d > 1 || bow).then(|| ranged_attack(n.monster.then_some(n.shape), &gear, field.shots, field.weapons, field.ammo_family)).flatten().filter(|s| {
            !dueling
                && d <= (s.range as i32).min(RANGE)
                && field.col.clear_line((pos.0 as i32, pos.1 as i32), (tpos.0 as i32, tpos.1 as i32), z as i32, &|x, y| field.closed.contains(&(x as u16, y as u16)))
        });
        let mut damage = 0;
        // 打中時附帶的能力。
        let mut hit: Option<u8> = None;
        // 這次用的武器與彈藥。
        let mut used: (Option<u16>, Option<u16>) = (None, None);
        let power_of = |s: Option<u16>| s.and_then(|s| field.powers.get(&s)).copied().unwrap_or(0);
        // 沒有武器的至少算 1 點（Exult）。
        let points = |s: Option<u16>| s.and_then(|s| field.weapons.get(&s)).map_or(1, |&w| i64::from(w));
        // 徒手的怪物有的手很長。
        let reach = info_reach(field, n, weapon_shape);
        if d <= reach && (tz as i32 - z as i32).abs() <= 3 && !(bow && shot.is_some()) {
            n.path.clear();
            n.path_goal = None;
            if n.swing == 0 {
                n.swing = swing_ticks(dexterity);
                out.swings.push(Swing { npc: i, weapon: weapon_shape, to: tpos, shooting: false, duel: dueling });
                if !dueling {
                    used = (weapon_shape, None);
                }
                if let Some(dealt) = strike(hit_bonus(field.hit_flags, [weapon_shape]), skill, defence, strength, points(weapon_shape), prot, roll).filter(|_| !dueling) {
                    damage = dealt;
                    hit = Some(power_of(weapon_shape));
                }
            }
        } else if let Some(shot) = shot {
            n.path.clear();
            n.path_goal = None;
            if n.swing == 0 {
                n.swing = swing_ticks(dexterity);
                let uses = field.shots.get(&shot.weapon).map_or(0, |w| w.uses);
                let ammo = shot.ammo.and_then(|k| n.items.get(k)).map(|it| it.shape);
                let extra = ammo.and_then(|s| field.ammo_damage.get(&s)).map_or(0, |&w| i64::from(w));
                let dealt = strike(hit_bonus(field.hit_flags, [Some(shot.weapon), ammo]), skill + ranged_bonus(uses, d), defence, strength, points(Some(shot.weapon)) + extra, prot, roll);
                damage = dealt.unwrap_or(0);
                out.swings.push(Swing { npc: i, weapon: Some(shot.weapon), to: tpos, shooting: true, duel: dueling });
                out.bolts.push(Bolt { shooter: i, to: tpos, weapon: shot.weapon, ammo });
                hit = dealt.map(|_| power_of(Some(shot.weapon)) | power_of(ammo));
                used = (Some(shot.weapon), ammo);
                if let Some(item) = shot.ammo.and_then(|k| n.items.get_mut(k).map(|it| (k, it))) {
                    let (k, it) = item;
                    if it.quantity > 1 {
                        it.quantity -= 1;
                    } else {
                        n.items.remove(k);
                    }
                }
            }
        } else if n.path.is_empty() || n.path_goal.is_none_or(|g| distance(g, tpos) > 1) {
            if let Some(mut p) = field.col.find_path_to(pos, tpos, z as i32, tz as i32, 5_000) {
                p.reverse();
                if !p.is_empty() {
                    p.remove(0);
                }
                n.path_goal = p.first().copied();
                n.path = p;
            }
        }
        let (weapon, ammo) = used;
        // 出手了（不論中不中）就扣充能；用完的拿掉，下一輪自然改用別的。
        if let Some(w) = weapon {
            let at = gear_index(n, field, w);
            if let Some(k) = at {
                if n.items.get_mut(k).is_some_and(|it| spend_charge(field.shots.get(&w), it)) {
                    n.items.remove(k);
                }
            }
        }
        if let Some(weapon) = weapon.filter(|&w| !dueling && field.explosive.contains_key(&w) || ammo.is_some_and(|a| field.explosive.contains_key(&a))) {
            out.blasts.push(Detonation { at: (tpos.0, tpos.1, tz), weapon, ammo, strength });
            continue;
        }
        let Some(powers) = hit else { continue };
        // 護甲擋掉傷害也算打中（Exult `figure_hit_points`）。
        let ranged = out.swings.last().is_some_and(|s| s.npc == i && s.shooting);
        out.struck.extend(weapon.map(|w| (t, i, w, ranged)));
        let kind = [ammo, weapon].into_iter().flatten().find_map(|s| field.damage_types.get(&s)).copied().unwrap_or(0);
        if npcs.get(t).is_some_and(|v| match t {
            0 => warded(field.immunity, field.avatar_worn.iter().copied(), kind),
            _ => warded(field.immunity, gear_shapes(v, field.ready).into_iter(), kind),
        }) {
            // 不傷人的武器根本不走傷害判定（Exult），也就沒有格擋聲。
            if powers & power::NO_DAMAGE == 0 {
                out.blocked.push((t, i, false));
            }
            continue;
        }
        if let Some(v) = npcs.get(t) {
            damage = through_guard(damage, v, strength, roll);
        }
        if powers & power::NO_DAMAGE != 0 {
            damage = 0;
        } else if damage == 0 {
            // 護甲全擋掉了：武器的附帶能力也不生效。
            out.blocked.push((t, i, true));
            continue;
        }
        if let Some(v) = npcs.get(t) {
            let intelligence = npcs.get(i).map_or(16, |a| effective(a, 2));
            out.afflictions.extend(on_hit(powers, intelligence, v, roll).into_iter().map(|flag| (t, flag)));
        }
        if damage == 0 {
            continue;
        }
        if powers & power::MAGEBANE != 0 {
            out.drained.push(t);
        }
        if t == 0 {
            out.hurt += damage;
            out.wounds.push((t, damage, kind));
        } else if let Some(v) = npcs.get_mut(t) {
            let info = field.monsters.get(&v.shape);
            if weak_to(info, kind) {
                out.seared.push(t);
            }
            let damage = resisted(info, damage, kind);
            out.wounds.push((t, damage, kind));
            let before = v.props[3];
            if v.lose_health(damage) {
                // 打敗了就收手。
                if let Some(a) = npcs.get_mut(i) {
                    a.opponent = None;
                }
                continue;
            }
            // 打倒（不管當場死了沒）的那一下給經驗值，之後再補刀沒有（Exult `reduce_health`）。
            let floored = before > 0 && v.props[3] <= 0;
            let earned = if floored { kill_exp(v, &field.arsenal()) } else { 0 };
            if v.is_dying() {
                v.flags |= DEAD;
                v.unused = true;
                out.fallen.push(t);
            } else if floored {
                out.downed.push(t);
            }
            if let Some(a) = npcs.get_mut(i) {
                gain_exp(a, earned);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::WorldMap;
    use crate::monsters::{monster_gear, Gear};

    /// 一個身上什麼都沒有的人。
    fn blank() -> Npc {
        let mut map = WorldMap::default();
        map.spawn_monster(String::new(), 1, 0, (1, 1, 0), 2, &Default::default());
        let mut n = map.npcs.remove(0);
        n.props = [0; 10];
        n
    }

    #[test]
    fn armor_is_monster_data_plus_what_is_worn() {
        let monsters = HashMap::from([(946, MonsterInfo { armor: 6, ..Default::default() })]);
        let armor = HashMap::from([(569, 3), (570, 4)]);
        assert_eq!(armor_points(&monsters, &armor, 946, &[569]), 9);
        assert_eq!(armor_points(&monsters, &armor, 721, &[569]), 3);
        // 背包裡的防具不算。
        let guard = Npc { items: vec![Item::new(569, 0, 1), Item { stowed: true, ..Item::new(570, 0, 1) }], ..blank() };
        let ready = HashMap::from([(569, 1), (570, 5)]);
        assert_eq!(gear_shapes(&guard, &ready), [569]);
    }

    #[test]
    fn cursing_and_charming_roll_against_intelligence() {
        let mut victim = blank();
        victim.props[0] = 30;
        let all = power::CURSE | power::CHARM;
        assert_eq!(on_hit(all, 16, &victim, &mut |_| 20), [CURSED, CHARMED]);
        victim.props[2] = 30;
        assert!(on_hit(all, 16, &victim, &mut |_| 20).is_empty());
    }

    #[test]
    fn the_unconscious_are_hurt_through_armor() {
        let mut victim = blank();
        victim.follow = true;
        victim.props[0] = 12;
        assert_eq!(through_guard(0, &victim, 18, &mut |_| 2), 3, "昏倒的擋不住");
        victim.props[3] = 5;
        assert_eq!(through_guard(0, &victim, 18, &mut |_| 2), 0);
    }

    #[test]
    fn weapon_traits_raise_the_experience() {
        let weapons = HashMap::from([(599, 8)]);
        let flags = HashMap::from([(599, hit::SURE | hit::NO_BLOCKING)]);
        let wards = HashMap::from([(599, 0b110)]);
        let (monsters, armor, powers, explosive, shots) = Default::default();
        let victim = Npc { items: vec![Item::new(599, 0, 1)], ..blank() };
        let arms = |hit_flags, immunity| Arsenal { monsters: &monsters, weapons: &weapons, armor: &armor, immunity, powers: &powers, hit_flags, explosive: &explosive, shots: &shots };
        let none = HashMap::new();
        assert_eq!(kill_exp(&victim, &arms(&none, &none)), 4);
        assert_eq!(kill_exp(&victim, &arms(&flags, &wards)), (8 + 10 + 1 + 2) / 2);
    }

    #[test]
    fn new_monsters_vary_a_little() {
        let info = MonsterInfo { strength: 20, dexterity: 5, combat: 20, armor: 6, ..Default::default() };
        let low = info.rolled_props(&mut |_| 0);
        assert_eq!((low[0], low[1], low[2], low[3], low[4], low[6]), (16, 1, 1, 16, 16, 0));
        let high = info.rolled_props(&mut |n| n - 1);
        assert_eq!((high[0], high[1], high[4]), (24, 9, 24));
    }

    #[test]
    fn monsters_faint_before_they_die() {
        let mut n = blank();
        n.monster = true;
        n.props[0] = 12;
        n.props[3] = 0;
        assert!(n.knocked_out() && n.immobile() && !n.is_dying());
        n.props[3] = -4;
        assert!(!n.is_dying());
        n.props[3] = -5;
        assert!(n.is_dying());
    }

    #[test]
    fn charged_weapons_run_out() {
        let wand = WeaponShot { ammo: -2, holds_charges: true, ..Default::default() };
        let mut item = Item { quality: 2, ..Item::new(553, 0, 1) };
        assert!(usable(Some(&wand), item.quality));
        assert!(!spend_charge(Some(&wand), &mut item));
        assert!(!spend_charge(Some(&wand), &mut item), "不會消失的留著");
        assert!(!usable(Some(&wand), item.quality));
        let once = WeaponShot { deplete: true, ..wand };
        item.quality = 1;
        assert!(spend_charge(Some(&once), &mut item));
        // 沒有 quality 又會消失的：用一次就沒了；一般武器不受影響。
        let single = WeaponShot { holds_charges: false, ..once };
        assert!(usable(Some(&single), 0) && spend_charge(Some(&single), &mut item));
        assert!(usable(None, 0) && !spend_charge(None, &mut item));
        let gear = [vec![Gear { shape: 553, probability: 100, quantity: 7 }]];
        let got = monster_gear(&gear, 1, &HashMap::from([(553, wand)]), &|_| false, &mut |_| 0);
        assert_eq!(got.iter().map(|i| (i.shape, i.quality)).collect::<Vec<_>>(), [(553, 7)]);
    }

    #[test]
    fn roll_to_win_follows_exult() {
        let roll = |r: u32, a, d| roll_to_win(a, d, &mut |_| r);
        assert!(!roll(0, 100, 0), "最小的骰一定輸");
        assert!(roll(29, 0, 100), "最大的骰一定贏");
        assert!(roll(16, 16, 18));
        assert!(!roll(15, 16, 18));
    }

    #[test]
    fn experience_grants_training() {
        let mut p = [0i64; 10];
        set_prop(&mut p, 8, 99);
        assert_eq!((level_of(p[8]), p[7]), (1, 0));
        set_prop(&mut p, 8, 450);
        assert_eq!((level_of(p[8]), p[7]), (4, 9));
        set_prop(&mut p, 4, 40);
        assert_eq!(p[4], 30);
    }

    #[test]
    fn monsters_resist_damage() {
        let m = MonsterInfo { immune: 1 << 1, vulnerable: 1 << 2, ..Default::default() };
        assert_eq!((resisted(Some(&m), 5, 1), resisted(Some(&m), 5, 2), resisted(Some(&m), 5, 0), resisted(None, 5, 1)), (0, 10, 5, 5));
    }

    #[test]
    fn goblins_turn_evil_inside_their_village() {
        let mut map = crate::map::WorldMap::default();
        let num = map.spawn_monster(String::new(), 354, 0, (600, 1300, 0), 0, &Default::default());
        let Some(n) = map.npcs.get_mut(num) else { return };
        assert!(hostile(n, false), "村子裡的哥布林是敵人");
        n.action = Some(14);
        assert!(!hostile(n, false), "睡著的不出手");
        n.action = None;
        n.cur = (900, 1300);
        assert!(!hostile(n, false), "村外維持原陣營");
        n.cur = (600, 1300);
        n.shape = 500;
        assert!(!hostile(n, false), "不是哥布林");
        n.shape = 354;
        assert!(hostile(n, false));
        assert!(!hostile(n, true), "聖者在地城裡就不算");
    }

    #[test]
    fn status_flags_change_effective_stats() {
        let mut map = crate::map::WorldMap::default();
        let num = map.spawn_monster(String::new(), 1, 0, (1, 1, 0), 2, &Default::default());
        let Some(n) = map.npcs.get_mut(num) else { return };
        n.props = [10, 10, 10, 10, 10, 0, 0, 0, 0, 0];
        n.flags |= 1 << MIGHT;
        assert_eq!((effective(n, 0), effective(n, 4), effective(n, 3)), (20, 20, 10));
        n.flags |= 1 << CURSED | 1 << CHARMED;
        assert_eq!((effective(n, 0), effective(n, 4)), (17, 15));
        assert!(!hostile(n, false) && friendly(n, false), "被魅惑的敵人倒戈");
    }

    #[test]
    fn only_launchers_need_ammo() {
        let shot = |uses, ammo| WeaponShot { uses, range: 12, ammo, speed: 4, returns: false, deplete: false, holds_charges: false };
        let shots = HashMap::from([(597, shot(3, 722)), (552, shot(2, -3))]);
        assert!(needs_ammo(&shots, 597));
        assert!(!needs_ammo(&shots, 552), "投擲物本身就是彈藥");
        assert!(!needs_ammo(&shots, 1));
    }

    #[test]
    fn swing_timing_follows_dexterity() {
        assert_eq!((swing_ticks(30), swing_ticks(18), swing_ticks(10), swing_ticks(1)), (4, 5, 6, 28));
        assert_eq!(swing_ticks(0), swing_ticks(1));
    }

    #[test]
    fn strike_rolls_to_hit_before_damage() {
        assert_eq!(strike(HitBonus::default(), 10, 10, 30, 8, 0, &mut |_| 0), None, "最小的骰一定沒中");
        let mut max = |n: u32| n - 1;
        assert_eq!(strike(HitBonus::default(), 10, 10, 30, 8, 0, &mut max), Some(18));
        assert_eq!(strike(HitBonus::default(), 10, 10, 3, 1, 40, &mut max), Some(0), "護甲擋掉全部");
        assert_eq!((ranged_bonus(3, 8), ranged_bonus(1, 8), ranged_bonus(2, 8)), (6, -2, 2));
    }

    #[test]
    fn lucky_sure_and_warding_follow_exult() {
        let flags = HashMap::from([(1u16, hit::LUCKY), (2, hit::LUCKY | hit::SURE)]);
        assert_eq!(hit_bonus(&flags, [Some(1), Some(2)]), HitBonus { add: 6, sure: true });
        assert_eq!(hit_bonus(&flags, [Some(9), None]), HitBonus::default());
        // 必中不擲命中：最小的骰也算打到。
        assert!(strike(HitBonus { add: 0, sure: true }, 1, 30, 10, 8, 0, &mut |_| 0).is_some());
        let immunity = HashMap::from([(759u16, 1u8 << 4)]);
        assert!(warded(&immunity, [759u16].into_iter(), 4));
        assert!(!warded(&immunity, [759u16].into_iter(), 1));
        assert!(!warded(&immunity, [638u16].into_iter(), 4));
    }

    #[test]
    fn usecode_damage_follows_exult() {
        // 每次都擲最大值。
        let mut max = |n: u32| n - 1;
        assert_eq!(usecode_damage(30, 8, 0, 0, &mut max), 18);
        assert_eq!(usecode_damage(30, 8, 0, 5, &mut max), 13, "護甲會抵掉");
        assert_eq!(usecode_damage(30, 8, 3, 5, &mut max), 8, "閃電不看力量也不看護甲");
        assert_eq!(usecode_damage(30, 8, 4, 5, &mut max), 18, "靈體傷害無視護甲");
        assert_eq!(usecode_damage(0, 127, 0, 50, &mut max), 127);
        assert_eq!(usecode_damage(0, 1, 0, 50, &mut max), 0);
    }
}
#[cfg(test)]
mod affliction_tests {
    use super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    /// 帶毒的怪物打中聖者、擲贏了就回報中毒。
    #[test]
    fn venomous_hits_are_reported() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(529, 3)]);
        let powers = HashMap::from([(529, power::POISON)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        // 出手要擲得小（< 25%），能力骰要擲最大。
        let out = tick(&mut map.npcs, &field, 0, &mut |n| if n == 30 { 29 } else { 0 });
        assert!(out.hurt > 0);
        assert_eq!(out.afflictions, vec![(0, POISONED)]);
    }

    #[test]
    fn hits_the_armour_swallows_are_reported_as_blocked() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(529, 3)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &Default::default(),
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        // 命中要擲得小，護甲擲最大。
        let out = tick(&mut map.npcs, &field, 100, &mut |n| if n == 30 { 29 } else { n.saturating_sub(1) * u32::from(n >= 100) });
        assert_eq!((out.hurt, out.blocked), (0, vec![(0, 1, true)]));
    }

    /// 麻痺對力量擲骰；麻痺的隊友和睡著的一樣不能行動。
    #[test]
    fn paralysing_hits_are_reported() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 499, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(499, 3)]);
        let powers = HashMap::from([(499, power::PARALYZE)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| if n == 30 { 29 } else { 0 });
        assert_eq!(out.afflictions, vec![(0, PARALYZED)]);
        assert!(!map.npcs[0].out_cold());
        map.npcs[0].flags |= 1 << PARALYZED;
        assert!(map.npcs[0].out_cold());
    }

    /// 中招的怪物不出手、躺著；旗標清掉後站起來。居民不受影響。
    #[test]
    fn afflicted_monsters_hold_still() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        let m = map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        map.npcs[m].flags |= 1 << ASLEEP;
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family, weapons, powers) = Default::default();
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
        assert_eq!((out.hurt, out.swings.len(), out.casters.len()), (0, 0, 0));
        assert!(map.npcs[m].immobile());
        map.npcs[m].monster = false;
        assert!(map.npcs[m].immobile(), "中了睡眠的居民也一樣");
    }

    /// 爆炸性的攻擊不直接扣血，交給爆炸處理。
    #[test]
    fn explosive_hits_are_left_to_the_blast() {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 500, 0, (101, 100, 0), 3, &info);
        for n in &mut map.npcs {
            n.props[0] = 10;
            n.props[3] = 10;
        }
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family, powers) = Default::default();
        let weapons = HashMap::from([(500, 3)]);
        let explosive = HashMap::from([(500, Explosive { points: 3, kind: 1 })]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &explosive,
            party_fights: false,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
        assert_eq!(out.hurt, 0);
        assert_eq!(out.blasts, vec![Detonation { at: (100, 100, 0), weapon: 500, ammo: None, strength: 10 }]);
    }
}

#[cfg(test)]
mod mode_tests {
    use super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    /// 聖者、近的壯敵人、遠的弱敵人。
    fn scene() -> WorldMap {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        for (x, alignment, strength) in [(100, 0, 20), (102, 3, 30), (105, 3, 5)] {
            map.spawn_monster(String::new(), 529, 0, (x, 100, 0), alignment, &info);
            if let Some(n) = map.npcs.last_mut() {
                n.props[0] = strength;
                n.props[3] = strength;
            }
        }
        map
    }

    #[test]
    fn the_avatar_picks_by_attack_mode() {
        let mut map = scene();
        let mut pick = |m: u8, current: Option<usize>| {
            map.npcs[0].attack_mode = m;
            avatar_target(&map.npcs, current, false, &mut |_| 0)
        };
        assert_eq!(pick(mode::NEAREST, None), Some(1));
        assert_eq!(pick(mode::WEAKEST, None), Some(2));
        assert_eq!(pick(mode::STRONGEST, None), Some(1));
        assert_eq!(pick(mode::MANUAL, None), None, "手動不自己找");
        assert_eq!(pick(mode::MANUAL, Some(2)), Some(2), "指定的照打");
    }

    #[test]
    fn a_fleeing_companion_backs_away_instead_of_fighting() {
        let mut map = scene();
        let n = &mut map.npcs[0];
        (n.follow, n.monster) = (false, false);
        let mut friend = map.npcs[0].clone();
        (friend.follow, friend.attack_mode, friend.cur) = (true, mode::FLEE, (101, 100));
        map.npcs.push(friend);
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family, weapons, powers) = Default::default();
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &powers,
            explosive: &Default::default(),
            party_fights: true,
            in_dungeon: false,
        };
        let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
        assert!(out.busy.contains(&3), "不會被拉回去跟隨");
        let friend = &map.npcs[3];
        assert!(friend.path.first().is_some_and(|&to| distance(to, (102, 100)) > 1), "離對手更遠");
        assert_eq!(map.npcs[1].props[3], 30, "沒有動手");
    }

    #[test]
    fn a_bow_shoots_point_blank_and_is_dropped_without_arrows() {
        let fight = |arrows: u16| {
            let mut map = scene();
            (map.npcs[0].follow, map.npcs[0].monster) = (false, false);
            let archer = &mut map.npcs[1];
            (archer.cur, archer.monster) = ((101, 100), false);
            archer.items = vec![Item::new(597, 0, 1), Item::new(599, 0, 1)];
            if arrows > 0 {
                archer.items.push(Item::new(722, 0, arrows));
            }
            let (col, none) = (Collision::open(), Default::default());
            let (armor, family, powers) = Default::default();
            let shots = HashMap::from([(597, WeaponShot { uses: 3, range: 12, ammo: 722, speed: 4, returns: false, deplete: false, holds_charges: false })]);
            let weapons = HashMap::from([(597, 9), (599, 5)]);
            let field = Field {
                col: &col,
                closed: &none,
                shots: &shots,
                weapons: &weapons,
                armor: &armor,
                ready: &armor,
                ammo_family: &family,
                ammo_damage: &Default::default(),
                monsters: &Default::default(),
                damage_types: &Default::default(),
                hit_flags: &Default::default(),
                immunity: &Default::default(),
                avatar_worn: &[],
                powers: &powers,
                explosive: &Default::default(),
                party_fights: true,
                in_dungeon: false,
            };
            let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
            let swing = out.swings.iter().find(|s| s.npc == 1).map(|s| (s.weapon, s.shooting));
            let left = map.npcs[1].items.iter().filter(|i| i.shape == 722).map(|i| i.quantity).sum::<u16>();
            (swing, out.bolts.len(), left)
        };
        assert_eq!(fight(3), (Some((Some(597), true)), 1, 2), "貼身照射");
        assert_eq!(fight(0), (Some((Some(599), false)), 0, 0), "沒箭改用劍");
    }
}

#[cfg(test)]
mod duel_tests {
    use super::*;
    use crate::map::WorldMap;
    use crate::monsters::MonsterInfo;

    /// 兩個互相指定的決鬥者：揮了很多下、誰也沒受傷、不算開戰；對方不在決鬥日程就是真打。
    fn bout(second_duels: bool) -> (Vec<i64>, usize, bool, Option<u8>) {
        let mut map = WorldMap::default();
        let info = MonsterInfo::default();
        map.spawn_monster(String::new(), 721, 0, (100, 100, 0), 0, &info);
        map.spawn_monster(String::new(), 529, 0, (101, 100, 0), 1, &info);
        map.spawn_monster(String::new(), 529, 0, (102, 100, 0), 1, &info);
        for n in &mut map.npcs {
            n.props[0] = 30;
            n.props[3] = 30;
        }
        (map.npcs[1].action, map.npcs[1].opponent) = (Some(27), Some(2));
        (map.npcs[2].action, map.npcs[2].opponent) = (second_duels.then_some(27), Some(1));
        let (col, none) = (Collision::open(), Default::default());
        let (shots, armor, family) = Default::default();
        let weapons = HashMap::from([(529, 6)]);
        let field = Field {
            col: &col,
            closed: &none,
            shots: &shots,
            weapons: &weapons,
            armor: &armor,
            ready: &armor,
            ammo_family: &family,
            ammo_damage: &Default::default(),
            monsters: &Default::default(),
            damage_types: &Default::default(),
            hit_flags: &Default::default(),
            immunity: &Default::default(),
            avatar_worn: &[],
            powers: &Default::default(),
            explosive: &Default::default(),
            party_fights: false,
            in_dungeon: false,
        };
        let (mut swings, mut engaged) = (0, false);
        for _ in 0..60 {
            let out = tick(&mut map.npcs, &field, 0, &mut |n| n.saturating_sub(1));
            swings += out.swings.iter().filter(|s| s.duel).count();
            engaged |= out.engaged;
        }
        (map.npcs.iter().map(|n| n.props[3]).collect(), swings, engaged, map.npcs[1].action)
    }

    #[test]
    fn duellists_only_play_fight() {
        let (hp, swings, engaged, action) = bout(true);
        assert_eq!(hp, vec![30, 30, 30]);
        assert!(swings >= 4, "{swings}");
        assert!(!engaged, "切磋不放戰鬥音樂");
        assert_eq!(action, Some(27), "日程沒被打斷");
    }

    #[test]
    fn a_duellist_whose_foe_is_not_duelling_fights_for_real() {
        let (hp, swings, ..) = bout(false);
        assert_eq!(swings, 0);
        assert!(hp[1] < 30 || hp[2] < 30, "{hp:?}");
    }
}
