//! Loose objects live in a small active set, then leave the integrator entirely.
//! Coordinates are integer 1/128 voxels. Buckets follow terrain brick columns.
use super::{COUNT, Snapshot, roster::Role};
use crate::{
    map::{HEIGHT, SIDE},
    raycast::Grid,
};
use std::collections::BTreeMap;
const Q: i32 = 128;
type Point = [i32; 3];
type Sector = [i32; 2];

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub struct LootInventory {
    pub weapon: Role,
    pub rounds: u16,
}

#[derive(Hash)]
enum Item {
    Weapon(LootInventory),
    Body(Box<[Point; 10]>),
}
#[derive(Hash)]
struct Object {
    at: Point,
    kind: Item,
    speed: Point,
    rest: u8,
}
fn fixed(p: [f64; 3]) -> Point {
    p.map(|v| (v * Q as f64).round() as i32)
}
fn sector([x, _, z]: Point) -> Sector {
    [x / (16 * Q), z / (16 * Q)]
}
fn support(grid: &impl Grid, [x, y, z]: Point) -> bool {
    y <= Q || grid.material([(x / Q) as u32, ((y - 1) / Q) as u32, (z / Q) as u32]) != 0
}
impl Object {
    fn advance(&mut self, grid: &impl Grid) -> bool {
        let before = self.at;
        for k in [0, 2] {
            let mut q = self.at;
            q[k] = (q[k] + self.speed[k]).clamp(0, SIDE as i32 * Q - 1);
            if grid.material(q.map(|n| (n / Q) as u32)) == 0 {
                self.at = q;
            }
            self.speed[k] = self.speed[k] * 7 / 8;
        }
        self.speed[1] = (self.speed[1] - 11).max(-Q);
        let next = (self.at[1] + self.speed[1]).clamp(Q, HEIGHT as i32 * Q - 1);
        if self.speed[1] < 0 && support(grid, self.at) {
            self.speed[1] = 0;
        } else if grid.material([
            (self.at[0] / Q) as u32,
            (next / Q) as u32,
            (self.at[2] / Q) as u32,
        ]) == 0
        {
            self.at[1] = next;
        } else {
            if self.speed[1] < 0 {
                self.at[1] = (self.at[1] / Q) * Q;
            }
            self.speed[1] = 0;
        }
        self.rest = if self.at == before { self.rest + 1 } else { 0 };
        self.rest >= 30
    }
}
#[derive(Hash)]
pub(super) struct Field {
    active: Vec<Object>,
    frozen: BTreeMap<Sector, Vec<Object>>,
    last: [Option<LootInventory>; COUNT],
    sleeping: usize,
    wakes: u64,
}
impl Default for Field {
    fn default() -> Self {
        Self {
            active: Default::default(),
            frozen: Default::default(),
            last: std::array::from_fn(|_| Default::default()),
            sleeping: Default::default(),
            wakes: Default::default(),
        }
    }
}
impl Field {
    /// Choose nearest reachable compatible weapon, ties by active then sector/slot.
    pub(super) fn take_ammo(
        &mut self,
        role: Role,
        from: [f64; 3],
        grid: &impl Grid,
    ) -> Option<u16> {
        let [sx, sz] = sector(fixed(from));
        let mut best = None;
        let mut limit = f64::INFINITY;
        let mut inspect = |source: Option<Sector>, items: &[Object]| {
            for (i, obj) in items.iter().enumerate() {
                if let Item::Weapon(loot) = &obj.kind
                    && loot.weapon == role
                    && loot.rounds > 0
                {
                    let mut to = obj.at.map(|n| f64::from(n) / f64::from(Q));
                    to[1] += 0.25;
                    if let Some(d) = super::melee::reachable(grid, from, to)
                        && d < limit
                    {
                        best = Some((source, i, loot.rounds));
                        limit = d;
                    }
                }
            }
        };
        inspect(None, &self.active);
        for x in sx - 1..=sx + 1 {
            for z in sz - 1..=sz + 1 {
                if let Some(items) = self.frozen.get(&[x, z]) {
                    inspect(Some([x, z]), items);
                }
            }
        }
        let (key, index, rounds) = best?;
        if let Some(key) = key {
            let items = self.frozen.get_mut(&key)?;
            items.swap_remove(index);
            if items.is_empty() {
                self.frozen.remove(&key);
            }
            self.sleeping -= 1;
        } else {
            self.active.swap_remove(index);
        }
        Some(rounds.min(super::logistics::capacity(role)))
    }

