//! M3-01. One Rapier writer, fixed-step SI units and deterministic box decomposition.
use crate::map::{HEIGHT, SIDE};
use rapier3d::prelude::{
    ColliderBuilder, PhysicsWorld, Pose as Transform, RigidBodyBuilder, RigidBodyHandle,
    SharedShape, Vector,
};
use rayon::{ThreadPool, prelude::*};
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
};

const SCALE: f32 = 8.;
type Cell = ([u32; 3], u8);

/// Occupied, axis-aligned half-open interval in map coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Box3 {
    pub min: [u32; 3],
    pub max: [u32; 3],
}

impl Box3 {
    fn center(self) -> Vector {
        (Vector::from_array(self.max.map(|a| a as f32))
            + Vector::from_array(self.min.map(|a| a as f32)))
            * 0.5
    }
    fn shape(self, pivot: Vector) -> (Transform, SharedShape) {
        let [x, y, z] = std::array::from_fn(|i| (self.max[i] - self.min[i]) as f32 / (2. * SCALE));
        (
            Transform::from_translation((self.center() - pivot) / SCALE),
            SharedShape::cuboid(x, y, z),
        )
    }
}

// Canonical order within each plane lets adjacent cells share one X run.
// Merge identical X runs along Z, then merge identical slabs along Y.
fn plane(cells: &[[u32; 3]]) -> Vec<Box3> {
    let mut runs = Vec::<Box3>::new();
    for &[x, y, z] in cells {
        if let Some(last) = runs.last_mut()
            && last.min[2] == z
            && x <= last.max[0]
        {
            last.max[0] = last.max[0].max(x + 1);
        } else {
            runs.push(Box3 {
                min: [x, y, z],
                max: [x + 1, y + 1, z + 1],
            });
        }
    }
    runs.sort_unstable_by_key(|b| (b.min[0], b.max[0], b.min[2]));
    merge(&mut runs, 2);
    runs
}
fn merge(boxes: &mut Vec<Box3>, axis: usize) {
    boxes.dedup_by(|next, prev| {
        let mut boundary = next.min;
        boundary[axis] = prev.min[axis];
        if prev.min == boundary
            && next.min[axis] == prev.max[axis]
            && (0..3).all(|i| i == axis || next.max[i] == prev.max[i])
        {
            prev.max[axis] = next.max[axis];
            true
        } else {
            false
        }
    });
}

/// Exact solid union. Air is ignored, overlapping solids count once.
/// Temporary memory is proportional to input, including for disconnected islands.
pub fn greedy(pool: &ThreadPool, voxels: &[Cell]) -> Result<Vec<Box3>, &'static str> {
    let mut points = Vec::with_capacity(voxels.len());
    for &(p @ [x, y, z], m) in voxels {
        if m == 0 {
            continue;
        }
        if x >= SIDE || y >= HEIGHT || z >= SIDE {
            return Err("physics voxel outside map");
        }
        points.push(p);
    }
    if points.is_empty() {
        return Err("empty collision shape");
    }
    let mut slabs = pool.install(|| {
        points.par_sort_unstable_by_key(|&[x, y, z]| (y, z, x));
        let slices: Vec<_> = points.chunk_by(|a, b| a[1] == b[1]).collect();
        let parts: Vec<_> = slices.into_par_iter().map(plane).collect();
        let mut slabs: Vec<_> = parts.into_iter().flatten().collect();
        slabs.par_sort_unstable_by_key(|b| (b.min[0], b.max[0], b.min[2], b.max[2], b.min[1]));
        slabs
    });
    merge(&mut slabs, 1);
    Ok(slabs)
}

/// Fixed world geometry, motor-driven hull or detached island.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Kind {
    Static,
    Vehicle,
    Dynamic,
}

/// Render a point as position + rotation * (point - origin).
/// Position and origin are in voxel cells, quaternion order is XYZW.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub origin: [f32; 3],
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub sleeping: bool,
}

struct Entry {
    handle: RigidBodyHandle,
    origin: [f32; 3],
    count: usize,
    shape_hash: u64,
}

