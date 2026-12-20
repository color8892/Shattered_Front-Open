use super::*;
use crate::map::{ASPHALT, DIRT};
use rayon::ThreadPoolBuilder;

struct Land(fn(u32, u32, u32) -> u8);
impl Grid for Land {
    fn dimensions(&self) -> Result<[u32; 3], &'static str> {
        Ok([192, 64, 192])
    }
    fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
        assert!(x < 192 && y < 64 && z < 192);
        (self.0)(x, y, z)
    }
}
fn flat(y: u32, id: u8) -> u8 {
    if y < 12 { id } else { AIR }
}
const ROAD: Land = Land(|_, y, _| flat(y, ASPHALT));
fn workers(n: usize) -> ThreadPool {
    ThreadPoolBuilder::new().num_threads(n).build().unwrap()
}
fn moving(kind: Mobility, x: f64, z: f64, goal: f64) -> Body {
    let mut body = Body::new(kind, [x, 12., z]);
    body.order([goal, z]);
    body
}
fn step(pool: &ThreadPool, land: &Land, b: &mut Body) {
    advance(pool, land, std::slice::from_mut(b)).unwrap();
}

#[test]
fn ground_speed_slope_and_low_ledge() {
    let pool = workers(1);
    let dirt = Land(|_, y, _| flat(y, DIRT));
    let rise = Land(|x, y, _| if y < 12 + (x / 16) { ASPHALT } else { AIR });
    let ledge = Land(|x, y, _| {
        if x == 16 && y == 12 {
            52
        } else {
            flat(y, ASPHALT)
        }
    });
    let mut fast = moving(Mobility::Infantry, 14., 20., 60.);
    fast.speed = 12. * KMH;
    let mut slow = fast;
    let mut uphill = fast;
    let mut rubble = fast;
    step(&pool, &ROAD, &mut fast);
    step(&pool, &dirt, &mut slow);
    step(&pool, &rise, &mut uphill);
    step(&pool, &ledge, &mut rubble);
    assert!(rubble.speed > 0. && rubble.speed < slow.speed && slow.speed < fast.speed);
    assert!(uphill.speed > 0. && uphill.speed < fast.speed);
    for _ in 0..120 {
        step(&pool, &rise, &mut uphill);
        step(&pool, &ledge, &mut rubble);
    }
    assert_eq!(uphill.motion, Motion::Arrived);
    assert_eq!(uphill.position, [60., 15., 20.]);
    assert_eq!(ground(&rise, 60.2, 20.), 15.);
    assert_eq!(rubble.position, [60., 12., 20.]);
    assert_eq!(rubble.goal, None);
}

#[test]
fn wall_stops_a_fast_tank_and_a_wide_enough_breach_releases_it() {
    let pool = workers(1);
    let wall = Land(|x, y, z| {
        if x == 80 && y < 40 && z.abs_diff(96) >= 13 {
            52
        } else {
            flat(y, ASPHALT)
        }
    });
    let breach = Land(|x, y, z| {
        if x == 80 && y < 40 && z.abs_diff(96) >= 15 {
            52
        } else {
            flat(y, ASPHALT)
        }
    });
    let mut tank = moving(Mobility::Tank, 51., 96., 130.);
    tank.speed = 60. * KMH;
    step(&pool, &wall, &mut tank);
    assert_eq!(tank.motion, Motion::Blocked);
    assert!(tank.position[0] <= 52.);
    assert_eq!(tank.speed, 0.);
    for _ in 0..80 {
        step(&pool, &breach, &mut tank);
    }
    assert_eq!(tank.position, [130., 12., 96.]);
    assert_eq!(tank.motion, Motion::Arrived);
}

#[test]
fn deep_cut_low_ceiling_and_outside_goal_never_access_outside_grid() {
    let pool = workers(1);
    let roof = Land(|x, y, _| {
        if x == 20 && y == 24 {
            52
        } else {
            flat(y, ASPHALT)
        }
    });
    let crater = Land(|x, y, _| {
        if x >= 20 && y >= 2 {
            AIR
        } else {
            flat(y, DIRT)
        }
    });
    for land in [&roof, &crater] {
        let mut soldier = moving(Mobility::Infantry, 10., 20., 60.);
        for _ in 0..32 {
            step(&pool, land, &mut soldier);
        }
        assert_eq!(soldier.motion, Motion::Blocked);
        assert!(soldier.position[0] <= 18.);
    }
    let mut soldier = moving(Mobility::Infantry, 19., 20., -8.);
    step(&pool, &ROAD, &mut soldier);
    assert_eq!(soldier.motion, Motion::Blocked);
    soldier.order([19., 20.]);
    step(&pool, &ROAD, &mut soldier);
    assert_eq!(soldier.motion, Motion::Arrived);
    assert_eq!(ground(&ROAD, -1., 0.), 0.);
    let mut invalid = [soldier, soldier];
    invalid[1].position[2] = 192.;
    let start = invalid;
    assert!(advance(&pool, &ROAD, &mut invalid).is_err());
    assert_eq!(invalid, start);
}

#[test]
fn a_destroyed_support_drops_the_body_without_lifting_it_to_the_roof() {
    let pool = workers(1);
    let shell = Land(|_, y, _| if y < 3 || y == 58 { 52 } else { AIR });
    let mut b = moving(Mobility::Infantry, 22., 20., 55.);
    b.enabled = false;
    step(&pool, &shell, &mut b);
    assert_eq!(b.position, [22., 3., 20.]);
    assert_eq!(b.goal, None);
    assert_eq!(b.motion, Motion::Idle);
}

#[test]
fn fixed_order_stops_crossing_or_disabled_units_identically_on_one_and_eight_workers() {
    let one = workers(1);
    let eight = workers(8);
    let mut a = [
        moving(Mobility::Infantry, 12., 28., 72.),
        moving(Mobility::Infantry, 72., 28., 12.),
        moving(Mobility::Tank, 100., 104., 32.),
        moving(Mobility::Infantry, 32., 104., 45.),
    ];
    a[3].enabled = false;
    let mut b = a;
    for _ in 0..80 {
        advance(&one, &ROAD, &mut a).unwrap();
        advance(&eight, &ROAD, &mut b).unwrap();
        assert_eq!(a, b);
        assert!(a[1].position[0] - a[0].position[0] >= 5.);
        assert!(a[2].position[0] - a[3].position[0] >= 33.81);
    }
    assert_eq!(a[0].motion, Motion::Blocked);
    assert_eq!(a[2].motion, Motion::Blocked);
    assert_eq!(a[3].position, [32., 12., 104.]);
}
