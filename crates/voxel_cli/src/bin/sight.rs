//! sight <new-dir> <11|29|47> <50|100> <workers> <300|5400> <reference|oracle|staggered> <A|B>
//! sight --compare <reference-or-oracle-dir> <staggered-dir>
//! Measures only Recon::step (including dispatch and ordered merge). No frame pacing.
//! Oracle tabulates 24 poses for each reachable map state before playback.
//! Its timings are deliberately blank. The short 300-tick run skips warm-up.
#[path = "sight/oracle.rs"]
mod oracle;
#[path = "urban/profile.rs"]
mod profile;
#[path = "sight/report.rs"]
mod report;
#[path = "sight/scene.rs"]
mod scene;
use profile::{Costs, Profile};

use std::{
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};
use voxel_sim::{
    damage::{LiveInput, Sandbox},
    recon::{Mode, Recon, Soldier, Stats},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
struct Config {
    root: PathBuf,
    seed: u32,
    population: usize,
    workers: usize,
    ticks: u64,
    mode: Mode,
    oracle: bool,
    city: bool,
}
impl Config {
    fn writer(&self, name: &str) -> Result<BufWriter<File>> {
        Ok(BufWriter::new(File::create_new(self.root.join(name))?))
    }
    fn warmup(&self) -> u64 {
        if self.ticks == 5400 { 900 } else { 0 }
    }
}

struct Row {
    tick: u64,
    event: &'static str,
    version: u64,
    removed: u32,
    stats: Stats,
    ns: u128,
    costs: Costs,
    hash: Option<u64>,
    observation_hash: u64,
}

fn run(
    cfg: &Config,
    world: &mut Sandbox,
    bounds: &scene::Bounds,
    truth: Option<&oracle::Oracle>,
    warming: bool,
) -> Result<()> {
    let mut units = vec![Soldier::new(0, 0, [0; 3], [1, 0]); cfg.population * 2];
    scene::pose(&mut units, cfg.city, cfg.seed, 1);
    let mut recon = Recon::new(cfg.mode, &units)?;
    let mut first = report::pairs(&units);
    let mut version = 0;
    let ticks = if warming { cfg.warmup() } else { cfg.ticks };
    let offset = truth.map_or(0, |o| o.setup_ticks)
        + if warming || cfg.warmup() == 0 {
            0
        } else {
            cfg.warmup() + 1
        };
    let mut rows = Vec::with_capacity(ticks as usize);
    let profile = Profile::new(cfg.workers);
    for tick in 1..=ticks {
        scene::pose(&mut units, cfg.city, cfg.seed, tick);
        let (action, event) = scene::action(cfg.city, cfg.seed, tick);
        let removed = world.step_fixed_30hz(tick + offset, action)?;
        if event != "idle" {
            version += 1;
            if world.dirty().is_empty() || (event != "reset" && removed == 0) {
                return Err(format!("ineffective city edit at {tick}").into());
            }
        }
        let frame = truth
            .map(|o| o.frame(world, version, tick, event != "idle", &units))
            .transpose()?;
        let clear = |a, b| {
            if let Some(f) = frame {
                f.clear(world, a, b)
            } else {
                match cfg.mode {
                    Mode::Reference => world.reference_hit(a, b)[3] == 0,
                    Mode::Staggered => bounds.clear(world, a, b),
                }
            }
        };
        let start = (!cfg.oracle).then(Instant::now);
        let stats = if cfg.oracle {
            recon.step(tick, version, &units, world.pool(), &clear)?
        } else {
            recon.step_recorded(tick, version, &units, world.pool(), &clear, &profile)?
        };
        let ns = start.map_or(0, |s| s.elapsed().as_nanos());
        if stats.candidates != first.len() || stats.near_gap > 3 || stats.far_gap > 15 {
            return Err(format!("unexpected candidates or schedule at {tick}").into());
        }
        if stats.changes != 0 {
            report::track(&mut first, &recon, tick)?;
        }
        let hash = tick.is_multiple_of(30).then(|| recon.state_hash());
        rows.push(Row {
            tick,
            event,
            version,
            removed,
            stats,
            ns,
            hash,
            observation_hash: recon.observation_hash(),
            costs: if cfg.oracle {
                Costs::default()
            } else {
                profile.costs()
            },
        });
    }
    if warming {
        return Ok(());
    }
    if !cfg.oracle {
        profile.save(&cfg.root)?;
        let mut f = cfg.writer("phases.csv")?;
        writeln!(f, "tick,dispatch_ns,merge_ns,wait_ns")?;
        for r in &rows {
            let c = r.costs;
            writeln!(f, "{},{},{},{}", r.tick, c.dispatch, c.merge, c.wait)?;
        }
        f.flush()?;
    }
    report::save(cfg, &first)?;
    let mut csv = cfg.writer("ticks.csv")?;
    writeln!(csv, "{}", report::TICK_HEADER)?;
    let mut times = Vec::with_capacity(rows.len());
    let (mut near, mut far, mut rays, mut changes) = (0, 0, 0, 0);
    for row in rows {
        let s = row.stats;
        let elapsed = if cfg.oracle {
            String::new()
        } else {
            row.ns.to_string()
        };
        let hash = row.hash.map_or_else(String::new, |v| format!("{v:016x}"));
        writeln!(
            csv,
            "{},{},{},{},{},{},{},{},{},{},{},{},{hash},{:016x}",
            row.tick,
            elapsed,
            row.event,
            row.version,
            row.removed,
            s.candidates,
            s.updates,
            s.rays,
            s.changes,
            s.near_gap,
            s.far_gap,
            s.max_gap,
            row.observation_hash
        )?;
        near = near.max(s.near_gap);
        far = far.max(s.far_gap);
        rays += s.rays;
        changes += s.changes;
        times.push(row.ns);
    }
    csv.flush()?;
    times.sort_unstable();
    let percentile = |p: usize| times[(p * times.len()).div_ceil(100) - 1];
    let map = if cfg.city { "B" } else { "A" };
    let mode = if cfg.oracle {
        "oracle"
    } else if cfg.mode == Mode::Reference {
        "reference"
    } else {
        "staggered"
    };
    let exceed = times.iter().filter(|&&n| n > 3_000_000).count();
    let mut summary = cfg.writer("summary.csv")?;
    let header = "map,seed,population,ticks,mode,workers,warmup,p50_ns,p95_ns,p99_ns,max_ns,over_3ms,max_near_gap,max_far_gap,total_rays,changes";
    let timing = if cfg.oracle {
        ",,,,".to_string()
    } else {
        format!(
            "{},{},{},{},{exceed}",
            percentile(50),
            percentile(95),
            percentile(99),
            percentile(100)
        )
    };
    let data = format!(
        "{map},{},{},{ticks},{mode},{},{},{timing},{near},{far},{rays},{changes}",
        cfg.seed,
        cfg.population,
        cfg.workers,
        cfg.warmup()
    );
    writeln!(summary, "{header}\n{data}")?;
    summary.flush()?;
    println!("{header}\n{data}");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [flag, reference, staggered] = args.as_slice()
        && flag == "--compare"
    {
        return report::compare(Path::new(reference), Path::new(staggered));
    }
    let [root, seed, n, workers, ticks, mode, map] = args.as_slice() else {
        return Err("sight <new-dir> <seed> <population> <workers> <ticks> <reference|oracle|staggered> <A|B>".into());
    };
    let cfg = Config {
        root: PathBuf::from(root),
        seed: seed.parse()?,
        population: n.parse()?,
        workers: workers.parse()?,
        ticks: ticks.parse()?,
        oracle: mode == "oracle",
        mode: match mode.as_str() {
            "reference" | "oracle" => Mode::Reference,
            "staggered" => Mode::Staggered,
            _ => return Err("reference, oracle or staggered".into()),
        },
        city: match map.as_str() {
            "A" => false,
            "B" => true,
            _ => return Err("map A or B".into()),
        },
    };
    if !matches!(cfg.seed, 11 | 29 | 47)
        || !matches!(cfg.population, 50 | 100)
        || !(1..=12).contains(&cfg.workers)
        || !matches!(cfg.ticks, 300 | 5400)
    {
        return Err(
            "expected seed 11/29/47, 50/100 per side, 1..12 workers and 300/5400 ticks".into(),
        );
    }
    fs::create_dir(&cfg.root)?;
    let mut world = Sandbox::new(cfg.seed, cfg.workers, cfg.city)?;
    let bounds = scene::Bounds::scan(&world, cfg.city);
    let truth = cfg
        .oracle
        .then(|| oracle::Oracle::build(&mut world, &cfg))
        .transpose()?;
    if cfg.warmup() > 0 {
        run(&cfg, &mut world, &bounds, truth.as_ref(), true)?;
        world.step_fixed_30hz(
            truth.as_ref().map_or(0, |o| o.setup_ticks) + cfg.warmup() + 1,
            LiveInput::Reset,
        )?;
    }
    run(&cfg, &mut world, &bounds, truth.as_ref(), false)
}
