use super::*;
use crate::map::bricks::{BrickStats, UNIFORM};
fn pair() -> [Actor; 2] {
    let a = Actor {
        feet: [100, 64, 100],
        face: [1024, 0],
        live: true,
        heights: [13, 8, 3],
        ..Actor::default()
    };
    [
        a,
        Actor {
            side: 1,
            feet: [180, 64, 100],
            face: [-1024, 0],
            ..a
        },
    ]
}
fn blank() -> BrickMap {
    BrickMap {
        entries: vec![0; 250000 * 32],
        dense: Vec::new(),
        stats: BrickStats::default(),
    }
}
#[test]
fn shared_report_requires_personal_clearance_and_expires() {
    let mut map = blank();
    let [a, b] = pair();
    let mut agents = [Actor::default(); COUNT];
    agents[0] = a;
    agents[1] = Actor {
        feet: [100, 64, 200],
        // Face the contact at (180,100) from the unobstructed lane.
        face: [640, -800],
        ..a
    };
    agents[9] = b;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let mut s = Sight::new();
    map.entries[8 + 500 * (6 + 500 * 4)] = UNIFORM | 18;
    for t in 1..=10 {
        s.0.step(t, &pool, &map, &[], &mut agents, &Default::default());
    }
    assert!(s.indirect(0, 9));
    assert!(!s.direct(0, 9));
    assert!(s.direct(1, 9));
    assert!(!s.direct(9, 9));
    assert!(!s.direct(0, COUNT));
    agents[1].face = [-1024, 0];
    for t in 11..=41 {
        s.0.step(t, &pool, &map, &[], &mut agents, &Default::default());
        assert!(!s.indirect(0, 9));
        assert_eq!(
            s.0.intelligence[9].state,
            if t <= 40 {
                Detection::Suspicious
            } else {
                Detection::Hidden
            }
        );
    }
}
#[test]
fn posture_motion_camouflage_and_direction() {
    let [a, b] = pair();
    let mut map = blank();
    let score = |m: &BrickMap, a: Actor, b: Actor| {
        let mut p = Pair::default();
        p.sample(
            &a,
            &b,
            1,
            &World {
                smoke: &Default::default(),
                map: m,
                tops: &Tops::default(),
                stagger: false,
            },
            0,
        );
        (p.score, p.intel.reason)
    };
    assert_eq!(score(&map, a, b).0, 96);
    assert_eq!(
        score(
            &map,
            Actor {
                face: [-1024, 0],
                ..a
            },
            b
        )
        .0,
        0
    );
    assert_eq!(score(&map, a, Actor { dark: 2, ..b }).0, 24);
    assert_eq!(score(&map, a, Actor { firing: true, ..b }).0, 384);
    assert_eq!(score(&map, a, Actor { moving: true, ..b }).0, 192);
    map.entries[11 + 500 * (6 + 500 * 3)] = UNIFORM | 2;
    assert_eq!(score(&map, a, b), (48, Reason::Camouflage));
    assert_eq!(bearing(10, 0), 2);
    assert_eq!(bearing(-1, -1), 5);
}
#[test]
fn one_voxel_wall_and_updated_page() {
    let mut map = blank();
    let mut tops = Tops::default();
    let id = 8 + 500 * (6 + 500 * 4);
    map.entries[id] = DENSE;
    map.dense.push([0; 4096]);
    tops.sync(&map, &[]);
    let (a, b) = ([100, 77, 100], [180, 77, 100]);
    assert!(tops.clear(&map, a, b));
    map.dense[0][4 * 16 + 13 * 256] = 18;
    tops.sync(&map, &[id]);
    assert!(!tops.clear(&map, a, b));
    map.dense[0].fill(0);
    tops.sync(&map, &[id]);
    assert!(tops.clear(&map, a, b));
}
