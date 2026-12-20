//! Guard drill on the live training map after the independent armour probe.
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order, Snapshot, Unit},
    destruction::Demolition,
    formation,
    movement::Motion,
};

const N: usize = 8;
const CENTER: [f64; 2] = [4000., 4000.];

fn xz(u: &Unit) -> [f64; 2] {
    let [x, _, z] = u.body.position;
    [x, z]
}

fn separation2([x, z]: [f64; 2], [u, v]: [f64; 2]) -> f64 {
    (x - u).powi(2) + (z - v).powi(2)
}

fn arrived(pos: [f64; 2], destination: Option<[f64; 2]>) -> bool {
    destination.is_some_and(|value| {
        pos.into_iter()
            .zip(value)
            .all(|(a, b)| (a - b).abs() < 1e-8)
    })
}

fn failure(s: &Snapshot, reason: &str) -> String {
    use std::fmt::Write;
    let mut msg = format!("guard tick={} {reason} squad={:?}", s.tick, s.squad);
    for (i, u) in s.units[..N].iter().enumerate() {
        let _ = write!(
            msg,
            "\nslot={i} pos={:?} next={:?} {:?} yaw={:.3}",
            xz(u),
            u.body.goal,
            u.body.motion,
            u.yaw
        );
    }
    msg
}

/// Move all eight live soldiers through the simulation command queue. Require
/// each assigned position, no overlaps, stable arrival and a forward majority.
pub(super) fn exercise(
    battle: &mut Battle,
    damage: &mut Demolition,
    first_tick: u64,
) -> Result<String, String> {
    let start = battle.snapshot();
    let layout = formation::layout(std::array::from_fn(|i| Some(xz(&start.units[i]))), CENTER);
    let cmd = TickCommand {
        tick: first_tick,
        cmd: Order::Guard {
            mask: 255,
            at: CENTER,
            facing: [1., 0.],
        },
    };
    let mut destinations = [None; N];
    let mut settled = false;
    for step in 0..360 {
        let tick = first_tick + step;
        let inputs = if step == 0 {
            std::slice::from_ref(&cmd)
        } else {
            &[]
        };
        battle.step_fixed_30hz(tick, inputs, damage)?;
        let state = battle.snapshot();
        let men = &state.units[..N];
        if step == 0 {
            destinations.copy_from_slice(&state.squad.destinations[..N]);
            if destinations.iter().any(Option::is_none) || state.squad.planned < N as u32 {
                return Err(failure(&state, "incomplete routes"));
            }
        }
        for (i, u) in men.iter().enumerate() {
            if u.destroyed
                || !u.body.position.into_iter().all(f64::is_finite)
                || men[..i]
                    .iter()
                    .any(|v| separation2(xz(u), xz(v)) < 25. - 1e-8)
            {
                return Err(failure(&state, "invalid roster or overlapping soldiers"));
            }
        }
        let ready = men.iter().enumerate().all(|(i, u)| {
            u.body.motion == Motion::Arrived
                && u.body.goal.is_none()
                && state.squad.destinations[i].is_none()
                && arrived(xz(u), destinations[i])
        });
        if !settled {
            settled = ready;
            continue;
        }
        if !ready
            || state
                .squad
                .primary
                .is_none_or(|yaw| !yaw.is_finite() || (yaw - FRAC_PI_2).abs() > 1e-8)
        {
            return Err(failure(
                &state,
                "unstable arrival or lost primary direction",
            ));
        }
        let mut front = 0;
        for (i, u) in men.iter().enumerate() {
            let pos = xz(u);
            let covered = state.squad.covered & (1 << i) != 0;
            if separation2(pos, xz(&start.units[i])) < 1.
                || separation2(pos, CENTER) > 80. * 80.
                || (!covered && !arrived(pos, layout[i]))
            {
                return Err(failure(
                    &state,
                    "missed formation slot or cover outside 10 m",
                ));
            }
            if !u.yaw.is_finite()
                || men[..i]
                    .iter()
                    .any(|v| ((u.yaw - v.yaw + PI).rem_euclid(TAU) - PI).abs() < 1e-8)
            {
                return Err(failure(&state, "missing or repeated watch sector"));
            }
            if (u.yaw - FRAC_PI_2).abs() <= FRAC_PI_4 {
                front += 1;
            }
        }
        if !(N / 2 + 1..N).contains(&front) {
            return Err(failure(
                &state,
                "expected forward majority plus flank or rear coverage",
            ));
        }
        return Ok(format!(
            "guard_steps={} guard_arrived={N} guard_front={front} guard_cover={} guard_hash={:016x}",
            step + 1,
            state.squad.covered.count_ones(),
            battle.state_hash(damage)
        ));
    }
    Err(failure(
        &battle.snapshot(),
        "formation timeout at 360 steps",
    ))
}
