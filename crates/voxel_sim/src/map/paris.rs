//! Local east/south grid, 125 mm cells.
mod houses;
mod street;
use super::{district::Scenery, *};
use rayon::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Block {
    outer: Vec<[i32; 2]>,
    holes: Vec<Vec<[i32; 2]>>,
    height: u32,
}
#[derive(Deserialize)]
struct Road {
    points: Vec<[i32; 2]>,
    width: i32,
}
#[derive(Deserialize)]
struct District {
    buildings: Vec<Block>,
    roads: Vec<Road>,
    trees: Vec<[i32; 2]>,
    elevation: Vec<Vec<i32>>,
}
const LOW: u32 = 2000;
const HIGH: u32 = 6000;
const W: usize = 4000;
const ARC: [i32; 2] = [4021, 4019];
fn survey() -> Result<District, String> {
    serde_json::from_slice(include_bytes!("../../../../assets/paris/recipe.json"))
        .map_err(|e| e.to_string())
}

fn roads(data: &District) -> Vec<u8> {
    let mut paint = vec![0; W * W];
    for road in &data.roads {
        let r = road.width / 2;
        let pad = r + street::WALK;
        for pair in road.points.windows(2) {
            let [x, z] = pair[0];
            let [u, v] = pair[1];
            let dx = i64::from(u - x);
            let dz = i64::from(v - z);
            let len = dx * dx + dz * dz;
            if len == 0 {
                continue;
            }
            for b in (z.min(v) - pad).max(2000)..=(z.max(v) + pad).min(5999) {
                for a in (x.min(u) - pad).max(2000)..=(x.max(u) + pad).min(5999) {
                    let i = i64::from(a - x);
                    let j = i64::from(b - z);
                    let dot = i * dx + j * dz;
                    let dist = if dot >= len {
                        (i - dx).pow(2) + (j - dz).pow(2)
                    } else {
                        i * i + j * j - dot.max(0).pow(2) / len
                    };
                    let slot = &mut paint[(b - 2000) as usize * W + (a - 2000) as usize];
                    *slot = (*slot).max(street::band(dist, r));
                }
            }
        }
    }
    paint
}

fn level(d: &District, x: usize, z: usize) -> u16 {
    let pos = |i: usize| {
        let p = i.saturating_sub(20).min(3959);
        (p / 40, (p % 40) as i32)
    };
    let (a, s) = pos(x);
    let (b, t) = pos(z);
    let row = |i: usize| d.elevation[i][a] * (40 - s) + d.elevation[i][a + 1] * s;
    let cm = (row(b) * (40 - t) + row(b + 1) * t) / 1600;
    // Blend to the flat plinth, then retain the surveyed grades to the bedrock margin.
    let r = (x.abs_diff(2021).pow(2) + z.abs_diff(2019).pow(2)).isqrt();
    let grade = (cm - d.elevation[50][50]) * 8 / 100;
    (112 + grade * r.saturating_sub(355).min(200) as i32 / 200).clamp(8, 184) as u16
}
fn ground(m: &mut Map, d: &District) {
    let paint = roads(d);
    m.pool.install(|| {
        m.terrain.par_iter_mut().enumerate().for_each(|(id, tile)| {
            let x0 = id % ROW as usize * 16;
            let z0 = id / ROW as usize * 16;
            if !(1984..6016).contains(&x0) || !(1984..6016).contains(&z0) {
                return;
            }
            let mut cells = [FLAT; AREA];
            for (i, c) in cells.iter_mut().enumerate() {
                let a = x0 + i % 16;
                let b = z0 + i / 16;
                if !(2000..6000).contains(&a) || !(2000..6000).contains(&b) {
                    // Physical edge on the outer apron, not across the imported streets.
                    if (1998..6002).contains(&a) && (1998..6002).contains(&b) {
                        *c = Column {
                            height: 218,
                            material: ROCK,
                        };
                    }
                    continue;
                }
                let x = a - 2000;
                let z = b - 2000;
                let r = (x.abs_diff(2021).pow(2) + z.abs_diff(2019).pow(2)).isqrt();
                let lane = paint[z * W + x];
                let noise = ((a / 9 * 19 + b / 13 * 29 + a * b / 271) % 3) as u8;
                c.height = level(d, x, z);
                c.material = if lane == ASPHALT {
                    ASPHALT
                } else if lane > 0 {
                    c.height += 1;
                    street::paving(a, b, lane)
                } else if r < 377 {
                    if r % 66 < 4 { 17 } else { 15 }
                } else if r < 995 {
                    GRASS + noise
                } else {
                    14 + noise
                };
            }
            if cells != [FLAT; AREA] {
                *tile = Some(Box::new(cells));
            }
        })
    });
    m.changed = m.terrain.iter().flatten().count();
}

