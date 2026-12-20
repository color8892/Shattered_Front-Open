//! M4-14. Fixed roster, up to three support vehicles per side, one delivery per handoff.
//! Vehicle movement shares the navigation graph, with deterministic route cursors.
use super::{COUNT, RED, Snapshot, TANK, Unit, aid, roster::Role};
use crate::{
    destruction::{Blast, Demolition, Edit, store::Destructible},
    map::{Map, SIDE},
    movement::{self, Body, Mobility, Motion},
    navigation::{Navigation, Route},
    raycast::Grid,
};
use rayon::{ThreadPool, prelude::*};
use std::hash::{Hash, Hasher};

pub mod ride;
type Point = [u32; 3];
const LOAD: [u16; 3] = [2000, 1500, 500];
pub fn capacity(role: Role) -> u16 {
    match role {
        Role::Rifle => 120,
        Role::AntiTank => 72,
        Role::Scout => 48,
        Role::Tank => 40,
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct Site {
    pub point: Point,
    pub active: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Network {
    pub sites: [Site; 3],
    pub truck: Site,
    pub carrier: Site,
    pub apc: Site,
    pub gun: super::apc_gun::Gun,
    pub ride: ride::Ride,
    pub passengers: [Option<usize>; 4],
    rear: Point,
    pub headings: [[i8; 2]; 3],
    pub auto: bool,
    pub cargo: [u16; 3],
    pub supply: [u16; 3],
    pub patient: Option<usize>,
    pub medic: Option<usize>,
    pub engineer: Option<usize>,
    pub responding: Option<usize>,
    pub(super) response_goal: Option<(usize, [u64; 2])>,
    dispatch: Option<usize>,
    build: Option<(u8, Point)>,
    pub repair: u16,
    // A truck and depot can both be lost during one tick.
    pending: [Option<(Point, u32)>; 2],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Logistics {
    pub rounds: [u16; COUNT],
    pub sides: [Network; 2],
}
impl Default for Logistics {
    fn default() -> Self {
        Self {
            rounds: [120; COUNT],
            sides: std::array::from_fn(|team| {
                let x = if team == 0 { 64 } else { SIDE - 64 };
                Network {
                    sites: [Site::default(); 3],
                    truck: Site {
                        point: [x, 65, 4000],
                        active: true,
                    },
                    carrier: Site {
                        point: [x, 65, 3952],
                        active: true,
                    },
                    headings: [[if team == 0 { 1 } else { -1 }, 0]; 3],
                    apc: Site::default(),
                    gun: Default::default(),
                    ride: Default::default(),
                    passengers: [None; 4],
                    rear: [x, 65, 4000],
                    auto: true,
                    cargo: LOAD,
                    supply: [0; 3],
                    patient: None,
                    medic: None,
                    engineer: None,
                    responding: None,
                    response_goal: None,
                    dispatch: None,
                    build: None,
                    repair: 0,
                    pending: [None; 2],
                }
            }),
        }
    }
}
impl Logistics {
    pub(super) fn deploy_paris(&mut self) {
        for (team, n) in self.sides.iter_mut().enumerate() {
            let x = if team == 0 { 3760 } else { 4240 };
            n.rear = [x, 113, 4064];
            n.truck.point = n.rear;
            // Keep a separate approach lane clear for group evacuation.
            n.carrier.point = [if team == 0 { 3824 } else { 4176 }, 113, 4000];
            n.apc = Site {
                active: true,
                point: [x, 113, 3936],
            };
        }
    }
}
impl Network {
    pub fn aboard(&self, i: usize) -> bool {
        self.patient == Some(i)
            || self.passengers.contains(&Some(i))
            || self.ride.seats.contains(&Some(i))
    }
    // Collect a nearby group before departing. A waiting ambulance can
    // service a separate casualty while this vehicle returns to the rear.
    fn extract(
        &mut self,
        units: &mut [Unit; COUNT],
        ids: std::ops::Range<usize>,
        objectives: &mut super::objectives::Objectives,
    ) -> Option<Point> {
        if !self.apc.active {
            return None;
        }
        let car = self.apc.point;
        let dest = if self.sites[1].active {
            self.sites[1].point
        } else {
            // Truck and ambulance share the supply point. Stop the APC
            // at its own bay on the same rear line.
            [self.rear[0], self.rear[1], self.rear[2] - 32]
        };
        for slot in &mut self.passengers {
            if let Some(i) = *slot {
                if units[i].destroyed || !units[i].aid.evacuating() {
                    *slot = None;
                } else if near(car, dest, 56) {
                    aid::admit(&mut units[i], i, objectives);
                    *slot = None;
                }
            }
        }
        let mut target = None;
        for i in ids {
            if self.aboard(i) || units[i].destroyed || !units[i].aid.evacuating() {
                continue;
            }
            let p = at(&units[i]);
            if near(car, p, 52) {
                if let Some(slot) = self.passengers.iter_mut().find(|v| v.is_none()) {
                    *slot = Some(i);
                }
            } else if target.is_none()
                && (!self.carrier.active
                    || self.patient.is_some()
                    || !near(self.carrier.point, p, 52))
            {
                target = Some(p);
            }
        }
        if self.passengers.iter().any(Option::is_some) {
            Some(dest)
        } else {
            target
        }
    }
}
fn available(u: &Unit) -> bool {
    !u.destroyed
        && !u.embarked
        && u.body.enabled
        && !u.aid.busy()
        && !u.reaction.prone()
        && u.role == Role::Rifle
}
pub(super) fn can_build(
    units: &[Unit; COUNT],
    team: usize,
    engineer: Option<usize>,
    p: Point,
) -> bool {
    units.iter().enumerate().any(|(i, u)| {
        available(u)
            && usize::from(u.team) == team
            && near(at(u), p, if Some(i) == engineer { 128 } else { 64 })
    })
}
fn at(u: &Unit) -> Point {
    u.body.position.map(|v| v as u32)
}
fn near(a: Point, b: Point, r: u32) -> bool {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(y).pow(2))
        .sum::<u32>()
        <= r * r
}
fn xz([x, _, z]: Point) -> [f64; 2] {
    [x as f64, z as f64]
}
fn obstructed(from: Point, to: Point, p: Point, radius: u32) -> bool {
    let dist = |a: Point| a[0].abs_diff(p[0]).pow(2) + a[2].abs_diff(p[2]).pow(2);
    to[1].abs_diff(p[1]) < 18 && dist(to) < radius * radius && dist(to) <= dist(from)
}
#[derive(Default)]
struct Driver {
    body: Option<Body>,
    route: Option<Route>,
    target: Option<Point>,
}
impl Driver {
    fn advance(
        &mut self,
        car: Site,
        goal: Option<Point>,
        tick: u64,
        nav: &Navigation,
        world: &Destructible,
    ) -> Point {
        let Some(dest) = goal.filter(|p| car.active && !near(car.point, *p, 52)) else {
            self.target = None;
            self.route = None;
            self.body = None;
            return car.point;
        };
        let body = self
            .body
            .get_or_insert_with(|| Body::new(Mobility::Tank, car.point.map(f64::from)));
        if self.target.is_none_or(|p| !near(p, dest, 24))
            || (tick.is_multiple_of(30)
                && (body.motion == Motion::Blocked
                    || self
                        .route
                        .as_ref()
                        .is_none_or(|r| r.version() != nav.version())))
        {
            self.target = Some(dest);
            self.route = [[0, 0], [0, 40], [0, -40], [40, 0], [-40, 0]]
                .into_iter()
                .find_map(|[a, b]| {
                    nav.route(
                        xz(car.point),
                        [dest[0] as f64 + a as f64, dest[2] as f64 + b as f64],
                        Mobility::Tank,
                    )
                });
        }
        if let Some(route) = self.route.as_mut() {
            body.order(route.waypoint([body.position[0], body.position[2]]));
            *body = movement::plan(world, [SIDE, crate::map::HEIGHT, SIDE], *body);
        }
        body.position.map(|v| v as u32)
    }
}
#[derive(Default)]
pub(super) struct Fleet([Driver; 6]);
impl Fleet {
    pub(super) fn hash(&self, h: &mut impl Hasher) {
        for d in &self.0 {
            (
                d.target,
                d.route.as_ref().map(Route::state_hash),
                d.body.map(|b| {
                    (
                        b.position.map(f64::to_bits),
                        b.speed.to_bits(),
                        b.motion == Motion::Blocked,
                    )
                }),
            )
                .hash(h);
        }
    }
    pub(super) fn advance(
        &mut self,
        s: &mut Snapshot,
        nav: &Navigation,
        world: &Destructible,
        pool: &ThreadPool,
    ) {
        let now = s.elapsed_ticks;
        let mut orders = [(Site::default(), None); 6];
        for (team, n) in s.logistics.sides.iter_mut().enumerate() {
            let base = team * RED;
            let tank = base + TANK;
            let rear = n.rear;
            let units = &mut s.units;
            let rounds = &mut s.logistics.rounds;
            let ids = base..tank;
            super::specialists::assign(n, units, team);
            super::specialists::respond(n, units, team != 0 || s.auto_evac, now, nav);
            let [station, hospital, shop] = n.sites;
            if n.patient.is_some_and(|i| {
                units[i].destroyed || !units[i].aid.evacuating() || !n.carrier.active
            }) {
                n.patient = None;
            }
            let mut goal = None;
            if hospital.active {
                for i in ids.clone() {
                    if near(hospital.point, at(&units[i]), 48) && units[i].aid.evacuating() {
                        aid::admit(&mut units[i], i, &mut s.objectives);
                        if n.patient == Some(i) {
                            n.patient = None;
                        }
                    }
                }
            }
            let transporting = n.ride.active();
            let trip = ride::advance(n, units, team, nav, world);
            let pickup = if transporting {
                trip
            } else {
                n.extract(units, ids.clone(), &mut s.objectives)
            };
            orders[team * 3 + 2] = (n.apc, pickup);
            if n.carrier.active {
                if let Some(i) = n.patient {
                    let dest = if hospital.active {
                        hospital.point
                    } else {
                        rear
                    };
                    if near(n.carrier.point, dest, 56) {
                        aid::admit(&mut units[i], i, &mut s.objectives);
                        n.patient = None;
                    } else {
                        goal = Some(dest);
                    }
                } else if let Some(i) = ids.clone().find(|&j| {
                    !n.aboard(j)
                        && !units[j].destroyed
                        && units[j].aid.evacuating()
                        && (!n.apc.active
                            || transporting
                            || pickup != Some(at(&units[j]))
                            || n.passengers.iter().any(Option::is_some))
                }) {
                    let p = at(&units[i]);
                    if near(n.carrier.point, p, 52) {
                        n.patient = Some(i);
                    } else {
                        goal = Some(p);
                    }
                }
            }
            orders[team * 3 + 1] = (n.carrier, goal);
            if now.is_multiple_of(30) {
                if station.active {
                    for i in base..=tank {
                        if !units[i].destroyed && near(station.point, at(&units[i]), 96) {
                            supply(&mut units[i], &mut rounds[i], &mut n.supply);
                        }
                    }
                }
                let assistance = n
                    .engineer
                    .is_some_and(|i| available(&units[i]) && near(at(&units[i]), shop.point, 80));
                let t = &mut units[tank];
                if shop.active
                    && !t.destroyed
                    && !t.crew
                    && near(shop.point, at(t), 80)
                    && t.systems.stores.burning == 0
                {
                    n.repair += 1 + u16::from(assistance);
                    if n.repair >= 10 {
                        let stores = t.systems.stores;
                        t.systems = Default::default();
                        t.systems.stores = stores;
                        t.systems.stores.leaking = false;
                        t.engine = false;
                        t.tracks = 0;
                        t.body.enabled = stores.fuel > 0;
                        n.repair = 0;
                    }
                } else {
                    n.repair = 0;
                }
            }
            if !n.truck.active {
                continue;
            }
            if near(n.truck.point, rear, 60) {
                n.cargo = LOAD;
            }
            if n.dispatch.is_some_and(|i| units[i].destroyed) {
                n.dispatch = None;
            }
            if n.auto && n.dispatch.is_none() && now.is_multiple_of(30) {
                n.dispatch = (base..=tank).find(|&i| {
                    let u = &units[i];
                    !u.destroyed
                        && if u.tank() {
                            u.systems.stores.ammo <= 12 || u.systems.stores.fuel <= 9000
                        } else {
                            rounds[i] * 10 <= 3 * capacity(u.role) || u.aid.bleed > 0
                        }
                });
            }
            let demand = if let Some(i) = n.dispatch {
                let u = &units[i];
                if u.tank() {
                    [
                        u.systems.stores.ammo < 40,
                        u.systems.stores.fuel < 30000,
                        false,
                    ]
                } else {
                    [rounds[i] < capacity(u.role), false, u.aid.bleed > 0]
                }
            } else {
                [false; 3]
            };
            let empty = (0..3).any(|k| demand[k] && n.cargo[k] < if k == 0 { 20 } else { 1 });
            let to = if empty {
                Some(rear)
            } else if let Some(i) = n.dispatch {
                let p = at(&units[i]);
                if near(n.truck.point, p, 60) {
                    supply(&mut units[i], &mut rounds[i], &mut n.cargo);
                    n.dispatch = None;
                    None
                } else {
                    Some(p)
                }
            } else if n.auto && station.active && n.supply != LOAD {
                if !(0..3).any(|k| n.cargo[k] > 0 && n.supply[k] < LOAD[k]) {
                    Some(rear)
                } else if near(n.truck.point, station.point, 60) {
                    for (k, max) in LOAD.into_iter().enumerate() {
                        transfer(&mut n.cargo[k], &mut n.supply[k], max, 1);
                    }
                    None
                } else {
                    Some(station.point)
                }
            } else {
                None
            };
            orders[team * 3] = (n.truck, to);
        }
        if orders.iter().any(|o| o.1.is_some()) {
            pool.install(|| {
                self.0
                    .par_iter_mut()
                    .zip(orders.par_iter_mut())
                    .for_each(|(d, (car, target))| {
                        car.point = d.advance(*car, *target, now, nav, world)
                    })
            });
        }
        let mut parked: [Site; 6] = std::array::from_fn(|i| {
            let n = &s.logistics.sides[i / 3];
            [n.truck, n.carrier, n.apc][i % 3]
        });
        for (i, (site, _)) in orders.iter_mut().enumerate() {
            let start = parked[i].point;
            let end = site.point;
            if !site.active || start == end {
                continue;
            }
            if parked
                .iter()
                .enumerate()
                .any(|(j, v)| i != j && v.active && obstructed(start, end, v.point, 40))
                || s.units.iter().any(|u| {
                    !u.destroyed
                        && u.body.enabled
                        && obstructed(start, end, at(u), if u.tank() { 52 } else { 23 })
                })
            {
                site.point = start;
                self.0[i] = Driver::default();
                continue;
            }
            parked[i] = *site;
            let delta = [0, 2].map(|k| (end[k] as i32 - start[k] as i32).signum() as i8);
            if delta != [0, 0] {
                s.logistics.sides[i / 3].headings[i % 3] = delta;
            }
        }
        for (team, n) in s.logistics.sides.iter_mut().enumerate() {
            n.truck = orders[team * 3].0;
            n.carrier = orders[team * 3 + 1].0;
            n.apc = orders[team * 3 + 2].0;
            for &i in n.passengers.iter().chain(n.ride.seats.iter()).flatten() {
                s.units[i].body.position = n.apc.point.map(f64::from);
                s.units[i].body.enabled = false;
                s.units[i].body.stop();
            }
            if let Some(i) = n.patient {
                s.units[i].body.position = n.carrier.point.map(f64::from);
                s.units[i].body.enabled = false;
                s.units[i].body.stop();
            }
        }
    }
}
fn transfer(src: &mut u16, dst: &mut u16, limit: u16, kg: u16) {
    let n = (*src / kg).min(limit.saturating_sub(*dst));
    *src -= kg * n;
    *dst += n;
}
fn supply(u: &mut Unit, rounds: &mut u16, stock: &mut [u16; 3]) {
    if u.tank() {
        let st = &mut u.systems.stores;
        transfer(&mut stock[0], &mut st.ammo, st.capacity, 20);
        let n = stock[1].min((30000 - st.fuel).div_ceil(20));
        stock[1] -= n;
        let dry = st.fuel == 0;
        st.fuel = st.fuel.saturating_add(n * 20).min(30000);
        if dry
            && st.fuel > 0
            && !u.engine
            && !u.crew
            && !u.destroyed
            && u.tracks != 3
            && !st.escaped
        {
            u.body.enabled = true;
        }
    } else {
        transfer(&mut stock[0], rounds, capacity(u.role), 1);
        if u.aid.bleed > 0 && stock[2] > 0 {
            stock[2] -= 1;
            u.aid.bleed = 0;
            u.aid.treatment = aid::CARE;
        }
    }
}

impl Logistics {
    pub(super) fn issue(&mut self, order: super::Order) -> bool {
        let n = &mut self.sides[0];
        match order {
            super::Order::ToggleSupply => {
                n.auto = !n.auto;
                n.dispatch = None;
            }
            super::Order::Dispatch { mask } => {
                n.dispatch = Some(mask.trailing_zeros() as usize);
                n.auto = false;
            }
            super::Order::Build { kind, point } => n.build = Some((kind, point.map(|v| v as u32))),
            _ => return false,
        }
        true
    }
    pub(super) fn blasts(&mut self, tick: u64) -> impl Iterator<Item = Blast> + '_ {
        self.sides
            .iter_mut()
            .flat_map(|n| n.pending.iter_mut())
            .filter_map(move |slot| {
                slot.take().map(|(p, yield_g)| Blast {
                    center: p.map(f64::from),
                    incoming: [0., -1., 0.],
                    normal: [0., 1., 0.],
                    seed: crate::destruction::sample(tick, p),
                    yield_g,
                })
            })
    }
    fn impact(&mut self, p: Point) {
        for n in &mut self.sides {
            if n.apc.active && near(p, n.apc.point, 24) {
                n.apc.active = false;
                n.passengers = [None; 4];
            }
            if n.truck.active && near(p, n.truck.point, 24) {
                n.truck.active = false;
                n.detonate(n.truck.point, 0);
            }
            if n.carrier.active && near(p, n.carrier.point, 24) {
                n.carrier.active = false;
                n.patient = None;
            }
        }
    }
    pub(super) fn finish(
        &mut self,
        d: &mut Demolition,
        units: &[Unit; COUNT],
        events: &[crate::ballistics::ImpactEvent],
    ) {
        for event in events {
            if crate::destruction::yield_grams(event.ammo_id).unwrap_or(0) > 0 {
                self.impact(event.hit.position.map(|v| v as u32));
            }
        }
        for b in &d.secondary {
            self.impact(b.center.map(|v| v as u32));
        }
        for (team, n) in self.sides.iter_mut().enumerate() {
            for k in 0..3 {
                let site = n.sites[k];
                if site.active && !d.storage().updated().is_empty() {
                    let [x, y, z] = site.point;
                    let mut left = 0;
                    for dx in x - 3..x + 3 {
                        for dz in z - 3..z + 3 {
                            if d.storage().material([dx, y, dz]) != 0 {
                                left += 1;
                            }
                        }
                    }
                    if left < 24 {
                        n.sites[k].active = false;
                        if k == 0 {
                            n.detonate(site.point, 1);
                        }
                    }
                }
            }
            if let Some((kind, p)) = n.build.take() {
                let k = kind as usize;
                if !n.sites[k].active
                    && can_build(units, team, n.engineer, p)
                    && !units
                        .iter()
                        .any(|u| !u.destroyed && near(at(u), p, if u.tank() { 48 } else { 16 }))
                    && let Some(site) = d.build_post(p, kind)
                {
                    n.sites[k] = site;
                }
            }
        }
    }
}
impl Network {
    pub(super) fn queue_post(&mut self, kind: u8, p: Point) -> bool {
        if self.build.is_some()
            || self.sites.get(kind as usize).is_none_or(|v| v.active)
            || p[0] >= SIDE
            || p[2] >= SIDE
            || p[1] >= crate::map::HEIGHT
        {
            return false;
        }
        self.build = Some((kind, p));
        true
    }
    fn detonate(&mut self, p: Point, kind: u8) {
        let goods = if kind == 0 {
            &mut self.cargo
        } else {
            &mut self.supply
        };
        let load = std::mem::take(goods)
            .into_iter()
            .map(u32::from)
            .sum::<u32>();
        if load > 0 {
            self.pending[kind as usize] = Some((p, 2 * load));
        }
    }
}
impl Demolition {
    fn build_post(&mut self, [x, y, z]: Point, kind: u8) -> Option<Site> {
        if !(8..SIDE - 8).contains(&x) || !(8..SIDE - 8).contains(&z) {
            return None;
        }
        let base = movement::ground(self.storage(), x as f64, z as f64) as u32;
        if base == 0 || base + 12 >= crate::map::HEIGHT || base.abs_diff(y) > 2 {
            return None;
        }
        let mut edits = Vec::new();
        for a in x - 8..x + 8 {
            for c in z - 8..z + 8 {
                if self.storage().material([a, base - 1, c]) == 0 {
                    return None;
                }
                for h in 0..12 {
                    let voxel = [a, base + h, c];
                    if self.storage().material(voxel) != 0 {
                        return None;
                    }
                    edits.push(Edit {
                        voxel,
                        before: 0,
                        after: [134, 46, 90][kind as usize],
                    });
                }
            }
        }
        self.install_post(&edits).ok()?;
        Some(Site {
            active: true,
            point: [x, base + 6, z],
        })
    }
}

pub fn verify_logistics(
    map: &Map,
    world: &Destructible,
    snapshot: Snapshot,
) -> Result<u64, &'static str> {
    let units = snapshot.units;
    let mut state = Logistics::default();
    let mut rifle = units[0];
    rifle.role = Role::Rifle;
    rifle.aid.bleed = 200;
    let mut tank = units[TANK];
    tank.systems.stores.ammo = 30;
    tank.systems.stores.fuel = 10000;
    state.rounds[0] = 0;
    let n = &mut state.sides[0];
    supply(&mut rifle, &mut state.rounds[0], &mut n.cargo);
    supply(&mut tank, &mut state.rounds[TANK], &mut n.cargo);
    if !rifle.aid.stable()
        || state.rounds[0] != 120
        || n.cargo != [1680, 500, 499]
        || tank.systems.stores.fuel != 30000
        || tank.systems.stores.ammo != 40
    {
        return Err("incorrect logistics debit");
    }
    let nav = Navigation::new(map, world);
    let mut driver = Driver::default();
    let start = n.truck.point;
    for tick in 1..=24 {
        n.truck.point = driver.advance(n.truck, Some([256, 65, 4000]), tick, &nav, world);
    }
    if n.truck.point == start {
        return Err("supply truck failed to move");
    }
    let point = n.truck.point;
    state.impact(point);
    if state.blasts(26).next().map(|b| b.yield_g) != Some(5358) || state.blasts(27).next().is_some()
    {
        return Err("incorrect logistics blast");
    }
    let mut h = rustc_hash::FxHasher::default();
    state.hash(&mut h);
    // A depleted section at a clear forward depot. A single magazine load
    // can fund only one replacement despite two vacant roster slots.
    let mut s = snapshot;
    s.objectives = super::objectives::Objectives::reinforced();
    for (i, u) in s.units[..TANK].iter_mut().enumerate() {
        u.role = Role::Rifle;
        u.destroyed = i >= 6;
        u.body.position = [256., 65., 4000. + 8. * i as f64];
        u.aid = Default::default();
        s.groups[i] = 0;
    }
    let depot = &mut s.logistics.sides[0];
    depot.sites[0] = Site {
        point: [288, 71, 4000],
        active: true,
    };
    depot.supply[0] = 119;
    let before = s;
    let rejected = super::reserve::front(&mut s, &nav, world, 1).ok_or("front request bypassed")?;
    if rejected.mask != 0 || s != before {
        return Err("short stock mutated roster");
    }
    s.logistics.sides[0].supply[0] = 120;
    let result = super::reserve::front(&mut s, &nav, world, 1).ok_or("front purchase skipped")?;
    if result.mask != 1 << 6
        || result.cost != 10
        || s.logistics.sides[0].supply[0] != 0
        || s.units[6].destroyed
        || !near(at(&s.units[6]), [288, 71, 4000], 72)
        || s.objectives.balance(0).map(|b| b.1) != Some(960)
    {
        return Err("incorrect frontline placement or debit");
    }
    (result, at(&s.units[6]), s.logistics).hash(&mut h);
    super::specialists::verify(snapshot.units, &nav, &mut h)?;
    field::verify(snapshot, &nav, world, &map.shared_pool(), &mut h)?;
    Ok(h.finish())
}

mod field;

#[cfg(test)]
mod tests {
    #[cfg(feature = "paris50")]
    #[test]
    fn paris_apc_pickup_loss_and_delivery() {
        use crate::{map::bricks::BrickMap, vox_loader};
        use std::sync::Arc;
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
        let battle = super::super::Battle::rehearsal(&map, &d, assets).combined_arms(false);
        let mut s = battle.snapshot();
        let nav = &battle.maneuver.nav;
        let pool = map.shared_pool();
        let mut fleet = Fleet::default();
        for n in &s.logistics.sides {
            for site in [n.truck, n.carrier, n.apc] {
                let [x, y, z] = site.point.map(f64::from);
                assert_eq!(movement::ground(d.storage(), x, z), y, "{:?}", site.point);
                assert!(
                    nav.reachable([x, z], xz(n.rear), Mobility::Tank),
                    "{:?}",
                    site.point
                );
            }
        }
        let start = s.logistics.sides[0].apc.point;
        for i in 0..5 {
            let u = &mut s.units[i];
            u.body.position = start.map(f64::from);
            u.body.position[0] += 32.;
            u.body.position[2] += i as f64 * 6.;
            u.aid.treatment = aid::CARE;
            u.aid.requested = true;
        }
        fleet.advance(&mut s, nav, d.storage(), &pool);
        let n = s.logistics.sides[0];
        assert_eq!(n.passengers, [Some(0), Some(1), Some(2), Some(3)]);
        assert!(n.patient.is_none_or(|i| i == 4));
        let mut cut = s.logistics;
        cut.impact(start);
        assert!(!cut.sides[0].apc.active && !cut.sides[0].aboard(0));
        for tick in 1..=150 {
            s.elapsed_ticks = tick;
            fleet.advance(&mut s, nav, d.storage(), &pool);
            if s.units[0].aid.evacuated {
                break;
            }
        }
        assert!(
            s.units[..4].iter().all(|u| u.aid.evacuated),
            "{:?}",
            s.logistics.sides[0]
        );
    }

    use super::*;

    #[test]
    fn simultaneous_losses_detonate_independently_once() {
        let mut s = Logistics::default();
        let truck = s.sides[0].truck.point;
        let depot = [125, 65, 4000];
        s.sides[0].supply = [1, 2, 3];
        s.impact(truck);
        s.sides[0].detonate(depot, 1);
        let events: Vec<_> = s.blasts(30).map(|b| (b.center, b.yield_g)).collect();
        assert_eq!(
            events,
            [(truck.map(f64::from), 8000), (depot.map(f64::from), 12)]
        );
        assert_eq!(s.blasts(31).count(), 0);
    }
    #[test]
    fn refuel_restores_mobility_only_for_operable_tanks() {
        let mut u = Unit {
            team: 0,
            role: Role::Tank,
            body: Body::new(Mobility::Tank, [100., 65., 100.]),
            reaction: Default::default(),
            aid: Default::default(),
            systems: Default::default(),
            yaw: 0.,
            turret_yaw: 0.,
            cooldown: 0,
            flash: 0,
            embarked: false,
            destroyed: false,
            engine: false,
            crew: false,
            tracks: 0,
            target: None,
            aim: None,
        };
        for (engine, tracks) in [(false, 0), (true, 0), (false, 3)] {
            u.engine = engine;
            u.tracks = tracks;
            u.systems.stores.fuel = 0;
            super::super::damage::constrain(&mut u);
            assert!(!u.body.enabled);
            supply(&mut u, &mut 0, &mut [0, 1, 0]);
            assert_eq!(u.systems.stores.fuel, 20);
            assert_eq!(u.body.enabled, !engine && tracks != 3);
        }
    }

    #[test]
    fn transfer_preserves_partial_loads() {
        let (mut kg, mut ammo) = (59, 38);
        transfer(&mut kg, &mut ammo, 40, 20);
        assert_eq!((kg, ammo), (19, 40));
        transfer(&mut kg, &mut ammo, 41, 20);
        assert_eq!((kg, ammo), (19, 40));
    }
    #[test]
    fn fleet_respects_clearance() {
        let p = [100, 65, 100];
        assert!(obstructed([60, 65, 100], [61, 65, 100], p, 40));
        assert!(!obstructed([80, 65, 100], [79, 65, 100], p, 40));
        assert!(!obstructed(
            [60, 65, 100],
            [61, 65, 100],
            [100, 85, 100],
            40
        ));
    }
    #[test]
    fn empty_truck_does_not_explode() {
        let mut s = Logistics::default();
        s.sides[0].cargo = [0; 3];
        s.impact(s.sides[0].truck.point);
        assert!(!s.sides[0].truck.active && s.blasts(1).next().is_none());
    }
}
