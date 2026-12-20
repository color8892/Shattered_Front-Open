//! Fixed-step bridge between the navigation cache, formation planner and local sweeps.
//! A route belongs to a single living roster slot. A new order invalidates only its
//! recipients, even if several commands arrive in one tick.
use super::{Order, RED, Snapshot, TANK, Unit};
use crate::{
    cover,
    destruction::store::Destructible,
    formation,
    map::{Map, SIDE},
    movement::{
        Motion,
        indoor::{self, Local},
    },
    navigation::{Navigation, Route},
};
use rayon::{ThreadPool, prelude::*};
use std::hash::{Hash, Hasher};

mod clear;
mod sweep;
type Point = [f64; 2];
use super::FOOT;

/// Public information about the player's squad. Positions are in XZ cells.
/// Neither routes nor any enemy plan is copied through the display mailbox.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SquadStatus {
    pub destinations: [Option<Point>; RED],
    pub primary: Option<f64>,
    pub trapped: u128,
    pub limited: u128,
    pub guarded: u128,
    pub covered: u128,
    pub clearing: u128,
    pub cleared: u128,
    pub searching: u128,
    pub posted: u128,
    /// Infantry awaiting their departure tick for a Paris landing.
    pub paris_waiting: u128,
    /// Infantry stationed beside the stairwell.
    pub paris_posted: u128,
    pub retreating: u128,
    pub no_cover: u128,
    pub heavy_losses: bool,
    pub rebuilt: u32,
    pub planned: u32,
}
impl Default for SquadStatus {
    fn default() -> Self {
        Self {
            destinations: std::array::from_fn(|_| Default::default()),
            primary: Default::default(),
            trapped: Default::default(),
            limited: Default::default(),
            guarded: Default::default(),
            covered: Default::default(),
            clearing: Default::default(),
            cleared: Default::default(),
            searching: Default::default(),
            posted: Default::default(),
            paris_waiting: 0,
            paris_posted: 0,
            retreating: Default::default(),
            no_cover: Default::default(),
            heavy_losses: Default::default(),
            rebuilt: Default::default(),
            planned: Default::default(),
        }
    }
}

#[derive(Clone, Copy)]
struct Request {
    group: u128,
    objective: Option<Point>, // None is reserved for an explicit withdrawal.
    face: Point,
}
#[derive(Default)]
struct Job {
    request: Option<Request>,
    destination: Option<Point>,
    cover: bool,
    stationed: bool,
    assign: bool,
    plan: bool,
    route: Option<Route>,
    local: Option<Local>,
    entry: Option<[f64; 3]>,
    wait: u8,
    clear: Option<clear::Phase>,
    sweep: Option<sweep::Sweep>,
    rally: Option<([u32; 4], Option<u32>)>,
    escape: bool,
    paris: Option<([u32; 3], Option<[u32; 3]>)>,
}
pub(super) struct Maneuver {
    pub(super) nav: Navigation,
    jobs: [Job; RED],
    towers: Vec<[u32; 5]>,
    paris_stairs: Vec<[u32; 6]>,
}

fn rally_slot(w: u32, rank: u32) -> [u32; 2] {
    if w < 96 {
        return [[41, 35, 24, 15][rank as usize % 4], 58 - 5 * (rank / 4)];
    }
    let cols = ((w - 72) / 8 + 1).min(8);
    [w - 34 - 8 * (rank % cols), 53 + 9 * (rank / cols)]
}

#[test]
fn rally_keeps_eight_separate() {
    for w in 64..=160 {
        for i in 0..8 {
            let [x, z] = rally_slot(w, i);
            assert!(x < w - 21 && z < w - 4);
            for j in 0..i {
                let [a, b] = rally_slot(w, j);
                assert!(a.abs_diff(x).pow(2) + b.abs_diff(z).pow(2) >= 25);
            }
        }
    }
}

fn xz(u: &Unit) -> Point {
    let [x, _, z] = u.body.position;
    [x, z]
}
fn inside(p: Point) -> Point {
    p.map(|v| v.clamp(0., f64::from(SIDE - 1)))
}
fn bits(p: Point) -> [u64; 2] {
    p.map(f64::to_bits)
}

