//! SP-07. Fixed-budget roster and transactionally placed reinforcements.
//! IDs are reused only after their previous occupants have left combat.
#[path = "groups.rs"]
mod groups;
use super::{COUNT, TANK, Unit, objectives::Objectives};
use crate::{
    destruction::store::Destructible,
    map::{AIR, SIDE},
    movement::Mobility,
    navigation::Navigation,
    raycast::Grid,
};
pub(super) use groups::{Call, execute, front};
pub use groups::{recruit_quote, verify_groups};

/// D13 deployment allowance, prior to charging the units already on the map.
pub const OPENING_POINTS: u32 = 1_450;
/// Finite reserve released over time, independent of deployment allowance.
pub const RESERVE_POINTS: u32 = 3_000;
/// Both active infantry and vehicle crews consume places.
pub const POPULATION_CAP: usize = if cfg!(feature = "paris50") {
    TANK + CREW
} else {
    100
};
/// Prorated U01 replacement. A complete section is 80 points for eight.
pub const RIFLE_COST: u32 = 80 / 8;
/// U12 includes four crew members.
pub const TANK_COST: u32 = 400;
const CREW: usize = 4;
pub(super) const DRILL_COST: u32 = RIFLE_COST * TANK as u32 + TANK_COST;

/// Opening force planning in the four SP-11 unit classes.
/// The battle exercise can currently deploy U01 and U12 only.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct Composition {
    pub sections: u8,
    pub antitank: u8,
    pub scouts: u8,
    pub tanks: u8,
}
/// Example full-match order of battle using the workbook prices.
pub const OPENING: Composition = Composition {
    sections: if cfg!(feature = "paris50") { 5 } else { 9 },
    antitank: if cfg!(feature = "paris50") { 2 } else { 3 },
    scouts: 2,
    tanks: 1,
};
impl Composition {
    /// Cost in points of U01, U03, U06 and U12 in workbook order.
    pub fn cost(self) -> u32 {
        u32::from(self.sections) * 80
            + u32::from(self.antitank) * 70
            + u32::from(self.scouts) * 60
            + u32::from(self.tanks) * TANK_COST
    }
    /// Total persons, including crews.
    pub fn population(self) -> usize {
        usize::from(self.sections) * 8
            + usize::from(self.antitank) * 3
            + usize::from(self.scouts) * 2
            + usize::from(self.tanks) * CREW
    }
    /// Validate an opening roster against both constraints, without touching reserves.
    pub fn unspent(self) -> Option<u32> {
        if self.population() > POPULATION_CAP {
            return None;
        }
        OPENING_POINTS.checked_sub(self.cost())
    }
}

/// Allowed replacements in the central district exercise.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Rifle,
    Tank,
}
/// Result of a call. A failure leaves the entire roster and balances unchanged.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Status {
    #[default]
    Ready,
    Deployed,
    Full,
    Insufficient,
    Blocked,
    Ended,
}
/// Absolute roster bits and debited points for one call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct Receipt {
    pub status: Status,
    pub mask: u128,
    pub cost: u32,
}
impl Receipt {
    fn failure(status: Status) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }
}

fn empty(unit: &Unit) -> bool {
    unit.destroyed
        || (unit.systems.stores.burning == 0
            && unit.tank()
            && (unit.crew || unit.systems.weapon_disabled()))
}
/// Active headcount. An engine or track loss does not remove a crew.
pub fn population(units: &[Unit], team: u8) -> usize {
    units
        .iter()
        .filter(|u| u.team == team && !u.destroyed && (!u.tank() || !u.crew))
        .map(|u| if u.tank() { CREW } else { 1 })
        .sum()
}

/// Maximum affordable legal order for the given roster, prior to terrain checks.
/// A tank cannot be split. Rifle replacements fill the lowest available slots.
pub fn quote(
    kind: Kind,
    living: usize,
    vacancies: usize,
    available: u32,
) -> Result<(usize, u32), Status> {
    let (people, price, maximum) = match kind {
        Kind::Rifle => (1, RIFLE_COST, TANK),
        Kind::Tank => (CREW, TANK_COST, 1),
    };
    let n = vacancies
        .min(maximum)
        .min(POPULATION_CAP.saturating_sub(living) / people);
    if n == 0 {
        return Err(Status::Full);
    }
    let affordable = n.min((available / price) as usize);
    if affordable == 0 {
        return Err(Status::Insufficient);
    }
    Ok((affordable, affordable as u32 * price))
}

// At most 33 deterministic candidates per body. Require a clear route into
// the play area rather than accepting an isolated but walkable border cell.
fn candidates(team: u8, kind: Kind) -> impl Iterator<Item = [f64; 2]> {
    let x = match kind {
        Kind::Rifle => 6.,
        Kind::Tank => 34.,
    };
    let x = if team == 0 { x } else { f64::from(SIDE) - x };
    (0..=32_i32).map(move |n| {
        // Keep the central lane clear even when infantry are called first.
        let dz = match kind {
            Kind::Rifle => (40 + n / 2 * 8) * if n % 2 == 0 { -1 } else { 1 },
            Kind::Tank => 64 * if n % 2 == 0 { n / 2 } else { -(n + 1) / 2 },
        };
        [x, 4002. + f64::from(dz)]
    })
}

