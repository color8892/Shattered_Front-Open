use super::*;
use crate::movement::{
    Body,
    Mobility::{Infantry, Tank},
    Motion, advance,
};
use crate::raycast::Grid;
use projection::{Column, synthetic};
use rayon::ThreadPoolBuilder;

fn flat() -> Column {
    Column {
        height: 12,
        air: 20,
        material: 34,
    }
}
fn wall() -> Column {
    Column {
        height: 40,
        ..flat()
    }
}
fn make(width: usize, workers: usize, f: impl Fn(usize, usize) -> Column + Sync) -> Navigation {
    let pool = Arc::new(
        ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap(),
    );
    Navigation::build(pool, width, 7, |s| synthetic(s, width, &f))
}

#[test]
fn dual_flows_choose_only_an_entrance_wide_enough() {
    let n = make(2, 2, |x, z| {
        if (198..202).contains(&x) && !(90..102).contains(&z) {
            wall()
        } else {
            flat()
        }
    });
    let a = [66., 182.];
    let b = [342.25, 182.75];
    assert!(n.reachable(a, b, Infantry));
    assert!(!n.reachable(a, b, Tank));
    assert!(n.route(a, b, Tank).is_none());
    let r = n.route(a, b, Infantry).unwrap();
    assert_eq!(r.version(), n.version());
    assert_eq!(r.destination(), b);
    assert!(n.has_cover(a));
    let c = n.sample([194., 182.]).unwrap();
    assert!(c.infantry && !c.tank);
    assert_eq!(c.cover, [28, 0, 0, 0]);
    assert!(!n.reachable([f64::NAN, 14.], b, Infantry));
    assert!(n.route([402., 14.], b, Infantry).is_none());
    assert!(n.route(a, [199., 20.], Infantry).is_none());
}

struct Block;
fn land(x: usize, z: usize) -> Column {
    if (86..118).contains(&x) && z < 215 {
        wall()
    } else {
        flat()
    }
}
impl Grid for Block {
    fn dimensions(&self) -> Result<[u32; 3], &'static str> {
        Ok([400, 64, 400])
    }
    fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
        if y < u32::from(land(x as usize, z as usize).height) {
            34
        } else {
            0
        }
    }
}

#[test]
fn detour_leaves_and_returns_to_the_same_sector_using_real_sweeps() {
    let n = make(2, 2, land);
    // Source and target islands differ in the same sector. A valid path must
    // cross two entrances to clear the obstruction extending into sector 2.
    let a = [50., 110.];
    let b = [154.25, 110.75];
    for kind in [Infantry, Tank] {
        let mut route = n.route(a, b, kind).unwrap();
        let mut unit = Body::new(kind, [a[0], 12., a[1]]);
        let mut detour = false;
        for _ in 0..1200 {
            let p = [unit.position[0], unit.position[2]];
            if p == b {
                break;
            }
            detour |= p[1] > 215.;
            unit.order(route.waypoint(p));
            advance(&n.pool, &Block, std::slice::from_mut(&mut unit)).unwrap();
            assert_ne!(unit.motion, Motion::Blocked, "{kind:?} {unit:?} {route:?}");
        }
        assert!(detour);
        assert_eq!(unit.position, [b[0], 12., b[1]]);
    }
}

#[test]
fn edited_seam_removes_cover_and_publishes_both_sides() {
    let before = |x: usize, _z: usize| {
        if (198..202).contains(&x) {
            wall()
        } else {
            flat()
        }
    };
    let mut n = make(2, 2, before);
    let a = [154., 98.];
    let b = [246., 98.];
    assert!(!n.reachable(a, b, Infantry));
    let opened = |x, z| {
        if (64..128).contains(&z) {
            flat()
        } else {
            before(x, z)
        }
    };
    let id = 12 + 25 * 6;
    assert_eq!(n.update(8, &[id], |s| synthetic(s, 2, opened)), 2);
    assert_eq!(n.version(), 2);
    assert_eq!(n.sample([194., 98.]).unwrap().cover, [0; 4]);
    for kind in [Infantry, Tank] {
        assert!(n.route(a, b, kind).is_some())
    }
    assert_eq!(n.update(8, &[id], |_| unreachable!()), 0);
    let full = make(2, 1, opened);
    assert_eq!(n.digest, full.digest);
    assert_eq!(n.update(9, &[id], |s| synthetic(s, 2, before)), 2);
    assert!(!n.reachable(a, b, Infantry));
}

#[test]
fn fifo_backlog_and_waypoint_digests_match_with_one_and_eight_workers() {
    let mut one = make(4, 1, |_, _| flat());
    let mut eight = make(4, 8, |_, _| flat());
    assert_eq!(one.state_hash(), eight.state_hash());
    for (steps, pending) in [(4, 4), (4, 0), (0, 0)] {
        for n in [&mut one, &mut eight] {
            // Two edits at separate four-sector junctions.
            let edits = [12 + 50 * 12, 37 + 50 * 37];
            let count = n.update(8, &edits, |s| {
                let mut sector = synthetic(s, 4, |x, z| {
                    if x.abs_diff(z) < 6 && (190..210).contains(&x) {
                        wall()
                    } else {
                        flat()
                    }
                });
                sector.occupancy = occupancy::Builder::new().finish();
                sector
            });
            assert_eq!(
                n.occupied([603, 12, 603], 3),
                if pending > 0 { None } else { Some(false) }
            );
            assert_eq!(count, steps);
            assert_eq!(n.pending(), pending);
        }
        assert_eq!(one.state_hash(), eight.state_hash());
        let digest = |n: &Navigation| {
            n.route([60., 60.], [730., 730.], Infantry)
                .unwrap()
                .state_hash()
        };
        assert_eq!(digest(&one), digest(&eight));
    }
}

