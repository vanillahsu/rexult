//! 隊伍隊形：聖者每走一步，隊友各走一步、排在前一個人的左後與右後。
//! 照 Exult `party.cc` 的 `get_followers`／`move_followers`／`step`：
//!
//! ```text
//!         A
//!        0 1
//!       2 3 4
//!      7 5 6 8
//! ```

/// 跟在聖者（第 0 列）與各隊員（第 i+1 列）後面的兩個人。
const FOLLOWERS: [[Option<usize>; 2]; 9] = [[Some(0), Some(1)], [Some(2), Some(3)], [None, Some(4)], [Some(7), None], [Some(5), Some(6)], [None, Some(8)], [None, None], [None, None], [None, None]];

/// 左後、右後的相對位置；索引是前進方向（北、東、南、西）。
const LEFT: [(i32, i32); 4] = [(-2, 2), (-2, -2), (2, -2), (2, 2)];
const RIGHT: [(i32, i32); 4] = [(2, 2), (-2, 2), (-2, -2), (2, -2)];

/// 8 個方向（0 = 北，順時針）。
const DIRS: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];

/// 站在哪一格、多高。
pub type Spot = (i32, i32, i32);

/// 一個隊員走了一步（或和別人換位置）。
#[derive(Debug, PartialEq, Eq)]
pub struct Moved {
    /// 隊伍裡的順位。
    pub member: usize,
    pub from: Spot,
    pub to: Spot,
}

struct Party<'a> {
    spots: Vec<Spot>,
    /// 地形上能不能站：`(x, y, 目前高度)` → 新高度。不含其他角色。
    lift: &'a dyn Fn(i32, i32, i32) -> Option<i32>,
    /// 隊伍以外的角色（含聖者）站的位置。
    taken: &'a [Spot],
    moved: Vec<Moved>,
}

fn distance(a: Spot, b: Spot) -> i32 {
    crate::map::delta(a.0, b.0).abs().max(crate::map::delta(a.1, b.1).abs())
}

/// `from` 往 `to` 的方向（0–7）。
fn direction(from: Spot, to: Spot) -> usize {
    let (dx, dy) = (crate::map::delta(from.0, to.0) as f32, crate::map::delta(from.1, to.1) as f32);
    // 0 = 北，順時針；每 45 度一格。
    let angle = dx.atan2(-dy).to_degrees();
    ((angle / 45.0).round() as i32).rem_euclid(8) as usize
}

impl Party<'_> {
    fn member_at(&self, x: i32, y: i32, skip: usize) -> Option<usize> {
        self.spots.iter().enumerate().find(|&(i, s)| i != skip && crate::map::delta(s.0, x) == 0 && crate::map::delta(s.1, y) == 0).map(|(i, _)| i)
    }

    /// 走到 `(x, y)` 後的高度；有人或地形擋住就是 `None`。
    fn open(&self, me: usize, from: Spot, x: i32, y: i32) -> Option<i32> {
        if self.member_at(x, y, me).is_some() {
            return None;
        }
        // 樓上樓下的人不擋路。
        (self.lift)(x, y, from.2).filter(|&z| !self.taken.iter().any(|t| (t.0, t.1) == (x, y) && (t.2 - z).abs() <= 2))
    }

    /// 從 `from` 直線走到帶頭的人那裡通不通（超過 4 格算不通）。隊員不算障礙。
    fn clear_to(&self, mut from: Spot, leader: Spot) -> bool {
        let dist = distance(from, leader);
        if dist > 4 {
            return false;
        }
        for _ in 1..dist {
            let d = DIRS[direction(from, leader)];
            let (x, y) = (from.0 + d.0, from.1 + d.1);
            let z = match self.member_at(x, y, usize::MAX) {
                Some(i) => self.spots[i].2,
                None => match (self.lift)(x, y, from.2) {
                    Some(z) => z,
                    None => return false,
                },
            };
            from = (x, y, z);
        }
        (from.2 - leader.2).abs() <= 1
    }

    fn shift(&mut self, member: usize, to: Spot) {
        // 算位置時可能走出地圖邊緣，存起來的要折回。
        let to = (i32::from(crate::map::wrap(to.0)), i32::from(crate::map::wrap(to.1)), to.2);
        let from = self.spots[member];
        self.spots[member] = to;
        self.moved.push(Moved { member, from, to });
    }

    /// 走一步到 `dest` 方向；回傳實際走的方向（沒動就是 `dir`）。
    fn step(&mut self, me: usize, leader: Spot, dir: usize, dest: (i32, i32)) -> usize {
        let pos = self.spots[me];
        let toward = (crate::map::delta(pos.0, dest.0).clamp(-1, 1), crate::map::delta(pos.1, dest.1).clamp(-1, 1));
        let (x, y) = (i32::from(crate::map::wrap(pos.0 + toward.0)), i32::from(crate::map::wrap(pos.1 + toward.1)));
        if toward == (0, 0) {
            return dir;
        }
        let straight = self.open(me, pos, x, y).map(|z| (x, y, z)).filter(|&to| {
            let dz = (to.2 - leader.2).abs();
            dz <= 2 && if distance(to, leader) == 1 { dz <= 1 } else { self.clear_to(to, leader) }
        });
        if let Some(to) = straight {
            self.shift(me, to);
            return direction(pos, to);
        }
        // 直走不行：挑離帶頭的人最近的一格，擋路的是後面的隊員就和他換位置。
        let toward = direction(pos, (dest.0, dest.1, pos.2));
        let mut best: Option<(i32, Spot, Option<usize>)> = None;
        for turn in [0, 1, 7, 2, 6, 3, 5] {
            let d = DIRS[(toward + turn) % 8];
            let (x, y) = (pos.0 + d.0, pos.1 + d.1);
            let (to, swap, mut cost) = match self.open(me, pos, x, y) {
                Some(z) => ((x, y, z), None, 0),
                None => match self.member_at(x, y, me).filter(|&i| i > me) {
                    Some(i) => ((x, y, self.spots[i].2), Some(i), 1),
                    None => continue,
                },
            };
            let (dx, dy, dz) = (crate::map::delta(leader.0, to.0), crate::map::delta(leader.1, to.1), to.2 - leader.2);
            cost += dz * dz + dx * dx + dy * dy;
            if dx * dx + dy * dy > 2 && !self.clear_to(to, leader) {
                cost += 16;
            }
            if best.is_none_or(|b| cost < b.0) {
                best = Some((cost, to, swap));
            }
        }
        let Some((_, to, swap)) = best else { return dir };
        self.shift(me, to);
        if let Some(other) = swap {
            self.shift(other, pos);
        }
        direction(pos, to)
    }

    fn follow(&mut self, id: Option<usize>, leader: Spot, dir: usize) {
        let row = FOLLOWERS.get(id.map_or(0, |i| i + 1)).copied().unwrap_or_default();
        let side = (dir / 2) % 4;
        let mut next = [None, None];
        for (k, offsets) in [LEFT, RIGHT].iter().enumerate() {
            if let Some(i) = row[k].filter(|&i| i < self.spots.len()) {
                let (ox, oy) = offsets[side];
                next[k] = Some((i, self.step(i, leader, dir, (leader.0 + ox, leader.1 + oy))));
            }
        }
        for (i, d) in next.into_iter().flatten() {
            self.follow(Some(i), self.spots[i], d);
        }
    }
}