const RUN_IN: f64 = 96.;

fn inward([x, z]: [f64; 2], team: u8) -> [f64; 2] {
    [x + if team == 0 { RUN_IN } else { -RUN_IN }, z]
}

// Reserve the whole first stretch against stationary bodies. The movement
// resolver will still check swept collisions each tick as the units move.
fn clear(units: &[Unit], id: usize, kind: Mobility, [x, z]: [f64; 2]) -> bool {
    let end = inward([x, z], units[id].team)[0];
    units.iter().enumerate().all(|(i, u)| {
        if i == id || u.destroyed {
            return true;
        }
        let [a, _, b] = u.body.position;
        let r = kind.radius() + u.body.mobility.radius();
        let dx = a - a.clamp(x.min(end), x.max(end));
        dx * dx + (z - b) * (z - b) >= r * r
    })
}

fn site(
    nav: &Navigation,
    world: &Destructible,
    kind: Mobility,
    team: u8,
    p: [f64; 2],
) -> Option<[f64; 3]> {
    clear_site(nav, world, kind, p, inward(p, team))
}
pub(in crate::battle) fn clear_site(
    nav: &Navigation,
    world: &Destructible,
    kind: Mobility,
    p: [f64; 2],
    target: [f64; 2],
) -> Option<[f64; 3]> {
    let c = nav.sample(p)?;
    let [x, z] = p;
    if !nav.reachable(p, target, kind) {
        return None;
    }
    let (w, d, h) = match kind {
        Mobility::Infantry => (2, 2, 14),
        Mobility::Tank => (28, 14, 20),
    };
    let y = u32::from(c.height);
    if y == 0 {
        return None;
    }
    // Navigation may still have pending sectors; recheck the current committed
    // voxel image at entry. The hull faces along X, gun excluded as in movement.
    for col in x as u32 - w..x as u32 + w {
        for row in z as u32 - d..z as u32 + d {
            if world.material([col, y - 1, row]) == AIR
                || (y..y + h).any(|v| world.material([col, v, row]) != AIR)
            {
                return None;
            }
        }
    }
    Some([x, f64::from(y), z])
}

// Compute the exact bill before placing any unit. A cheaper open slot may
// still fit after a specialist exceeded the remaining funds.
fn purchase(units: &[Unit], team: u8, kind: Kind, available: u32) -> Result<(u128, u32), Status> {
    let tank = kind == Kind::Tank;
    // A replacement trades the hull; a gun failure alone never removes live crew.
    let exchange = if tank
        && units.iter().any(|u| {
            u.team == team && u.tank() && !u.destroyed && !u.crew && u.systems.weapon_disabled()
        }) {
        CREW
    } else {
        0
    };
    let mut room = POPULATION_CAP.saturating_sub(population(units, team).saturating_sub(exchange))
        / if tank { CREW } else { 1 };
    if room == 0 {
        return Err(Status::Full);
    }
    let mut mask = 0;
    let mut bill = 0;
    let mut missing = false;
    for (i, u) in units.iter().enumerate().take(COUNT) {
        if u.team != team || u.tank() != tank || !empty(u) {
            continue;
        }
        missing = true;
        let price = u.role.price(i);
        if price <= available - bill {
            mask |= 1 << i;
            bill += price;
            room -= 1;
            if room == 0 {
                break;
            }
        }
    }
    if !missing {
        Err(Status::Full)
    } else if mask == 0 {
        Err(Status::Insufficient)
    } else {
        Ok((mask, bill))
    }
}
/// Exact authorised replacement count and price for a mixed-role force.
pub fn order_quote(
    units: &[Unit],
    team: u8,
    kind: Kind,
    available: u32,
) -> Result<(usize, u32), Status> {
    purchase(units, team, kind, available).map(|(mask, bill)| (mask.count_ones() as usize, bill))
}

/// Replace dead soldiers or an irrecoverable hull at the home edge of the map.
/// This runs only at order boundaries. Commit a single debit and roster swap
/// after every selected slot has a legal, non-overlapping destination.
pub fn request(
    units: &mut [Unit; COUNT],
    objectives: &mut Objectives,
    nav: &Navigation,
    world: &Destructible,
    team: u8,
    kind: Kind,
) -> Receipt {
    let Some((_, available)) = objectives.balance(team) else {
        return Receipt::failure(Status::Ended);
    };
    if objectives.outcome.is_some() {
        return Receipt::failure(Status::Ended);
    }
    let (mask, cost) = match purchase(units, team, kind, available) {
        Ok(v) => v,
        Err(status) => return Receipt::failure(status),
    };
    place(
        units,
        objectives,
        nav,
        world,
        team,
        Receipt {
            status: Status::Deployed,
            mask,
            cost,
        },
        None,
    )
}