fn merge(s: &mut Scenery, layer: Scenery) {
    use std::collections::hash_map::Entry;
    for (id, page) in layer.pages {
        match s.pages.entry(id) {
            Entry::Vacant(e) => {
                e.insert(page);
            }
            Entry::Occupied(mut e) => {
                for (to, &m) in e.get_mut().iter_mut().zip(page.iter()) {
                    if m != AIR {
                        *to = m;
                    }
                }
            }
        }
    }
    for (id, y) in layer.heights {
        s.heights
            .entry(id)
            .and_modify(|h| *h = (*h).max(y))
            .or_insert(y);
    }
    for (id, c) in layer.tops {
        s.tops
            .entry(id)
            .and_modify(|a| {
                if c.height >= a.height {
                    *a = c
                }
            })
            .or_insert(c);
    }
}

fn arch(s: &mut Scenery) {
    // Orient the large vault along the Champs-Élysées. Fill diagonal seams.
    skyline::arc(&mut |x, y, z, m| {
        let u = x as i32 - 1600;
        let v = z as i32 - 1600;
        let a = ARC[0] + (905 * v - 425 * u) / 1000;
        let b = ARC[1] + (425 * v + 905 * u) / 1000;
        for (i, j) in [(a, b), (a + 1, b), (a, b + 1)] {
            s.block(i as u32, y + 48, j as u32, m);
        }
    });
}
fn canopy(map: &Map, s: &mut Scenery, trees: &[[i32; 2]]) {
    for (k, &[x, z]) in trees.iter().enumerate() {
        let (x, z) = (x as u32, z as u32);
        if !(LOW..HIGH).contains(&x)
            || !(LOW..HIGH).contains(&z)
            || s.tops.contains_key(&(x + SIDE * z))
        {
            continue;
        }
        let base = u32::from(map.column(x, z).height);
        let h = 56 + (k as u32 * 31) % 41;
        for y in 1..h {
            for i in x - 1..=x + 1 {
                for j in z - 1..=z + 1 {
                    if base + y > u32::from(map.column(i, j).height) && s.at(i, base + y, j) == AIR
                    {
                        s.block(i, base + y, j, 62);
                    }
                }
            }
        }
        for n in 0..7u32 {
            let a = x + (k as u32 * 11 + n * 7) % 25 - 12;
            let b = z + (k as u32 * 7 + n * 13) % 25 - 12;
            let y = base + h - 12 + n * 4;
            let r = 11 + n % 5;
            for i in a - r..=a + r {
                for j in b - r..=b + r {
                    if !(LOW..HIGH).contains(&i) || !(LOW..HIGH).contains(&j) {
                        continue;
                    }
                    let dist = i.abs_diff(a).pow(2) + j.abs_diff(b).pow(2);
                    if dist >= r * r {
                        continue;
                    }
                    let top = (r * r - dist).isqrt();
                    for t in [y + top, y + top - 2, y - top] {
                        if t > u32::from(map.column(i, j).height) && s.at(i, t, j) == AIR {
                            s.block(i, t, j, GRASS + ((i / 4 + j / 5 + n) % 5) as u8);
                        }
                    }
                }
            }
        }
    }
}

