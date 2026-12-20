use super::{Config, Result};
use std::{fs, io::Write, path::Path};
use voxel_sim::recon::{Recon, Soldier};

#[derive(Default)]
pub struct First {
    observer: u32,
    target: u32,
    near: bool,
    tick: u64,
    lost_early: bool,
}

pub fn pairs(units: &[Soldier]) -> Vec<First> {
    let mut rows = Vec::with_capacity(units.len() * units.len() / 2);
    for a in units {
        for b in units {
            if a.team != b.team {
                // Patrols stay on one side of the 100 m threshold throughout this script.
                let dx = a.feet[0] - b.feet[0];
                let dz = a.feet[2] - b.feet[2];
                let near = a.engaged || b.engaged || dx * dx + dz * dz <= 800 * 800;
                rows.push(First {
                    observer: a.id,
                    target: b.id,
                    near,
                    ..Default::default()
                });
            }
        }
    }
    rows
}

/// Run only outside the measured section at state changes. Ignore later sightings.
pub fn track(rows: &mut [First], r: &Recon, tick: u64) -> Result<()> {
    for row in rows {
        if row.tick != 0 && (row.lost_early || tick > row.tick + 15) {
            continue;
        }
        let c = r
            .contact(row.observer, row.target)
            .ok_or("missing observer pair")?;
        if row.tick == 0 {
            row.tick = c.confirmed_at.unwrap_or(0);
        } else if c.confirmed_at != Some(row.tick) {
            row.lost_early = true;
        }
    }
    Ok(())
}

const HEADER: &str = "observer,target,urgent,first_confirmed,held_15";

pub fn save(cfg: &Config, rows: &[First]) -> Result<()> {
    let mut f = cfg.writer("first.csv")?;
    writeln!(f, "{HEADER}")?;
    for row in rows {
        let held = row.tick > 0 && !row.lost_early && cfg.ticks >= row.tick + 15;
        writeln!(
            f,
            "{},{},{},{},{}",
            row.observer, row.target, row.near, row.tick, held
        )?;
    }
    f.flush()?;
    Ok(())
}

pub(super) const TICK_HEADER: &str = "tick,ns,event,terrain_version,removed,candidates,updates,rays,changes,near_gap,far_gap,max_gap,hash_30,observation_hash";

fn tick_record<'a>(
    line: Option<&'a str>,
    tick: u64,
    event: &str,
    version: u64,
) -> Result<(u32, &'a str)> {
    let cells: [&str; 14] = line
        .ok_or_else(|| format!("missing tick {tick}"))?
        .split(',')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| format!("invalid tick record at {tick}"))?;
    let removed = cells[4].parse::<u32>()?;
    let hash = cells[13];
    if cells[0].parse::<u64>()? != tick
        || cells[2] != event
        || cells[3].parse::<u64>()? != version
        || (removed != 0) != matches!(event, "breach" | "second_breach")
        || hash.len() != 16
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(
            format!("invalid event, version, removal or observation at tick {tick}").into(),
        );
    }
    Ok((removed, hash))
}

fn compare_ticks(left: &str, right: &str, ticks: u64, city: bool, seed: u32) -> Result<()> {
    let (mut a, mut b) = (left.lines(), right.lines());
    if a.next() != Some(TICK_HEADER) || b.next() != Some(TICK_HEADER) {
        return Err("invalid ticks.csv header".into());
    }
    let mut version = 0u64;
    for tick in 1..=ticks {
        let event = super::scene::action(city, seed, tick).1;
        version += u64::from(event != "idle");
        let x = tick_record(a.next(), tick, event, version)?;
        let y = tick_record(b.next(), tick, event, version)?;
        if x != y {
            return Err(format!(
                "tick {tick} ({event}, terrain {version}): removed/hash {x:?} vs {y:?}"
            )
            .into());
        }
    }
    if a.next().is_some() || b.next().is_some() {
        return Err("extra ticks.csv rows".into());
    }
    Ok(())
}

fn confirmation(row: &[&str], ticks: u64) -> Result<(u64, bool)> {
    let first = row[3].parse::<u64>()?;
    let held = row[4].parse::<bool>()?;
    if first > ticks || (held && (first == 0 || ticks - first < 15)) {
        return Err("impossible first confirmation or 15-tick window".into());
    }
    Ok((first, held))
}

fn metadata(dir: &Path, mode: &str) -> Result<Vec<String>> {
    let summary = fs::read_to_string(dir.join("summary.csv"))?;
    let fields: Vec<_> = summary
        .lines()
        .nth(1)
        .ok_or("missing summary")?
        .split(',')
        .collect();
    if fields.len() < 6 || (fields[4] != mode && !(mode == "reference" && fields[4] == "oracle")) {
        return Err("mode mismatch".into());
    }
    Ok(fields[..4].iter().map(|s| s.to_string()).collect())
}

