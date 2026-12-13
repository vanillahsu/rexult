//! 聖者和 NPC 照路徑走時自己開門、過去後關上（Exult 的 `Path_walking_actor_action::open_door`）。

use super::*;
use rexult_data::map::WorldMap;

/// 門物件的識別：`(外形, 影格, x, y, z)`。開關門會換掉物件，不能記清單索引。
type DoorKey = (u16, u8, u16, u16, u8);

/// 路徑上開過、等聖者走過去要關的門。
pub(super) struct OpenedDoor {
    /// 開門後出現的門板（雙扇門有兩片，關任一片即可）。
    panel: DoorKey,
    /// 開門前門佔的格子。
    doorway: Vec<(u16, u16)>,
    /// 開門時聖者在哪一側（-1／1）。
    side: i32,
    /// 聖者走到另一側了：等附近的隊友也過去就關。
    passed: bool,
    /// 開門的是哪個 NPC；`None` = 聖者。
    npc: Option<usize>,
}

/// NPC 開門只在聖者看得到的範圍做。
const WATCHED: i32 = 24;

/// 離門洞超過這麼遠就算沒走過去（不關），也是等隊友的範圍。
const NEAR: i32 = 3;

fn distance(doorway: &[(u16, u16)], at: (u16, u16)) -> i32 {
    doorway.iter().map(|t| (t.0 as i32 - at.0 as i32).abs().max((t.1 as i32 - at.1 as i32).abs())).min().unwrap_or(i32::MAX)
}

/// `at` 在門洞的哪一側：橫的門看南北、直的門看東西。
fn side_of(doorway: &[(u16, u16)], at: (u16, u16)) -> i32 {
    let Some(&(x, y)) = doorway.first() else { return 0 };
    let horizontal = doorway.iter().all(|t| t.1 == y);
    if horizontal {
        (at.1 as i32 - y as i32).signum()
    } else {
        (at.0 as i32 - x as i32).signum()
    }
}

impl GameView {
    /// 走這一步（`(dx, dy)`）時擋路的若是沒上鎖的關著的門，打開它。
    pub(super) fn open_door_ahead(&mut self, dx: i32, dy: i32, cx: &mut Context<Self>) -> bool {
        let Some((ax, ay)) = self.avatar() else { return false };
        let at = |x: i32, y: i32| ((ax as i32 + x).max(0) as u16, (ay as i32 + y).max(0) as u16);
        let need = [at(dx, dy), at(dx, 0), at(0, dy)];
        let Ok(l) = &self.data else { return false };
        let z = l.map.npcs.first().map_or(0, |a| a.tz);
        let found = l.map.doors_near(&l.infos, ax, ay, 2).into_iter().find_map(|(ci, i)| {
            let o = l.map.objects[ci][i];
            let doorway = WorldMap::door_footprint(&l.infos, &o);
            (o.frame % 4 == 0 && o.tz.abs_diff(z) < 5 && need.iter().any(|t| doorway.contains(t))).then_some((ci, i, o, doorway))
        });
        let Some((ci, i, door, doorway)) = found else { return false };
        let side = side_of(&doorway, (ax, ay));
        let Some(panel) = self.work_door(ci, i, (door.tx, door.ty), cx) else { return false };
        self.opened_doors.push(OpenedDoor { panel, doorway, side, passed: false, npc: None });
        true
    }

    /// 附近的 NPC 下一步要穿過沒上鎖的關著的門時，替他打開（一次一扇）。隊友跟著聖者走，不算。
    pub(super) fn open_doors_for_npcs(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.avatar() else { return };
        let Ok(l) = &self.data else { return };
        let found = l.map.npcs.iter().enumerate().skip(1).find_map(|(n, npc)| {
            let far = (npc.cur.0 as i32 - at.0 as i32).abs().max((npc.cur.1 as i32 - at.1 as i32).abs()) > WATCHED;
            if far || npc.unused || npc.follow || npc.path_goal.is_none_or(|g| g == npc.cur) {
                return None;
            }
            let &next = npc.path.last()?;
            l.map.doors_near(&l.infos, next.0, next.1, 2).into_iter().find_map(|(ci, i)| {
                let o = l.map.objects[ci][i];
                let doorway = WorldMap::door_footprint(&l.infos, &o);
                (o.frame % 4 == 0 && o.tz.abs_diff(npc.tz) < 5 && doorway.contains(&next)).then_some((n, ci, i, o, doorway))
            })
        });
        let Some((n, ci, i, door, doorway)) = found else { return };
        let Some(panel) = self.work_door(ci, i, (door.tx, door.ty), cx) else { return };
        self.opened_doors.push(OpenedDoor { panel, doorway, side: 0, passed: false, npc: Some(n) });
    }

