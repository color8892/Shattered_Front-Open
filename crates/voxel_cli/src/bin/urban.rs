//! Headless M0-07/08. Record every measured step, with I/O after the run.
#[path = "urban/profile.rs"]
mod profile;
use profile::{Costs, Profile};
use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
    time::Instant,
};
use voxel_sim::urban::Workload;
use voxel_sim::{
    telemetry::Stage,
    urban::{Metrics, TickCommand, UrbanScenario},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "usage: urban <new-dir> <11|29|47> <50|100> <1..12> <5400|81000|108000> [no-damage|no-nav|no-recon]";

/// Publish the same dirty pages and stable actor order as the graphical
/// bridge. A headless consumer can drain all pages immediately.
struct Mail {
    bytes: Vec<u8>,
    actors: [Vec<(usize, usize, usize)>; 2],
}
impl Mail {
    fn new(scene: &UrbanScenario) -> Self {
        let actors = scene.actors().collect::<Vec<_>>();
        Self {
            bytes: scene.scene().bytes().to_vec(),
            actors: [actors.clone(), actors],
        }
    }
    fn publish(&mut self, scene: &UrbanScenario) {
        for &id in scene.dirty() {
            let r = id * 4096..(id + 1) * 4096;
            self.bytes[r.clone()].copy_from_slice(&scene.scene().bytes()[r]);
        }
        self.actors.swap(0, 1);
        for (a, b) in self.actors[1].iter_mut().zip(scene.actors()) {
            *a = b;
        }
        std::hint::black_box(&self.actors);
    }
}
struct Row {
    tick: u32,
    elapsed: u64,
    damage: u64,
    ai: u64,
    nav: u64,
    recon: u64,
    cost: Costs,
    snapshot: u64,
    dirty: usize,
    m: Metrics,
}

fn csv(dir: &Path, name: &str) -> Result<BufWriter<File>> {
    Ok(BufWriter::new(File::create_new(dir.join(name))?))
}

fn save(root: &Path, rows: &[Row], hashes: &[[u64; 3]]) -> Result<()> {
    let mut checkpoints = csv(root, "checkpoints.csv")?;
    writeln!(checkpoints, "tick,world,nav,recon")?;
    for (i, [w, n, r]) in hashes.iter().enumerate() {
        writeln!(checkpoints, "{},{w:016x},{n:016x},{r:016x}", (i + 1) * 30)?;
    }
    checkpoints.flush()?;
    let mut ticks = csv(root, "timings.csv")?;
    let mut worst = csv(root, "worst.csv")?;
    let header = "tick,step_ns,damage_ns,ai_ns,nav_ns,recon_ns,dispatch_ns,merge_ns,snapshot_ns,removed,dirty,pending,latency,moved,blocked,candidates,updates,rays,near_gap,far_gap,wait_ns,changes,confirmed";
    writeln!(ticks, "{header}")?;
    writeln!(worst, "{header}")?;
    let peak = rows
        .iter()
        .max_by_key(|r| r.elapsed)
        .ok_or("no measurements")?
        .tick;
    for r in rows {
        let m = &r.m;
        let (a, b) = (&m.nav, &m.recon);
        let line = format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            r.tick,
            r.elapsed,
            r.damage,
            r.ai,
            r.nav,
            r.recon,
            r.cost.dispatch,
            r.cost.merge,
            r.snapshot,
            m.removed,
            r.dirty,
            a.pending,
            a.latency,
            a.moved,
            a.blocked,
            b.candidates,
            b.updates,
            b.rays,
            b.near_gap,
            b.far_gap,
            r.cost.wait,
            b.changes,
            b.confirmed
        );
        writeln!(ticks, "{line}")?;
        if peak.abs_diff(r.tick) <= 30 {
            writeln!(worst, "{line}")?;
        }
    }
    ticks.flush()?;
    worst.flush()?;
    let mut rounds = csv(root, "rounds.csv")?;
    writeln!(
        rounds,
        "round,shots,removed,dirty,first_confirmation,peak_confirmed,final_pending,restore_ns"
    )?;
    for (i, b) in rows.chunks(5400).enumerate() {
        let first = b
            .iter()
            .find(|r| r.m.recon.confirmed > 0)
            .map_or(0, |r| r.tick);
        writeln!(
            rounds,
            "{},{},{},{},{},{},{},{}",
            i + 1,
            b.iter().map(|r| r.m.shots).sum::<usize>(),
            b.iter().map(|r| u64::from(r.m.removed)).sum::<u64>(),
            b.iter().map(|r| r.dirty).sum::<usize>(),
            first,
            b.iter().map(|r| r.m.recon.confirmed).max().unwrap_or(0),
            b[b.len() - 1].m.nav.pending,
            if i == 0 { 0 } else { b[0].damage }
        )?;
    }
    rounds.flush()?;
    Ok(())
}

