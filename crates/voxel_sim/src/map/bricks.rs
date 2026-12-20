//! M1-08 immutable, GPU-ready snapshot. Only the merge assigns physical slots.
use super::{AIR, AREA, BEDROCK, DIRT, FLAT, HEIGHT, Map, ROW, SIDE, SLOTS, TILE};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};

/// Hard limit of 3,125 MiB for 4 KiB slots.
pub const MAX_DENSE: usize = 800_000;
/// A non-air homogeneous brick stores the material in bits 0..7.
pub const UNIFORM: u32 = 1 << 30;
/// A mixed brick stores a zero-based slot in the low 30 bits.
pub const DENSE: u32 = 2 << 30;
/// Extract the payload of an encoded grid entry. Zero denotes an empty brick.
pub const MASK: u32 = UNIFORM - 1;
// Retain the wire layout of the original 64 m slab. Directory words are
// absolute offsets into entries, not material references.
const LAYERS: usize = 32;
const EXTRA: usize = 256;
const UPPER_BATCH: usize = 96;
const INDEX_BUDGET: usize = 99_999_999 / size_of::<u32>();
const _: () = assert!(HEIGHT as usize == (LAYERS + EXTRA) * TILE as usize);
const GRID: usize = SLOTS * LAYERS;
const BATCH: usize = 1024;
type Page = [u8; AREA * TILE as usize];

/// Counts for the complete index grid, including culled entries in a near view.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct BrickStats {
    /// Air or outside the submitted rectangle.
    pub empty: usize,
    /// Homogeneous non-air bricks.
    pub uniform: usize,
    /// Logical references to mixed bricks, with duplicates.
    pub dense: usize,
    /// Physical, immutable, byte-distinct 4 KiB payloads.
    pub slots: usize,
}

/// Read-only render image. Rebuild after editing, since many entries may share a slot.
pub struct BrickMap {
    /// Base slab, then (only for tall maps) a tile directory and upper columns.
    /// Use entry_index to translate bx + 500 * (bz + 500 * by).
    pub entries: Vec<u32>,
    /// Local cell addresses: x + 16 * (z + 16 * y).
    pub dense: Vec<[u8; 4096]>,
    /// Logical and physical occupancy at build time.
    pub stats: BrickStats,
}

// Most columns share the bedrock floor and untouched grass sheet. Materialize
// those two only on first use, even if all 250,000 tiles refer to both.
enum Layer {
    Direct(u32),
    Common(usize),
    Mixed(u64, Box<Page>),
}

fn fingerprint(bytes: &Page) -> u64 {
    let mut h = FxHasher::default();
    bytes.hash(&mut h);
    h.finish()
}

fn project<const N: usize>(map: &Map, id: usize, start: usize) -> ([Layer; N], bool) {
    let terrain = map.terrain[id].as_deref();
    let tenants = map.occupancy[id].as_deref();
    let (low, mut high) = terrain.map_or((FLAT.height, FLAT.height), |cols| {
        cols.iter().fold((u16::MAX, 0), |(lo, hi), col| {
            (lo.min(col.height), hi.max(col.height))
        })
    });
    if let Some(tags) = tenants {
        for &tag in tags {
            if tag != 0 {
                let base = map.buildings[tag as usize - 1].y;
                high = high.max((base + map.model.size[1] - 1) as u16);
            }
        }
    }
    let scenery = map.scenery.heights.get(&id);
    if let Some(&top) = scenery {
        high = high.max(top);
    }
    let x0 = id as u32 % ROW * TILE;
    let z0 = id as u32 / ROW * TILE;
    let layers = std::array::from_fn(|offset| {
        let by = start + offset;
        let y0 = by as u32 * TILE;
        if y0 > u32::from(high) {
            return Layer::Direct(0);
        }
        // There is no terrain above the base slab. Gaps between tower
        // floors require neither a temporary 4 KiB page nor a cell scan.
        if by >= LAYERS && tenants.is_none() {
            return match map.scenery.pages.get(&(id + by * SLOTS)) {
                Some(extra) => classify(extra.clone()),
                None => Layer::Direct(0),
            };
        }
        if y0 + TILE <= u32::from(low) {
            return if by == 0 {
                Layer::Common(0)
            } else {
                Layer::Direct(UNIFORM | u32::from(DIRT))
            };
        }
        if scenery.is_none() && terrain.is_none() && tenants.is_none() {
            return Layer::Common(1);
        }
        let mut page = Box::new([AIR; 4096]);
        for (row, plane) in page.as_chunks_mut::<AREA>().0.iter_mut().enumerate() {
            let y = y0 + row as u32;
            if y > u32::from(high) {
                break;
            }
            if y == 0 {
                plane.fill(BEDROCK);
            } else if y < u32::from(low) {
                plane.fill(DIRT);
            } else {
                for (i, out) in plane.iter_mut().enumerate() {
                    let col = terrain.map_or(FLAT, |t| t[i]);
                    *out = if y < u32::from(col.height) {
                        DIRT
                    } else if y == u32::from(col.height) {
                        col.material
                    } else if tenants.is_some_and(|tags| tags[i] != 0) {
                        // The authoritative lookup includes rotations, cavities and footings.
                        map.voxel(x0 + i as u32 % TILE, y, z0 + i as u32 / TILE)
                    } else {
                        AIR
                    };
                }
            }
        }
        if scenery.is_some()
            && let Some(extra) = map.scenery.pages.get(&(id + by * SLOTS))
        {
            for (out, &m) in page.iter_mut().zip(extra.iter()) {
                if m != 0 {
                    *out = m;
                }
            }
        }
        classify(page)
    });
    (layers, usize::from(high) >= LAYERS * TILE as usize)
}

