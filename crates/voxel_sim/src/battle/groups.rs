//! M4-13. Budget and roster changes are committed on the simulation thread.
//! Keep body IDs stable across merges, since sight and orders refer to them.
use super::*;
#[cfg(test)]
use crate::battle::RED;
use crate::battle::roster::Role;
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(in crate::battle) enum Call {
    Legacy(Kind),
    Recruit(Role),
    Refill(u128),
    Merge(u128),
}

fn capacity(role: Role) -> usize {
    match role {
        Role::Rifle => 8,
        Role::AntiTank => 3,
        Role::Scout => 2,
        Role::Tank => 1,
    }
}

fn individual(units: &[Unit], team: u8, role: Role, budget: u32) -> Result<(u128, u32), Status> {
    if role == Role::Tank {
        return purchase(units, team, Kind::Tank, budget);
    }
    if population(units, team) >= POPULATION_CAP {
        return Err(Status::Full);
    }
    let mut free = units
        .iter()
        .enumerate()
        .take(COUNT)
        .filter(|(_, u)| u.team == team && !u.tank() && u.destroyed)
        .peekable();
    if free.peek().is_none() {
        return Err(Status::Full);
    }
    let (id, _) = free
        .filter(|(i, _)| role.price(*i) <= budget)
        .min_by_key(|(i, u)| (u.role != role, *i))
        .ok_or(Status::Insufficient)?;
    Ok((1 << id, role.price(id)))
}
pub fn recruit_quote(
    units: &[Unit],
    team: u8,
    role: Role,
    available: u32,
) -> Result<(usize, u32), Status> {
    individual(units, team, role, available).map(|(_, cost)| (1, cost))
}

fn members(
    groups: &[u8; COUNT],
    units: &[Unit; COUNT],
    mask: u128,
) -> Result<(Role, u128, u8), Status> {
    let mut selected = 0u128;
    let mut role = None;
    for (i, u) in units[..TANK].iter().enumerate() {
        if mask & (1 << i) == 0 || u.destroyed || u.aid.down() {
            continue;
        }
        if role.is_some_and(|r| r != u.role) {
            return Err(Status::Blocked);
        }
        role = Some(u.role);
        selected |= 1 << groups[i];
    }
    let role = role.ok_or(Status::Blocked)?;
    let mut all = 0;
    for (i, u) in units[..TANK].iter().enumerate() {
        if !u.destroyed && selected & (1 << groups[i]) != 0 {
            if units[i].role != role {
                return Err(Status::Blocked);
            }
            all |= 1 << i;
        }
    }
    Ok((role, all, selected.count_ones() as u8))
}

fn merge(groups: &mut [u8; COUNT], units: &[Unit; COUNT], mask: u128) -> Result<Receipt, Status> {
    let (role, all, n) = members(groups, units, mask)?;
    if n < 2 {
        return Err(Status::Blocked);
    }
    if all.count_ones() as usize > capacity(role) {
        return Err(Status::Full);
    }
    let target = groups[all.trailing_zeros() as usize];
    for (i, g) in groups.iter_mut().enumerate().take(TANK) {
        if all & (1 << i) != 0 {
            *g = target
        }
    }
    Ok(Receipt {
        status: Status::Deployed,
        mask: all,
        cost: 0,
    })
}

fn refill(
    groups: &[u8; COUNT],
    units: &[Unit; COUNT],
    mask: u128,
    available: u32,
    supply: Option<u16>,
) -> Result<(Receipt, Role, u8), Status> {
    let (role, all, n) = members(groups, units, mask)?;
    if n != 1
        || units[..TANK].iter().enumerate().any(|(i, u)| {
            all & (1 << i) != 0 && ((supply.is_none() && u.body.position[0] > 128.) || u.aid.busy())
        })
    {
        return Err(Status::Blocked);
    }
    let room = capacity(role)
        .saturating_sub(all.count_ones() as usize)
        .min(POPULATION_CAP.saturating_sub(population(units, 0)));
    if room == 0 {
        return Err(Status::Full);
    }
    let room = if let Some(stock) = supply {
        let cap = stock / crate::battle::logistics::capacity(role);
        if cap == 0 {
            return Err(Status::Insufficient);
        }
        room.min(cap as usize)
    } else {
        room
    };
    let mut order = Receipt {
        status: Status::Deployed,
        ..Default::default()
    };
    let mut free = false;
    for (i, u) in units.iter().enumerate().take(TANK) {
        if u.destroyed {
            free = true;
            let price = role.price(i);
            if price <= available - order.cost {
                order.mask |= 1 << i;
                order.cost += price;
                if order.mask.count_ones() as usize == room {
                    break;
                }
            }
        }
    }
    if order.mask == 0 {
        return Err(if free {
            Status::Insufficient
        } else {
            Status::Full
        });
    }
    Ok((order, role, groups[all.trailing_zeros() as usize]))
}

