//! Optional western valley. Geometry is regenerated on decode, while painted
//! ground tiles stay editable. Each job owns five complete tile columns.
use super::super::{district::Scenery, *};
use rayon::prelude::*;

const WEST: u32 = 2816;
const WIDTH: u32 = 640;
const BAND: u32 = 80;

fn noise(x: u32, z: u32) -> u32 {
    let v = x.wrapping_mul(747796405) ^ z.wrapping_mul(2891336453);
    let v = (v ^ (v >> 16)).wrapping_mul(2246822519);
    v ^ (v >> 13)
}
fn track(z: u32) -> u32 {
    3152 + z.abs_diff(4000).min(280) * 3 / 10
}
fn surface(x: u32, z: u32) -> u8 {
    let n = noise(x / 3, z / 4);
    let lane = track(z);
    let d = x.abs_diff(lane);
    let main = z.abs_diff(4000);
    let fleck = (n % 3) as u8;
    let shade = (noise(x / 29, z / 23) % 3) as u8;
    if main <= 23 {
        if main.abs_diff(12) <= 2 {
            return ASPHALT + 1 + fleck / 2;
        }
        return ASPHALT + fleck / 2;
    }
    if main <= 31 + n % 4 {
        return GRAVEL + fleck;
    }
    if d < 15 + n % 3 {
        return match d {
            5..=10 => DIRT + 4 + fleck,
            0..=4 => GRASS + shade,
            _ => DIRT + 2 + fleck,
        };
    }
    if z < 3950 {
        return if n % 11 < 2 {
            DIRT + 1 + shade
        } else {
            GRASS + shade + fleck / 2
        };
    }
    if (4070..4308).contains(&z) && (2850..3118).contains(&x) {
        return match (x + z / 10) % 12 {
            0..=2 => DIRT + 2 + fleck,
            _ if x < 2990 => GRASS + 2 + shade,
            _ => DIRT + 6 + fleck / 2,
        };
    }
    if (4070..4308).contains(&z) && x > 3260 {
        return GRASS + 1 + shade + u8::from(x % 46 < 10);
    }
    GRASS + 1 + shade + fleck
}

pub fn add_rural(map: &mut Map) -> Result<(), String> {
    install_rural(map)?;
    for z in 3632..4352 {
        for x in WEST..WEST + WIDTH {
            if map.building_at(x, z).is_some() {
                continue;
            }
            let (id, i) = address(x, z);
            if map.terrain[id].is_none() {
                map.changed += 1;
            }
            let tile = map.terrain[id].get_or_insert_with(|| Box::new([FLAT; AREA]));
            tile[i].material = surface(x, z);
        }
    }
    map.history.clear();
    map.redo.clear();
    Ok(())
}

