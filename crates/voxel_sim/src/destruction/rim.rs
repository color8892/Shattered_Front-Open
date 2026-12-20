//! M2-04. Paint the surviving material indices in the same transaction as the cut.
use super::{Blast, Edit, carve, sample};
use crate::{map::AIR, raycast::Grid, vox_loader::MaterialTable};
use glam::DVec3;
use rayon::{ThreadPool, prelude::*};

mod palette;
pub use palette::{blood_variant, display_palette};

#[cfg(test)]
mod tests;

const SIDE: usize = 2 * (carve::MAX_RADIUS + 2) + 1;
const _: () = assert!(SIDE < u64::BITS as usize);
const ROWS: usize = (SIDE + 2) * (SIDE + 2);

/// Reusable scratch for two face-connected layers around one blast.
pub struct Rim {
    visited: Vec<u64>,
    solid: Vec<u64>,
    edits: Vec<Edit>,
}

impl Default for Rim {
    fn default() -> Self {
        Self::new()
    }
}

impl Rim {
    /// Reserve one X bit per cell and enough output for the entire padded cut.
    pub fn new() -> Self {
        Self {
            visited: vec![0; ROWS],
            solid: vec![0; ROWS],
            edits: Vec::with_capacity(SIDE.pow(3)),
        }
    }

    /// Use the pre-shot grid with all of this shot's removals excluded.
    /// Output order is layer, Z, Y, X, independent of input order and worker count.
    pub fn plan(
        &mut self,
        pool: &ThreadPool,
        grid: &impl Grid,
        table: &MaterialTable,
        blast: &Blast,
        carved: &[Edit],
    ) -> Result<&[Edit], &'static str> {
        self.edits.clear();
        if blast.yield_g > carve::MAX_YIELD_G {
            return Err("blast yield exceeds rim capacity");
        }
        if carved.is_empty() || blast.yield_g == 0 {
            return Ok(&[]);
        }
        let size = grid.dimensions()?;
        let mut lo = size;
        let mut hi = [0; 3];
        for cut in carved {
            if cut.after != AIR || !table.is_destructible(cut.before) {
                return Err("invalid rim removal");
            }
            for axis in 0..3 {
                lo[axis] = lo[axis].min(cut.voxel[axis]);
                hi[axis] = hi[axis].max(cut.voxel[axis]);
            }
        }
        for axis in 0..3 {
            if !blast.center[axis].is_finite()
                || hi[axis] >= size[axis]
                || hi[axis] - lo[axis] > 2 * carve::MAX_RADIUS as u32
            {
                return Err("invalid rim extent");
            }
            lo[axis] = lo[axis].saturating_sub(2);
            hi[axis] = hi[axis].saturating_add(2).min(size[axis] - 1);
        }

        // X fits in a single word. Empty sentinel rows around Y and Z prevent
        // row wrapping and let both dilations use the same six shifts/lookups.
        let [x0, y0, z0] = lo;
        let [x1, y1, z1] = hi;
        let stride = (y1 - y0 + 3) as usize;
        let count = stride * (z1 - z0 + 3) as usize;
        let row = |y: u32, z: u32| (z - z0 + 1) as usize * stride + (y - y0 + 1) as usize;
        let x_mask = (1_u64 << (x1 - x0 + 1)) - 1;
        let visited = &mut self.visited[..count];
        let solid = &mut self.solid[..count];
        visited.fill(0);
        solid.fill(0);
        for cut in carved {
            let [x, y, z] = cut.voxel;
            visited[row(y, z)] |= 1 << (x - x0);
        }

        let radius = carve::radius(blast.yield_g);
        let inv_radius_sq = 1.0 / (radius * radius);
        for inner in [true, false] {
            let start = self.edits.len();
            let source: &[u64] = if inner { visited } else { solid };
            for z in z0..=z1 {
                for y in y0..=y1 {
                    let i = row(y, z);
                    let faces = (source[i] << 1)
                        | (source[i] >> 1)
                        | source[i - 1]
                        | source[i + 1]
                        | source[i - stride]
                        | source[i + stride];
                    let mut bits = faces & x_mask & !visited[i];
                    while bits != 0 {
                        self.edits.push(Edit {
                            voxel: [x0 + bits.trailing_zeros(), y, z],
                            before: AIR,
                            after: AIR,
                        });
                        bits &= bits - 1;
                    }
                }
            }

            let candidates = &mut self.edits[start..];
            let paint = |edit: &mut Edit| {
                edit.before = grid.material(edit.voxel);
                let target = table[edit.before].scorched_variant;
                if target != 0 {
                    edit.after = shade(blast, inv_radius_sq, edit.voxel, target, inner);
                }
            };
            if candidates.len() >= 128 && pool.current_num_threads() > 1 {
                pool.install(|| candidates.par_iter_mut().with_min_len(32).for_each(paint));
            } else {
                candidates.iter_mut().for_each(paint);
            }
            if inner {
                // Only surviving solids transmit heat. A missed roll or a material
                // without a variant still occupies space. Air and bedrock block it.
                for edit in candidates {
                    let [x, y, z] = edit.voxel;
                    let bit = 1 << (x - x0);
                    visited[row(y, z)] |= bit;
                    if table.is_destructible(edit.before) {
                        solid[row(y, z)] |= bit;
                    }
                }
            }
        }
        self.edits.retain(|edit| edit.after != AIR);
        Ok(&self.edits)
    }
}

fn shade(blast: &Blast, inv_radius_sq: f64, voxel: [u32; 3], target: u8, inner: bool) -> u8 {
    let center = DVec3::from_array(voxel.map(f64::from)) + DVec3::splat(0.5);
    let distance_sq = center.distance_squared(DVec3::from_array(blast.center)) * inv_radius_sq;
    let random = sample(blast.seed ^ 0x5249_4d00, voxel);
    let scale = 4_294_967_296.0;
    let decay = if inner { 0.125 } else { 1.0 };
    if f64::from(random as u32) * (1.0 + decay * distance_sq) >= scale {
        return AIR; // no edit
    }
    let lighter = f64::from((random >> 32) as u32) * (1.0 + distance_sq) >= scale;
    palette::tone(target, inner, lighter)
}
