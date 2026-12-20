//! SP-05. Directed, deterministic contacts. Shared marks never bypass the
//! firing unit's own line of sight. All positions are in 125 mm cells.
use crate::battle::fog::Smoke;
pub use crate::recon::Detection;
use crate::{
    battle::{COUNT, Unit},
    destruction::store::Destructible,
    map::{
        HEIGHT, SIDE,
        bricks::{BrickMap, DENSE, MASK},
    },
    movement::{Mobility, Motion},
    raycast::{Ray, Scene, Trace},
};
use rayon::{ThreadPool, prelude::*};
use std::hash::{Hash, Hasher};
mod drill;
pub use drill::Drill;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    #[default]
    Exposed,
    Shadow,
    Camouflage,
    Motion,
    Fire,
    Cover,
    Dust,
}
impl Reason {
    /// Localization key for the strongest current modifier.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Exposed => "sight_exposed",
            Self::Shadow => "sight_shadow",
            Self::Camouflage => "sight_camouflage",
            Self::Motion => "sight_motion",
            Self::Fire => "sight_fire",
            Self::Cover => "sight_cover",
            Self::Dust => "sight_dust",
        }
    }
}

/// A suspicious contact has only its last observed octant, never a position.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct Intel {
    pub state: Detection,
    pub bearing: u8,
    pub reason: Reason,
}
impl Intel {
    /// Unrestricted display in friendly or scripted views.
    pub const fn confirmed() -> Self {
        Self {
            state: Detection::Confirmed,
            bearing: 0,
            reason: Reason::Exposed,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Actor {
    side: u8,
    feet: [i32; 3],
    face: [i32; 2],
    heights: [i32; 3],
    live: bool,
    optics: bool,
    moving: bool,
    firing: bool,
    engaged: bool,
    dust: bool,
    dark: u8,
}
impl Actor {
    fn of(unit: &Unit) -> Self {
        let tank = unit.body.mobility == Mobility::Tank;
        let (x, z) = libm::sincos(unit.yaw + unit.turret_yaw);
        Self {
            side: unit.team,
            feet: unit.body.position.map(|x| x as i32),
            face: if unit.crew || unit.aid.down() {
                [0, 0]
            } else {
                [(x * 1024.) as i32, (z * 1024.) as i32]
            },
            heights: if tank {
                [18, 10, 4]
            } else if unit.reaction.prone() || unit.aid.down() {
                [4, 3, 1]
            } else {
                [13, 8, 3]
            },
            live: !unit.destroyed && !unit.embarked,
            optics: unit.role == crate::battle::roster::Role::Scout,
            moving: unit.body.motion == Motion::Moving,
            firing: unit.flash > 0,
            engaged: unit.target.is_some() || unit.aim.is_some(),
            ..Self::default()
        }
    }
    fn point(&self, h: i32) -> [i32; 3] {
        let [x, y, z] = self.feet;
        [x, y + h, z]
    }
    fn environment(&mut self, map: &BrickMap) {
        let [x, y, z] = self.feet;
        let h = y + self.heights[0];
        self.dark = 0;
        for d in (1..=64).step_by(2) {
            if mat(map, [x, h + d, z]) != 0 {
                self.dark = 2;
                break;
            }
            if mat(map, [x + d, h + d, z + d / 2]) != 0 {
                self.dark = 1;
            }
        }
        self.dust = self.moving && matches!(mat(map, [x, y - 1, z]), 2..=17);
    }
}
fn mat(map: &BrickMap, [x, y, z]: [i32; 3]) -> u8 {
    if x < 0 || z < 0 || y < 0 || x >= SIDE as i32 || z >= SIDE as i32 || y >= HEIGHT as i32 {
        0
    } else {
        map.voxel(x as u32, y as u32, z as u32)
    }
}

// Conservative per-page top plane. An uncertain tile falls through to
// full-resolution DDA, including windows, overhangs and thin walls.
#[derive(Default)]
struct Tops(Vec<u8>);
impl Tops {
    fn extent(page: &[u8]) -> u8 {
        page.rchunks_exact(256)
            .position(|layer| layer.iter().any(|&v| v != 0))
            .map_or(0, |i| 16 - i as u8)
    }
    fn sync(&mut self, map: &BrickMap, dirty: &[usize]) {
        self.0
            .extend(map.dense[self.0.len()..].iter().map(|p| Self::extent(p)));
        for &i in dirty {
            let word = map.word(i);
            if word & DENSE != 0 {
                let k = (word & MASK) as usize;
                self.0[k] = Self::extent(&map.dense[k]);
            }
        }
    }
    fn open(&self, m: &BrickMap, a: [i32; 3], b: [i32; 3]) -> bool {
        let layer = a[1] >> 4;
        if layer != b[1] >> 4 || !(0..HEIGHT as i32 / 16).contains(&layer) {
            return false;
        }
        let low = (a[1].min(b[1]) & 15) as u8;
        let mut x = a[0] >> 4;
        let mut z = a[2] >> 4;
        let dx = b[0] - a[0];
        let dz = b[2] - a[2];
        let first = |v: i32, d: i32| {
            if d > 0 {
                31 - 2 * (v & 15)
            } else {
                1 + 2 * (v & 15)
            }
        };
        let mut tx = first(a[0], dx) * dz.abs();
        let mut tz = first(a[2], dz) * dx.abs();
        loop {
            let word = m.word((x + 500 * (z + 500 * layer)) as usize);
            if word != 0 && (word & DENSE == 0 || self.0[(word & MASK) as usize] > low) {
                return false;
            }
            let ex = x == b[0] >> 4;
            let ez = z == b[2] >> 4;
            if ex && ez {
                return true;
            }
            if !ex && (ez || tx <= tz) {
                x += dx.signum();
                tx += 32 * dz.abs();
            } else {
                z += dz.signum();
                tz += 32 * dx.abs();
            }
        }
    }
    fn clear(&self, m: &BrickMap, a: [i32; 3], b: [i32; 3]) -> bool {
        if self.open(m, a, b) {
            return true;
        }
        let direction: [f64; 3] = std::array::from_fn(|i| f64::from(b[i] - a[i]));
        let ray = Ray {
            origin: a.map(|v| f64::from(v) + 0.5),
            direction,
            max_distance: direction.iter().map(|v| v * v).sum::<f64>().sqrt(),
        };
        Scene::new(m, &[]).is_ok_and(|s| s.trace(ray).is_none())
    }
}

// Material groups from the terrain palette. Compare colour and lightness
// against the backdrop just behind the target, falling back to its footing.
fn concealed(map: &BrickMap, a: &Actor, b: &Actor) -> bool {
    let [x, y, z] = b.feet;
    let dx = x - a.feet[0];
    let dz = z - a.feet[2];
    let d = dx.abs().max(dz.abs()).max(1);
    let behind = mat(map, [x + dx * 8 / d, y + b.heights[1], z + dz * 8 / d]);
    let terrain = if behind == 0 {
        mat(map, [x, y - 1, z])
    } else {
        behind
    };
    let rgb: [i32; 3] = match terrain {
        2..=9 => [116, 85, 57],
        10..=13 => [185, 158, 111],
        14..=23 => [117, 113, 101],
        24..=31 => [81, 102, 56],
        32..=33 => [230, 236, 237],
        34..=37 => [73, 74, 75],
        _ => return false,
    };
    let cloth = if b.side == 0 {
        [69, 92, 55]
    } else {
        [110, 82, 56]
    };
    rgb.into_iter()
        .zip(cloth)
        .map(|(v, c)| (v - c).abs())
        .sum::<i32>()
        <= 65
}

#[derive(Clone, Copy, Default, Hash)]
struct Pair {
    intel: Intel,
    score: u16,
    seen: u64,
    clear: bool,
    points: u16,
}
fn bearing(dx: i32, dz: i32) -> u8 {
    let (x, z) = (dx.abs() * 1000, dz.abs() * 1000);
    if x * 414 / 1000 > z {
        if dx > 0 { 2 } else { 6 }
    } else if z * 414 / 1000 > x {
        if dz > 0 { 0 } else { 4 }
    } else {
        match (dx > 0, dz > 0) {
            (true, true) => 1,
            (true, false) => 3,
            (false, false) => 5,
            _ => 7,
        }
    }
}
impl Pair {
    fn sample(&mut self, a: &Actor, b: &Actor, tick: u64, world: &World<'_>, phase: u64) {
        self.clear = false;
        if a.face == [0, 0] || !a.live || !b.live || a.side == b.side {
            *self = Self::default();
            return;
        }
        let dx = b.feet[0] - a.feet[0];
        let dz = b.feet[2] - a.feet[2];
        let d2 = i64::from(dx * dx + dz * dz + (b.feet[1] - a.feet[1]).pow(2));
        let [fx, fz] = a.face;
        let dot = i64::from(dx * fx + dz * fz);
        let norm = i64::from(dx * dx + dz * dz) * i64::from(fx * fx + fz * fz);
        let near = d2 <= 800 * 800;
        let view = dot > 0
            && d2 <= if a.optics { 4800 * 4800 } else { 2400 * 2400 }
            && (!a.optics || 4 * dot * dot >= 3 * norm);
        let gap = if near || a.engaged || b.engaged || b.firing {
            3
        } else {
            15
        };
        let due = !world.stagger || tick % gap == phase % gap;
        if !view {
            self.points = 0;
        }
        if due && (view || !world.stagger) {
            let eye = a.point(a.heights[0]);
            let parts = b
                .heights
                .iter()
                .filter(|&&h| {
                    world.tops.clear(world.map, eye, b.point(h))
                        && !world.smoke.blocks(eye, b.point(h))
                })
                .count() as u16;
            self.clear = parts != 0;
            if view && parts != 0 {
                let main = 2 * dot * dot >= norm;
                let camo = concealed(world.map, a, b);
                let contrast = if camo { 1 } else { 2 };
                let light = if b.dark == 0 { 2 } else { 1 };
                let motion = if b.firing {
                    4
                } else if b.dust {
                    3
                } else if b.moving {
                    2
                } else {
                    1
                };
                let distance = if near {
                    4
                } else if d2 <= 1600 * 1600 {
                    2
                } else {
                    1
                };
                let focus = if a.optics {
                    4
                } else if main {
                    2
                } else {
                    1
                };
                self.points = (parts * contrast * light * motion * distance * focus
                    / if b.dark == 2 { 2 } else { 1 })
                .max(1);
                self.intel.reason = if b.firing {
                    Reason::Fire
                } else if b.dust {
                    Reason::Dust
                } else if b.moving {
                    Reason::Motion
                } else if parts < 3 {
                    Reason::Cover
                } else if b.dark != 0 {
                    Reason::Shadow
                } else if camo {
                    Reason::Camouflage
                } else {
                    Reason::Exposed
                };
                self.intel.bearing = bearing(dx, dz);
            } else {
                self.points = 0;
            }
        }
        if self.points > 0 {
            self.seen = tick;
            self.score = (self.score + self.points).min(960);
            self.intel.state = if self.score == 960 {
                Detection::Confirmed
            } else if self.score >= 192 {
                Detection::Suspicious
            } else {
                Detection::Hidden
            };
        } else {
            self.score = 0;
            self.intel.state =
                if self.intel.state != Detection::Hidden && tick.saturating_sub(self.seen) <= 30 {
                    Detection::Suspicious
                } else {
                    Detection::Hidden
                };
        }
    }
}
struct World<'a> {
    smoke: &'a Smoke,
    map: &'a BrickMap,
    tops: &'a Tops,
    stagger: bool,
}

struct Tracker {
    tops: Tops,
    pairs: Vec<Pair>,
    intelligence: Vec<Intel>,
    sides: Vec<u8>,
}
impl Tracker {
    fn new(n: usize) -> Self {
        Self {
            tops: Tops::default(),
            pairs: vec![Pair::default(); n * n],
            intelligence: vec![Intel::default(); n],
            sides: vec![0; n],
        }
    }
    fn step(
        &mut self,
        tick: u64,
        pool: &ThreadPool,
        map: &BrickMap,
        dirty: &[usize],
        actors: &mut [Actor],
        smoke: &Smoke,
    ) {
        self.tops.sync(map, dirty);
        for (side, a) in self.sides.iter_mut().zip(actors.iter_mut()) {
            *side = a.side;
            if a.live {
                a.environment(map)
            }
        }
        let n = actors.len();
        let world = World {
            smoke,
            tops: &self.tops,
            map,
            // Live combat needs a fresh direct ray on every aiming tick.
            stagger: n > COUNT,
        };
        // Group observers by roster slot. Each target row has exactly one
        // writer; within a row retain the lowest observer index on ties.
        let scan = |(i, (row, out)): (usize, (&mut [Pair], &mut Intel))| {
            let b = &actors[i];
            let mut best = (0, 0);
            *out = Intel::default();
            for (base, block) in row.chunks_mut(8).enumerate() {
                let offset = base * 8;
                let squad = &actors[offset..offset + block.len()];
                if squad.iter().all(|a| a.side == b.side) {
                    continue;
                }
                for (k, (a, p)) in squad.iter().zip(block).enumerate() {
                    p.sample(a, b, tick, &world, (i * n + offset + k) as u64);
                    let rank = (p.intel.state as u8, p.score);
                    if rank > best && p.intel.state != Detection::Hidden {
                        best = rank;
                        *out = p.intel;
                    }
                }
            }
        };
        if n > 18 && pool.current_num_threads() > 1 {
            pool.install(|| {
                self.pairs
                    .par_chunks_mut(n)
                    .zip_eq(self.intelligence.par_iter_mut())
                    .enumerate()
                    .for_each(scan)
            });
        } else {
            self.pairs
                .chunks_mut(n)
                .zip(self.intelligence.iter_mut())
                .enumerate()
                .for_each(scan);
        }
    }
    fn hash(&self) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        self.pairs.hash(&mut h);
        self.sides.hash(&mut h);
        self.intelligence.hash(&mut h);
        h.finish()
    }
}
/// Fixed two-team battle adapter. A sight cache belongs to one damage session.
pub struct Sight(Tracker);
impl Default for Sight {
    fn default() -> Self {
        Self::new()
    }
}
impl Sight {
    /// Empty history before deployment.
    pub fn new() -> Self {
        Self(Tracker::new(COUNT))
    }
    /// Build the conservative dense-page cache before the first live tick.
    /// The indexed collect preserves physical slot order for every pool size.
    pub fn prepare(&mut self, world: &Destructible, pool: &ThreadPool) {
        self.0.tops.0 = pool.install(|| {
            world
                .image()
                .dense
                .par_iter()
                .map(|p| Tops::extent(p))
                .collect()
        });
    }
    pub(crate) fn sync_terrain(&mut self, world: &Destructible) {
        self.0.tops.sync(world.image(), world.updated());
    }
    pub(crate) fn forget(&mut self, id: usize) {
        self.0.intelligence[id] = Intel::default();
        for i in 0..COUNT {
            self.0.pairs[id * COUNT + i] = Pair::default();
            self.0.pairs[i * COUNT + id] = Pair::default();
        }
    }
    /// Refresh after movement, before fire. Small engagements evaluate every
    /// ray every step, including a shooter's own line after a teammate spots.
    pub fn update(
        &mut self,
        tick: u64,
        pool: &ThreadPool,
        world: &Destructible,
        units: &[Unit; COUNT],
    ) -> [Intel; COUNT] {
        self.screened(tick, pool, world, units, &Smoke::default())
    }
    pub(crate) fn screened(
        &mut self,
        tick: u64,
        pool: &ThreadPool,
        world: &Destructible,
        units: &[Unit; COUNT],
        smoke: &Smoke,
    ) -> [Intel; COUNT] {
        let mut actors: [_; COUNT] = std::array::from_fn(|i| Actor::of(&units[i]));
        self.0.step(
            tick,
            pool,
            world.image(),
            world.updated(),
            &mut actors,
            smoke,
        );
        std::array::from_fn(|i| {
            if actors[i].side == 0 {
                // Local signature only. Never query the other team's sightings.
                let a = &actors[i];
                let reason = if a.firing {
                    Reason::Fire
                } else if a.dust {
                    Reason::Dust
                } else if a.moving {
                    Reason::Motion
                } else if a.dark != 0 {
                    Reason::Shadow
                } else if concealed(world.image(), a, a) {
                    Reason::Camouflage
                } else {
                    Reason::Exposed
                };
                Intel {
                    reason,
                    ..Intel::confirmed()
                }
            } else {
                self.0.intelligence[i]
            }
        })
    }
    pub(crate) fn red_intel(&self) -> [Intel; COUNT] {
        std::array::from_fn(|i| {
            if self.0.sides[i] == 0 {
                self.0.intelligence[i]
            } else {
                Intel::default()
            }
        })
    }
    /// A team mark can guide an indirect weapon.
    pub fn indirect(&self, team: u8, target: usize) -> bool {
        team < 2
            && target < COUNT
            && self.0.sides[target] != team
            && self.0.intelligence[target].state == Detection::Confirmed
    }
    /// Shared confirmation plus an observer-local unobstructed line.
    pub fn direct(&self, i: usize, target: usize) -> bool {
        i < COUNT
            && self.indirect(self.0.sides[i], target)
            && self.0.pairs[target * COUNT + i].clear
    }
    /// Stable contact and observation history, excluding derived page caches.
    pub fn state_hash(&self) -> u64 {
        self.0.hash()
    }
}
