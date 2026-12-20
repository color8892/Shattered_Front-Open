//! M0-07. One mutable urban scene shared by damage, navigation, sight and uploads.
use super::*;
use corridor::{Column, DEPTH, WIDTH};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};

const X: usize = 3600;
const Z: usize = 3800;
const END_X: usize = X + WIDTH * 4;
const END_Z: usize = Z + DEPTH * 4;
const LEFT: usize = 3999;
const RIGHT: usize = 4000;
const MAIN: usize = 25;
const ROUND: u32 = 5400;

fn digest(value: impl Hash) -> u64 {
    let mut h = FxHasher::default();
    value.hash(&mut h);
    h.finish()
}

fn page(data: &[u8], id: usize) -> &[u8] {
    &data[id * 4096..(id + 1) * 4096]
}

fn layout(seed: u32) -> Scene {
    let mut scene = Scene::make(true, seed as usize);
    // Keep the original dense page IDs, including pages that become empty.
    // The Z boundaries run through bricks. Preserve both outside half-bricks.
    for (key, &id) in scene.index.iter().enumerate() {
        let x = key % 500 * 16;
        let z = key / 500 % 500 * 16;
        if id == 0 || !(X..END_X).contains(&x) || z >= END_Z || z + 16 <= Z {
            continue;
        }
        let start = (id as usize - 1) * 4096;
        for y in 0..16 {
            let layer = start + y * 256;
            scene.data[layer + Z.saturating_sub(z) * 16..layer + (END_Z - z).min(16) * 16].fill(0);
        }
    }
    for z in Z..END_Z {
        for x in LEFT..=RIGHT {
            for y in 0..24 {
                if !(22..=29).contains(&((z - Z) / 4)) || !(7..=14).contains(&y) {
                    scene.set(x, y, z, 5);
                }
            }
        }
    }
    scene
}

// 40 outer buildings have a full blast-radius margin from the window.
// 252 hits per round, cycling through up to seven different faces/slots
// per building. Step 17 is coprime with 40.
fn impact(seed: u32, round: u32, id: u32) -> [i32; 3] {
    let k = (seed % 40 + round * 7 + id * 17) % 40;
    let building_id = match k {
        0..=15 => k,
        16..=31 => 48 + (k - 16),
        _ => 16 + (k - 32) / 2 * 8 + k % 2 * 7,
    };
    let [x, z] = building(building_id);
    let slot = id / 40;
    let shift = (slot % 3) as i32 * 32 + 16;
    match slot / 3 {
        0 => [x + shift, 16, z],
        1 => [x + shift, 16, z + 79],
        _ => [x, 16, z + 40],
    }
}

/// Stable page table and preallocated restore data for repeated 180 s rounds.
pub struct Urban {
    battle: Battle,
    original: Vec<u8>,
    pristine_masks: Vec<u64>,
    pristine_hashes: Vec<u64>,
    hashes: Vec<u64>,
    table_hash: u64,
    world_hash: u64,
    changed: Vec<bool>,
    columns: Vec<u32>,
    deltas: Vec<Column>,
    version: u64,
    shots: usize,
    hits: u64,
}

impl Urban {
    /// Start with a closed barrier in a cleared 100 m by 50 m navigation window.
    pub fn new(seed: u32, pool: Arc<ThreadPool>) -> Self {
        let battle = Battle::from_scene(seed, pool, false, layout(seed));
        let hashes: Vec<_> = battle
            .scene
            .data
            .as_chunks::<4096>()
            .0
            .iter()
            .enumerate()
            .map(|(i, bytes)| digest((i, bytes.as_slice())))
            .collect();
        let table_hash = digest(&battle.scene.index);
        let world_hash = hashes.iter().fold(table_hash, |h, &v| h ^ v);
        let mut world = Self {
            original: battle.scene.data.clone(),
            pristine_masks: battle.occupancy.clone(),
            pristine_hashes: hashes.clone(),
            changed: vec![false; hashes.len()],
            columns: vec![0; WIDTH * DEPTH],
            deltas: Vec::with_capacity(2 * DEPTH),
            battle,
            hashes,
            table_hash,
            world_hash,
            version: 0,
            shots: 0,
            hits: 0,
        };
        world.project_wall();
        world.deltas.clear();
        world
    }

