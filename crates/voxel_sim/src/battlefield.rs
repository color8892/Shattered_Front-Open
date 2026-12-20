//! Read-only targeting against a map and the M1 articulated preview vehicle.
//! IDs belong to this snapshot. No hit changes either geometry or simulation state.
use crate::{
    map::Map,
    raycast::{Hit, Part, Ray, Scene, Trace},
    vox_loader::{AssetSet, TANK_PIVOT, TURRET_PIVOT},
};

/// Shape reserved for the ground and workshop foundations.
pub const TERRAIN: u32 = 0;
/// Fixed ID for the hull in the single-vehicle preview.
pub const HULL: u32 = 1;
/// Fixed ID for the moving turret and gun.
pub const TURRET: u32 = 2;
/// Workshop shape IDs follow stable map insertion order.
pub const WORKSHOP: u32 = 3;

/// Build the two rigid parts in voxel coordinates. Yaw rotates +Z toward +X.
/// The second angle is relative to the hull. Rotate the ring about the hull
/// before turning the turret around its own pivot, as in the GPU renderer.
pub fn tank_parts(
    assets: &AssetSet,
    pivot: [f64; 3],
    yaw: f64,
    turret_yaw: f64,
) -> Result<[Part<'_>; 2], &'static str> {
    let hull = TANK_PIVOT.map(f64::from);
    let ring = TURRET_PIVOT.map(f64::from);
    let (s, c) = libm::sincos(yaw);
    let (st, ct) = libm::sincos(yaw + turret_yaw);
    let [dx, dy, dz]: [f64; 3] = std::array::from_fn(|i| ring[i] - hull[i]);
    let center = [
        pivot[0] + dx * c + dz * s,
        pivot[1] + dy,
        pivot[2] + dz * c - dx * s,
    ];
    Ok([
        Part::yaw(HULL, &assets.hull, hull, pivot, [s, c])?,
        Part::yaw(TURRET, &assets.turret, ring, center, [st, ct])?,
    ])
}

/// Borrow the authoritative map for a whole shot batch. All workers see one pose.
pub struct Battlefield<'a> {
    map: &'a Map,
    scene: Scene<'a, Map>,
}
impl<'a> Battlefield<'a> {
    /// Supports a static-only map or the preview's two vehicle parts.
    pub fn new(map: &'a Map, parts: &'a [Part<'a>]) -> Result<Self, &'static str> {
        if parts.len() > 2 || parts.iter().any(|p| p.shape_id() >= WORKSHOP) {
            return Err("reserved workshop shape ID");
        }
        Ok(Self {
            map,
            scene: Scene::new(map, parts)?,
        })
    }
}
impl Trace for Battlefield<'_> {
    fn trace(&self, ray: Ray) -> Option<Hit> {
        self.scene.trace(ray).map(|hit| identify_hit(self.map, hit))
    }
}

/// Resolve a map or clipped preview hit to the corresponding workshop instance
/// and unrotated local cell. Gravel footings remain part of the terrain.
pub fn identify_hit(map: &Map, mut hit: Hit) -> Hit {
    if hit.shape_id == TERRAIN {
        let [x, y, z] = hit.voxel;
        if let Some(idx) = map.building_at(x, z) {
            let building = map.buildings()[idx];
            if y >= building.y {
                let (u, v) = building.original(x, z);
                hit.shape_id = WORKSHOP + idx as u32;
                hit.voxel = [u, y - building.y, v];
            }
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vox_loader::load_set;
    #[test]
    fn rotated_workshops_resolve_back_to_original_model_and_floor_stays_static() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = load_set(&root, &[]).unwrap();
        let mut map = Map::new(&assets, 1).unwrap();
        let idx = map.place(220, 220, 0).unwrap();
        let [w, h, _] = assets.building.size;
        for _ in 0..4 {
            let b = map.buildings()[idx];
            let scene = Battlefield::new(&map, &[]).unwrap();
            let mut samples = 0;
            for x in b.x - b.width / 2..b.x - b.width / 2 + b.width {
                let z = b.z;
                let hit = scene
                    .trace(Ray {
                        origin: [x as f64 + 0.5, 200., z as f64 + 0.5],
                        direction: [0., -1., 0.],
                        max_distance: 200.,
                    })
                    .unwrap();
                if hit.shape_id != TERRAIN {
                    assert_eq!(hit.shape_id, WORKSHOP + idx as u32);
                    let [u, y, v] = hit.voxel;
                    assert_eq!(
                        assets.building.cells[(u + w * (y + h * v)) as usize],
                        hit.material
                    );
                    samples += 1;
                }
            }
            assert!(samples > 0);
            let base = scene
                .trace(Ray {
                    origin: [220.5, -1., 220.5],
                    direction: [0., 1., 0.],
                    max_distance: 3.,
                })
                .unwrap();
            assert_eq!(
                (base.shape_id, base.material),
                (TERRAIN, crate::map::BEDROCK)
            );
            map.rotate(idx).unwrap();
        }
    }
}
