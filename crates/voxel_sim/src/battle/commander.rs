//! M4-08 two-rate commander. No access to the blue
//! order queue, budget, or unconfirmed blue positions in the planner.
mod posts;
mod urban;
use super::{
    Battle, Demolition, RED, Unit, aid,
    objectives::{CENTRES, Point},
    reserve::Kind,
    roster::Role,
};
use crate::{
    detection::{Detection, Intel},
    movement::Motion,
    navigation::{Navigation, Route},
};
use rayon::prelude::*;
use std::hash::{Hash, Hasher};
use voxel_shared::TICK_HZ;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Difficulty {
    Easy,
    #[default]
    Normal,
    Hard,
}
impl Difficulty {
    pub fn next(self) -> Self {
        match self {
            Self::Easy => Self::Normal,
            Self::Normal => Self::Hard,
            Self::Hard => Self::Easy,
        }
    }
    fn strategy(self) -> u64 {
        u64::from(TICK_HZ)
            * match self {
                Self::Easy => 6,
                Self::Normal => 3,
                Self::Hard => 1,
            }
    }
    fn tactics(self) -> u64 {
        match self {
            Self::Easy => 15,
            Self::Normal => 10,
            Self::Hard => 6,
        }
    }
    fn memory(self) -> u64 {
        u64::from(TICK_HZ)
            * match self {
                Self::Easy => 0,
                Self::Normal => 3,
                Self::Hard => 9,
            }
    }
}

/// Aggregate only. A stale sighting can influence approach routes, never targeting.
#[derive(Default, Hash)]
struct Threat {
    pressure: [u8; 3],
    until: [u64; 3],
}
impl Threat {
    fn update(&mut self, now: u64, level: Difficulty, map: &mut ContactMap) {
        for (i, seen) in map.pressure.iter_mut().enumerate() {
            if *seen > 0 {
                self.pressure[i] = *seen;
                self.until[i] = now + level.memory();
            } else if now < self.until[i] {
                *seen = self.pressure[i];
            } else {
                self.pressure[i] = 0;
                self.until[i] = 0;
            }
        }
    }
}

/// Cumulative counters for headless replay checks. Never sent to the player's HUD.
#[derive(Default, Debug, PartialEq, Eq, Hash, Clone, Copy)]
pub struct Report {
    pub decisions: u32,
    pub tactics: u32,
    pub screens: u32,
    pub withdrawals: u32,
    pub advances: u32,
    pub defences: u32,
    pub purchases: u32,
    pub spent: u32,
    pub evacuations: u32,
    pub contacts: u32,
    pub routes: u32,
    pub post_orders: u32,
    pub posts: u32,
    pub garrisons: u32,
    pub flanks: u32,
    pub urban_routes: u32,
    pub urban_cover: u32,
}

#[derive(Default)]
struct Assignment {
    goal: Option<[f64; 2]>,
    route: Option<Route>,
    blocked: bool,
}
/// Only the red roster owns these navigation jobs.

pub struct Commander {
    report: Report,
    threat: Threat,
    order: [usize; 3],
    next_smoke: u64,
    jobs: [Assignment; RED],
}
impl Default for Commander {
    fn default() -> Self {
        Self {
            report: Default::default(),
            threat: Default::default(),
            order: Default::default(),
            next_smoke: Default::default(),
            jobs: std::array::from_fn(|_| Default::default()),
        }
    }
}
impl Commander {
    pub(super) fn hash(&self, h: &mut impl Hasher) {
        self.report.hash(h);
        self.threat.hash(h);
        (self.order, self.next_smoke).hash(h);
        for j in &self.jobs {
            (
                j.goal.map(|v| v.map(f64::to_bits)),
                j.route.as_ref().map(Route::state_hash),
                j.blocked,
            )
                .hash(h);
        }
    }
}

fn xz(u: &Unit) -> [f64; 2] {
    let [x, _, z] = u.body.position;
    [x, z]
}

