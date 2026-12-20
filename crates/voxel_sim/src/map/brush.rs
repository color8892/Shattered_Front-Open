use super::*;
use rayon::prelude::*;

impl Map {
    fn average(&self, x: u32, z: u32) -> u16 {
        let mut sum = 0;
        let mut count = 0;
        for row in z.saturating_sub(1)..=(z + 1).min(SIDE - 1) {
            for col in x.saturating_sub(1)..=(x + 1).min(SIDE - 1) {
                sum += self.column(col, row).height;
                count += 1;
            }
        }
        (sum + count / 2) / count
    }

    fn stroke_tile(&self, id: usize, brush: Brush) -> Option<(usize, Tile, usize)> {
        let x0 = id as u32 % ROW * TILE;
        let z0 = id as u32 / ROW * TILE;
        let r2 = brush.radius * brush.radius;
        let mut tile = self.terrain[id].as_deref().copied().unwrap_or([FLAT; AREA]);
        let mut changed = 0;
        for (cell, old) in tile.iter_mut().enumerate() {
            let x = x0 + cell as u32 % TILE;
            let z = z0 + cell as u32 / TILE;
            let d2 = x.abs_diff(brush.x).pow(2) + z.abs_diff(brush.z).pow(2);
            if d2 > r2
                || self.building_at(x, z).is_some()
                || self.scenery.tops.contains_key(&(x + z * super::SIDE))
            {
                continue;
            }
            let step = (1 + (u32::from(brush.strength) - 1) * (r2 - d2) / r2) as u16;
            let mut next = *old;
            match brush.tool {
                Tool::Raise => next.height = (old.height + step).min((TERRAIN_HEIGHT - 1) as u16),
                Tool::Lower => next.height = old.height.saturating_sub(step).max(1),
                Tool::Smooth => {
                    next.height = self
                        .average(x, z)
                        .clamp(old.height.saturating_sub(step), old.height + step);
                }
                Tool::Paint(id) => next.material = id,
            }
            if *old != next {
                *old = next;
                changed += 1;
            }
        }
        if changed == 0 {
            return None;
        }
        let output = (tile != [FLAT; AREA]).then(|| Box::new(tile));
        Some((id, output, changed))
    }

    /// Apply one clipped circular stroke, returning the number of affected
    /// columns. Smoothing samples the pre-stroke terrain, even across tiles.
    /// Paint writes the exact palette ID. Occupied footprints are protected.
    pub fn apply(&mut self, brush: Brush) -> Result<usize, String> {
        if brush.x >= SIDE
            || brush.z >= SIDE
            || !(1..=512).contains(&brush.radius)
            || !(1..=512).contains(&brush.strength)
            || matches!(brush.tool, Tool::Paint(id) if !(2..=37).contains(&id))
        {
            return Err("invalid brush center, radius, strength or material".into());
        }
        let bounds = |p: u32| {
            (
                p.saturating_sub(brush.radius) / TILE,
                (p + brush.radius).min(SIDE - 1) / TILE,
            )
        };
        let (x0, x1) = bounds(brush.x);
        let (z0, z1) = bounds(brush.z);
        let width = x1 - x0 + 1;
        let jobs = width * (z1 - z0 + 1);
        let build = |n| {
            let id = (z0 + n / width) * ROW + x0 + n % width;
            self.stroke_tile(id as usize, brush)
        };
        let edits: Vec<_> = if jobs < 32 {
            (0..jobs).filter_map(build).collect()
        } else {
            self.pool
                .install(|| (0..jobs).into_par_iter().filter_map(build).collect())
        };
        let count = edits.iter().map(|e| e.2).sum();
        if count > 0 {
            let parts = edits.into_iter().map(|(id, tile, _)| (id, tile)).collect();
            self.commit(Edit::Terrain(parts));
        }
        Ok(count)
    }
}
