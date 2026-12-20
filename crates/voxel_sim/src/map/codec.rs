//! V1 is little endian. LZ4 blocks have a fixed 768-byte decoded size.
//! Only canonical non-default tiles are stored, in row-major order.
use super::*;
use lz4_flex::block::{compress, decompress_into};
use rayon::prelude::*;

const MAGIC: &[u8; 8] = b"VXMAP\r\n\x1a";
const VERSION: u16 = 1;
const LZ4: u8 = 1;
const SCALE_MM: u16 = 125;
const RAW: usize = AREA * 3;

// FNV-1a for stable content identity and accidental corruption detection.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

pub(super) fn rules(assets: &AssetSet) -> u64 {
    let mut bytes = b"v1:bedrock-at-zero;soil-fill;terrain-2..37;gravel-footing;cw-xz".to_vec();
    bytes.extend(BASE_HEIGHT.to_le_bytes());
    bytes.extend([BEDROCK, DIRT, GRAVEL, GRASS]);
    // The original v1 map identity implies the frozen baseline material rules.
    // A physics override must never silently replay against that identity.
    let rules = assets.material_palette.rules_digest();
    if rules != crate::vox_loader::BASE_RULES_DIGEST {
        bytes.extend(b"m2:material-rules");
        bytes.extend(rules.to_le_bytes());
    }
    for rgba in &assets.material_palette.rgb_roughness() {
        bytes.extend(rgba);
    }
    bytes.extend((assets.materials.len() as u32).to_le_bytes());
    for (&id, values) in &assets.materials {
        bytes.push(id);
        bytes.extend((values.len() as u32).to_le_bytes());
        for (key, value) in values {
            for s in [key, value] {
                bytes.extend((s.len() as u64).to_le_bytes());
                bytes.extend(s.as_bytes());
            }
        }
    }
    for dim in assets.building.size {
        bytes.extend(dim.to_le_bytes());
    }
    bytes.extend(&assets.building.cells);
    checksum(&bytes)
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let (data, rest) = self.0.split_at_checked(n).ok_or("truncated map")?;
        self.0 = rest;
        Ok(data)
    }
    fn read<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.take(N)?.try_into().map_err(|_| "truncated map".into())
    }
}

fn unpack(data: &[u8]) -> Result<Box<[Column; AREA]>, String> {
    let mut raw = [0; RAW];
    if decompress_into(data, &mut raw).map_err(|e| format!("LZ4: {e}"))? != RAW {
        return Err("wrong decoded tile length".into());
    }
    let mut tile = Box::new([FLAT; AREA]);
    for (col, bytes) in tile.iter_mut().zip(raw.as_chunks::<3>().0) {
        let height = u16::from_le_bytes([bytes[0], bytes[1]]);
        let material = bytes[2];
        if !(1..TERRAIN_HEIGHT as u16).contains(&height) || !(2..=37).contains(&material) {
            return Err("invalid terrain height or material".into());
        }
        *col = Column { height, material };
    }
    if *tile == [FLAT; AREA] {
        return Err("redundant default tile".into());
    }
    Ok(tile)
}

impl Map {
    /// Serialize a complete .vmap without persisting undo/redo or worker settings.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let raised = self
            .buildings
            .iter()
            .any(|b| b.y + self.model.size[1] > TERRAIN_HEIGHT);
        let mut out = MAGIC.to_vec();
        // A 0x601 recipe must reproduce the original collision geometry.
        let highest = self.sites.iter().map(|s| s.recipe).max().unwrap_or(0);
        let tagged = highest != 0;
        out.extend(
            if !self.sites.is_empty() {
                match highest {
                    0 => 0x601,
                    1 => 0x602,
                    2..=5 => 0x603,
                    _ => 0x604,
                }
            } else if self.paris {
                if raised { 0x509 } else { 0x405 }
            } else if self.rural {
                if raised { 0x505 } else { 0x402 }
            } else if self.skyline {
                if self.scenery.bridges { 0x507 } else { 0x501 }
            } else if !self.towers.is_empty() {
                0x502
            } else if raised {
                if self.scenery.pages.is_empty() {
                    0x503
                } else if self.scenery.bridges {
                    0x506
                } else {
                    0x504
                }
            } else if self.scenery.pages.is_empty() {
                VERSION
            } else if self.scenery.bridges {
                0x403
            } else {
                0x401
            }
            .to_le_bytes(),
        );
        out.extend([LZ4, TILE as u8]);
        let extent = if !self.sites.is_empty() || raised || self.skyline || !self.towers.is_empty()
        {
            HEIGHT
        } else {
            TERRAIN_HEIGHT
        };
        for dim in [SIDE, SIDE, extent] {
            out.extend(dim.to_le_bytes());
        }
        out.extend(SCALE_MM.to_le_bytes());
        out.extend(self.rules.to_le_bytes());
        out.extend((self.changed as u32).to_le_bytes());
        out.extend((self.buildings.len() as u16).to_le_bytes());
        if !self.towers.is_empty() {
            out.extend((self.towers.len() as u16).to_le_bytes());
            for tower in &self.towers {
                for v in tower {
                    out.extend(v.to_le_bytes());
                }
            }
        }

