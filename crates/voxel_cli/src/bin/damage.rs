//! CPU M0-02 isolated damage measurement. No graphics dependency.
use std::{
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    path::PathBuf,
    time::Instant,
};
use voxel_sim::damage::{Battle, Load, ResultRow, TickCommand};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
struct Run {
    world: Battle,
    rows: Vec<(u64, ResultRow, usize)>,
    elapsed: u128,
}
fn run(seed: u32, load: Load, workers: usize, reference: bool) -> Result<Run> {
    let mut w = Battle::new(seed, workers, reference)?;
    w.warmup(load)?;
    let mut rows = Vec::with_capacity(5400);
    let start = Instant::now();
    for tick in 1..=5400 {
        let clock = Instant::now();
        let result = w.step_fixed_30hz(TickCommand { tick, load })?;
        rows.push((clock.elapsed().as_nanos() as u64, result, w.dirty().len()));
    }
    let elapsed = start.elapsed().as_micros();
    if !w.valid_masks() {
        return Err("stale occupancy".into());
    }
    Ok(Run {
        world: w,
        rows,
        elapsed,
    })
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("new directory")?);
    let seed: u32 = args.next().ok_or("seed")?.parse()?;
    let counts: Vec<usize> = args
        .map(|a| a.parse())
        .collect::<std::result::Result<_, _>>()?;
    if counts.is_empty() || counts.iter().any(|&n| !(1..=12).contains(&n)) {
        return Err("workers 1-12 required".into());
    }
    fs::create_dir(&root)?;
    let mut summary = BufWriter::new(File::create_new(root.join("summary.csv"))?);
    writeln!(
        summary,
        "seed,load,workers,total_us,p50_ns,p95_ns,p99_ns,max_ns,events,removed,max_dirty,blast_p99_ns,blast_max_ns,blast_over_5ms"
    )?;
    let mut failed = false;
    for load in [Load::Normal, Load::Dense, Load::Spike] {
        let reference = run(seed, load, 1, true)?;
        for &n in &counts {
            let test = run(seed, load, n, false)?;
            let mut out = BufWriter::new(File::create_new(root.join(format!("{load:?}-{n}.csv")))?);
            writeln!(out, "tick,ns,ray_signature,events,removed,dirty")?;
            let mut blasts = Vec::new();
            let mut ns = Vec::with_capacity(5400);
            let (mut events, mut removed, mut max_dirty) = (0, 0, 0);
            for (i, &(time, r, dirty)) in test.rows.iter().enumerate() {
                let other = reference.rows[i];
                if r != other.1 || dirty != other.2 {
                    return Err(format!("divergence {load:?} worker {n} tick {}", i + 1).into());
                }
                let count = r.removed.iter().sum::<u32>();
                if r.events != 0 {
                    if count == 0 {
                        return Err("empty impact batch".into());
                    }
                    blasts.push(time);
                }
                events += r.events;
                removed += count;
                max_dirty = max_dirty.max(dirty);
                writeln!(
                    out,
                    "{},{time},{:016x},{},{count},{dirty}",
                    i + 1,
                    r.hits,
                    r.events
                )?;
                ns.push(time);
            }
            out.flush()?;
            if test.world.scene().bytes() != reference.world.scene().bytes() {
                return Err("voxel mismatch".into());
            }
            let (_, period, per_batch) = load.params();
            if blasts.len() != 5400 / period as usize || events != per_batch * blasts.len() {
                return Err("missing events".into());
            }
            blasts.sort_unstable();
            let blast_p99 = blasts[(blasts.len() * 99).div_ceil(100) - 1];
            let blast_max = blasts[blasts.len() - 1];
            let slow = blasts.iter().filter(|&&t| t > 5_000_000).count();
            ns.sort_unstable();
            println!(
                "{load:?} w={n} p99={}us max={}us events={events} removed={removed}",
                ns[5345] / 1000,
                ns[5399] / 1000
            );
            writeln!(
                summary,
                "{seed},{load:?},{n},{},{},{},{},{},{events},{removed},{max_dirty},{blast_p99},{blast_max},{slow}",
                test.elapsed, ns[2699], ns[5129], ns[5345], ns[5399]
            )?;
            summary.flush()?;
            failed |= ns[5345] > 5_000_000 || ns[5399] >= 16_000_000;
        }
    }
    if failed {
        return Err("budget exceeded, inspect summary".into());
    }
    Ok(())
}