    /// 聖者走到門的另一側、附近的隊友也過去後把門帶上。
    pub(super) fn close_door_behind(&mut self, cx: &mut Context<Self>) {
        if self.opened_doors.is_empty() {
            return;
        }
        let Some(at) = self.avatar() else { return };
        let Ok(l) = &self.data else { return };
        let mut ready = Vec::new();
        self.opened_doors.retain_mut(|door| {
            if let Some(i) = door.npc {
                // 開門的人走開了、門洞裡也沒人，就帶上。
                let near = l.map.npcs.get(i).is_some_and(|n| !n.unused && distance(&door.doorway, n.cur) <= 1);
                let blocked = l.map.npcs.iter().any(|n| !n.unused && n.shape != 0 && door.doorway.contains(&n.cur));
                if !near && !blocked {
                    ready.push(door.panel);
                }
                return near || blocked;
            }
            if !door.passed {
                // 還沒走過去就改走別處：不關了。
                if distance(&door.doorway, at) > NEAR {
                    return false;
                }
                let side = side_of(&door.doorway, at);
                if side == 0 || side == door.side || door.doorway.contains(&at) {
                    return true;
                }
                door.passed = true;
            }
            let z = door.panel.4;
            let waiting = l.map.npcs.iter().skip(1).any(|n| {
                n.follow
                    && !n.unused
                    && !n.knocked_out()
                    && n.tz.abs_diff(z) < 5
                    && distance(&door.doorway, n.cur) <= NEAR
                    && (side_of(&door.doorway, n.cur) != -door.side || door.doorway.contains(&n.cur))
            });
            if !waiting {
                ready.push(door.panel);
            }
            waiting
        });
        for panel in ready {
            let at = (panel.2, panel.3);
            let found = self.data.as_ref().ok().and_then(|l| l.map.doors_near(&l.infos, at.0, at.1, 0).into_iter().find(|&(ci, i)| door_key(&l.map.objects[ci][i]) == panel));
            if let Some((ci, i)) = found {
                self.work_door(ci, i, at, cx);
            }
        }
    }

    /// 開或關門：執行門的 usecode，暫時把 quality 清成 0，免得觸發門上掛的劇情；
    /// 回傳換上的新門板（門沒動就是 `None`）。
    fn work_door(&mut self, ci: usize, i: usize, at: (u16, u16), cx: &mut Context<Self>) -> Option<DoorKey> {
        let near = |v: &Self| -> Vec<(usize, usize, DoorKey)> {
            let Ok(l) = &v.data else { return Vec::new() };
            l.map.doors_near(&l.infos, at.0, at.1, 8).into_iter().map(|(ci, i)| (ci, i, door_key(&l.map.objects[ci][i]))).collect()
        };
        let before: Vec<DoorKey> = near(self).into_iter().map(|d| d.2).collect();
        let Ok(l) = &mut self.data else { return None };
        let quality = std::mem::take(&mut l.map.objects[ci][i].quality);
        self.run_object(ci, i, cx);
        let new: Vec<(usize, usize, DoorKey)> = near(self).into_iter().filter(|d| !before.contains(&d.2)).collect();
        let Ok(l) = &mut self.data else { return None };
        for &(ci, i, _) in &new {
            l.map.objects[ci][i].quality = quality;
        }
        if new.is_empty() {
            // 門沒動（usecode 拒絕）：把 quality 放回去。
            if let Some(o) = l.map.objects.get_mut(ci).and_then(|v| v.get_mut(i)) {
                o.quality = quality;
            }
        }
        new.first().map(|d| d.2)
    }
}

fn door_key(o: &rexult_data::map::FixedObject) -> DoorKey {
    (o.shape, o.frame, o.tx, o.ty, o.tz)
}

#[cfg(test)]
mod tests {
    use super::side_of;

    #[test]
    fn sides_of_a_doorway() {
        let across = [(10, 5), (11, 5), (12, 5)];
        assert_eq!((side_of(&across, (11, 4)), side_of(&across, (11, 6)), side_of(&across, (9, 5))), (-1, 1, 0));
        let along = [(10, 5), (10, 6), (10, 7)];
        assert_eq!((side_of(&along, (9, 6)), side_of(&along, (11, 6))), (-1, 1));
    }
}
