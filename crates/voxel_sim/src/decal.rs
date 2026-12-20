//! M2-05. Part-local visual marks, published oldest first. No edits to geometry.
use crate::{ballistics::ImpactEvent, raycast::Grid, vox_loader::MaterialTable};
use rustc_hash::FxBuildHasher;
use std::hash::BuildHasher;

mod contact;
pub use contact::preview_energy_j;
#[cfg(test)]
mod tests;

/// Fixed combined budget for all static and moving targets.
pub const MAX_DECALS: usize = 65_536;
/// Discard pixels beyond 75 degrees from the projection normal.
pub const MIN_NORMAL_DOT: f32 = 0.258_819_04;

/// Stable shader dispatch codes.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecalKind {
    Hole = 0,
    Scratch = 1,
    Concrete = 2,
    Brick = 3,
    Wood = 4,
    Exit = 5,
}

/// A rigid local frame. Shape zero uses the map's coordinate system.
/// The renderer applies the owner's interpolated pose to all three basis axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decal {
    /// Part ID, e.g. a turret independent of its chassis.
    pub shape_id: u32,
    /// Local solid cell owning the mark, including on the positive face.
    pub voxel: [u32; 3],
    /// Center in local cells.
    pub position: [f32; 3],
    /// Unit outward projection normal.
    pub normal: [f32; 3],
    /// Unit major axis. The minor axis is normal cross tangent.
    pub tangent: [f32; 3],
    /// Ellipse half-extents in cells along the two axes.
    pub radii: [f32; 2],
    /// Surface response.
    pub kind: DecalKind,
    /// Stable variation across replay and moving frames.
    pub seed: u32,
}

const NONE: u32 = u32::MAX;
const BUCKETS: usize = MAX_DECALS * 2;

fn bucket(shape_id: u32, voxel: [u32; 3]) -> usize {
    FxBuildHasher.hash_one((shape_id, voxel)) as usize & (BUCKETS - 1)
}

// Each live slot belongs to a circular FIFO and one collision chain.
// Inactive slots use next as a free list. No tombstones or hash table growth.
struct Slot {
    mark: Decal,
    prev: u32,
    next: u32,
    prev_key: u32,
    next_key: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Clean,
    Publish,
    Delete,
}

/// Single writer after the parallel shot pass. Reuse storage for the whole scene.
pub struct DecalRing {
    slots: Vec<Slot>,
    buckets: Box<[u32]>,
    oldest: u32,
    free: u32,
    live: usize,
    pending: Vec<u32>,
    changes: Box<[Change]>,
    revision: u64,
}

impl Default for DecalRing {
    fn default() -> Self {
        Self {
            slots: Vec::with_capacity(MAX_DECALS),
            buckets: vec![NONE; BUCKETS].into_boxed_slice(),
            oldest: NONE,
            free: NONE,
            live: 0,
            pending: Vec::with_capacity(MAX_DECALS),
            changes: vec![Change::Clean; MAX_DECALS].into_boxed_slice(),
            revision: 0,
        }
    }
}

impl DecalRing {
    /// Number of currently attached marks.
    pub fn len(&self) -> usize {
        self.live
    }

    /// Whether drawing and removal can both be skipped.
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Changes on every attachment or removal, including FIFO eviction.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Publish each changed slot's final state once, in first-change order.
    /// Reusing a deleted slot before publication emits only its replacement.
    pub fn drain_changes(&mut self, mut emit: impl FnMut(usize, Option<Decal>)) {
        for id in self.pending.drain(..) {
            let i = id as usize;
            let change = std::mem::replace(&mut self.changes[i], Change::Clean);
            emit(i, (change == Change::Publish).then(|| self.slots[i].mark));
        }
    }

