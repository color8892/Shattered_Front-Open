//! SP-01. Ground navigation uses a 0.5 m lattice, hierarchical entrances and
//! two local integration fields. The body sweep retains final collision authority.
mod graph;
mod occupancy;
mod projection;
mod route;
#[cfg(test)]
mod tests;

use crate::{
    destruction::store::Destructible,
    map::{Map, SIDE, TILE},
    movement::Mobility,
};
use graph::{Graph, Sector};
use rayon::{ThreadPool, prelude::*};
pub use route::Route;
use rustc_hash::FxHasher;
use std::{
    collections::VecDeque,
    hash::{Hash, Hasher},
    sync::Arc,
};

/// Horizontal voxel spacing of navigation sites.
pub const STEP: u32 = 4;
/// Width of one 50 × 50 sector, in voxels.
pub const CLUSTER_SIZE: u32 = STEP * N as u32;
const N: usize = 50;
const AREA: usize = N * N;
const WIDTH: usize = (SIDE / CLUSTER_SIZE) as usize;
const BUDGET: usize = 4;
const HALO: u32 = 8 * STEP + STEP / 2;
const FOOT: usize = 0;
const TRACK: usize = 1;
const AX: u8 = 1;
const AZ: u8 = 2;
const DIAGONAL: u8 = 4;
const fn class(kind: Mobility) -> usize {
    match kind {
        Mobility::Infantry => FOOT,
        Mobility::Tank => TRACK,
    }
}

/// Published ground sample. All distances use voxels. The four obstruction
/// heights are measured above the foot, in +X, +Z, −X, −Z order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub center: [f64; 2],
    pub height: u16,
    pub infantry: bool,
    pub tank: bool,
    pub cover: [u8; 4],
}

