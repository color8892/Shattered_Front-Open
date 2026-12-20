//! Sparse, fixed-step combustion. Read neighbours concurrently, commit by voxel key.
use super::{AssetSet, Demolition, Edit, Grid, MaterialTable, ThreadPool};
use crate::map::{HEIGHT, SIDE};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
};

type Point = [u32; 3];
const LIMIT: usize = 1024;
const STEP: u8 = 6;
const FUEL: u16 = 10;

#[derive(Clone, Copy, Hash)]
struct Cell {
    material: u8,
    remaining: u16,
}

#[derive(Default, Hash)]
pub(super) struct Fire {
    phase: u8,
    burning: BTreeMap<Point, Cell>,
    // Heat on unlit neighbours, valid only for continuous exposure to the same material.
    warm: BTreeMap<Point, (u8, u16)>,
}

fn valid([x, y, z]: Point) -> bool {
    x < SIDE && y > 0 && y < HEIGHT && z < SIDE
}
fn adjacent(mut p: Point, k: usize, d: i32) -> Option<Point> {
    let axis = k / 2;
    p[axis] = p[axis].checked_add_signed(if !k.is_multiple_of(2) { d } else { -d })?;
    valid(p).then_some(p)
}
fn fuel(table: &MaterialTable, m: u8) -> bool {
    table.is_destructible(m) && table[m].can_ignite() && table[m].fuel > 0
}

impl Demolition {
    /// Explicit ignition for scripted demonstrations. Does not change an existing flame.
    pub fn ignite(&mut self, p: Point) -> bool {
        self.fire
            .ignite(p, &self.storage, &self.assets.material_palette)
    }
    pub fn fires(&self) -> impl Iterator<Item = Point> + '_ {
        self.fire
            .burning
            .iter()
            .filter_map(|(&p, c)| (self.storage.material(p) == c.material).then_some(p))
    }
    pub fn fire_hash(&self) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        self.fire.hash(&mut h);
        h.finish()
    }
}
impl Fire {
    pub(super) fn active(&self) -> bool {
        !self.burning.is_empty()
    }
    fn ignite(&mut self, p: Point, world: &impl Grid, table: &MaterialTable) -> bool {
        if !valid(p) || self.burning.len() >= LIMIT || self.burning.contains_key(&p) {
            return false;
        }
        let material = world.material(p);
        if !fuel(table, material) {
            return false;
        }
        self.warm.remove(&p);
        self.burning.insert(
            p,
            Cell {
                material,
                remaining: table[material].fuel,
            },
        );
        true
    }
    /// Probe the surviving shell, up to two scorched layers beyond the blast.
    pub(super) fn spark(
        &mut self,
        edits: &[Edit],
        world: &impl Grid,
        table: &MaterialTable,
        grams: u32,
    ) {
        if self.burning.len() >= LIMIT || edits.is_empty() {
            return;
        }
        let mut budget = 8;
        let temp = 200 + grams.min(600);
        let stride = edits.len().div_ceil(96);
        for e in edits.iter().step_by(stride) {
            for k in [3, 1, 5, 4, 0, 2] {
                for d in 1..=3 {
                    let Some(q) = adjacent(e.voxel, k, d) else {
                        break;
                    };
                    let m = world.material(q);
                    if m == 0 {
                        break;
                    }
                    if u32::from(table[m].ignition_temp) <= temp && self.ignite(q, world, table) {
                        budget -= 1;
                        if budget == 0 {
                            return;
                        }
                        break;
                    }
                    // Only pass through the charred veneer left by the blast.
                    if !fuel(table, e.before) || table[e.before].scorched_variant != m {
                        break;
                    }
                }
            }
        }
    }
    pub(super) fn advance(
        &mut self,
        world: &impl Grid,
        table: &MaterialTable,
        pool: &ThreadPool,
    ) -> Vec<Edit> {
        // Called once per active battle step, including when the fire set is empty.
        self.phase = (self.phase + 1) % STEP;
        if self.phase != 1 || !self.active() {
            return Vec::new();
        }
        self.burning.retain(|&p, c| world.material(p) == c.material);
        // Weights: -X, +X (wind), down, up (buoyancy), -Z, +Z.
        let weights = [2, 6, 1, 8, 4, 4];
        let radiate = |(&p, c): (&Point, &Cell)| {
            let heat = table[c.material].heat_output;
            std::array::from_fn::<_, 6, _>(|k| {
                let q = adjacent(p, k, 1)?;
                if self.burning.contains_key(&q) {
                    return None;
                }
                let m = world.material(q);
                fuel(table, m).then_some((q, m, heat * weights[k] / 4))
            })
        };
        let rays: Vec<_> = if self.burning.len() >= 128 {
            pool.install(|| self.burning.par_iter().map(radiate).collect())
        } else {
            self.burning.iter().map(radiate).collect()
        };
        let mut next = BTreeMap::new();
        for (q, m, heat) in rays.into_iter().flatten().flatten() {
            let entry = next.entry(q).or_insert_with(|| {
                self.warm
                    .get(&q)
                    .copied()
                    .filter(|v| v.0 == m)
                    .unwrap_or((m, 0))
            });
            entry.1 = entry.1.saturating_add(heat);
        }
        // When full, cool the weakest exposed edge cells first. Key order breaks ties.
        let mut edge = Vec::new();
        if self.burning.len() >= LIMIT {
            for (&p, c) in &self.burning {
                if (0..6).any(|k| adjacent(p, k, 1).is_none_or(|q| !self.burning.contains_key(&q)))
                {
                    edge.push((table[c.material].heat_output, c.remaining, p));
                }
            }
            edge.sort_unstable();
            for (_, _, p) in edge.into_iter().take(LIMIT / 32) {
                self.burning.remove(&p);
            }
        }
        let mut edits = Vec::new();
        self.burning.retain(|&voxel, c| {
            c.remaining = c.remaining.saturating_sub(FUEL);
            if c.remaining != 0 {
                return true;
            }
            // Keep ground cover and roads solid. Wood, fittings and stores burn through.
            let before = c.material;
            let after = if matches!(before,24..=31|34..=37) {
                table[before].scorched_variant
            } else {
                0
            };
            edits.push(Edit {
                voxel,
                before,
                after,
            });
            false
        });
        next.retain(|&q, &mut (m, heat)| {
            if heat < table[m].ignition_temp {
                return true;
            }
            self.ignite(q, world, table);
            false
        });
        if self.active() {
            self.warm = next;
        } else {
            self.warm.clear();
        }
        edits
    }
}

