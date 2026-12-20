//! Six short M2-08 engagements, no renderer or wall-clock pacing.
//! Setup, snapshots, per-tick digests and the final full scan are outside the timer.
#[path = "battle_check/armour.rs"]
mod armour;
#[path = "battle_check/collapse.rs"]
mod collapse;
#[path = "battle_check/cover.rs"]
mod cover;
#[path = "battle_check/engagement.rs"]
mod engagement;
#[path = "battle_check/evac.rs"]
mod evac;
#[path = "battle_check/formation.rs"]
mod formation;
#[path = "battle_check/load.rs"]
mod load;
#[path = "battle_check/mixed.rs"]
mod mixed;
#[path = "common/mods.rs"]
mod mods;
#[path = "battle_check/objectives.rs"]
mod objectives;
#[path = "battle_check/reserve.rs"]
mod reserve;
#[path = "battle_check/rigid.rs"]
mod rigid;
#[path = "battle_check/support.rs"]
mod support;
use std::{env, fs, path::Path, process::ExitCode, sync::Arc, time::Instant};
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order, fixture},
    destruction::Demolition,
    map::{
        Map,
        bricks::{BrickMap, BrickStats},
    },
    movement::Motion,
    raycast::Grid,
    vox_loader::{AssetSet, load_set},
};

const TICKS: usize = 120;

// The workshop centred at (3910,4092) blocks a straight advance south.
// Use the actual tank sweep and demand arrival beyond its far wall.
fn detour(battle: &mut Battle, damage: &mut Demolition) -> Result<String, String> {
    let start = battle.snapshot().tick + 1;
    let at = [3904., 4208.];
    let cmd = TickCommand {
        tick: start,
        cmd: Order::Move { mask: 1 << 8, at },
    };
    // Compare the traversed lane with a straight hull at the same Z.
    // The workshop's asset bounds include empty margins on either side.
    let occupied = |x: f64, y: u32, z: u32, world: &voxel_sim::destruction::store::Destructible| {
        ((x - 14.).floor() as u32..(x + 14.).ceil() as u32)
            .any(|col| (y..y + 20).any(|row| world.material([col, row, z]) != voxel_sim::map::AIR))
    };
    let mut lateral = 0f64;
    let mut blocked_rows = 0u32;
    let mut next_z = 4068u32;
    for offset in 0..280 {
        let orders = if offset == 0 {
            std::slice::from_ref(&cmd)
        } else {
            &[]
        };
        battle.step_fixed_30hz(start + offset, orders, damage)?;
        let b = battle.snapshot().units[8].body;
        lateral = lateral.max((b.position[0] - 3904.).abs());
        let [x, y, z] = b.position;
        while next_z <= 4116 && f64::from(next_z) <= z {
            if occupied(x, y as u32, next_z, damage.storage()) {
                return Err(format!("vehicle overlapped wall at {x},{next_z}"));
            }
            blocked_rows += u32::from(occupied(3904., y as u32, next_z, damage.storage()));
            next_z += 1;
        }
        if b.motion == Motion::Arrived
            && b.position[0] == at[0]
            && b.position[2] == at[1]
            && next_z == 4117
            && blocked_rows > 0
        {
            return Ok(format!(
                "tank_ticks={} blocked_rows={blocked_rows} lateral_cells={lateral:.2} tank_hash={:016x}",
                offset + 1,
                battle.state_hash(damage)
            ));
        }
    }
    Err(format!(
        "tank failed to detour: lateral={lateral} body={:?}",
        battle.snapshot().units[8].body
    ))
}

use voxel_sim::battle::save::Journal;
const CHECKPOINT: u64 = 72;

