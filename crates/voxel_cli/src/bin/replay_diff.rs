//! M0-06 diagnostic CLI. Compare unquoted, UTF-8 traces, one record per tick:
//! m0-trace-v1,build,map_hash,rules_hash,sim_seed,population,recon_profile,workers
//! tick,command,world,nav,recon
//! Hashes are 16 hex digits. Command codes include all ordered arguments, or a
//! non-empty no-op. Producer digests alone do not certify full simulation state.
#[path = "replay_diff/fixture.rs"]
mod fixture;
#[cfg(test)]
#[path = "replay_diff/tests.rs"]
mod tests;

use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LENGTH: usize = 5400;
const STRIDE: usize = 30;
const USAGE: &str = "usage: replay_diff compare|compare-short <reference.csv> <candidate.csv> <new-diff.csv>
       replay_diff fixture <11|29|47> <workers> <clean|command|dirty> <new-diff.csv> [m0-commands.csv]";

#[path = "replay_diff/trace.rs"]
mod trace;
use trace::{Run, Sample, parse};
fn load_pair(left: &str, right: &str, length: usize) -> Result<(Run, Run)> {
    let (a, baseline) = parse(left, length)?;
    let (b, candidate) = parse(right, length)?;
    let fields = [
        "build",
        "map_hash",
        "rules_hash",
        "sim_seed",
        "population",
        "recon_profile",
    ];
    for (i, field) in fields.iter().enumerate() {
        if a[i] != b[i] {
            return Err(format!("incompatible {field}: {} vs {}", a[i], b[i]).into());
        }
    }
    Ok((baseline, candidate))
}

#[derive(Debug, PartialEq, Eq)]
struct Difference {
    tick: usize,
    checkpoint: Option<usize>,
}

fn compare(a: &[Sample], b: &[Sample]) -> Option<Difference> {
    let checkpoint = (STRIDE..=a.len()).step_by(STRIDE).find(|&t| {
        let (x, y) = (&a[t - 1], &b[t - 1]);
        (x.world, x.nav_recon) != (y.world, y.nav_recon)
    });
    // Check each interval, including ones with matching endpoints. A mismatch
    // can be transient or command-only, so binary search is not sound.
    let i = (0..checkpoint.unwrap_or(a.len())).find(|&i| a[i] != b[i])?;
    Some(Difference {
        tick: i + 1,
        checkpoint,
    })
}

fn report(mut out: impl Write, a: &Run, b: &Run, diff: &Difference) -> Result<()> {
    writeln!(
        out,
        "first_tick,first_checkpoint,tick,expected_workers,actual_workers,expected_command,actual_command,expected_world,actual_world,expected_nav,actual_nav,expected_recon,actual_recon"
    )?;
    let first = diff.tick.saturating_sub(STRIDE).max(1);
    let last = (diff.tick + STRIDE).min(a.samples.len());
    let checkpoint = diff.checkpoint.map(|c| c.to_string()).unwrap_or_default();
    for tick in first..=last {
        let (x, y) = (&a.samples[tick - 1], &b.samples[tick - 1]);
        write!(
            out,
            "{},{checkpoint},{tick},{},{},{},{},{:016x},{:016x}",
            diff.tick, a.workers, b.workers, x.command, y.command, x.world, y.world
        )?;
        match (x.nav_recon, y.nav_recon) {
            (Some((nx, rx)), Some((ny, ry))) => {
                writeln!(out, ",{nx:016x},{ny:016x},{rx:016x},{ry:016x}")?
            }
            _ => writeln!(out, ",,,,")?,
        }
    }
    out.flush()?;
    Ok(())
}

fn run(args: &[String]) -> Result<ExitCode> {
    let (a, b, path) = match args {
        [mode, left, right, output] if mode == "compare" || mode == "compare-short" => {
            let length = if mode == "compare" { LENGTH } else { 300 };
            let (a, b) = load_pair(
                &fs::read_to_string(left)?,
                &fs::read_to_string(right)?,
                length,
            )?;
            (a, b, output)
        }
        [mode, seed, workers, fault, output, input @ ..]
            if mode == "fixture" && input.len() <= 1 =>
        {
            let data = input.first().map(fs::read_to_string).transpose()?;
            let (a, b) = fixture::pair(seed.parse()?, workers.parse()?, fault, data.as_deref())?;
            (a, b, output)
        }
        _ => return Err(USAGE.into()),
    };
    println!(
        "mode={} workers={}/{} ticks={} checkpoints={}",
        args[0],
        a.workers,
        b.workers,
        a.samples.len(),
        a.samples.len() / STRIDE
    );
    if let Some(diff) = compare(&a.samples, &b.samples) {
        report(BufWriter::new(File::create_new(path)?), &a, &b, &diff)?;
        let checkpoint = diff
            .checkpoint
            .map(|c| c.to_string())
            .unwrap_or_else(|| "none".to_owned());
        println!(
            "first_tick={} first_checkpoint={checkpoint} report={path}",
            diff.tick
        );
        return Ok(ExitCode::FAILURE);
    }
    println!("matched supplied records");
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run(&env::args().skip(1).collect::<Vec<_>>()).unwrap_or_else(|err| {
        eprintln!("replay_diff: {err}");
        ExitCode::from(2)
    })
}