/// A three-dimensional timber truss with a concrete base. The same 8x8x4
/// workload exercises the parallel branch even on a one-worker pool.
pub fn verify(pool: &ThreadPool, assets: &AssetSet) -> Result<u64, &'static str> {
    struct Fixture(BTreeMap<Point, u8>);
    impl Grid for Fixture {
        fn material(&self, p: Point) -> u8 {
            self.0.get(&p).copied().unwrap_or(0)
        }
    }
    let table = &assets.material_palette;
    let mut f = Fire::default();
    let origin = [4, 4, 4];
    let mut cross = Fixture(BTreeMap::from([(origin, 60)]));
    for k in 0..6 {
        cross
            .0
            .insert(adjacent(origin, k, 1).ok_or("missing neighbour")?, 60);
    }
    // Light between updates. The first burn must be tick 7, never coincident with smoke.
    let mut delayed = Fire::default();
    for _ in 0..3 {
        let _ = delayed.advance(&cross, table, pool);
    }
    if !delayed.ignite(origin, &cross, table) {
        return Err("delayed ignition");
    }
    let initial = delayed.burning[&origin].remaining;
    for t in 4..=13 {
        let _ = delayed.advance(&cross, table, pool);
        let expected = initial - FUEL * ((t - 1) / 6);
        if delayed.burning[&origin].remaining != expected {
            return Err("fire and smoke phase");
        }
    }
    if !f.ignite(origin, &cross, table) || f.ignite(origin, &cross, table) {
        return Err("bad ignition");
    }
    for _ in 0..STEP {
        let _ = f.advance(&cross, table, pool);
    }
    if f.burning.len() != 2 || !f.burning.contains_key(&[4, 5, 4]) {
        return Err("buoyancy");
    }
    for _ in 0..STEP {
        let _ = f.advance(&cross, table, pool);
    }
    if !f.burning.contains_key(&[5, 4, 4]) || f.burning.contains_key(&[3, 4, 4]) {
        return Err("wind bias");
    }
    f = Fire::default();
    let mut grid = Fixture(BTreeMap::new());
    for x in 1..=8 {
        for z in 1..=8 {
            grid.0.insert([x, 1, z], 38);
            for y in 2..=5 {
                grid.0.insert([x, y, z], 60);
            }
        }
    }
    if f.ignite([1, 1, 1], &grid, table) || f.ignite([u32::MAX, 0, 0], &grid, table) {
        return Err("nonfuel ignited");
    }
    f.spark(
        &[Edit {
            voxel: [0, 2, 1],
            before: 60,
            after: 0,
        }],
        &grid,
        table,
        500,
    );
    if !f.active() {
        return Err("blast did not ignite timber");
    }
    let mut saturated = Fire::default();
    let mut sheet = Fixture(BTreeMap::new());
    for x in 1..=32 {
        for z in 1..=32 {
            let p = [x, 3, z];
            sheet.0.insert(p, 60);
            if !saturated.ignite(p, &sheet, table) {
                return Err("ignition under budget");
            }
        }
    }
    let _ = saturated.advance(&sheet, table, pool);
    if saturated.burning.len() != LIMIT - LIMIT / 32 || saturated.burning.contains_key(&[1, 3, 1]) {
        return Err("saturated flame priority");
    }
    let mut digest = rustc_hash::FxHasher::default();
    let mut removed = 0;
    let mut peak = 0;
    for _ in 0..360 {
        let changes = f.advance(&grid, table, pool);
        peak = peak.max(f.burning.len());
        f.hash(&mut digest);
        for e in changes {
            if e.before != 60 || e.after != 0 || grid.0.remove(&e.voxel) != Some(60) {
                return Err("invalid burn edit");
            }
            removed += 1;
        }
    }
    if removed != 256 || grid.0.len() != 64 || peak < 128 || f.active() {
        return Err("fire spread or extinction");
    }
    Ok(digest.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fire_spread_uses_the_same_materials_on_one_and_eight_workers() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = crate::vox_loader::load_set(&root, &[]).unwrap();
        let check = |n| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .build()
                .unwrap();
            verify(&pool, &assets).unwrap()
        };
        assert_eq!(check(1), check(8));
    }
}
