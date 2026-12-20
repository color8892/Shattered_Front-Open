//! M0-00 headless clock, fixture replay, fault isolation and measurement.
use std::{
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use voxel_sim::fixture::{BRICK_BYTES, TickCommand, World};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LENGTH: usize = 5400;
const INJECT: u64 = 271;
const RULES: &str = "m0-fixture-v1,30hz,64x4096";
fn commands(seed: u64, idle: bool) -> Vec<TickCommand> {
    (1..=LENGTH as u64)
        .map(|tick| {
            let addr =
                ((tick as usize % 64) * BRICK_BYTES) + ((tick * 17 + seed) as usize % BRICK_BYTES);
            TickCommand {
                tick,
                edit: (!idle).then_some((addr, ((tick + seed) % 127) as u8 + 128)),
            }
        })
        .collect()
}
fn write_replay(path: &Path, seed: u64, map: u64, cmds: &[TickCommand]) -> Result<()> {
    let mut out = BufWriter::new(File::create_new(path)?);
    writeln!(out, "{RULES},{seed},{map:016x}")?;
    for c in cmds {
        let (addr, v) = c.edit.ok_or("expected edit")?;
        writeln!(out, "{},{addr},{v}", c.tick)?;
    }
    out.flush()?;
    Ok(())
}
fn parse(data: &str, seed: u64, map: u64) -> Result<Vec<TickCommand>> {
    let mut lines = data.lines();
    if lines.next() != Some(format!("{RULES},{seed},{map:016x}").as_str()) {
        return Err("incompatible replay".into());
    }
    let mut cmds = Vec::with_capacity(LENGTH);
    for row in lines {
        let mut cols = row.split(',');
        let tick = cols.next().ok_or("tick")?.parse()?;
        let addr = cols.next().ok_or("address")?.parse()?;
        let value = cols.next().ok_or("value")?.parse()?;
        if cols.next().is_some() || tick != cmds.len() as u64 + 1 || addr >= 64 * BRICK_BYTES {
            return Err("bad command".into());
        }
        cmds.push(TickCommand {
            tick,
            edit: Some((addr, value)),
        });
    }
    if cmds.len() != LENGTH {
        return Err("truncated replay".into());
    }
    Ok(cmds)
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Normal,
    ClockOnly,
    Delay,
    Dirty,
    Command,
}
struct Run {
    samples: Vec<(u64, u64)>,
    checkpoints: Vec<u64>,
    full: u64,
    total: u128,
    outer: Vec<u64>,
}
fn run(seed: u64, n: usize, cmds: &[TickCommand], mode: Mode) -> Result<Run> {
    let mut w = World::new(seed, n)?;
    for &c in cmds.iter().take(900) {
        w.step_fixed_30hz(c)?;
        if c.tick % 30 == 0 {
            std::hint::black_box(w.state_hash());
        }
    }
    w.reset();
    let mut outer = Vec::with_capacity(LENGTH);
    let mut samples = Vec::with_capacity(LENGTH);
    let mut checkpoints = Vec::with_capacity(LENGTH / 30);
    let begin = Instant::now();
    for mut c in cmds.iter().copied() {
        if mode == Mode::Command && c.tick == INJECT {
            c.edit = Some((0, 254));
        }
        let monitor = Instant::now();
        let start = (mode != Mode::ClockOnly).then(Instant::now);
        w.step_fixed_30hz(c)?;
        if c.tick == INJECT {
            match mode {
                Mode::Delay => std::thread::sleep(Duration::from_millis(20)),
                Mode::Dirty => w.inject_missed_dirty(c.edit.ok_or("no edit")?.0 / BRICK_BYTES)?,
                _ => {}
            }
        }
        if c.tick % 30 == 0 {
            checkpoints.push(w.state_hash());
        }
        if let Some(t) = start {
            samples.push((c.tick, t.elapsed().as_nanos() as u64));
        }
        outer.push(monitor.elapsed().as_nanos() as u64);
    }
    let total = begin.elapsed().as_nanos();
    Ok(Run {
        samples,
        checkpoints,
        full: w.full_hash(),
        total,
        outer,
    })
}
fn percentile(ns: &[u64], p: usize) -> u64 {
    ns[(ns.len() * p).div_ceil(100) - 1]
}
fn record(root: &Path, name: &str, r: &Run) -> Result<u64> {
    if r.samples.len() != LENGTH || r.checkpoints.len() != 180 {
        return Err("incomplete sample".into());
    }
    let mut file = BufWriter::new(File::create_new(root.join(format!("{name}.csv")))?);
    writeln!(file, "run_id,tick,frame,snapshot,map_version,ns,hash")?;
    let mut sorted = Vec::with_capacity(LENGTH);
    for (i, &(tick, ns)) in r.samples.iter().enumerate() {
        if tick != i as u64 + 1 {
            return Err("misordered sample".into());
        }
        let hash = if tick % 30 == 0 {
            format!("{:016x}", r.checkpoints[i / 30])
        } else {
            String::new()
        };
        writeln!(file, "{name},{tick},NA,NA,fixture-v1,{ns},{hash}")?;
        sorted.push(ns);
    }
    file.flush()?;
    sorted.sort_unstable();
    let p99 = percentile(&sorted, 99);
    println!(
        "{name},{},{},{},{},{},{},{:016x}",
        r.total,
        percentile(&sorted, 50),
        percentile(&sorted, 95),
        p99,
        sorted[LENGTH - 1],
        sorted.iter().filter(|&&ns| ns >= 16_000_000).count(),
        r.full
    );
    Ok(p99)
}
fn diagnose(
    root: &Path,
    seed: u64,
    n: usize,
    cmds: &[TickCommand],
    mode: Mode,
) -> Result<Option<u64>> {
    let mut reference = World::new(seed, 1)?;
    let mut other = World::new(seed, n)?;
    for &cmd in cmds {
        let mut altered = cmd;
        if mode == Mode::Command && cmd.tick == INJECT {
            altered.edit = Some((0, 254))
        }
        reference.step_fixed_30hz(cmd)?;
        other.step_fixed_30hz(altered)?;
        if mode == Mode::Dirty && cmd.tick == INJECT {
            other.inject_missed_dirty(cmd.edit.ok_or("empty")?.0 / BRICK_BYTES)?
        }
        let a = reference.full_hash();
        let b = other.full_hash();
        let stale = other.stale_brick();
        let bad_cache =
            cmd.tick % 30 == 0 && (reference.state_hash() != a || other.state_hash() != b);
        if a != b || stale.is_some() || bad_cache {
            let mut file =
                BufWriter::new(File::create_new(root.join(format!("diff-{mode:?}.txt")))?);
            writeln!(
                file,
                "tick={} expected={a:016x} observed={b:016x} bricks=64 stale={stale:?} bad_cache={bad_cache} actual={altered:?}",
                cmd.tick
            )?;
            for c in cmds.iter().filter(|c| c.tick.abs_diff(cmd.tick) <= 30) {
                writeln!(file, "{c:?}")?;
            }
            file.flush()?;
            return Ok(Some(cmd.tick));
        }
    }
    Ok(None)
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("usage: m0 <new-directory> <seed>")?);
    let seed: u64 = args.next().ok_or("seed")?.parse()?;
    if ![11, 29, 47].contains(&seed) {
        return Err("use a planned seed".into());
    }
    fs::create_dir(&root)?;
    let map = World::new(seed, 1)?.full_hash();
    let path = root.join("commands.csv");
    write_replay(&path, seed, map, &commands(seed, false))?;
    let mut cmds = parse(&fs::read_to_string(path)?, seed, map)?;
    if let Some(input) = args.next() {
        let saved = parse(&fs::read_to_string(input)?, seed, map)?;
        if saved != cmds {
            return Err("recording differs from fixture".into());
        }
        cmds = saved;
    }
    fs::write(
        root.join("faults.txt"),
        format!("tick={INJECT} delay_ms=20 command=0:254 dirty=omit_edited_brick"),
    )?;
    let idle = commands(seed, true);
    println!("run,total_ns,p50_ns,p95_ns,p99_ns,max_ns,overruns,full_hash");
    let mut baseline = None;
    for (i, n) in [1, 1, 2, 4, 6, 8, 12].into_iter().enumerate() {
        let r = run(seed, n, &cmds, Mode::Normal)?;
        record(&root, &format!("seed{seed}-w{n}-{i}"), &r)?;
        let expected = baseline.get_or_insert_with(|| r.checkpoints.clone());
        if *expected != r.checkpoints || Some(&r.full) != r.checkpoints.last() {
            let _ = diagnose(&root, seed, n, &cmds, Mode::Normal)?;
            return Err(format!(
                "diverged workers={n} checkpoint={:?}",
                expected
                    .iter()
                    .zip(&r.checkpoints)
                    .position(|(a, b)| a != b)
                    .map(|j| (j + 1) * 30)
            )
            .into());
        }
        if r.samples.iter().any(|&(_, t)| t >= 16_000_000) {
            return Err("tick budget exceeded".into());
        }
        if n == 6 {
            let off = run(seed, n, &cmds, Mode::ClockOnly)?;
            if off.checkpoints != *expected || off.full != r.full {
                return Err("clock-only replay mismatch".into());
            }
            let mut logged = r.outer;
            logged.sort_unstable();
            let p99 = percentile(&logged, 99);
            let mut times = off.outer;
            times.sort_unstable();
            let base = percentile(&times, 99);
            fs::write(
                root.join("instrumentation.txt"),
                format!("clock_only_p99_ns={base} recorded_p99_ns={p99}"),
            )?;
            if p99 > base + 200_000 {
                return Err("instrumentation overhead".into());
            }
        }
    }
    let expected = baseline.ok_or("missing reference")?;
    let empty = run(seed, 1, &idle, Mode::Normal)?;
    record(&root, "idle", &empty)?;
    if empty.checkpoints.last() != Some(&empty.full)
        || empty.samples.iter().any(|s| s.1 >= 16_000_000)
    {
        return Err("idle failure".into());
    }
    for mode in [Mode::Delay, Mode::Dirty, Mode::Command] {
        let r = run(seed, 1, &cmds, mode)?;
        record(&root, &format!("injected-{mode:?}"), &r)?;
        let first = expected
            .iter()
            .zip(&r.checkpoints)
            .position(|(a, b)| a != b)
            .map(|j| (j + 1) * 30);
        let slow: Vec<_> = r
            .samples
            .iter()
            .filter(|s| s.1 >= 16_000_000)
            .map(|s| s.0)
            .collect();
        let ok = match mode {
            Mode::Delay => slow == [INJECT] && first.is_none() && r.full == expected[179],
            Mode::Dirty => slow.is_empty() && first == Some(300) && r.full == expected[179],
            Mode::Command => slow.is_empty() && first == Some(300) && r.full != expected[179],
            _ => false,
        };
        if mode != Mode::Delay && diagnose(&root, seed, 1, &cmds, mode)? != Some(INJECT) {
            return Err("diagnostic mismatch".into());
        }
        if !ok {
            return Err(format!("unexpected {mode:?} first={first:?} slow={slow:?}").into());
        }
    }
    fs::write(root.join("PASS"), "M0-00 and headless fixture only")?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rank() {
        assert_eq!(percentile(&[1, 2, 3], 50), 2);
        assert_eq!(percentile(&(1..=5400).collect::<Vec<_>>(), 99), 5346);
    }
    #[test]
    fn rejects_invalid_replay() {
        for s in [
            "other",
            "m0-fixture-v1,30hz,64x4096,11,0000000000000000\n2,0,1",
            "m0-fixture-v1,30hz,64x4096,11,0000000000000000\n1,0,1",
        ] {
            assert!(parse(s, 11, 0).is_err());
        }
    }
}
