//! Metre-scale buildings in sparse 16³ pages. All absolute y coordinates include the terrain.
use super::{district::Scenery, *};
use rayon::prelude::*;

impl Scenery {
    pub(super) fn block(&mut self, x: u32, y: u32, z: u32, m: u8) {
        let (tile, off) = address(x, z);
        let page = self
            .pages
            .entry(tile + SLOTS * (y / 16) as usize)
            .or_insert_with(|| Box::new([0; 4096]));
        page[off + AREA * (y % 16) as usize] = m;
        let top = self.tops.entry(x + SIDE * z).or_insert(FLAT);
        if y >= u32::from(top.height) {
            *top = Column {
                height: y as u16,
                material: m,
            };
        }
        self.heights
            .entry(tile)
            .and_modify(|v| *v = (*v).max(y as u16))
            .or_insert(y as u16);
    }
    fn extend(&mut self, s: Self) {
        self.pages.extend(s.pages);
        self.tops.extend(s.tops);
        self.heights.extend(s.heights);
    }
}

impl Map {
    /// Place a square tower on level, unoccupied terrain. Width and height are in millimetres.
    /// The footprint starts at (x,z). Serialize the recipe, not a dense volume of air.
    pub fn place_tower(
        &mut self,
        x: u32,
        z: u32,
        width_mm: u32,
        height_mm: u32,
    ) -> Result<(), String> {
        let w = cells_from_mm(width_mm);
        let h = cells_from_mm(height_mm);
        if !(8..=160).contains(&w)
            || !(1..=BUILDING_HEIGHT).contains(&h)
            || height_mm > 512000
            || x > SIDE - w
            || z > SIDE - w
            || self.towers.len() >= 16
            || self.skyline
            || (self.towers.is_empty() && !self.scenery.pages.is_empty())
        {
            return Err("invalid tower dimensions or map".into());
        }
        let base = u32::from(self.column(x, z).height) + 1;
        for i in x..x + w {
            for j in z..z + w {
                if self.building_at(i, j).is_some()
                    || self.scenery.tops.contains_key(&(i + SIDE * j))
                    || u32::from(self.column(i, j).height) + 1 != base
                {
                    return Err("tower site must be level and vacant".into());
                }
            }
        }
        prism(
            &mut |a, b, c, m| self.scenery.block(a, b, c, m),
            x,
            z,
            w,
            base,
            h,
        );
        self.towers.push([x, z, width_mm, height_mm]);
        self.history.clear();
        self.redo.clear();
        Ok(())
    }

    /// Reserve a northern exhibition strip without changing the central battle.
    pub fn add_skyline(&mut self) -> Result<(), String> {
        if !self.scenery.pages.is_empty() {
            return Err("map already furnished".into());
        }
        self.sculpt_river(true)?;
        for z in 68..132 {
            for x in 72..476 {
                let id = z * ROW as usize + x;
                if self.occupancy[id].is_none() && self.terrain[id].take().is_some() {
                    self.changed -= 1;
                }
            }
        }
        self.install_skyline(true)?;
        self.history.clear();
        self.redo.clear();
        Ok(())
    }

    pub(super) fn install_skyline(&mut self, spans: bool) -> Result<(), String> {
        // Disjoint tile ranges. Ordered collection keeps the merge independent of scheduling.
        let layers: Vec<_> = self.pool.install(|| {
            (0..6usize)
                .into_par_iter()
                .map(|i| {
                    let mut scene = Scenery::default();
                    let mut put = |x, y, z, m| scene.block(x, y, z, m);
                    match i {
                        0 => iron::eiffel(&mut put),
                        1 => manhattan::empire(&mut put),
                        2 => arc(&mut put),
                        3 => wall(&mut put),
                        4 => {
                            woods::trees(&mut |x, y, z, m| put(x, y + 1, z, m));
                            village::houses(&mut |x, y, z, m| put(x, y + 1, z, m));
                        }
                        _ => prism(&mut put, 7152, 1336, 160, 65, BUILDING_HEIGHT),
                    }
                    scene
                })
                .collect()
        });
        let mut combined = Scenery::default();
        for s in layers {
            if s.tops.keys().any(|&k| {
                self.column(k % SIDE, k / SIDE).height != BASE_HEIGHT
                    || self.building_at(k % SIDE, k / SIDE).is_some()
            }) || s.heights.keys().any(|k| combined.heights.contains_key(k))
            {
                return Err("skyline site conflict".into());
            }
            combined.extend(s);
        }
        if spans {
            self.span_river(&mut combined)?;
        }
        self.scenery = combined;
        self.skyline = true;
        Ok(())
    }
}