impl Maneuver {
    pub(super) fn new(map: &Map, world: &Destructible) -> Self {
        Self {
            nav: Navigation::new(map, world),
            towers: map.floor_towers().collect(),
            paris_stairs: map.paris_stairs().to_vec(),
            jobs: std::array::from_fn(|_| Job::default()),
        }
    }
    pub(super) fn cancel(&mut self, i: usize) {
        self.jobs[i] = Job::default();
        for j in &mut self.jobs {
            if let Some(r) = &mut j.request {
                r.group &= !(1 << i);
            }
        }
    }
    pub(super) fn request(&mut self, order: Order, s: &mut Snapshot) {
        let (objective, face) = match order {
            Order::Move { at, .. } => (Some(at), [0.; 2]),
            Order::Guard { at, facing, .. } => (Some(at), facing),
            Order::Withdraw { .. } => (None, [0.; 2]),
            _ => return,
        };
        let mask = (0..RED).fold(order.mask(), |m, i| {
            if s.units[i].destroyed
                || s.units[i].aid.busy()
                || s.units[i].engine
                || s.units[i].tracks == 3
            {
                m & !(1 << i)
            } else {
                m
            }
        });
        let group = mask & FOOT;
        if group != 0 {
            for (i, job) in self.jobs[..TANK].iter_mut().enumerate() {
                if group & (1 << i) != 0 {
                    job.request = Some(Request {
                        group,
                        objective,
                        face,
                    });
                    job.assign = true;
                }
            }
        }
        if mask & (1 << TANK) != 0
            && let Some(mut target) = objective
        {
            if group != 0 {
                // The hull stays on its original side of the foot formation.
                let mut offset = xz(&s.units[TANK]);
                for (i, u) in s.units[..TANK].iter().enumerate() {
                    if group & (1 << i) != 0 {
                        for (v, c) in offset.iter_mut().zip(xz(u)) {
                            *v -= c / f64::from(group.count_ones());
                        }
                    }
                }
                let length = (offset[0] * offset[0] + offset[1] * offset[1]).sqrt();
                if length > 1e-6 {
                    for (v, d) in target.iter_mut().zip(offset) {
                        *v += d * 58. / length;
                    }
                } else {
                    target[0] -= 58.;
                }
            }
            let j = &mut self.jobs[TANK];
            j.destination = Some(inside(target));
            j.plan = true;
        }
    }
    // Assign once per command after all replacements in this tick. Use current
    // positions for unselected men so a new group cannot claim their cover.
    fn assign(&mut self, s: &Snapshot) {
        let positions = std::array::from_fn(|i| {
            if s.units[i].destroyed {
                [f64::NAN; 2]
            } else {
                xz(&s.units[i])
            }
        });
        for idx in 0..TANK {
            let j = &self.jobs[idx];
            let Some(req) = j.request.filter(|_| j.assign) else {
                continue;
            };
            let mask = req.group;
            let (layout, site) = capture_layout(
                std::array::from_fn(|i| (mask & (1 << i) != 0).then_some(positions[i])),
                req.objective,
            );
            let slots = std::array::from_fn(|i| {
                if mask & (1 << i) == 0 {
                    self.jobs[i].destination.unwrap_or(positions[i])
                } else {
                    inside(layout[i].unwrap_or(positions[i]))
                }
            });
            let tank = [
                (!s.units[TANK].destroyed).then(|| xz(&s.units[TANK])),
                self.jobs[TANK].destination,
            ];
            let targets = cover::assign(
                &self.nav,
                positions,
                slots,
                mask,
                req.objective,
                req.face,
                tank,
            );
            for (i, job) in self.jobs[..TANK].iter_mut().enumerate() {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let sheltered = targets[i].filter(|&p| site.is_none() || capture_site(p) == site);
                let to = sheltered.or_else(|| req.objective.map(|_| slots[i]));
                job.cover = sheltered.is_some();
                job.assign = false;
                job.destination = to;
                job.plan = to.is_some();
                job.stationed = false;
                job.route = None;
            }
        }
    }

    pub(super) fn paris_landing(&self, point: [f64; 3]) -> bool {
        self.paris_stairs
            .iter()
            .any(|&[x, z, slab, eaves, floors, _]| {
                point[0] == f64::from(x + 10)
                    && point[2] == f64::from(z + 49)
                    && (0..floors).any(|i| point[1] == f64::from(slab + 1 + i * eaves / floors))
            })
    }

