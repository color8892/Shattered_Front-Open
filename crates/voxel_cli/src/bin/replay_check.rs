//! M1-09. Store deterministic inputs and every tick's digest, so a reset
//! between two checkpoints cannot conceal a transient divergence.
#[path = "common/mods.rs"]
mod mods;
#[path = "replay_check/ron.rs"]
mod ron;

use ron::Tape;
use std::{
    env,
    fs::File,
    io::{Read, Write},
    path::Path,
    process::ExitCode,
};
use voxel_shared::{TICK_HZ, protocol::TickCommand};
use voxel_sim::{
    range::sample_commands,
    replay::{Identity, ReplayWorld},
    vox_loader::load_set,
};

const USAGE: &str =
    "usage: replay_check <record|verify> <assets> <map.vmap> <recording.ron> [--mod <name>]...";
const TICKS: usize = 120;
const SEED: u64 = 0x4d31_2d30_3900_0001;

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|r| r.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{} too large", path.display()));
    }
    Ok(bytes)
}

fn validate(actual: Identity, expected: Identity) -> Result<(), String> {
    for (name, found, want) in [
        (
            "palette_rules_hash",
            actual.palette_rules_hash,
            expected.palette_rules_hash,
        ),
        ("map_hash", actual.map_hash, expected.map_hash),
    ] {
        if found != want {
            return Err(format!(
                "incompatible {name}: loaded={found:016x} recorded={want:016x}"
            ));
        }
    }
    Ok(())
}

fn mismatch(
    tick: u64,
    expected: u64,
    actual: u64,
    commands: &[TickCommand],
    (terrain, workshops, chunks): (usize, usize, usize),
) -> String {
    let interval = u64::from(TICK_HZ);
    let window = tick.saturating_sub(interval)..=tick.saturating_add(interval);
    let mut error = format!(
        "tick_index={tick} expected={expected:016x} actual={actual:016x} \
         terrain_tiles={terrain} workshops={workshops} inspection_chunks={chunks} \
         command_window={window:?}"
    );
    for c in commands.iter().filter(|c| window.contains(&c.tick)) {
        error.push_str(&format!("\n  tick={} {:?}", c.tick, c.cmd));
    }
    error
}

// The trace is allocated before stepping. No formatting or I/O in a passing tick.
fn run(
    world: &mut ReplayWorld,
    commands: &[TickCommand],
    trace: &mut [u64],
    verify: bool,
) -> Result<(), String> {
    let mut next = 0;
    let mut dirty_steps = 0;
    for (i, slot) in trace.iter_mut().enumerate() {
        let tick = i as u64 + 1;
        let begin = next;
        while next < commands.len() && commands[next].tick == tick {
            next += 1;
        }
        let snapshot = world.step_fixed_30hz(tick, &commands[begin..next])?;
        dirty_steps += usize::from(snapshot.dirty);
        let actual = world.state_hash();
        if verify && *slot != actual {
            return Err(mismatch(tick, *slot, actual, commands, world.counts()));
        }
        *slot = actual;
    }
    if next != commands.len() {
        return Err("unconsumed or out-of-order commands".into());
    }
    let cached = world.state_hash();
    let full = world.state_hash_full()?;
    if cached != full {
        return Err(format!(
            "stale cache: {}",
            mismatch(trace.len() as u64, cached, full, commands, world.counts())
        ));
    }
    println!(
        "ticks={} commands={next} dirty_steps={dirty_steps} final={full:016x} full_match=true",
        trace.len()
    );
    Ok(())
}