fn classify(page: Box<Page>) -> Layer {
    let mat = page[0];
    if page.iter().all(|&v| v == mat) {
        Layer::Direct(if mat == AIR {
            0
        } else {
            UNIFORM | u32::from(mat)
        })
    } else {
        Layer::Mixed(fingerprint(&page), page)
    }
}

#[derive(Default)]
struct Pool {
    slots: Vec<Page>,
    lookup: FxHashMap<u64, Vec<u32>>,
    common: [Option<u32>; 2],
}

impl Pool {
    fn intern(&mut self, key: u64, data: &Page, limit: usize) -> Result<u32, String> {
        let bucket = self.lookup.entry(key).or_default();
        // Hash collisions do not imply material equality.
        for &slot in bucket.iter() {
            if self.slots[slot as usize] == *data {
                return Ok(DENSE | slot);
            }
        }
        let n = self.slots.len();
        if n >= limit {
            return Err(format!(
                "brick pool full ({limit} slots), reduce view radius"
            ));
        }
        if n == self.slots.capacity() {
            self.slots
                .try_reserve_exact(n.max(64).min(limit - n))
                .map_err(|e| format!("cannot grow brick pool: {e}"))?;
        }
        self.slots.push(*data);
        bucket.push(n as u32);
        Ok(DENSE | n as u32)
    }

    fn encode(&mut self, layer: Layer) -> Result<u32, String> {
        match layer {
            Layer::Direct(word) => Ok(word),
            Layer::Mixed(key, data) => self.intern(key, &data, MAX_DENSE),
            Layer::Common(i) => {
                if let Some(word) = self.common[i] {
                    return Ok(word);
                }
                let mut data = [if i == 0 { DIRT } else { AIR }; 4096];
                data[..AREA].fill(if i == 0 { BEDROCK } else { FLAT.material });
                let word = self.intern(fingerprint(&data), &data, MAX_DENSE)?;
                self.common[i] = Some(word);
                Ok(word)
            }
        }
    }
}

impl BrickMap {
    /// Encode all 1 km², returning an error rather than publishing a partial image.
    pub fn build(map: &Map) -> Result<Self, String> {
        Self::region(map, 0..ROW, 0..ROW)
    }

    /// Cull distant tiles for a bounded fallback. Includes whole 16² tiles intersecting
    /// the inclusive XZ square. Rebuild before moving the view beyond that square.
    pub fn build_near(map: &Map, [x, z]: [u32; 2], radius_voxels: u32) -> Result<Self, String> {
        if x >= SIDE || z >= SIDE {
            return Err("brick view center outside world".into());
        }
        let span = |v: u32| {
            v.saturating_sub(radius_voxels) / TILE
                ..v.saturating_add(radius_voxels).min(SIDE - 1) / TILE + 1
        };
        Self::region(map, span(x), span(z))
    }