    // Reserve serially in arrival order, breaking simultaneous ties by ID.
    // A failed reservation is reported instead of parking on the common goal.
    fn paris_posts(&mut self, s: &mut Snapshot, world: &Destructible) {
        for i in 0..TANK {
            let j = &self.jobs[i];
            let Some((landing, None)) = j.paris else {
                continue;
            };
            let Some(task) = &j.local else {
                s.squad.limited |= 1 << i;
                continue;
            };
            let unit = &s.units[i];
            if j.wait != 0
                || unit.destroyed
                || unit.aid.busy()
                || (!task.at_exit() && (unit.body.position[1] - f64::from(landing[1])).abs() > 8.)
            {
                continue;
            }
            // The last ascending tread can already be level with the floor.
            // Never redirect an active flight before the exit portal.
            if !task.paris_ready() {
                continue;
            }
            let mut local = Local::new(landing.map(f64::from));
            let post = local.paris_post(world, landing, |p| {
                self.jobs[..TANK]
                    .iter()
                    .any(|job| job.paris == Some((landing, Some(p))))
            });
            let job = &mut self.jobs[i];
            job.paris = Some((landing, post));
            job.destination = post.map(|[x, _, z]| [x.into(), z.into()]);
            job.local = post.map(|_| local);
            if post.is_none() {
                s.squad.limited |= 1 << i;
                s.units[i].body.stop();
            }
        }
    }