    fn add(&mut self, kind: Item, pos: [f64; 3], speed: Point) {
        let mut at = fixed(pos);
        for i in [0, 2] {
            at[i] = at[i].clamp(0, SIDE as i32 * Q - 1);
        }
        at[1] = at[1].clamp(Q, HEIGHT as i32 * Q - 1);
        self.active.push(Object {
            at,
            kind,
            speed,
            rest: 0,
        });
    }

    fn wake(&mut self, key: Sector, blast: Option<Point>, grid: &impl Grid) {
        let Some(bucket) = self.frozen.get_mut(&key) else {
            return;
        };
        let mut i = 0;
        while i < bucket.len() {
            let p = bucket[i].at;
            let close = blast.is_some_and(|b| {
                (0..3).map(|k| i64::from(b[k] - p[k]).pow(2)).sum::<i64>()
                    <= i64::from(24 * Q).pow(2)
            });
            if close || !support(grid, p) {
                let mut item = bucket.swap_remove(i);
                item.rest = 0;
                if close {
                    item.speed = [20, 64, -16];
                }
                self.active.push(item);
                self.sleeping -= 1;
                self.wakes += 1;
            } else {
                i += 1;
            }
        }
        if bucket.is_empty() {
            self.frozen.remove(&key);
        }
    }
    fn step(&mut self, grid: &impl Grid) {
        let mut i = 0;
        while i < self.active.len() {
            if self.active[i].advance(grid) {
                let obj = self.active.swap_remove(i);
                self.frozen.entry(sector(obj.at)).or_default().push(obj);
                self.sleeping += 1;
            } else {
                i += 1;
            }
        }
    }
    pub(super) fn roster(&mut self, s: &Snapshot) {
        for (i, u) in s.units.iter().enumerate() {
            if u.tank() {
                continue;
            }
            if u.destroyed && !u.aid.evacuated {
                if self.last[i].is_none() {
                    let loot = LootInventory {
                        weapon: u.role,
                        rounds: s.logistics.rounds[i],
                    };
                    self.last[i] = Some(loot);
                    self.add(Item::Weapon(loot), u.body.position, [15, 20, 12]);
                }
            } else if self.last[i].take().is_some()
                && let Some(pose) = s.ragdolls[i]
            {
                let root = pose.centers[0];
                let offsets = pose
                    .centers
                    .map(|p| fixed(std::array::from_fn(|k| f64::from(p[k] - root[k]))));
                self.add(Item::Body(Box::new(offsets)), root.map(f64::from), [0; 3]);
            }
        }
    }
    pub(super) fn update(
        &mut self,
        s: &Snapshot,
        grid: &crate::destruction::store::Destructible,
        impacts: &[([f64; 3], bool)],
    ) {
        self.roster(s);
        if !self.frozen.is_empty() {
            let side = SIDE as i32 / 16;
            for &b in grid.updated() {
                let b = b as i32;
                self.wake([b % side, b / side % side], None, grid);
            }
            for &(p, explosive) in impacts {
                if !explosive {
                    continue;
                }
                let center = fixed(p);
                let [x, z] = sector(center);
                for a in x - 2..=x + 2 {
                    for b in z - 2..=z + 2 {
                        self.wake([a, b], Some(center), grid);
                    }
                }
            }
        }
        self.step(grid);
    }
}
impl Field {
    pub(super) fn has_objects(&self) -> bool {
        !self.active.is_empty() || self.sleeping != 0
    }
    pub(super) fn render_points(
        &self,
        dst: &mut Vec<[f32; 4]>,
        visible: impl Fn([u32; 3]) -> bool,
    ) {
        dst.clear();
        // Reject a whole pose if a limb crosses the visibility boundary.
        for item in self.active.iter().chain(self.frozen.values().flatten()) {
            let base = dst.len();
            let mut emit = |d: Point, tag: usize| {
                let p: Point = std::array::from_fn(|i| item.at[i] + d[i]);
                if !visible(p.map(|v| v.div_euclid(Q) as u32)) {
                    return false;
                }
                let [x, y, z] = p.map(|v| v as f32 / Q as f32);
                dst.push([x, y, z, tag as f32]);
                true
            };
            match &item.kind {
                Item::Weapon(_) => {
                    emit([0; 3], 0);
                }
                Item::Body(offsets) => {
                    if !offsets.iter().enumerate().all(|(i, &p)| emit(p, i + 1)) {
                        dst.truncate(base);
                    }
                }
            }
        }
    }
}
impl super::Battle {
    pub fn loose_counts(&self) -> (usize, usize, u64) {
        (
            self.remains.active.len(),
            self.remains.sleeping,
            self.remains.wakes,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Ground(u32);
    impl Grid for Ground {
        fn material(&self, [_, y, _]: [u32; 3]) -> u8 {
            u8::from(y < self.0)
        }
    }
    #[test]
    fn archive_visibility_is_atomic_and_clears_stale_data() {
        let mut f = Field::default();
        let mut bones = [[0; 3]; 10];
        bones[9][0] = Q;
        f.add(Item::Body(Box::new(bones)), [31., 64., 36.], [0; 3]);
        let mut dst = Vec::new();
        f.render_points(&mut dst, |_| true);
        assert_eq!(dst.len(), 10);
        assert_eq!(dst[9], [32., 64., 36., 10.]);
        f.render_points(&mut dst, |p| p[0] < 32);
        assert!(dst.is_empty());
    }
    #[test]
    fn pickup_local_compatible_once() {
        struct Wall;
        impl Grid for Wall {
            fn material(&self, [x, y, _]: [u32; 3]) -> u8 {
                u8::from(y < 64 || x == 33)
            }
        }
        let mut f = Field::default();
        let from = [31., 71., 40.];
        for (x, n) in [(35., 24), (55., 70)] {
            f.add(
                Item::Weapon(LootInventory {
                    weapon: Role::Rifle,
                    rounds: n,
                }),
                [x, 64., 40.],
                [0; 3],
            );
        }
        for _ in 0..30 {
            f.step(&Ground(64));
        }
        assert_eq!(f.sleeping, 2);
        assert_eq!(f.take_ammo(Role::Rifle, from, &Wall), None);
        assert_eq!(f.take_ammo(Role::Scout, from, &Ground(64)), None);
        f.add(
            Item::Weapon(LootInventory {
                weapon: Role::Rifle,
                rounds: 15,
            }),
            [40., 64., 40.],
            [0; 3],
        );
        assert_eq!(f.take_ammo(Role::Rifle, from, &Ground(64)), Some(24));
        assert_eq!(f.sleeping, 1);
        assert_eq!(f.take_ammo(Role::Rifle, from, &Ground(64)), Some(15));
        assert_eq!(f.take_ammo(Role::Rifle, from, &Ground(64)), None);
        assert!(f.active.is_empty());
    }
    #[test]
    fn rest_wake_local_and_resettle() {
        let mut field = Field::default();
        for x in [40., 300.] {
            field.add(
                Item::Weapon(LootInventory {
                    weapon: Role::Rifle,
                    rounds: 24,
                }),
                [x, 68., 48.],
                [0; 3],
            );
        }
        for _ in 0..60 {
            field.step(&Ground(64));
        }
        assert_eq!(field.sleeping, 2);
        field.wake([2, 3], None, &Ground(64));
        assert!(field.active.is_empty());
        field.wake([2, 3], None, &Ground(56));
        assert_eq!(field.sleeping, 1);
        for _ in 0..60 {
            field.step(&Ground(56));
        }
        assert_eq!(field.frozen[&[2, 3]][0].at[1], 56 * Q);
        field.wake([2, 3], Some(fixed([40., 56., 48.])), &Ground(56));
        assert_eq!((field.sleeping, field.active.len(), field.wakes), (1, 1, 2));
    }
}