/// The public handle is monotonic and independent of Rapier arena reuse.
pub struct World {
    sim: PhysicsWorld,
    next: u32,
    floor: f32,
    bodies: BTreeMap<u32, Entry>,
}
impl World {
    /// Create a world with a one-metre fixed slab covering the map.
    pub fn new(floor_y: f32) -> Self {
        let mut sim = PhysicsWorld::new();
        sim.integration_parameters.dt = 1. / voxel_shared::TICK_HZ as f32;
        let half = SIDE as f32 / (2. * SCALE);
        let floor = if floor_y.is_finite() { floor_y } else { 0. };
        sim.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(half, floor / SCALE - 0.5, half)),
            ColliderBuilder::cuboid(half, 0.5, half),
        );
        Self {
            sim,
            next: 1,
            floor,
            bodies: BTreeMap::new(),
        }
    }
    /// Insert a single compound collider with nominal bulk density.
    pub fn insert(
        &mut self,
        pool: &ThreadPool,
        voxels: &[Cell],
        kind: Kind,
    ) -> Result<u32, &'static str> {
        self.insert_dense(pool, voxels, kind, 1000.)
    }
    /// Use a material-derived bulk density in kg/m³ without splitting collision geometry.
    pub fn insert_dense(
        &mut self,
        pool: &ThreadPool,
        voxels: &[Cell],
        kind: Kind,
        density_kg_m3: f32,
    ) -> Result<u32, &'static str> {
        if !(0.001..=1.0e6).contains(&density_kg_m3) {
            return Err("invalid physics density");
        }
        let id = self.next;
        let next = id.checked_add(1).ok_or("physics IDs exhausted")?;
        let boxes = greedy(pool, voxels)?;
        let mut bounds = boxes[0];
        for b in &boxes {
            for i in 0..3 {
                bounds.min[i] = bounds.min[i].min(b.min[i]);
                bounds.max[i] = bounds.max[i].max(b.max[i]);
            }
        }
        let pivot = bounds.center();
        let mut h = rustc_hash::FxHasher::default();
        (kind, density_kg_m3.to_bits(), &boxes).hash(&mut h);
        let collider = ColliderBuilder::compound(boxes.iter().map(|b| b.shape(pivot)).collect())
            .density(density_kg_m3)
            .friction(0.65);
        let body = match kind {
            Kind::Static => RigidBodyBuilder::fixed(),
            Kind::Vehicle | Kind::Dynamic => RigidBodyBuilder::dynamic().ccd_enabled(true),
        }
        .translation(pivot / SCALE);
        let (handle, _) = self.sim.insert(body, collider);
        self.bodies.insert(
            id,
            Entry {
                handle,
                origin: pivot.to_array(),
                count: boxes.len(),
                shape_hash: h.finish(),
            },
        );
        self.next = next;
        Ok(id)
    }
    /// Refit in the original local frame. Keep pose, velocity and material density.
    pub(crate) fn refit(
        &mut self,
        pool: &ThreadPool,
        id: u32,
        cells: &[Cell],
    ) -> Result<(), &'static str> {
        let boxes = greedy(pool, cells)?;
        let e = self.bodies.get_mut(&id).ok_or("missing debris entry")?;
        let pivot = Vector::from_array(e.origin);
        let handle = *self.sim.bodies[e.handle]
            .colliders()
            .first()
            .ok_or("missing debris collider")?;
        self.sim.colliders[handle].set_shape(SharedShape::compound(
            boxes.iter().map(|b| b.shape(pivot)).collect(),
        ));
        self.sim.bodies[e.handle].wake_up(true);
        e.count = boxes.len();
        let mut h = rustc_hash::FxHasher::default();
        (e.shape_hash, boxes).hash(&mut h);
        e.shape_hash = h.finish();
        Ok(())
    }
    /// Number of boxes in this body's single compound collider.
    pub fn box_count(&self, id: u32) -> usize {
        self.bodies.get(&id).map_or(0, |b| b.count)
    }
    /// Remove geometry and its body atomically between steps.
    pub fn remove(&mut self, id: u32) -> bool {
        self.bodies
            .remove(&id)
            .and_then(|b| self.sim.remove_body(b.handle))
            .is_some()
    }
    /// Set angular velocity in radians/second for an off-centre impact.
    pub fn spin(&mut self, id: u32, angular: [f32; 3]) -> bool {
        let Some(b) = self
            .bodies
            .get(&id)
            .and_then(|e| self.sim.bodies.get_mut(e.handle))
        else {
            return false;
        };
        if !b.is_dynamic() || !angular.into_iter().all(f32::is_finite) {
            return false;
        }
        b.set_angvel(Vector::from_array(angular), true);
        true
    }
    /// Run a single fixed 30 Hz physics step.
    pub fn step(&mut self) {
        self.sim.step();
    }
    /// Copy an immutable pose for rendering.
    pub fn pose(&self, id: u32) -> Option<Pose> {
        let entry = self.bodies.get(&id)?;
        let b = self.sim.bodies.get(entry.handle)?;
        Some(Pose {
            origin: entry.origin,
            position: (b.translation() * SCALE).to_array(),
            rotation: b.rotation().to_array(),
            sleeping: b.is_sleeping(),
        })
    }
    /// Digest replay-visible state, including velocities and geometry, in logical ID order.
    pub fn state_hash(&self) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        (self.floor.to_bits(), self.next).hash(&mut h);
        for (id, e) in &self.bodies {
            let b = &self.sim.bodies[e.handle];
            (id, e.shape_hash, b.is_sleeping()).hash(&mut h);
            for v in [b.translation(), b.linvel(), b.angvel()] {
                v.to_array().map(f32::to_bits).hash(&mut h);
            }
            b.rotation().to_array().map(f32::to_bits).hash(&mut h);
        }
        h.finish()
    }
}
#[cfg(test)]
mod tests;
