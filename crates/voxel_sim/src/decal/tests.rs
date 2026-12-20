use super::*;
use crate::{
    ballistics::{ImpactBatch, Shot},
    raycast::{Hit, Part, Ray, Scene},
    vox_loader::{Model, load_set},
};
use glam::DVec3;
use std::{path::Path, sync::OnceLock};

fn table() -> &'static MaterialTable {
    static TABLE: OnceLock<MaterialTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        load_set(&root, &[]).unwrap().material_palette
    })
}

fn column(cells: &[u8]) -> Model {
    Model {
        size: [1, 1, cells.len() as u32],
        cells: cells.to_vec(),
    }
}

fn event(id: u16, material: u8) -> ImpactEvent {
    ImpactEvent {
        shooter_id: 3,
        projectile_id: 8,
        ammo_id: id,
        energy_j: preview_energy_j(id).unwrap(),
        hit: Hit {
            shape_id: 0,
            voxel: [0; 3],
            position: [0.5, 0.5, 0.],
            normal: [0., 0., -1.],
            material,
            distance: 2.,
        },
        incoming: [0., 0., 1.],
        incidence_rad: 0.,
    }
}

fn mark(index: u32) -> Decal {
    Decal {
        shape_id: 1,
        voxel: [index, 0, 0],
        seed: index,
        position: [index as f32, 0., 0.],
        normal: [0., 0., 1.],
        tangent: [1., 0., 0.],
        radii: [0.2, 0.2],
        kind: DecalKind::Hole,
    }
}

#[test]
fn fifo_wrap_reuses_holes_before_evicting_oldest_live_slot() {
    let mut ring = DecalRing::default();
    let limit = MAX_DECALS as u32;
    for i in 0..limit {
        ring.push(mark(i));
    }
    assert_eq!(ring.remove_voxel(1, [92, 0, 0]), 1);
    ring.push(mark(limit));
    assert_eq!(ring.iter().next(), Some(&mark(0)));
    ring.push(mark(limit + 1));
    assert_eq!(ring.len(), MAX_DECALS);
    assert_eq!(ring.iter().next(), Some(&mark(1)));
    assert_eq!(ring.iter().last(), Some(&mark(limit + 1)));
    assert_eq!(ring.remove_voxel(1, [0; 3]), 0);
    assert_eq!(ring.revision(), u64::from(limit) + 4);
    let mut mirror = vec![None; MAX_DECALS];
    ring.drain_changes(|i, m| {
        assert!(mirror[i].is_none());
        mirror[i] = m;
    });
    assert!(mirror.iter().all(Option::is_some));
    assert_eq!(mirror[0], Some(mark(limit + 1)));
    assert_eq!(mirror[92], Some(mark(limit)));
    ring.drain_changes(|_, _| panic!("duplicate publication"));
    assert_eq!(ring.remove_voxel(1, [limit, 0, 0]), 1);
    let mut changes = vec![];
    ring.drain_changes(|i, m| changes.push((i, m)));
    assert_eq!(changes, [(92, None)]);
}

#[test]
fn collision_and_shared_voxel_do_not_erase_other_targets() {
    let mut ring = DecalRing::default();
    let mut keys = vec![None; BUCKETS];
    let (a, b) = (0..=BUCKETS as u32)
        .find_map(|i| {
            let key = bucket(1, mark(i).voxel);
            keys[key].replace(i).map(|other| (other, i))
        })
        .unwrap();
    let other = Decal {
        shape_id: 2,
        ..mark(a)
    };
    for m in [mark(a), mark(b), mark(a), other] {
        ring.push(m);
    }
    assert_eq!(ring.remove_voxel(1, mark(a).voxel), 2);
    assert_eq!(ring.iter().copied().collect::<Vec<_>>(), [mark(b), other]);
    assert_eq!(ring.remove_voxel(1, mark(b).voxel), 1);
    assert_eq!(ring.remove_voxel(2, mark(a).voxel), 1);
    assert!(ring.is_empty());
    ring.push(mark(10));
    assert_eq!(ring.iter().next(), Some(&mark(10)));
}

#[test]
fn exit_attaches_to_last_solid_and_never_jumps_an_air_gap() {
    let mut ring = DecalRing::default();
    let wall = column(&[68, 68, 0, 88]);
    assert_eq!(ring.record(&event(1, 68), &wall, table()), 2);
    let exit = *ring.iter().last().unwrap();
    assert_eq!(exit.kind, DecalKind::Exit);
    assert_eq!(exit.voxel, [0, 0, 1]);
    assert_eq!(exit.position, [0.5, 0.5, 2.]);
    assert_eq!(exit.normal, [0., 0., 1.]);
    assert_eq!(ring.remove_voxel(0, [0, 0, 1]), 1);
    assert_eq!(ring.len(), 1);
    let mut weak = event(1, 68);
    weak.energy_j *= 0.25;
    assert_eq!(ring.record(&weak, &wall, table()), 1);
    assert!(ring.iter().last().unwrap().radii[0] < ring.iter().next().unwrap().radii[0]);
    assert_eq!(ring.record(&event(4, 52), &column(&[52, 52]), table()), 1);
    assert_eq!(ring.record(&event(4, 52), &column(&[52]), table()), 2);
    assert_eq!(ring.record(&event(5, 52), &column(&[52, 1]), table()), 1);
    assert_eq!(ring.record(&event(5, 112), &column(&[112; 3]), table()), 1);
}