    fn region(
        map: &Map,
        xs: std::ops::Range<u32>,
        zs: std::ops::Range<u32>,
    ) -> Result<Self, String> {
        let ids: Vec<_> = zs
            .flat_map(|z| xs.clone().map(move |x| (z * ROW + x) as usize))
            .collect();
        let mut entries = vec![0; GRID];
        let mut pool = Pool::default();
        let mut stats = BrickStats::default();
        // At most 1024 * 32 candidate payloads in flight. Only completed batches
        // enter the canonical Z/X/Y merge; worker completion order is immaterial.
        let mut tall = Vec::new();
        let mut columns = Vec::with_capacity(BATCH);
        for batch in ids.chunks(BATCH) {
            map.pool().install(|| {
                batch
                    .par_iter()
                    .map(|&id| project::<LAYERS>(map, id, 0))
                    .collect_into_vec(&mut columns);
            });
            for (&id, (column, high)) in batch.iter().zip(columns.drain(..)) {
                if high {
                    tall.push(id);
                }
                for (by, layer) in column.into_iter().enumerate() {
                    let word = pool.encode(layer)?;
                    entries[id + by * SLOTS] = word;
                    if word & DENSE != 0 {
                        stats.dense += 1;
                    } else if word != 0 {
                        stats.uniform += 1;
                    }
                }
            }
        }
        if !tall.is_empty() {
            // Same ordered merge as the base. Limit scratch to 96 MiB of
            // candidate pages even if every floor has a different layout.
            let mut upper = Vec::with_capacity(UPPER_BATCH);
            for batch in tall.chunks(UPPER_BATCH) {
                map.pool().install(|| {
                    batch
                        .par_iter()
                        .map(|&id| project::<EXTRA>(map, id, LAYERS).0)
                        .collect_into_vec(&mut upper);
                });
                for (&id, column) in batch.iter().zip(upper.drain(..)) {
                    if column.iter().all(|layer| matches!(layer, Layer::Direct(0))) {
                        continue;
                    }
                    if entries.len() == GRID {
                        let reserve = (SLOTS + tall.len() * EXTRA).min(INDEX_BUDGET);
                        entries
                            .try_reserve_exact(reserve)
                            .map_err(|e| format!("cannot reserve high column index: {e}"))?;
                        entries.resize(GRID + SLOTS, 0);
                    }
                    if entries.len() + EXTRA > GRID + INDEX_BUDGET {
                        return Err("high column index exceeds 100 MB".into());
                    }
                    entries[GRID + id] = entries.len() as u32;
                    for layer in column {
                        let word = pool.encode(layer)?;
                        entries.push(word);
                        if word & DENSE != 0 {
                            stats.dense += 1;
                        } else if word != 0 {
                            stats.uniform += 1;
                        }
                    }
                }
            }
        }
        let directory = if entries.len() > GRID { SLOTS } else { 0 };
        stats.empty = entries.len() - directory - stats.dense - stats.uniform;
        stats.slots = pool.slots.len();
        Ok(Self {
            entries,
            dense: pool.slots,
            stats,
        })
    }

    /// Physical word address for a logical brick. Missing high columns are air.
    #[inline]
    pub fn entry_index(&self, logical: usize) -> Option<usize> {
        if logical < GRID {
            return (logical < self.entries.len()).then_some(logical);
        }
        if logical >= (LAYERS + EXTRA) * SLOTS {
            return None;
        }
        let start = *self.entries.get(GRID + logical % SLOTS)? as usize;
        if start < GRID + SLOTS || start + EXTRA > self.entries.len() {
            return None;
        }
        Some(start + (logical / SLOTS - LAYERS))
    }

    /// Encoded material reference for a logical brick. Zero denotes air.
    #[inline]
    pub fn word(&self, logical: usize) -> u32 {
        self.entry_index(logical).map_or(0, |i| self.entries[i])
    }

    /// CPU reference for the shader. Out-of-world and culled cells read as air.
    pub fn voxel(&self, x: u32, y: u32, z: u32) -> u8 {
        if x >= SIDE || y >= HEIGHT || z >= SIDE {
            return AIR;
        }
        let (tile, cell) = super::address(x, z);
        let word = self.word(tile + (y / TILE) as usize * SLOTS);
        if word & DENSE == 0 {
            return word as u8;
        }
        self.dense[(word & MASK) as usize][cell + (y % TILE) as usize * AREA]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        map::{Brush, GRASS, GRAVEL, Tool},
        vox_loader::{Model, load_set},
    };

    fn ground(workers: usize) -> Map {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut assets = load_set(&dir, &[]).unwrap();
        assets.building = Model {
            size: [3, 2, 2],
            cells: (38..50).collect(),
        };
        assets.building.cells[2] = AIR;
        Map::new(&assets, workers).unwrap()
    }

