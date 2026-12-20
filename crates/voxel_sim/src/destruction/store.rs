//! M2-03. Only the sim owns mutable pages. Renderers borrow the committed image.
use super::Edit;
use crate::{
    map::{
        AIR, BEDROCK, HEIGHT, SIDE, TILE,
        bricks::{BrickMap, BrickStats, DENSE, MASK, MAX_DENSE, UNIFORM},
    },
    raycast::Grid,
};
use rustc_hash::FxHasher;
use std::hash::Hasher;
use std::{collections::BTreeMap, sync::Arc};

#[cfg(test)]
mod tests;

/// One shot needs more private pages than remain in the fixed pool.
pub const NO_SLOTS: &str = "destruction brick pool full";

const ROW: usize = (SIDE / TILE) as usize;
const PLANE: usize = ROW * ROW;
const GRID: usize = PLANE * 32;
const UPPER: usize = (HEIGHT / TILE) as usize - 32;
const START: usize = GRID + PLANE;

// A directory entry is an absolute word offset, never a brick descriptor.
// Validate every mapping once before iterating the extension's payload.
fn valid_layout(entries: &[u32]) -> bool {
    if entries.len() == GRID {
        return true;
    }
    if entries.len() <= START || !(entries.len() - START).is_multiple_of(UPPER) {
        return false;
    }
    let count = (entries.len() - START) / UPPER;
    if count > PLANE {
        return false;
    }
    let mut seen = vec![false; count];
    for &base in &entries[GRID..START] {
        if base == 0 {
            continue;
        }
        let Some(offset) = (base as usize).checked_sub(START) else {
            return false;
        };
        if !offset.is_multiple_of(UPPER) || offset / UPPER >= count || seen[offset / UPPER] {
            return false;
        }
        seen[offset / UPPER] = true;
    }
    seen.iter().all(|&v| v)
}

// Hash and save by logical address, even when physical order varies.
fn bricks(image: &BrickMap) -> impl Iterator<Item = (usize, u32)> + '_ {
    let base = image.entries[..GRID].iter().copied().enumerate();
    let dir = image.entries.get(GRID..START).unwrap_or_default();
    base.chain(
        dir.iter()
            .enumerate()
            .filter(|&(_, &p)| p != 0)
            .flat_map(move |(tile, &p)| {
                let start = p as usize;
                image.entries[start..start + UPPER]
                    .iter()
                    .enumerate()
                    .map(move |(y, &word)| (GRID + tile + y * PLANE, word))
            }),
    )
}
const DIRTY: u8 = 1;
const UPDATED: u8 = 2;
const STAGED: u8 = 4;

fn address([x, y, z]: [u32; 3]) -> (usize, usize) {
    let id = (x / TILE) as usize + ROW * (z / TILE) as usize + PLANE * (y / TILE) as usize;
    let cell = x % TILE + TILE * (z % TILE + TILE * (y % TILE));
    (id, cell as usize)
}

fn fingerprint(bytes: &[u8; 4096]) -> u64 {
    let mut h = FxHasher::default();
    h.write(bytes);
    h.finish()
}