fn execute() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (positional, mods) = mods::split(&args)?;
    let [mode, root, map, recording] = positional else {
        return Err(USAGE.into());
    };
    if mode != "record" && mode != "verify" {
        return Err(USAGE.into());
    }
    let path = Path::new(recording);
    let assets = load_set(Path::new(root), &mods)?;
    let terrain = read(Path::new(map), 256 * 1024 * 1024)?;
    let load = |workers, seed| ReplayWorld::load(&assets, &terrain, workers, seed);
    if mode == "record" {
        let mut world = load(8, SEED)?;
        let mut tape = Tape {
            identity: world.identity(),
            seed: SEED,
            commands: sample_commands().to_vec(),
            hashes: vec![0; TICKS],
        };
        run(&mut world, &tape.commands, &mut tape.hashes, false)?;
        let text = tape.encode();
        if Tape::decode(&text)? != tape {
            return Err("recording round trip failed".into());
        }
        File::create_new(path)
            .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        println!(
            "mode=record workers=8 map_hash={:016x} palette_rules_hash={:016x} sim_seed={SEED:016x}",
            tape.identity.map_hash, tape.identity.palette_rules_hash
        );
    } else {
        let bytes = read(path, 8 * 1024 * 1024)?;
        let mut tape =
            Tape::decode(std::str::from_utf8(&bytes).map_err(|_| "invalid replay UTF-8")?)?;
        for workers in [1, 6, 8] {
            let mut world = load(workers, tape.seed)?;
            validate(world.identity(), tape.identity)?;
            let (tiles, workshops, chunks) = world.counts();
            println!(
                "mode=verify workers={workers} terrain_tiles={tiles} workshops={workshops} inspection_chunks={chunks}"
            );
            run(&mut world, &tape.commands, &mut tape.hashes, true)
                .map_err(|e| format!("workers={workers} {e}"))?;
            let interval = TICK_HZ as usize;
            for tick in (interval..=tape.hashes.len()).step_by(interval) {
                println!(
                    "workers={workers} tick_index={tick} state_hash={:016x} match=true",
                    tape.hashes[tick - 1]
                );
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match execute() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("replay_check: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_sim::map::Map;

    #[test]
    fn replay_accepts_only_complete_mod_pairs_after_old_arguments() {
        use std::ffi::OsString;
        for mode in ["record", "verify"] {
            let old = [mode, "assets", "map.vmap", "tape.ron"].map(OsString::from);
            let (unchanged, empty) = mods::split(&old).unwrap();
            assert_eq!(unchanged, old.as_slice());
            assert!(empty.is_empty());
            let mut all = old.to_vec();
            all.extend(["--mod", "one", "--mod", "two"].map(OsString::from));
            let (paths, mods) = mods::split(&all).unwrap();
            assert_eq!(paths, old.as_slice());
            assert_eq!(mods, ["one", "two"]);
        }
        for flags in [
            vec!["--mod"],
            vec!["--mod", ""],
            vec!["--mod", "--mod"],
            vec!["--mod", "one", "extra", "two"],
        ] {
            assert!(
                mods::split(&flags.into_iter().map(OsString::from).collect::<Vec<_>>()).is_err()
            );
        }
    }

    #[test]
    fn header_mismatch_fails_before_playback() {
        let current = Identity {
            map_hash: 11,
            palette_rules_hash: 9,
        };
        assert!(
            validate(
                current,
                Identity {
                    map_hash: 12,
                    ..current
                }
            )
            .unwrap_err()
            .contains("map_hash")
        );
        assert!(
            validate(
                current,
                Identity {
                    palette_rules_hash: 12,
                    ..current
                }
            )
            .unwrap_err()
            .contains("palette_rules_hash")
        );
    }

    #[test]
    fn transient_mismatch_reports_first_tick_neighbors_and_geometry() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = load_set(&root, &[]).unwrap();
        let terrain = Map::new(&assets, 1).unwrap().encode().unwrap();
        let mut trace = [0; TICKS];
        let fresh = |n| ReplayWorld::load(&assets, &terrain, n, SEED).unwrap();
        let commands = sample_commands();
        run(&mut fresh(1), &commands, &mut trace, false).unwrap();
        run(&mut fresh(8), &commands, &mut trace, true).unwrap();
        trace[39] ^= 1;
        trace[59] ^= 1;
        let error = run(&mut fresh(6), &commands, &mut trace, true).unwrap_err();
        assert!(error.contains("tick_index=40") && error.contains("terrain_tiles=0"));
        assert!(error.contains("tick=10 TurnTurret(-3)") && error.contains("tick=70 CenterTurret"));
        assert!(!error.contains("tick=100 Reset"));
    }
}
