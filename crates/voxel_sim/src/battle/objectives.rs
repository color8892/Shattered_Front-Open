//! SP-06. Public objectives, finite releases and a latched attrition result.
use super::{
    Unit,
    reserve::{DRILL_COST, OPENING_POINTS, RESERVE_POINTS, RIFLE_COST},
};
use voxel_shared::TICK_HZ;

/// XZ positions along the avenue, in voxel cells.
pub const CENTRES: [[u32; 2]; 3] = [[4000, 3904], [4000, 4000], [4000, 4096]];
/// Five metres at eight cells per metre.
pub const RADIUS: u32 = 40;
/// Unopposed occupation for three seconds.
pub const CAPTURE: u32 = TICK_HZ * 3;
const MINUTE: u32 = 60 * TICK_HZ;

/// Final result, including simultaneous loss of both forces.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Outcome {
    Winner(u8),
    Draw,
}

/// Public capture information. Progress is measured in unopposed fixed steps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct Point {
    pub owner: Option<u8>,
    pub challenger: Option<u8>,
    pub progress: u32,
    pub contested: bool,
}

impl Point {
    fn step(&mut self, present: u8, infantry: u8) {
        self.contested = present == 3;
        if self.contested {
            return;
        }
        let candidate = match infantry {
            1 => Some(0),
            2 => Some(1),
            _ => None,
        };
        if candidate.is_none() || self.owner == candidate {
            self.challenger = None;
            self.progress = 0;
            return;
        }
        if self.challenger != candidate {
            self.progress = 0;
            self.challenger = candidate;
        }
        self.progress += 1;
        if self.progress >= CAPTURE {
            self.owner = self.challenger.take();
            self.progress = 0;
        }
    }
}

/// Locked, available and fractional points are tracked separately. The
/// remaining balance is exhausted only when no further purchase is possible.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
struct Reserve {
    locked: u32,
    available: u32,
    carry: u32,
}
impl Reserve {
    fn step(&mut self, rate: u32) {
        if self.locked == 0 {
            return;
        }
        self.carry += rate;
        let released = (self.carry / MINUTE).min(self.locked);
        self.available += released;
        self.locked -= released;
        self.carry = if self.locked == 0 {
            0
        } else {
            self.carry % MINUTE
        };
    }
    // Locked points still mature. Once exhausted, count a pending evacuation
    // only if its future vacancy and refund could actually restore a weapon.
    fn spent(self, team: u8, units: &[Unit]) -> bool {
        if self.locked != 0 {
            return false;
        }
        let mut budget = self.available;
        let mut cheapest = u32::MAX;
        for (id, u) in units.iter().enumerate().filter(|(_, u)| u.team == team) {
            let price = u.role.price(id);
            if u.destroyed || (u.tank() && (u.crew || u.systems.weapon_disabled())) {
                cheapest = cheapest.min(if !u.tank() && team == 0 {
                    RIFLE_COST
                } else {
                    price
                });
            } else if u.aid.evacuating() {
                budget = budget.saturating_add(price / 2);
                cheapest = cheapest.min(if !u.tank() && team == 0 {
                    RIFLE_COST
                } else {
                    price
                });
            }
        }
        cheapest == u32::MAX || budget < cheapest
    }
}

/// Everything needed to resume a match at an exact tick. No roster indices
/// are hard-coded. Both teams are adjudicated from the same post-hit snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Objectives {
    pub points: [Point; 3],
    pub outcome: Option<Outcome>,
    reserve: [Reserve; 2],
    loss_threshold: usize,
}

