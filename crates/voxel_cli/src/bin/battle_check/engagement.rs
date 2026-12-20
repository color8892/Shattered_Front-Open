//! An unscripted SP-04/05 battle, immediately after the independent squad drills.
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order, engagement::Stance},
    destruction::Demolition,
};

/// A controlled near miss, then no player shots for the rest of the trial.
pub(super) fn exercise(
    battle: &mut Battle,
    damage: &mut Demolition,
    first_tick: u64,
) -> Result<String, String> {
    let initial = battle.snapshot();
    if initial.tick != 0
        || initial.fired != 0
        || (9..18).any(|i| initial.visible(i))
        || initial
            .units
            .iter()
            .any(|u| u.reaction.stance != Stance::Free)
    {
        return Err("SP-04 trial requires a fresh live battle without shared contacts".into());
    }
    let [x, y, z] = initial.units[9].body.position;
    let mut seen = 0usize;
    let mut first_auto = None;
    let mut friendly = false;
    let mut hostile = false;
    let mut pinned = 0;
    for offset in 0..120u64 {
        let tick = first_tick + offset;
        let stance = match offset {
            0 => Stance::Hold,
            1 => Stance::ReturnFire,
            _ => Stance::Free,
        };
        let commands = [
            TickCommand {
                tick,
                cmd: Order::Stance {
                    mask: 0x1ff,
                    stance,
                },
            },
            // The first rifle is at the front of the first rank. Aim just
            // north of the opposing rank so the shot passes without contact.
            TickCommand {
                tick,
                cmd: Order::Ground {
                    mask: 1,
                    point: [x + 14., y + 7.5, z - 6.],
                },
            },
        ];
        let count = match offset {
            0 => 2,
            1 | 2 => 1,
            _ => 0,
        };
        battle.step_fixed_30hz(tick, &commands[..count], damage)?;
        let s = battle.snapshot();
        if s.units[..9]
            .iter()
            .any(|u| !u.destroyed && u.reaction.stance != stance)
        {
            return Err(format!(
                "SP-04 stance not applied tick={tick} expected={stance:?}"
            ));
        }
        if offset == 0 && (s.fired != 1 || !s.units[9].reaction.prone() || s.units[9].destroyed) {
            return Err(format!(
                "SP-04 near miss failed fired={} target={:?} segment={:?}",
                s.fired, s.units[9], s.traces[0]
            ));
        }
        seen = seen.max((9..18).filter(|&i| s.visible(i)).count());
        pinned = pinned.max(
            s.units
                .iter()
                .filter(|u| !u.destroyed && u.reaction.prone())
                .count(),
        );
        if s.fired > 1 {
            first_auto.get_or_insert(offset);
            // The forced rifle shot's tracer lasts five ticks. The shortest
            // possible auto lock is 12 ticks, so every new trace is autonomous.
            if offset < 12 {
                return Err("autonomous shot fired before the lock delay".into());
            }
            for tr in s.traces.iter().flatten() {
                friendly |= tr.team == 0;
                hostile |= tr.team == 1;
            }
        }
        if s.objectives.outcome.is_some() {
            break;
        }
    }
    let end = battle.snapshot();
    if seen == 0 || !friendly || !hostile || end.hits == 0 {
        return Err(format!(
            "SP-04 engagement incomplete visible={seen} friendly={friendly} hostile={hostile} fired={} hits={}",
            end.fired, end.hits
        ));
    }
    Ok(format!(
        "stances=3 visible={seen} pinned={pinned} first_auto_offset={} auto_shots={} live_hits={} live_hash={:016x}",
        first_auto.ok_or("no autonomous lock")?,
        end.fired - 1,
        end.hits,
        battle.state_hash(damage)
    ))
}