/// A front-line request is one transaction. Rear orders keep the existing free stock.
pub(in crate::battle) fn front(
    s: &mut crate::battle::Snapshot,
    nav: &Navigation,
    world: &Destructible,
    mask: u128,
) -> Option<Receipt> {
    let (_, all, _) = members(&s.groups, &s.units, mask).ok()?;
    let selected = |i: usize| all & (1 << i) != 0;
    if (0..TANK)
        .filter(|&i| selected(i))
        .all(|i| s.units[i].body.position[0] <= 128.)
    {
        return None;
    }
    let n = &s.logistics.sides[0];
    let post = n.sites[0];
    let [x, y, z] = post.point.map(f64::from);
    let blocked = Some(Receipt::failure(Status::Blocked));
    if !post.active
        || (0..TANK).filter(|&i| selected(i)).any(|i| {
            let [a, b, c] = s.units[i].body.position;
            (a - x).powi(2) + (b - y).powi(2) + (c - z).powi(2) > 128. * 128.
        })
    {
        return blocked;
    }
    let Some((_, available)) = s
        .objectives
        .balance(0)
        .filter(|_| s.objectives.outcome.is_none())
    else {
        return Some(Receipt::failure(Status::Ended));
    };
    let (receipt, role, group) =
        match refill(&s.groups, &s.units, mask, available, Some(n.supply[0])) {
            Ok(v) => v,
            Err(e) => return Some(Receipt::failure(e)),
        };
    let cost = crate::battle::logistics::capacity(role) * receipt.mask.count_ones() as u16;
    let [a, _, b] = s.units[all.trailing_zeros() as usize].body.position;
    let mut proposed = s.units;
    let fleet = s
        .logistics
        .sides
        .map(|side| [side.truck, side.carrier, side.apc]);
    let mut candidates = [24., 36., 48.]
        .into_iter()
        .flat_map(|d| {
            [
                [-d, 0.],
                [0., -d],
                [0., d],
                [d, 0.],
                [-d, -d],
                [-d, d],
                [d, -d],
                [d, d],
            ]
        })
        .map(|[dx, dz]| [x + dx, z + dz])
        .filter(|p| p.iter().all(|&c| (3.0..f64::from(SIDE) - 3.).contains(&c)));
    for i in (0..TANK).filter(|i| receipt.mask & (1 << i) != 0) {
        let Some(pos) = candidates.find_map(|[px, pz]| {
            if proposed.iter().any(|u| {
                let [ux, _, uz] = u.body.position;
                !u.destroyed
                    && (px - ux).powi(2) + (pz - uz).powi(2)
                        < (u.body.mobility.radius() + 2.5).powi(2)
            }) || fleet.iter().flatten().any(|car| {
                let [cx, _, cz] = car.point.map(f64::from);
                car.active && (px - cx).powi(2) + (pz - cz).powi(2) < 23. * 23.
            }) {
                return None;
            }
            clear_site(nav, world, Mobility::Infantry, [px, pz], [a, b])
        }) else {
            return blocked;
        };
        let mut u = Unit::spawn(i, world);
        u.role = role;
        u.body.position = pos;
        proposed[i] = u;
    }
    if !s.objectives.spend(0, receipt.cost) {
        return Some(Receipt::failure(Status::Insufficient));
    }
    s.units = proposed;
    s.logistics.sides[0].supply[0] -= cost;
    for i in (0..TANK).filter(|i| receipt.mask & (1 << i) != 0) {
        s.groups[i] = group;
        s.logistics.rounds[i] = crate::battle::logistics::capacity(role);
    }
    Some(receipt)
}

pub(in crate::battle) fn execute(
    groups: &mut [u8; COUNT],
    units: &mut [Unit; COUNT],
    objectives: &mut Objectives,
    nav: &Navigation,
    world: &Destructible,
    team: u8,
    call: Call,
) -> Receipt {
    let Some((_, available)) = objectives.balance(team) else {
        return Receipt::failure(Status::Ended);
    };
    if objectives.outcome.is_some() {
        return Receipt::failure(Status::Ended);
    }
    if let Call::Merge(mask) = call {
        return merge(groups, units, mask).unwrap_or_else(Receipt::failure);
    }
    let (receipt, join) = match call {
        Call::Legacy(kind) => (request(units, objectives, nav, world, team, kind), None),
        Call::Recruit(role) => {
            let (mask, cost) = match individual(units, team, role, available) {
                Ok(v) => v,
                Err(e) => return Receipt::failure(e),
            };
            (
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
                    Some(role),
                ),
                None,
            )
        }
        Call::Refill(mask) => {
            let (order, role, group) = match refill(groups, units, mask, available, None) {
                Ok(v) => v,
                Err(e) => return Receipt::failure(e),
            };
            (
                place(units, objectives, nav, world, team, order, Some(role)),
                Some(group),
            )
        }
        Call::Merge(_) => unreachable!(),
    };
    if team == 0 {
        // Dead slots may have belonged to a merged group. Never infer a new
        // purchase's membership solely from stale metadata in a vacant slot.
        let mut used = 0u128;
        for (i, u) in units[..TANK].iter().enumerate() {
            if !u.destroyed && receipt.mask & (1 << i) == 0 {
                used |= 1 << groups[i]
            }
        }
        for (i, u) in units[..TANK].iter().enumerate() {
            if receipt.mask & (1 << i) == 0 {
                continue;
            }
            let legacy = matches!(call, Call::Legacy(_))
                && !(0..TANK).any(|k| {
                    !units[k].destroyed && groups[k] == groups[i] && units[k].role != u.role
                });
            groups[i] = join.unwrap_or(if legacy {
                groups[i]
            } else {
                used.trailing_ones() as u8
            });
            used |= 1 << groups[i];
        }
    }
    receipt
}

