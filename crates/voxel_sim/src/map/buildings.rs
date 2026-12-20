use super::*;

pub(super) fn roof_cache(model: &Model) -> Result<Vec<Column>, String> {
    let [w, h, d] = model.size;
    if !model.size.iter().all(|n| (1..=80).contains(n))
        || model.cells.len() != (w * h * d) as usize
        || model.cells.contains(&BEDROCK)
        || !model.cells.iter().any(|&v| v != AIR)
    {
        return Err("invalid workshop dimensions, empty model or reserved bedrock".into());
    }
    let mut roofs = vec![EMPTY; (w * d) as usize];
    for z in 0..d {
        for x in 0..w {
            for y in (0..h).rev() {
                let material = model.cells[(x + w * (y + h * z)) as usize];
                if material != AIR {
                    roofs[(x + z * w) as usize] = Column {
                        height: y as u16,
                        material,
                    };
                    break;
                }
            }
        }
    }
    Ok(roofs)
}

impl Building {
    fn cells(self) -> impl Iterator<Item = (u32, u32)> {
        let x = self.x - self.width / 2;
        let z = self.z - self.depth / 2;
        (z..z + self.depth).flat_map(move |row| (x..x + self.width).map(move |col| (col, row)))
    }

    pub(crate) fn original(self, x: u32, z: u32) -> (u32, u32) {
        let u = x + self.width / 2 - self.x;
        let v = z + self.depth / 2 - self.z;
        match self.rotation {
            0 => (u, v),
            1 => (v, self.width - 1 - u),
            2 => (self.width - 1 - u, self.depth - 1 - v),
            _ => (self.depth - 1 - v, u),
        }
    }
}

impl Map {
    /// Stable insertion order; IDs are indices into this slice.
    pub fn buildings(&self) -> &[Building] {
        &self.buildings
    }

    /// Find the workshop whose rectangular footprint covers this column.
    pub fn building_at(&self, x: u32, z: u32) -> Option<usize> {
        if x >= SIDE || z >= SIDE {
            return None;
        }
        let (id, cell) = address(x, z);
        usize::from(self.occupancy[id].as_ref()?[cell]).checked_sub(1)
    }

    /// Top-down sample including model roofs. No scan along Y.
    pub fn surface(&self, x: u32, z: u32) -> Column {
        if let Some(&top) = self.scenery.tops.get(&(x + SIDE * z)) {
            return if top.material == AIR {
                self.column(x, z)
            } else {
                top
            };
        }
        if let Some(index) = self.building_at(x, z) {
            let b = self.buildings[index];
            let (u, v) = b.original(x, z);
            let mut roof = self.roofs[(u + v * self.model.size[0]) as usize];
            if roof.material != AIR {
                roof.height += b.y as u16;
                return roof;
            }
        }
        self.column(x, z)
    }

    /// Exact palette ID at an XYZ coordinate. A gravel footing supports the
    /// occupied base of a placed model on uneven terrain.
    pub fn voxel(&self, x: u32, y: u32, z: u32) -> u8 {
        if x >= SIDE || z >= SIDE || y >= HEIGHT {
            return AIR;
        }
        if y == 0 {
            return BEDROCK;
        }
        let col = self.column(x, z);
        if y <= u32::from(col.height) {
            return if y == u32::from(col.height) {
                let finish = if self.sites.is_empty() {
                    AIR
                } else {
                    self.scenery.at(x, y, z)
                };
                if finish == AIR { col.material } else { finish }
            } else {
                DIRT
            };
        }
        let Some(index) = self.building_at(x, z) else {
            return self.scenery.at(x, y, z);
        };
        let b = self.buildings[index];
        let [w, h, _] = self.model.size;
        if y >= b.y + h {
            return AIR;
        }
        let (u, v) = b.original(x, z);
        let cell = self.model.cells[(u + w * (y.saturating_sub(b.y) + h * v)) as usize];
        if y < b.y && cell != AIR { GRAVEL } else { cell }
    }

    fn plan(&self, x: u32, z: u32, rotation: u8, own: Option<usize>) -> Result<Building, String> {
        if rotation > 3 || x >= SIDE || z >= SIDE {
            return Err("invalid workshop position or rotation".into());
        }
        let [w, h, d] = self.model.size;
        let (width, depth) = if rotation.is_multiple_of(2) {
            (w, d)
        } else {
            (d, w)
        };
        if x < width / 2
            || z < depth / 2
            || x + width.div_ceil(2) > SIDE
            || z + depth.div_ceil(2) > SIDE
        {
            return Err("workshop crosses map edge".into());
        }
        let mut b = Building {
            x,
            y: 0,
            z,
            rotation,
            width,
            depth,
        };
        for (cx, cz) in b.cells() {
            if self.scenery.tops.contains_key(&(cx + SIDE * cz)) {
                return Err("occupied district site".into());
            }
            if let Some(i) = self.building_at(cx, cz)
                && Some(i) != own
            {
                return Err("occupied workshop site".into());
            }
            b.y = b.y.max(u32::from(self.column(cx, cz).height) + 1);
        }
        if b.y + h > HEIGHT {
            return Err("workshop exceeds map height".into());
        }
        Ok(b)
    }

    fn mark(&mut self, building: Building, tag: u16) {
        for (x, z) in building.cells() {
            let (id, cell) = address(x, z);
            self.occupancy[id].get_or_insert_with(|| Box::new([0; AREA]))[cell] = tag;
        }
        if tag == 0 {
            let x0 = building.x - building.width / 2;
            let z0 = building.z - building.depth / 2;
            for row in z0 / TILE..=(z0 + building.depth - 1) / TILE {
                for col in x0 / TILE..=(x0 + building.width - 1) / TILE {
                    let entry = &mut self.occupancy[(row * ROW + col) as usize];
                    if entry
                        .as_ref()
                        .is_some_and(|tags| tags.iter().all(|&v| v == 0))
                    {
                        *entry = None;
                    }
                }
            }
        }
    }

    // Appends, rotations and their inverses only. A removed item is always last.
    pub(super) fn replace_building(
        &mut self,
        index: usize,
        item: Option<Building>,
    ) -> Option<Building> {
        let old = self.buildings.get(index).copied();
        if let Some(previous) = old {
            self.mark(previous, 0);
        }
        if let Some(building) = item {
            if old.is_some() {
                self.buildings[index] = building;
            } else {
                self.buildings.push(building);
            }
            self.mark(building, (index + 1) as u16);
        } else {
            self.buildings.pop();
        }
        old
    }

    /// Place the loaded VOX workshop at center (x,z) with 0..=3 clockwise turns.
    pub fn place(&mut self, x: u32, z: u32, rotation: u8) -> Result<usize, String> {
        let index = self.buildings.len();
        if index == u16::MAX as usize {
            return Err("workshop index exhausted".into());
        }
        let b = self.plan(x, z, rotation, None)?;
        self.commit(Edit::Building(index, Some(b)));
        Ok(index)
    }

    /// Rotate in place. Overlap and bounds are checked before changing any cell.
    pub fn rotate(&mut self, index: usize) -> Result<(), String> {
        let b = self.buildings.get(index).ok_or("no such workshop")?;
        let next = self.plan(b.x, b.z, (b.rotation + 1) % 4, Some(index))?;
        self.commit(Edit::Building(index, Some(next)));
        Ok(())
    }
}
