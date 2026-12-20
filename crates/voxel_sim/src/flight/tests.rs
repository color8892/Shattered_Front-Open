use super::*;
use crate::{
    ballistics::ImpactBatch,
    raycast::{Grid, Scene},
};
use rayon::ThreadPoolBuilder;

#[test]
fn specialist_rounds_use_separate_paths_and_range_tables() {
    for (id, values) in [(3, [9., 6., 4.]), (8, [400.; 3])] {
        let round = Round::new(id).unwrap();
        for (i, value) in values.into_iter().enumerate() {
            let d = i as f64 * 500.;
            let ratio = round.retained(d);
            assert!((d - round.range(ratio)).abs() < 1e-6);
            assert!((penetration_mm(id, ratio * round.initial_j) - value).abs() < 1e-6);
        }
    }
}
fn workers(n: usize) -> ThreadPool {
    ThreadPoolBuilder::new().num_threads(n).build().unwrap()
}

fn point(ray: Ray, t: f64) -> DVec3 {
    DVec3::from_array(ray.origin) + DVec3::from_array(ray.direction) * t
}

#[test]
fn rejects_invalid_and_over_budget_launches_and_reuses_ids() {
    let mut f = FlightPool::new(1);
    let a = [42.; 3];
    let b = [90.; 3];
    let hash = f.state_hash();
    assert!(!f.launch(1, 1, 1, a, a));
    assert!(!f.launch(1, 1, 9, a, b));
    assert!(!f.launch(1, 1, 7, [f64::NAN; 3], b));
    assert!(!f.launch(1, 1, 7, a, [f64::INFINITY; 3]));
    assert_eq!(hash, f.state_hash());
    assert!(f.launch(1, 1, 1, a, b));
    assert!(!f.launch(1, 2, 1, a, b));
    assert!(!f.retire(1, 2));
    assert!(f.retire(1, 1));
    assert!(!f.retire(1, 1));
    assert_eq!(hash, f.state_hash());
    assert!(f.launch(1, 1, 5, a, b));
    f.clear();
    assert_eq!(hash, f.state_hash());
}

#[test]
fn uncompensated_drop_air_drag_and_expiry() {
    let p = workers(1);
    let mut f = FlightPool::new(2);
    let start = [40., 110., 512.];
    let end = [7999., 110., 512.];
    assert!(f.launch_level(1, 1, 5, start, end));
    assert!(!f.launch_level(1, 1, 7, start, end));
    let mut position = DVec3::from_array(start);
    let mut energy = preview_energy_j(5).unwrap();
    let mut speed = 1650.;
    let mut count = 0;
    while !f.is_empty() {
        let s = f.advance(&p)[0];
        let v = s.ray.direction[0] / (DT * CELLS_PER_M);
        assert!(v < speed && v > 0.);
        speed = v;
        assert!(s.energy_j < energy);
        energy = s.energy_j;
        assert!(position.abs_diff_eq(point(s.ray, 0.), 1e-9));
        position = point(s.ray, 1.);
        count += 1;
        assert!(count <= LIFE);
    }
    assert!(count > 15 && position.y < 100. && position.x >= f64::from(SIDE));
    assert!(f.advance(&p).is_empty());
}

#[test]
fn aim_compensation_on_first_intermediate_and_long_segments() {
    let p = workers(1);
    for id in [1, 5, 6, 7] {
        for b in [
            [43., 90., 44.],
            [4032., 134., 1300.],
            [7850., 83., 7750.],
            [40., 150., 40.],
        ] {
            let mut f = FlightPool::new(1);
            assert!(f.launch(7, 1, id, [40., 95., 40.], b));
            let mut reached = false;
            for _ in 0..LIFE {
                let Some(shot) = f.advance(&p).first() else {
                    break;
                };
                let ray = shot.ray;
                let a = point(ray, 0.);
                let d = DVec3::from_array(ray.direction);
                let target = DVec3::from_array(b);
                let t = ((target - a).dot(d) / d.length_squared()).clamp(0., 1.);
                if point(ray, t).abs_diff_eq(target, 1e-6) {
                    reached = true;
                    break;
                }
            }
            assert!(reached, "A{id} at {b:?}");
        }
    }
}

#[test]
fn kinetic_table_columns_and_distance_invariant_chemical_effect() {
    for (id, row) in [
        (1, vec![7., 4., 2.]),
        (5, vec![500., 490., 480., 460.]),
        (6, vec![450.; 4]),
        (7, vec![30.; 4]),
    ] {
        let ammo = Round::new(id).unwrap();
        for (d, expected) in [0., 500., 1000., 2000.].into_iter().zip(row) {
            let fraction = ammo.retained(d);
            assert!((ammo.range(fraction) - d).abs() < 1e-8);
            assert!((penetration_mm(id, ammo.initial_j * fraction) - expected).abs() < 1e-7);
        }
    }
    let p = workers(1);
    let mut f = FlightPool::new(1);
    assert!(f.launch(1, 1, 5, [50., 78., 1.], [7900., 78., 1.]));
    let s = f.advance(&p)[0];
    assert!(contact_energy_j(&s, 0.) > s.energy_j);
    assert!(contact_energy_j(&s, s.ray.max_distance) < s.energy_j);
    assert_eq!(contact_energy_j(&s, f64::NAN), 0.);
    assert_eq!(penetration_mm(1, f64::NAN), 0.);
}

struct Wall(u32);
impl Grid for Wall {
    fn material(&self, [x, y, _]: [u32; 3]) -> u8 {
        if x == 1220 && y < self.0 { 52 } else { 0 }
    }
}

#[test]
fn short_segments_cannot_jump_over_a_one_cell_thick_wall() {
    let p = workers(1);
    for height in [21, 32] {
        let wall = Wall(height);
        let scene = Scene::new(&wall, &[]).unwrap();
        let mut batch = ImpactBatch::new(2);
        let mut f = FlightPool::new(2);
        let start = [20., 20.2, 200.];
        let target = [2420., 20.2, 200.];
        assert!(f.launch_level(2, 1, 1, start, target));
        assert!(f.launch(1, 1, 1, start, target));
        let mut hits = Vec::new();
        for _ in 0..10 {
            for event in batch.parallel(&p, &scene, f.advance(&p)).unwrap() {
                assert_eq!(event.hit.voxel[0], 1220);
                assert!(f.retire(event.shooter_id, event.projectile_id));
                hits.push(event.shooter_id);
            }
        }
        hits.sort_unstable();
        if height == 21 {
            assert_eq!(hits, [2]);
        } else {
            assert_eq!(hits, [1, 2]);
        }
    }
}

#[test]
fn one_and_eight_workers_produce_the_same_live_order_and_segments() {
    let run = |n| {
        let p = workers(n);
        let mut f = FlightPool::new(32);
        for i in (0..32).rev() {
            assert!(f.launch(
                i,
                i + 5,
                [1, 5, 6, 7][i as usize % 4],
                [50., 88. + f64::from(i), 64.],
                [7700., 96., 4000.]
            ));
        }
        let mut out = Vec::new();
        for _ in 0..7 {
            let segments = f.advance(&p).to_vec();
            assert_eq!(segments.len(), 32);
            assert_eq!(segments[0].shooter_id, 31);
            out.push((segments, f.state_hash()));
        }
        out
    };
    assert_eq!(run(1), run(8));
}