    #[test]
    fn flat_world_shares_floor_and_surface_without_allocating_uniform_pages() {
        let map = ground(8);
        let data = BrickMap::build(&map).unwrap();
        assert_eq!(
            data.stats,
            BrickStats {
                empty: 27 * SLOTS,
                uniform: 3 * SLOTS,
                dense: 2 * SLOTS,
                slots: 2
            }
        );
        assert_eq!(data.entries.len(), 8_000_000);
        assert_eq!(data.dense.len(), 2);
        assert_eq!(data.voxel(7999, 0, 7999), BEDROCK);
        assert_eq!(data.voxel(7999, 63, 7999), DIRT);
        assert_eq!(data.voxel(7999, 64, 7999), GRASS);
        for [x, y, z] in [[0, 65, 0], [SIDE, 0, 1], [1, HEIGHT, 1], [1, 0, SIDE]] {
            assert_eq!(data.voxel(x, y, z), AIR);
        }
    }

    #[test]
    fn sparse_height_boundaries_and_near_culling() {
        let build = |workers| {
            let mut map = ground(workers);
            for (id, y) in [(0, 511usize), (0, 512), (0, 4160), (2, 4607)] {
                map.scenery.heights.insert(id, y as u16);
                let mut page = Box::new([0; 4096]);
                page[y % 16 * AREA] = 48;
                map.scenery.pages.insert(id + y / 16 * SLOTS, page);
            }
            let short = BrickMap::build_near(&map, [16, 0], 0).unwrap();
            assert_eq!(short.entries.len(), GRID);
            let image = BrickMap::build_near(&map, [16, 0], 16).unwrap();
            assert_eq!(image.entries.len(), GRID + SLOTS + 2 * EXTRA);
            assert_eq!(image.entry_index(GRID), Some(GRID + SLOTS));
            assert_eq!(image.entry_index(GRID + 1), None);
            assert_eq!(image.entry_index(GRID + 2), Some(GRID + SLOTS + EXTRA));
            for y in [511, 512, 4160] {
                assert_eq!(image.voxel(0, y, 0), 48);
            }
            assert_eq!(image.voxel(0, 513, 0), AIR);
            assert_eq!(image.voxel(32, 4607, 0), 48);
            assert_eq!(image.voxel(32, 4608, 0), AIR);
            assert_eq!(image.word(usize::MAX), 0);
            image
        };
        let one = build(1);
        let eight = build(8);
        assert_eq!(one.entries, eight.entries);
        assert_eq!(one.dense, eight.dense);
    }

    fn image(workers: usize) -> BrickMap {
        let mut map = ground(workers);
        for (x, z, tool, strength) in [
            (15, 15, Tool::Raise, 9),
            (0, 0, Tool::Lower, 512),
            (30, 30, Tool::Raise, 512),
        ] {
            map.apply(Brush {
                x,
                z,
                tool,
                radius: 1,
                strength,
            })
            .unwrap();
        }
        map.place(16, 16, 1).unwrap();
        let data = BrickMap::build_near(&map, [15, 15], 16).unwrap();
        assert_eq!(data.voxel(16, 72, 16), GRAVEL);
        assert_eq!(data.voxel(16, 74, 15), 38);
        assert_eq!(data.voxel(30, 511, 30), GRASS);
        assert_eq!(data.voxel(32, 0, 32), AIR);
        assert!(BrickMap::build_near(&map, [SIDE, 0], 0).is_err());
        for z in 0..32 {
            for x in 0..32 {
                for y in 0..HEIGHT {
                    assert_eq!(data.voxel(x, y, z), map.voxel(x, y, z), "{x}, {y}, {z}");
                }
            }
        }
        data
    }

    #[test]
    fn worker_independent_with_rotated_workshop_footings_and_steep_terrain() {
        let one = image(1);
        let eight = image(8);
        assert_eq!(one.stats, eight.stats);
        assert_eq!(one.entries, eight.entries);
        assert_eq!(one.dense, eight.dense);
    }

    #[test]
    fn collisions_compare_bytes_and_exhaustion_never_recycles_live_slots() {
        let mut pool = Pool::default();
        assert_eq!(pool.intern(7, &[3; 4096], 2).unwrap(), DENSE);
        assert_eq!(pool.intern(7, &[4; 4096], 2).unwrap(), DENSE | 1);
        assert!(pool.intern(7, &[5; 4096], 2).is_err());
        assert_eq!(pool.intern(7, &[3; 4096], 2).unwrap(), DENSE);
        assert_eq!(pool.slots.len(), 2);
        assert_eq!(pool.slots[1], [4; 4096]);
    }
}