    /// Immutable full-resolution scene in the same coordinates as corridor::feet.
    pub fn scene(&self) -> &Scene {
        self.battle.scene()
    }
    /// Sorted unique zero-based dense page IDs modified in the last step.
    pub fn dirty(&self) -> &[usize] {
        self.battle.dirty()
    }
    /// Navigation columns in row-major order.
    pub fn columns(&self) -> &[u32] {
        &self.columns
    }
    /// Changed columns only, in row-major order.
    pub fn deltas(&self) -> &[Column] {
        &self.deltas
    }
    /// Incremented once per nonempty terrain commit, including round restoration.
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Full-resolution pre-impact DDA probes actually issued this step.
    pub fn shots(&self) -> usize {
        self.shots
    }
    /// Replay digest including indexed page content, command progress and ordered probe hits.
    pub fn hash(&self) -> u64 {
        digest((
            self.world_hash,
            self.battle.seed,
            self.battle.tick,
            self.version,
            self.shots,
            self.hits,
        ))
    }

    fn project_wall(&mut self) {
        // Only the two centre columns may contain voxels. Clips through all
        // four lateral samples and every vertical bit, even at a breach rim.
        for z in 0..DEPTH {
            for wx in LEFT..=RIGHT {
                let x = (wx - X) / 4;
                let mut bits = 0u32;
                for y in 0..32 {
                    if (0..4).any(|k| {
                        cell(
                            &self.battle.scene.index,
                            [wx as i32, y, (Z + z * 4 + k) as i32],
                        )
                        .is_some_and(|i| self.battle.scene.data[i] != 0)
                    }) {
                        bits |= 1 << y;
                    }
                }
                let col = &mut self.columns[z * WIDTH + x];
                if *col != bits {
                    *col = bits;
                    self.deltas.push((x, z, bits));
                }
            }
        }
    }

    fn finish(&mut self) {
        self.battle.finish();
        for &i in &self.battle.dirty {
            let bytes = page(&self.battle.scene.data, i);
            let next = digest((i, bytes));
            self.world_hash ^= self.hashes[i] ^ next;
            self.hashes[i] = next;
            self.changed[i] = bytes != page(&self.original, i);
        }
    }

    fn restore(&mut self) {
        let b = &mut self.battle;
        for (i, changed) in self.changed.iter_mut().enumerate() {
            if !*changed {
                continue;
            }
            *changed = false;
            b.scene.data[i * 4096..(i + 1) * 4096].copy_from_slice(page(&self.original, i));
            b.occupancy[i] = self.pristine_masks[i];
            self.world_hash ^= self.hashes[i] ^ self.pristine_hashes[i];
            self.hashes[i] = self.pristine_hashes[i];
            b.dirty.push(i);
        }
    }

    /// Restart after warm-up only. In-play round boundaries instead publish all restored pages.
    pub fn reset(&mut self) {
        self.battle.dirty.clear();
        self.restore();
        self.battle.dirty.clear();
        self.battle.tick = 0;
        self.version = 0;
        self.shots = 0;
        self.hits = 0;
        self.deltas.clear();
        self.project_wall();
        self.deltas.clear();
    }

    fn open(&mut self) -> u32 {
        let mut removed = 0;
        for row in [MAIN, corridor::BACK] {
            for offset in [-12, 0, 12] {
                removed += self
                    .battle
                    .carve([LEFT as i32, 11, (Z + row * 4 + 1) as i32 + offset]);
            }
        }
        removed
    }

    // A stationary vehicle barrier proxy occupying the main opening only.
    // This rectangle lies entirely inside the preceding three blast spheres.
    fn obstacle(&mut self, blocked: bool) -> u32 {
        let b = &mut self.battle;
        let mut removed = 0;
        for z in Z + (MAIN - 5) * 4..Z + (MAIN + 6) * 4 {
            for x in LEFT..=RIGHT {
                for y in 0..16 {
                    let p = [x as i32, y, z as i32];
                    if !blocked {
                        removed += b.clear(p);
                    } else if let Some(i) = cell(&b.scene.index, p) {
                        b.scene.data[i] = 5;
                        if !b.pending[i >> 12] {
                            b.pending[i >> 12] = true;
                            b.dirty.push(i >> 12);
                        }
                    }
                }
            }
        }
        removed
    }