fn replay(
    save: &mut Vec<u8>,
    map: &Map,
    image: BrickMap,
    assets: &Arc<AssetSet>,
    pass: usize,
    baseline: &mut [u64; TICKS],
    trials: &mut [Option<String>; 2],
) -> Result<(), String> {
    let workers = map.pool().current_num_threads();
    let mut damage = Demolition::new(map, image, 4096, Arc::clone(assets), 0x3401)?;
    let initial = damage.storage().state_hash();
    let setup = Instant::now();
    let mut battle = Battle::rehearsal(map, &damage, Arc::clone(assets));
    let build = setup.elapsed().as_micros();
    let mut dirty_ns = 0u128;
    let mut plan_ns = 0u128;
    let start = battle.snapshot().units[0].body.position;
    let mut moved = false;
    let mut commands = Vec::with_capacity(32);
    let mut journal = Journal::default();
    let restored = if pass == 2 {
        Some(Journal::decode(save, 0)?)
    } else {
        None
    };
    let mut times = [0u128; TICKS];
    let mut removed = 0;
    for (i, reference) in baseline.iter_mut().enumerate() {
        let tick = i as u64 + 1;
        commands.clear();
        if tick <= CHECKPOINT
            && let Some(loaded) = &restored
        {
            commands.extend_from_slice(loaded.orders(tick));
        } else {
            fixture(tick, &mut commands);
        }
        journal.record(tick, &commands)?;
        let prev = battle.snapshot().squad;
        let begin = Instant::now();
        let outcome = battle.step_fixed_30hz(tick, &commands, &mut damage)?;
        times[i] = begin.elapsed().as_nanos();
        if outcome.exhausted {
            return Err(format!("damage reservation exhausted at tick {tick}"));
        }
        removed += outcome.removed;
        let state = battle.snapshot();
        if state.squad.rebuilt > prev.rebuilt {
            if state.squad.rebuilt - prev.rebuilt > 4 {
                return Err("terrain refresh budget exceeded".into());
            }
            dirty_ns = dirty_ns.max(times[i]);
        }
        if state.squad.planned > prev.planned {
            plan_ns = plan_ns.max(times[i]);
        }
        if state.tick != tick {
            return Err(format!("snapshot tick {} expected {tick}", state.tick));
        }
        let p = state.units[0].body.position;
        moved |= p[0] != start[0] || p[2] != start[2];
        if state
            .units
            .iter()
            .any(|u| !u.body.position.into_iter().all(f64::is_finite))
        {
            return Err(format!("invalid position at tick {tick}"));
        }
        if tick == CHECKPOINT {
            if removed == 0 {
                return Err("save checkpoint lacks destruction".into());
            }
            let encoded = journal.encode(&battle, &damage, 0)?;
            if save.is_empty() {
                let mut bad = encoded.clone();
                bad[10] ^= 1;
                if Journal::decode(&bad, 0).is_ok() || Journal::decode(&encoded, 1).is_ok() {
                    return Err("invalid save accepted".into());
                }
                *save = encoded;
            } else if encoded != *save {
                return Err(format!("save differs for {workers} workers pass {pass}"));
            }
            if let Some(loaded) = &restored {
                loaded.verify(&battle, &damage)?;
            }
        }
        let digest = battle.state_hash(&damage);
        if workers == 1 && pass == 1 {
            *reference = digest;
        } else if *reference != digest {
            return Err(format!(
                "battle drift workers={workers} pass={pass} tick={tick} expected={reference:016x} actual={digest:016x}"
            ));
        }
    }
    let end = battle.snapshot();
    let losses = end.units[9..].iter().filter(|u| u.destroyed).count();
    let (fired, hits, cuts) = (end.fired, end.hits, end.cuts);
    if !moved || fired == 0 || hits == 0 || losses == 0 || cuts == 0 || removed != cuts as usize {
        return Err(format!(
            "incomplete battle workers={workers} pass={pass} moved={moved} fired={fired} hits={hits} losses={losses} cuts={cuts} removed={removed}"
        ));
    }
    let world = damage.storage();
    if world.state_hash() == initial || world.state_hash() != world.recompute_hash() {
        return Err(format!(
            "battle grid mismatch workers={workers} pass={pass}"
        ));
    }
    if dirty_ns == 0 || plan_ns == 0 || end.squad.planned < 3 {
        return Err(format!("missing navigation activity {:?}", end.squad));
    }
    let (loose, frozen, woken) = battle.loose_counts();
    let poses = end.ragdolls.iter().flatten().count();
    if poses == 0 || loose + frozen == 0 {
        return Err("missing fallen infantry or battle objects".into());
    }
    eprintln!(
        "objects workers={workers} pass={pass} rigs={poses} active={loose} frozen={frozen} wakes={woken} render_points={}",
        battle.fog(0).remains.len()
    );
    let terrain = battle.navigation().terrain_digest();
    let published = battle.navigation().occupancy_hash();
    if battle.navigation().pending() != 0 {
        return Err("navigation did not settle".into());
    }
    drop(battle);
    // A separate gun starts from the original pose on this
    // snapshot. Keep the vehicle probe outside the timed exercise digest.
    let mut probe = Battle::rehearsal(map, &damage, Arc::clone(assets));
    let cmd = voxel_shared::protocol::TickCommand {
        tick: 121,
        cmd: voxel_sim::battle::Order::Attack {
            mask: 1 << 8,
            target: 17,
        },
    };
    if probe.navigation().terrain_digest() != terrain {
        return Err("height or cover differs from full rebuild".into());
    }
    if probe.navigation().occupancy_hash() != published {
        return Err("incremental occupancy differs from full map rebuild".into());
    }
    let hit = probe.step_fixed_30hz(121, &[cmd], &mut damage)?;
    let target = probe.snapshot().units[17];
    if probe.snapshot().hits != 1
        || hit.marked == 0
        || !(target.crew || target.engine || target.destroyed)
    {
        return Err(format!(
            "armour trial failed: {:?} hits={} target={:?}",
            hit,
            probe.snapshot().hits,
            target
        ));
    }
    eprintln!(
        "armour workers={workers} pass={pass} engine={} crew={} destroyed={} marks={}",
        target.engine, target.crew, target.destroyed, hit.marked
    );
    let mut result = if pass == 1 {
        formation::exercise(&mut probe, &mut damage, 122)?
    } else {
        cover::exercise(&mut probe, &mut damage, 122)?
    };
    if pass == 1 {
        result.push(' ');
        result.push_str(&detour(&mut probe, &mut damage)?);
    } else {
        result.push(' ');
        result.push_str(&cover::warning(&mut probe, &mut damage)?);
    }
    if pass == 1 {
        let first = probe.snapshot().tick + 1;
        drop(probe);
        let mut live = Battle::new(map, &damage, Arc::clone(assets));
        result.push(' ');
        let logistics =
            voxel_sim::battle::logistics::verify_logistics(map, damage.storage(), live.snapshot())?;
        let groups = voxel_sim::battle::reserve::verify_groups(
            map,
            damage.storage(),
            live.snapshot().units,
        )?;
        let fog = voxel_sim::battle::fog::verify_fog(map.pool())?;
        let fire = voxel_sim::destruction::fire::verify(map.pool(), assets)?;
        let freeze = voxel_sim::collapse::verify_freeze(map.pool())?;
        result.push_str(&format!(
            "logistics={logistics:016x} groups={groups:016x} fog={fog:016x} fire={fire:016x} freeze={freeze:016x} "
        ));
        result.push_str(&objectives::exercise(live.snapshot())?);
        result.push(' ');
        result.push_str(&reserve::exercise(live.snapshot())?);
        result.push(' ');
        result.push_str(&armour::exercise(
            live.snapshot(),
            assets,
            map,
            damage.storage(),
        )?);
        result.push(' ');
        result.push_str(&evac::exercise(live.snapshot(), map, damage.storage())?);
        result.push(' ');
        result.push_str(&engagement::exercise(&mut live, &mut damage, first)?);
        let first = live.snapshot().tick + 1;
        drop(live);
        let mut b = Battle::staged(map, &damage, Arc::clone(assets)).combined_arms(false);
        result.push(' ');
        result.push_str(&mixed::play(&mut b, &mut damage, first, false, workers)?);
        let first = b.snapshot().tick + 1;
        drop(b);
        result.push(' ');
        result.push_str(&collapse::workshop(map, &mut damage, first)?);
        let stores = voxel_sim::battle::damage::verify_stores(map.pool())?;
        let indoor = voxel_sim::movement::indoor::verify_indoor(map.pool())?;
        let depot = voxel_sim::battle::damage::verify_depot(
            map,
            &mut damage,
            first + collapse::WORKSHOP_STEPS,
        )?;
        result.push_str(&format!(
            " stores={stores:016x} indoor={indoor:016x} depot={depot:016x}"
        ));
        result.push_str(&format!(
            " {} {} masks={:016x}",
            rigid::exercise(map, assets)?,
            load::exercise(map, assets)?,
            voxel_sim::battle::damage::verify_masks(map.pool())?
        ));
    } else {
        let first = probe.snapshot().tick + 1;
        drop(probe);
        let mut staged = Battle::staged(map, &damage, Arc::clone(assets));
        result.push(' ');
        result.push_str(&support::exercise(&mut staged, &mut damage, first)?);
        let first = staged.snapshot().tick + 1;
        drop(staged);
        let mut b = Battle::staged(map, &damage, Arc::clone(assets)).combined_arms(true);
        result.push(' ');
        result.push_str(&mixed::play(&mut b, &mut damage, first, true, workers)?);
        let first = b.snapshot().tick + 2;
        drop(b);
        let mut b = Battle::staged(map, &damage, Arc::clone(assets)).approach(damage.storage());
        result.push(' ');
        result.push_str(&mixed::approach(&mut b, &mut damage, first)?);
        let first = b.snapshot().tick + 1;
        drop(b);
        result.push(' ');
        result.push_str(&collapse::exercise(map, &mut damage, first)?);
    }
    result.push_str(&format!(
        " occupancy={published:016x} terrain={terrain:016x} save_bytes={} checkpoint={CHECKPOINT}",
        save.len()
    ));
    let reference = trials[pass - 1].get_or_insert_with(|| result.clone());
    if *reference != result {
        return Err(format!(
            "SP trial drift workers={workers}: {reference} vs {result}"
        ));
    }
    eprintln!(
        "squad workers={workers} pass={pass} build_us={build} planned={} rebuilt={} refresh_tick_ns={dirty_ns} plan_tick_ns={plan_ns} {result}",
        end.squad.planned, end.squad.rebuilt
    );
    times.sort_unstable();
    let median = times[TICKS / 2 - 1].midpoint(times[TICKS / 2]);
    println!(
        "workers={workers} pass={pass} ticks={TICKS} fired={fired} hits={hits} cuts={cuts} losses={losses} median_ns={median} max_ns={} hash={:016x}",
        times[TICKS - 1],
        baseline[TICKS - 1]
    );
    Ok(())
}

