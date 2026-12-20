//! Healthy passengers share the four evacuation seats only when the APC is empty.
//! Slot order, integer goals and bounded searches keep pickup and exit deterministic.
use super::*;
use crate::battle::reserve::clear_site;

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub struct Ride {
    pub seats: [Option<usize>; 4],
    pub(in crate::battle) waiting: u128,
    destination: Option<[u32; 2]>,
    pub(in crate::battle) meet: Option<[u32; 2]>,
    ticks: u16,
    retry: u8,
}
impl Ride {
    pub fn active(&self) -> bool {
        self.destination.is_some() || self.seats.iter().any(Option::is_some)
    }
    fn unload(&mut self) {
        self.waiting = 0;
        self.destination = None;
    }
}
fn eligible(u: &Unit, team: usize) -> bool {
    usize::from(u.team) == team
        && !u.tank()
        && !u.destroyed
        && !u.embarked
        && u.body.enabled
        && !u.aid.busy()
        && !u.reaction.prone()
}

pub fn issue(s: &mut Snapshot, mask: u128, at: [f64; 2]) -> bool {
    issue_team(s, 0, mask, at)
}

/// Unit masks are absolute for both teams. A zero mask requests a safe stop.
pub fn issue_team(s: &mut Snapshot, team: usize, mask: u128, at: [f64; 2]) -> bool {
    let Some(n) = s.logistics.sides.get_mut(team) else {
        return false;
    };
    if mask == 0 {
        if !n.ride.active() {
            return false;
        }
        n.ride.unload();
        return true;
    }
    if !n.apc.active
        || n.ride.active()
        || n.passengers.iter().any(Option::is_some)
        || !at.into_iter().all(|v| (2000.0..6000.0).contains(&v))
    {
        return false;
    }
    let base = team * RED;
    let mut waiting = 0u128;
    for i in base..base + TANK {
        if mask & (1u128 << i) != 0 && eligible(&s.units[i], team) {
            waiting |= 1u128 << i;
            if waiting.count_ones() == 4 {
                break;
            }
        }
    }
    if waiting == 0 {
        return false;
    }
    n.ride = Ride {
        waiting,
        destination: Some(at.map(|x| x as u32)),
        ..Ride::default()
    };
    true
}

// Nearby is insufficient: reject upper floors and intervening walls.
fn access(world: &Destructible, car: Point, p: Point) -> bool {
    if p[1].abs_diff(car[1]) > 3 {
        return false;
    }
    let steps = p[0].abs_diff(car[0]).max(p[2].abs_diff(car[2])).max(1);
    (0..=steps).all(|j| {
        let axis = |i: usize| (car[i] * (steps - j) + p[i] * j) / steps;
        [4, 11]
            .into_iter()
            .all(|h| world.material([axis(0), axis(1) + h, axis(2)]) == crate::map::AIR)
    })
}

fn exit(
    n: &Network,
    units: &[Unit; COUNT],
    nav: &Navigation,
    world: &Destructible,
) -> Option<[f64; 3]> {
    let origin = xz(n.apc.point);
    for r in [32., 40., 48.] {
        for [a, b] in [
            [1., 0.],
            [-1., 0.],
            [0., 1.],
            [0., -1.],
            [0.75, 0.75],
            [-0.75, 0.75],
            [0.75, -0.75],
            [-0.75, -0.75],
        ] {
            let p = [origin[0] + r * a, origin[1] + r * b];
            if !p.into_iter().all(|v| (2003.0..5997.0).contains(&v)) {
                continue;
            }
            let Some(pos) = clear_site(nav, world, Mobility::Infantry, p, origin) else {
                continue;
            };
            let q = pos.map(|x| x as u32);
            if [n.truck, n.carrier]
                .iter()
                .any(|v| v.active && near(v.point, q, 24))
                || units.iter().any(|u| {
                    !u.destroyed && !u.embarked && near(at(u), q, if u.tank() { 35 } else { 6 })
                })
                || !access(world, n.apc.point, q)
            {
                continue;
            }
            return Some(pos);
        }
    }
    None
}