    /// Apply one consecutive tick. Returns removed voxel count, including obstacle removal.
    pub fn step(&mut self, tick: u32) -> Result<u32, &'static str> {
        if self.battle.tick.checked_add(1) != Some(tick) {
            return Err("nonconsecutive urban tick");
        }
        self.battle.tick = tick;
        self.battle.dirty.clear();
        self.deltas.clear();
        self.shots = 0;
        self.hits = 0;
        let t = (tick - 1) % ROUND + 1;
        let round = (tick - 1) / ROUND;
        let mut removed = 0;
        // First impact IDs for the four firing intervals. Probe before any
        // wall or outer-city changes; the ordered commits share one revision.
        let firing = match t {
            901..=1800 => Some((Load::Normal, 900, 0)),
            1801..=2700 => Some((Load::Dense, 1800, 30)),
            2701..=3600 => Some((Load::Spike, 2700, 150)),
            3601..=4500 => Some((Load::Normal, 3600, 222)),
            _ => None,
        };
        if let Some((load, start, base)) = firing {
            let (n, period, events) = load.params();
            self.shots = n;
            self.hits = self.battle.probe(t + round * 7, true, n);
            if t.is_multiple_of(period) {
                let first = base + ((t - start) / period - 1) * events as u32;
                for id in first..first + events as u32 {
                    let centre = impact(self.battle.seed, round, id);
                    removed += self.battle.carve(centre);
                }
            }
            removed += match t {
                1801 => self.open(),
                2701 => self.obstacle(true),
                3601 => self.obstacle(false),
                _ => 0,
            };
            if !self.battle.dirty.is_empty() {
                self.finish();
            }
        } else if t == 1 && round > 0 {
            self.restore();
        }
        if !self.battle.dirty.is_empty() {
            self.version += 1;
            if matches!(t, 1 | 1801 | 2701 | 3601) {
                self.project_wall();
            }
        }
        Ok(removed)
    }

    /// Recompute the entire page and column cache outside the measured loop.
    pub fn valid(&self) -> bool {
        let scene = self.scene();
        if !self.battle.valid_masks()
            || self.table_hash != digest(&scene.index)
            || self.battle.pending.iter().any(|&v| v)
            || self.hashes.len() != self.battle.occupancy.len()
        {
            return false;
        }
        let mut world = self.table_hash;
        for (i, &cached) in self.hashes.iter().enumerate() {
            let bytes = page(&scene.data, i);
            let original = page(&self.original, i);
            let h = digest((i, bytes));
            if h != cached
                || self.changed[i] != (bytes != original)
                || digest((i, original)) != self.pristine_hashes[i]
                || mask(original) != self.pristine_masks[i]
            {
                return false;
            }
            world ^= h;
        }
        if world != self.world_hash {
            return false;
        }
        // Independent 4 x 4 projection and full-height check of the empty
        // half-spaces used by clear(). This also checks partially cut pages.
        let mut projected = vec![0u32; WIDTH * DEPTH];
        for (key, &id) in scene.index.iter().enumerate() {
            let x = key % 500 * 16;
            let z = key / 500 % 500 * 16;
            if id == 0 || !(X..END_X).contains(&x) || z >= END_Z || z + 16 <= Z {
                continue;
            }
            for (i, &v) in page(&scene.data, id as usize - 1).iter().enumerate() {
                if v == 0 {
                    continue;
                }
                let wz = z + i / 16 % 16;
                if !(Z..END_Z).contains(&wz) {
                    continue;
                }
                let wx = x + i % 16;
                let y = key / 250000 * 16 + i / 256;
                if !(LEFT..=RIGHT).contains(&wx) || y >= 32 {
                    return false;
                }
                projected[(wz - Z) / 4 * WIDTH + (wx - X) / 4] |= 1 << y;
            }
        }
        self.columns == projected
    }
}

fn in_world(p: [i32; 3]) -> bool {
    (0..3).all(|i| (0..EXT[i]).contains(&p[i]))
}

impl Urban {
    /// Exact unclipped cell-centre DDA for verification and outside-window rays.
    pub fn clear_full(&self, a: [i32; 3], b: [i32; 3]) -> bool {
        in_world(a) && in_world(b) && first(self.scene(), a, b).is_none()
    }

