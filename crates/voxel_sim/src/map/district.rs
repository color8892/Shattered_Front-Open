//! Fixed scenery recipe for map revision 0x401. Bump the revision if geometry changes.
use super::*;
use rustc_hash::FxHashMap;

#[derive(Default)]
pub(super) struct Scenery {
    pub bridges: bool,
    pub heights: FxHashMap<usize, u16>,
    pub pages: FxHashMap<usize, Box<[u8; 4096]>>,
    pub tops: FxHashMap<u32, Column>,
}
impl Scenery {
    pub fn at(&self, x: u32, y: u32, z: u32) -> u8 {
        let (id, i) = address(x, z);
        self.pages
            .get(&(id + SLOTS * (y / 16) as usize))
            .map_or(0, |p| p[i + AREA * (y % 16) as usize])
    }
}
impl Map {
    /// Generate the optional landmark district on the standard training map.
    pub fn add_district(&mut self) -> Result<(), String> {
        if !self.scenery.pages.is_empty() {
            return Err("map already furnished".into());
        }
        self.sculpt_river(true)?;
        self.install_district(true)
    }
    pub(super) fn install_district(&mut self, spans: bool) -> Result<(), String> {
        let mut s = Scenery::default();
        let mut conflict = false;
        let mut put = |x: u32, y: u32, z: u32, m: u8| {
            let y = y + 1;
            if y >= HEIGHT
                || x >= SIDE
                || z >= SIDE
                || self.building_at(x, z).is_some()
                || self.column(x, z).height != BASE_HEIGHT
            {
                conflict = true;
                return;
            }
            let (id, i) = address(x, z);
            s.heights
                .entry(id)
                .and_modify(|v| *v = (*v).max(y as u16))
                .or_insert(y as u16);
            let p = s
                .pages
                .entry(id + SLOTS * (y / 16) as usize)
                .or_insert_with(|| Box::new([0; 4096]));
            p[i + AREA * (y % 16) as usize] = m;
            let top = s.tops.entry(x + SIDE * z).or_insert(FLAT);
            if top.height <= y as u16 {
                *top = Column {
                    height: y as u16,
                    material: m,
                };
            }
        };
        woods::trees(&mut put);
        village::houses(&mut put);
        monuments(&mut put);
        if conflict {
            return Err("district requires clear level sites".into());
        }
        if spans {
            self.span_river(&mut s)?;
        }
        self.scenery = s;
        Ok(())
    }
}

