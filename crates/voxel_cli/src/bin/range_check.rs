//! Short M1-02 replay. Worker counts apply to chunk construction, not CPU affinity.
use std::{env, path::Path, process::ExitCode, time::Instant};
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    range::{World, sample_commands},
    vox_loader::{AssetSet, load_set},
};

const TICKS: usize = 120;
const INTERVAL: usize = 30;
type Trace = [u64; TICKS];

fn replay(
    assets: &AssetSet,
    workers: usize,
    commands: &[TickCommand],
    baseline: Option<&Trace>,
) -> Result<Trace, String> {
    let setup = Instant::now();
    let mut world = World::new(assets, workers)
        .map_err(|e| format!("workers={workers} tick=0 setup failed: {e}"))?;
    let setup_us = setup.elapsed().as_micros();
    let mut trace = [0; TICKS];
    let mut next = 0;
    let start = Instant::now();
    for (index, hash) in trace.iter_mut().enumerate() {
        let tick = (index + 1) as u64;
        let first = next;
        while next < commands.len() && commands[next].tick == tick {
            next += 1;
        }
        let snapshot = world
            .step_fixed_30hz(tick, &commands[first..next])
            .map_err(|e| format!("workers={workers} tick={tick} step failed: {e}"))?;
        if snapshot.tick != tick {
            return Err(format!("workers={workers} tick={tick} wrong snapshot tick"));
        }
        *hash = world.state_hash();
        // Compare even intermediate ticks so a later reset cannot mask a divergence.
        if let Some(expected) = baseline.map(|reference| reference[index])
            && *hash != expected
        {
            return Err(format!(
                "workers={workers} tick={tick} baseline={expected:016x} actual={hash:016x}"
            ));
        }
        if (index + 1).is_multiple_of(INTERVAL) {
            let full = world.state_hash_full();
            if *hash != full {
                return Err(format!(
                    "workers={workers} tick={tick} cached={hash:016x} full={full:016x}"
                ));
            }
        }
    }
    let replay_us = start.elapsed().as_micros();
    if let Some(unused) = commands.get(next) {
        return Err(format!(
            "workers={workers} tick={} unconsumed command",
            unused.tick
        ));
    }
    for tick in (INTERVAL..=TICKS).step_by(INTERVAL) {
        let hash = trace[tick - 1];
        println!("workers={workers} tick={tick} state_hash={hash:016x} full_match=true");
    }
    let chunks = world.chunks().len();
    println!(
        "workers={workers} ticks={TICKS} commands={next} chunks={chunks} \
         setup_us={setup_us} replay_with_checks_us={replay_us} ok=true"
    );
    Ok(trace)
}

fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let (Some(root), None) = (args.next(), args.next()) else {
        return Err("usage: range_check <assets-directory>".into());
    };
    let assets = load_set(Path::new(&root), &[])?;
    let commands = sample_commands();
    let baseline = replay(&assets, 1, &commands, None)?;
    for workers in [6, 8] {
        replay(&assets, workers, &commands, Some(&baseline))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("range_check: {error}");
            ExitCode::FAILURE
        }
    }
}
