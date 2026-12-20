//! Field duties are additional qualifications of riflemen, preserving weapon,
//! pricing and roster identity. All IDs are absolute roster slots.
use super::{COUNT, RED, TANK, Unit, logistics::Network, roster::Role};
use crate::{
    movement::{Mobility, Motion},
    navigation::Navigation,
};
use voxel_shared::TICK_HZ;

fn eligible(u: &Unit, team: usize) -> bool {
    usize::from(u.team) == team
        && u.role == Role::Rifle
        && !u.destroyed
        && u.body.enabled
        && !u.aid.down()
}

pub(super) fn assign(n: &mut Network, units: &[Unit; COUNT], team: usize) {
    let mut range = team * RED..team * RED + TANK;
    // Retain duties through reinforcements; fill vacancies in stable slot order.
    let available = |&i: &usize| eligible(&units[i], team);
    n.medic = n
        .medic
        .filter(available)
        .or_else(|| range.clone().find(available));
    let free = |i: &usize| Some(*i) != n.medic && available(i);
    n.engineer = n.engineer.filter(free).or_else(|| range.find(free));
}

fn triage(units: &[Unit; COUNT], medic: usize) -> Option<usize> {
    let u = &units[medic];
    let p = glam::DVec3::from(u.body.position);
    units
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            if v.team != u.team || v.destroyed || v.aid.bleed == 0 || v.aid.treatment > 0 {
                return None;
            }
            let d = p.distance_squared(v.body.position.into());
            (d <= 128. * 128.).then_some((v.aid.bleed, d.to_bits(), i))
        })
        .min()
        .map(|(_, _, i)| i)
}

// At most one local navigation request per side per second. A changed player
// waypoint takes precedence. Compare exact bits only for goals we issued.
pub(super) fn respond(
    n: &mut Network,
    units: &mut [Unit; COUNT],
    enabled: bool,
    tick: u64,
    nav: &Navigation,
) {
    if let Some((id, goal)) = n.response_goal {
        let u = &units[id];
        let owned = u.body.goal.map(|p| p.map(f64::to_bits)) == Some(goal);
        let active = enabled
            && n.medic == Some(id)
            && !u.aid.busy()
            && !u.reaction.prone()
            && u.aim.is_none()
            && u.target.is_none()
            && n.responding.is_some_and(|i| {
                units[i].aid.bleed > 0 && units[i].aid.treatment == 0 && !units[i].destroyed
            });
        if active && owned && !tick.is_multiple_of(u64::from(TICK_HZ)) {
            return;
        }
        if owned {
            units[id].body.stop();
        }
        n.response_goal = None;
        n.responding = None;
    }
    if !enabled || !tick.is_multiple_of(u64::from(TICK_HZ)) {
        return;
    }
    let Some(id) = n.medic else { return };
    let u = &units[id];
    if u.aid.busy()
        || u.reaction.prone()
        || u.target.is_some()
        || u.aim.is_some()
        || (u.body.goal.is_some() && u.body.motion != Motion::Arrived)
    {
        return;
    }
    let Some(patient) = triage(units, id) else {
        return;
    };
    let [x, _, z] = u.body.position;
    let [a, _, b] = units[patient].body.position;
    let Some(mut route) = nav.route([x, z], [a, b], Mobility::Infantry) else {
        return;
    };
    let goal = route.waypoint([x, z]);
    units[id].body.order(goal);
    n.responding = Some(patient);
    n.response_goal = Some((id, goal.map(f64::to_bits)));
}

// Executed in the 1/6/8-worker CLI check on the deployed map.
pub(super) fn verify(
    mut units: [Unit; COUNT],
    nav: &Navigation,
    h: &mut impl std::hash::Hasher,
) -> Result<(), &'static str> {
    use std::hash::Hash;
    let mut n = super::logistics::Logistics::default().sides[0];
    for (i, u) in units.iter_mut().enumerate() {
        u.destroyed = i > 2;
        if i > 2 {
            continue;
        }
        u.role = Role::Rifle;
        u.body.position = [64. + 32. * i as f64, 65., 4000.];
        u.body.stop();
        u.body.enabled = i == 0;
        u.target = None;
        u.aim = None;
        u.reaction = Default::default();
        u.aid = Default::default();
    }
    units[1].aid.bleed = 300;
    units[2].aid.bleed = 200;
    assign(&mut n, &units, 0);
    respond(&mut n, &mut units, false, 30, nav);
    if n.responding.is_some() || units[0].body.goal.is_some() {
        return Err("medic ignored disabled dispatch");
    }
    respond(&mut n, &mut units, true, 60, nav);
    if n.responding != Some(2) || units[0].body.goal.is_none() {
        return Err("medic failed urgent dispatch");
    }
    n.hash(h);
    units[0].body.order([72., 4020.]);
    respond(&mut n, &mut units, true, 61, nav);
    if n.responding.is_some() || units[0].body.goal != Some([72., 4020.]) {
        return Err("medic overrode player waypoint");
    }
    n.hash(h);
    Ok(())
}