#[test]
fn headroom_footprint_and_terrain_relief() {
    let n = make(1, 1, |x, z| match (x, z) {
        (40..80, 40..80) => Column { air: 15, ..flat() },
        (120..140, _) => Column {
            height: 8,
            ..flat()
        },
        _ => flat(),
    });
    let c = n.sample([58., 58.]).unwrap();
    assert!(c.infantry && !c.tank);
    assert!(!n.reachable([30., 58.], [158., 58.], Infantry));
    assert!(!n.sample([199., 199.]).unwrap().infantry);
    assert!(n.sample([200., 199.]).is_none());
}

#[test]
fn skip_one_occupied_point_only_with_clear_sight_and_never_the_destination() {
    let n = make(2, 2, land);
    let start = [50., 110.];
    let goal = [154., 110.];
    let mut route = n.route(start, goal, Infantry).unwrap();
    let first = route.waypoint(start);
    assert_ne!(first, goal);
    let hash = route.state_hash();
    assert!(!route.bypass(&n, [98., 102.], Infantry));
    assert_eq!(route.state_hash(), hash);
    assert!(route.bypass(&n, first, Infantry));
    assert_ne!(route.state_hash(), hash);
    assert_eq!(route.destination(), goal);
    let mut direct = n.route([40., 88.], [40., 102.], Infantry).unwrap();
    assert!(!direct.bypass(&n, [40., 89.], Infantry));
    assert_eq!(direct.waypoint([40., 89.]), [40., 102.]);
}

#[test]
fn central_workshop_envelope_preserves_street_cover_and_tank_detour() {
    // Central training street translated by -3800 in each axis. Use the
    // full 56 x 48 workshop bounds, conservative even around doors.
    let n = make(3, 2, |x, z| {
        if ((82..138).contains(&x) || x < 50) && (268..316).contains(&z) {
            wall()
        } else {
            flat()
        }
    });
    let target = [142., 290.];
    let cover = n.sample(target).unwrap();
    assert!(cover.infantry && cover.cover[2] >= 5);
    assert!(n.route([140., 202.], target, Infantry).is_some());
    let mut r = n.route([104., 200.], [104., 408.], Tank).unwrap();
    assert_ne!(r.waypoint([104., 200.]), r.destination());
}

#[test]
fn mip_seam_and_ground_fields_republish_together_after_rubble_is_removed() {
    use crate::map::{
        TERRAIN_HEIGHT,
        bricks::{BrickMap, DENSE, UNIFORM},
    };
    let row = (SIDE / TILE) as usize;
    let plane = row * row;
    let mut image = BrickMap {
        entries: vec![0; plane * (TERRAIN_HEIGHT / TILE) as usize],
        dense: vec![[0; 4096]],
        stats: Default::default(),
    };
    for z in 0..28 {
        image.entries[z * row..z * row + 28].fill(UNIFORM | 34);
    }
    // The same brick straddles four 50×50 sectors. A lone roof pixel
    // in its far corner also checks y=511 and the last dense sublayer.
    let seam = 12 * row + 12;
    image.entries[seam + plane] = UNIFORM | 34;
    image.entries[seam + 31 * plane] = DENSE;
    image.dense[0][4095] = 34;
    let project = |m: &BrickMap, i: usize| projection::sector(m, i % 2 + i / 2 * WIDTH);
    let build = |m: &BrickMap, n| {
        Navigation::build(
            Arc::new(ThreadPoolBuilder::new().num_threads(n).build().unwrap()),
            2,
            7,
            |i| project(m, i),
        )
    };
    let mut nav = build(&image, 8);
    let before = nav.occupancy_hash();
    let terrain_before = nav.terrain_digest();
    for level in 0..4 {
        assert_eq!(nav.occupied([207, 511, 207], level), Some(true));
        assert_eq!(nav.occupied([207, 479, 207], level), Some(false));
    }
    assert_eq!(nav.occupied([192, 496, 192], 2), Some(true));
    assert_eq!(nav.occupied([192, 496, 192], 1), Some(false));
    assert_eq!(nav.occupied([207, 507, 207], 0), Some(false));
    assert_eq!(nav.occupied([207, 512, 207], 0), None);
    assert_eq!(nav.occupied([207, 511, 207], 4), None);
    assert_eq!(nav.sample([194., 194.]).unwrap().height, 32);
    assert_eq!(nav.sample([186., 194.]).unwrap().cover[0], 16);
    assert!(!nav.sample([190., 194.]).unwrap().infantry);
    image.entries[seam + plane] = 0;
    image.dense[0][4095] = 0;
    let edit = 12 * 25 + 12;
    assert_eq!(
        nav.update(8, &[edit + 625, edit + 31 * 625], |i| project(&image, i)),
        4
    );
    assert_eq!(nav.occupied([192, 496, 192], 2), Some(false));
    assert_eq!(nav.occupied([194, 16, 194], 0), Some(false));
    assert_eq!(nav.occupied([194, 15, 194], 0), Some(true));
    assert_eq!(nav.sample([194., 194.]).unwrap().height, 16);
    assert_eq!(nav.sample([186., 194.]).unwrap().cover[0], 0);
    let cell = nav.sample([190., 194.]).unwrap();
    assert!(cell.infantry && cell.tank);
    let full = build(&image, 1);
    assert_ne!(before, nav.occupancy_hash());
    assert_eq!(nav.occupancy_hash(), full.occupancy_hash());
    assert_eq!(nav.pending(), 0);
    assert_ne!(terrain_before, nav.terrain_digest());
    assert_eq!(nav.terrain_digest(), full.terrain_digest());
}
