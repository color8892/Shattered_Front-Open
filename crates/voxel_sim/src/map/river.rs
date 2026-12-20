//! Western floodplain. Water is a painted, fordable bed with the collision
//! properties of wet sand. Optional spans are real voxel decks over the channel.
use super::{AREA, BASE_HEIGHT, Column, DIRT, Edit, FLAT, GRASS, GRAVEL, Map, ROW, SAND, TILE};
use rayon::prelude::*;

const SHALLOWS: u8 = SAND + 3;
const BED: u16 = BASE_HEIGHT - 6;

// Integer smoothstep between survey points keeps the same meander on all hosts.
fn curve(z: u32, spacing: u32, points: &[i32]) -> i32 {
    let i = (z / spacing) as usize;
    let t = (z % spacing * 256 / spacing) as i32;
    let weight = t * t * (768 - 2 * t);
    let a = points[i % points.len()];
    let b = points[(i + 1) % points.len()];
    a + (b - a) * weight / (256 * 256 * 256)
}

// Lower the roadbed only in maps that also have the matching deck recipe.
// Ease the channel to a straight reach at the abutments, leaving the main
// avenue wide enough for two trucks and a shoulder on either side.
const CROSSINGS: [(u32, u32); 3] = [(3768, 17), (4000, 32), (4232, 17)];
const CENTRE: u32 = 3714;
fn crossing(x: u32, z: u32) -> Option<Column> {
    let (road, half) = CROSSINGS
        .into_iter()
        .find(|&(road, h)| z.abs_diff(road) <= h + 20)?;
    let d = x.abs_diff(CENTRE);
    if d > 48 {
        return None;
    }
    let s = z - 3600;
    let blend = z.abs_diff(road).saturating_sub(half);
    let axis = CENTRE as i32
        + (4 + curve(s, 86, &[0, 17, -11, 8, -14, 7, -9, 19, -16, 9, -6, 0])) * blend as i32 / 20;
    let width = 21 + (curve(s, 49, &[-2, 6, 2, -3, 4, 0, 3]) - 4) * blend as i32 / 20;
    let b = (x as i32 - axis)
        .unsigned_abs()
        .saturating_sub(width as u32);
    if blend == 0 && d >= 32 {
        return None;
    }
    if b == 0 {
        return Some(Column {
            height: BED,
            material: SHALLOWS,
        });
    }
    if b >= 19 {
        return None;
    }
    let step = if blend == 0 {
        (b / 3).min(3)
    } else {
        (b / 3).min(3 + blend / 3)
    };
    Some(Column {
        height: BED + step as u16,
        material: match b {
            1..=5 => SAND + 1,
            6..=11 => GRAVEL + 1,
            _ => GRASS + 3,
        },
    })
}

impl Map {
    pub(super) fn span_river(&self, scene: &mut super::district::Scenery) -> Result<(), String> {
        for (road, half) in CROSSINGS {
            for z in road - half..=road + half {
                let edge = half - z.abs_diff(road);
                for x in CENTRE - 31..=CENTRE + 31 {
                    let d = x.abs_diff(CENTRE);
                    let floor = self.column(x, z).height as u32;
                    if floor > 61 || self.building_at(x, z).is_some() {
                        return Err("blocked bridge crossing".into());
                    }
                    // Dressed stone springers, a shallow segmented arch and
                    // the continuous wearing course flush with the approaches.
                    let soffit = if d >= 23 {
                        floor + 1
                    } else {
                        (63 - d * d / 128).max(floor + 1)
                    };
                    for y in soffit..64 {
                        let stone = if (x + y * 3) % 7 == 0 { 48 } else { 45 };
                        scene.block(x, y, z, if y == soffit { 43 } else { stone });
                    }
                    let joint = matches!(d, 27 | 28);
                    let paving = if edge <= 3 {
                        43
                    } else if joint {
                        37
                    } else {
                        34
                    };
                    scene.block(x, 64, z, paving);
                    if edge <= 1 {
                        let post = d % 10 <= 1 || d >= 29;
                        for y in 65..=if post { 74 } else { 72 } {
                            let material = match y {
                                65..=66 => 45,
                                74 => 43,
                                _ if post => 48,
                                68 | 72 => 52,
                                _ if d.is_multiple_of(3) => 52,
                                _ => continue,
                            };
                            scene.block(x, y, z, material);
                        }
                    }
                }
            }
        }
        // Clumped reeds occupy narrow strips of damp sand, not traffic lanes.
        // Only evaluate both moving shorelines rather than scan a rectangle.
        for z in 3620u32..4478 {
            if CROSSINGS
                .iter()
                .any(|&(road, h)| z.abs_diff(road) <= h + 21)
            {
                continue;
            }
            let s = z - 3600;
            let axis = 3718 + curve(s, 86, &[0, 17, -11, 8, -14, 7, -9, 19, -16, 9, -6, 0]);
            let width = 17 + curve(s, 49, &[-2, 6, 2, -3, 4, 0, 3]);
            for side in [-1, 1] {
                for i in 1..=5 {
                    let x = (axis + side * (width + i)) as u32;
                    let seed = (x * 137 + z * 37 + x * z * 11) % 101;
                    if (z / 13 + x / 7) % 5 > 1 || seed > 28 || self.building_at(x, z).is_some() {
                        continue;
                    }
                    let c = self.column(x, z);
                    if c.material != SAND + 1 || !(BED..=BED + 2).contains(&c.height) {
                        continue;
                    }
                    let h = 3 + seed % 6;
                    for y in 1..=h {
                        scene.block(
                            x,
                            u32::from(c.height) + y,
                            z,
                            if y == h && seed < 5 {
                                64
                            } else {
                                GRASS + (seed % 4) as u8
                            },
                        );
                    }
                }
            }
        }
        scene.bridges = true;
        Ok(())
    }
}

