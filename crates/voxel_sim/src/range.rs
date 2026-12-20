//! Small M1 asset inspection world. The route is expressed in integer steps,
//! so camera interpolation and trigonometry never feed into authoritative state.
use crate::vox_loader::{AssetSet, Model};
use rayon::{ThreadPoolBuilder, prelude::*};
use rustc_hash::FxHasher;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};
use voxel_shared::protocol::{SimCommand, TickCommand};

/// One circuit in 14 seconds at 30 Hz.
pub const CIRCUIT: u16 = 420;
/// Inspection volume in voxels, with Y up.
pub const SIZE: [usize; 3] = [256, 80, 256];
/// Edge of an uploadable chunk, in voxels.
pub const EDGE: usize = 16;
/// Zero-filled replacement for an absent chunk.
pub const AIR: [u8; EDGE * EDGE * EDGE] = [0; EDGE * EDGE * EDGE];

/// Occupied 2 m cube of the static model in stable world order.
pub struct Chunk {
    /// World voxel at the lower corner.
    pub origin: [u32; 3],
    /// Contiguous X, then Y, then Z. Index zero is air.
    pub cells: Box<[u8; 4096]>,
    digest: u64,
}

fn hash<T: Hash + ?Sized>(v: &T) -> u64 {
    let mut h = FxHasher::default();
    v.hash(&mut h);
    h.finish()
}

fn checked(model: &Model) -> Result<[usize; 3], String> {
    let dims = model.size.map(|d| d as usize);
    if dims.iter().zip(SIZE).any(|(&n, max)| n == 0 || n > max)
        || dims.iter().product::<usize>() != model.cells.len()
    {
        return Err("invalid inspection model".into());
    }
    Ok(dims)
}

fn sample_chunk(
    origin: [usize; 3],
    start: [usize; 3],
    size: [usize; 3],
    source: &[u8],
) -> Option<Chunk> {
    let mut cells = Box::new(AIR);
    let [sx, sy, sz] = size;
    let left = origin[0].max(start[0]);
    let end = (origin[0] + EDGE).min(start[0] + sx);
    for wz in origin[2].max(start[2])..(origin[2] + EDGE).min(start[2] + sz) {
        for wy in origin[1].max(start[1])..(origin[1] + EDGE).min(start[1] + sy) {
            let dst = left - origin[0] + EDGE * (wy - origin[1] + EDGE * (wz - origin[2]));
            let src = left - start[0] + sx * (wy - start[1] + sy * (wz - start[2]));
            cells[dst..dst + end - left].copy_from_slice(&source[src..src + end - left]);
        }
    }
    if !cells.iter().any(|&i| i != 0) {
        return None;
    }
    Some(Chunk {
        origin: origin.map(|v| v as u32),
        digest: hash(&*cells),
        cells,
    })
}

/// The latest completed step. A changed building invalidates every occupied
/// chunk of this fixture together. The renderer can coalesce missed toggles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Snapshot {
    /// Number of steps completed.
    pub tick: u64,
    /// Discrete position around the circular test route.
    pub phase: u16,
    /// Relative angle to the hull, clockwise as seen from below, in [0, 360).
    pub turret_deg: i16,
    /// Target for the deterministic inspection servo.
    pub aim_deg: i16,
    /// Whether movement advances on subsequent ticks.
    pub driving: bool,
    /// Whether the static model is present.
    pub building: bool,
    /// Publish the entire occupied chunk set on changes in this step.
    pub dirty: bool,
    /// Do not interpolate across a teleport.
    pub reset: bool,
}
const INITIAL: Snapshot = Snapshot {
    tick: 0,
    phase: 0,
    turret_deg: 0,
    aim_deg: 0,
    driving: true,
    building: true,
    dirty: false,
    reset: false,
};

/// Single-writer world. Only immutable geometry crosses the thread boundary.
pub struct World {
    chunks: Arc<[Chunk]>,
    tank_size: [u32; 3],
    tank: Box<[u8]>,
    tank_digest: u64,
    chunk_digest: u64,
    state: Snapshot,
}
impl World {
    /// Build once using disjoint 16³ jobs. Commit only after ordered collection.
    /// The setup pool is released before starting the lightweight preview loop.
    pub fn new(assets: &AssetSet, workers: usize) -> Result<Self, String> {
        if !(1..=12).contains(&workers) {
            return Err("workers must be in 1..=12".into());
        }
        let size = checked(&assets.building)?;
        checked(&assets.tank)?;
        let start = [(SIZE[0] - size[0]) / 2, 0, (SIZE[2] - size[2]) / 2];
        let bins: [usize; 3] = std::array::from_fn(|i| (start[i] % EDGE + size[i]).div_ceil(EDGE));
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .map_err(|e| e.to_string())?;
        let source = &assets.building.cells;
        let all = pool.install(|| {
            (0..bins.iter().product::<usize>())
                .into_par_iter()
                .map(|i| {
                    let offset = [
                        i % bins[0],
                        (i / bins[0]) % bins[1],
                        i / (bins[0] * bins[1]),
                    ];
                    let origin = std::array::from_fn(|k| (start[k] / EDGE + offset[k]) * EDGE);
                    sample_chunk(origin, start, size, source)
                })
                .collect::<Vec<_>>()
        });
        let chunks: Arc<[Chunk]> = all.into_iter().flatten().collect();
        if chunks.is_empty() || !assets.tank.cells.iter().any(|&v| v != 0) {
            return Err("empty model".into());
        }
        // Hash the two rigid grids independently of the zero-pose composite:
        // assigning a voxel to a different part changes its future motion.
        if checked(&assets.hull)? != checked(&assets.turret)?
            || assets.hull.size != assets.tank.size
        {
            return Err("incompatible part dimensions".into());
        }
        let tank = [&assets.hull.cells[..], &assets.turret.cells[..]]
            .concat()
            .into_boxed_slice();
        Ok(Self {
            chunk_digest: placement_hash(&chunks, INITIAL.building, false),
            chunks,
            tank_size: assets.tank.size,
            tank_digest: hash(&*tank),
            tank,
            state: INITIAL,
        })
    }
    /// Immutable model chunks shared with the renderer. Empty chunks are implicit.
    pub fn chunks(&self) -> Arc<[Chunk]> {
        Arc::clone(&self.chunks)
    }
    /// Current state for initialization and replay.
    pub fn snapshot(&self) -> Snapshot {
        self.state
    }

