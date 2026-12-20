//! Editable structures carry their own geometry or a versioned procedural recipe.
use super::*;
use rustc_hash::FxHashSet;
pub(super) const MAX_FILE: usize = 24 + 7 * 4_000_000;
const MAX_PAGES: usize = 65536;
pub(super) struct Site {
    pub origin: [u32; 3],
    pub size: [u32; 3],
    pub model: Vec<u8>,
    pages: usize,
    pub recipe: u8,
}
fn cells(bytes: &[u8]) -> impl Iterator<Item = ([u32; 3], u8)> + '_ {
    bytes[24..].as_chunks::<7>().0.iter().map(|c| {
        (
            std::array::from_fn(|i| u32::from(u16::from_le_bytes([c[2 * i], c[2 * i + 1]]))),
            c[6],
        )
    })
}
impl Site {
    fn paint(&self, s: &mut district::Scenery) {
        let [x, base, z] = self.origin;
        let [w, h, d] = self.size;
        // Reserve even unoccupied columns in the footprint against later terrain edits.
        for i in x..x + w {
            for j in z..z + d {
                s.tops.insert(
                    i + j * SIDE,
                    Column {
                        height: (base - 1) as u16,
                        material: AIR,
                    },
                );
            }
        }
        // Replace only the exposed terrain cell. The original terrain stays
        // in the editor, so undo removes the finish without a terrain edit.
        // Recipes 6..9 retain the original footprint and add a closed door.
        let design = if self.recipe >= 6 {
            self.recipe - 4
        } else {
            self.recipe
        };
        if design >= 2 && base > 1 {
            for i in 0..w {
                for j in 0..d {
                    let dist = i.abs_diff(w / 2);
                    let mat = match design {
                        2 | 3 if i < 2 || j < 2 || i >= w - 2 || j >= d - 2 => 62,
                        2 | 3 if (i + 5 * (j / 3)).is_multiple_of(22) => 63,
                        2 | 3 => [66, 67, 66, 65, 66][(j / 3 % 5) as usize],
                        4 | 5 if dist == 11 && j > 20 && j < d - 3 => 44,
                        4 | 5 if i.is_multiple_of(24) || j.is_multiple_of(24) => 43,
                        _ => 46,
                    };
                    s.block(x + i, base - 1, z + j, mat);
                }
            }
        }
        if self.model.is_empty() {
            let mut put = |a, b, c, m| s.block(a, b, c, m);
            match design {
                0 => floors::legacy(&mut put, x, z, w, base, h),
                1 => floors::interior(&mut put, x, z, w, base, h),
                n => floors::estate(&mut put, x, z, w, base, h, n - 1),
            }
            if self.recipe >= 6 {
                for floor in (base..base + h).step_by(32) {
                    for j in z + w / 2 - 5..z + w / 2 + 5 {
                        for y in floor..floor + 20 {
                            put(x + w - 19, y, j, 68);
                        }
                    }
                }
            }
        } else {
            for ([a, b, c], m) in cells(&self.model) {
                s.block(x + a, base + b, z + c, m);
            }
        }
    }
}

impl Map {
    /// Paris stairs in recipe order: west X, north Z, ground slab Y,
    /// eave height, storey count and polygon index (all distances in cells).
    pub fn paris_stairs(&self) -> &[[u32; 6]] {
        &self.paris_stairs
    }

