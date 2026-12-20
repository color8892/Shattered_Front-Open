//! SP-12. Two simultaneous walking evacuations near opposite map edges.
//! Freeze reserve release here to isolate exactly one credit per rifleman.
use voxel_sim::{
    battle::{
        Snapshot,
        aid::{self, AidStation, CARE},
        objectives::Objectives,
        reserve::population,
        roster::Role,
    },
    destruction::store::Destructible,
    map::{Map, SIDE},
    movement::{self, Body, Mobility},
    navigation::Navigation,
};

pub(super) fn exercise(
    snapshot: Snapshot,
    map: &Map,
    world: &Destructible,
) -> Result<String, String> {
    let nav = Navigation::new(map, world);
    let buddy = exercise_rate(snapshot, map, world, &nav, false)?;
    let medic = exercise_rate(snapshot, map, world, &nav, true)?;
    Ok(format!("{buddy} medic_{medic}"))
}
fn exercise_rate(
    mut snapshot: Snapshot,
    map: &Map,
    world: &Destructible,
    nav: &Navigation,
    specialist: bool,
) -> Result<String, String> {
    let rate = if specialist { 2 } else { 1 };
    let duration = CARE / rate;
    snapshot.objectives = Objectives::reinforced();
    let pool = map.shared_pool();
    let mut station = AidStation::default();
    let ids = [0, 9];
    let mut initial = [0; 2];
    for (team, id) in ids.into_iter().enumerate() {
        let edge = |d| if team == 0 { d } else { f64::from(SIDE) - d };
        let z = 4002.;
        for (i, x) in [(id, edge(18.)), (id + 1, edge(26.))] {
            snapshot.units[i].role = Role::Rifle;
            snapshot.units[i].body =
                Body::new(Mobility::Infantry, [x, movement::ground(world, x, z), z]);
        }
        // A scout can give ordinary aid without becoming the replacement medic.
        if !specialist {
            snapshot.units[id + 1].role = Role::Scout;
        }
        snapshot.logistics.sides[team].medic = None;
        initial[team] = population(&snapshot.units, team as u8);
        let [x, y, z] = snapshot.units[id].body.position;
        aid::hit(&mut snapshot.units[id], [x, y + 7., z]);
        if !snapshot.units[id].aid.down() || snapshot.units[id].destroyed {
            return Err("missing torso wound".into());
        }
    }
    for tick in 1..=duration {
        snapshot.elapsed_ticks = u64::from(tick);
        station.step(&mut snapshot, nav, &pool, world);
        for (team, id) in ids.into_iter().enumerate() {
            if (snapshot.logistics.sides[team].medic == Some(id + 1)) != specialist
                || !snapshot.units[id + 1].aid.helping
                || snapshot.units[id].aid.treatment != tick * rate
                || snapshot.units[id].aid.stable() != (tick == duration)
            {
                return Err(format!(
                    "failed first aid id={id} tick={tick} {:?}",
                    snapshot.units[id].aid
                ));
            }
        }
    }
    let mut arrival = [0; 2];
    for step in 1..=120 {
        // Reissue even after removal: neither early credit nor double payment.
        aid::evacuate(&mut snapshot.units, 1 | (1 << 9));
        snapshot.elapsed_ticks = u64::from(duration + step);
        station.step(&mut snapshot, nav, &pool, world);
        for (team, id) in ids.into_iter().enumerate() {
            let u = snapshot.units[id];
            if u.aid.evacuated && arrival[team] == 0 {
                let x = u.body.position[0];
                let distance = if team == 0 { x } else { f64::from(SIDE) - x };
                if distance > 6.01 || !u.destroyed || step == 1 {
                    return Err(format!("premature removal {id} x={x}"));
                }
                arrival[team] = step;
            }
            let delivered = arrival[team] != 0;
            if snapshot.objectives.balance(team as u8)
                != Some((if delivered { 3005 } else { 3000 }, 970))
                || population(&snapshot.units, team as u8) + usize::from(delivered) != initial[team]
            {
                return Err(format!("bad evacuation accounting team={team} step={step}"));
            }
        }
        if arrival.iter().all(|&t| t != 0 && step >= t + 3) {
            return Ok(format!(
                "aid_ticks={duration} evac_steps={},{} refund_each=5 refund_once=true",
                arrival[0], arrival[1]
            ));
        }
        // Exercise real surface sweeps, independent of the combat speed modifier.
        let mut bodies = snapshot.units.map(|u| u.body);
        movement::advance(&pool, world, &mut bodies)?;
        for (u, b) in snapshot.units.iter_mut().zip(bodies) {
            u.body = b;
        }
    }
    Err(format!(
        "evacuation stalled {:?} {:?}",
        snapshot.units[0].body, snapshot.units[9].body
    ))
}
