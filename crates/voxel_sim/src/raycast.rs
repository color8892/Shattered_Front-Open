//! M2-02 read-only, finite ray segments. One grid unit is a 125 mm voxel.
use crate::{
    map::{HEIGHT, Map, SIDE, bricks::BrickMap},
    vox_loader::Model,
};
use glam::{DMat3, DQuat, DVec3};

mod dda;
mod index;
#[cfg(test)]
mod tests;

use dda::{Bounds, Line};
use index::Index;

/// A world-space segment. Direction need not have unit length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    /// World position, in cells.
    pub origin: [f64; 3],
    /// Nonzero flight direction.
    pub direction: [f64; 3],
    /// Inclusive distance limit, in cells.
    pub max_distance: f64,
}

impl Ray {
    /// Unit direction for incidence calculations. Rejects non-finite inputs,
    /// negative ranges and zero directions, just like the traversal.
    pub fn normalized(self) -> Option<Self> {
        let line = Line::new(self)?;
        Some(Self {
            direction: (line.direction / line.length).to_array(),
            ..self
        })
    }
}

/// The first occupied voxel entered by a ray.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Distance along the world ray in cells, zero if already inside.
    pub distance: f64,
    /// World position in cells.
    pub position: [f64; 3],
    /// Outward world unit normal of the entry face.
    pub normal: [f64; 3],
    /// Target-local XYZ. For the static world this is the map address.
    pub voxel: [u32; 3],
    /// Palette index. Air never generates an impact.
    pub material: u8,
    /// Stable target ID. Zero denotes the static grid.
    pub shape_id: u32,
}

/// Shared by serial and parallel read-only impact collectors.
pub trait Trace: Sync {
    /// Find the nearest hit. Equal distances favor the lower shape ID.
    fn trace(&self, ray: Ray) -> Option<Hit>;
    /// Ignore the firing unit when tracing its own initial segment.
    fn trace_from(&self, ray: Ray, _shooter: u32) -> Option<Hit> {
        self.trace(ray)
    }
}

/// A bounded, immutable static grid for ray traversal.
pub trait Grid: Sync {
    /// Validate once at scene setup. Map dimensions are the default.
    fn dimensions(&self) -> Result<[u32; 3], &'static str> {
        Ok([SIDE, HEIGHT, SIDE])
    }

    /// In-bounds material lookup. Zero denotes air.
    fn material(&self, voxel: [u32; 3]) -> u8;
}

impl Grid for Map {
    fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
        self.voxel(x, y, z)
    }
}

// Only use a complete snapshot for authoritative shots. Culled bricks read as air.
impl Grid for BrickMap {
    fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
        self.voxel(x, y, z)
    }
}

impl Grid for Model {
    fn dimensions(&self) -> Result<[u32; 3], &'static str> {
        let volume = self
            .size
            .into_iter()
            .try_fold(1usize, |v, n| v.checked_mul(n as usize));
        if self.size.contains(&0) || volume != Some(self.cells.len()) {
            return Err("invalid raycast model dimensions");
        }
        Ok(self.size)
    }

    fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
        let [w, h, _] = self.size.map(|n| n as usize);
        self.cells[x as usize + w * (y as usize + h * z as usize)]
    }
}

/// A rigid, independently addressable local voxel grid in one simulation pose.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    id: u32,
    model: &'a Model,
    local_pivot: DVec3,
    world_pivot: DVec3,
    rotation: DMat3,
    bounds: Bounds,
}

impl<'a> Part<'a> {
    /// Stable target ID used in impact events.
    pub fn shape_id(&self) -> u32 {
        self.id
    }

    /// Express a world contact in this part's pose at the instant of the shot.
    /// Voxel addresses and shape IDs from the trace are already part-local.
    pub fn local_impact(
        &self,
        event: &crate::ballistics::ImpactEvent,
    ) -> Option<crate::ballistics::ImpactEvent> {
        if event.hit.shape_id != self.id {
            return None;
        }
        let inverse = self.rotation.transpose();
        let mut local = *event;
        let offset = DVec3::from_array(event.hit.position) - self.world_pivot;
        local.hit.position = (self.local_pivot + inverse * offset).to_array();
        local.hit.normal = (inverse * DVec3::from_array(event.hit.normal)).to_array();
        local.incoming = (inverse * DVec3::from_array(event.incoming)).to_array();
        Some(local)
    }

