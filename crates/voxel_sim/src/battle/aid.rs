//! SP-12. Fixed-step first aid and player-authorised withdrawal.
use super::{COUNT, Unit, objectives::Objectives};
use crate::{
    map::SIDE,
    movement::{Mobility, Motion},
    navigation::{Navigation, Route},
    raycast::{Grid, Ray, Scene, Trace},
};
use rayon::{ThreadPool, prelude::*};
use std::hash::{Hash, Hasher};
use voxel_shared::TICK_HZ;

/// Time before an untreated torso wound becomes fatal.
pub const BLEED: u32 = 90 * TICK_HZ;
/// Uninterrupted care from a nearby ally.
pub const CARE: u32 = 10 * TICK_HZ;
const REACH: f64 = 16.;
const EDGE: f64 = 6.;

/// Per-soldier wound state. Stable casualties still consume population.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Hash)]
pub struct Aid {
    /// Bits 0..9 match the atlas IDs 1..10. Cleared at evacuation or replacement.
    pub wounds: u16,
    pub(super) fallen: bool,
    pub hand: bool,
    pub leg: bool,
    pub helping: bool,
    pub requested: bool,
    pub evacuated: bool,
    pub bleed: u32,
    pub treatment: u32,
    light: u8,
    helper: Option<usize>,
}
impl Aid {
    /// Cannot take part in the firefight or capture a point.
    pub fn down(self) -> bool {
        self.bleed > 0 || self.stable()
    }
    /// Bleeding was stopped by a teammate.
    pub fn stable(self) -> bool {
        self.treatment == CARE
    }
    /// Suppress movement and fire orders during care or withdrawal.
    pub fn busy(self) -> bool {
        self.down() || self.helping
    }
    /// A stabilised casualty has permission to leave on foot.
    pub fn evacuating(self) -> bool {
        self.requested && self.stable()
    }
    /// Additional radius of rifle dispersion in cells.
    pub fn spread(self, range: f64) -> f64 {
        if self.hand {
            (range * 0.025).clamp(1., 48.)
        } else {
            0.
        }
    }
    /// Factor combined multiplicatively with suppression.
    pub fn speed_scale(self) -> f64 {
        if self.leg || self.down() { 0.4 } else { 1. }
    }
}

fn remove(u: &mut Unit, evacuated: bool) {
    u.halt();
    u.body.enabled = false;
    u.destroyed = true;
    u.aid = Aid {
        evacuated,
        wounds: if evacuated { 0 } else { u.aid.wounds },
        fallen: !evacuated && u.aid.down(),
        ..Aid::default()
    };
}
/// Resolve an infantry impact by local hit position. Prone bodies extend along Z.
pub fn hit(u: &mut Unit, point: [f64; 3]) {
    if u.destroyed || u.tank() {
        return;
    }
    let [x, y, z] = u.body.position;
    let (s, c) = libm::sincos(u.yaw);
    let lateral = (point[0] - x) * c - (point[2] - z) * s;
    let side = lateral.abs();
    let height = if u.reaction.prone() {
        (point[0] - x) * s + (point[2] - z) * c + 7.
    } else {
        point[1] - y
    };
    let offset = if lateral >= 0. { 2 } else { 0 };
    let index = if height >= 11.5 {
        1
    } else if height < 5. {
        6 + offset + usize::from(height < 2.75)
    } else if side >= 1.2 {
        2 + offset + usize::from(height < 8.5)
    } else {
        0
    };
    u.aid.wounds |= 1u16 << index;
    if height >= 11.5 || u.aid.down() {
        remove(u, false);
        return;
    }
    if height < 5. || side >= 1.2 {
        if height < 5. {
            u.aid.leg = true;
        } else {
            u.aid.hand = true;
        }
        u.aid.light = u.aid.light.saturating_add(25);
        if u.aid.light < 100 {
            return;
        }
    }
    u.halt();
    u.body.enabled = false;
    u.aid.helping = false;
    u.aid.bleed = BLEED;
}
pub(super) fn automatic(units: &mut [Unit], enabled: bool) {
    if enabled {
        for u in units
            .iter_mut()
            .filter(|u| u.team == 0 && !u.destroyed && u.aid.stable())
        {
            u.aid.requested = true;
        }
    }
}
/// Absolute roster bits, pre-authorisation while bleeding is permitted.
pub fn evacuate(units: &mut [Unit], mask: u128) {
    for (i, u) in units.iter_mut().take(32).enumerate() {
        if mask & (1 << i) != 0 && !u.destroyed && u.aid.down() {
            u.aid.requested = true;
        }
    }
}

