//! SP-07. Check the roster limits and release accounting on copied match data.
use voxel_shared::TICK_HZ;
use voxel_sim::battle::{
    Snapshot,
    objectives::Objectives,
    reserve::{self, Kind, OPENING, Status},
};

pub(super) fn exercise(snapshot: Snapshot) -> Result<String, String> {
    if OPENING.cost() != 1450
        || OPENING.population() != 89
        || OPENING.unspent() != Some(0)
        || reserve::quote(Kind::Rifle, 99, 8, 80) != Ok((1, 10))
        || reserve::quote(Kind::Tank, 96, 1, 400) != Ok((1, 400))
        || reserve::quote(Kind::Rifle, 100, 8, 80) != Err(Status::Full)
        || reserve::quote(Kind::Tank, 97, 1, 400) != Err(Status::Full)
    {
        return Err("SP-07 capacity or opening price mismatch".into());
    }
    let mut o = Objectives::reinforced();
    let mut units = snapshot.units;
    if reserve::population(&units, 0) != 12
        || o.balance(0) != Some((3000, 970))
        || o.spend(0, 971)
        || !o.spend(0, 400)
        || !o.spend(0, 80)
    {
        return Err("SP-07 drill opening mismatch".into());
    }
    for point in &mut o.points {
        point.owner = Some(0);
    }
    // Avoid changing the contested status while checking one release minute.
    for u in &mut units {
        u.body.position[0] = if u.team == 0 { 50. } else { 7950. };
    }
    for _ in 0..60 * TICK_HZ {
        o.advance(&units);
    }
    if o.balance(0) != Some((2870, 620))
        || o.balance(1) != Some((2930, 1040))
        || o.spend(0, 621)
        || !o.spend(0, 620)
        || o.balance(0) != Some((2870, 0))
    {
        return Err(format!("SP-07 release accounting mismatch {o:?}"));
    }
    Ok("opening=1450 opening_people=89 capacity=100 drill_credit=970 drill_locked=3000 release_per_min=130,70".into())
}