    fn changed(&mut self, id: u32, change: Change) {
        if std::mem::replace(&mut self.changes[id as usize], change) == Change::Clean {
            self.pending.push(id);
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Visit only live slots, in stable draw order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Decal> {
        let mut id = self.oldest;
        (0..self.live).map(move |_| {
            let slot = &self.slots[id as usize];
            id = slot.next;
            &slot.mark
        })
    }

    /// Record a kinetic hit in the local frame of the supplied grid.
    /// Use Part::local_impact for a moving target. Returns zero to two new marks.
    pub fn record(
        &mut self,
        event: &ImpactEvent,
        grid: &impl Grid,
        table: &MaterialTable,
    ) -> usize {
        let Some((entry, exit)) = contact::marks(event, grid, table) else {
            return 0;
        };
        self.push(entry);
        if let Some(mark) = exit {
            self.push(mark);
            return 2;
        }
        1
    }

    /// Clear both part IDs when a battle vehicle slot is reused. Only the
    /// tactical battle uses these IDs. The preview scene assigns them differently.
    pub fn clear_vehicle_marks(&mut self, team: u8) {
        if team > 1 {
            return;
        }
        let hull = 1 + 2 * u32::from(team);
        let mut id = self.oldest;
        // Follow the original FIFO once, saving next before unlink repurposes it.
        for _ in 0..self.live {
            let slot = &self.slots[id as usize];
            let next = slot.next;
            let shape = slot.mark.shape_id;
            if shape == hull || shape == hull + 1 {
                self.unlink(id, bucket(shape, slot.mark.voxel));
            }
            id = next;
        }
    }

    /// Call after a successful cut. A material change alone retains its marks.
    pub fn remove_voxel(&mut self, shape_id: u32, voxel: [u32; 3]) -> usize {
        let before = self.live;
        if before != 0 {
            let key = bucket(shape_id, voxel);
            let mut id = self.buckets[key];
            while id != NONE {
                let slot = &self.slots[id as usize];
                let next = slot.next_key;
                if slot.mark.shape_id == shape_id && slot.mark.voxel == voxel {
                    self.unlink(id, key);
                }
                id = next;
            }
        }
        before - self.live
    }

    fn push(&mut self, mark: Decal) {
        if self.live == MAX_DECALS {
            let old = &self.slots[self.oldest as usize].mark;
            self.unlink(self.oldest, bucket(old.shape_id, old.voxel));
        }
        let id = if self.free == NONE {
            self.slots.len() as u32
        } else {
            let id = self.free;
            self.free = self.slots[id as usize].next;
            id
        };
        let prev = if self.oldest == NONE {
            self.oldest = id;
            id
        } else {
            let head = self.oldest as usize;
            let prev = self.slots[head].prev;
            self.slots[prev as usize].next = id;
            self.slots[head].prev = id;
            prev
        };
        let key = bucket(mark.shape_id, mark.voxel);
        let next_key = std::mem::replace(&mut self.buckets[key], id);
        if next_key != NONE {
            self.slots[next_key as usize].prev_key = id;
        }
        let slot = Slot {
            mark,
            prev,
            next: self.oldest,
            prev_key: NONE,
            next_key,
        };
        if id as usize == self.slots.len() {
            self.slots.push(slot);
        } else {
            self.slots[id as usize] = slot;
        }
        self.live += 1;
        self.changed(id, Change::Publish);
    }

    fn unlink(&mut self, id: u32, key: usize) {
        let Slot {
            prev,
            next,
            prev_key,
            next_key,
            ..
        } = self.slots[id as usize];
        self.slots[prev as usize].next = next;
        self.slots[next as usize].prev = prev;
        if self.oldest == id {
            self.oldest = if id == next { NONE } else { next };
        }
        if prev_key == NONE {
            self.buckets[key] = next_key;
        } else {
            self.slots[prev_key as usize].next_key = next_key;
        }
        if next_key != NONE {
            self.slots[next_key as usize].prev_key = prev_key;
        }
        self.slots[id as usize].next = self.free;
        self.free = id;
        self.live -= 1;
        self.changed(id, Change::Delete);
    }
}
