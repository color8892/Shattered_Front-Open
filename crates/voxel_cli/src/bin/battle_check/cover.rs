//! Real orders on the central district after the independent armour probe.
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order},
    destruction::Demolition,
    movement::Motion,
};

fn run_order(
    battle: &mut Battle,
    damage: &mut Demolition,
    first_tick: u64,
    member: usize,
    cmd: Order,
) -> Result<([f64; 2], u64), String> {
    let before = battle.snapshot();
    let [x, _, z] = before.units[member].body.position;
    let bit = 1u128 << member;
    let retreat = matches!(cmd, Order::Withdraw { .. });
    if before.squad.retreating != 0 || before.squad.covered & bit != 0 {
        return Err(format!(
            "cover probe needs an exposed walker: {member} {:?} {:?}",
            [x, z],
            before.squad
        ));
    }
    let mut assigned = None;
    for offset in 0..180 {
        let tick = first_tick + offset;
        let commands = [TickCommand { tick, cmd }];
        battle.step_fixed_30hz(tick, if offset == 0 { &commands } else { &[] }, damage)?;
        let now = battle.snapshot();
        let body = now.units[member].body;
        let squad = now.squad;
        let [px, _, pz] = body.position;
        let p = [px, pz];
        let diagnostic = || {
            format!("cover probe {cmd:?} tick={tick} from={x},{z} body={body:?} squad={squad:?}")
        };
        let destination = squad.destinations[member];
        if offset == 0 {
            let goal = destination.ok_or_else(diagnostic)?;
            if let Order::Guard { at, .. } = cmd {
                let dx = at[0] - goal[0];
                let dz = at[1] - goal[1];
                if goal == at || dx * dx + dz * dz > 80. * 80. || squad.primary.is_none() {
                    return Err(diagnostic());
                }
            }
            assigned = Some(goal);
        }
        if squad.no_cover != 0 || squad.heavy_losses {
            return Err(diagnostic());
        }
        if destination.is_none() {
            if squad.covered & bit == 0
                || squad.retreating != 0
                || body.motion != Motion::Arrived
                || assigned.is_none_or(|[tx, tz]| (tx - px).abs() > 1e-8 || (tz - pz).abs() > 1e-8)
                || p == [x, z]
            {
                return Err(diagnostic());
            }
            return Ok((p, offset + 1));
        }
        if destination != assigned || squad.retreating != (if retreat { bit } else { 0 }) {
            return Err(diagnostic());
        }
    }
    let now = battle.snapshot();
    Err(format!(
        "cover probe stalled {cmd:?} after 180 ticks: {:?} {:?}",
        now.units[member].body, now.squad
    ))
}

pub(super) fn exercise(
    battle: &mut Battle,
    damage: &mut Demolition,
    first_tick: u64,
) -> Result<String, String> {
    // #6 guards the east wall. #7 starts outside cover and withdraws independently.
    let ([gx, gz], guard_steps) = run_order(
        battle,
        damage,
        first_tick,
        6,
        Order::Guard {
            mask: 1 << 6,
            at: [3950., 4090.],
            facing: [-1., 0.],
        },
    )?;
    let ([wx, wz], withdraw_steps) = run_order(
        battle,
        damage,
        first_tick + guard_steps,
        7,
        Order::Withdraw { mask: 1 << 7 },
    )?;
    let covered = battle.snapshot().squad.covered;
    if covered & 0xc0 != 0xc0 || (gx - wx) * (gx - wx) + (gz - wz) * (gz - wz) < 25. {
        return Err(format!(
            "cover reservations conflict guard={gx},{gz} withdraw={wx},{wz} covered={covered}"
        ));
    }
    let digest = battle.state_hash(damage);
    Ok(format!(
        "guard={gx},{gz} withdraw={wx},{wz} guard_steps={guard_steps} withdraw_steps={withdraw_steps} covered={covered} digest={digest:016x}"
    ))
}

// Exercise a real casualty transition via five point orders on neighboring
// infantry in the fixture. The probe has no write access to unit snapshots.
pub(super) fn warning(battle: &mut Battle, damage: &mut Demolition) -> Result<String, String> {
    let start = battle.snapshot();
    let pairs = [(0, 1usize), (2, 0), (3, 2), (5, 3), (4, 5)];
    let mut half = false;
    for offset in 0..pairs.len() + 30 {
        let tick = start.tick + offset as u64 + 1;
        if let Some(&(shooter, target)) = pairs.get(offset) {
            let [x, y, z] = start.units[target].body.position;
            let cmd = Order::Ground {
                mask: 1 << shooter,
                point: [x, y + 7., z],
            };
            battle.step_fixed_30hz(tick, &[TickCommand { tick, cmd }], damage)?;
        } else {
            battle.step_fixed_30hz(tick, &[], damage)?;
        }
        let now = battle.snapshot();
        let expected = 8 - (offset + 1).min(pairs.len());
        let living = now.units[..8].iter().filter(|u| !u.destroyed).count();
        let moved = now.units[..8]
            .iter()
            .zip(start.units)
            .any(|(u, b)| u.body.position != b.body.position);
        let squad = now.squad;
        if living != expected
            || squad.heavy_losses != (expected < 4)
            || moved
            || squad.retreating != 0
            || squad.no_cover != 0
            || squad.destinations[..8].iter().any(Option::is_some)
        {
            return Err(format!(
                "warning probe tick={tick} living={living} expected={expected} moved={moved} squad={squad:?}"
            ));
        }
        if living == 4 {
            half = squad.heavy_losses;
        }
    }
    let minority = battle.snapshot().squad.heavy_losses;
    let digest = battle.state_hash(damage);
    Ok(format!(
        "half_warning={half} minority_warning={minority} auto_withdraw=false warning_digest={digest:016x}"
    ))
}