#[derive(Default)]
struct ContactMap {
    shoulders: [[u8; 2]; 3],
    pressure: [u8; 3],
    armour: Option<usize>,
    sightings: u32,
}
fn observe(
    marks: &[Intel],
    mut lookup: impl FnMut(usize) -> Option<([f64; 2], bool)>,
) -> ContactMap {
    let mut map = ContactMap::default();
    for (id, mark) in marks.iter().take(RED).enumerate() {
        if mark.state != Detection::Confirmed {
            continue;
        }
        if let Some(([x, z], tank)) = lookup(id) {
            map.sightings += 1;
            let mut nearest = 128. * 128.;
            for (i, [cx, cz]) in CENTRES.iter().enumerate() {
                let dx = x - f64::from(*cx);
                let dz = z - f64::from(*cz);
                if dx * dx + dz * dz <= 128. * 128. {
                    map.pressure[i] += 1;
                    map.shoulders[i][usize::from(dz > 0.)] += 1;
                    if tank && dx * dx + dz * dz <= nearest {
                        nearest = dx * dx + dz * dz;
                        map.armour = Some(i);
                    }
                }
            }
        }
    }
    map
}

fn priorities(sites: &[Point; 3], contacts: &ContactMap) -> [usize; 3] {
    let mut order: [usize; 3] = [0, 1, 2];
    order.sort_unstable_by_key(|&i| {
        let p = sites[i];
        let priority = if p.owner == Some(1) && (p.challenger == Some(0) || p.contested) {
            0
        } else if p.challenger == Some(1) {
            1
        } else if p.owner == Some(0) {
            2
        } else if p.owner.is_none() {
            3
        } else {
            4
        };
        (priority, contacts.pressure[i], i.abs_diff(1), i)
    });
    order
}

// Keep one rear rifle on the most threatened owned flag while other troops advance.
// Leave at least two ready foot soldiers for the main effort.
fn guard_site(points: &[Point; 3], contacts: &ContactMap, headcount: usize) -> Option<usize> {
    if headcount < 3 {
        return None;
    }
    (0..3)
        .filter(|&i| points[i].owner == Some(1))
        .min_by_key(|&i| {
            (
                !(points[i].contested || points[i].challenger == Some(0)),
                std::cmp::Reverse(contacts.pressure[i]),
                i.abs_diff(1),
                i,
            )
        })
}

fn mobile(u: &Unit) -> bool {
    !u.destroyed && !u.embarked && !u.crew && !u.engine && u.tracks == 0 && !u.aid.busy()
}

fn plan(j: &mut Assignment, u: &Unit, nav: &Navigation, goal: [f64; 2]) -> bool {
    let from = xz(u);
    if j.goal == Some(goal)
        && !j.blocked
        && j.route
            .as_ref()
            .is_some_and(|r| r.version() == nav.version())
    {
        return false;
    }
    let delta = if u.tank() { 64. } else { 10. };
    let offsets = if j.blocked && (!nav.paris || !cfg!(feature = "paris50") || j.goal == Some(goal))
    {
        [delta, -delta, 0.]
    } else {
        [0., delta, -delta]
    };
    j.goal = Some(goal);
    j.blocked = false;
    j.route = offsets
        .into_iter()
        .map(|dz| [goal[0], goal[1] + dz])
        .find_map(|p| nav.route(from, p, u.body.mobility));
    true
}

impl Battle {
    /// Deterministic strategic activity, excluding timing and private routes.
    pub fn ai_report(&self) -> Report {
        self.commander.report
    }

    fn recruit(&mut self, damage: &mut Demolition) {
        // Infantry take priority when the side cannot hold a flag.
        let foot = self.state.units[RED..]
            .iter()
            .filter(|u| !u.destroyed && !u.embarked && !u.tank() && !u.aid.down())
            .count();
        let order = if foot < 3 {
            [Kind::Rifle, Kind::Tank]
        } else {
            [Kind::Tank, Kind::Rifle]
        };
        for kind in order {
            let receipt = self.replace(damage, 1, kind);
            if receipt.mask == 0 {
                continue;
            }
            let r = &mut self.commander.report;
            r.purchases += receipt.mask.count_ones();
            r.spent += receipt.cost;
            for (i, j) in self.commander.jobs.iter_mut().enumerate() {
                if receipt.mask & (1 << (RED + i)) != 0 {
                    *j = Assignment::default();
                }
            }
        }
    }