    /// Reject missing steps and off-tick input before any state changes.
    pub fn step_fixed_30hz(
        &mut self,
        tick: u64,
        commands: &[TickCommand],
    ) -> Result<Snapshot, &'static str> {
        if self.state.tick.checked_add(1) != Some(tick) || commands.iter().any(|c| c.tick != tick) {
            return Err("unexpected tick");
        }
        let mut next = Snapshot {
            tick,
            dirty: false,
            reset: false,
            ..self.state
        };
        for c in commands {
            match c.cmd {
                SimCommand::ToggleDrive => next.driving = !next.driving,
                SimCommand::ToggleBuilding => next.building = !next.building,
                SimCommand::TurnTurret(steps) => {
                    next.aim_deg = (next.aim_deg + 15 * i16::from(steps)).rem_euclid(360);
                }
                SimCommand::CenterTurret => next.aim_deg = 0,
                SimCommand::Reset => {
                    next = Snapshot {
                        tick,
                        reset: true,
                        ..INITIAL
                    }
                }
            }
        }
        next.dirty = next.building != self.state.building;
        if next.driving && !next.reset {
            next.phase = (next.phase + 1) % CIRCUIT;
        }
        // One degree per step in this inspection mode. Choose the short arc.
        let delta = (next.aim_deg - next.turret_deg + 180).rem_euclid(360) - 180;
        next.turret_deg = (next.turret_deg + delta.signum()).rem_euclid(360);
        // M1 toggles the entire workshop as a single unit. Only on a transition
        // are all its placements dirty. The backing voxels remain immutable.
        if next.dirty {
            self.chunk_digest = placement_hash(&self.chunks, next.building, false);
        }
        self.state = next;
        Ok(next)
    }
    fn digest(&self, full: bool) -> u64 {
        let mut h = FxHasher::default();
        self.state.hash(&mut h);
        self.tank_size.hash(&mut h);
        (if full {
            hash(&*self.tank)
        } else {
            self.tank_digest
        })
        .hash(&mut h);
        (if full {
            placement_hash(&self.chunks, self.state.building, true)
        } else {
            self.chunk_digest
        })
        .hash(&mut h);
        h.finish()
    }
    /// Use the immutable chunk digests and the current placement flags.
    pub fn state_hash(&self) -> u64 {
        self.digest(false)
    }
    /// Re-read every model byte to check the cached digests.
    pub fn state_hash_full(&self) -> u64 {
        self.digest(true)
    }
}

// Include the immutable source even for absent chunks: a later ToggleBuilding
// can restore them. In the normal path each placement reuses its voxel digest.
fn placement_hash(chunks: &[Chunk], visible: bool, full: bool) -> u64 {
    let mut h = FxHasher::default();
    chunks.len().hash(&mut h);
    for chunk in chunks {
        let source = if full {
            hash(&*chunk.cells)
        } else {
            chunk.digest
        };
        (chunk.origin, visible, source).hash(&mut h);
    }
    h.finish()
}

/// Common four-second input fixture for the window and headless checks.
pub fn sample_commands() -> [TickCommand; 7] {
    use SimCommand::*;
    [
        (10, TurnTurret(-3)),
        (20, ToggleDrive),
        (30, ToggleBuilding),
        (42, ToggleBuilding),
        (50, ToggleDrive),
        (70, CenterTurret),
        (100, Reset),
    ]
    .map(|(tick, cmd)| TickCommand { tick, cmd })
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use crate::vox_loader::load_set;
    use std::path::Path;

    #[test]
    fn only_changed_placements_refresh_and_full_hash_detects_stale_data() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut w = World::new(&load_set(&root, &[]).unwrap(), 1).unwrap();
        let initial = w.chunk_digest;
        let toggle = |tick| TickCommand {
            tick,
            cmd: SimCommand::ToggleBuilding,
        };
        w.step_fixed_30hz(1, &[toggle(1)]).unwrap();
        assert_ne!(initial, w.chunk_digest);
        assert_eq!(w.state_hash(), w.state_hash_full());
        w.chunk_digest = initial; // Inject a missed invalidation.
        w.step_fixed_30hz(2, &[]).unwrap();
        assert_ne!(w.state_hash(), w.state_hash_full());
        w.step_fixed_30hz(3, &[toggle(3)]).unwrap();
        assert_eq!(initial, w.chunk_digest);
        assert_eq!(w.state_hash(), w.state_hash_full());
        Arc::get_mut(&mut w.chunks).unwrap()[0].cells[0] ^= 1;
        assert_ne!(w.state_hash(), w.state_hash_full());
    }
}
