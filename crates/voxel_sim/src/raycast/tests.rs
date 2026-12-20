use super::*;

fn ray(origin: [f64; 3], direction: [f64; 3]) -> Ray {
    Ray {
        origin,
        direction,
        max_distance: 20.,
    }
}

// Independent oracle: intersect every occupied unit box, with no stepping,
// no scene clipping, no line rescaling and no calls to traversal helpers.
fn reference(grid: &Model, ray: Ray) -> Option<Hit> {
    let [sx, sy, _] = grid.size;
    let mut best: Option<Hit> = None;
    for (i, &material) in grid.cells.iter().enumerate() {
        if material == 0 {
            continue;
        }
        let n = i as u32;
        let voxel = [n % sx, n / sx % sy, n / (sx * sy)];
        let mut enter = f64::NEG_INFINITY;
        let mut exit = f64::INFINITY;
        let mut normal = [0.; 3];
        for (axis, &cell) in voxel.iter().enumerate() {
            let d = ray.direction[axis];
            let local = ray.origin[axis] - f64::from(cell);
            if d == 0. {
                if !(0.0..1.0).contains(&local) {
                    exit = -1.;
                }
                continue;
            }
            let front = if d > 0. { -local } else { 1. - local };
            let back = if d > 0. { 1. - local } else { -local };
            if front / d > enter {
                enter = front / d;
                normal = [0.; 3];
                normal[axis] = -d.signum();
            }
            exit = exit.min(back / d);
        }
        let t = enter.max(0.);
        let distance = t * ray.direction.iter().map(|v| v * v).sum::<f64>().sqrt();
        if t < exit && distance <= ray.max_distance && best.is_none_or(|h| distance < h.distance) {
            best = Some(Hit {
                distance,
                position: std::array::from_fn(|i| ray.origin[i] + ray.direction[i] * t),
                normal,
                voxel,
                material,
                shape_id: 0,
            });
        }
    }
    best
}

#[test]
fn matches_every_box_for_outside_inside_face_edge_and_corner_rays() {
    let model = Model {
        size: [5, 3, 4],
        cells: (1..=60)
            .map(|n| if n % 3 == 0 || n == 47 { n } else { 0 })
            .collect(),
    };
    let scene = Scene::new(&model, &[]).unwrap();
    let points = [-1., 0., 0.5, 2., 3.5, 4., 5.];
    let directions = [
        [1., 0., 0.],
        [0., -1., 0.],
        [0., 0., 1.],
        [3., 5., 1.],
        [-3., -5., -1.],
        [1., 0., -1.],
        [1., 1., 1.],
        [-1., -1., -1.],
        [2., -1., 3.],
        [-1., 2., -3.],
    ];
    for x in points {
        for y in points {
            for z in points {
                for direction in directions {
                    let r = ray([x, y, z], direction);
                    assert_eq!(scene.trace(r), reference(&model, r), "{r:?}");
                }
            }
        }
    }
}

#[test]
fn finite_range_and_axis_scaling() {
    let model = Model {
        size: [3, 1, 1],
        cells: vec![0, 0, 255],
    };
    let scene = Scene::new(&model, &[]).unwrap();
    for speed in [1., 4., f64::MAX, f64::from_bits(1)] {
        let mut r = ray([-2., 0., 0.5], [speed, -0., 0.]);
        assert_eq!(r.normalized().unwrap().direction, [1., 0., 0.]);
        r.max_distance = 4.0_f64.next_down();
        assert_eq!(scene.trace(r), None);
        r.max_distance = 4.;
        let hit = scene.trace(r).unwrap();
        assert_eq!(hit.distance, 4.);
        assert_eq!(hit.position, [2., 0., 0.5]);
        assert_eq!(hit.material, 255);
    }
    let inside = ray([2.25, 0.5, 0.5], [-1., 0., 0.]);
    let hit = scene.trace(inside).unwrap();
    assert_eq!(hit.normal, [1., 0., 0.]);
    assert_eq!(hit.distance, 0.);
    for r in [
        Ray {
            max_distance: -1.,
            ..inside
        },
        Ray {
            max_distance: f64::INFINITY,
            ..inside
        },
        Ray {
            origin: [f64::NAN; 3],
            ..inside
        },
        Ray {
            direction: [f64::INFINITY; 3],
            ..inside
        },
        Ray {
            direction: [0.; 3],
            ..inside
        },
    ] {
        assert!(r.normalized().is_none());
        assert!(scene.trace(r).is_none());
    }
}

