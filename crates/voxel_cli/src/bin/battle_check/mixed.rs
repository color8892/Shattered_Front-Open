//! Play through the public order API. No injected damage or forced result.
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order, engagement::Stance, roster::Role},
    destruction::Demolition,
};

pub(super) fn play(
    b: &mut Battle,
    d: &mut Demolition,
    first: u64,
    last: bool,
    workers: usize,
) -> Result<String, String> {
    let opening = b.snapshot();
    for team in 0..2 {
        if opening.objectives.balance(team) != Some(if last { (0, 0) } else { (3000, 890) }) {
            return Err("opening budget".into());
        }
        for (role, count) in [
            (Role::Rifle, 3),
            (Role::AntiTank, 3),
            (Role::Scout, 2),
            (Role::Tank, 1),
        ] {
            if opening
                .units
                .iter()
                .filter(|u| u.team == team && u.role == role)
                .count()
                != count
            {
                return Err("opening roles".into());
            }
        }
    }
    // A passive defender exposes a failure to press the attack or to finish.
    let mut orders = vec![TickCommand {
        tick: first,
        cmd: Order::Begin,
    }];
    if last {
        orders.push(TickCommand {
            tick: first,
            cmd: Order::Stance {
                mask: 511,
                stance: Stance::Hold,
            },
        });
    } else {
        // Known map coordinate, issued as ground fire before contacts are shared.
        let [x, y, z] = opening.units[9].body.position;
        orders.push(TickCommand {
            tick: first,
            cmd: Order::Ground {
                mask: 1,
                point: [x, y + 12.5, z],
            },
        });
    }
    let mut wounded = false;
    b.profile_vision();
    let mut samples = Vec::with_capacity(600);
    for step in 0..if last { 600 } else { 180 } {
        b.step_fixed_30hz(first + step, &orders, d)?;
        let t = b.vision_cost().ok_or("missing vision measurement")?;
        samples.push([t.scan_ns, t.sight_ns, t.publish_ns]);
        orders.clear();
        let s = b.snapshot();
        wounded |= s.units.iter().any(|u| u.aid.down());
        if s.objectives.outcome.is_some() {
            break;
        }
    }
    let n = samples.len() as u64;
    let mean = |i: usize| samples.iter().map(|a| a[i]).sum::<u64>() / n;
    let peak = samples
        .iter()
        .map(|a| a.iter().sum::<u64>())
        .max()
        .unwrap_or_default();
    if peak == 0 {
        return Err("invalid vision timing".into());
    }
    eprintln!(
        "vision workers={} last={last} ticks={n} scan_ns={} sight_ns={} publish_ns={} peak_ns={peak}",
        workers,
        mean(0),
        mean(1),
        mean(2)
    );
    let report = b.ai_report();
    eprintln!(
        "strategy workers={workers} last={last} orders={} posts={} garrisons={} flanks={}",
        report.post_orders, report.posts, report.garrisons, report.flanks
    );
    let s = b.snapshot();
    if s.hits == 0
        || report.decisions == 0
        || report.advances == 0
        || report.routes == 0
        || (!last && (report.purchases == 0 || report.spent < 10))
        || !wounded
        || last != s.objectives.outcome.is_some()
    {
        return Err(format!(
            "combined last={last} outcome={:?} hits={} wounded={wounded} ai={report:?} survivors={:?}",
            s.objectives.outcome,
            s.hits,
            s.units.map(|u| !u.destroyed && !u.aid.down() && !u.crew)
        ));
    }
    if last {
        b.step_fixed_30hz(s.tick + 1, &[], d)?;
        if b.snapshot() != s {
            return Err("post-match mutation".into());
        }
    }
    Ok(format!(
        "last_wave={last} end={:?} mixed_ticks={} wounded={wounded} ai_orders={} advances={} defences={} purchases={} routes={} mixed_hash={:016x}",
        s.objectives.outcome,
        s.elapsed_ticks,
        report.decisions,
        report.advances,
        report.defences,
        report.purchases,
        report.routes,
        b.state_hash(d)
    ))
}
pub(super) fn approach(b: &mut Battle, d: &mut Demolition, first: u64) -> Result<String, String> {
    let start = b.snapshot();
    if !start.auto_evac || start.timed {
        return Err("wrong match defaults".into());
    }
    if start.units[9].body.position[0] - start.units[0].body.position[0] != 3200. {
        return Err("wrong approach separation".into());
    }
    b.step_fixed_30hz(
        first,
        &[
            TickCommand {
                tick: first,
                cmd: Order::ToggleLimit,
            },
            TickCommand {
                tick: first,
                cmd: Order::ToggleEvac,
            },
            TickCommand {
                tick: first,
                cmd: Order::Begin,
            },
            TickCommand {
                tick: first,
                cmd: Order::Move {
                    mask: 7,
                    at: [3950., 4000.],
                },
            },
        ],
        d,
    )?;
    if !b.snapshot().timed || b.snapshot().auto_evac {
        return Err("deployment toggle failed".into());
    }
    let tick = first + 1;
    b.step_fixed_30hz(
        tick,
        &[
            TickCommand {
                tick,
                cmd: Order::ToggleLimit,
            },
            TickCommand {
                tick,
                cmd: Order::ToggleEvac,
            },
        ],
        d,
    )?;
    if !b.snapshot().timed || !b.snapshot().auto_evac {
        return Err("battle toggle failed".into());
    }
    for tick in first + 2..first + 31 {
        b.step_fixed_30hz(tick, &[], d)?;
    }
    let end = b.snapshot();
    for team in [0, 9] {
        if !(team..team + 8).any(|i| end.units[i].body.position != start.units[i].body.position) {
            return Err(format!("stationary approach team={team}"));
        }
    }
    Ok(format!(
        "approach_m=400 approach_hash={:016x}",
        b.state_hash(d)
    ))
}