// Keep active treatment first, then least bleed time, then roster slot. Switching helpers
// or interrupting care breaks the uninterrupted treatment interval.
#[cfg(test)]
fn treat(units: &mut [Unit], world: &impl Grid) {
    triage(units, world, [None; 2])
}
fn triage(units: &mut [Unit], world: &impl Grid, medics: [Option<usize>; 2]) {
    // Resolve against the current immutable terrain, including recent breaches.
    let scene = Scene::new(world, &[]).ok();
    for u in units.iter_mut() {
        u.aid.helping = false;
    }
    let mut patients = [0usize; COUNT];
    let mut count = 0;
    for (i, u) in units.iter().enumerate() {
        if !u.destroyed && u.aid.bleed > 0 {
            patients[count] = i;
            count += 1;
        }
    }
    patients[..count]
        .sort_unstable_by_key(|&i| (units[i].aid.treatment == 0, units[i].aid.bleed, i));
    for &i in &patients[..count] {
        let patient = &units[i];
        if patient.destroyed || patient.aid.bleed == 0 {
            continue;
        }
        let [x, y, z] = patient.body.position;
        let medic = medics[usize::from(patient.team)];
        let helper = patient
            .aid
            .helper
            .into_iter()
            .chain(medic)
            .chain(0..units.len())
            .find(|&j| {
                let u = &units[j];
                let [a, b, c] = u.body.position;
                !u.destroyed
                    && !u.embarked
                    && u.team == patient.team
                    && !u.tank()
                    && u.body.enabled
                    && !u.aid.busy()
                    && !u.reaction.prone()
                    && (a - x) * (a - x) + (b - y) * (b - y) + (c - z) * (c - z) <= REACH * REACH
                    && scene.as_ref().is_some_and(|map| {
                        let direction = [a - x, b - y + 4., c - z];
                        let max_distance = glam::DVec3::from(direction).length();
                        map.trace(Ray {
                            origin: [x, y + 2., z],
                            direction,
                            max_distance,
                        })
                        .is_none()
                    })
            });
        if let Some(j) = helper {
            units[j].halt();
            units[j].aid.helping = true;
        }
        let u = &mut units[i];
        if u.aid.helper != helper {
            u.aid.treatment = 0;
        }
        u.aid.helper = helper;
        if helper.is_some() {
            u.aid.treatment = (u.aid.treatment + 1 + u32::from(helper == medic)).min(CARE);
        }
        if u.aid.stable() {
            u.aid.bleed = 0;
            u.aid.helper = None;
        } else {
            u.aid.bleed -= 1;
            if u.aid.bleed == 0 {
                remove(u, false);
            }
        }
    }
}

pub(super) fn admit(u: &mut Unit, id: usize, objectives: &mut Objectives) {
    if !u.destroyed && u.aid.evacuating() {
        objectives.refund(u.team, u.role.price(id) / 2);
        remove(u, true);
    }
}
fn delivered(u: &mut Unit, id: usize, objectives: &mut Objectives) -> bool {
    let x = u.body.position[0];
    let distance = if u.team == 0 { x } else { f64::from(SIDE) - x };
    if !u.destroyed && u.aid.evacuating() && distance <= EDGE + 0.01 {
        objectives.refund(u.team, u.role.price(id) / 2);
        remove(u, true);
        return true;
    }
    false
}

/// Persistent route cursors are separate from the published unit snapshot.