/// 聖者往 `dir`（`(dx, dy)`）走到 `avatar` 之後，各隊員走的步（依發生順序）。
/// `members` 是隊員現在的位置（依隊伍順序）。
pub fn follow(avatar: Spot, dir: (i32, i32), members: &[Spot], taken: &[Spot], lift: &dyn Fn(i32, i32, i32) -> Option<i32>) -> Vec<Moved> {
    let dir = direction((0, 0, 0), (dir.0, dir.1, 0));
    let mut party = Party { spots: members.to_vec(), lift, taken, moved: Vec::new() };
    party.follow(None, avatar, dir);
    party.moved
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 聖者一直往一個方向走 `steps` 步，回傳最後的隊員位置（相對聖者）。
    fn walk(dir: (i32, i32), steps: i32, count: usize, lift: &dyn Fn(i32, i32, i32) -> Option<i32>) -> Vec<(i32, i32)> {
        let mut avatar = (100, 100, 0);
        // 從聖者旁邊一路排開。
        let mut members: Vec<Spot> = (0..count as i32).map(|i| (101 + i, 100, 0)).collect();
        for _ in 0..steps {
            avatar = (avatar.0 + dir.0, avatar.1 + dir.1, 0);
            for m in follow(avatar, dir, &members, &[avatar], lift) {
                assert!(distance(m.from, m.to) == 1, "一次一格");
                members[m.member] = m.to;
            }
        }
        members.iter().map(|m| (m.0 - avatar.0, m.1 - avatar.1)).collect()
    }

    #[test]
    fn the_party_follows_across_the_seam() {
        let open = |_, _, z| Some(z);
        let mut members = vec![(3071, 100, 0), (3070, 100, 0)];
        let mut avatar = (0, 100, 0);
        for _ in 0..6 {
            avatar.0 += 1;
            for m in follow(avatar, (1, 0), &members, &[avatar], &open) {
                members[m.member] = m.to;
            }
        }
        assert!(members.iter().all(|&m| (0..3072).contains(&m.0) && distance(m, avatar) <= 4), "{members:?}");
    }

    #[test]
    fn walking_forms_the_wedge() {
        let open = |_, _, z| Some(z);
        assert_eq!(walk((0, -1), 20, 5, &open), [(-2, 2), (2, 2), (-4, 4), (0, 4), (4, 4)]);
        assert_eq!(walk((1, 0), 20, 2, &open), [(-2, -2), (-2, 2)]);
    }

    #[test]
    fn a_corridor_one_tile_wide_makes_a_single_file() {
        let corridor = |x, _, z| (x == 100).then_some(z);
        let mut avatar = (100, 100, 0);
        let mut members = vec![(100, 101, 0), (100, 102, 0), (100, 103, 0)];
        for _ in 0..10 {
            avatar.1 -= 1;
            for m in follow(avatar, (0, -1), &members, &[avatar], &corridor) {
                members[m.member] = m.to;
            }
        }
        assert!(members.iter().all(|m| m.0 == 100), "不穿牆");
        assert!(members.iter().all(|&m| distance(m, avatar) <= 5), "沒有人落後：{members:?}");
    }

    #[test]
    fn nobody_steps_onto_someone_else() {
        let taken = [(100, 99, 0), (100, 100, 0)];
        let moved = follow((100, 99, 0), (0, -1), &[(100, 101, 0)], &taken, &|_, _, z| Some(z));
        assert!(moved.iter().all(|m| !taken.contains(&m.to)));
        // 樓上的人不擋樓下。
        let upstairs = follow((100, 98, 0), (0, -1), &[(100, 101, 0)], &[(99, 100, 5)], &|_, _, z| Some(z));
        assert_eq!(upstairs.first().map(|m| m.to), Some((99, 100, 0)));
    }
}
