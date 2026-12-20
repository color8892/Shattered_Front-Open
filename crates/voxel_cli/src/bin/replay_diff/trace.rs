//! Shared v1 trace reader for replay and comparison.
use super::Result;
#[derive(PartialEq, Eq)]
pub(super) struct Sample {
    pub(super) command: String,
    pub(super) world: u64,
    // The legacy 64-brick fixture has neither navigation nor reconnaissance.
    pub(super) nav_recon: Option<(u64, u64)>,
}

pub(super) struct Run {
    pub(super) workers: usize,
    pub(super) samples: Vec<Sample>,
}

fn digest(s: &str) -> Result<u64> {
    if s.len() != 16 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("invalid 16-digit hash {s:?}").into());
    }
    Ok(u64::from_str_radix(s, 16)?)
}

fn token(s: &str) -> Result<&str> {
    if s.is_empty()
        || s.chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '"')
    {
        return Err(format!("invalid token {s:?}").into());
    }
    Ok(s)
}

fn columns<const N: usize>(line: &str) -> Result<[&str; N]> {
    let mut values = line.split(',');
    let fields = std::array::from_fn(|_| values.next().unwrap_or_default());
    if fields.contains(&"") || values.next().is_some() {
        return Err(format!("expected {N} non-empty fields").into());
    }
    Ok(fields)
}

pub(super) fn parse(data: &str, length: usize) -> Result<([&str; 6], Run)> {
    let mut lines = data.lines();
    let [version, build, map, rules, seed, population, recon, workers] =
        columns(lines.next().ok_or("missing trace header")?)?;
    if version != "m0-trace-v1" {
        return Err("incompatible trace format or version".into());
    };
    token(build)?;
    digest(map)?;
    digest(rules)?;
    seed.parse::<u64>()?;
    token(recon)?;
    let workers = workers.parse::<usize>()?;
    if !matches!(population, "50" | "100") || workers == 0 {
        return Err("invalid population or workers".into());
    }
    if lines.next() != Some("tick,command,world,nav,recon") {
        return Err("invalid trace columns".into());
    }
    let mut samples = Vec::with_capacity(length);
    for (i, line) in lines.enumerate() {
        let tick = i + 1;
        let [id, command, world, nav, recon] =
            columns(line).map_err(|err| format!("tick {tick}: {err}"))?;
        if tick > length || id.parse::<usize>()? != tick {
            return Err(format!("expected tick {tick} within 1..={length}, found {id}").into());
        }
        samples.push(Sample {
            command: token(command)?.to_owned(),
            world: digest(world)?,
            nav_recon: Some((digest(nav)?, digest(recon)?)),
        });
    }
    if samples.len() != length {
        return Err(format!("expected {length} ticks, received {}", samples.len()).into());
    }
    Ok((
        [build, map, rules, seed, population, recon],
        Run { workers, samples },
    ))
}