    /// Ground origin and cell dimensions for the top-down editor and cutaway.
    pub fn sites(&self) -> impl Iterator<Item = ([u32; 3], [u32; 3])> + '_ {
        self.sites.iter().map(|s| (s.origin, s.size))
    }
    /// The support system must not guess column positions for arbitrary imported models.
    pub fn floor_towers(&self) -> impl Iterator<Item = [u32; 5]> + '_ {
        self.sites.iter().filter(|s| s.model.is_empty()).map(|s| {
            let [x, y, z] = s.origin;
            [x, z, s.size[0], y, s.size[1]]
        })
    }
    /// Southwest cell, side in grid cells, number of 4 m storeys.
    pub fn place_floors(&mut self, x: u32, z: u32, w: u32, levels: u32) -> Result<(), String> {
        self.place_recipe(x, z, w, levels, 1)
    }
    /// Style 0 is the flat-roof tower, 1..4 are the furnished estate plans.
    pub fn place_estate(
        &mut self,
        x: u32,
        z: u32,
        w: u32,
        levels: u32,
        style: u8,
    ) -> Result<(), String> {
        if style > 4 {
            return Err("unknown building style".into());
        }
        self.place_recipe(x, z, w, levels, style + 1)
    }
    /// Style 0 keeps the open office. Residential and industrial interiors
    /// have a destructible door in their east partition.
    pub fn place_secured(
        &mut self,
        x: u32,
        z: u32,
        w: u32,
        levels: u32,
        style: u8,
    ) -> Result<(), String> {
        match style {
            0 => self.place_floors(x, z, w, levels),
            1..=4 => self.place_recipe(x, z, w, levels, style + 5),
            _ => Err("unknown secured style".into()),
        }
    }
    pub fn pitched_roof(&self, x: u32, z: u32) -> bool {
        self.sites
            .iter()
            .any(|s| s.recipe >= 2 && s.origin[0] == x && s.origin[2] == z)
    }
    pub(super) fn place_recipe(
        &mut self,
        x: u32,
        z: u32,
        w: u32,
        levels: u32,
        recipe: u8,
    ) -> Result<(), String> {
        if recipe > 9
            || (recipe >= 2 && w < 96)
            || !(64..=160).contains(&w)
            || !(1..=128).contains(&levels)
        {
            return Err("invalid floor plan".into());
        }
        self.place_site(x, z, [w, levels * 32, w], Vec::new(), recipe)
    }
    /// Embed a bounded, Y-up 125 mm sparse asset; the source file is not needed on reload.
    pub fn place_import(&mut self, x: u32, z: u32, data: Vec<u8>) -> Result<(), String> {
        if !(31..=MAX_FILE).contains(&data.len()) || &data[..8] != b"VXHIGH01" {
            return Err("bad tower file".into());
        }
        let [w, h, d, n]: [u32; 4] = std::array::from_fn(|i| {
            u32::from_le_bytes(data[8 + i * 4..12 + i * 4].try_into().unwrap())
        });
        if data.len() != 24 + 7 * n as usize {
            return Err("invalid tower count".into());
        }
        self.place_site(x, z, [w, h, d], data, 0)
    }
    fn place_site(
        &mut self,
        x: u32,
        z: u32,
        size: [u32; 3],
        model: Vec<u8>,
        recipe: u8,
    ) -> Result<(), String> {
        let [w, h, d] = size;
        if self.sites.len() >= 16
            || self.skyline
            || !self.towers.is_empty()
            || (self.sites.is_empty() && !self.scenery.pages.is_empty())
            || !(1..=1024).contains(&w)
            || !(1..=1024).contains(&d)
            || !(1..=BUILDING_HEIGHT).contains(&h)
            || x > SIDE - w
            || z > SIDE - d
        {
            return Err("invalid building site".into());
        }
        let base = u32::from(self.column(x, z).height) + 1;
        for a in x..x + w {
            for b in z..z + d {
                if self.column(a, b).height as u32 + 1 != base
                    || self.building_at(a, b).is_some()
                    || self.scenery.tops.contains_key(&(a + SIDE * b))
                {
                    return Err("site not clear and level".into());
                }
            }
        }
        let budget = MAX_PAGES - self.sites.iter().map(|s| s.pages).sum::<usize>();
        let pages = if model.is_empty() {
            ((x % 16 + w).div_ceil(16)
                * (z % 16 + d).div_ceil(16)
                * ((base % 16 + h).div_ceil(16)
                    + u32::from(recipe >= 2 && base.is_multiple_of(16)))) as usize
        } else {
            if self.sites.iter().map(|s| s.model.len()).sum::<usize>() + model.len() > 2 * MAX_FILE
            {
                return Err("asset byte budget".into());
            }
            let mut touched = FxHashSet::default();
            let mut last = None;
            for (p, m) in cells(&model) {
                if p[0] >= w
                    || p[1] >= h
                    || p[2] >= d
                    || !(2..=223).contains(&m)
                    || last.is_some_and(|q| p <= q)
                {
                    return Err("invalid or unordered tower cell".into());
                }
                last = Some(p);
                touched.insert([(x + p[0]) / 16, (base + p[1]) / 16, (z + p[2]) / 16]);
                if touched.len() > budget {
                    return Err("asset page budget".into());
                }
            }
            touched.len()
        };
        if pages > budget {
            return Err("tower page budget".into());
        }
        self.commit(Edit::Site(Some(Site {
            origin: [x, base, z],
            size,
            model,
            pages,
            recipe,
        })));
        Ok(())
    }
    pub(super) fn switch_site(&mut self, item: &mut Option<Site>) {
        if let Some(site) = item.take() {
            site.paint(&mut self.scenery);
            self.sites.push(site);
        } else {
            *item = self.sites.pop();
            self.scenery = Default::default();
            for s in &self.sites {
                s.paint(&mut self.scenery);
            }
        }
    }
}
#[test]
fn mixed_sites_save_undo_and_validate() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = crate::vox_loader::load_set(&root, &[]).unwrap();
    let mut map = Map::new(&assets, 8).unwrap();
    map.place_recipe(512, 512, 96, 2, 0).unwrap();
    let old = map.encode().unwrap();
    let old_map = Map::decode(&old, &assets, 1).unwrap();
    assert_eq!(old_map.sites[0].recipe, 0);
    assert_eq!(old_map.encode().unwrap(), old);
    map.place_floors(320, 320, 80, 5).unwrap();
    let mut data = b"VXHIGH01".to_vec();
    for n in [1u32, 4096, 1, 2] {
        data.extend(n.to_le_bytes());
    }
    data.extend([0, 0, 0, 0, 0, 0, 42, 0, 0, 255, 15, 0, 0, 46]);
    assert!(map.place_import(320, 321, data.clone()).is_err());
    let mut bad = data.clone();
    // Second record, Y field. Set both little-endian bytes to one past the last layer.
    let offset = 24 + 7 + 2;
    bad[offset..offset + 2].copy_from_slice(&4096u16.to_le_bytes());
    assert!(map.place_import(10, 10, bad).is_err());
    map.place_import(10, 10, data).unwrap();
    let bytes = map.encode().unwrap();
    assert_eq!(map.voxel(10, 4160, 10), 46);
    assert!(map.undo());
    assert_eq!(map.voxel(10, 4160, 10), 0);
    assert!(map.redo());
    assert_eq!(map.encode().unwrap(), bytes);
    let loaded = Map::decode(&bytes, &assets, 1).unwrap();
    assert_eq!(loaded.encode().unwrap(), bytes);
    assert_eq!(loaded.floor_towers().count(), 2);
    assert_eq!(loaded.sites[0].recipe, 0);
    assert_eq!(loaded.sites[1].recipe, 1);
    assert!(map.place_estate(800, 800, 95, 1, 1).is_err());
    assert!(map.place_estate(800, 800, 96, 1, 255).is_err());
    for k in 1..=4 {
        map.place_estate(800 + u32::from(k) * 160, 800, 96, 2, k)
            .unwrap();
    }
    let sample = [1485, 64, 845];
    assert_eq!(map.voxel(sample[0], sample[1], sample[2]), 46);
    assert!(map.undo());
    assert_eq!(map.voxel(sample[0], sample[1], sample[2]), FLAT.material);
    assert!(map.redo());
    map.place_secured(1800, 800, 112, 2, 2).unwrap();
    let full = map.encode().unwrap();
    let newer = Map::decode(&full, &assets, 1).unwrap();
    assert_eq!(newer.encode().unwrap(), full);
    assert_eq!(newer.voxel(1893, 97, 856), 68);
    assert_eq!(newer.voxel(1197, 97, 848), AIR);
    let image = bricks::BrickMap::build_near(&newer, [1250, 848], 400).unwrap();
    for x in [1005, 1165, 1325, 1485] {
        assert_eq!(image.voxel(x, 64, 845), newer.voxel(x, 64, 845));
        assert_ne!(image.voxel(x, 64, 845), FLAT.material);
    }
    for k in 1..=4 {
        let x = 800 + k * 160;
        assert!(newer.pitched_roof(x, 800));
        for i in 0..96 {
            for y in 65..129 {
                assert_eq!(newer.voxel(x + i, y, 800), map.voxel(x + i, y, 800));
            }
        }
    }
    assert_eq!(loaded.voxel(10, 4160, 10), 46);
}