fn run(args: &[String]) -> Result<()> {
    let [dir, seed, people, n, count, flags @ ..] = args else {
        return Err(USAGE.into());
    };
    let seed = seed.parse::<u32>()?;
    let people = people.parse::<usize>()?;
    let workers = n.parse::<usize>()?;
    let ticks = count.parse::<u32>()?;
    if !matches!(ticks, 5400 | 81000 | 108000) || (ticks > 5400 && seed != 29) {
        return Err(USAGE.into());
    }
    let root = Path::new(dir);
    let workload = match flags {
        [] => Workload::Full,
        [s] if s == "no-damage" => Workload::NoDamage,
        [s] if s == "no-nav" => Workload::NoNavigation,
        [s] if s == "no-recon" => Workload::NoRecon,
        _ => return Err(USAGE.into()),
    };
    let mut sim = UrbanScenario::with_workload(seed, people, workers, workload)?;
    fs::create_dir(root)?;
    let mut mail = Mail::new(&sim);
    for tick in 1..=900 {
        sim.step_fixed_30hz(TickCommand { tick })?;
        mail.publish(&sim);
    }
    sim.reset()?;
    let mut rows = Vec::with_capacity(ticks as usize);
    let mut hashes = Vec::with_capacity(ticks as usize / 30);
    let profile = Profile::new(workers);
    let start_all = Instant::now();
    for tick in 1..=ticks {
        let start = profile.now();
        let m = sim.step_recorded(TickCommand { tick }, &profile)?;
        let before = profile.now();
        mail.publish(&sim);
        let end = profile.now();
        let terrain = profile.at(Stage::TerrainReady);
        let units = profile.at(Stage::UnitsReady);
        let elapsed = end - start;
        rows.push(Row {
            tick,
            elapsed,
            damage: terrain - start,
            ai: before - terrain,
            nav: units - terrain,
            recon: before - units,
            cost: profile.costs(),
            snapshot: end - before,
            dirty: sim.dirty().len(),
            m,
        });
        if tick % 30 == 0 {
            hashes.push(sim.digests());
        }
    }
    let wall = start_all.elapsed().as_nanos();
    let valid = sim.audit()
        && mail.bytes == sim.scene().bytes()
        && mail.actors[1].iter().copied().eq(sim.actors())
        && rows.chunks(5400).all(|b| {
            b.iter().map(|r| r.m.shots).sum::<usize>() == 403200
                && b[900..1800].iter().any(|r| r.m.recon.confirmed > 0)
                && [1800, 2700, 3600]
                    .into_iter()
                    .all(|i| b[i].m.nav.rebuilt > 0 && b[i].dirty > 0)
                && b[4500..].iter().all(|r| {
                    r.m.nav.moved == 0 && r.dirty == 0 && r.m.shots == 0 && r.m.nav.pending == 0
                })
                && b.iter().all(|r| {
                    r.m.nav.rebuilt <= 2
                        && r.m.nav.latency <= 12
                        && r.m.recon.near_gap <= 3
                        && r.m.recon.far_gap <= 15
                })
        });
    profile.save(root)?;
    save(root, &rows, &hashes)?;
    let mut times = rows.iter().map(|r| r.elapsed).collect::<Vec<_>>();
    times.sort_unstable();
    let total = times.iter().sum::<u64>();
    let p99 = times[(times.len() * 99).div_ceil(100) - 1];
    let max = times[times.len() - 1];
    let mut f = csv(root, "summary.csv")?;
    writeln!(
        f,
        "seed,population,workers,ticks,total_ns,p99_ns,max_ns,valid"
    )?;
    writeln!(
        f,
        "{seed},{people},{workers},{ticks},{total},{p99},{max},{valid}"
    )?;
    f.flush()?;
    fs::write(root.join("elapsed_ns.txt"), format!("{wall}\n"))?;
    println!(
        "seed={seed} people={people} workers={workers} ticks={ticks} total_ns={total} p99_ns={p99} max_ns={max} valid={valid}"
    );
    if workload != Workload::Full {
        fs::write(root.join("diagnostic-only.txt"), format!("{workload:?}"))?;
        return Ok(());
    }
    if !valid {
        return Err("urban validation failed".into());
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&env::args().skip(1).collect::<Vec<_>>())
}
