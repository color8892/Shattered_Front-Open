//! M1-06 editor model. Coordinates are integer voxels, Y up. No filesystem or GPU access.
pub mod bricks;
mod brush;
mod buildings;
mod codec;
mod district;
mod fixture;
mod floors;
mod iron;
mod manhattan;
pub mod nature;
mod paris;
mod river;
mod sites;
mod skyline;
#[cfg(test)]
mod tests;
mod village;
mod woods;

use crate::vox_loader::{AssetSet, Model};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::{collections::VecDeque, mem, sync::Arc};

/// Width and depth in 125 mm voxels.
pub const SIDE: u32 = 8000;
/// Ground editor and legacy maps retain the original 64 m terrain range.
pub const TERRAIN_HEIGHT: u32 = 512;
/// Additional building height allowed above any terrain surface.
pub const BUILDING_HEIGHT: u32 = 4096;
/// Logical extent. Only populated upper columns reserve index space.
pub const HEIGHT: u32 = TERRAIN_HEIGHT + BUILDING_HEIGHT;
/// All world geometry uses one 125 mm voxel grid.
pub const CELL_MM: u32 = 125;
/// Round a real-world length to the nearest cell, including half-up ties.
pub const fn cells_from_mm(mm: u32) -> u32 {
    ((mm as u64 + 62) / CELL_MM as u64) as u32
}
/// Width and depth of a sparse height/material tile.
pub const TILE: u32 = 16;
/// The default grass surface is 8 m above bedrock.
pub const BASE_HEIGHT: u16 = 64;
/// M00 outside the world and above the surface.
pub const AIR: u8 = 0;
/// M01 at Y=0. No brush can move or replace it.
pub const BEDROCK: u8 = 1;
/// First M02 soil palette entry.
pub const DIRT: u8 = 2;
/// First M03 sand palette entry.
pub const SAND: u8 = 10;
/// First M04 gravel palette entry.
pub const GRAVEL: u8 = 14;
/// First M05 rock palette entry.
pub const ROCK: u8 = 18;
/// First M06 grass palette entry.
pub const GRASS: u8 = 24;
/// First M07 snow palette entry.
pub const SNOW: u8 = 32;
/// First M08 road palette entry.
pub const ASPHALT: u8 = 34;

const ROW: u32 = SIDE / TILE;
const SLOTS: usize = (ROW * ROW) as usize;
const AREA: usize = (TILE * TILE) as usize;
const HISTORY: usize = 16;

/// Highest solid Y coordinate and its one-based palette index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Column {
    pub height: u16,
    pub material: u8,
}
const FLAT: Column = Column {
    height: BASE_HEIGHT,
    material: GRASS,
};
const EMPTY: Column = Column {
    height: 0,
    material: AIR,
};

/// Clockwise quarter turns viewed from above with positive Z pointing down the map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Building {
    /// Center X. For even widths the first X is x - width/2.
    pub x: u32,
    /// Lowest model voxel Y.
    pub y: u32,
    /// Center Z.
    pub z: u32,
    pub rotation: u8,
    pub width: u32,
    pub depth: u32,
}

/// A sculpt or surface-paint operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tool {
    Raise,
    Lower,
    Smooth,
    Paint(u8),
}

/// One atomic stroke. Radius and strength are in voxels (1..=512).
#[derive(Clone, Copy, Debug)]
pub struct Brush {
    pub x: u32,
    pub z: u32,
    pub radius: u32,
    pub strength: u16,
    pub tool: Tool,
}

type Tile = Option<Box<[Column; AREA]>>;
// Each edit owns only the inactive side. Undo and redo swap it with the map.
enum Edit {
    Terrain(Vec<(usize, Tile)>),
    Building(usize, Option<Building>),
    Site(Option<sites::Site>),
}

/// Editable terrain and placed instances of the active workshop asset.
pub struct Map {
    sites: Vec<sites::Site>,
    skyline: bool,
    rural: bool,
    paris: bool,
    paris_stairs: Vec<[u32; 6]>,
    towers: Vec<[u32; 4]>,
    scenery: district::Scenery,
    terrain: Vec<Tile>,
    changed: usize,
    occupancy: Vec<Option<Box<[u16; AREA]>>>,
    buildings: Vec<Building>,
    model: Model,
    roofs: Vec<Column>,
    rules: u64,
    pool: Arc<ThreadPool>,
    history: VecDeque<Edit>,
    redo: Vec<Edit>,
}

fn address(x: u32, z: u32) -> (usize, usize) {
    (
        ((z / TILE) * ROW + x / TILE) as usize,
        ((z % TILE) * TILE + x % TILE) as usize,
    )
}

impl Map {
    /// Flat grass with an immutable base and no allocated terrain payloads.
    pub fn new(assets: &AssetSet, workers: usize) -> Result<Self, String> {
        if !(1..=12).contains(&workers) {
            return Err("workers must be in 1..=12".into());
        }
        let model = &assets.building;
        let roofs = buildings::roof_cache(model)?;
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            sites: Vec::new(),
            skyline: false,
            rural: false,
            paris: false,
            paris_stairs: Vec::new(),
            towers: Vec::new(),
            scenery: district::Scenery::default(),
            terrain: vec![None; SLOTS],
            changed: 0,
            occupancy: vec![None; SLOTS],
            buildings: Vec::new(),
            model: Model {
                size: model.size,
                cells: model.cells.clone(),
            },
            roofs,
            rules: codec::rules(assets),
            pool: Arc::new(pool),
            history: VecDeque::new(),
            redo: Vec::new(),
        })
    }

    /// Reuse this bounded pool for independent, read-only viewport samples.
    pub fn pool(&self) -> &ThreadPool {
        &self.pool
    }

    /// Lend the existing worker pool to an independent live preview.
    pub fn shared_pool(&self) -> Arc<ThreadPool> {
        Arc::clone(&self.pool)
    }
    /// Number of non-default terrain tiles. Building instances are stored separately.
    pub fn chunk_count(&self) -> usize {
        self.changed
    }

    /// Compatibility key for the palette, material rules and workshop geometry.
    pub fn palette_rules_hash(&self) -> u64 {
        self.rules
    }

    /// Terrain only. Outside the world returns air at height zero.
    pub fn column(&self, x: u32, z: u32) -> Column {
        if x >= SIDE || z >= SIDE {
            return EMPTY;
        }
        let (id, cell) = address(x, z);
        self.terrain[id].as_ref().map_or(FLAT, |tile| tile[cell])
    }

    fn swap_edit(&mut self, mut edit: Edit) -> Edit {
        match &mut edit {
            Edit::Terrain(parts) => {
                for (id, tile) in parts {
                    self.changed += usize::from(tile.is_some());
                    self.changed -= usize::from(self.terrain[*id].is_some());
                    mem::swap(tile, &mut self.terrain[*id]);
                }
            }
            Edit::Site(item) => self.switch_site(item),
            Edit::Building(i, item) => *item = self.replace_building(*i, *item),
        }
        edit
    }

    fn commit(&mut self, edit: Edit) {
        let undo = self.swap_edit(edit);
        self.redo.clear();
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(undo);
    }

    /// Undo one of the last 16 successful edits. History is session-local.
    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.history.pop_back() else {
            return false;
        };
        let redo = self.swap_edit(edit);
        self.redo.push(redo);
        true
    }

    /// Reapply the last undone edit. Any new edit clears redo history.
    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        let undo = self.swap_edit(edit);
        self.history.push_back(undo);
        true
    }
}
