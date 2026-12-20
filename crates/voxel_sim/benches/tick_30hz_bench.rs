//! Short M1 time gate. The legacy synthetic pool sweep is opt-in with --synthetic.
use std::{
    env,
    error::Error,
    hint::black_box,
    path::Path,
    time::{Duration, Instant},
};
use voxel_sim::{
    probe::Probe,
    range::{World, sample_commands},
    vox_loader::load_set,
};

const TICKS: usize = 120;
const PASSES: usize = 31;
const WARMUP: usize = 3;
const LIMIT: Duration = Duration::from_millis(16);

fn main() -> Result<(), Box<dyn Error>> {
    if env::args().any(|s| s == "--synthetic") {
        return synthetic();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = load_set(&root, &[])?;
    let commands = sample_commands();
    let mut expected = None;
    let mut elapsed = Vec::with_capacity(PASSES);
    let mut times = Vec::with_capacity(PASSES * TICKS);
    for round in 0..WARMUP + PASSES {
        let mut world = World::new(&assets, 8)?;
        let mut next = 0;
        let begin = Instant::now();
        for tick in 1..=TICKS as u64 {
            let start = Instant::now();
            let first = next;
            while next < commands.len() && commands[next].tick == tick {
                next += 1;
            }
            black_box(world.step_fixed_30hz(tick, &commands[first..next])?);
            black_box(world.state_hash());
            let duration = start.elapsed();
            if round >= WARMUP {
                times.push(duration);
            }
        }
        let duration = begin.elapsed();
        if round >= WARMUP {
            elapsed.push(duration);
        }
        let full = world.state_hash_full();
        if next != commands.len()
            || full != world.state_hash()
            || full != *expected.get_or_insert(full)
        {
            return Err("tick benchmark state mismatch".into());
        }
    }
    elapsed.sort_unstable();
    times.sort_unstable();
    let worst = times[times.len() - 1];
    println!(
        "m1_tick_v1 workers=8 passes={PASSES} ticks_per_pass={TICKS} median_pass_ns={} p99_tick_ns={} max_tick_ns={} limit_ns={}",
        elapsed[PASSES / 2].as_nanos(),
        times[(times.len() * 99).div_ceil(100) - 1].as_nanos(),
        worst.as_nanos(),
        LIMIT.as_nanos()
    );
    if worst > LIMIT {
        return Err("M1 tick exceeded 16 ms".into());
    }
    Ok(())
}

fn synthetic() -> Result<(), Box<dyn Error>> {
    let mut reference = None;
    println!("synthetic,workers,ticks,total_ms,p99_us,state");
    for workers in [1, 2, 4, 6, 8, 12] {
        let mut probe = Probe::new(workers)?;
        for t in 0..90 {
            probe.step(t);
        }
        let mut times = Vec::with_capacity(5400);
        let start = Instant::now();
        for t in 90..5490 {
            let tick = Instant::now();
            probe.step(t);
            times.push(tick.elapsed());
        }
        let elapsed = start.elapsed();
        let state = probe.state();
        assert_eq!(*reference.get_or_insert(state), state);
        times.sort_unstable();
        println!(
            "probe,{workers},5400,{:.3},{},{state:016x}",
            elapsed.as_secs_f64() * 1000.0,
            times[5345].as_micros()
        );
    }
    Ok(())
}