fn place(
    units: &mut [Unit; COUNT],
    objectives: &mut Objectives,
    nav: &Navigation,
    world: &Destructible,
    team: u8,
    order: Receipt,
    role: Option<super::roster::Role>,
) -> Receipt {
    let Receipt { mask, cost, .. } = order;
    let kind = if units[mask.trailing_zeros() as usize].tank() {
        Kind::Tank
    } else {
        Kind::Rifle
    };
    let mut proposed = *units;
    for i in (0..COUNT).filter(|&i| mask & (1u128 << i) != 0) {
        let mut u = Unit::spawn(i, world);
        let found = candidates(team, kind)
            .map(|[x, z]| {
                if nav.paris {
                    [x + if team == 0 { 2000. } else { -2000. }, z]
                } else {
                    [x, z]
                }
            })
            .filter(|&p| clear(&proposed, i, u.body.mobility, p))
            .find_map(|p| site(nav, world, u.body.mobility, team, p));
        let Some(position) = found else {
            return Receipt::failure(Status::Blocked);
        };
        u.body.position = position;
        u.role = role.unwrap_or(units[i].role);
        proposed[i] = u;
    }
    if !objectives.spend(team, cost) {
        return Receipt::failure(Status::Insufficient);
    }
    *units = proposed;
    Receipt {
        status: Status::Deployed,
        mask,
        cost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_and_crews_obey_cap() {
        if cfg!(feature = "paris50") {
            assert_eq!((OPENING.population(), OPENING.unspent()), (54, Some(390)));
            assert_eq!(quote(Kind::Rifle, 53, 8, 80), Ok((1, 10)));
            assert_eq!(quote(Kind::Tank, 51, 1, 400), Err(Status::Full));
            assert_eq!(quote(Kind::Tank, 50, 1, 400), Ok((1, 400)));
            assert_eq!(quote(Kind::Rifle, 54, 1, 10), Err(Status::Full));
            return;
        }
        assert_eq!((OPENING.population(), OPENING.unspent()), (89, Some(0)));
        let full = Composition {
            sections: 12,
            tanks: 1,
            ..Composition::default()
        };
        assert_eq!((full.population(), full.unspent()), (100, Some(90)));
        assert_eq!(Composition { scouts: 1, ..full }.unspent(), None);
        assert_eq!(
            Composition {
                tanks: 4,
                ..Composition::default()
            }
            .unspent(),
            None
        );
        assert_eq!(quote(Kind::Tank, 97, 1, 400), Err(Status::Full));
        assert_eq!(quote(Kind::Tank, 96, 1, 400), Ok((1, 400)));
        assert_eq!(quote(Kind::Rifle, 99, 8, 80), Ok((1, 10)));
        assert_eq!(quote(Kind::Rifle, 100, 8, 80), Err(Status::Full));
    }
    #[test]
    fn exact_prices_and_partial_squad() {
        assert_eq!(quote(Kind::Rifle, 0, 8, 80), Ok((8, 80)));
        assert_eq!(quote(Kind::Rifle, 0, 8, 19), Ok((1, 10)));
        assert_eq!(quote(Kind::Rifle, 0, 8, 9), Err(Status::Insufficient));
        assert_eq!(quote(Kind::Tank, 0, 1, 399), Err(Status::Insufficient));
        assert_eq!(quote(Kind::Rifle, 0, 0, 800), Err(Status::Full));
        assert_eq!(quote(Kind::Tank, 0, 1, 800), Ok((1, 400)));
    }
    #[test]
    fn primary_routes_keep_the_tank_lane_open() {
        for team in 0..=1 {
            let tank = candidates(team, Kind::Tank).next().unwrap();
            let radius = Mobility::Tank.radius() + Mobility::Infantry.radius();
            for foot in candidates(team, Kind::Rifle).take(TANK) {
                assert!((foot[1] - tank[1]).abs() >= radius);
                assert!((inward(foot, team)[0] - 4000.).abs() < (foot[0] - 4000.).abs());
            }
        }
    }
    #[test]
    fn symmetrical_entry_with_non_overlapping_stations() {
        for kind in [Kind::Rifle, Kind::Tank] {
            let points: Vec<_> = candidates(0, kind).collect();
            for (i, ([x, z], [rx, rz])) in
                points.iter().copied().zip(candidates(1, kind)).enumerate()
            {
                assert_eq!(x + rx, f64::from(SIDE));
                assert_eq!(z, rz);
                assert!(z > 32. && z < f64::from(SIDE) - 32.);
                assert!(points[..i].iter().all(|p| (p[1] - z).abs() >= 8.));
            }
        }
    }
}