impl Map {
    pub fn paris(assets: &AssetSet, workers: usize) -> Result<Self, String> {
        let mut map = Self::new(assets, workers)?;
        ground(&mut map, &survey()?);
        map.fill_paris()?;
        Ok(map)
    }
    /// Resolve a one-based floor click against the same half-open footprint
    /// and courtyards as the rasterizer. Cache the survey only on first use.
    pub fn paris_landing(&self, hit: [u32; 3], floor: u32) -> Option<[u32; 3]> {
        if !self.paris || floor == 0 {
            return None;
        }
        static DATA: std::sync::OnceLock<Option<District>> = std::sync::OnceLock::new();
        let data = DATA.get_or_init(|| survey().ok()).as_ref()?;
        let mut xs = Vec::new();
        let mut best = None;
        for &[x, z, base, eaves, floors, i] in &self.paris_stairs {
            if floor > floors || hit[1] < base {
                continue;
            }
            let block = &data.buildings[i as usize];
            let mut cell = [0];
            houses::spans(
                &block.outer,
                hit[2] as i32,
                hit[0] as i32,
                &mut cell,
                1,
                &mut xs,
            );
            if cell[0] == 0 {
                continue;
            }
            for hole in &block.holes {
                houses::spans(hole, hit[2] as i32, hit[0] as i32, &mut cell, 0, &mut xs);
            }
            if cell[0] != 0 {
                let landing = [x + 10, base + 1 + (floor - 1) * eaves / floors, z + 49];
                let distance = hit[0].abs_diff(x + 10).pow(2) + hit[2].abs_diff(z + 49).pow(2);
                let key = (distance, hit[1].abs_diff(base + eaves), landing);
                if best.is_none_or(|v| key < v) {
                    best = Some(key);
                }
            }
        }
        best.map(|v| v.2)
    }
    #[cfg(test)]
    pub(crate) fn apartment_fixture(&mut self) -> [u32; 6] {
        let [x, z, eaves, floors] = houses::raster(
            &[[3900, 3880], [4000, 3880], [4000, 3980], [3900, 3980]],
            &[],
            110,
            0,
            true,
            |x, y, z, m| self.scenery.block(x, y, z, m),
        )
        .unwrap();
        let site = [x, z, 65, eaves, floors, 0];
        self.paris_stairs.push(site);
        site
    }
    pub fn is_paris(&self) -> bool {
        self.paris
    }
    pub(super) fn fill_paris(&mut self) -> Result<(), String> {
        let data = survey()?;
        let layers: Vec<_> = self.pool.install(|| {
            data.buildings
                .par_chunks(data.buildings.len().div_ceil(8))
                .enumerate()
                .map(|(group, bs)| {
                    let mut s = Scenery::default();
                    let mut stairs = Vec::new();
                    for (i, b) in bs.iter().enumerate() {
                        let seed = (group * data.buildings.len().div_ceil(8) + i) as u32;
                        let count = b.outer.len() as i32;
                        let mid = |axis: usize| {
                            (b.outer.iter().map(|p| p[axis]).sum::<i32>() / count).clamp(2000, 5999)
                                as u32
                        };
                        let base = u32::from(self.column(mid(0), mid(1)).height);
                        if let Some([x, z, eaves, floors]) = houses::raster(
                            &b.outer,
                            &b.holes,
                            b.height,
                            seed,
                            true,
                            |x, y, z, m| {
                                let level = base + y - 64;
                                let surface = u32::from(self.column(x, z).height);
                                if y == 65 && surface < base {
                                    for t in surface + 1..=base {
                                        s.block(x, t, z, 43);
                                    }
                                }
                                if level > surface {
                                    s.block(x, level, z, m);
                                }
                            },
                        ) {
                            stairs.push([x, z, base + 1, eaves, floors, seed]);
                        }
                    }
                    (s, stairs)
                })
                .collect()
        });
        let mut layers = layers.into_iter();
        let (mut s, mut stairs) = layers.next().unwrap_or_default();
        for (part, group_stairs) in layers {
            merge(&mut s, part);
            stairs.extend(group_stairs);
        }
        self.paris_stairs = stairs;
        arch(&mut s);
        canopy(self, &mut s, &data.trees);
        street::lamps(self, &mut s, &data.roads);
        self.scenery = s;
        self.paris = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paris_recipe_is_bounded_and_has_a_clear_vault() {
        let d = survey().unwrap();
        assert_eq!(d.buildings.len(), 258);
        assert_eq!(d.roads.len(), 106);
        assert_eq!(d.trees.len(), 683);
        assert_eq!(d.elevation.len(), 100);
        assert!(d.elevation.iter().all(|line| line.len() == 100));
        assert_eq!(level(&d, 2000, 2000), 112);
        let mut s = Scenery::default();
        arch(&mut s);
        assert_eq!(s.at(4021, 113, 4019), AIR);
        assert_ne!(s.at(4021, 508, 4019), AIR);
        assert!((113..129).all(|y| s.at(4021, y, 4019) == AIR));
    }
    #[test]
    fn courtyard_and_plot_boundary() {
        let mut s = Scenery::default();
        let _ = houses::raster(
            &[[1980, 2010], [2200, 2010], [2200, 2200], [1980, 2200]],
            &[vec![[2040, 2050], [2140, 2050], [2140, 2140], [2040, 2140]]],
            128,
            1,
            true,
            |x, y, z, m| {
                assert!((LOW..HIGH).contains(&x));
                s.block(x, y, z, m);
            },
        );
        assert!(!s.tops.contains_key(&(2100 + 2100 * SIDE)));
        assert!(s.tops.contains_key(&(2010 + 2100 * SIDE)));
    }
}