pub struct AidStation {
    routes: [Option<Route>; COUNT],
}
impl Default for AidStation {
    fn default() -> Self {
        Self {
            routes: std::array::from_fn(|_| Default::default()),
        }
    }
}
impl AidStation {
    /// Run after normal order planning and before movement. Only active ticks count.
    pub fn step(
        &mut self,
        state: &mut super::Snapshot,
        nav: &Navigation,
        pool: &ThreadPool,
        world: &impl Grid,
    ) {
        let units = &mut state.units;
        let objectives = &mut state.objectives;
        let tick = state.elapsed_ticks;
        if objectives.outcome.is_some() {
            return;
        }
        for (team, n) in state.logistics.sides.iter_mut().enumerate() {
            super::specialists::assign(n, units, team);
        }
        triage(
            units,
            world,
            state.logistics.sides.each_ref().map(|n| n.medic),
        );
        let mut jobs = [false; COUNT];
        let mut n = 0;
        for (i, u) in units.iter_mut().enumerate() {
            // Fleet owns passenger movement and admission until carrier loss.
            let side = &state.logistics.sides[usize::from(u.team)];
            if u.destroyed || !u.aid.evacuating() || side.aboard(i) || delivered(u, i, objectives) {
                self.routes[i] = None;
                continue;
            }
            let route = &self.routes[i];
            jobs[i] = !u.body.enabled
                || (tick.is_multiple_of(u64::from(TICK_HZ))
                    && (u.body.motion == Motion::Blocked
                        || route.as_ref().is_none_or(|r| r.version() != nav.version())));
            n += usize::from(jobs[i]);
            u.body.enabled = true;
        }
        if n > 0 {
            let search = |i: usize| {
                let u = &units[i];
                let [x, _, z] = u.body.position;
                let edge = if u.team == 0 {
                    EDGE
                } else {
                    f64::from(SIDE) - EDGE
                };
                let side = if i.is_multiple_of(2) { 1. } else { -1. };
                let offset = if u.body.motion == Motion::Blocked {
                    16. * side
                } else {
                    0.
                };
                [
                    offset,
                    0.,
                    16. * side,
                    -16. * side,
                    32. * side,
                    -32. * side,
                    4002. - z,
                ]
                .into_iter()
                .map(|dz| [edge, z + dz])
                .find_map(|to| nav.route([x, z], to, Mobility::Infantry))
            };
            if n == 1 {
                if let Some(i) = jobs.iter().position(|&job| job) {
                    self.routes[i] = search(i);
                }
            } else {
                let routes: Vec<_> = pool.install(|| {
                    (0..COUNT)
                        .into_par_iter()
                        .filter(|&i| jobs[i])
                        .map(|i| (i, search(i)))
                        .collect()
                });
                for (i, r) in routes {
                    self.routes[i] = r;
                }
            }
        }
        for (slot, u) in self.routes.iter_mut().zip(units) {
            if !u.aid.evacuating() {
                continue;
            }
            let Some(r) = slot else {
                u.body.stop();
                continue;
            };
            let [x, _, z] = u.body.position;
            if u.body.motion == Motion::Blocked {
                r.bypass(nav, [x, z], Mobility::Infantry);
            }
            u.body.order(r.waypoint([x, z]));
        }
    }
    /// Stable digest of route choices and progress.
    pub fn state_hash(&self) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        for r in &self.routes {
            r.as_ref().map(Route::state_hash).hash(&mut h);
        }
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        reserve::{Kind, Status, order_quote, population},
        roster::Role,
    };
    use super::*;
    use crate::movement::Body;
    struct Barrier(bool);
    impl Grid for Barrier {
        fn material(&self, [x, _, _]: [u32; 3]) -> u8 {
            u8::from(self.0 && x == 83)
        }
    }
    #[test]
    fn wall_blocks_treatment_and_closes_a_breach_mid_care() {
        let mut units = [wounded(80.), soldier(86.)];
        treat(&mut units, &Barrier(true));
        assert!(!units[1].aid.helping);
        assert_eq!(units[0].aid.treatment, 0);
        treat(&mut units, &Barrier(false));
        assert!(units[1].aid.helping);
        assert_eq!(units[0].aid.treatment, 1);
        treat(&mut units, &Barrier(true));
        assert!(!units[1].aid.helping);
        assert_eq!(units[0].aid.treatment, 0);
    }
    #[test]
    fn specialist_returns_half_price_rounded_down_and_clears_injuries() {
        for (id, role, credit) in [
            (3, Role::AntiTank, 12),
            (4, Role::AntiTank, 11),
            (6, Role::Scout, 15),
        ] {
            let mut u = wounded(EDGE);
            u.role = role;
            u.aid.treatment = CARE;
            u.aid.bleed = 0;
            u.aid.requested = true;
            u.aid.hand = true;
            let mut o = Objectives::combined();
            assert!(delivered(&mut u, id, &mut o));
            assert_eq!(
                o.balance(0),
                Some((3000 + credit, 890 - 10 * (crate::battle::TANK as u32 - 8)))
            );
            assert_eq!(
                u.aid,
                Aid {
                    evacuated: true,
                    ..Aid::default()
                }
            );
        }
    }

    fn soldier(x: f64) -> Unit {
        Unit {
            role: Role::Rifle,
            aid: Aid::default(),
            team: 0,
            reaction: Default::default(),
            body: Body::new(Mobility::Infantry, [x, 65., 4000.]),
            yaw: 0.,
            turret_yaw: 0.,
            cooldown: 0,
            flash: 0,
            systems: Default::default(),
            embarked: false,
            destroyed: false,
            engine: false,
            tracks: 0,
            crew: false,
            target: None,
            aim: None,
        }
    }
    fn wounded(x: f64) -> Unit {
        let mut u = soldier(x);
        hit(&mut u, [x, 72., 4000.]);
        assert!(u.aid.down() && !u.destroyed && !u.body.enabled);
        u
    }
    #[test]
    fn medic_prioritizes_urgent_bleeding_without_interrupting_ongoing_care() {
        let mut units = [wounded(80.), wounded(90.), soldier(85.)];
        units[1].aid.bleed = CARE;
        for _ in 0..CARE / 2 {
            triage(&mut units, &Barrier(false), [Some(2), None]);
        }
        assert_eq!(units[0].aid.treatment, 0);
        assert!(units[1].aid.stable());
        automatic(&mut units, true);
        assert!(units[1].aid.evacuating());
        triage(&mut units, &Barrier(false), [Some(2), None]);
        assert_eq!(units[0].aid.treatment, 2);
    }
    #[test]
    fn medic_respects_walls_and_existing_helper() {
        let mut units = [wounded(80.), soldier(86.), soldier(88.)];
        triage(&mut units, &Barrier(true), [Some(2), None]);
        assert_eq!(units[0].aid.treatment, 0);
        triage(&mut units, &Barrier(false), [Some(2), None]);
        assert_eq!(units[0].aid.helper, Some(2));
        triage(&mut units, &Barrier(false), [Some(1), None]);
        assert_eq!(units[0].aid.helper, Some(2));
        assert_eq!(units[0].aid.treatment, 3);
    }
    #[test]
    fn specialist_replacement_and_construction_reach() {
        use super::super::{
            logistics::{Logistics, can_build},
            specialists::assign,
        };
        let mut units = [soldier(100.); COUNT];
        let mut n = Logistics::default().sides[0];
        assign(&mut n, &units, 0);
        assert_eq!((n.medic, n.engineer), (Some(0), Some(1)));
        let point = [200, 65, 4000];
        assert!(can_build(&units, 0, n.engineer, point));
        assert!(!can_build(&units, 0, None, point));
        units[1] = wounded(100.);
        assert!(!can_build(&units, 0, n.engineer, point));
        assign(&mut n, &units, 0);
        assert_eq!(n.engineer, Some(2));
        units[1] = soldier(100.);
        assign(&mut n, &units, 0);
        assert_eq!(n.engineer, Some(2));
        assert!(!can_build(&units, 1, n.engineer, point));
    }
    #[test]
    fn mirrored_limbs_and_fatal_wounds_keep_part_ids() {
        let mut u = soldier(80.);
        hit(&mut u, [78.5, 74., 4000.]);
        hit(&mut u, [80.5, 67., 4000.]);
        assert_eq!(u.aid.wounds, (1 << 2) | (1 << 9));
        hit(&mut u, [80., 78., 4000.]);
        assert!(u.destroyed);
        assert_eq!(u.aid.wounds, (1 << 2) | (1 << 9) | 2);
    }
    #[test]
    fn head_extremities_and_accumulation() {
        let mut u = soldier(80.);
        hit(&mut u, [80., 78., 4000.]);
        assert!(u.destroyed);
        let mut v = soldier(80.);
        hit(&mut v, [81.5, 73., 4000.]);
        assert!(v.aid.hand && v.aid.spread(200.) > 0.);
        hit(&mut v, [80., 67., 4000.]);
        assert!(v.aid.leg && v.aid.speed_scale() < 1. && !v.aid.busy());
        for _ in 0..2 {
            hit(&mut v, [80., 67., 4000.]);
        }
        assert!(v.aid.down());
    }
    #[test]
    fn automatic_dispatch_only_after_care_and_only_when_enabled() {
        let mut units = [wounded(80.), soldier(86.)];
        automatic(&mut units, true);
        assert!(!units[0].aid.requested);
        for _ in 0..CARE {
            treat(&mut units, &Barrier(false));
        }
        automatic(&mut units, false);
        assert!(units[0].aid.stable() && !units[0].aid.evacuating());
        automatic(&mut units, true);
        assert!(units[0].aid.evacuating());
        automatic(&mut units, false);
        assert!(units[0].aid.evacuating());
    }
    #[test]
    fn unattended_dies_at_ninety_seconds() {
        let mut units = [wounded(80.), soldier(85.)];
        units[1].team = 1;
        for _ in 1..BLEED {
            treat(&mut units, &Barrier(false));
        }
        assert_eq!(units[0].aid.bleed, 1);
        treat(&mut units, &Barrier(false));
        assert!(units[0].destroyed && !units[0].aid.evacuated);
    }
    #[test]
    fn interrupted_care_one_helper_one_patient_then_exactly_one_locked_refund() {
        for team in 0..=1 {
            let mut units = [wounded(80.), soldier(85.), wounded(90.)];
            for u in &mut units {
                u.team = team;
            }
            evacuate(&mut units, 1);
            treat(&mut units, &Barrier(false));
            assert!(units[1].aid.helping);
            assert_eq!(units[2].aid.treatment, 0);
            units[1].body.position[0] = 150.;
            treat(&mut units, &Barrier(false));
            assert_eq!(units[0].aid.treatment, 0);
            units[1].body.position[0] = 85.;
            for _ in 1..CARE {
                treat(&mut units, &Barrier(false));
            }
            assert!(!units[0].aid.evacuating());
            treat(&mut units, &Barrier(false));
            assert!(units[0].aid.evacuating());
            for _ in 0..BLEED {
                treat(&mut units, &Barrier(false));
            }
            assert!(units[2].aid.stable() && !units[2].aid.evacuating());
            assert_eq!(population(&units, team), 3);
            let mut o = Objectives::combined();
            assert_eq!(
                o.balance(team),
                Some((3000, 890 - 10 * (crate::battle::TANK as u32 - 8)))
            );
            units[0].body.position[0] = if team == 0 { 7994. } else { 6. };
            assert!(!delivered(&mut units[0], 0, &mut o));
            units[0].body.position[0] = if team == 0 { 6. } else { 7994. };
            assert!(delivered(&mut units[0], 0, &mut o));
            assert!(!delivered(&mut units[0], 0, &mut o));
            assert_eq!(population(&units, team), 2);
            assert_eq!(
                o.balance(team),
                Some((3005, 890 - 10 * (crate::battle::TANK as u32 - 8)))
            );
        }
    }
    #[test]
    fn serious_casualty_counts_toward_population_but_not_force_or_capture() {
        let mut units = [wounded(4000.), soldier(4100.)];
        units[1].team = 1;
        units[0].body.enabled = true;
        assert_eq!(population(&units, 0), 1);
        assert_eq!(order_quote(&units, 0, Kind::Rifle, 400), Err(Status::Full));
        let mut o = Objectives::final_wave();
        o.advance(&units);
        assert_eq!(
            o.outcome,
            Some(super::super::objectives::Outcome::Winner(1))
        );
        assert_eq!(o.points[1].progress, 0);
    }
    #[test]
    fn quote_skips_unaffordable_specialists() {
        let mut units = [soldier(20.), soldier(21.)];
        units[0].role = Role::Scout;
        for u in &mut units {
            u.destroyed = true;
        }
        assert_eq!(order_quote(&units, 0, Kind::Rifle, 10), Ok((1, 10)));
        assert_eq!(order_quote(&units, 0, Kind::Rifle, 40), Ok((2, 40)));
    }
}
