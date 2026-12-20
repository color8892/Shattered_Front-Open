//! M0-02 scripted impacts. Coordinates are 12.5 cm cells in X,Y,Z order.
use crate::city::Scene;
use std::sync::Arc;
pub mod corridor;
pub mod urban;
use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};

/// Half-open world extents.
const EXT: [i32; 3] = [8000, 128, 8000];
/// Load presets used by the headless and GPU runners.
#[derive(Clone, Copy, Debug)]
pub enum Load {
    Normal,
    Dense,
    Spike,
}
impl Load {
    /// Rays per tick, impact period and simultaneous sphere count.
    pub fn params(self) -> (usize, u32, usize) {
        match self {
            Self::Normal => (32, 30, 1),
            Self::Dense => (128, 30, 4),
            Self::Spike => (256, 150, 12),
        }
    }
}
/// Ordered script event. All probes read pre-impact state.
pub struct TickCommand {
    /// One-based tick.
    pub tick: u32,
    /// Fixed benchmark preset.
    pub load: Load,
}
/// Results include zero removals to preserve overlapping event order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResultRow {
    /// Ordered hit signature including position and material.
    pub hits: u64,
    /// Per-impact voxel counts.
    pub removed: [u32; 12],
    /// Number of events, including repeated centres.
    pub events: usize,
}
fn cell(index: &[u32], p: [i32; 3]) -> Option<usize> {
    let [x, y, z] = p.map(|v| v as usize);
    if x >= 8000 || y >= 128 || z >= 8000 {
        return None;
    }
    let key = index[(x >> 4) + 500 * ((z >> 4) + 500 * (y >> 4))] as usize;
    Some(key.checked_sub(1)? * 4096 + (x & 15) + 16 * ((z & 15) + 16 * (y & 15)))
}
fn mask(data: &[u8]) -> u64 {
    let mut bits = 0;
    for (i, &m) in data.iter().enumerate() {
        if m != 0 {
            bits |= 1u64 << ((i >> 2 & 3) + 4 * (i >> 6 & 3) + 16 * (i >> 10 & 3));
        }
    }
    bits
}
fn building(n: u32) -> [i32; 2] {
    let i = (n % 8) as i32;
    let j = (n / 8 % 8) as i32;
    [
        3400 + 320 * (i / 2) + 144 * (i % 2),
        3408 + 320 * (j / 2) + 144 * (j % 2),
    ]
}
// Integer segment DDA between cell centres. Advance all tied axes at edges.
fn cast(scene: &Scene, p: [i32; 3], end: [i32; 3]) -> u64 {
    first(scene, p, end).map_or(0, |(_, v)| v)
}
fn first(scene: &Scene, mut p: [i32; 3], end: [i32; 3]) -> Option<([i32; 3], u64)> {
    let diff: [i32; 3] = std::array::from_fn(|i| end[i] - p[i]);
    let step = diff.map(i32::signum);
    let span = diff.map(i32::abs);
    let mut next = [1; 3];
    loop {
        if let Some(addr) = cell(&scene.index, p) {
            let m = scene.data[addr];
            if m != 0 {
                return Some((p, ((addr as u64 + 1) << 8) | m as u64));
            }
        }
        if p == end {
            return None;
        }
        let mut axis = 0;
        for a in 1..3 {
            if span[axis] == 0 || next[a] * span[axis] < next[axis] * span[a] {
                axis = a
            }
        }
        let num = next[axis];
        for a in 0..3 {
            if next[a] * span[axis] == num * span[a] {
                p[a] += step[a];
                next[a] += 2;
            }
        }
    }
}
/// Simulation-owned scene. The renderer only receives immutable page data.
pub struct Battle {
    scene: Scene,
    occupancy: Vec<u64>,
    pending: Vec<bool>,
    dirty: Vec<usize>,
    hits: [u64; 256],
    seed: u32,
    tick: u32,
    pool: Arc<ThreadPool>,
    reference: bool,
    offsets: Vec<[i32; 3]>,
}
impl Battle {
    /// Create an urban world. The reference path uses a serial brute-force sphere.
    pub fn new(
        seed: u32,
        workers: usize,
        reference: bool,
    ) -> Result<Self, rayon::ThreadPoolBuildError> {
        Self::from_map(seed, workers, reference, true)
    }
    fn from_map(
        seed: u32,
        workers: usize,
        reference: bool,
        city: bool,
    ) -> Result<Self, rayon::ThreadPoolBuildError> {
        let pool = Arc::new(ThreadPoolBuilder::new().num_threads(workers).build()?);
        Ok(Self::from_scene(
            seed,
            pool,
            reference,
            Scene::make(city, seed as usize),
        ))
    }
    fn from_scene(seed: u32, pool: Arc<ThreadPool>, reference: bool, scene: Scene) -> Self {
        let occupancy: Vec<_> = scene
            .data
            .as_chunks::<4096>()
            .0
            .iter()
            .map(|b| mask(b))
            .collect();
        let n = occupancy.len();
        let mut offsets = Vec::new();
        for y in -16..=16 {
            for z in -16..=16 {
                for x in -16..=16 {
                    if x * x + y * y + z * z <= 256 {
                        offsets.push([x, y, z]);
                    }
                }
            }
        }
        Self {
            scene,
            occupancy,
            pending: vec![false; n],
            dirty: Vec::with_capacity(n),
            seed,
            tick: 0,
            hits: [0; 256],
            pool,
            reference,
            offsets,
        }
    }
    /// Warm the pool on an intact copy and restore every modified byte.
    pub fn warmup(&mut self, load: Load) -> Result<(), &'static str> {
        if self.tick != 0 {
            return Err("warmup after start");
        }
        let first = self.scene.data.clone();
        let masks = self.occupancy.clone();
        for tick in 1..=900 {
            self.step_fixed_30hz(TickCommand { tick, load })?;
        }
        self.scene.data = first;
        self.occupancy = masks;
        self.tick = 0;
        self.dirty.clear();
        Ok(())
    }
    /// Immutable render view.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }
    /// Dense page identifiers changed by the last command.
    pub fn dirty(&self) -> &[usize] {
        &self.dirty
    }
    /// Independently check that all derived occupancy masks match the current pages.
    pub fn valid_masks(&self) -> bool {
        if self.scene.data.len() != 4096 * self.occupancy.len() {
            return false;
        }
        self.scene
            .data
            .as_chunks::<4096>()
            .0
            .iter()
            .zip(&self.occupancy)
            .all(|(b, &m)| mask(b) == m)
    }
    fn clear(&mut self, p: [i32; 3]) -> u32 {
        let Some(addr) = cell(&self.scene.index, p) else {
            return 0;
        };
        let v = &mut self.scene.data[addr];
        if *v == 0 {
            return 0;
        }
        *v = 0;
        let b = addr >> 12;
        if !self.pending[b] {
            self.dirty.push(b);
            self.pending[b] = true;
        }
        1
    }
    fn carve(&mut self, [x, y, z]: [i32; 3]) -> u32 {
        let mut removed = 0;
        if self.reference {
            for a in (x - 16).max(0)..=(x + 16).min(EXT[0] - 1) {
                for b in (y - 16).max(0)..=(y + 16).min(EXT[1] - 1) {
                    for c in (z - 16).max(0)..=(z + 16).min(EXT[2] - 1) {
                        if (a - x).pow(2) + (b - y).pow(2) + (c - z).pow(2) <= 256 {
                            removed += self.clear([a, b, c]);
                        }
                    }
                }
            }
        } else {
            for k in 0..self.offsets.len() {
                let [a, b, c] = self.offsets[k];
                removed += self.clear([x + a, y + b, z + c]);
            }
        }
        removed
    }
    fn finish(&mut self) {
        self.dirty.sort_unstable();
        for &b in &self.dirty {
            self.pending[b] = false;
            self.occupancy[b] = mask(&self.scene.data[b * 4096..(b + 1) * 4096]);
        }
    }
    /// Returns a conservative 4³ cell occupancy bit, including partial cover.
    pub fn occupied(&self, p: [i32; 3]) -> bool {
        let Some(addr) = cell(&self.scene.index, p) else {
            return false;
        };
        let i = addr % 4096;
        self.occupancy[addr / 4096]
            & (1u64 << ((i >> 2 & 3) + 4 * (i >> 6 & 3) + 16 * (i >> 10 & 3)))
            != 0
    }
    /// Apply one tick. Read-only ray batches finish before ordered sphere commits.
    pub fn step_fixed_30hz(&mut self, cmd: TickCommand) -> Result<ResultRow, &'static str> {
        self.step_map(cmd, true)
    }
    fn probe(&mut self, t: u32, city: bool, n: usize) -> u64 {
        let seed = self.seed % 64;
        let shot = |i: usize| {
            let k = i as u32;
            if !city {
                let x = if k.is_multiple_of(2) { 2320 } else { 5680 };
                let z = 3700 + ((t + seed + 19 * k) % 600) as i32;
                return cast(&self.scene, [x - 800, 5, z - 320], [x + 20, 5, z + 8]);
            }
            let [x, z] = building(t + seed + k * 7);
            let aim = [
                x + ((t + 13 * k) % 96) as i32,
                1 + ((t + 19 * k) % 32) as i32,
                z,
            ];
            cast(&self.scene, [x - 520 + (k % 120) as i32, 6, z - 760], aim)
        };
        let hits = &mut self.hits[..n];
        if self.reference || self.pool.current_num_threads() == 1 {
            for (i, h) in hits.iter_mut().enumerate() {
                *h = shot(i)
            }
        } else {
            self.pool.install(|| {
                hits.par_iter_mut()
                    .with_min_len(8)
                    .enumerate()
                    .for_each(|(i, h)| *h = shot(i))
            });
        }
        hits.iter().fold(0u64, |a, &h| a.wrapping_mul(16777619) ^ h)
    }
    fn step_map(&mut self, cmd: TickCommand, city: bool) -> Result<ResultRow, &'static str> {
        if self.tick.checked_add(1) != Some(cmd.tick) || cmd.tick > 5400 {
            return Err("invalid scripted tick");
        }
        self.tick = cmd.tick;
        self.dirty.clear();
        let (n, period, events) = cmd.load.params();
        let t = cmd.tick;
        let seed = self.seed % 64;
        let mut result = ResultRow {
            hits: self.probe(t, city, n),
            ..Default::default()
        };
        if t.is_multiple_of(period) {
            result.events = events;
            for (j, removed) in result.removed.iter_mut().take(events).enumerate() {
                let id = (t / period - 1) * events as u32 + j as u32;
                if !city {
                    // 90 overlapping cuts on each wall, always hitting fresh material.
                    let x = if id.is_multiple_of(2) { 2320 } else { 5680 };
                    *removed = self.carve([x, 4, 3705 + ((id / 2) % 90) as i32 * 6]);
                    continue;
                }
                let [x, z] = building(id * 17 + seed);
                let slot = (id / 64) % 12;
                let d = (slot % 3) as i32 * 32 + 16;
                let p = match slot / 3 {
                    0 => [x + d, 16, z],
                    1 => [x + d, 16, z + 79],
                    2 => [x, 16, z + d.min(70)],
                    _ => [x + 95, 16, z + d.min(70)],
                };
                *removed = self.carve(p);
            }
            self.finish();
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges_repeat_and_overlap() {
        let mut w = Battle::new(11, 1, false).unwrap();
        w.scene = Scene {
            index: vec![0; 500 * 500 * 8],
            data: Vec::new(),
        };
        for i in 0..32 {
            for j in 0..32 {
                for k in 0..32 {
                    w.scene.set(i, j, k, 1)
                }
            }
        }
        w.scene.set(7999, 127, 7999, 3);
        w.occupancy = vec![0; w.scene.data.len() / 4096];
        assert_eq!(w.carve([16, 16, 16]), w.offsets.len() as u32 - 3);
        assert_eq!(w.carve([16, 16, 16]), 0);
        assert!(w.carve([0, 0, 0]) > 0);
        assert_eq!(w.carve([7999, 127, 7999]), 1);
        w.finish();
        assert_eq!(w.dirty.len(), 9);
        assert!(!w.occupied([16, 16, 16]));
        assert!(w.occupied([31, 31, 31]));
        assert!(w.valid_masks());
    }
    #[test]
    fn rays_stop_at_first_solid_and_cross_opening() {
        let mut s = Scene {
            index: vec![0; 500 * 500 * 8],
            data: Vec::new(),
        };
        s.set(16, 16, 16, 2);
        s.set(20, 20, 20, 3);
        assert_eq!(cast(&s, [0; 3], [32; 3]) & 255, 2);
        assert_eq!(cast(&s, [32; 3], [0; 3]) & 255, 3);
        assert_eq!(cast(&s, [16, 0, 16], [16, 20, 16]) & 255, 2);
        assert_eq!(cast(&s, [16; 3], [16; 3]) & 255, 2);
        assert_eq!(cast(&s, [15; 3], [15; 3]), 0);
        assert_eq!(cast(&s, [0; 3], [0, 1, 0]), 0);
    }
    #[test]
    fn parallel_repeatable() {
        let mut a = Battle::new(11, 1, true).unwrap();
        let mut b = Battle::new(11, 6, false).unwrap();
        for t in 1..=30 {
            let command = || TickCommand {
                tick: t,
                load: Load::Dense,
            };
            assert_eq!(a.step_fixed_30hz(command()), b.step_fixed_30hz(command()));
            assert_eq!(a.dirty(), b.dirty());
        }
        assert_eq!(a.scene.bytes(), b.scene.bytes());
        assert!(b.valid_masks());
    }
}
#[cfg(test)]
mod wall_regression {
    use super::*;
    #[test]
    fn first_hit_opens_the_same_hole_for_mask_and_dda() {
        for seed in [11, 29, 47] {
            let mut w = Battle::new(seed, 6, false).unwrap();
            let [x, z] = building(seed);
            let c = [x + 16, 16, z];
            let a = [c[0], 16, z - 8];
            let b = [c[0], 16, z + 8];
            assert!(w.occupied(c));
            assert_ne!(cast(w.scene(), a, b), 0);
            for tick in 1..=30 {
                let result = w
                    .step_fixed_30hz(TickCommand {
                        tick,
                        load: Load::Normal,
                    })
                    .unwrap();
                if tick < 30 {
                    assert_eq!(result.events, 0);
                    assert!(w.dirty().is_empty());
                } else {
                    assert_eq!(result.events, 1);
                    assert!(result.removed[0] > 0);
                }
            }
            assert!(!w.occupied(c));
            assert_eq!(cast(w.scene(), a, b), 0);
            assert_ne!(cast(w.scene(), [x + 33, 16, z - 8], [x + 33, 16, z + 8]), 0);
            assert!(w.valid_masks());
        }
    }
    #[test]
    fn overlapping_spheres_are_committed_in_order() {
        let mut a = Battle::new(11, 1, true).unwrap();
        let mut b = Battle::new(11, 8, false).unwrap();
        let [x, z] = building(11);
        let impacts = [[x + 16, 16, z], [x + 23, 16, z], [x + 16, 16, z]];
        let serial = impacts.map(|p| a.carve(p));
        let fast = impacts.map(|p| b.carve(p));
        assert_eq!(serial, fast);
        assert!(fast[0] > fast[1] && fast[1] > 0);
        assert_eq!(fast[2], 0);
        a.finish();
        b.finish();
        assert_eq!(a.dirty(), b.dirty());
        assert_eq!(a.scene.bytes(), b.scene.bytes());
        assert!(b.valid_masks());
    }
}