    pub(super) fn indoor(&mut self, id: usize, mask: u128, mut point: [f64; 3], origin: [f64; 3]) {
        if id < TANK && self.paris_landing(point) {
            let j = &mut self.jobs[id];
            j.paris = Some((point.map(|v| v as u32), None));
            j.wait = Local::paris_delay((mask & ((1 << id) - 1)).count_ones());
            j.destination = Some([point[0], point[2]]);
            j.local = Some(Local::new(point));
            return;
        }
        let from = [origin[0], origin[2]];
        let j = &mut self.jobs[id];
        for &[x, z, w, base, h] in &self.towers {
            let [a, y, b] = point.map(|v| v as u32);
            if !(x..x + w).contains(&a)
                || !(z..z + w).contains(&b)
                || !(base..base + h).contains(&y)
            {
                continue;
            }
            // Use roster order for initial spacing. Final slots follow arrival order.
            let clear = point == [x + w / 2, y, z + w - 16].map(f64::from);
            let search = point == [x + w / 2, y, z + w - 15].map(f64::from);
            if a == x + w / 2
                && (b == z + w - 14 || search || clear)
                && (y - base).is_multiple_of(32)
            {
                if clear {
                    j.clear = Some(clear::Phase::Enter);
                }
                if search {
                    j.sweep = Some(sweep::Sweep::default());
                }
                let rank = (mask & ((1 << id) - 1)).count_ones();
                // Merge both infantry files into a single stream at the entrance.
                // Count simulation ticks, never elapsed render frames.
                j.wait = 12u8.saturating_mul(rank as u8);
                j.rally = Some(([x, y, z, w], None));
                let [i, k] = rally_slot(w, rank);
                point[0] = (x + i).into();
                point[2] = (z + k).into();
            }
            let gate = [f64::from(x + w / 2), f64::from(z + w + 5)];
            let inside =
                (x..x + w).contains(&(from[0] as u32)) && (z..z + w).contains(&(from[1] as u32));
            if !inside
                && ((from[0] - gate[0]).abs() > 40.
                    || from[1] < gate[1] - 5.
                    || from[1] > gate[1] + 110.)
            {
                j.destination = Some([gate[0], (gate[1] + 16.).min(f64::from(SIDE - 1))]);
                j.plan = true;
                j.entry = Some(point);
                return;
            }
            break;
        }
        j.destination = Some([point[0], point[2]]);
        j.local = Some(Local::new(point));
    }
    pub(super) fn escape(&mut self, id: usize) {
        self.jobs[id].escape = true
    }
    fn recover(&mut self, s: &mut Snapshot, world: &Destructible) {
        for (i, j) in self.jobs.iter_mut().enumerate() {
            if !std::mem::take(&mut j.escape) || s.units[i].destroyed || s.units[i].aid.busy() {
                continue;
            }
            if i == TANK {
                let u = &mut s.units[i];
                if !u.crew && indoor::buried(world, u.body) {
                    u.crew = true;
                    u.engine = true;
                    u.systems.stores.escaped = true;
                    u.halt();
                }
                continue;
            }
            let others: Vec<_> = s
                .units
                .iter()
                .enumerate()
                .filter(|(k, u)| *k != i && !u.destroyed && !u.embarked)
                .map(|(_, u)| u.body)
                .collect();
            let u = &mut s.units[i];
            if let Some(p) = indoor::jump(world, u.body, &others) {
                let drop = u.body.position[1] - p[1];
                u.body.position = p;
                if drop > 12. {
                    u.aid.leg = true
                }
                if drop > 32. {
                    u.aid.bleed = super::aid::BLEED;
                }
            }
        }
    }
    pub(super) fn prepare(&mut self, s: &mut Snapshot, pool: &ThreadPool, world: &Destructible) {
        self.recover(s, world);
        s.squad.trapped = 0;
        s.squad.limited = 0;
        self.paris_posts(s, world);
        for (j, u) in self.jobs.iter_mut().zip(&s.units) {
            if let (Some(point), Some([a, b])) = (j.entry, j.destination) {
                let [x, z] = xz(u);
                if (a - x).hypot(b - z) < 18. {
                    j.entry = None;
                    j.plan = false;
                    j.route = None;
                    j.stationed = false;
                    j.destination = Some([point[0], point[2]]);
                    j.local = Some(Local::new(point));
                }
            }
        }
        // Street routes can reverse the two files. Claim the farthest free
        // slot on reaching the final landing, before parallel path searches.
        // Ties on the same tick are broken by stable unit ID.
        for i in 0..TANK {
            let Some((site @ [x, y, z, w], None)) = self.jobs[i].rally else {
                continue;
            };
            let Some(local) = self.jobs[i].local.as_ref() else {
                continue;
            };
            let same_floor =
                self.jobs[i].stationed && self.jobs[i].clear == Some(clear::Phase::Enter);
            if !same_floor && !local.at_exit() {
                continue;
            }
            let rank = (0..TANK as u32)
                .find(|&k| {
                    !self.jobs[..TANK]
                        .iter()
                        .any(|j| j.rally == Some((site, Some(k))))
                })
                .expect("one slot per infantry unit");
            let [a, b] = rally_slot(w, rank);
            let job = &mut self.jobs[i];
            job.rally = Some((site, Some(rank)));
            if same_floor {
                continue;
            }
            job.destination = Some([f64::from(x + a), f64::from(z + b)]);
            job.local.as_mut().unwrap().reserve([x + a, y, z + b]);
        }
        self.clear_rooms(s, world);
        self.sweep(s, world);
        let count = self.jobs.iter().filter(|j| j.local.is_some()).count();
        if count > 0 {
            let version = self.nav.version();
            let solve = |(i, j): (usize, &mut Job)| {
                if j.wait == 0
                    && let Some(task) = j.local.as_mut()
                {
                    task.paris_portals(s.units[i].body, &self.paris_stairs);
                    task.plan_towers(world, version, s.units[i].body, &self.towers);
                    j.stationed = task.arrived;
                }
            };
            if count > 1 && pool.current_num_threads() > 1 {
                pool.install(|| self.jobs.par_iter_mut().enumerate().for_each(solve));
            } else {
                self.jobs.iter_mut().enumerate().for_each(solve)
            }
        }
        self.assign(s);
        let n = self.jobs.iter().filter(|job| job.plan).count();
        if n > 0 {
            let nav = &self.nav;
            let route = |(i, j): (usize, &mut Job)| {
                if j.plan && j.local.is_none() {
                    let unit = &s.units[i];
                    j.route = j
                        .destination
                        .and_then(|goal| nav.route(xz(unit), goal, unit.body.mobility));
                    j.plan = false;
                }
            };
            if n > 1 && pool.current_num_threads() > 1 {
                pool.install(|| self.jobs.par_iter_mut().enumerate().for_each(route));
            } else {
                self.jobs.iter_mut().enumerate().for_each(route);
            }
            s.squad.planned = s.squad.planned.saturating_add(n as u32);
        }
        let mut active = 0u128;
        let mut points = [None; TANK];
        let allies: [_; RED] = std::array::from_fn(|i| {
            let u = &s.units[i];
            (xz(u), !u.destroyed && !u.embarked, u.body.mobility.radius())
        });
        for (i, job) in self.jobs.iter_mut().enumerate() {
            if job.wait > 0 {
                job.wait -= 1;
                s.units[i].body.stop();
                continue;
            }
            if job.stationed {
                continue;
            }
            let u = &mut s.units[i];
            if let Some(task) = job.local.as_mut() {
                if !u.destroyed && !u.embarked && !u.aid.busy() {
                    task.follow(&mut u.body);
                    if task.trapped {
                        s.squad.trapped |= 1 << i;
                    }
                    if task.limited {
                        s.squad.limited |= 1 << i;
                    }
                    job.stationed = task.arrived;
                }
                continue;
            }
            if let Some(r) = job.route.as_mut() {
                let mut p = r.waypoint(xz(u));
                if p != r.destination()
                    && (u.body.motion == Motion::Blocked
                        || allies
                            .iter()
                            .enumerate()
                            .any(|(id, &([x, z], alive, radius))| {
                                let d = radius + u.body.mobility.radius();
                                id != i
                                    && alive
                                    && (x - p[0]) * (x - p[0]) + (z - p[1]) * (z - p[1]) < d * d
                            }))
                    && r.bypass(&self.nav, xz(u), u.body.mobility)
                {
                    p = r.waypoint(xz(u));
                }
                if i == TANK || job.entry.is_some() {
                    u.body.order(p)
                } else {
                    points[i] = Some(p);
                    active |= 1 << i;
                }
            } else if job.destination.is_some() || job.request.is_some() {
                u.body.stop();
                u.body.motion = Motion::Blocked;
            }
        }
        if active == 0 {
            return;
        }
        let bodies = std::array::from_fn(|i| s.units[i].body);
        let tank = (!s.units[TANK].destroyed).then_some(s.units[TANK].body);
        while active != 0 {
            let first = active.trailing_zeros() as usize;
            let Some(req) = self.jobs[first].request else {
                break;
            };
            let group = (req.group | (1 << first)) & active;
            let in_group = |i: usize| group & (1 << i) != 0;
            let waypoints = std::array::from_fn(|i| if in_group(i) { points[i] } else { None });
            let destinations = std::array::from_fn(|i| {
                if in_group(i) {
                    self.jobs[i].destination
                } else {
                    None
                }
            });
            let step = formation::pace_with_tank(bodies, waypoints, destinations, tank);
            for (i, to) in step.into_iter().enumerate() {
                if !in_group(i) {
                    continue;
                }
                if let Some(p) = to {
                    s.units[i].body.order(p);
                } else {
                    s.units[i].body.stop();
                }
            }
            active &= !group;
        }
    }
    pub(super) fn watch(&self, s: &mut Snapshot) {
        for start in [0, RED] {
            let mut mask = 0u128;
            let men = &mut s.units[start..start + TANK];
            for (i, u) in men.iter().enumerate() {
                if !u.destroyed && !u.embarked && !u.aid.busy() {
                    mask |= 1 << i;
                }
            }
            let mut angles = [None; TANK];
            if start == 0 {
                // A direction applies only to the recipients of that move. A
                // later order for one member cannot turn an unrelated fireteam.
                s.squad.guarded = 0;
                s.squad.primary = None;
                for job in &self.jobs[..TANK] {
                    if let Some(req) = job.request
                        && req.face != [0.; 2]
                    {
                        let group = mask & req.group;
                        if group == 0 {
                            continue;
                        }
                        let face = Some(libm::atan2(req.face[0], req.face[1]));
                        s.squad.primary = face;
                        s.squad.guarded |= group;
                        for (dst, src) in angles.iter_mut().zip(formation::watch(group, face)) {
                            if src.is_some() {
                                *dst = src;
                            }
                        }
                        mask &= !group;
                    }
                }
            }
            for (dst, src) in angles.iter_mut().zip(formation::watch(mask, None)) {
                if src.is_some() {
                    *dst = src;
                }
            }
            for (u, angle) in men.iter_mut().zip(angles) {
                if let Some(yaw) = angle
                    && u.body.motion != Motion::Moving
                    && u.target.is_none()
                    && u.aim.is_none()
                {
                    u.yaw = yaw;
                }
            }
        }
        self.observe(s);
    }

