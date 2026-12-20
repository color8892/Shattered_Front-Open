use super::*;
use crate::raycast::{Part, Scene};
use crate::vox_loader::Model;
use rayon::ThreadPoolBuilder;
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_4};

fn wall() -> Model {
    Model {
        size: [8, 1, 1],
        cells: vec![0, 0, 0, 0, 0, 0, 0, 18],
    }
}

fn shot() -> Shot {
    Shot {
        shooter_id: 7,
        projectile_id: 4,
        ammo_id: 5,
        energy_j: 3000.0,
        ray: Ray {
            origin: [0.5; 3],
            direction: [2.0, 0.0, 0.0],
            max_distance: 6.5,
        },
    }
}

#[test]
fn oblique_hit_preserves_local_voxel_and_world_geometry() {
    let grid = wall();
    let part = Model {
        size: [1; 3],
        cells: vec![112],
    };
    let parts = [Part::yaw(37, &part, [0.0; 3], [4.0, 0.0, 0.0], [0.0, 1.0]).unwrap()];
    let scene = Scene::new(&grid, &parts).unwrap();
    let mut s = shot();
    s.ray.origin = [3.75, 0.5, 0.25];
    s.ray.direction = [2.0, 0.0, 2.0];
    let mut batch = ImpactBatch::new(1);
    let event = batch.serial(&scene, &[s]).unwrap()[0];
    assert_eq!(event.hit.shape_id, 37);
    assert_eq!(event.hit.voxel, [0; 3]);
    assert_eq!(event.hit.material, 112);
    assert_eq!(event.hit.normal, [-1.0, 0.0, 0.0]);
    assert_eq!(event.hit.position, [4.0, 0.5, 0.5]);
    assert!((event.incidence_rad - FRAC_PI_4).abs() < 1e-12);
    assert!((event.incoming[0] - FRAC_1_SQRT_2).abs() < 1e-12);
    assert_eq!(event.incoming[0], event.incoming[2]);
}

#[test]
fn repeated_contacts_keep_input_order_even_across_worker_partitions() {
    let grid = wall();
    let scene = Scene::new(&grid, &[]).unwrap();
    let mut shots = Vec::new();
    let mut expected = Vec::new();
    for i in 0u32..257 {
        let mut s = shot();
        s.shooter_id = (i * 5) % 7;
        s.projectile_id = (i * 7) % 3;
        s.energy_j += f64::from(i);
        s.ray.origin[0] += f64::from((i * 13) % 5);
        if i.is_multiple_of(11) {
            s.ray.max_distance = 1.0;
        } else {
            expected.push(ImpactEvent {
                shooter_id: s.shooter_id,
                projectile_id: s.projectile_id,
                ammo_id: s.ammo_id,
                energy_j: s.energy_j,
                incoming: [1.0, 0.0, 0.0],
                incidence_rad: 0.0,
                hit: Hit {
                    distance: 7.0 - s.ray.origin[0],
                    position: [7.0, 0.5, 0.5],
                    normal: [-1.0, 0.0, 0.0],
                    voxel: [7, 0, 0],
                    material: 18,
                    shape_id: 0,
                },
            });
        }
        shots.push(s);
    }
    expected.sort_by(|a, b| {
        a.shooter_id
            .cmp(&b.shooter_id)
            .then(a.projectile_id.cmp(&b.projectile_id))
            .then(a.hit.distance.total_cmp(&b.hit.distance))
    });

    let mut batch = ImpactBatch::new(shots.len());
    let baseline = batch.serial(&scene, &shots).unwrap();
    assert_eq!(baseline, expected);
    let digest = impact_digest(baseline);
    let mut swapped = baseline.to_vec();
    swapped.swap(0, 1);
    assert_ne!(impact_digest(&swapped), digest);
    for workers in [1, 2, 8] {
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        for _ in 0..2 {
            let actual = batch.parallel(&pool, &scene, &shots).unwrap();
            assert_eq!(actual, expected);
            assert_eq!(impact_digest(actual), digest);
        }
    }
}

#[test]
fn invalid_shots_and_smaller_batches_never_reuse_stale_events() {
    let grid = wall();
    let scene = Scene::new(&grid, &[]).unwrap();
    let pool = ThreadPoolBuilder::new().num_threads(2).build().unwrap();
    let mut shots = [shot(); 8];
    let mut batch = ImpactBatch::new(shots.len());
    let capacity = |b: &ImpactBatch| (b.slots.len(), b.order.capacity(), b.events.capacity());
    let before = capacity(&batch);
    let all = batch.parallel(&pool, &scene, &shots).unwrap();
    assert_eq!(all.len(), shots.len());
    let first = all[0];

    shots[0].ray.direction = [0.0; 3];
    shots[1].energy_j = f64::INFINITY;
    shots[2].ray.origin[1] = f64::NAN;
    shots[4].energy_j = -1.0;
    shots[5].ray.max_distance = -1.0;
    shots[6].energy_j = f64::NAN;
    shots[7].ray.direction[0] = f64::INFINITY;
    assert_eq!(batch.parallel(&pool, &scene, &shots).unwrap(), &[first]);
    assert!(
        batch
            .parallel(&pool, &scene, &shots[..2])
            .unwrap()
            .is_empty()
    );
    assert!(batch.parallel(&pool, &scene, &[]).unwrap().is_empty());
    assert!(batch.serial(&scene, &[shot(); 9]).is_err());
    assert!(batch.parallel(&pool, &scene, &[shot(); 9]).is_err());
    assert_eq!(batch.serial(&scene, &[shot()]).unwrap(), &[first]);
    assert_eq!(capacity(&batch), before);
}

#[test]
fn malformed_contacts_do_not_escape_into_the_sort() {
    struct Corrupt;
    impl Trace for Corrupt {
        fn trace(&self, ray: Ray) -> Option<Hit> {
            let mut hit = Hit {
                distance: 0.0,
                position: ray.origin,
                normal: [-1.0, 0.0, 0.0],
                voxel: [0; 3],
                material: 18,
                shape_id: 0,
            };
            match ray.origin[0] as usize {
                0 => hit.distance = f64::NAN,
                1 => hit.distance = f64::INFINITY,
                2 => hit.distance = -1.0,
                3 => hit.distance = ray.max_distance + 1.0,
                4 => hit.position[0] = f64::NAN,
                5 => hit.normal = [0.0; 3],
                6 => hit.material = AIR,
                7 => hit.distance = -0.0,
                _ => {}
            }
            Some(hit)
        }
    }
    let mut shots = [shot(); 9];
    for (i, s) in shots.iter_mut().enumerate() {
        s.ray.origin[0] = i as f64;
    }
    let mut batch = ImpactBatch::new(shots.len());
    let events = batch.serial(&Corrupt, &shots).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].hit.position[0], 7.0);
    assert_eq!(events[1].hit.position[0], 8.0);
}
