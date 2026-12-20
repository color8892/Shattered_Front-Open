//! Local functional masks with independent penetrated compartment thresholds.
mod mask;
pub(crate) mod stores;
use super::Unit;
pub use crate::destruction::cache::verify_depot;
use crate::{ballistics::ImpactEvent, flight::penetration_mm, vox_loader::MaterialTable};
use Component as Region;
use glam::DVec3;
pub use mask::{Component, Mask, Systems, Vehicle, functional_mask, prepare_masks, verify_masks};
pub use stores::{FULL_FUEL, Stores, verify_stores};
use voxel_shared::material::Rha;

fn region(p: [u32; 3], material: u8, _turret: bool) -> Option<Component> {
    let surface = functional_mask(Vehicle::Tank).at(p)?;
    match material {
        128..=131 | 210..=211 => Some(Component::Engine),
        132..=133 => Some(Component::Fuel),
        134..=135 => Some(Component::Rack),
        88..=127 | 200..=209 | 212..=213 => Some(surface),
        _ => None,
    }
}

// U12 gives the side-specific protection of the assembly. The material
// palette is a per-cell minimum, not a thickness to sum through this solid
// preview mesh. The roof has no U12 value, so use its actual material.
fn material_minimum(chemical: bool, rha: Rha) -> Option<f64> {
    let minimum = match rha {
        Rha::Unbreakable => return None,
        Rha::Mm(v) => v,
        Rha::Composite {
            kinetic,
            chemical: c,
        } => {
            if chemical {
                c
            } else {
                kinetic
            }
        }
    };
    Some(f64::from(minimum))
}

fn shielding(normal: DVec3, turret: bool, chemical: bool, rha: Rha) -> Option<f64> {
    let plate: f64 = if normal.z > 0.5 {
        match (turret, chemical) {
            (true, true) => 700.,
            (true, false) => 400.,
            (false, true) => 610.,
            (false, false) => 350.,
        }
    } else if normal.z < -0.5 {
        40.
    } else if normal.x.abs() > 0.5 {
        80.
    } else {
        0.
    };
    Some(plate.max(material_minimum(chemical, rha)?))
}

fn resolve(local: &ImpactEvent, table: &MaterialTable, turret: bool) -> Option<Region> {
    let hit = local.hit;
    let region = region(hit.voxel, hit.material, turret)?;
    let normal = DVec3::from_array(hit.normal);
    let direction = DVec3::from_array(local.incoming);
    if local.energy_j <= 0. || !normal.is_normalized() || !direction.is_normalized() {
        return None;
    }
    let effective =
        -direction.dot(normal).clamp(-1., 1.) * penetration_mm(local.ammo_id, local.energy_j);
    let rha = table.properties(hit.material)?.rha_mm;
    let turret = turret || hit.voxel[1] >= 13;
    // The exposed running gear has its own M22 rating, even on the front.
    let resistance = if matches!(region, Region::Gear(_)) {
        material_minimum(matches!(local.ammo_id, 6 | 8), rha)?.max(30.)
    } else if region == Region::Weapon {
        material_minimum(matches!(local.ammo_id, 6 | 8), rha)?
    } else {
        shielding(normal, turret, matches!(local.ammo_id, 6 | 8), rha)?
    };
    (effective > resistance).then_some(region)
}

/// Apply at most one discrete change per hit. Repeated contacts on a disabled
/// region have no additional effect. No structural hit point counter is used.
pub fn disable(unit: &mut Unit, local: &ImpactEvent, table: &MaterialTable, turret: bool) -> bool {
    if !unit.tank() || unit.destroyed {
        return false;
    }
    let Some(part) = resolve(local, table, turret) else {
        return false;
    };
    // The affected width is provisional. Strong rounds remove half of a
    // component's bands, weak penetrations can accumulate across distinct hits.
    let bands = if penetration_mm(local.ammo_id, local.energy_j) >= 100. {
        32
    } else {
        8
    };
    if !unit
        .systems
        .apply(functional_mask(Vehicle::Tank), local.hit.voxel, part, bands)
    {
        return false;
    }
    if matches!(part, Region::Rack | Region::Fuel) {
        let roll = crate::destruction::sample(
            (u64::from(local.shooter_id) << 32) | u64::from(local.projectile_id),
            local.hit.voxel,
        );
        unit.systems.stores.penetrate(part, roll as u32);
        stores::sync(unit);
        return true;
    }
    if !unit.systems.disabled(part) {
        return true;
    }
    match part {
        Region::Gear(i) => {
            unit.tracks |= 1 << i;
            unit.body.speed = 0.;
            if unit.tracks == 3 {
                unit.body.enabled = false;
                unit.body.stop();
            }
        }
        Region::Engine => {
            unit.engine = true;
            unit.body.enabled = false;
            unit.body.stop();
        }
        Region::Crew => {
            unit.crew = true;
            unit.cease();
        }
        Region::Rack => {}
        Region::Weapon => unit.cease(),
        Region::Loader => unit.cooldown = unit.cooldown.saturating_mul(2),
        Region::Fuel | Region::Passengers => {}
    }
    true
}