impl Objectives {
    /// Small drill (8 + 1): no reinforcements, fight until all weapons are lost.
    pub fn training() -> Self {
        Self {
            points: [Point::default(); 3],
            outcome: None,
            reserve: [Reserve::default(); 2],
            loss_threshold: 1,
        }
    }
    /// D13 standard match. Initial deployed units are accounted outside the reserve.
    pub fn standard() -> Self {
        Self {
            reserve: [Reserve {
                locked: RESERVE_POINTS,
                ..Reserve::default()
            }; 2],
            loss_threshold: 10,
            ..Self::training()
        }
    }
    /// Reinforcement exercise: charge the smaller initial formation against
    /// the opening allowance and preserve the entire finite reserve separately.
    pub fn reinforced() -> Self {
        Self {
            reserve: [Reserve {
                locked: RESERVE_POINTS,
                available: OPENING_POINTS - DRILL_COST,
                carry: 0,
            }; 2],
            ..Self::training()
        }
    }
    /// Three riflemen, three anti-tank troops, two scouts and one tank.
    pub fn combined() -> Self {
        let mut o = Self::reinforced();
        for r in &mut o.reserve {
            r.available = OPENING_POINTS
                - ((super::TANK as u32 - 5) * RIFLE_COST + 70 + 60 + super::reserve::TANK_COST);
        }
        o
    }
    /// Short mixed-force exercise with no remaining opening funds or reserve.
    pub fn final_wave() -> Self {
        Self::training()
    }
    /// Evacuation returns locked points, subject to the regular release rate.
    pub(super) fn refund(&mut self, team: u8, points: u32) {
        if self.outcome.is_none()
            && let Some(r) = self.reserve.get_mut(usize::from(team))
        {
            r.locked = r.locked.saturating_add(points);
        }
    }