#[derive(Clone, Copy, Default, Hash)]
struct Site {
    height: u16,
    cost: [u8; 2],
    axes: u8,
    cover: [u8; 4],
    island: [u16; 2],
}
impl Site {
    fn connects(self, to: Self, kind: usize, axis: u8) -> bool {
        self.cost[kind] != 0
            && to.cost[kind] != 0
            && (kind == FOOT || self.axes & to.axes & axis != 0)
            && self.height.abs_diff(to.height) <= [3, 5][kind]
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Address {
    sector: usize,
    index: usize,
}
impl Address {
    fn xy(self, width: usize) -> [usize; 2] {
        [
            (self.sector % width) * N + self.index % N,
            (self.sector / width) * N + self.index / N,
        ]
    }
    fn center(self, width: usize) -> [f64; 2] {
        self.xy(width).map(|v| (v as f64 + 0.5) * f64::from(STEP))
    }
}

/// The immutable published sectors are shared by route, formation and cover
/// readers. Only the simulation owner refreshes terrain after the damage commit.
pub struct Navigation {
    pub(crate) paris: bool,
    pool: Arc<ThreadPool>,
    width: usize,
    sectors: Vec<Sector>,
    graph: [Graph; 2],
    version: u64,
    source: u64,
    digest: u64,
    occupancy_digest: u64,
    dirty: DirtyRegionQueue,
}

// One FIFO owns invalidation for all three fields, including collapse edits.
#[derive(Hash)]
struct DirtyRegionQueue {
    queued: Vec<bool>,
    ids: VecDeque<usize>,
}

impl Navigation {
    /// Build from the complete committed image, including any earlier damage.
    pub fn new(map: &Map, world: &Destructible) -> Self {
        let mut nav = Self::build(map.shared_pool(), WIDTH, world.state_hash(), |s| {
            projection::sector(world.image(), s)
        });
        nav.paris = map.is_paris();
        nav
    }
    fn build(
        pool: Arc<ThreadPool>,
        width: usize,
        source: u64,
        project: impl Fn(usize) -> Sector + Sync,
    ) -> Self {
        let n = width * width;
        let mut sectors: Vec<_> = pool.install(|| (0..n).into_par_iter().map(&project).collect());
        let digest = sectors
            .iter()
            .enumerate()
            .fold(0, |s, (i, b)| s ^ b.digest(i));
        let occupancy_digest = sectors
            .iter()
            .enumerate()
            .fold(0, |h, (i, s)| h ^ s.occupancy.digest(i));
        let graph = graph::rebuild(&mut sectors, width, &(0..n).collect::<Vec<_>>());
        Self {
            paris: false,
            pool,
            width,
            sectors,
            graph,
            version: 1,
            source,
            digest,
            occupancy_digest,
            dirty: DirtyRegionQueue {
                queued: vec![false; n],
                ids: VecDeque::with_capacity(n),
            },
        }
    }

    /// Call once per tick after destruction, including idle ticks. Return the
    /// number of sectors refreshed. Changed bricks also invalidate the footprint
    /// halo across seams. FIFO deduplication bounds work under sustained edits.
    pub fn refresh(&mut self, world: &Destructible) -> usize {
        self.update(world.state_hash(), world.updated(), |s| {
            projection::sector(world.image(), s)
        })
    }
    fn update(
        &mut self,
        source: u64,
        updates: &[usize],
        project: impl Fn(usize) -> Sector + Sync,
    ) -> usize {
        if source != self.source {
            self.source = source;
            let row = (self.width as u32 * CLUSTER_SIZE / TILE) as usize;
            let sectors = |tile: usize| {
                let a = tile as u32 * TILE;
                (a.saturating_sub(HALO) / CLUSTER_SIZE) as usize
                    ..=((a + TILE - 1 + HALO) / CLUSTER_SIZE) as usize
            };
            for &id in updates {
                for z in sectors(id / row % row) {
                    for x in sectors(id % row) {
                        if x < self.width && z < self.width {
                            let s = z * self.width + x;
                            if !self.dirty.queued[s] {
                                self.dirty.queued[s] = true;
                                self.dirty.ids.push_back(s);
                            }
                        }
                    }
                }
            }
        }
        let count = self.dirty.ids.len().min(BUDGET);
        if count == 0 {
            return 0;
        }
        let ids: Vec<_> = self.dirty.ids.drain(..count).collect();
        let changed: Vec<_> = self
            .pool
            .install(|| ids.par_iter().map(|&s| project(s)).collect());
        for (&s, v) in ids.iter().zip(changed) {
            self.dirty.queued[s] = false;
            self.occupancy_digest ^= self.sectors[s].occupancy.digest(s) ^ v.occupancy.digest(s);
            self.digest ^= self.sectors[s].digest(s) ^ v.digest(s);
            self.sectors[s] = v;
        }
        self.graph = graph::rebuild(&mut self.sectors, self.width, &ids);
        self.version += 1;
        count
    }

    /// Latest published generation. Routes remain valid only for this version.
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Number of queued sector rebuilds.
    pub fn pending(&self) -> usize {
        self.dirty.ids.len()
    }
    /// Published ground height, cover, traversal costs, axes and local islands.
    /// Island IDs are assigned by a deterministic sector-local scan. Once
    /// pending() is zero, compare directly with a fresh build of the same map.
    pub fn terrain_digest(&self) -> u64 {
        self.digest
    }

    /// Content digest with source, publication order and unprocessed work.
    pub fn state_hash(&self) -> u64 {
        let mut h = FxHasher::default();
        (
            self.version,
            self.source,
            self.digest,
            self.occupancy_digest,
            &self.dirty.ids,
        )
            .hash(&mut h);
        h.finish()
    }
    fn address(&self, p: [f64; 2]) -> Option<Address> {
        let size = (self.width * N) as f64 * f64::from(STEP);
        if !p.into_iter().all(|v| (0.0..size).contains(&v)) {
            return None;
        }
        let [x, z] = p.map(|v| v as usize / STEP as usize);
        Some(self.at(x, z))
    }
    fn at(&self, x: usize, z: usize) -> Address {
        Address {
            sector: (z / N) * self.width + x / N,
            index: (z % N) * N + x % N,
        }
    }
    fn site(&self, a: Address) -> Site {
        self.sectors[a.sector].sites[a.index]
    }
    /// Return the center and ground properties of the containing half-metre cell.
    pub fn sample(&self, p: [f64; 2]) -> Option<Cell> {
        let a = self.address(p)?;
        let site = self.site(a);
        Some(Cell {
            center: a.center(self.width),
            height: site.height,
            infantry: site.cost[FOOT] > 0,
            tank: site.cost[TRACK] > 0,
            cover: site.cover,
        })
    }
    /// Quickly skip entire sectors without a standable five-voxel cover site.
    pub fn has_cover(&self, p: [f64; 2]) -> bool {
        self.address(p)
            .is_some_and(|a| self.sectors[a.sector].cover)
    }
    /// O(1) connectivity lookup for a pair of valid sites in the published graph.
    pub fn reachable(&self, from: [f64; 2], to: [f64; 2], kind: Mobility) -> bool {
        let (Some(a), Some(b)) = (self.address(from), self.address(to)) else {
            return false;
        };
        let k = class(kind);
        self.site(a).cost[k] != 0
            && self.site(b).cost[k] != 0
            && self.graph[k].root(&self.sectors, a, k) == self.graph[k].root(&self.sectors, b, k)
    }
}