/// Apply before movement integration, after the route planner issues orders.
/// One surviving track turns the hull toward the broken side at 45°/s.
/// Counter-rotate the turret to keep the current world-space aim.
pub fn constrain(unit: &mut Unit) {
    if !unit.tank() {
        return;
    }
    if unit.systems.stores.fuel == 0 || unit.engine || unit.destroyed || unit.tracks == 3 {
        unit.body.enabled = false;
        unit.body.stop();
    } else if unit.tracks != 0 && unit.body.goal.is_some() {
        let step = std::f64::consts::FRAC_PI_4 / voxel_shared::TICK_HZ as f64;
        let delta = if unit.tracks == 1 { -step } else { step };
        unit.yaw += delta;
        unit.turret_yaw -= delta;
        unit.body.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decal::preview_energy_j, raycast::Hit, vox_loader::load_set};
    use std::path::Path;
    #[test]
    fn tagged_cells_and_preview_regions_do_not_confuse_the_barrel_or_tracks() {
        assert_eq!(region([8, 12, 6], 128, false), Some(Region::Engine));
        assert_eq!(region([14, 10, 40], 134, false), Some(Region::Rack));
        assert_eq!(region([14, 10, 15], 97, false), Some(Region::Engine));
        assert_eq!(region([14, 14, 18], 91, true), Some(Region::Rack));
        assert_eq!(region([14, 14, 37], 116, true), Some(Region::Crew));
        assert_eq!(region([0, 6, 12], 90, false), Some(Region::Gear(0)));
        assert_eq!(region([27, 7, 30], 124, false), Some(Region::Gear(1)));
        assert_eq!(region([27, 7, 30], 208, false), Some(Region::Gear(1)));
        assert_eq!(region([13, 16, 64], 90, true), Some(Region::Weapon));
        assert_eq!(region([14, 10, 44], 0, false), None);
    }
    #[test]
    fn u12_front_plates_depend_on_round_and_part() {
        let steel = Rha::Mm(20.);
        for (turret, kinetic, chemical) in [(false, 350., 610.), (true, 400., 700.)] {
            assert_eq!(shielding(DVec3::Z, turret, false, steel), Some(kinetic));
            assert_eq!(shielding(DVec3::Z, turret, true, steel), Some(chemical));
            assert_eq!(shielding(-DVec3::Z, turret, true, steel), Some(40.));
            assert_eq!(shielding(DVec3::X, turret, false, steel), Some(80.));
        }
    }
    #[test]
    fn tests_incidence_retained_energy_and_front_vs_side_protection() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let table = load_set(&root, &[]).unwrap().material_palette;
        let mut e = ImpactEvent {
            shooter_id: 1,
            projectile_id: 2,
            ammo_id: 5,
            energy_j: preview_energy_j(5).unwrap(),
            incoming: [0., 0., -1.],
            incidence_rad: 0.,
            hit: Hit {
                shape_id: 1,
                voxel: [14, 9, 49],
                material: 98,
                distance: 1.,
                position: [14.5, 9.5, 50.],
                normal: [0., 0., 1.],
            },
        };
        assert_eq!(resolve(&e, &table, false), Some(Region::Crew));
        e.energy_j *= 0.6;
        assert_eq!(resolve(&e, &table, false), None);
        e.ammo_id = 6;
        assert_eq!(resolve(&e, &table, false), None);
        e.incoming = [-1., 0., 0.];
        e.hit.normal = [1., 0., 0.];
        assert_eq!(resolve(&e, &table, false), Some(Region::Crew));
        e.ammo_id = 5;
        e.incoming = [-0.1, 0., 0.99_f64.sqrt()];
        assert_eq!(resolve(&e, &table, false), None);
        e.incoming = [-1., 0., 0.];
        e.ammo_id = 1;
        e.energy_j = preview_energy_j(1).unwrap();
        assert_eq!(resolve(&e, &table, false), None);
    }
}
