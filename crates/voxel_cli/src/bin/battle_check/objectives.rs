//! SP-06 public API exercise on copies of live, unmodified spawn records.
use voxel_shared::TICK_HZ;
use voxel_sim::battle::{
    Snapshot,
    objectives::{CAPTURE, CENTRES, Objectives, Outcome},
};

pub(super) fn exercise(snapshot: Snapshot) -> Result<String, String> {
    let mut units = snapshot.units;
    let mut drill = Objectives::training();
    let mut full = Objectives::standard();
    let at = |[x, z]: [u32; 2]| [f64::from(x), 65., f64::from(z)];
    units[8].body.position = at(CENTRES[1]);
    for _ in 0..CAPTURE {
        drill.advance(&units);
    }
    if drill
        .points
        .iter()
        .any(|p| p.owner.is_some() || p.progress != 0)
    {
        return Err("unescorted hull captured".into());
    }
    units[8] = snapshot.units[8];
    units[17].body.position = at(CENTRES[1]);
    for (u, centre) in units.iter_mut().zip(CENTRES) {
        u.body.position = at(centre);
    }
    for _ in 0..CAPTURE {
        drill.advance(&units);
    }
    if !drill.points[1].contested || drill.points[1].owner.is_some() || drill.rate(0) != 110 {
        return Err(format!("contested point failed {drill:?}"));
    }
    units[17] = snapshot.units[17];
    for _ in 0..CAPTURE {
        drill.advance(&units);
        full.advance(&units);
    }
    if drill.rate(0) != 130
        || drill.rate(1) != 70
        || drill.outcome.is_some()
        || drill.balance(0) != Some((0, 0))
    {
        return Err(format!("three-point drill failed {drill:?}"));
    }
    // Keep the total to one virtual minute; integer carry is retained.
    for _ in CAPTURE..60 * TICK_HZ {
        full.advance(&units);
    }
    let earned = (70 * (CAPTURE - 1) + 130 * (60 * TICK_HZ - CAPTURE + 1)) / (60 * TICK_HZ);
    if full.balance(0) != Some((3000 - earned, earned))
        || full.balance(1) != Some((2930, 70))
        || !full.spend(0, earned)
        || full.spend(0, 1)
    {
        return Err(format!("finite releases failed {full:?}"));
    }
    for u in &mut units[9..17] {
        u.destroyed = true;
    }
    units[17].engine = true;
    drill.advance(&units);
    if drill.outcome.is_some() {
        return Err("armed immobile hull must count".into());
    }
    units[17].crew = true;
    drill.advance(&units);
    full.advance(&units);
    if drill.outcome != Some(Outcome::Winner(0)) || full.outcome.is_some() {
        return Err("training vs reserve exhaustion mismatch".into());
    }
    let frozen = drill;
    drill.advance(&snapshot.units);
    if drill != frozen {
        return Err("latched result changed".into());
    }
    Ok(format!(
        "sites=3 contested=true rate={} released={earned} training_winner=0 standard_pending=true",
        drill.rate(0)
    ))
}