/// Exercise real edge placement against the supplied map without advancing
/// the caller's clock or modifying its authoritative roster.
pub fn verify_groups(
    map: &crate::map::Map,
    world: &Destructible,
    mut units: [Unit; COUNT],
) -> Result<u64, &'static str> {
    let mut groups = std::array::from_fn(|i| i as u8);
    let mut objectives = Objectives::reinforced();
    let nav = Navigation::new(map, world);
    for u in &mut units[..TANK] {
        u.role = Role::Rifle;
    }
    units[2].aid.bleed = 90;
    units[4].destroyed = true;
    units[5].destroyed = true;
    let start = objectives.balance(0).unwrap().1;
    let mut h = rustc_hash::FxHasher::default();
    for (call, cost) in [(Call::Merge(3), 0), (Call::Recruit(Role::Scout), 30)] {
        let receipt = execute(
            &mut groups,
            &mut units,
            &mut objectives,
            &nav,
            world,
            0,
            call,
        );
        if receipt.status != Status::Deployed || receipt.cost != cost {
            return Err("invalid reserve deployment");
        }
        receipt.hash(&mut h);
    }
    if groups[0] != groups[1]
        || units[4].role != Role::Scout
        || population(&units, 0) != 11
        || !units[2].aid.down()
    {
        return Err("merge changed population or replaced wounded soldier");
    }
    let call = Call::Refill(1);
    if execute(
        &mut groups,
        &mut units,
        &mut objectives,
        &nav,
        world,
        0,
        call,
    )
    .status
        != Status::Blocked
    {
        return Err("refill away from edge");
    }
    for u in &mut units[..2] {
        u.body.position[0] = 100.;
    }
    let receipt = execute(
        &mut groups,
        &mut units,
        &mut objectives,
        &nav,
        world,
        0,
        call,
    );
    if receipt.mask != 1 << 5
        || groups[5] != groups[0]
        || population(&units, 0) != 12
        || objectives.balance(0).unwrap().1 != start - 40
    {
        return Err("refill accounting");
    }
    (groups, receipt, objectives).hash(&mut h);
    for u in units {
        (u.role, u.aid, u.body.position.map(f64::to_bits)).hash(&mut h);
    }
    Ok(h.finish())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::movement::Body;
    fn sample() -> [Unit; COUNT] {
        std::array::from_fn(|i| Unit {
            team: u8::from(i >= RED),
            role: Role::Rifle,
            aid: Default::default(),
            reaction: Default::default(),
            body: Body::new(Mobility::Infantry, [68., 65., 4000.]),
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
        })
    }
    #[test]
    fn wounded_slots_are_not_vacant() {
        let mut roster = sample();
        roster[0].aid.bleed = 1;
        assert_eq!(
            recruit_quote(&roster, 0, Role::Scout, 40),
            Err(Status::Full)
        );
        roster[1].destroyed = true;
        assert_eq!(
            recruit_quote(&roster, 0, Role::Scout, 29),
            Err(Status::Insufficient)
        );
        assert_eq!(individual(&roster, 0, Role::Scout, 30), Ok((2, 30)));
        let groups = [0; COUNT];
        assert_eq!(refill(&groups, &roster, 4, 40, None), Err(Status::Blocked));
    }
    #[test]
    fn merge_keeps_whole_groups_and_rejects_mixed_or_overfull() {
        let mut r = sample();
        let mut g = std::array::from_fn(|i| (i / 2) as u8);
        let old = g;
        r[0].role = Role::Scout;
        assert_eq!(merge(&mut g, &r, 5), Err(Status::Blocked));
        for u in &mut r[..4] {
            u.role = Role::Scout;
        }
        assert_eq!(merge(&mut g, &r, 5), Err(Status::Full));
        assert_eq!(g, old);
        r[1].destroyed = true;
        r[3].destroyed = true;
        assert_eq!(merge(&mut g, &r, 5).unwrap().mask, 5);
        assert_eq!(g[0], g[2]);
    }
    #[test]
    fn newly_assigned_antitank_gets_launcher() {
        let mut r = sample();
        r[2].role = Role::AntiTank;
        assert!(crate::battle::roster::launcher(&r, 2));
        r[3].role = Role::AntiTank;
        assert!(!crate::battle::roster::launcher(&r, 2));
        r[3].aid.bleed = 60;
        assert!(crate::battle::roster::launcher(&r, 2));
    }
}
