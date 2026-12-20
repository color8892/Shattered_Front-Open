//! Deterministic 1 km C fixture. The full-width barrier is the only geometry.
//! Positions are XYZ voxel coordinates (12.5 cm); local flow cells span 4x4 voxels.
use super::*;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

pub const WIDTH: usize = 200;
pub const DEPTH: usize = 100;
const X: usize = 3600;
const Z: usize = 3800;
const LEFT: usize = 3999;
const RIGHT: usize = 4000;
const HEIGHT: usize = 24;
pub(crate) const BACK: usize = 75;
const AREA: usize = WIDTH * DEPTH;

/// Sorted, coalesced changes to the local flow window, after committing an edit.
pub type Column = (usize, usize, u32);

/// Convert local 0.5 m navigation coordinates to world foot positions.
pub fn feet(x: usize, z: usize) -> [i32; 3] {
    [(X + 4 * x + 2) as i32, 0, (Z + 4 * z + 2) as i32]
}

/// Timed inputs, not inferred from renderer state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Order {
    Idle,
    Breach,
    Widen,
    SealMain,
    SealBoth,
    Reopen,
}
impl Order {
    /// The first action of each 300-tick wave also restores actor spawns.
    pub fn scheduled(tick: u32) -> Self {
        match tick % 300 {
            1 => Self::Breach,
            61 => Self::Widen,
            121 => Self::SealMain,
            181 => Self::SealBoth,
            241 => Self::Reopen,
            _ => Self::Idle,
        }
    }
    /// Stable names for replay input.
    pub fn code(self) -> &'static str {
        match self {
            Self::Idle => "noop",
            Self::Breach => "breach",
            Self::Widen => "widen",
            Self::SealMain => "seal-main",
            Self::SealBoth => "seal-all",
            Self::Reopen => "reopen",
        }
    }
}

fn digest<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut h = rustc_hash::FxHasher::default();
    value.hash(&mut h);
    h.finish()
}
/// Terrain owns the only mutable copy. Navigation and visibility consume the same revision.
pub struct Corridor {
    battle: Battle,
    page_origins: Vec<[usize; 3]>,
    page_hashes: Vec<u64>,
    world_hash: u64,
    version: u64,
    mouth: usize,
    columns: Vec<u32>,
    affected: Vec<usize>,
    deltas: Vec<Column>,
}