// Key the page by its logical position before XOR accumulation. The SplitMix64
// finalizer mixes both inputs even when many bricks share the same payload.
fn contribution(id: usize, page: u64) -> u64 {
    let x = page ^ (id as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn full_hash(image: &BrickMap) -> u64 {
    let dense: Vec<_> = image.dense.iter().map(fingerprint).collect();
    let uniform: [u64; 256] = std::array::from_fn(|m| fingerprint(&[m as u8; 4096]));
    let mut hash = 0;
    for (id, word) in bricks(image) {
        let page = if word & DENSE == 0 {
            uniform[word as u8 as usize]
        } else {
            dense[(word & MASK) as usize]
        };
        hash ^= contribution(id, page);
    }
    hash
}

struct Change {
    id: usize,
    old_word: u32,
    old_hash: u64,
}

/// A complete static voxel world. The original dense slots stay immutable,
/// including shared floor and surface pages. Each edited brick owns one new slot.
pub struct Destructible {
    image: BrickMap,
    original_slots: usize,
    limit: usize,
    flags: Vec<u8>,
    staged: Vec<Change>,
    journal: BTreeMap<usize, Arc<[u8; 4096]>>,
    watched: Option<[Arc<Vec<u8>>; 2]>,
    updated: Vec<usize>,
    dirty: Vec<usize>,
    hash: u64,
}

impl Grid for Destructible {
    fn material(&self, voxel: [u32; 3]) -> u8 {
        self.image.material(voxel)
    }
}

impl Destructible {
    pub(crate) fn private_ids(&self) -> Vec<usize> {
        let mut ids: Vec<_> = bricks(&self.image)
            .filter_map(|(i, word)| {
                (word & DENSE != 0 && (word & MASK) as usize >= self.original_slots).then_some(i)
            })
            .collect();
        ids.sort_unstable();
        ids
    }
    /// Transfer ownership of a BrickMap and reserve a fixed budget for private
    /// pages. Use an uncropped image for authoritative gameplay.
    pub fn new(mut map: BrickMap, extra_slots: usize) -> Result<Self, String> {
        let original_slots = map.dense.len();
        let limit = original_slots
            .checked_add(extra_slots)
            .filter(|&n| n <= MAX_DENSE)
            .ok_or("destruction exceeds brick pool limit")?;
        if !valid_layout(&map.entries) {
            return Err("invalid destruction grid dimensions".into());
        }
        let mut stats = BrickStats {
            slots: original_slots,
            ..BrickStats::default()
        };
        for (_, word) in bricks(&map) {
            let data = (word & MASK) as usize;
            match word & !MASK {
                0 if word == 0 => stats.empty += 1,
                UNIFORM if (1..=255).contains(&data) => stats.uniform += 1,
                DENSE if data < original_slots => stats.dense += 1,
                _ => return Err(format!("invalid brick entry {word:#010x}")),
            }
        }
        map.stats = stats;
        map.dense
            .try_reserve_exact(extra_slots)
            .map_err(|e| format!("cannot reserve destruction pages: {e}"))?;
        let hash = full_hash(&map);
        Ok(Self {
            flags: vec![0; map.entries.len()],
            image: map,
            original_slots,
            limit,
            journal: Default::default(),
            watched: None,
            staged: Vec::with_capacity(extra_slots),
            updated: Vec::with_capacity(extra_slots),
            // At most six distinct face neighbors per private page.
            dirty: Vec::with_capacity(7 * extra_slots),
            hash,
        })
    }

    pub(crate) fn watch(&mut self, cells: [Arc<Vec<u8>>; 2]) {
        self.watched = Some(cells);
    }
    pub(crate) fn previous(&self, id: usize) -> Option<Arc<[u8; 4096]>> {
        self.journal.get(&id).cloned()
    }
    /// Clear only the previous tick's notifications. All voxel changes persist.
    pub fn begin_tick(&mut self) {
        self.journal.clear();
        for id in self.dirty.drain(..) {
            self.flags[self.image.entry_index(id).unwrap()] = 0;
        }
        self.updated.clear();
    }

    /// Sorted unique logical indices affected this tick, including face neighbors.
    pub fn dirty(&self) -> &[usize] {
        &self.dirty
    }

    /// Sorted unique indices whose payloads were written this tick, for uploads.
    pub fn updated(&self) -> &[usize] {
        &self.updated
    }

    /// Read-only image using the same index and payload encoding as M1-08.
    pub fn image(&self) -> &BrickMap {
        &self.image
    }

    /// Cached digest of logical voxel contents, independent of physical slot order.
    pub fn state_hash(&self) -> u64 {
        self.hash
    }

    /// Re-read the complete grid and all pages for offline replay audits.
    pub fn recompute_hash(&self) -> u64 {
        full_hash(&self.image)
    }

    fn mark(&mut self, id: usize) {
        let Some(index) = self.image.entry_index(id) else {
            return;
        };
        if self.flags[index] & DIRTY == 0 {
            self.flags[index] |= DIRTY;
            self.dirty.push(id);
        }
    }

    fn stage(&mut self, edit: Edit, placement: bool) -> Result<(), &'static str> {
        let [x, y, z] = edit.voxel;
        if x >= SIDE || y >= HEIGHT || z >= SIDE {
            return Err("destruction outside world");
        }
        if self.material(edit.voxel) != edit.before {
            return Err("stale destruction material");
        }
        if edit.before == edit.after {
            return Ok(());
        }
        if y == 0
            || (edit.before == BEDROCK || (!placement && edit.before == AIR))
            || edit.after == BEDROCK
        {
            return Err("protected destruction material");
        }
        let (id, cell) = address(edit.voxel);
        let index = self
            .image
            .entry_index(id)
            .ok_or("outside allocated high columns")?;
        let old_word = self.image.entries[index];
        let mut slot = (old_word & MASK) as usize;
        if self.flags[index] & STAGED == 0 {
            let pages = &mut self.image.dense;
            if old_word & DENSE == 0 || slot < self.original_slots {
                if pages.len() == self.limit {
                    return Err(NO_SLOTS);
                }
                let page = if old_word & DENSE == 0 {
                    [old_word as u8; 4096]
                } else {
                    pages[slot]
                };
                slot = pages.len();
                pages.push(page);
                self.image.entries[index] = DENSE | slot as u32;
            }
            if let Some(sides) = &self.watched {
                let cell = id % ROW / 2 + ROW / 2 * (id / ROW % ROW / 2);
                if sides.iter().any(|s| s[cell] == 1) {
                    self.journal
                        .entry(id)
                        .or_insert_with(|| Arc::new(pages[slot]));
                }
            }
            self.staged.push(Change {
                id,
                old_word,
                old_hash: contribution(id, fingerprint(&pages[slot])),
            });
            self.flags[index] |= STAGED;
            self.mark(id);
        }
        self.image.dense[slot][cell] = edit.after;
        for (v, extent, stride) in [(x, SIDE, 1), (z, SIDE, ROW), (y, HEIGHT, PLANE)] {
            if v > 0 && v.is_multiple_of(TILE) {
                self.mark(id - stride);
            } else if v + 1 < extent && v % TILE == TILE - 1 {
                self.mark(id + stride);
            }
        }
        Ok(())
    }

    fn rollback(&mut self, written: &[Edit], prior_dirty: usize) {
        // Edits themselves are the byte journal, including sequential rewrites.
        for edit in written.iter().rev() {
            if edit.before != edit.after {
                let (id, cell) = address(edit.voxel);
                let slot = (self.image.word(id) & MASK) as usize;
                self.image.dense[slot][cell] = edit.before;
            }
        }
        for change in self.staged.drain(..) {
            let index = self.image.entry_index(change.id).unwrap();
            self.image.entries[index] = change.old_word;
            self.flags[index] &= !STAGED;
        }
        self.image.dense.truncate(self.image.stats.slots);
        for id in self.dirty.drain(prior_dirty..) {
            self.flags[self.image.entry_index(id).unwrap()] = 0;
        }
    }

    /// Commit one ordered shot, including removals and surface rewrites.
    /// An invalid edit or capacity failure rolls back only this shot.
    pub fn apply(&mut self, edits: &[Edit]) -> Result<(), &'static str> {
        self.commit(edits, false)
    }
    pub(crate) fn debris(&mut self, edits: &[Edit]) -> Result<(), &'static str> {
        self.commit(edits, true)
    }
    fn commit(&mut self, edits: &[Edit], placement: bool) -> Result<(), &'static str> {
        let prior_dirty = self.dirty.len();
        let prior_updated = self.updated.len();
        for (i, &edit) in edits.iter().enumerate() {
            if let Err(error) = self.stage(edit, placement) {
                self.rollback(&edits[..i], prior_dirty);
                return Err(error);
            }
        }
        for change in self.staged.drain(..) {
            let id = change.id;
            let slot = (self.image.word(id) & MASK) as usize;
            self.hash ^= change.old_hash ^ contribution(id, fingerprint(&self.image.dense[slot]));
            if change.old_word & DENSE == 0 {
                if change.old_word == 0 {
                    self.image.stats.empty -= 1;
                } else {
                    self.image.stats.uniform -= 1;
                }
                self.image.stats.dense += 1;
            }
            let index = self.image.entry_index(id).unwrap();
            if self.flags[index] & UPDATED == 0 {
                self.updated.push(id);
            }
            self.flags[index] = DIRTY | UPDATED;
        }
        self.image.stats.slots = self.image.dense.len();
        if self.dirty.len() != prior_dirty {
            self.dirty.sort_unstable();
        }
        if self.updated.len() != prior_updated {
            self.updated.sort_unstable();
        }
        Ok(())
    }
}

impl super::Demolition {
    pub(crate) fn rubble_near(&self, center: [u32; 3]) -> bool {
        self.district
            .as_ref()
            .is_some_and(|d| !d.rescue_cells(center, 1).is_empty())
    }
    pub(crate) fn excavate(&mut self, center: [u32; 3]) -> Result<usize, &'static str> {
        let Some(d) = &mut self.district else {
            return Ok(0);
        };
        let edits: Vec<_> = d
            .rescue_cells(center, 1024)
            .into_iter()
            .filter(|&(p, m)| self.storage.material(p) == m)
            .map(|(voxel, before)| Edit {
                voxel,
                before,
                after: AIR,
            })
            .collect();
        if edits.is_empty() {
            return Ok(0);
        }
        match self.storage.apply(&edits) {
            Ok(()) => {}
            Err(NO_SLOTS) => return Ok(0),
            Err(e) => return Err(e),
        }
        for e in &edits {
            self.decals.remove_voxel(0, e.voxel);
        }
        d.impact(&edits, center.map(f64::from), [0.; 3]);
        Ok(edits.len())
    }
}