    fn think(&mut self, strategic: bool) {
        let s = &mut self.state;
        let mut contacts = observe(&self.sight.red_intel(), |id| {
            let u = &s.units[id];
            (!u.destroyed && !u.embarked && !u.aid.down()).then(|| (xz(u), u.tank()))
        });
        let points = &s.objectives.points;
        let now = s.elapsed_ticks;
        let level = s.difficulty;
        self.commander.threat.update(now, level, &mut contacts);
        let r = &mut self.commander.report;
        r.tactics += 1;
        if strategic {
            self.commander.order = priorities(points, &contacts);
            r.decisions += 1;
        }
        let order = self.commander.order;
        r.contacts += contacts.sightings;
        let mut evacuate = 0u128;
        for (i, u) in s.units[RED..].iter().enumerate() {
            if !u.destroyed
                && !u.embarked
                && u.aid.stable()
                && !u.aid.requested
                && !u.aid.evacuating()
            {
                evacuate |= 1 << (RED + i);
            }
        }
        if evacuate != 0 {
            r.evacuations += evacuate.count_ones();
            aid::evacuate(&mut s.units, evacuate);
        }
        let own = &s.units[RED..];
        let mut goals = [None; RED];
        let mut slots = <[urban::Slots; 3]>::default();
        let mut urban = [None; RED];
        let mut lead = true;
        let mut retreat = 0u128;
        let depot = s.logistics.sides[1].sites[0];
        let truck = s.logistics.sides[1].truck;
        let rally = if depot.active { depot } else { truck };
        let mut flank = false;
        let patrol = own
            .iter()
            .enumerate()
            .filter(|(_, u)| mobile(u))
            .min_by_key(|(i, u)| (u.role != Role::Scout, u.tank(), *i))
            .map(|(i, _)| i);
        let secure = points
            .iter()
            .all(|p| p.owner == Some(1) && !p.contested && p.challenger.is_none());
        let guard = guard_site(
            points,
            &contacts,
            own.iter().filter(|u| mobile(u) && !u.tank()).count(),
        )
        .and_then(|site| {
            own.iter()
                .enumerate()
                .rev()
                .find(|(i, u)| {
                    mobile(u)
                        && u.role == Role::Rifle
                        && s.logistics.rounds[RED + *i] > 0
                        && !(secure && patrol == Some(*i))
                })
                .map(|(i, _)| (i, site))
        });
        for (i, u) in own.iter().enumerate() {
            if !mobile(u) {
                continue;
            }
            let rounds = s.logistics.rounds[RED + i];
            let low = rounds == 0
                || (level == Difficulty::Hard && rounds <= super::logistics::capacity(u.role) / 10);
            if !u.tank()
                && low
                && rally.active
                && (now >= level.strategy() || level != Difficulty::Easy)
            {
                let [x, _, z] = rally.point;
                goals[i] = Some([f64::from(x) + 16., f64::from(z)]);
                retreat |= 1 << i;
                r.withdrawals += 1;
                continue;
            }
            let site = if let Some((_, site)) = guard.filter(|(id, _)| *id == i) {
                r.garrisons += 1;
                site
            } else if lead && !u.tank() {
                lead = false;
                order[0]
            } else {
                match u.role {
                    Role::AntiTank if level != Difficulty::Easy => {
                        contacts.armour.unwrap_or(order[1])
                    }
                    Role::AntiTank => order[1],
                    Role::Scout if level == Difficulty::Easy => order[0],
                    Role::Scout if level == Difficulty::Hard && !flank => {
                        flank = true;
                        order[1]
                    }
                    Role::Scout => order[2],
                    Role::Tank | Role::Rifle => order[0],
                }
            };
            let defend = points[site].owner == Some(1);
            if defend {
                r.defences += 1;
            } else {
                r.advances += 1;
            }
            let [cx, cz] = CENTRES[site].map(f64::from);
            let at = if secure && patrol == Some(i) {
                // Send a surviving mobile unit even after the scouts are lost.
                [120., 4000.]
            } else if u.tank() {
                [
                    cx + if level == Difficulty::Hard && contacts.pressure[site] > 0 {
                        128.
                    } else {
                        96.
                    },
                    cz,
                ]
            } else if !defend
                && level != Difficulty::Easy
                && u.role == Role::Scout
                && contacts.pressure[site] > 0
            {
                // Offset to the quieter shoulder but stay inside capture radius.
                r.flanks += 1;
                let north = if site == 0 {
                    0
                } else {
                    contacts.pressure[site - 1]
                };
                let south = if site == 2 {
                    0
                } else {
                    contacts.pressure[site + 1]
                };
                let sign = if north < south || (north == south && i.is_multiple_of(2)) {
                    -1.
                } else {
                    1.
                };
                [cx - 12., cz + sign * 32.]
            } else {
                [
                    cx + if defend { 18. } else { 4. } + (i / 8) as f64 * 10.,
                    cz + ((i % 8) as f64 - 3.5) * 8.,
                ]
            };
            if self.maneuver.nav.paris
                && cfg!(feature = "paris50")
                && !(u.tank() || secure && patrol == Some(i))
            {
                let job = &self.commander.jobs[i];
                if let Some((p, protected)) = slots[site].reserve(
                    &self.maneuver.nav,
                    xz(u),
                    site,
                    at,
                    contacts.shoulders[site],
                    if job.blocked { job.goal } else { None },
                ) {
                    goals[i] = Some(p);
                    urban[i] = Some(protected);
                    continue;
                }
            }
            goals[i] = Some(at);
        }
        // The same stock, range, occlusion and refund rules as player smoke.
        if level != Difficulty::Easy
            && contacts.sightings > 0
            && now >= self.commander.next_smoke
            && (retreat != 0 || (level == Difficulty::Hard && contacts.armour.is_some()))
        {
            let mask = if retreat != 0 { retreat } else { super::FOOT };
            if self.fog.toss_for(1, &s.units, mask, None) {
                self.commander.next_smoke = now + u64::from(TICK_HZ) * 8;
                r.screens += 1;
            }
        }
        let nav = &self.maneuver.nav;
        let jobs = &mut self.commander.jobs;
        let (routes, assigned, covered) = self.pool.install(|| {
            jobs.par_iter_mut()
                .enumerate()
                .map(|(i, j)| {
                    let Some(goal) = goals[i] else {
                        *j = Assignment::default();
                        return (0u32, 0u32, 0u32);
                    };
                    let changed = plan(j, &own[i], nav, goal);
                    let assigned = changed
                        && urban[i].is_some()
                        && j.route
                            .as_ref()
                            .is_some_and(|route| route.destination() == goal);
                    (
                        u32::from(changed),
                        u32::from(assigned),
                        u32::from(assigned && urban[i] == Some(true)),
                    )
                })
                .reduce(|| (0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2))
        });
        r.routes += routes;
        r.urban_routes += assigned;
        r.urban_cover += covered;
    }