fn floodplain(x: u32, z: u32, old: Column) -> Column {
    if !(3600..3800).contains(&x) || !(3600..4500).contains(&z) {
        return old;
    }
    let s = z - 3600;
    let edge = s.min(899 - s);
    let crossing = [3768, 4000, 4232, 4496]
        .into_iter()
        .map(|road| z.abs_diff(road))
        .min()
        .unwrap();
    // Leave causeways at the original street level; taper the cut on each side.
    let road_width = if z.abs_diff(4000) <= 100 { 32 } else { 16 };
    let taper = edge.min(crossing.saturating_sub(road_width));
    if taper == 0 {
        return old;
    }
    let axis = 3718 + curve(s, 86, &[0, 17, -11, 8, -14, 7, -9, 19, -16, 9, -6, 0]);
    let bank = (x as i32 - axis).unsigned_abs();
    let width = (17 + curve(s, 49, &[-2, 6, 2, -3, 4, 0, 3])) as u32;
    let jitter = (x.wrapping_mul(3917) ^ z.wrapping_mul(571)) % 5;
    let span = width.min(taper);
    if bank <= span && taper >= 18 {
        return Column {
            height: BED,
            material: SHALLOWS,
        };
    }
    let margin = bank.saturating_sub(span).max(18u32.saturating_sub(taper));
    if margin <= 20 {
        let material = if margin < 4 + jitter {
            SAND + 1
        } else if margin < 10 + jitter {
            GRAVEL + 1
        } else {
            GRASS + 3
        };
        return Column {
            height: BED + (margin / 3) as u16,
            material,
        };
    }
    // A two-rut lane on the west bank with a grassy centre and ragged shoulders.
    let lane = 3630 + curve(s, 98, &[6, -5, 12, -4, 0, 9, -2, -6, 7, 0, 6]);
    let wheel = (x as i32 - lane).unsigned_abs();
    let lot = z.abs_diff(3884).min(z.abs_diff(4116)) <= 31 && x >= 3625;
    if !lot && wheel <= 12 + jitter {
        let material = match wheel {
            0..=2 => GRASS + 5,
            5..=8 => DIRT + 4,
            9..=11 => GRAVEL + 2,
            _ => DIRT + 1,
        };
        return Column { material, ..FLAT };
    }
    if !lot && x < 3680 && wheel > 16 {
        let crest = (39 + curve(s, 57, &[0, 8, -7, 5, -10])) as u32;
        let distance = (x as i32 - 3660 - curve(s, 71, &[-3, 5, -4, 7, 0])).unsigned_abs();
        let rise = (crest.saturating_sub(distance).min(wheel - 16).min(taper) / 2)
            .min(margin - 20)
            .min(z.abs_diff(3884).min(z.abs_diff(4116)).saturating_sub(31) / 2);
        if rise > 0 {
            return Column {
                height: BASE_HEIGHT + rise as u16,
                material: if rise > 11 && jitter < 2 {
                    super::ROCK + 1
                } else {
                    GRASS + 2
                },
            };
        }
    }
    old
}

impl Map {
    /// Sculpt only modified tiles. Indexed collection preserves commit order.
    pub fn add_river(&mut self) -> Result<(), String> {
        self.sculpt_river(false)
    }
    pub(super) fn sculpt_river(&mut self, spans: bool) -> Result<(), String> {
        let ids: Vec<_> = (3600 / TILE..=4499 / TILE)
            .flat_map(|row| (3600 / TILE..=3799 / TILE).map(move |col| (row * ROW + col) as usize))
            .collect();
        let tiles: Vec<_> = self.pool.install(|| {
            ids.into_par_iter()
                .map(|id| {
                    let mut next = self.terrain[id]
                        .clone()
                        .unwrap_or_else(|| Box::new([FLAT; AREA]));
                    let mut changed = false;
                    for (index, cell) in next.iter_mut().enumerate() {
                        let x = id as u32 % ROW * TILE + index as u32 % TILE;
                        let z = id as u32 / ROW * TILE + index as u32 / TILE;
                        if self.building_at(x, z).is_some() {
                            continue;
                        }
                        let new = if spans { crossing(x, z) } else { None }
                            .unwrap_or_else(|| floodplain(x, z, *cell));
                        changed |= new != *cell;
                        *cell = new;
                    }
                    changed.then_some((id, Some(next)))
                })
                .collect()
        });
        let edits: Vec<_> = tiles.into_iter().flatten().collect();
        if edits.is_empty() {
            return Err("river already present".into());
        }
        self.commit(Edit::Terrain(edits));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn river_preserves_crossings_and_is_a_single_edit() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = crate::vox_loader::load_set(&root, &[]).unwrap();
        let build = |workers| {
            let mut map = Map::new(&assets, workers).unwrap();
            map.add_river().unwrap();
            assert_eq!(
                map.column(3702, 4288),
                Column {
                    height: BED,
                    material: SHALLOWS
                }
            );
            for z in [3768, 4000, 4232] {
                assert!((3600..3800).all(|x| map.column(x, z) == FLAT));
            }
            assert!(map.add_river().is_err());
            assert!(map.undo());
            assert_eq!(map.chunk_count(), 0);
            assert!(map.redo());
            map.encode().unwrap()
        };
        assert_eq!(build(1), build(8));
    }
}
