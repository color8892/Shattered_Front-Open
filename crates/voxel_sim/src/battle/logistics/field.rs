//! Small deterministic checks on a copy of the live deployment. Never alter the match.
use super::*;
use crate::{
    battle::engagement,
    detection::{Detection, Sight},
};

pub(super) fn verify(
    mut s: Snapshot,
    nav: &Navigation,
    world: &Destructible,
    pool: &ThreadPool,
    hash: &mut impl Hasher,
) -> Result<(), &'static str> {
    visibility(s.units, world, pool, hash)?;
    let mut fleet = Fleet::default();
    let mut aid = aid::AidStation::default();
    s.elapsed_ticks = 30;
    s.logistics.rounds[0] = 0;
    let pickup = at(&s.units[0]);
    s.logistics.sides[0].truck.point = pickup;
    s.units[0].aid.bleed = aid::BLEED;
    s.units[0].body.enabled = false;
    let mut cut = s;
    cut.logistics.impact(pickup);
    fleet.advance(&mut cut, nav, world, pool);
    if cut.logistics.rounds[0] != 0
        || cut.units[0].aid.bleed != aid::BLEED
        || cut.logistics.sides[0].truck.active
    {
        return Err("destroyed truck resupplied infantry");
    }
    cut.logistics.hash(hash);

    // Matched control. A surviving truck should replenish and stabilise on contact.
    s.logistics.sides[0].carrier.point = pickup;
    fleet.advance(&mut s, nav, world, pool);
    if s.logistics.rounds[0] != capacity(s.units[0].role)
        || !s.units[0].aid.stable()
        || s.logistics.sides[0].patient.is_some()
    {
        return Err("pickup without consent or failed field treatment");
    }
    aid::automatic(&mut s.units, true);
    s.elapsed_ticks += 1;
    fleet.advance(&mut s, nav, world, pool);
    if s.logistics.sides[0].patient != Some(0) {
        return Err("automatic casualty pickup failed");
    }

    let before = s
        .objectives
        .balance(0)
        .ok_or("missing evacuation balance")?;
    let mut dismounted = s;
    dismounted.logistics.impact(pickup);
    dismounted.elapsed_ticks += 1;
    aid.step(&mut dismounted, nav, pool, world);
    if !dismounted.units[0].body.enabled
        || !dismounted.units[0].aid.evacuating()
        || dismounted.logistics.sides[0].patient.is_some()
        || dismounted.objectives.balance(0) != Some(before)
    {
        return Err("carrier loss did not resume walking without refund");
    }
    aid.state_hash().hash(hash);

    let mut seated = aid::AidStation::default();
    s.elapsed_ticks += 1;
    seated.step(&mut s, nav, pool, world);
    if s.units[0].body.enabled || seated.state_hash() != aid::AidStation::default().state_hash() {
        return Err("passenger still planned a walking route");
    }
    // Hospital within carrier reach (56) but beyond pedestrian admission (48).
    s.logistics.sides[0].sites[1] = Site {
        point: [pickup[0], pickup[1], pickup[2] + 54],
        active: true,
    };
    for _ in 0..2 {
        s.elapsed_ticks += 1;
        fleet.advance(&mut s, nav, world, pool);
    }
    let locked = before.0 + s.units[0].role.price(0) / 2;
    if !s.units[0].aid.evacuated
        || !s.units[0].destroyed
        || s.logistics.sides[0].patient.is_some()
        || s.objectives.balance(0) != Some((locked, before.1))
    {
        return Err("hospital must refund once to locked reserve");
    }
    s.units[0].aid.hash(hash);
    s.logistics.hash(hash);
    s.objectives.balance(0).hash(hash);
    Ok(())
}

fn visibility(
    mut units: [Unit; COUNT],
    world: &Destructible,
    pool: &ThreadPool,
    hash: &mut impl Hasher,
) -> Result<(), &'static str> {
    let mut sight = Sight::new();
    sight.prepare(world, pool);
    for (i, u) in units.iter_mut().enumerate() {
        u.destroyed = i != 0 && i != RED;
    }
    units[0].body.position = [64., 65., 4000.];
    units[0].flash = 1;
    units[RED].body.position = [112., 65., 4000.];
    units[RED].aid.bleed = aid::BLEED;
    // A downed observer must not publish a contact even in an open firing lane.
    for tick in 1..=36 {
        sight.update(tick, pool, world, &units);
    }
    if sight.red_intel()[0].state == Detection::Confirmed || sight.direct(RED, 0) {
        return Err("downed observer reported a target");
    }
    units[RED].aid = Default::default();
    for tick in 37..=72 {
        sight.update(tick, pool, world, &units);
    }
    let acquire = |s: &Sight| engagement::automatic(&units, RED, |id| s.direct(RED, id));
    if sight.red_intel()[0].state != Detection::Confirmed || acquire(&sight) != Some(0) {
        return Err("healthy observer failed open-lane acquisition");
    }
    sight.state_hash().hash(hash);
    sight.forget(0);
    if sight.indirect(1, 0) || acquire(&sight).is_some() {
        return Err("AI used a stale contact after slot removal");
    }
    Ok(())
}