    // Drain the terrain budget even on quiet ticks. Never publish a route
    // through a stale obstacle as proof of arrival; local sweeps remain authoritative.
    pub(super) fn finish(&mut self, s: &mut Snapshot, world: &Destructible) {
        let rebuilt = self.nav.refresh(world);
        s.squad.rebuilt = s.squad.rebuilt.saturating_add(rebuilt as u32);
        s.squad.covered = 0;
        s.squad.paris_waiting = 0;
        s.squad.paris_posted = 0;
        s.squad.retreating = 0;
        s.squad.no_cover = 0;
        let mut living = 0;
        for i in 0..RED {
            let u = &s.units[i];
            if u.destroyed || u.embarked || u.aid.down() || u.engine || u.tracks == 3 {
                if let Some(req) = self.jobs[i].request
                    && req.objective.is_some()
                    && !self.jobs[i].stationed
                {
                    for (k, j) in self.jobs[..TANK].iter_mut().enumerate() {
                        if req.group & (1 << k) != 0 && !j.stationed {
                            j.assign = true
                        }
                    }
                }
                if self.jobs[i].destination.is_some()
                    || self.jobs[i].request.is_some()
                    || self.jobs[i].paris.is_some()
                {
                    self.cancel(i);
                }
            } else if i < TANK {
                living += 1;
                if cover::protected(&self.nav, xz(u))
                    && self
                        .nav
                        .sample(xz(u))
                        .is_some_and(|c| (f64::from(c.height) - u.body.position[1]).abs() <= 3.)
                {
                    s.squad.covered |= 1 << i;
                }
            }
            if i == TANK && !u.destroyed && !u.embarked && !u.crew && indoor::buried(world, u.body)
            {
                s.squad.trapped |= 1 << i;
            }
            let j = &mut self.jobs[i];
            if j.paris.is_some() {
                if j.wait > 0 {
                    s.squad.paris_waiting |= 1 << i;
                }
                if j.stationed {
                    s.squad.paris_posted |= 1 << i;
                }
            }
            if j.local.is_some() {
                s.squad.destinations[i] = if j.stationed { None } else { j.destination };
                continue;
            }
            if !j.stationed
                && let Some(target) = j.destination
                && u.body.motion == Motion::Arrived
                && xz(u)
                    .into_iter()
                    .zip(target)
                    .all(|(v, g)| (v - g).abs() < 1e-8)
            {
                j.stationed = true;
                j.route = None;
            }
            let retreat = j.request.is_some_and(|r| r.objective.is_none());
            if retreat && j.stationed {
                // A withdrawal is a one-shot instruction. Losing this cover
                // later must not start another retreat without a player order.
                *j = Job::default();
            } else if rebuilt > 0 {
                // A wall can survive an explosion even when its approach is cut off.
                let inaccessible = j.cover
                    && j.destination.is_some_and(|at| {
                        !cover::protected(&self.nav, at)
                            || !self.nav.reachable(xz(u), at, u.body.mobility)
                    });
                if inaccessible || (retreat && j.destination.is_none()) {
                    j.assign = true;
                } else if !j.stationed && j.destination.is_some() {
                    j.plan = true;
                }
            }
            if retreat && j.request.is_some() && !j.stationed {
                if j.destination.is_some() {
                    s.squad.retreating |= 1 << i;
                } else {
                    s.squad.no_cover |= 1 << i;
                }
            }
            s.squad.destinations[i] = if j.stationed { None } else { j.destination };
        }
        self.search_status(&mut s.squad);
        self.clear_status(&mut s.squad);
        s.squad.heavy_losses = cover::heavy_losses(living, TANK);
    }
    pub(super) fn hash(&self, s: &SquadStatus, h: &mut impl Hasher) {
        (
            self.nav.state_hash(),
            s.covered,
            s.guarded,
            s.trapped,
            s.limited,
            s.heavy_losses,
            s.retreating,
            s.no_cover,
            s.primary.map(f64::to_bits),
            s.planned,
            s.rebuilt,
            s.destinations.map(|p| p.map(bits)),
        )
            .hash(h);
        for j in &self.jobs {
            if let Some(phase) = j.clear {
                phase.hash(h);
            }
            if let Some(scan) = j.sweep {
                scan.hash(h);
            }
            if let Some(paris) = j.paris {
                paris.hash(h);
            }
            if let Some(rally) = j.rally {
                rally.hash(h);
            }
            if j.wait > 0 {
                j.wait.hash(h);
            }
            if let Some(goal) = j.entry {
                goal.map(f64::to_bits).hash(h);
            }
            (
                j.request
                    .map(|r| (r.group, r.objective.map(bits), bits(r.face))),
                j.destination.map(bits),
                j.cover,
                j.stationed,
                j.assign,
                j.plan,
                j.route.as_ref().map(Route::state_hash),
                j.escape,
                &j.local,
            )
                .hash(h);
        }
    }
}