    pub(super) fn command_red(&mut self, damage: &mut Demolition) {
        self.red_post(damage);
        let t = self.state.elapsed_ticks;
        let hz = u64::from(TICK_HZ);
        let level = self.state.difficulty;
        let recruit = t.is_multiple_of(match level {
            Difficulty::Easy => 10 * hz,
            Difficulty::Normal => 5 * hz,
            Difficulty::Hard => 2 * hz,
        });
        if recruit {
            self.recruit(damage);
        }
        if t == 1 || t.is_multiple_of(level.tactics()) {
            self.think(t == 1 || t.is_multiple_of(level.strategy()));
        }
        for (j, u) in self
            .commander
            .jobs
            .iter_mut()
            .zip(&mut self.state.units[RED..])
        {
            if !mobile(u) {
                *j = Assignment::default();
                if !u.aid.busy() {
                    u.body.stop();
                }
                continue;
            }
            let Some(route) = &mut j.route else {
                u.body.stop();
                continue;
            };
            let here = xz(u);
            if here == route.destination() {
                u.body.stop();
                continue;
            }
            if u.body.motion == Motion::Blocked {
                j.blocked = true;
                route.bypass(&self.maneuver.nav, here, u.body.mobility);
            }
            u.body.order(route.waypoint(here));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn three_deterministic_clocks_and_no_memory_target() {
        use Difficulty::{Easy, Hard, Normal};
        assert_eq!(Difficulty::default(), Normal);
        assert_eq!(
            [Easy, Normal, Hard].map(Difficulty::next),
            [Normal, Hard, Easy]
        );
        for (level, strategic, tactical, lifetime) in [
            (Easy, 180_u64, 15_u64, 0_u64),
            (Normal, 90, 10, 90),
            (Hard, 30, 6, 270),
        ] {
            assert!(super::super::Order::Difficulty { level }.valid());
            assert_eq!(level.strategy(), strategic);
            assert_eq!(level.tactics(), tactical);
            assert!(strategic.is_multiple_of(tactical));
            let mut threat = Threat::default();
            let mut contact = ContactMap {
                pressure: [0, 2, 1],
                armour: Some(1),
                sightings: 2,
                ..Default::default()
            };
            threat.update(1, level, &mut contact);
            let mut unseen = ContactMap::default();
            threat.update(2, level, &mut unseen);
            assert_eq!(
                unseen.pressure,
                if lifetime == 0 { [0; 3] } else { [0, 2, 1] }
            );
            assert_eq!((unseen.armour, unseen.sightings), (None, 0));
            let mut expired = ContactMap::default();
            threat.update(2 + lifetime, level, &mut expired);
            assert_eq!(expired.pressure, [0; 3]);
        }
    }

    #[test]
    fn unconfirmed_tank_relocation_cannot_change_the_plan() {
        let flags = [Point::default(); 3];
        let plan = |state: Detection, z: f64| {
            let mut marks = [Intel::default(); RED];
            marks[RED - 1].state = state;
            let map = observe(&marks, |id| (id == RED - 1).then_some(([4000., z], true)));
            (priorities(&flags, &map), map.armour, map.sightings)
        };
        let baseline = ([1, 0, 2], None, 0);
        for state in [Detection::Hidden, Detection::Suspicious] {
            assert_eq!(plan(state, 3872.), baseline);
            assert_eq!(plan(state, 4128.), baseline);
        }
        // Positive controls: when confirmed, pressure shifts the preferred
        // approach and the anti-tank team follows the closest threatened point.
        assert_eq!(plan(Detection::Confirmed, 3872.), ([2, 1, 0], Some(0), 1));
        assert_eq!(plan(Detection::Confirmed, 4128.), ([0, 1, 2], Some(2), 1));
    }

    #[test]
    fn private_locations_are_not_even_read() {
        let mut marks = [Intel::default(); RED];
        marks[0].state = Detection::Suspicious;
        marks[2] = Intel::confirmed();
        let map = observe(&marks, |id| {
            assert_eq!(id, 2);
            Some(([4000., 4096.], true))
        });
        assert_eq!(map.sightings, 1);
        assert_eq!(map.armour, Some(2));
        assert_eq!(map.pressure, [0, 1, 1]);
        assert_eq!(map.shoulders, [[0, 0], [0, 1], [1, 0]]);
    }
    #[test]
    fn hold_only_owned_flags_with_spare_infantry() {
        let mut flags = [Point::default(); 3];
        let contacts = ContactMap {
            pressure: [2, 1, 5],
            ..Default::default()
        };
        assert_eq!(guard_site(&flags, &contacts, 8), None);
        flags[0].owner = Some(1);
        flags[1].owner = Some(1);
        assert_eq!(guard_site(&flags, &contacts, 3), Some(0));
        flags[1].contested = true;
        assert_eq!(guard_site(&flags, &contacts, 3), Some(1));
        assert_eq!(guard_site(&flags, &contacts, 2), None);
    }
    #[test]
    fn prefer_quiet_capture_but_react_to_a_challenge() {
        let contacts = ContactMap {
            pressure: [2, 1, 0],
            ..Default::default()
        };
        let mut flags = [Point::default(); 3];
        assert_eq!(priorities(&flags, &contacts)[0], 2);
        flags[0].owner = Some(0);
        assert_eq!(priorities(&flags, &contacts)[0], 0);
        flags[1].owner = Some(1);
        flags[1].challenger = Some(0);
        assert_eq!(priorities(&flags, &contacts)[0], 1);
    }
}