/// Input for a single live tick. Rays use cell centres in world coordinates.
#[derive(Clone, Copy, Debug)]
pub enum LiveInput {
    Idle,
    Fire([i32; 3], [i32; 3]),
    Reset,
    Script(Load),
}
/// Isolated live world. The client reads only the scene and the changed page list.
pub struct Sandbox {
    battle: Battle,
    original: Vec<u8>,
    changed: Vec<bool>,
    tick: u64,
    city: bool,
}
impl Sandbox {
    /// Borrow the existing worker pool for read-only consumers of this scene.
    pub fn pool(&self) -> &ThreadPool {
        &self.battle.pool
    }

    /// Creates a resettable city or open-field fixture.
    pub fn new(seed: u32, workers: usize, city: bool) -> Result<Self, rayon::ThreadPoolBuildError> {
        let battle = Battle::from_map(seed, workers, false, city)?;
        Ok(Self {
            original: battle.scene.data.clone(),
            changed: vec![false; battle.pending.len()],
            battle,
            tick: 0,
            city,
        })
    }
    /// Integer cell-centre oracle for the M0-03 GPU visibility regression.
    /// Outside the fixture or with no hit, return the zero material sentinel.
    pub fn reference_hit(&self, a: [i32; 3], b: [i32; 3]) -> [u32; 4] {
        if [a, b]
            .iter()
            .any(|p| (0..3).any(|i| !(0..EXT[i]).contains(&p[i])))
        {
            return [0; 4];
        }
        first(self.scene(), a, b).map_or([0; 4], |([x, y, z], v)| {
            [x as u32, y as u32, z as u32, v as u32 & 255]
        })
    }
    /// Initial uploads and immutable dirty-page reads.
    pub fn scene(&self) -> &Scene {
        self.battle.scene()
    }
    /// Pages touched in the most recent tick.
    pub fn dirty(&self) -> &[usize] {
        self.battle.dirty()
    }
    /// One ordered command. Returns the count of voxels removed in this tick.
    pub fn step_fixed_30hz(&mut self, tick: u64, action: LiveInput) -> Result<u32, &'static str> {
        if self.tick.checked_add(1) != Some(tick) {
            return Err("discontinuous live command");
        }
        let w = &mut self.battle;
        w.dirty.clear();
        let mut count = 0;
        match action {
            LiveInput::Reset => {
                for (b, dirty) in self.changed.iter_mut().enumerate() {
                    if *dirty {
                        let r = b * 4096..b * 4096 + 4096;
                        w.scene.data[r.clone()].copy_from_slice(&self.original[r]);
                        w.dirty.push(b);
                        *dirty = false;
                    }
                }
                w.finish();
                w.tick = 0;
            }
            LiveInput::Fire(a, b) => {
                if a.into_iter()
                    .chain(b)
                    .any(|c| !(-11000..=20000).contains(&c))
                {
                    return Err("ray out of bounds");
                }
                if let Some((p, _)) = first(w.scene(), a, b) {
                    count = w.carve(p);
                    w.finish();
                }
            }
            LiveInput::Script(load) => {
                if w.tick == 5400 {
                    w.tick = 0;
                }
                count = w
                    .step_map(
                        TickCommand {
                            tick: w.tick + 1,
                            load,
                        },
                        self.city,
                    )?
                    .removed
                    .iter()
                    .sum();
            }
            LiveInput::Idle => {}
        }
        if !matches!(action, LiveInput::Reset) {
            for &b in &w.dirty {
                self.changed[b] = true;
            }
        }
        self.tick = tick;
        Ok(count)
    }
}
#[test]
fn live_pick_reset_and_order() {
    let mut s = Sandbox::new(11, 2, true).unwrap();
    let input = LiveInput::Fire([3864, 127, 3580], [3864, 0, 3580]);
    assert!(s.step_fixed_30hz(2, input).is_err());
    assert!(s.step_fixed_30hz(1, input).unwrap() > 0);
    assert!(!s.dirty().is_empty());
    s.step_fixed_30hz(2, LiveInput::Reset).unwrap();
    assert_eq!(s.scene().bytes(), s.original);
    assert!(s.battle.valid_masks());
    s.step_fixed_30hz(3, LiveInput::Idle).unwrap();
    assert!(s.dirty().is_empty());
}
#[test]
fn open_normal_script_keeps_cutting_both_walls() {
    let mut a = Sandbox::new(11, 1, false).unwrap();
    let mut b = Sandbox::new(11, 6, false).unwrap();
    // Advance straight to each impact to keep the debug test short.
    for event in 1..=180 {
        a.battle.tick = event * 30 - 1;
        b.battle.tick = event * 30 - 1;
        let cmd = LiveInput::Script(Load::Normal);
        let n = a.step_fixed_30hz(event.into(), cmd).unwrap();
        assert!(n > 0);
        assert_eq!(b.step_fixed_30hz(event.into(), cmd).unwrap(), n);
        assert_eq!(a.battle.hits, b.battle.hits);
    }
    assert_eq!(a.scene().bytes(), b.scene().bytes());
    assert!(b.battle.valid_masks());
}