pub(in crate::map) fn install_rural(map: &mut Map) -> Result<(), String> {
    if !map.scenery.pages.is_empty() {
        return Err("occupied rural site".into());
    }
    let parts: Vec<_> = map.pool.install(|| {
        (0..WIDTH / BAND)
            .into_par_iter()
            .map(|i| {
                let mut band = Band {
                    start: WEST + i * BAND,
                    s: Scenery::default(),
                };
                band.woodlot();
                band.farm();
                band.verge();
                band.s
            })
            .collect()
    });
    // Validate only the occupied columns, including timber and canopy shadows.
    for part in &parts {
        for &id in part.tops.keys() {
            let (x, z) = (id % SIDE, id / SIDE);
            if map.column(x, z).height != BASE_HEIGHT || map.building_at(x, z).is_some() {
                return Err("rural recipe requires clear level ground".into());
            }
        }
    }
    for part in parts {
        map.scenery.pages.extend(part.pages);
        map.scenery.heights.extend(part.heights);
        map.scenery.tops.extend(part.tops);
    }
    map.rural = true;
    Ok(())
}
struct Band {
    start: u32,
    s: Scenery,
}
impl Band {
    fn touches(&self, x: u32, r: u32) -> bool {
        x + r >= self.start && x < self.start + BAND + r
    }
    fn put(&mut self, x: u32, y: u32, z: u32, m: u8) {
        if (self.start..self.start + BAND).contains(&x) {
            self.s.block(x, 65 + y, z, m);
        }
    }
    // Overlapping lobes with a feathered rim and a denser shaded underside.
    fn tuft(&mut self, x: u32, y: u32, z: u32, r: u32, h: u32, tone: u8) {
        let first = (x - r).max(self.start);
        let last = (x + r).min(self.start + BAND - 1);
        for a in first..=last {
            for b in z - r..=z + r {
                let d = 100 * (a.abs_diff(x).pow(2) + b.abs_diff(z).pow(2)) / (r * r);
                if d > 116 {
                    continue;
                }
                for c in y.saturating_sub(h)..=y + h {
                    let n = noise(a / 2 + c / 3, b / 2 + c / 4);
                    let k = d + 100 * c.abs_diff(y).pow(2) / (h * h);
                    if k < 63 + n % 54 {
                        let leaf = tone + u8::from(c > y) + (n % 3) as u8;
                        self.put(a, c, b, leaf);
                    }
                }
            }
        }
    }
    fn tree(&mut self, x: u32, z: u32, h: u32, pine: bool) {
        if !self.touches(x, 35) {
            return;
        }
        let seed = noise(x, z);
        let top = if pine { h - 4 } else { h * 4 / 5 };
        let tone = GRASS + (seed % 3) as u8;
        if pine {
            for k in 0..9 {
                let r = 18 - k * 2;
                let y = h / 4 + (h * 3 / 4 - 4) * k / 8;
                self.tuft(x, y, z, r, 4 + r / 4, GRASS + u8::from(k > 5));
                for (a, b) in [
                    (x + r / 2, z),
                    (x - r / 2, z),
                    (x, z + r / 2),
                    (x, z - r / 2),
                ] {
                    self.tuft(a, y - 2, b, 2 + r / 2, 3, GRASS);
                }
            }
        } else {
            let r = h / 8;
            self.tuft(x, top, z, r + 1, h / 5, tone);
            for (i, (a, b)) in [(9, 0), (5, 8), (-5, 8), (-9, 0), (-5, -8), (5, -8)]
                .into_iter()
                .enumerate()
            {
                let n = noise(seed, i as u32);
                let end = h / 2 + n % (h / 4);
                let span = r + n % 6;
                let pos = |t: u32| {
                    (
                        x.wrapping_add_signed(a * t as i32 / 9),
                        z.wrapping_add_signed(b * t as i32 / 9),
                    )
                };
                let (u, v) = pos(span);
                self.tuft(u, end, v, r, r + 2, tone);
                for t in 0..=span {
                    let (u, v) = pos(t);
                    for j in 0..=1 {
                        self.put(u, end - span + t - j, v, 62);
                    }
                }
            }
        }
        for y in 0..=top {
            let radius = if y < 4 {
                3
            } else if y < h / 3 && h >= 70 {
                2
            } else {
                1
            };
            for a in x - radius..=x + radius {
                for b in z - radius..=z + radius {
                    if a.abs_diff(x).pow(2) + b.abs_diff(z).pow(2) <= radius * radius {
                        self.put(a, y, b, 61 + (noise(a, b + y / 9) % 3) as u8);
                    }
                }
            }
        }
    }
    fn woodlot(&mut self) {
        for i in 0..10 {
            for j in 0..5 {
                let n = noise(i + 17, j + 5);
                let x = 2856 + i * 59 + n % 27;
                let z = 3672 + j * 56 + (n >> 9) % 23;
                if x.abs_diff(track(z)) < 42 || n % 13 == 1 {
                    continue;
                }
                let pine = x < 3000 || n % 3 == 1;
                self.tree(x, z, if pine { 102 + n % 50 } else { 71 + n % 32 }, pine);
            }
        }
        for k in 0..214 {
            let n = noise(57, k);
            let x = 2832 + n % 606;
            let z = 3648 + noise(k, 74) % 298;
            if self.touches(x, 10) && x.abs_diff(track(z)) > 20 {
                self.tuft(x, 5, z, 5 + n % 6, 5 + n % 5, GRASS + 1);
            }
        }
    }