fn prism(put: &mut impl FnMut(u32, u32, u32, u8), x: u32, z: u32, w: u32, base: u32, h: u32) {
    for dy in 0..h {
        for i in 0..w {
            let m = if dy % 32 < 5 || i % 16 < 2 {
                46
            } else if dy % 32 >= 28 {
                83
            } else {
                74
            };
            for (a, b) in [(i, 0), (i, w - 1), (0, i), (w - 1, i)] {
                put(x + a, base + dy, z + b, m);
            }
        }
    }
    for i in 0..w {
        for j in 0..w {
            put(x + i, base + h - 1, z + j, 83);
        }
    }
}

// 44.82 × 22.21 × 49.54 m. Shell with a pair of intersecting barrel vaults.
pub(super) fn arc(put: &mut impl FnMut(u32, u32, u32, u8)) {
    for y in 0..396i32 {
        let trim = matches!(y,0..=10|148..=155|266..=277|309..=322|382..=395);
        let w: i32 = if trim { 179 } else { 173 };
        let d: i32 = if trim { 89 } else { 83 };
        for x in -w..w {
            let a = x.abs();
            let gap = if y <= 163 {
                72
            } else {
                (72 * 72 - (y - 163).pow(2)).max(0).isqrt()
            };
            if a < gap {
                continue;
            }
            let panel = (y > 325 && y < 376 && a % 43 < 34)
                || (y > 34 && y < 132 && (91..152).contains(&a));
            let face = if trim {
                43
            } else if panel {
                48
            } else {
                45
            };
            let mut block =
                |z: i32, m| put((1600 + x) as u32, (65 + y) as u32, (1600 + z) as u32, m);
            for b in 0..3 {
                block(-d + b, face);
                block(d - 1 - b, face);
            }
            let cross = if y <= 113 {
                36
            } else {
                (36 * 36 - (y - 113).pow(2)).max(0).isqrt()
            };
            if a >= w - 3 || a < gap + 4 || y == 395 || trim && y % 4 == 0 {
                for z in -d..d {
                    if z.abs() >= cross {
                        block(z, face);
                    }
                }
            }
            if cross > 0 {
                block(cross, 45);
                block(-cross, 45);
            }
        }
    }
}

fn wall(put: &mut impl FnMut(u32, u32, u32, u8)) {
    for x in 5910..7010u32 {
        let t = (x - 5910) % 360;
        let dist = t.min(360 - t);
        let mid = 1720 + (dist.min(154) / 2);
        let tower = dist <= 44;
        for y in 0..=if tower { 111 } else { 62 } {
            let w = if tower {
                if y >= 98 { 55 - (y - 98) * 3 } else { 44 }
            } else {
                26 - y / 10
            };
            let cap = if tower { y >= 98 } else { y == 51 };
            if !tower && y > 55 && x % 16 < 6 {
                continue;
            }
            for b in 0..=w {
                if !cap && b + 2 < w {
                    continue;
                }
                if tower && y > 65 && y < 89 && dist % 20 < 6 {
                    continue;
                }
                let m = if tower && cap {
                    83
                } else if y % 8 == 0 {
                    48
                } else {
                    46
                };
                put(x, 65 + y, mid + b, m);
                put(x, 65 + y, mid - b, m);
            }
        }
    }
}
#[test]
fn exact_half_kilometre_round_trip() {
    use crate::raycast::{Ray, Scene, Trace};
    let a = crate::vox_loader::load_set(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"),
        &[],
    )
    .unwrap();
    let mut m = Map::new(&a, 8).unwrap();
    assert!(m.place_tower(100, 100, 2000, 512001).is_err());
    m.place_tower(100, 100, 2000, 512000).unwrap();
    let bytes = m.encode().unwrap();
    let n = Map::decode(&bytes, &a, 1).unwrap();
    assert_eq!(bytes, n.encode().unwrap());
    let grid = bricks::BrickMap::build(&n).unwrap();
    assert_eq!(n.surface(108, 108).height, 4160);
    assert_ne!(grid.voxel(108, 4160, 108), 0);
    assert_eq!(grid.voxel(108, 4161, 108), 0);
    assert!(grid.entries.len() < 8_252_000);
    let scene = Scene::new(&grid, &[]).unwrap();
    let hit = scene
        .trace(Ray {
            origin: [108.5, 4500., 108.5],
            direction: [0., -1., 0.],
            max_distance: 4500.,
        })
        .unwrap();
    assert_eq!(hit.voxel, [108, 4160, 108]);
}
