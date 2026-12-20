//! Conservative occupancy. One u128 holds the 128 vertical 4³ samples
//! in a 0.5 m column. Higher levels reduce at most 16 adjacent 8³ words,
//! so a 32³ query need not replicate a halo across 200-voxel boundaries.
use super::*;
use crate::map::{
    TERRAIN_HEIGHT,
    bricks::{MASK, UNIFORM},
};

const HALF: usize = N / 2;

#[derive(Default)]
pub(super) struct Occupancy {
    fine: Vec<u128>,
    coarse: Vec<u64>,
    hash: u64,
}

fn reduce(page: &[u8; 4096]) -> [u8; 16] {
    let mut masks = [0; 16];
    for (layer, slab) in page.as_chunks::<1024>().0.iter().enumerate() {
        for (index, cell) in masks.iter_mut().enumerate() {
            let off = index % 4 * 4 + index / 4 * 64;
            if (0..4).any(|y| {
                (0..4).any(|z| {
                    let p = off + y * 256 + z * 16;
                    slab[p..p + 4] != [0; 4]
                })
            }) {
                *cell |= 1 << layer;
            }
        }
    }
    masks
}

// Terrain sheets and bedrock are often shared. This small cache lives only
// during one projection, since the same slot can be rewritten next tick.
pub(super) struct Builder {
    cols: Vec<u128>,
    cache: [(u32, [u8; 16]); 8],
}
impl Builder {
    pub(super) fn new() -> Self {
        Self {
            cols: vec![0; AREA],
            cache: [(0, [0; 16]); 8],
        }
    }

    pub(super) fn stack(&mut self, origin: [i32; 2], pages: &[u32], dense: &[[u8; 4096]]) {
        let [x, z] = origin.map(|v| (v - HALO as i32) / STEP as i32);
        let outside = |v: i32| v <= -4 || v >= N as i32;
        if outside(x) || outside(z) {
            return;
        }
        let mut masks = [0u128; 16];
        for (by, &word) in pages.iter().enumerate() {
            if word == 0 {
                continue;
            }
            let nibbles = if word & UNIFORM != 0 {
                [15; 16]
            } else {
                let slot = (word & MASK) as usize;
                let entry = &mut self.cache[slot % 8];
                if entry.0 != word {
                    *entry = (word, reduce(&dense[slot]));
                }
                entry.1
            };
            for (mask, nibble) in masks.iter_mut().zip(nibbles) {
                *mask |= u128::from(nibble) << (4 * by);
            }
        }
        for (i, mask) in masks.into_iter().enumerate() {
            let cx = (x + i as i32 % 4) as usize;
            let cz = (z + i as i32 / 4) as usize;
            if cx < N && cz < N {
                self.cols[cx + cz * N] = mask;
            }
        }
    }

    pub(super) fn finish(mut self) -> Occupancy {
        let mut h = FxHasher::default();
        self.cols.hash(&mut h);
        let flat = self.cols.iter().all(|&v| v == self.cols[0]);
        let count = if flat { 1 } else { HALF * HALF };
        let mut coarse = Vec::with_capacity(count);
        for i in 0..count {
            let j = (i % HALF + i / HALF * N) * 2;
            let bits = self.cols[j] | self.cols[j + 1] | self.cols[j + N] | self.cols[j + N + 1];
            let mut word = 0;
            for y in 0..64 {
                word |= u64::from((bits >> (2 * y)) & 3 != 0) << y;
            }
            coarse.push(word);
        }
        if flat {
            self.cols = vec![self.cols[0]];
        }
        Occupancy {
            fine: self.cols,
            coarse,
            hash: h.finish(),
        }
    }
}
impl Occupancy {
    pub(super) fn digest(&self, id: usize) -> u64 {
        let mut h = FxHasher::default();
        (id, self.hash).hash(&mut h);
        h.finish()
    }
    fn column<T: Copy>(words: &[T], index: usize) -> Option<T> {
        words.get(if words.len() == 1 { 0 } else { index }).copied()
    }
}

impl Navigation {
    /// Hash of published occupancy only. No tick or pending work included.
    pub fn occupancy_hash(&self) -> u64 {
        self.occupancy_digest
    }

    /// True if any solid voxel shares this aligned 4, 8, 16 or 32 voxel
    /// cube (level 0..=3). Unknown outside the map or across pending sectors.
    pub fn occupied(&self, [x, y, z]: [u32; 3], level: u8) -> Option<bool> {
        let side = self.width as u32 * CLUSTER_SIZE;
        if x >= side || z >= side || y >= TERRAIN_HEIGHT || level > 3 {
            return None;
        }
        let edge = STEP << level;
        let x0 = x / edge * edge;
        let z0 = z / edge * edge;
        let mut solid = false;
        for vz in (z0..(z0 + edge).min(side)).step_by(8) {
            for vx in (x0..(x0 + edge).min(side)).step_by(8) {
                let a = self.at((vx / STEP) as usize, (vz / STEP) as usize);
                if self.dirty.queued[a.sector] {
                    return None;
                }
                let mask = &self.sectors[a.sector].occupancy;
                if level == 0 {
                    return Some(
                        Occupancy::column(&mask.fine, a.index)? & (1u128 << (y / STEP)) != 0,
                    );
                }
                let i = a.index % N / 2 + a.index / N / 2 * HALF;
                let bits = Occupancy::column(&mask.coarse, i)?;
                let group = ((1u64 << (edge / 8)) - 1) << (y / edge * (edge / 8));
                solid |= bits & group != 0;
            }
        }
        Some(solid)
    }
}