fn monuments(put: &mut impl FnMut(u32, u32, u32, u8)) {
    // Arc: barrel vault, stepped cornice, relief panels and fluted pilasters.
    for y in 0..76i32 {
        for x in -36..=36i32 {
            for z in -18..=18i32 {
                let a = x.abs();
                let b = z.abs();
                if a < 16 && (y < 32 || x * x + (y - 32).pow(2) < 256) {
                    continue;
                }
                if a > 18 && a < 29 && b < 6 && y < 23 {
                    continue;
                }
                let trim = matches!(y,0..=3|30..=32|52..=54|59..=62|72..=74);
                let rib = matches!(a, 17 | 18 | 29 | 30) && y < 54;
                let ledge = if trim {
                    3
                } else if rib {
                    2
                } else {
                    0
                };
                if a > 32 + ledge || b > 15 + ledge {
                    continue;
                }
                let panel = (64..71).contains(&y) && a % 8 < 6
                    || (8..28).contains(&y) && (20..28).contains(&a);
                put(
                    (4130 + x) as u32,
                    (64 + y) as u32,
                    (3700 + z) as u32,
                    if trim || rib {
                        43
                    } else if panel && b == 15 {
                        48
                    } else {
                        45
                    },
                );
            }
        }
    }
    // Eiffel: four tapered lattice legs with crossed bracing and three decks.
    for y in 0..212i32 {
        let r = if y < 182 {
            2 + (182 - y).pow(2) / 1010
        } else {
            1
        };
        let deck = matches!(y,36..=39|78..=81|178..=182);
        let w = if deck { r + 5 } else { r + 1 };
        for x in -w..=w {
            for z in -w..=w {
                let a = x.abs();
                let b = z.abs();
                let edge = a.max(b);
                let inside = a.min(b);
                let strut = (edge - r).abs() <= 1 && (inside - r).abs() <= 1;
                let brace = edge == r && (inside - (y % 20 - 10).abs() * r / 10).abs() <= 1;
                let arch = y <= 36 && edge == r && (y - 34 + inside * inside / 39).abs() <= 1;
                if deck
                    || strut
                    || brace
                    || arch
                    || (edge == r && y % 10 == 0)
                    || (y >= 180 && edge <= 1)
                {
                    put(
                        (4284 + x) as u32,
                        (64 + y) as u32,
                        (3700 + z) as u32,
                        if deck { 83 } else { 82 },
                    );
                }
            }
        }
    }
    // Stepped Art Deco tower. Hollow floors and a slender antenna.
    for y in 0..186i32 {
        let w: i32 = match y {
            0..=17 => 30,
            18..=31 => 24,
            32..=45 => 20,
            46..=116 => 16,
            117..=128 => 13,
            129..=136 => 10,
            137..=144 => 7,
            145..=156 => 4,
            _ => 1,
        };
        for x in -w..=w {
            for z in -w..=w {
                let edge = x.abs().max(z.abs());
                let u = x.abs().min(z.abs());
                if edge < w
                    && y % 6 != 0
                    && !matches!(y, 17 | 31 | 45 | 116 | 128 | 136 | 144 | 156)
                {
                    continue;
                }
                let window = y > 3 && y < 144 && y % 6 >= 2 && u % 4 < 2 && u < w - 1;
                put(
                    (4390 + x) as u32,
                    (64 + y) as u32,
                    (3700 + z) as u32,
                    if y >= 145 {
                        84
                    } else if window {
                        74
                    } else if y % 6 == 0 {
                        46
                    } else {
                        43
                    },
                );
            }
        }
    }
    // Curved rampart with staggered battlements and three roofed watchtowers.
    for x in 4070..=4410i32 {
        let d = (x - 4070) % 160;
        let t = d.min(160 - d);
        let z0 = 3540 + (d - 80).clamp(-64, 64).pow(2) / 160;
        let h = 26 + t / 9;
        for z in -16..=16i32 {
            for y in 0..=59i32 {
                let b = z.abs();
                let edge = b.max(t);
                let wall = b <= 9 - y / 12 && y <= h;
                let parapet = b == 6 && y > h && y <= h + 3 + if x % 6 < 3 { 3 } else { 0 };
                let tower =
                    edge <= 12 && (y <= 32 || (y <= 45 && edge >= 10 && !(b.min(t) < 3 && y < 41)));
                let roof = edge <= 15 && (46..=54).contains(&y) && edge <= 15 - (y - 46);
                if wall || parapet || tower || roof {
                    put(
                        x as u32,
                        (64 + y) as u32,
                        (z0 + z) as u32,
                        if roof {
                            83
                        } else if y % 5 == 0 {
                            48
                        } else {
                            46
                        },
                    );
                }
            }
        }
    }
}

#[test]
fn district_roundtrip_and_sightlines() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = crate::vox_loader::load_set(&root, &[]).unwrap();
    let build = |workers| {
        let mut map = Map::fixture(&assets, workers).unwrap();
        map.add_district().unwrap();
        map.encode().unwrap()
    };
    let data = build(1);
    assert_eq!(data, build(8));
    let map = Map::decode(&data, &assets, 8).unwrap();
    let grid = bricks::BrickMap::build_near(&map, [4000, 4000], 550).unwrap();
    for (&id, page) in &map.scenery.pages {
        for (i, &m) in page.iter().enumerate() {
            if m == 0 {
                continue;
            }
            let x = (id % ROW as usize * 16 + i % 16) as u32;
            let z = (id % SLOTS / ROW as usize * 16 + (i / 16) % 16) as u32;
            let y = (id / SLOTS * 16 + i / 256) as u32;
            assert_eq!(map.voxel(x, y, z), m);
            assert_eq!(grid.voxel(x, y, z), m);
        }
    }
    let clear = |x, y, a, b| (a..=b).all(|z| grid.voxel(x, y, z) == AIR);
    for x in 4216..=4248 {
        assert_eq!(grid.voxel(x, 65, 3700), AIR);
    }
    assert!(clear(4130, 76, 3670, 3730));
    assert!(!clear(4153, 76, 3670, 3730));
    assert!(clear(4284, 68, 3655, 3745));
    assert!(!clear(4390, 76, 3660, 3740));
    assert!(!clear(3842, 68, 4148, 4168));
    assert!(!clear(4220, 75, 3510, 3590));
    assert_eq!(grid.voxel(3702, 58, 4288), 13);
    for z in [3768, 4000, 4232] {
        assert_eq!(grid.voxel(3714, 58, z), 13);
        assert_eq!(grid.voxel(3714, 61, z), AIR);
        assert_eq!(grid.voxel(3714, 64, z), ASPHALT);
        assert!(
            (3683..=3745).all(|x| map.surface(x, z).height == 64 && grid.voxel(x, 65, z) == AIR)
        );
    }
    assert_eq!(grid.voxel(3714, 72, 4249), 48);
}