#[test]
fn surface_styles_and_grazing_scratch_follow_local_direction() {
    for (id, style) in [
        (38, DecalKind::Concrete),
        (52, DecalKind::Brick),
        (68, DecalKind::Wood),
        (188, DecalKind::Brick),
        (88, DecalKind::Hole),
    ] {
        let (entry, _) = contact::marks(&event(1, id), &column(&[id]), table()).unwrap();
        assert_eq!(entry.kind, style);
    }
    let mut hit = event(4, 88);
    hit.incoming = DVec3::new(-3., 0., 1.).normalize().to_array();
    let (scratch, exit) = contact::marks(&hit, &column(&[88]), table()).unwrap();
    assert!(exit.is_none());
    assert_eq!(scratch.kind, DecalKind::Scratch);
    assert_eq!(scratch.tangent, [-1., 0., 0.]);
    assert!(scratch.radii[0] > scratch.radii[1]);
}

#[test]
fn oblique_chord_consumes_more_energy_and_negative_exit_keeps_owner() {
    let mut hit = event(1, 60);
    let wall = Model {
        size: [3, 1, 1],
        cells: vec![60; 3],
    };
    hit.hit.voxel = [1, 0, 0];
    hit.hit.position = [1.5, 0.5, 1.];
    hit.hit.normal = [0., 0., 1.];
    hit.incoming = [0., 0., -1.];
    let (_, exit) = contact::marks(&hit, &wall, table()).unwrap();
    let exit = exit.unwrap();
    assert_eq!(exit.voxel, [1, 0, 0]);
    assert_eq!(exit.normal, [0., 0., -1.]);
    hit.incoming = DVec3::new(1., 0., -1.).normalize().to_array();
    assert!(contact::marks(&hit, &wall, table()).unwrap().1.is_none());
}

#[test]
fn stale_and_non_surface_impacts_are_ignored() {
    let mut ring = DecalRing::default();
    let mut hit = event(1, 52);
    for id in [0, 1] {
        assert_eq!(ring.record(&hit, &column(&[id]), table()), 0);
    }
    let wall = column(&[52]);
    hit.hit.position[2] = 0.5;
    assert_eq!(ring.record(&hit, &wall, table()), 0);
    hit.hit.position[2] = 0.;
    hit.incoming = [0.; 3];
    assert_eq!(ring.record(&hit, &wall, table()), 0);
    hit = event(1, 52);
    hit.energy_j = f64::NAN;
    assert_eq!(ring.record(&hit, &wall, table()), 0);
    hit = event(1, 52);
    hit.ammo_id = 12;
    assert_eq!(ring.record(&hit, &wall, table()), 0);
    assert_eq!(ring.revision(), 0);
}

#[test]
fn moving_part_uses_local_frame_for_one_and_eight_workers() {
    let target = column(&[88]);
    let air = column(&[0]);
    let turret = Part::yaw(7, &target, [0.; 3], [10.; 3], [1., 0.]).unwrap();
    let parts = [turret];
    let scene = Scene::new(&air, &parts).unwrap();
    let shots: Vec<_> = (0..32)
        .rev()
        .map(|projectile_id| Shot {
            shooter_id: 1,
            projectile_id,
            ammo_id: 1,
            energy_j: 2_000.,
            ray: Ray {
                origin: [8., 10.5, 9.5],
                direction: [1., 0., 0.],
                max_distance: 5.,
            },
        })
        .collect();
    let run = |workers| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        let mut batch = ImpactBatch::new(shots.len());
        let mut ring = DecalRing::default();
        for hit in batch.parallel(&pool, &scene, &shots).unwrap() {
            let local = turret.local_impact(hit).unwrap();
            assert_eq!(ring.record(&local, &target, table()), 1);
        }
        ring.iter().copied().collect::<Vec<_>>()
    };
    let marks = run(1);
    assert_eq!(marks, run(8));
    assert_eq!(marks.len(), shots.len());
    assert_eq!(marks[0].shape_id, 7);
    assert_eq!(marks[0].position, [0.5, 0.5, 0.]);
    assert_eq!(marks[0].normal, [0., 0., -1.]);
    assert!(turret.local_impact(&event(1, 88)).is_none());
}

#[test]
fn long_low_resistance_shot_can_exit_after_three_hundred_cells() {
    let hit = event(5, 32);
    let (_, exit) = contact::marks(&hit, &column(&[32; 300]), table()).unwrap();
    assert_eq!(exit.unwrap().voxel, [0, 0, 299]);
    assert!(
        contact::marks(&hit, &column(&[32; 500]), table())
            .unwrap()
            .1
            .is_none()
    );
}

#[test]
fn replacing_a_tank_deletes_only_its_two_parts_and_publishes_once() {
    let mut ring = DecalRing::default();
    for shape_id in [1, 0, 4, 2, 3, 1] {
        ring.push(Decal {
            shape_id,
            ..mark(7)
        });
    }
    ring.drain_changes(|_, _| {});
    ring.clear_vehicle_marks(0);
    ring.clear_vehicle_marks(0);
    ring.clear_vehicle_marks(2);
    let mut removed = Vec::new();
    ring.drain_changes(|id, mark| {
        assert!(mark.is_none());
        removed.push(id);
    });
    assert_eq!(removed, [0, 3, 5]);
    assert_eq!(
        ring.iter().map(|m| m.shape_id).collect::<Vec<_>>(),
        [0, 4, 3]
    );
    ring.clear_vehicle_marks(1);
    assert_eq!(ring.len(), 1);
    assert_eq!(ring.remove_voxel(0, mark(7).voxel), 1);
    assert!(ring.is_empty());
}