    /// Rotate +Z toward +X about Y, matching the vehicle renderer.
    /// Supply the absolute pose of the pivot, including any parent rotation.
    pub fn yaw(
        id: u32,
        model: &'a Model,
        local_pivot: [f64; 3],
        world_pivot: [f64; 3],
        [sin, cos]: [f64; 2],
    ) -> Result<Self, &'static str> {
        let forward = DVec3::new(sin, 0., cos)
            .try_normalize()
            .filter(|axis| axis.is_normalized())
            .ok_or("invalid part heading")?;
        let rotation = DMat3::from_cols(DVec3::Y.cross(forward), DVec3::Y, forward);
        Self::new(id, model, local_pivot, world_pivot, rotation)
    }

    /// General rigid rotation, given a local-to-world quaternion in XYZW order.
    pub fn rotated(
        id: u32,
        model: &'a Model,
        local_pivot: [f64; 3],
        world_pivot: [f64; 3],
        xyzw: [f64; 4],
    ) -> Result<Self, &'static str> {
        let q = DQuat::from_array(xyzw);
        if !q.is_normalized() {
            return Err("invalid part quaternion");
        }
        Self::new(
            id,
            model,
            local_pivot,
            world_pivot,
            DMat3::from_quat(q.normalize()),
        )
    }

    fn new(
        id: u32,
        model: &'a Model,
        local_pivot: [f64; 3],
        world_pivot: [f64; 3],
        rotation: DMat3,
    ) -> Result<Self, &'static str> {
        let local_pivot = DVec3::from_array(local_pivot);
        let world_pivot = DVec3::from_array(world_pivot);
        let half = DVec3::from_array(model.dimensions()?.map(f64::from)) * 0.5;
        let center = world_pivot + rotation * (half - local_pivot);
        let extent = rotation.x_axis.abs() * half.x
            + rotation.y_axis.abs() * half.y
            + rotation.z_axis.abs() * half.z;
        if id == 0 || !center.is_finite() {
            return Err("invalid part ID or pivot");
        }
        // A rotated minimum face can be a maximum face in world space.
        // Expand only the broad phase, never the local voxel test.
        let pad = (world_pivot.abs() + local_pivot.abs() + half) * (16. * f64::EPSILON);
        let margin = pad.max_element();
        let bounds = Bounds {
            lo: center - extent - margin,
            hi: center + extent + margin,
        };
        Ok(Self {
            id,
            model,
            local_pivot,
            world_pivot,
            rotation,
            bounds,
        })
    }

    pub(crate) fn renamed(mut self, id: u32) -> Self {
        self.id = id;
        self
    }
    pub(crate) fn intersect(&self, ray: Ray) -> Option<Hit> {
        let line = Line::new(ray)?;
        self.bounds.entry(line)?;
        self.trace(line)
    }
    fn trace(&self, line: Line) -> Option<Hit> {
        let inverse = self.rotation.transpose();
        let local = Line {
            origin: self.local_pivot + inverse * (line.origin - self.world_pivot),
            direction: inverse * line.direction,
            ..line
        };
        if !local.origin.is_finite() {
            return None;
        }
        let mut hit = local.cast(self.model, self.model.size, self.id)?;
        hit.position = (line.origin + line.direction * (hit.distance / line.length)).to_array();
        hit.normal = (self.rotation * DVec3::from_array(hit.normal)).to_array();
        Some(hit)
    }
}

/// A shared static map plus an immutable set of dynamic parts.
pub struct Scene<'a, G> {
    grid: &'a G,
    size: [u32; 3],
    parts: Index<'a>,
}

impl<'a, G: Grid> Scene<'a, G> {
    /// Prepare once per pose, borrowing all voxel data. No allocation for
    /// up to four parts, including the two-part M1 vehicle.
    pub fn new(grid: &'a G, parts: &'a [Part<'a>]) -> Result<Self, &'static str> {
        Ok(Self {
            grid,
            size: grid.dimensions()?,
            parts: Index::new(parts)?,
        })
    }
}

impl<G: Grid> Trace for Scene<'_, G> {
    fn trace(&self, ray: Ray) -> Option<Hit> {
        let mut line = Line::new(ray)?;
        let dynamic = self.parts.nearest(&mut line);
        // The nearest dynamic hit shortens this walk. Static wins exact ties.
        line.cast(self.grid, self.size, 0).or(dynamic)
    }
}