    /// Points per minute at current control. Training shows the nominal pace only.
    pub fn rate(&self, team: u8) -> u32 {
        70 + 20 * self.points.iter().filter(|p| p.owner == Some(team)).count() as u32
    }
    /// Unreleased and spendable whole points.
    pub fn balance(&self, team: u8) -> Option<(u32, u32)> {
        self.reserve
            .get(usize::from(team))
            .map(|r| (r.locked, r.available))
    }
    /// Debit only a confirmed reinforcement transaction. No free or oversized debit.
    pub fn spend(&mut self, team: u8, cost: u32) -> bool {
        if self.outcome.is_some() || cost == 0 {
            return false;
        }
        let Some(r) = self.reserve.get_mut(usize::from(team)) else {
            return false;
        };
        if cost > r.available {
            return false;
        }
        r.available -= cost;
        true
    }
    /// Compare owned sites, then active personnel (four per armed tank).
    pub(super) fn time_limit(&mut self, units: &[Unit]) {
        if self.outcome.is_some() {
            return;
        }
        let score = |team: u8| {
            let flags = self.points.iter().filter(|p| p.owner == Some(team)).count();
            let strength: usize = units
                .iter()
                .filter(|u| {
                    u.team == team
                        && !u.destroyed
                        && !u.aid.down()
                        && !u.crew
                        && !u.systems.weapon_disabled()
                })
                .map(|u| if u.tank() { 4 } else { 1 })
                .sum();
            (flags, strength)
        };
        self.outcome = Some(match score(0).cmp(&score(1)) {
            std::cmp::Ordering::Greater => Outcome::Winner(0),
            std::cmp::Ordering::Less => Outcome::Winner(1),
            std::cmp::Ordering::Equal => Outcome::Draw,
        });
    }
    /// Advance once at 30 Hz. Only infantry can capture. Any surviving hull
    /// can block a capture, but a crew kill removes its firepower for D13.
    pub fn advance(&mut self, units: &[Unit]) {
        if self.outcome.is_some() {
            return;
        }
        let mut present = [0u8; 3];
        let mut infantry = [0u8; 3];
        let mut fighters = [0usize; 2];
        let mut armed = [false; 2];
        for u in units
            .iter()
            .filter(|u| !u.destroyed && !u.aid.down() && u.team < 2)
        {
            let team = usize::from(u.team);
            let rifle = !u.tank() && u.body.enabled;
            if rifle {
                fighters[team] += 1;
            } else if u.tank() {
                armed[team] |= !u.crew && !u.systems.weapon_disabled();
            } else {
                continue;
            }
            let [x, _, z] = u.body.position;
            for (i, [cx, cz]) in CENTRES.into_iter().enumerate() {
                let dx = x - f64::from(cx);
                let dz = z - f64::from(cz);
                if dx * dx + dz * dz <= f64::from(RADIUS * RADIUS) {
                    present[i] |= 1 << team;
                    if rifle {
                        infantry[i] |= 1 << team
                    }
                    break;
                }
            }
        }
        for (i, point) in self.points.iter_mut().enumerate() {
            point.step(present[i], infantry[i]);
        }
        for team in 0..2 {
            let rate = self.rate(team as u8);
            self.reserve[team].step(rate);
        }
        self.resolve(fighters, armed, units);
    }
    fn resolve(&mut self, fighters: [usize; 2], armed: [bool; 2], units: &[Unit]) {
        let lost = |i: usize| {
            fighters[i] < self.loss_threshold && !armed[i] && self.reserve[i].spent(i as u8, units)
        };
        self.outcome = match (lost(0), lost(1)) {
            (true, true) => Some(Outcome::Draw),
            (true, false) => Some(Outcome::Winner(1)),
            (false, true) => Some(Outcome::Winner(0)),
            _ => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadline_uses_sites_then_survivors_and_keeps_prior_verdict() {
        let mut blue = vacancy(super::super::roster::Role::Rifle);
        blue.destroyed = false;
        let mut o = Objectives::combined();
        o.time_limit(&[blue]);
        assert_eq!(o.outcome, Some(Outcome::Winner(0)));
        o.points[1].owner = Some(1);
        o.time_limit(&[]);
        assert_eq!(o.outcome, Some(Outcome::Winner(0)));
        o.outcome = None;
        o.time_limit(&[blue]);
        assert_eq!(o.outcome, Some(Outcome::Winner(1)));
        let mut tie = Objectives::combined();
        tie.time_limit(&[]);
        assert_eq!(tie.outcome, Some(Outcome::Draw));
    }
    fn vacancy(role: super::super::roster::Role) -> Unit {
        Unit {
            role,
            aid: Default::default(),
            team: 0,
            reaction: Default::default(),
            body: crate::movement::Body::new(
                crate::movement::Mobility::Infantry,
                [80., 65., 4000.],
            ),
            yaw: 0.,
            turret_yaw: 0.,
            cooldown: 0,
            flash: 0,
            systems: Default::default(),
            embarked: false,
            destroyed: true,
            engine: false,
            tracks: 0,
            crew: false,
            target: None,
            aim: None,
        }
    }
    #[test]
    fn budget_must_cover_a_real_vacancy_or_viable_pending_return() {
        use super::super::{aid::CARE, roster::Role};
        let mut down = vacancy(Role::Rifle);
        down.destroyed = false;
        down.aid.treatment = CARE;
        let mut units = [
            down,
            vacancy(Role::AntiTank),
            vacancy(Role::Scout),
            vacancy(Role::Rifle),
        ];
        units[3].team = 1;
        units[3].destroyed = false;
        let mut o = Objectives::final_wave();
        // An empty specialist slot now also accepts a fresh rifleman for 10.
        for amount in [0, 9] {
            let mut short = o;
            short.reserve[0].available = amount;
            short.advance(&units);
            assert_eq!(short.outcome, Some(Outcome::Winner(1)));
        }
        o.reserve[0].available = RIFLE_COST;
        o.advance(&units);
        assert_eq!(o.outcome, None);
        units[0].aid.requested = true;
        o.reserve[0].available = 5;
        o.advance(&units);
        assert_eq!(o.outcome, None);
        assert_eq!(o.balance(0), Some((0, 5)));
        o.reserve[0].available = 4;
        o.advance(&units);
        assert_eq!(o.outcome, Some(Outcome::Winner(1)));
    }

    #[test]
    fn vehicle_denies_but_never_captures() {
        let mut p = Point::default();
        for _ in 0..CAPTURE {
            p.step(1, 0)
        }
        assert_eq!(p, Point::default());
        for _ in 1..CAPTURE {
            p.step(1, 1)
        }
        assert_eq!(p.owner, None);
        p.step(3, 1);
        assert!(p.contested);
        assert_eq!(p.progress, CAPTURE - 1);
        p.step(1, 1);
        assert_eq!(p.owner, Some(0));
        p.step(2, 2);
        p.step(0, 0);
        assert_eq!(p.progress, 0);
        assert_eq!(p.owner, Some(0));
        for _ in 0..CAPTURE {
            p.step(2, 2)
        }
        assert_eq!(p.owner, Some(1));
    }
    #[test]
    fn changes_in_rate_preserve_fraction_and_finite_total() {
        let mut o = Objectives::standard();
        for n in 0..4 {
            assert_eq!(o.rate(0), 70 + 20 * n);
            let rate = o.rate(0);
            for _ in 0..MINUTE / 4 {
                o.reserve[0].step(rate);
            }
            if n < 3 {
                o.points[n as usize].owner = Some(0);
            }
        }
        assert_eq!(o.balance(0), Some((2900, 100)));
        assert!(!o.spend(2, 1));
        assert!(!o.spend(0, 101));
        assert!(o.spend(0, 97));
        o.reserve[0].locked = 1;
        o.reserve[0].carry = MINUTE - 1;
        o.reserve[0].step(130);
        o.reserve[0].step(130);
        assert_eq!(o.balance(0), Some((0, 4)));
        assert_eq!(o.reserve[0].carry, 0);
        assert_eq!(o.balance(1), Some((3000, 0)));
    }
    #[test]
    fn d13_requires_exhaustion_and_no_armed_hull_and_fewer_than_ten() {
        let mut o = Objectives::standard();
        o.resolve(
            [0, 0],
            [false, false],
            &[vacancy(super::super::roster::Role::Rifle)],
        );
        assert_eq!(o.outcome, None);
        o.reserve[0] = Reserve {
            available: RIFLE_COST,
            ..Reserve::default()
        };
        o.resolve(
            [9, 0],
            [false, false],
            &[vacancy(super::super::roster::Role::Rifle)],
        );
        assert_eq!(o.outcome, None);
        assert!(o.spend(0, RIFLE_COST));
        o.resolve(
            [10, 0],
            [false, false],
            &[vacancy(super::super::roster::Role::Rifle)],
        );
        assert_eq!(o.outcome, None);
        o.resolve(
            [9, 0],
            [true, false],
            &[vacancy(super::super::roster::Role::Rifle)],
        );
        assert_eq!(o.outcome, None);
        o.resolve(
            [9, 0],
            [false, false],
            &[vacancy(super::super::roster::Role::Rifle)],
        );
        assert_eq!(o.outcome, Some(Outcome::Winner(1)));
        let frozen = o;
        o.advance(&[]);
        assert_eq!(o, frozen);
    }
    #[test]
    fn remaining_points_need_a_legal_purchase() {
        let mut o = Objectives::reinforced();
        assert_eq!(o.balance(0), Some((3000, OPENING_POINTS - DRILL_COST)));
        o.reserve[0].available = 9;
        o.reserve[0].locked = 1;
        o.resolve(
            [0, 8],
            [false, true],
            &[vacancy(super::super::roster::Role::Rifle)],
        );
        assert_eq!(o.outcome, None);
        o.reserve[0].locked = 0;
        o.resolve(
            [0, 8],
            [false, true],
            &[vacancy(super::super::roster::Role::Rifle)],
        );
        assert_eq!(o.outcome, Some(Outcome::Winner(1)));
    }
    #[test]
    fn simultaneous_loss_is_order_independent() {
        let mut o = Objectives::training();
        o.advance(&[]);
        assert_eq!(o.outcome, Some(Outcome::Draw));
    }
}