pub fn compare(reference: &Path, staggered: &Path) -> Result<()> {
    let meta = metadata(reference, "reference")?;
    if meta != metadata(staggered, "staggered")? {
        return Err("different map, seed, roster or tick count".into());
    }
    let people: usize = meta[2].parse()?;
    if !matches!(people, 50 | 100) {
        return Err("unexpected population".into());
    }
    let ticks = meta[3].parse::<u64>()?;
    if !matches!(ticks, 300 | 5400) || !matches!(meta[0].as_str(), "A" | "B") {
        return Err("invalid map or tick count".into());
    }
    compare_ticks(
        &fs::read_to_string(reference.join("ticks.csv"))?,
        &fs::read_to_string(staggered.join("ticks.csv"))?,
        ticks,
        meta[0] == "B",
        meta[1].parse()?,
    )?;
    let a = fs::read_to_string(reference.join("first.csv"))?;
    let b = fs::read_to_string(staggered.join("first.csv"))?;
    for text in [&a, &b] {
        if text.lines().next() != Some(HEADER) || text.lines().count() != 2 * people * people + 1 {
            return Err("incorrect first.csv header or row count".into());
        }
    }
    let mut missed = 0;
    let mut extra = 0;
    let mut differences = [Vec::new(), Vec::new()];
    for (index, (left, right)) in a.lines().skip(1).zip(b.lines().skip(1)).enumerate() {
        let x: Vec<_> = left.split(',').collect();
        let y: Vec<_> = right.split(',').collect();
        let observer = index / people;
        let target = index % people + if observer < people { people } else { 0 };
        if x.len() != 5
            || y.len() != 5
            || x[..3] != y[..3]
            || x[0].parse::<usize>()? != observer
            || x[1].parse::<usize>()? != target
        {
            return Err("unordered or mismatched pair".into());
        }
        let urgent = x[2].parse::<bool>()?;
        let (first, held) = confirmation(&x, ticks)?;
        let (test, _) = confirmation(&y, ticks)?;
        if first == 0 && test != 0 {
            extra += 1;
        }
        if held {
            if test == 0 {
                missed += 1;
            } else {
                differences[usize::from(!urgent)].push(first.abs_diff(test));
            }
        }
    }
    let mut failed = missed > 0 || extra > 0;
    for (times, limit) in differences.iter_mut().zip([3, 15]) {
        times.sort_unstable();
        if times.is_empty() {
            failed = true;
            println!("limit={limit} no eligible confirmations");
            continue;
        }
        let p99 = times[(times.len() * 99).div_ceil(100) - 1];
        println!(
            "limit={limit} matched={} p99_abs_ticks={p99} max_abs_ticks={}",
            times.len(),
            times[times.len() - 1]
        );
        failed |= p99 > limit;
    }
    println!("missed_held_15={missed} unexpected_first={extra}");
    if failed {
        return Err("first confirmation mismatch".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    #[test]
    fn checks_late_reseals_and_rejects_truncated_or_duplicate_records() {
        let mut csv = format!("{TICK_HEADER}\n");
        let mut version = 0u64;
        for tick in 1..=600 {
            let event = crate::scene::action(true, 11, tick).1;
            version += u64::from(event != "idle");
            let removed = if matches!(event, "breach" | "second_breach") {
                40
            } else {
                0
            };
            writeln!(
                csv,
                "{tick},,{event},{version},{removed},5000,5000,15000,0,1,1,1,,{tick:016x}"
            )
            .unwrap();
        }
        compare_ticks(&csv, &csv, 600, true, 11).unwrap();
        for (from, to) in [
            ("541,,reset,6", "542,,reset,6"),
            ("541,,reset,6", "541,,idle,6"),
            ("541,,reset,6", "541,,reset,5"),
            ("391,,second_breach,5,40", "391,,second_breach,5,41"),
            ("000000000000021d", "000000000000021e"),
            ("000000000000021d", "000000000000021g"),
        ] {
            let altered = csv.replacen(from, to, 1);
            assert!(
                compare_ticks(&csv, &altered, 600, true, 11).is_err(),
                "{from}"
            );
        }
        let short = csv.lines().take(600).collect::<Vec<_>>().join("\n");
        assert!(compare_ticks(&short, &short, 600, true, 11).is_err());
        assert!(compare_ticks(&csv, &csv, 599, true, 11).is_err());
    }

    #[test]
    fn held_needs_a_real_confirmation_and_fifteen_full_ticks() {
        for (first, valid) in [("0", false), ("285", true), ("286", false), ("301", false)] {
            assert_eq!(
                confirmation(&["1", "2", "true", first, "true"], 300).is_ok(),
                valid
            );
        }
    }
}