    fn farm(&mut self) {
        for i in 0..4 {
            for j in 0..5 {
                let x: u32 = 3270 + i * 46;
                let z = 4084 + j * 50;
                if x.abs_diff(track(z)) > 37 {
                    self.tree(x, z, 40 + noise(i, j) % 14, false);
                }
            }
        }
        // Cover crops and harvested stubble. A gap crosses all beds.
        for z in (4074..4306).step_by(3) {
            if (4178..4194).contains(&z) {
                continue;
            }
            for x in self.start - 1..=self.start + BAND {
                if !(2854..3116).contains(&x) || (x + z / 10) % 12 != 6 {
                    continue;
                }
                let n = noise(x, z);
                if x < 2990 {
                    for y in 0..4 + n % 3 {
                        self.put(x, y, z, GRASS + 2);
                    }
                    for a in x - 1..=x + 1 {
                        self.put(a, 3, z, GRASS + 4 + (n % 3) as u8);
                    }
                } else {
                    for y in 0..2 + n % 2 {
                        self.put(x, y, z, 11);
                    }
                }
            }
        }
        for (x, z) in [
            (3050, 4110),
            (3087, 4140),
            (3034, 4226),
            (3076, 4270),
            (3127, 4095),
            (3131, 4111),
            (3151, 4102),
            (3132, 4250),
        ] {
            for a in x..x + 14 {
                for b in z..z + 10 {
                    for y in 0..9 {
                        self.put(
                            a,
                            y,
                            b,
                            if a == x + 3 || a == x + 10 {
                                64
                            } else {
                                10 + (noise(a, b + y) % 3) as u8
                            },
                        );
                    }
                }
            }
        }
        for x in self.start..self.start + BAND {
            if !(2850..3420).contains(&x) || x.abs_diff(track(4054)) < 24 {
                continue;
            }
            for y in 0..11 {
                if x % 22 < 2 {
                    self.put(x, y, 4054, 62);
                    self.put(x, y, 4055, 61);
                } else if matches!(y, 3 | 4 | 8 | 9) {
                    self.put(x, y, 4054, 64);
                }
            }
        }
    }
    fn verge(&mut self) {
        for z in [3954, 4041] {
            for k in 0..57 {
                let n = noise(k, z);
                let x = 2830 + k * 11;
                if x.abs_diff(track(z)) < 30 || !self.touches(x, 12) || n % 12 == 1 {
                    continue;
                }
                self.tuft(x, 6, z + n % 4, 8 + n % 5, 6 + n % 6, GRASS + 1);
            }
        }
        for x in (2860u32..3420).step_by(75) {
            if x.abs_diff(track(3953)) > 48 {
                self.tree(x, 3953, 65 + noise(x, 3953) % 20, false);
            }
        }
        for x in (2840u32..3430).step_by(58) {
            if x.abs_diff(track(4000)) < 36 {
                continue;
            }
            for z in [3966, 4034] {
                for y in 0..8 {
                    for dx in 0..2 {
                        self.put(
                            x + dx,
                            y,
                            z,
                            if y < 4 {
                                42
                            } else if y == 6 {
                                81
                            } else {
                                44
                            },
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valley_roundtrip_and_clear_carriageway() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let a = crate::vox_loader::load_set(&root, &[]).unwrap();
        let mut m = Map::new(&a, 8).unwrap();
        add_rural(&mut m).unwrap();
        assert!(add_rural(&mut m).is_err());
        let bytes = m.encode().unwrap();
        let other = Map::decode(&bytes, &a, 1).unwrap();
        assert_eq!(bytes, other.encode().unwrap());
        assert!(m.scenery.pages == other.scenery.pages);
        assert!(m.scenery.tops == other.scenery.tops);
        assert_eq!(m.voxel(3270, 74, 4084), 61 + (noise(3270, 4085) % 3) as u8);
        assert_eq!(m.voxel(3130, 66, 4095), 64);
        for x in WEST..WEST + WIDTH {
            assert_eq!(m.voxel(x, 72, 4000), AIR);
            assert!((34..=37).contains(&m.column(x, 4000).material));
        }
        assert_eq!(m.column(4000, 4000), FLAT);
        assert!(m.scenery.pages.len() < 25000);
    }
}