    /// Only segments entirely within the cleared convex window can skip
    /// straight to the two wall planes. Preserve original tied crossings.
    pub fn clear(&self, mut a: [i32; 3], mut b: [i32; 3]) -> bool {
        if [a, b].iter().any(|p| {
            !(X as i32..END_X as i32).contains(&p[0]) || !(Z as i32..END_Z as i32).contains(&p[2])
        }) {
            return self.clear_full(a, b);
        }
        if !in_world(a) || !in_world(b) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use corridor::feet;

    fn pool(n: usize) -> Arc<ThreadPool> {
        Arc::new(ThreadPoolBuilder::new().num_threads(n).build().unwrap())
    }

    fn check_rays(world: &Urban) {
        for z in [0, 19, 20, 21, 22, 25, 29, 30, 31, 75, 99] {
            for y in [0, 6, 7, 13, 14, 15, 23, 24] {
                let mut a = feet(5, z);
                let mut b = feet(194, z);
                a[1] = y;
                b[1] = y;
                for dest in [
                    b,
                    [b[0], 3, b[2] - 1],
                    [4001, y + 2, a[2] + 5],
                    [4000, y, a[2]],
                    [3999, y, a[2]],
                ] {
                    for (p, q) in [(a, dest), (dest, a)] {
                        assert_eq!(world.clear(p, q), world.clear_full(p, q), "{p:?} {q:?}");
                    }
                }
            }
        }
        for (a, b) in [
            ([3998, 6, 3900], [4001, 9, 3903]),
            ([3999, 12, 3901], [3999, 18, 3901]),
            ([4000, 7, 3900], [4000, 7, 3900]),
            ([3300, 13, 3408], [3500, 13, 3408]),
            ([-1, 0, 0], [0, 0, 0]),
        ] {
            assert_eq!(world.clear(a, b), world.clear_full(a, b));
        }
    }

    #[test]
    fn gate_damage_obstacle_and_round_restore_share_the_same_pages() {
        let mut w = Urban::new(29, pool(2));
        let before = w.hash();
        let index = w.scene().index().to_vec();
        let mut columns = w.columns().to_vec();
        let visible = |w: &Urban, row, y| {
            let mut a = feet(5, row);
            let mut b = feet(194, row);
            a[1] = y;
            b[1] = y;
            w.clear(a, b)
        };
        assert!(w.valid() && visible(&w, MAIN, 13) && !visible(&w, MAIN, 6));
        assert_ne!(columns[MAIN * WIDTH + 99], 0);
        assert!(w.step(2).is_err());
        assert_eq!(before, w.hash());
        check_rays(&w);
        // Jump over ordinary frames to isolate the exact change boundaries.
        for (tick, shots, changed) in [
            (900, 0, false),
            (901, 32, false),
            (930, 32, true),
            (1801, 128, true),
            (1830, 128, true),
            (2701, 256, true),
            (2850, 256, true),
            (3601, 32, true),
            (4501, 0, false),
            (5400, 0, false),
            (5401, 0, true),
        ] {
            w.battle.tick = tick - 1;
            let version = w.version();
            let prior = w.hashes.clone();
            let count = w.step(tick).unwrap();
            assert_eq!(w.shots(), shots);
            assert_eq!(w.version(), version + u64::from(changed));
            assert_eq!(count > 0, changed && !matches!(tick, 2701 | 5401));
            assert!(
                w.dirty()
                    .iter()
                    .copied()
                    .eq((0..prior.len()).filter(|&i| prior[i] != w.hashes[i]))
            );
            for &(x, z, v) in w.deltas() {
                assert_ne!(columns[z * WIDTH + x], v);
                columns[z * WIDTH + x] = v;
            }
            assert_eq!(w.columns(), columns);
            assert_eq!(w.scene().index(), index);
            let open = matches!(tick,1801..=2700|3601..=5400);
            assert_eq!(columns[MAIN * WIDTH + 99] == 0, open);
            assert_eq!(visible(&w, MAIN, 13), !(2701..=3600).contains(&tick));
            assert_eq!(
                visible(&w, corridor::BACK, 13),
                (1801..=5400).contains(&tick)
            );
            check_rays(&w);
        }
        assert_eq!(w.original, w.scene().bytes());
        assert!(w.valid());
        w.battle.tick = 7200;
        w.step(7201).unwrap();
        w.reset();
        assert_eq!(w.hash(), before);
        assert!(w.valid() && w.dirty().is_empty() && w.deltas().is_empty());
        w.columns[0] ^= 1;
        assert!(!w.valid());
    }

    #[test]
    fn city_probes_and_impacts_are_independent_of_worker_count() {
        let mut a = Urban::new(11, pool(1));
        let mut b = Urban::new(11, pool(8));
        for tick in [930, 1801, 1830, 2701, 2850, 3601, 3630, 5401] {
            a.battle.tick = tick - 1;
            b.battle.tick = tick - 1;
            assert_eq!(a.step(tick), b.step(tick));
            assert_eq!(a.hash(), b.hash());
            assert_eq!(a.dirty(), b.dirty());
            if a.shots() != 0 {
                assert_ne!(a.hits, 0);
            }
        }
        for round in 0..15 {
            let mut points = std::collections::BTreeSet::new();
            for id in 0..252 {
                let p = impact(11, round, id);
                assert!(points.insert(p));
                assert!(first(a.scene(), p, p).is_some());
                let [x, _, z] = p.map(|v| v as usize);
                assert!(x + 16 < X || x >= END_X + 16 || z + 16 < Z || z >= END_Z + 16);
            }
        }
    }
}