// A squad ordered onto a site must not leave the circle to hug a nearby
// building. Match the same inclusive XZ boundary the adjudicator uses.
fn capture_site([x, z]: Point) -> Option<Point> {
    use super::objectives::{CENTRES, RADIUS};
    CENTRES
        .into_iter()
        .map(|p| p.map(f64::from))
        .find(|&[cx, cz]| {
            let (dx, dz) = (x - cx, z - cz);
            dx * dx + dz * dz <= f64::from(RADIUS * RADIUS)
        })
}
fn capture_layout(
    men: [Option<Point>; TANK],
    objective: Option<Point>,
) -> ([Option<Point>; TANK], Option<Point>) {
    let site = objective.and_then(capture_site);
    let layout = formation::layout(men, objective.unwrap_or([0.; 2]));
    if let Some(center) = site
        && layout.iter().flatten().any(|&p| capture_site(p) != site)
    {
        // Translate the slots together rather than clipping several men to
        // the same rim point. Preserve the exact click for a single man.
        let count = men.iter().flatten().count();
        if count > 8 {
            // A compact 8-column block fits 50 bodies inside a 40-cell ring.
            let mut rank = 0;
            let rows = count.div_ceil(8);
            return (
                men.map(|p| {
                    p.map(|_| {
                        let row = rank / 8;
                        let width = (count - row * 8).min(8);
                        let x = rank % 8;
                        rank += 1;
                        [
                            center[0] + 8. * (x as f64 - (width - 1) as f64 / 2.),
                            center[1] + 8. * (row as f64 - (rows - 1) as f64 / 2.),
                        ]
                    })
                }),
                site,
            );
        }
        return (formation::layout(men, center), site);
    }
    (layout, site)
}

