//! M0-00 compatibility. Commands must match the fixed m0.rs script exactly.
use super::{LENGTH, Result, Run, STRIDE, Sample};
use voxel_sim::fixture::{BRICK_BYTES, TickCommand, World};

const INJECT: u64 = 271;

fn script(seed: u64, map: u64, input: Option<&str>) -> Result<Vec<TickCommand>> {
    let mut lines = input.map(str::lines);
    if let Some(rows) = &mut lines {
        let header = format!("m0-fixture-v1,30hz,64x4096,{seed},{map:016x}");
        if rows.next() != Some(header.as_str()) {
            return Err("incompatible m0 fixture version, rules, seed or map".into());
        }
    }
    let mut commands = Vec::with_capacity(LENGTH);
    for tick in 1..=LENGTH as u64 {
        let addr = (tick as usize % 64) * BRICK_BYTES + ((tick * 17 + seed) as usize % BRICK_BYTES);
        let value = ((tick + seed) % 127) as u8 + 128;
        if let Some(rows) = &mut lines
            && rows.next() != Some(format!("{tick},{addr},{value}").as_str())
        {
            return Err(format!("missing or invalid m0 command at tick {tick}").into());
        }
        commands.push(TickCommand {
            tick,
            edit: Some((addr, value)),
        });
    }
    if lines.and_then(|mut rows| rows.next()).is_some() {
        return Err("extra m0 commands".into());
    }
    Ok(commands)
}

fn replay(seed: u64, workers: usize, fault: &str, commands: &[TickCommand]) -> Result<Run> {
    // Keep the production fixture's parallel 30-tick dirty refresh. A separate
    // serial diagnostic copy supplies intervening hashes without flushing it.
    let mut world = World::new(seed, workers)?;
    let mut diagnostic = World::new(seed, 1)?;
    let mut samples = Vec::with_capacity(commands.len());
    for mut cmd in commands.iter().copied() {
        if cmd.tick == INJECT && fault == "command" {
            cmd.edit = Some((0, 254));
        }
        let (addr, material) = cmd.edit.ok_or("fixture requires edits")?;
        let brick = addr / BRICK_BYTES;
        world.step_fixed_30hz(cmd)?;
        diagnostic.step_fixed_30hz(cmd)?;
        if cmd.tick == INJECT && fault == "dirty" {
            world.inject_missed_dirty(brick)?;
            diagnostic.inject_missed_dirty(brick)?;
            if world.stale_brick() != Some(brick) {
                return Err("dirty injection failed".into());
            }
        }
        let hash = diagnostic.state_hash();
        let checkpoint = cmd.tick % STRIDE as u64 == 0;
        samples.push(Sample {
            command: format!("brick{brick}@{addr}:{material}"),
            world: if checkpoint { world.state_hash() } else { hash },
            nav_recon: None,
        });
    }
    if world.full_hash() != world.state_hash() || diagnostic.full_hash() != diagnostic.state_hash()
    {
        return Err("end-of-fixture full recomputation differs from cache".into());
    }
    Ok(Run { workers, samples })
}

pub(super) fn pair(
    seed: u64,
    workers: usize,
    fault: &str,
    input: Option<&str>,
) -> Result<(Run, Run)> {
    if ![11, 29, 47].contains(&seed)
        || !(1..=12).contains(&workers)
        || !matches!(fault, "clean" | "dirty" | "command")
    {
        return Err(
            "expected planned seed (11, 29, 47), 1..=12 workers and clean|dirty|command".into(),
        );
    }
    let map = World::new(seed, 1)?.full_hash();
    let commands = script(seed, map, input)?;
    Ok((
        replay(seed, 1, "clean", &commands)?,
        replay(seed, workers, fault, &commands)?,
    ))
}