impl Corridor {
    /// Allocate the barrier across all 8,000 voxels, not just the active window.
    pub fn new(seed: u32, pool: Arc<ThreadPool>) -> Self {
        let mut scene = Scene {
            index: vec![0; 500 * 500 * 8],
            data: Vec::new(),
        };
        for z in 0..8000 {
            for x in LEFT..=RIGHT {
                for y in 0..HEIGHT {
                    scene.set(x, y, z, 5);
                }
            }
        }
        let mut battle = Battle::from_scene(seed, pool, false, scene);
        let mut page_origins = vec![[0; 3]; battle.pending.len()];
        for (i, &id) in battle.scene.index.iter().enumerate() {
            if id != 0 {
                page_origins[id as usize - 1] =
                    [16 * (i % 500), 16 * (i / 250000), 16 * (i / 500 % 500)];
            }
        }
        Self::open_wide(&mut battle, BACK);
        battle.finish();
        battle.dirty.clear();
        let page_hashes = battle
            .scene
            .data
            .as_chunks::<4096>()
            .0
            .iter()
            .map(|p| digest(p.as_slice()))
            .collect();
        let mut out = Self {
            battle,
            page_origins,
            page_hashes,
            world_hash: 0,
            version: 0,
            mouth: 14 + seed as usize % 7,
            columns: vec![0; AREA],
            affected: Vec::with_capacity(1024),
            deltas: Vec::with_capacity(1024),
        };
        for z in 0..DEPTH {
            for x in [99, 100] {
                out.columns[z * WIDTH + x] = out.project(x, z);
            }
        }
        out.world_hash = digest(&(out.mouth, &out.page_origins, &out.page_hashes));
        out
    }
    /// Page origins and their recorded digests for offline replay diagnosis.
    pub fn pages(&self) -> impl Iterator<Item = ([usize; 3], u64)> + '_ {
        self.page_origins
            .iter()
            .copied()
            .zip(self.page_hashes.iter().copied())
    }
    /// Local navigation row of the off-centre gate.
    pub fn mouth(&self) -> usize {
        self.mouth
    }
    pub fn columns(&self) -> &[u32] {
        &self.columns
    }
    pub fn deltas(&self) -> &[Column] {
        &self.deltas
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    pub fn hash(&self) -> u64 {
        self.world_hash
    }
    pub fn scene(&self) -> &Scene {
        self.battle.scene()
    }
    pub fn dirty(&self) -> &[usize] {
        self.battle.dirty()
    }
    fn centre(row: usize) -> i32 {
        (Z + row * 4 + 1) as i32
    }
    fn open_wide(b: &mut Battle, row: usize) -> u32 {
        [-12, 0, 12]
            .into_iter()
            .map(|d| b.carve([LEFT as i32, 11, Self::centre(row) + d]))
            .sum()
    }
    fn seal(b: &mut Battle, row: usize) {
        let c = Self::centre(row) as usize;
        for z in c - 28..=c + 28 {
            for x in LEFT..=RIGHT {
                for y in 0..HEIGHT {
                    // Restore only existing cells. Page IDs remain stable for the renderer.
                    if let Some(i) = cell(&b.scene.index, [x as i32, y as i32, z as i32])
                        && b.scene.data[i] == 0
                    {
                        b.scene.data[i] = 5;
                        let page = i >> 12;
                        if !b.pending[page] {
                            b.pending[page] = true;
                            b.dirty.push(page);
                        }
                    }
                }
            }
        }
    }
    // OR every column in the footprint: a single remaining post blocks passage.
    fn project(&self, x: usize, z: usize) -> u32 {
        let mut bits = 0;
        for wx in X + 4 * x..X + 4 * x + 4 {
            if !(LEFT..=RIGHT).contains(&wx) {
                continue;
            }
            for wz in Z + 4 * z..Z + 4 * z + 4 {
                for y in 0..HEIGHT {
                    if let Some(i) =
                        cell(&self.battle.scene.index, [wx as i32, y as i32, wz as i32])
                        && self.battle.scene.data[i] != 0
                    {
                        bits |= 1 << y;
                    }
                }
            }
        }
        bits
    }
    pub(crate) fn commit(&mut self, order: Order) -> u32 {
        self.deltas.clear();
        let b = &mut self.battle;
        b.dirty.clear();
        let removed = match order {
            Order::Idle => return 0,
            Order::Breach => b.carve([LEFT as i32, 9, Self::centre(self.mouth)]),
            Order::Widen => Self::open_wide(b, self.mouth),
            Order::SealMain => {
                Self::seal(b, self.mouth);
                0
            }
            Order::SealBoth => {
                Self::seal(b, self.mouth);
                Self::seal(b, BACK);
                0
            }
            Order::Reopen => Self::open_wide(b, BACK),
        };
        if b.dirty.is_empty() {
            return removed;
        }
        b.finish();
        self.version += 1;
        self.affected.clear();
        for &page in &b.dirty {
            self.page_hashes[page] = digest(&b.scene.data[page * 4096..(page + 1) * 4096]);
            let [x, _, z] = self.page_origins[page];
            for wz in (z.max(Z)..(z + 16).min(Z + DEPTH * 4)).step_by(4) {
                for wx in (x.max(X)..(x + 16).min(X + WIDTH * 4)).step_by(4) {
                    self.affected.push((wz - Z) / 4 * WIDTH + (wx - X) / 4);
                }
            }
        }
        self.world_hash = digest(&(self.mouth, &self.page_origins, &self.page_hashes));
        self.affected.sort_unstable();
        self.affected.dedup();
        for &id in &self.affected {
            let (x, z) = (id % WIDTH, id / WIDTH);
            let next = self.project(x, z);
            if self.columns[id] != next {
                self.columns[id] = next;
                self.deltas.push((x, z, next));
            }
        }
        removed
    }
    /// Independent full byte/mask/column checks, outside the measured loop.
    pub fn valid(&self) -> bool {
        self.battle.valid_masks()
            && self
                .battle
                .scene
                .data
                .as_chunks::<4096>()
                .0
                .iter()
                .map(|p| digest(p.as_slice()))
                .eq(self.page_hashes.iter().copied())
            && self.world_hash == digest(&(self.mouth, &self.page_origins, &self.page_hashes))
            && (0..AREA).all(|i| self.columns[i] == self.project(i % WIDTH, i / WIDTH))
    }
}
impl Corridor {
    /// Independent final audit with the general voxel traversal.
    pub(crate) fn clear_full(&self, a: [i32; 3], b: [i32; 3]) -> bool {
        first(self.scene(), a, b).is_none()
    }
    /// Exact integer visibility for this fixture only. Skip the two empty
    /// half-spaces analytically, then visit every cell in the wall slab.
    pub fn clear(&self, mut a: [i32; 3], mut b: [i32; 3]) -> bool {
        if [a, b]
            .iter()
            .any(|p| (0..3).any(|i| !(0..EXT[i]).contains(&p[i])))
        {
            return false;
        }
        if a[0] > b[0] {
            std::mem::swap(&mut a, &mut b);
        }
        if b[0] < LEFT as i32 || a[0] > RIGHT as i32 {
            return true;
        }
        if a[0] == b[0] {
            return first(self.scene(), a, b).is_none();
        }
        let diff = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let step = diff.map(i32::signum);
        let span = diff.map(i32::abs);
        let mut next = [1; 3];
        if a[0] < LEFT as i32 {
            // Number of half-grid crossings at or before slab entry.
            let n = 2 * (LEFT as i32 - a[0]) - 1;
            for k in 0..3 {
                let count = (n * span[k] + span[0]) / (2 * span[0]);
                a[k] += step[k] * count;
                next[k] += 2 * count;
            }
        }
        while a[0] <= RIGHT as i32 {
            if let Some(i) = cell(&self.battle.scene.index, a)
                && self.battle.scene.data[i] != 0
            {
                return false;
            }
            if a == b {
                break;
            }
            let mut axis = 0;
            for k in 1..3 {
                if next[k] * span[axis] < next[axis] * span[k] {
                    axis = k;
                }
            }
            let num = next[axis];
            for k in 0..3 {
                if next[k] * span[axis] == num * span[k] {
                    a[k] += step[k];
                    next[k] += 2;
                }
            }
        }
        true
    }
    /// Exact length in half-metre steps across the flat kilometre, or None.
    /// Only this two-column barrier can obstruct the Manhattan shortest path.
    /// A crossing must clear both sides at the same row with the given radius.
    pub fn crossing_steps(&self, vehicle: bool) -> Option<usize> {
        let radius = if vehicle { 3 } else { 1 };
        let approach = Z / 4 + 25;
        (radius..DEPTH - radius)
            .filter(|&z| {
                (z - radius..=z + radius)
                    .all(|j| self.columns[j * WIDTH + 99] | self.columns[j * WIDTH + 100] == 0)
            })
            .map(|z| 1999 - 2 * radius + 2 * (Z / 4 + z).abs_diff(approach))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fresh() -> Corridor {
        Corridor::new(
            11,
            Arc::new(ThreadPoolBuilder::new().num_threads(2).build().unwrap()),
        )
    }
    #[test]
    fn clipping_matches_full_voxel_walk() {
        let mut c = fresh();
        for op in [
            Order::Idle,
            Order::Breach,
            Order::Widen,
            Order::SealMain,
            Order::SealBoth,
            Order::Reopen,
        ] {
            c.commit(op);
            for i in 0..220 {
                let z = Corridor::centre(if i % 2 == 0 { c.mouth } else { BACK });
                let a = [if i % 3 == 0 { 3999 } else { i * 17 }, i % 27, z - i % 38];
                let b = [
                    if i % 5 == 0 { 3999 } else { 7999 - i * 11 },
                    (i * 7) % 32,
                    z + i % 38,
                ];
                let expected = first(c.scene(), a, b).is_none();
                assert_eq!(c.clear(a, b), expected, "{op:?} {i}");
                assert_eq!(c.clear(b, a), expected);
            }
            assert!(c.valid());
        }
    }
    #[test]
    fn columns_are_projected_from_real_edits() {
        let mut c = fresh();
        let start = c.hash();
        let z = Corridor::centre(c.mouth);
        let ray = |c: &Corridor| c.clear([0, 13, z], [7999, 13, z]);
        assert!(!ray(&c));
        assert!(!c.clear([-1, 0, z], [7999, 0, z]));
        assert!(c.commit(Order::Breach) > 0);
        assert!(ray(&c));
        let short = c.crossing_steps(false).unwrap();
        let long = c.crossing_steps(true).unwrap();
        assert!(long > short);
        assert!(c.commit(Order::Widen) > 0);
        assert!(c.crossing_steps(true).unwrap() < long);
        c.commit(Order::SealMain);
        assert!(!ray(&c));
        assert_eq!(c.hash(), start);
        c.commit(Order::SealBoth);
        assert_eq!(c.crossing_steps(false), None);
        assert_eq!(c.crossing_steps(true), None);
        assert!(c.commit(Order::Reopen) > 0);
        assert_eq!(c.hash(), start);
        assert_eq!(c.version(), 5);
        assert!(c.valid());
    }
}