#[cfg(test)]
mod capture_tests {
    use super::*;
    #[test]
    fn two_files_enter_through_one_door() {
        use crate::{battle::Battle, destruction::Demolition, map::bricks::BrickMap, vox_loader};
        use voxel_shared::protocol::TickCommand;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let a = std::sync::Arc::new(vox_loader::load_set(&root, &[]).unwrap());
        let play = |n| {
            let mut m = Map::new(&a, n).unwrap();
            m.place_floors(3882, 3880, 128, 6).unwrap();
            let mut d = Demolition::new(
                &m,
                BrickMap::build_near(&m, [4000, 4000], 400).unwrap(),
                128,
                a.clone(),
                123,
            )
            .unwrap();
            d.enable_structures(&m, false);
            let mut b = Battle::rehearsal(&m, &d, a.clone());
            let order = [TickCommand {
                tick: 1,
                cmd: Order::Indoor {
                    mask: 255,
                    point: [3946., 97., 3994.],
                },
            }];
            for tick in 1..=620 {
                b.step_fixed_30hz(tick, if tick == 1 { &order } else { &[] }, &mut d)
                    .unwrap();
                let s = b.snapshot();
                if s.squad.destinations[..8].iter().all(Option::is_none) {
                    for (i, u) in s.units[..8].iter().enumerate() {
                        let [x, y, z] = u.body.position;
                        assert_eq!(y, 97.);
                        assert!(
                            (x - (3976. - 8. * i as f64)).abs() <= 1. && (z - 3933.).abs() <= 1.
                        );
                    }
                    return (tick, b.state_hash(&d));
                }
            }
            panic!(
                "incomplete floor rally: {:?}",
                b.snapshot().squad.destinations
            );
        };
        assert_eq!(play(8), play(1));
    }
    #[test]
    fn keep_ordered_groups_inside_the_capture_ring() {
        let men = std::array::from_fn(|i| Some([3953., 4021. + i as f64 * 9.]));
        for [x, z] in super::super::objectives::CENTRES.map(|p| p.map(f64::from)) {
            let at = Some([x + 40., z]);
            let (layout, site) = capture_layout(men, at);
            assert_eq!(site, Some([x, z]));
            assert_eq!(layout.iter().flatten().count(), TANK);
            assert!(
                layout
                    .into_iter()
                    .flatten()
                    .all(|p| capture_site(p) == site)
            );
            let mut single = [None; TANK];
            single[3] = men[3];
            assert_eq!(capture_layout(single, at).0[3], at);
            assert_eq!(capture_site([x + 40.1, z]), None);
        }
        assert_eq!(capture_layout(men, None).1, None);
        assert_eq!(capture_site([3942., 4086.]), None);
    }
}