fn run() -> Result<(), String> {
    let raw: Vec<_> = env::args_os().skip(1).collect();
    let (args, mods) = mods::split(&raw)?;
    let [root, file] = args else {
        return Err("usage: battle_check <assets> <training.vmap> [--mod <name>]...".into());
    };
    let assets = Arc::new(load_set(Path::new(root), &mods)?);
    let bytes = fs::read(file).map_err(|e| e.to_string())?;
    let mut baseline = [0u64; TICKS];
    let mut trials = [None, None];
    let mut save = Vec::new();
    for workers in [1, 6, 8] {
        let map = Map::decode(&bytes, &assets, workers)?;
        let image = BrickMap::build(&map)?;
        let copy = BrickMap {
            entries: image.entries.clone(),
            dense: image.dense.clone(),
            stats: BrickStats {
                empty: image.stats.empty,
                uniform: image.stats.uniform,
                dense: image.stats.dense,
                slots: image.stats.slots,
            },
        };
        replay(
            &mut save,
            &map,
            copy,
            &assets,
            1,
            &mut baseline,
            &mut trials,
        )?;
        replay(
            &mut save,
            &map,
            image,
            &assets,
            2,
            &mut baseline,
            &mut trials,
        )?;
        if map.encode()? != bytes {
            return Err("source editor map changed".into());
        }
    }
    println!(
        "battle_replays=6 ticks={TICKS} hash={:016x}",
        baseline[TICKS - 1]
    );
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("battle_check: {e}");
            ExitCode::FAILURE
        }
    }
}