fn barrel() -> Model {
    Model {
        size: [2, 1, 3],
        cells: vec![0, 0, 0, 0, 0, 71],
    }
}

#[test]
fn pivot_local_address_world_normal_and_occlusion_across_bvh_branches() {
    let barrel = barrel();
    let part = |id, x| Part::yaw(id, &barrel, [1., 0., 1.], [x, 0., 1.], [1., 0.]).unwrap();
    let mut parts = [
        part(9, 4.),
        part(4, 4.),
        part(1, 5.),
        part(7, 40.),
        part(5, -8.),
    ];
    let mut map = Model {
        size: [9, 1, 1],
        cells: vec![0; 9],
    };
    map.cells[7] = 88;
    let shot = ray([0.25, 0.5, 0.5], [8., 0., 0.]);
    let expected = Hit {
        shape_id: 4,
        voxel: [1, 0, 2],
        material: 71,
        normal: [-1., 0., 0.],
        position: [5., 0.5, 0.5],
        distance: 4.75,
    };
    assert_eq!(
        Scene::new(&map, &parts[..2]).unwrap().trace(shot),
        Some(expected)
    );
    for _ in 0..parts.len() {
        let scene = Scene::new(&map, &parts).unwrap();
        assert_eq!(scene.trace(shot), Some(expected));
        parts.rotate_left(1);
    }
    for x in [5, 3] {
        map.cells[x] = 19;
        let hit = Scene::new(&map, &parts).unwrap().trace(shot).unwrap();
        assert_eq!(
            (hit.shape_id, hit.material, hit.voxel[0]),
            (0, 19, x as u32)
        );
    }
    assert!(Scene::new(&map, &[parts[0]; 2]).is_err());
    assert!(Scene::new(&map, &[parts[0]; 5]).is_err());
}

#[test]
fn rigid_pitch_and_invalid_parts() {
    let model = barrel();
    let part = Part::rotated(8, &model, [0.; 3], [0.; 3], [0.5; 4]).unwrap();
    let parts = [part];
    let scene = Scene::new(&model, &parts).unwrap();
    let hit = scene.trace(ray([2.5, -2., 0.5], [0., 1., 0.])).unwrap();
    assert_eq!(hit.shape_id, part.shape_id());
    assert_eq!(hit.distance, 3.);
    assert_eq!(hit.voxel, [1, 0, 2]);
    assert_eq!(hit.normal, [0., -1., 0.]);
    assert!(Part::yaw(0, &model, [0.; 3], [0.; 3], [0., 1.]).is_err());
    assert!(Part::yaw(1, &model, [0.; 3], [0.; 3], [0.; 2]).is_err());
    assert!(Part::rotated(1, &model, [0.; 3], [0.; 3], [0.; 4]).is_err());
    assert!(
        Scene::new(
            &Model {
                size: [1; 3],
                cells: vec![]
            },
            &[]
        )
        .is_err()
    );
}

#[test]
fn map_edge_clips_before_sampling() {
    struct Edge;
    impl Grid for Edge {
        fn material(&self, voxel: [u32; 3]) -> u8 {
            assert_eq!(voxel, [SIDE - 1, HEIGHT - 1, 0]);
            42
        }
    }
    let scene = Scene::new(&Edge, &[]).unwrap();
    let mut r = ray([f64::from(SIDE), f64::from(HEIGHT), 0.], [0., -1., 0.]);
    assert!(scene.trace(r).is_none());
    r.direction = [-1., -1., 0.];
    assert_eq!(scene.trace(r).unwrap().material, 42);
    r.direction = [1., -1., 0.];
    assert!(scene.trace(r).is_none());
}

#[test]
fn oblique_heading_converts_local_entry_to_world_space() {
    let model = barrel();
    let part = Part::yaw(5, &model, [1., 0., 1.], [100., 2., 50.], [0.6, 0.8]).unwrap();
    let parts = [part];
    let scene = Scene::new(&model, &parts).unwrap();
    // Local start (1.5, 0.5, -2), heading +Z.
    let hit = scene.trace(ray([98.6, 2.5, 47.3], [3., 0., 4.])).unwrap();
    assert_eq!((hit.shape_id, hit.voxel, hit.material), (5, [1, 0, 2], 71));
    assert!((hit.distance - 4.).abs() < 1e-12);
    assert!(DVec3::from_array(hit.position).abs_diff_eq(DVec3::new(101., 2.5, 50.5), 1e-12));
    assert!(DVec3::from_array(hit.normal).abs_diff_eq(DVec3::new(-0.6, 0., -0.8), 1e-12));
}