pub(super) fn advance(
    n: &mut Network,
    units: &mut [Unit; COUNT],
    team: usize,
    nav: &Navigation,
    world: &Destructible,
) -> Option<Point> {
    if !n.ride.active() {
        return None;
    }
    for seat in &mut n.ride.seats {
        if let Some(i) = *seat
            && (units[i].destroyed || !units[i].embarked)
        {
            units[i].embarked = false;
            *seat = None;
        }
    }
    n.ride.ticks = n.ride.ticks.saturating_add(1);
    let car = n.apc.point;
    let dest = n.ride.destination.and_then(|[x, z]| {
        let goal = [x as f64, z as f64];
        let cell = nav.sample(goal)?;
        nav.reachable(xz(car), goal, Mobility::Tank)
            .then_some([x, u32::from(cell.height), z])
    });
    if n.apc.active
        && n.ride.ticks <= 2700
        && let Some(dest) = dest
    {
        let mut pickup = None;
        let mut pending = n.ride.waiting;
        while pending != 0 {
            let i = pending.trailing_zeros() as usize;
            let bit = 1u128 << i;
            pending &= !bit;
            let u = &mut units[i];
            if !eligible(u, team) || n.ride.ticks > 900 {
                n.ride.waiting &= !bit;
                continue;
            }
            let p = at(u);
            if near(car, p, 52) && access(world, car, p) {
                if let Some(slot) = n.ride.seats.iter_mut().find(|s| s.is_none()) {
                    *slot = Some(i);
                    u.halt();
                    u.embarked = true;
                    u.body.enabled = false;
                    u.body.position = car.map(f64::from);
                }
                n.ride.waiting &= !bit;
            } else if !near(car, p, 52) && nav.reachable(xz(car), xz(p), Mobility::Tank) {
                pickup.get_or_insert(p);
            } else {
                n.ride.waiting &= !bit;
            }
        }
        if pickup.is_some() {
            if let Some([x, z]) = n.ride.meet {
                let goal = [x, car[1], z];
                if !near(car, goal, 52) {
                    return Some(goal);
                }
                n.ride.meet = None;
            }
            return pickup;
        }
        if n.ride.seats.iter().any(Option::is_some) && !near(car, dest, 52) {
            return Some(dest);
        }
    }
    n.ride.unload();
    if n.ride.retry > 0 {
        n.ride.retry -= 1;
        return None;
    }
    for j in 0..4 {
        if let Some(i) = n.ride.seats[j] {
            let Some(pos) = exit(n, units, nav, world) else {
                n.ride.retry = 9;
                return None;
            };
            let u = &mut units[i];
            u.embarked = false;
            u.body.position = pos;
            u.body.enabled = true;
            u.halt();
            n.ride.seats[j] = None;
        }
    }
    n.ride = Ride::default();
    None
}

#[cfg(all(test, feature = "paris50"))]
mod tests {
    use super::*;
    use crate::{battle::Battle, map::bricks::BrickMap, vox_loader};
    use std::sync::Arc;
    #[test]
    fn boarding_capacity_cancel_loss_and_timeout() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = Arc::new(vox_loader::load_set(&root, &[]).unwrap());
        let map = Map::paris(&assets, 8).unwrap();
        let d = Demolition::new(
            &map,
            BrickMap::build_near(&map, [4000, 4000], 600).unwrap(),
            128,
            assets.clone(),
            123,
        )
        .unwrap();
        let mut battle = Battle::rehearsal(&map, &d, assets).combined_arms(false);
        let mut s = battle.snapshot();
        let apc = s.logistics.sides[0].apc.point;
        let goal = xz(s.logistics.sides[0].truck.point);
        // Exercise the whole route from the actual deployment with a real driver.
        let pool = map.shared_pool();
        battle.issue(crate::battle::Order::Ride { mask: 15, at: goal });
        let mut boarded = 0;
        for tick in 1..=450 {
            battle.state.elapsed_ticks = tick;
            battle
                .maneuver
                .prepare(&mut battle.state, &pool, d.storage());
            battle
                .fleet
                .advance(&mut battle.state, &battle.maneuver.nav, d.storage(), &pool);
            battle.move_units(d.storage()).unwrap();
            battle.maneuver.finish(&mut battle.state, d.storage());
            let net = &battle.state.logistics.sides[0];
            boarded = boarded.max(net.ride.seats.iter().flatten().count());
            if !net.ride.active() {
                break;
            }
        }
        let live = battle.snapshot();
        let net = &live.logistics.sides[0];
        assert_eq!(
            boarded,
            4,
            "{:?} {:?}",
            net,
            live.units[..4]
                .iter()
                .map(|u| u.body.position)
                .collect::<Vec<_>>()
        );
        assert!(
            !net.ride.active() && near(net.apc.point, net.truck.point, 60),
            "{:?}",
            net
        );
        assert!(
            live.units[..4]
                .iter()
                .all(|u| u.body.enabled && !u.embarked)
        );

        let nav = &battle.maneuver.nav;
        let step = |s: &mut Snapshot| {
            advance(&mut s.logistics.sides[0], &mut s.units, 0, nav, d.storage())
        };
        for (i, u) in s.units[..5].iter_mut().enumerate() {
            u.body.position = apc.map(f64::from);
            u.body.position[0] += 32.;
            u.body.position[2] += i as f64 * 6.;
        }
        assert!(!issue(&mut s, 31, [f64::NAN, 0.]));
        assert!(issue(&mut s, 31, goal));
        let mut late = s;
        late.logistics.sides[0].ride.ticks = 900;
        assert_eq!(step(&mut late), None);
        assert!(!late.logistics.sides[0].ride.active());
        assert!(step(&mut s).is_some());
        assert!(s.units[..4].iter().all(|u| u.embarked && !u.body.enabled));
        assert!(!s.units[4].embarked);
        for loss in [true, false] {
            let mut stop = s;
            if loss {
                stop.logistics.sides[0].apc.active = false;
            } else {
                assert!(issue(&mut stop, 0, goal));
            }
            assert_eq!(step(&mut stop), None);
            assert!(!stop.logistics.sides[0].ride.active());
            for i in 0..4 {
                let u = &stop.units[i];
                assert!(u.body.enabled && !u.embarked && !near(at(u), apc, 24));
                assert!(stop.units[..i].iter().all(|v| !near(at(u), at(v), 6)));
            }
        }
    }
}