        if !self.sites.is_empty() {
            out.extend((self.sites.len() as u16).to_le_bytes());
            for s in &self.sites {
                if tagged {
                    out.push(s.recipe);
                }
                for v in [
                    s.origin[0],
                    s.origin[2],
                    s.size[0],
                    s.size[1],
                    s.size[2],
                    s.model.len() as u32,
                ] {
                    out.extend(v.to_le_bytes());
                }
                out.extend(&s.model);
            }
        }
        const BATCH: usize = 4096;
        let parts: Vec<_> = self.pool.install(|| {
            self.terrain
                .par_chunks(BATCH)
                .enumerate()
                .map(|(batch, group)| {
                    let mut bytes = Vec::new();
                    for (i, tile) in group.iter().enumerate() {
                        let Some(tile) = tile else { continue };
                        let mut raw = [0; RAW];
                        for (dst, col) in raw.as_chunks_mut::<3>().0.iter_mut().zip(tile.iter()) {
                            dst[..2].copy_from_slice(&col.height.to_le_bytes());
                            dst[2] = col.material;
                        }
                        let packed = compress(&raw);
                        bytes.extend(((batch * BATCH + i) as u32).to_le_bytes());
                        bytes.extend((packed.len() as u16).to_le_bytes());
                        bytes.extend(packed);
                    }
                    bytes
                })
                .collect()
        });
        let extra = parts.iter().map(Vec::len).sum::<usize>() + self.buildings.len() * 9 + 8;
        out.try_reserve(extra).map_err(|e| e.to_string())?;
        for bytes in parts {
            out.extend(bytes);
        }
        for b in &self.buildings {
            out.extend(b.x.to_le_bytes());
            out.extend(b.z.to_le_bytes());
            out.push(b.rotation);
        }
        out.extend(checksum(&out).to_le_bytes());
        Ok(out)
    }

    /// Validate schema, assets, lengths, tile contents and placement before
    /// returning a new world. Failure never changes the caller's active map.
    pub fn decode(data: &[u8], assets: &AssetSet, workers: usize) -> Result<Self, String> {
        let split = data.len().checked_sub(8).ok_or("truncated map")?;
        let (body, tail) = data.split_at(split);
        let mut input = Reader(body);
        if &input.read::<8>()? != MAGIC {
            return Err("wrong map magic".into());
        }
        let version = u16::from_le_bytes(input.read()?);
        if !matches!(version, VERSION | 0x401..=0x403 | 0x405 | 0x501..=0x507 | 0x509 | 0x601..=0x604)
        {
            return Err(format!("map format_version {version}, expected {VERSION}"));
        }
        if input.read::<2>()? != [LZ4, TILE as u8] {
            return Err("unsupported codec or tile size".into());
        }
        let extent = if version >= 0x501 {
            HEIGHT
        } else {
            TERRAIN_HEIGHT
        };
        for dim in [SIDE, SIDE, extent] {
            if u32::from_le_bytes(input.read()?) != dim {
                return Err("incompatible map dimensions".into());
            }
        }
        if u16::from_le_bytes(input.read()?) != SCALE_MM {
            return Err("incompatible voxel scale".into());
        }
        let found = u64::from_le_bytes(input.read()?);
        let expected = rules(assets);
        if found != expected {
            return Err(format!(
                "palette_rules_hash {found:016x}, expected {expected:016x}"
            ));
        }
        let n = u32::from_le_bytes(input.read()?) as usize;
        let buildings = u16::from_le_bytes(input.read()?) as usize;
        if n > SLOTS || input.0.len() < n * 7 + buildings * 9 {
            return Err("invalid tile or workshop count".into());
        }
        if tail != checksum(body).to_le_bytes() {
            return Err("map checksum mismatch".into());
        }
        let mut towers = Vec::new();
        if version == 0x502 {
            let count = u16::from_le_bytes(input.read()?);
            if !(1..=16).contains(&count) {
                return Err("bad tower count".into());
            }
            for _ in 0..count {
                let mut spec = [0; 4];
                for v in &mut spec {
                    *v = u32::from_le_bytes(input.read()?);
                }
                towers.push(spec);
            }
        }
        let mut sites = Vec::new();
        if version >= 0x601 {
            let count = u16::from_le_bytes(input.read()?);
            if !(1..=16).contains(&count) {
                return Err("invalid site count".into());
            }
            for _ in 0..count {
                let recipe = if version >= 0x602 {
                    input.read::<1>()?[0]
                } else {
                    0
                };
                let mut spec = [0; 6];
                for v in &mut spec {
                    *v = u32::from_le_bytes(input.read()?);
                }
                if spec[5] as usize > sites::MAX_FILE {
                    return Err("invalid asset length".into());
                }
                if recipe > 9
                    || (version < 0x604 && recipe > 5)
                    || (version < 0x603 && recipe > 1)
                    || (recipe != 0 && spec[5] != 0)
                {
                    return Err("invalid floor recipe".into());
                }
                sites.push((recipe, spec, input.take(spec[5] as usize)?));
            }
        }
        let mut records = Vec::with_capacity(n);
        let mut previous = None;
        for _ in 0..n {
            let id = u32::from_le_bytes(input.read()?) as usize;
            let len = u16::from_le_bytes(input.read()?) as usize;
            if id >= SLOTS || previous.is_some_and(|p| p >= id) || !(1..=1024).contains(&len) {
                return Err("invalid tile ID, order or LZ4 block length".into());
            }
            records.push((id, input.take(len)?));
            previous = Some(id);
        }
        if input.0.len() != buildings * 9 {
            return Err("unexpected workshop payload length".into());
        }
        let mut map = Self::new(assets, workers)?;
        let tiles: Result<Vec<_>, String> = map.pool.install(|| {
            records
                .par_iter()
                .map(|&(id, bytes)| {
                    unpack(bytes)
                        .map(|tile| (id, tile))
                        .map_err(|e| format!("tile {id}: {e}"))
                })
                .collect()
        });
        for (id, tile) in tiles? {
            map.terrain[id] = Some(tile);
        }
        map.changed = n;
        for _ in 0..buildings {
            let x = u32::from_le_bytes(input.read()?);
            let z = u32::from_le_bytes(input.read()?);
            map.place(x, z, input.read::<1>()?[0])?;
        }
        if matches!(version, 0x405 | 0x509) {
            map.fill_paris()?;
        }
        if matches!(version, 0x401 | 0x403 | 0x504 | 0x506) {
            map.install_district(matches!(version, 0x403 | 0x506))?;
        }
        if matches!(version, 0x402 | 0x505) {
            nature::install_rural(&mut map)?;
        }
        if matches!(version, 0x501 | 0x507) {
            map.install_skyline(version == 0x507)?;
        }
        for [x, z, width, height] in towers {
            map.place_tower(x, z, width, height)?;
        }
        for (recipe, [x, z, w, h, d, _], data) in sites {
            if data.is_empty() {
                if w != d || h % 32 != 0 {
                    return Err("invalid storeys".into());
                }
                map.place_recipe(x, z, w, h / 32, recipe)?;
            } else {
                map.place_import(x, z, data.to_vec())?;
                if map.sites.last().map(|s| s.size) != Some([w, h, d]) {
                    return Err("bad model bounds".into());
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
    fn reject_bad_lz4_short_output_and_reserved_materials() {
        assert!(unpack(&[0]).is_err());
        assert!(unpack(&compress(&[0; RAW - 1])).is_err());
        let mut raw = [0; RAW];
        for col in raw.as_chunks_mut::<3>().0 {
            col.copy_from_slice(&[64, 0, GRASS]);
        }
        assert!(unpack(&compress(&raw)).is_err());
        for invalid in [[0, 0, GRASS], [0, 2, GRASS], [64, 0, BEDROCK], [1, 0, 224]] {
            raw[..3].copy_from_slice(&invalid);
            assert!(unpack(&compress(&raw)).is_err());
        }
        raw[..3].copy_from_slice(&[1, 0, SAND]);
        assert_eq!(unpack(&compress(&raw)).unwrap()[0].height, 1);
    }
}
