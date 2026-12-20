//! Run commands from a clean start on a shared simulation pool, with no frame pacing.
//! Store every tick, but keep hash scans, validation and I/O out of the step timer.
#[path = "replay_diff/trace.rs"]
mod trace;
use std::{
    env,
    error::Error,
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufWriter, Write},
    path::Path,
    time::Instant,
};
use voxel_sim::{
    damage::corridor::Order,
    integrated::{Metrics, Scenario, TickCommand, Workers},
    recon::Mode,
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const QUOTA: usize = 2;
const USAGE: &str = "usage: joint <new-dir> <11|29|47> <50|100> <workers> <300|5400> <reference|staggered> [input-trace.csv]\n       joint diagnose <expected.csv> <actual.csv> <new-dir>";

fn fingerprint(data: impl Hash) -> String {
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    format!("{:016x}", h.finish())
}
fn inputs(data: &str, meta: &[String; 6], length: usize) -> Result<(Vec<Order>, trace::Run)> {
    let (fields, run) = trace::parse(data, length)?;
    eprintln!("source_workers={}", run.workers);
    if fields != meta.each_ref().map(String::as_str) {
        return Err("incompatible build, map, rules, seed, population or reconnaissance".into());
    }
    let commands = run
        .samples
        .iter()
        .map(|s| {
            [
                Order::Idle,
                Order::Breach,
                Order::Widen,
                Order::SealMain,
                Order::SealBoth,
                Order::Reopen,
            ]
            .into_iter()
            .find(|o| o.code() == s.command)
            .ok_or_else(|| format!("unknown command {}", s.command).into())
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((commands, run))
}

struct Row {
    cmd: TickCommand,
    digests: [u64; 3],
    step_ns: u128,
    hash_ns: u128,
    m: Metrics,
    consistent: bool,
}
fn csv(dir: &Path, name: &str) -> Result<BufWriter<File>> {
    Ok(BufWriter::new(File::create_new(dir.join(name))?))
}

#[path = "joint/diagnose.rs"]
mod diagnose;
fn metadata(
    sim: &Scenario,
    seed: u32,
    people: usize,
    mode: Mode,
    profile: &str,
) -> Result<[String; 6]> {
    Ok([
        fingerprint(fs::read(env::current_exe()?)?),
        format!("{:016x}", sim.terrain().hash()),
        fingerprint(("C-corridor-v1", QUOTA, mode, 30u32)),
        seed.to_string(),
        people.to_string(),
        profile.to_owned(),
    ])
}
fn run(args: &[String]) -> Result<()> {
    if let [flag, left, right, out] = args
        && flag == "diagnose"
    {
        return diagnose::diagnose(left, right, out);
    }
    let [dir, seed, population, n, length, profile, source @ ..] = args else {
        return Err(USAGE.into());
    };
    let seed = seed.parse::<u32>()?;
    let people = population.parse::<usize>()?;
    let workers = n.parse::<usize>()?;
    let length = length.parse::<usize>()?;
    if !matches!(seed, 11 | 29 | 47) || !matches!(length, 300 | 5400) || source.len() > 1 {
        return Err(USAGE.into());
    }
    let mode = match profile.as_str() {
        "reference" => Mode::Reference,
        "staggered" => Mode::Staggered,
        _ => return Err(USAGE.into()),
    };
    let pool = Workers::new(workers)?;
    let make = || Scenario::new(seed, people, pool.clone(), QUOTA, mode);
    let mut sim = make()?;
    let meta = metadata(&sim, seed, people, mode, profile)?;
    let (orders, source_run) = if let Some(src) = source.first() {
        let (cmds, expected) = inputs(&fs::read_to_string(src)?, &meta, length)?;
        (cmds, Some(expected))
    } else {
        ((1..=length as u32).map(Order::scheduled).collect(), None)
    };
    let path = Path::new(dir);
    fs::create_dir(path)?;
    let mut rows = Vec::with_capacity(length);
    if length == 5400 {
        for tick in 1..=900 {
            sim.step_fixed_30hz(TickCommand {
                tick,
                order: Order::scheduled(tick),
            })?;
        }
        drop(sim);
        sim = make()?;
    }
    for (i, order) in orders.into_iter().enumerate() {
        let cmd = TickCommand {
            tick: i as u32 + 1,
            order,
        };
        let start = Instant::now();
        let m = sim.step_fixed_30hz(cmd)?;
        let step_ns = start.elapsed().as_nanos();
        let hashing = Instant::now();
        let digests = sim.digests();
        let hash_ns = hashing.elapsed().as_nanos();
        let consistent = (m.changes == 0 && m.nav.latency == 0 || sim.consistent())
            && m.nav.rebuilt <= QUOTA
            && m.nav.latency <= 12
            && m.recon.near_gap <= 3
            && m.recon.far_gap <= 15;
        rows.push(Row {
            cmd,
            digests,
            step_ns,
            hash_ns,
            m,
            consistent,
        });
    }
    let divergence = source_run.as_ref().and_then(|expected| {
        rows.iter()
            .zip(&expected.samples)
            .find_map(|(row, record)| {
                let [w, n, r] = row.digests;
                (record.world != w || record.nav_recon != Some((n, r))).then_some(row.cmd.tick)
            })
    });
    let valid = divergence.is_none()
        && sim.audit()
        && rows.iter().all(|r| r.consistent)
        && rows.last().is_some_and(|r| r.m.nav.pending == 0);
    let mut trace = csv(path, "trace.csv")?;
    writeln!(
        trace,
        "m0-trace-v1,{},{workers}\ntick,command,world,nav,recon",
        meta.join(",")
    )?;
    let mut timing = csv(path, "timings.csv")?;
    writeln!(
        timing,
        "tick,command,step_ns,hash_ns,removed,pages,columns,rebuilt,pending,latency,moved,blocked,rejected,candidates,updates,rays,transitions,near_gap,far_gap,consistent"
    )?;
    for r in &rows {
        let [world, nav, recon] = r.digests;
        let (tick, code) = (r.cmd.tick, r.cmd.order.code());
        writeln!(trace, "{tick},{code},{world:016x},{nav:016x},{recon:016x}")?;
        let m = &r.m;
        let (a, b) = (&m.nav, &m.recon);
        writeln!(
            timing,
            "{tick},{code},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            r.step_ns,
            r.hash_ns,
            m.removed,
            m.pages,
            m.changes,
            a.rebuilt,
            a.pending,
            a.latency,
            a.moved,
            a.blocked,
            a.rejected,
            b.candidates,
            b.updates,
            b.rays,
            b.changes,
            b.near_gap,
            b.far_gap,
            r.consistent
        )?;
    }
    trace.flush()?;
    timing.flush()?;
    let mut steps = rows.iter().map(|r| r.step_ns).collect::<Vec<_>>();
    steps.sort_unstable();
    let p99 = steps[(length * 99).div_ceil(100) - 1];
    let max = steps[length - 1];
    let total = steps.iter().sum::<u128>();
    let over = steps.iter().filter(|&&t| t >= 16_000_000).count();
    let mut summary = csv(path, "summary.csv")?;
    writeln!(
        summary,
        "seed,population,workers,profile,ticks,total_ns,p99_ns,max_ns,at_least_16ms,valid"
    )?;
    writeln!(
        summary,
        "{seed},{people},{workers},{profile},{length},{total},{p99},{max},{over},{valid}"
    )?;
    summary.flush()?;
    println!(
        "seed={seed} people={people} workers={workers} profile={profile} ticks={length} p99_ns={p99} max_ns={max} valid={valid}"
    );
    if let Some(tick) = divergence {
        return Err(format!("source replay mismatch at tick {tick}").into());
    }
    if !valid {
        return Err("consistency check failed, inspect timings.csv".into());
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&env::args().skip(1).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_commands_are_not_regenerated() {
        let fields = [
            "build",
            "0000000000000001",
            "0000000000000002",
            "11",
            "50",
            "reference",
        ]
        .map(str::to_owned);
        let data = format!(
            "m0-trace-v1,{},1\ntick,command,world,nav,recon\n1,seal-all,0000000000000000,0000000000000000,0000000000000000\n",
            fields.join(",")
        );
        assert_eq!(inputs(&data, &fields, 1).unwrap().0, [Order::SealBoth]);
        for bad in ["build", "reference", "seal-all"] {
            assert!(inputs(&data.replace(bad, "invalid"), &fields, 1).is_err());
        }
    }
}
