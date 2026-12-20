//! Integer-only 1 km proving ground. Major roads join a 5x5 lattice of
//! settlements. Evaluate only tiles near a feature, never a full 3D volume.
use super::*;
use rayon::prelude::*;

const STEP: u32 = 1600;
const HALF: u32 = STEP / 2;

fn center(v: u32) -> u32 {
    v / STEP * STEP + HALF
}

// A dry meandering riverbed. The palette reserves liquids for later milestones.
fn river(x: u32) -> u32 {
    3120 + (x % STEP).abs_diff(HALF) / 3
}

fn district(x: u32, z: u32) -> bool {
    (x / STEP + z / STEP).is_multiple_of(2)
}

fn side_street(d: u32) -> u32 {
    d.abs_diff(232).min(d.abs_diff(496))
}

fn hill(x: u32, z: u32) -> (u32, u32, u32) {
    let a = (x + HALF) / STEP;
    let b = (z + HALF) / STEP;
    let seed = (a * 13 + b * 19 + a * b * 31) % 11;
    let radius = 224 + seed * 23;
    let distance = x.abs_diff(a * STEP).pow(2) + z.abs_diff(b * STEP).pow(2);
    (distance, radius, 62 + seed * 19)
}

fn sample(x: u32, z: u32) -> Column {
    let dx = x.abs_diff(center(x));
    let dz = z.abs_diff(center(z));
    let main = dx.min(dz);
    let side = side_street(dx).min(side_street(dz));
    let inner = district(x, z) && dx.max(dz) <= 512;
    if main <= 32 || (inner && side <= 16) {
        let paved = main <= 23 || (inner && side <= 10);
        return Column {
            material: if paved { ASPHALT } else { GRAVEL },
            ..FLAT
        };
    }
    let bank = z.abs_diff(river(x));
    if bank <= 88 {
        return Column {
            height: BASE_HEIGHT - ((88 - bank) / 3) as u16,
            material: if bank <= 32 { GRAVEL } else { SAND },
        };
    }
    let (dist, radius, peak) = hill(x, z);
    if dist <= radius * radius {
        let rise = peak * (radius * radius - dist) / (radius * radius);
        return Column {
            height: BASE_HEIGHT + rise as u16,
            material: match rise {
                0..=30 => GRASS + 3,
                31..=65 => DIRT,
                66..=185 => ROCK,
                _ => SNOW,
            },
        };
    }
    if inner && dx <= 208 && dz <= 208 {
        return Column {
            material: if dx <= 46 || dz <= 46 {
                GRAVEL
            } else {
                DIRT + 2
            },
            ..FLAT
        };
    }
    if !inner && (192..=480).contains(&dx) && (112..=304).contains(&dz) {
        return Column {
            material: if dx % 24 < 5 { DIRT + 5 } else { GRASS + 5 },
            ..FLAT
        };
    }
    FLAT
}

fn generate(id: usize) -> Tile {
    let x0 = id as u32 % ROW * TILE;
    let z0 = id as u32 / ROW * TILE;
    let x = x0 + TILE / 2;
    let z = z0 + TILE / 2;
    let dx = x.abs_diff(center(x));
    let dz = z.abs_diff(center(z));
    let (distance, radius, _) = hill(x, z);
    let street = side_street(dx).min(side_street(dz)) <= 24 && dx.max(dz) <= 520;
    let plaza = dx.max(dz) <= 216;
    let farm = (184..=488).contains(&dx) && (104..=312).contains(&dz);
    if dx.min(dz) > 40
        && z.abs_diff(river(x)) > 100
        && distance > (radius + 12).pow(2)
        && !(district(x, z) && (street || plaza))
        && !farm
    {
        return None;
    }
    let tile = std::array::from_fn(|i| sample(x0 + i as u32 % TILE, z0 + i as u32 / TILE));
    (tile != [FLAT; AREA]).then(|| Box::new(tile))
}

impl Map {
    /// Generate a deterministic map. The central district is at (4000,4000).
    /// (4300,4300) is intentionally open for the editor placement check.
    pub fn fixture(assets: &AssetSet, workers: usize) -> Result<Self, String> {
        let mut map = Self::new(assets, workers)?;
        let terrain = &mut map.terrain;
        map.pool.install(|| {
            terrain.par_iter_mut().enumerate().for_each(|(id, tile)| {
                *tile = generate(id);
            });
        });
        map.changed = terrain.iter().flatten().count();
        for z in (HALF..SIDE).step_by(STEP as usize) {
            for x in (HALF..SIDE).step_by(STEP as usize) {
                let mut lot = |dx: i32, dz: i32, turn| {
                    map.place(x.wrapping_add_signed(dx), z.wrapping_add_signed(dz), turn)
                };
                for sign in [-1, 1] {
                    for side in [-1, 1] {
                        let facing = if sign < 0 { 0 } else { 2 };
                        lot(side * 90, sign * 92, facing)?;
                        if district(x, z) {
                            lot(side * 178, sign * 92, facing)?;
                            lot(side * 348, sign * 116, if side < 0 { 3 } else { 1 })?;
                            lot(side * 112, sign * 376, facing)?;
                        }
                    }
                }
            }
        }
        map.history.clear();
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_culling_preserves_landmarks_and_edges() {
        for (x, z) in [
            (0, 0),
            (7999, 7999),
            (4000, 4000),
            (4232, 4200),
            (4300, 4300),
            (3640, 3200),
            (1680, 1732),
            (960, 1010),
            (4720, 4720),
        ] {
            let (id, _) = address(x, z);
            let tile = generate(id);
            for cell in 0..AREA {
                let xx = x / TILE * TILE + cell as u32 % TILE;
                let zz = z / TILE * TILE + cell as u32 / TILE;
                assert_eq!(tile.as_ref().map_or(FLAT, |t| t[cell]), sample(xx, zz));
            }
        }
        assert_eq!(sample(4000, 4000).material, ASPHALT);
        assert_eq!(sample(4300, 4300), FLAT);
        assert!(sample(3200, 3200).height > BASE_HEIGHT);
        assert!(sample(400, river(400)).height < BASE_HEIGHT);
    }
}
