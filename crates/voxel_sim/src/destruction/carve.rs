//! M2-03. Compute one stencil against the current authoritative grid. The
//! caller commits it and its rim before planning the next ordered impact.
use super::{Blast, Edit, sample};
use crate::{map::AIR, raycast::Grid, vox_loader::MaterialTable};
use glam::DVec3;
use rayon::{ThreadPool, prelude::*};

/// Largest supported game yield. The current ammunition table peaks at 7000 g.
pub const MAX_YIELD_G: u32 = 8000;
/// Maximum forward reach in cells, bounding scratch for both damage layers.
pub const MAX_RADIUS: usize = 24;
const SIDE: usize = MAX_RADIUS * 2 + 1;
const _: () = assert!(SIDE <= u8::MAX as usize);

/// Outer bound of a soft-material crater in cells. The reference game preset
/// is 12 cells at 1000 g. Planning rejects inputs beyond the scratch limit.
pub fn radius(yield_g: u32) -> f64 {
    let volume = f64::from(yield_g.min(MAX_YIELD_G)) / f64::from(MAX_YIELD_G);
    MAX_RADIUS as f64 * libm::cbrt(volume)
}

// Game tuning. Keep a drop between tiers and preserve differences within each
// tier (e.g. brick and concrete). Evaluate once per palette index per shot.
fn radius_scale(hardness: u8) -> f64 {
    let tier = match hardness {
        0..=79 => 1.0,
        80..=179 => 0.95,
        _ => 0.80,
    };
    tier - 0.001 * f64::from(hardness)
}

struct Shape {
    origin: DVec3,
    axis: DVec3,
    side_weight: f64,
    reach_sq: f64,
    limits_sq: [f64; 256],
    seed: u64,
}

impl Shape {
    fn new(blast: &Blast, table: &MaterialTable, reach: f64) -> Result<Self, &'static str> {
        let unit = |v| {
            DVec3::from_array(v)
                .try_normalize()
                .filter(|n| n.is_normalized())
        };
        let axis = unit(blast.incoming).ok_or("invalid incoming direction")?;
        let normal = unit(blast.normal).ok_or("invalid blast normal")?;
        let origin = DVec3::from_array(blast.center);
        if !origin.is_finite() {
            return Err("invalid blast center");
        }

        // Glancing impacts stretch along the flight path and narrow across it.
        let cosine = (-axis.dot(normal)).clamp(0.0, 1.0);
        let width = 0.55 + 0.32 * cosine;
        let mut limits_sq = [-1.0; 256];
        for id in 0..=u8::MAX {
            if table.is_destructible(id) {
                let r = reach * radius_scale(table[id].hardness);
                limits_sq[usize::from(id)] = r * r;
            }
        }
        Ok(Self {
            origin,
            axis,
            side_weight: 1.0 / (width * width),
            reach_sq: reach * reach,
            limits_sq,
            seed: blast.seed ^ 0x0043_4152_5645,
        })
    }

    fn removal(&self, grid: &impl Grid, voxel: [u32; 3]) -> Option<Edit> {
        let delta = DVec3::from_array(voxel.map(f64::from)) + DVec3::splat(0.5) - self.origin;
        let axial = delta.dot(self.axis);
        let side_sq = (delta.length_squared() - axial * axial).max(0.0);
        // Join two half ellipsoids at the entry point. The rear one has half
        // the forward reach. Cull before consulting potentially sparse storage.
        let depth = if axial < 0.0 { axial * 2.0 } else { axial };
        let d_sq = side_sq * self.side_weight + depth * depth;
        if d_sq > self.reach_sq {
            return None;
        }
        let before = grid.material(voxel);
        let limit = self.limits_sq[usize::from(before)];
        if d_sq > limit {
            return None;
        }
        // Vary only the last ~5% of the radius. Each cell has an independent
        // seeded draw, so clipping and Rayon partitioning cannot move the rim.
        if d_sq > limit * 0.9 {
            let draw = (sample(self.seed, voxel) >> 56) as u8;
            if d_sq > limit * (0.9 + f64::from(draw) / 2550.0) {
                return None;
            }
        }
        Some(Edit {
            voxel,
            before,
            after: AIR,
        })
    }
}

/// Reusable single-impact scratch. Each task packs its X row in place before
/// the caller compacts all rows in ascending Z, Y, X order.
pub struct Carver {
    slots: Box<[Edit]>,
    lengths: [u8; SIDE * SIDE],
}

impl Default for Carver {
    fn default() -> Self {
        Self::new()
    }
}

impl Carver {
    /// Allocate all edit slots once at scene setup.
    pub fn new() -> Self {
        let empty = Edit {
            voxel: [0; 3],
            before: AIR,
            after: AIR,
        };
        Self {
            slots: vec![empty; SIDE * SIDE * SIDE].into_boxed_slice(),
            lengths: [0; SIDE * SIDE],
        }
    }

    /// Sample the grid without modifying it. Empty space at the center is
    /// valid for overlapping hits. Each returned voxel occurs at most once.
    pub fn plan(
        &mut self,
        pool: &ThreadPool,
        grid: &impl Grid,
        table: &MaterialTable,
        blast: &Blast,
    ) -> Result<&[Edit], &'static str> {
        if blast.yield_g > MAX_YIELD_G {
            return Err("blast yield exceeds carve capacity");
        }
        if blast.yield_g == 0 {
            return Ok(&[]);
        }
        let size = grid.dimensions()?;
        let reach = radius(blast.yield_g);
        let shape = Shape::new(blast, table, reach)?;
        let extent = reach.ceil();
        let [xs, ys, zs] = std::array::from_fn(|i| {
            let center = blast.center[i].floor();
            // Saturating float casts clip the low side even for outside hits.
            let lo = ((center - extent) as u32).min(size[i]);
            let hi = ((center + extent + 1.0) as u32).min(size[i]);
            lo..hi
        });
        if xs.is_empty() || ys.is_empty() || zs.is_empty() {
            return Ok(&[]);
        }

        let width = xs.len();
        let lengths = &mut self.lengths[..ys.len() * zs.len()];
        let slots = &mut self.slots[..width * lengths.len()];
        let scan = |(i, (row, len)): (usize, (&mut [Edit], &mut u8))| {
            let y = ys.start + (i % ys.len()) as u32;
            let z = zs.start + (i / ys.len()) as u32;
            *len = 0;
            for x in xs.clone() {
                if let Some(edit) = shape.removal(grid, [x, y, z]) {
                    row[usize::from(*len)] = edit;
                    *len += 1;
                }
            }
        };
        if pool.current_num_threads() == 1 || slots.len() < 1024 {
            slots
                .chunks_mut(width)
                .zip(lengths.iter_mut())
                .enumerate()
                .for_each(scan);
        } else {
            pool.install(|| {
                slots
                    .par_chunks_mut(width)
                    .zip_eq(lengths.par_iter_mut())
                    .enumerate()
                    .for_each(scan);
            });
        }

        // The destination never advances past the source of a later row.
        let mut count = 0;
        for (i, &len) in lengths.iter().enumerate() {
            let start = i * width;
            let n = usize::from(len);
            if n > 0 && start != count {
                slots.copy_within(start..start + n, count);
            }
            count += n;
        }
        Ok(&slots[..count])
    }
}

#[cfg(test)]
mod tests;
