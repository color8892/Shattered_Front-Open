//! M2-03/04/05. Short destructive replay against a pristine training map.
#[path = "common/mods.rs"]
mod mods;
use std::{
    collections::BTreeSet, env, fs, path::Path, process::ExitCode, sync::Arc, time::Instant,
};
use voxel_sim::{
    decal::{Decal, DecalKind},
    destruction::{Demolition, Outcome, fixture_commands, fixture_marks, store::Destructible},
    map::{
        AIR, BEDROCK, Map, SIDE, TILE,
        bricks::{BrickMap, BrickStats, DENSE, MASK, UNIFORM},
    },
    raycast::{Grid, Ray, Scene, Trace},
    vox_loader::{AssetSet, load_set},
};

const SPARE: usize = 4096;
const WALL_RAY: Ray = Ray {
    origin: [4080.5, 80.5, 3960.],
    direction: [0., 0., -1.],
    max_distance: 96.,
};

#[derive(PartialEq)]
struct Step {
    tick: u64,
    outcome: Outcome,
    hash: u64,
    dirty: Vec<usize>,
    updated: Vec<usize>,
}

// Cover every bottom cell, including the unedited shared floor.
fn bedrock_intact(map: &BrickMap) -> bool {
    let plane = (SIDE / TILE).pow(2) as usize;
    const AREA: usize = (TILE * TILE) as usize;
    map.entries[..plane].iter().all(|&word| {
        if word & DENSE == 0 {
            word == (UNIFORM | u32::from(BEDROCK))
        } else {
            map.dense[(word & MASK) as usize][..AREA] == [BEDROCK; AREA]
        }
    })
}

// Recount the actual changed bytes against editor lookups, outside the timed step.
// A later projectile may carve through an earlier stain, never refill a hole.
fn recount(
    map: &Map,
    assets: &AssetSet,
    world: &Destructible,
    original_slots: usize,
    steps: &[Step],
) -> Result<(usize, usize), String> {
    let written: BTreeSet<_> = steps
        .iter()
        .flat_map(|s| s.updated.iter().copied())
        .collect();
    let image = world.image();
    if image.dense.len() != original_slots + written.len() {
        return Err("private page count disagrees with update stream".into());
    }
    let row = SIDE / TILE;
    let mut removed = 0;
    let mut stained = 0;
    for id in written {
        let word = image.word(id);
        let slot = (word & MASK) as usize;
        if word & DENSE == 0 || slot < original_slots {
            return Err(format!("brick {id} has no private slot"));
        }
        let b = id as u32;
        for (i, &after) in image.dense[slot].iter().enumerate() {
            let i = i as u32;
            let x = b % row * TILE + i % TILE;
            let z = b / row % row * TILE + i / TILE % TILE;
            let y = b / (row * row) * TILE + i / (TILE * TILE);
            let before = map.voxel(x, y, z);
            if before == after {
                continue;
            }
            if !assets.material_palette.is_destructible(before)
                || after == BEDROCK
                || assets.material_palette.is_reserved(after)
            {
                return Err(format!(
                    "invalid change at {x},{y},{z}: {before} to {after}"
                ));
            }
            if after == AIR {
                removed += 1;
            } else {
                stained += 1;
            }
        }
    }
    if removed != steps.iter().map(|s| s.outcome.removed).sum::<usize>()
        || stained == 0
        || stained > steps.iter().map(|s| s.outcome.stained).sum::<usize>()
    {
        return Err(format!(
            "invalid final voxel counts removed={removed} stained={stained}"
        ));
    }
    Ok((removed, stained))
}

// The tick-22 decal-only command batch is outside the three timed blast steps.
// Check actual published slot data separately from the immutable terrain hash.
fn check_marks(sim: &mut Demolition) -> Result<Vec<Decal>, String> {
    let initial = sim.storage().state_hash();
    let mut commands = Vec::with_capacity(4);
    fixture_marks(&mut commands);
    let outcome = sim.step_fixed_30hz(22, &commands)?;
    let marks: Vec<_> = sim.decals().iter().copied().collect();
    let mut published = Vec::new();
    sim.drain_decals(|slot, mark| published.push((slot, mark)));
    let entries = marks
        .iter()
        .filter(|mark| mark.kind != DecalKind::Exit)
        .count();
    if commands.len() != 4
        || outcome.hits != 4
        || outcome.marked != marks.len()
        || outcome.culled != 0
        || outcome.removed != 0
        || outcome.stained != 0
        || outcome.exhausted
        || entries != 4
        || marks.len() <= entries
        || !marks.iter().copied().map(Some).enumerate().eq(published)
        || initial != sim.storage().state_hash()
        || !sim.storage().updated().is_empty()
        || !sim.storage().dirty().is_empty()
    {
        return Err(format!("invalid decal pass: {outcome:?} marks={marks:?}"));
    }
    for mark in &marks {
        let (layer, normal_z) = if mark.kind == DecalKind::Exit {
            (3927, -1.)
        } else {
            (3928, 1.)
        };
        if mark.shape_id != 0
            || mark.voxel[2] != layer
            || mark.normal != [0., 0., normal_z]
            || sim.storage().material(mark.voxel) == AIR
        {
            return Err(format!("invalid workshop decal owner or normal: {mark:?}"));
        }
    }
    Ok(marks)
}

fn check_removals(
    sim: &mut Demolition,
    outcome: Outcome,
    expected: &[Decal],
) -> Result<(), String> {
    let mut retired = BTreeSet::new();
    let mut valid = true;
    sim.drain_decals(|slot, mark| {
        valid &= mark.is_none() && slot < expected.len() && retired.insert(slot);
    });
    if !valid
        || retired.len() != expected.len()
        || !sim.decals().is_empty()
        || outcome.culled != expected.len()
        || outcome.marked != 0
        || expected
            .iter()
            .any(|d| sim.storage().material(d.voxel) != AIR)
    {
        return Err(format!(
            "decal removal mismatch: {outcome:?} slots={retired:?}"
        ));
    }
    Ok(())
}

struct Replay {
    marks: Vec<Decal>,
    steps: Vec<Step>,
}

fn replay(
    map: &Map,
    image: BrickMap,
    assets: &Arc<AssetSet>,
    pass: usize,
) -> Result<Replay, String> {
    let workers = map.pool().current_num_threads();
    let original_slots = image.dense.len();
    let mut sim = Demolition::new(map, image, SPARE, Arc::clone(assets), 0x3401)?;
    let before = Scene::new(sim.storage(), &[])?
        .trace(WALL_RAY)
        .ok_or("training wall missing")?;
    if before.voxel != [4080, 80, 3928]
        || !(52..=59).contains(&before.material)
        || !(52..=59).contains(&sim.storage().material([4080, 80, 3927]))
    {
        return Err(format!(
            "expected two brick layers at the workshop: {before:?}"
        ));
    }
    let marks = check_marks(&mut sim)?;
    let mut rear_z = before.voxel[2];
    let mut commands = Vec::with_capacity(2);
    let mut steps = Vec::with_capacity(3);
    let mut last_hash = sim.storage().state_hash();
    let mut fire_cuts = 0;
    let mut fire_stains = 0;
    let mut fire_dirty = 0;
    // Like Lane, keep advancing active combustion after the last command.
    for tick in 23..=120 {
        let n = match tick {
            42 => 2,
            62 | 73 => 1,
            _ => 0,
        };
        if n == 0 && !sim.structures_active() {
            continue;
        }
        commands.clear();
        fixture_commands(tick, &mut commands);
        let start = Instant::now();
        let outcome = sim.step_fixed_30hz(tick, &commands)?;
        let elapsed_ns = start.elapsed().as_nanos();
        if n == 0 {
            let world = sim.storage();
            if outcome.exhausted || outcome.applied != 0 || outcome.hits != 0 {
                return Err("unexpected idle damage".into());
            }
            last_hash = world.state_hash();
            fire_cuts += outcome.removed;
            fire_stains += outcome.stained;
            fire_dirty += world.dirty().len();
            steps.push(Step {
                tick,
                outcome,
                hash: last_hash,
                dirty: world.dirty().to_vec(),
                updated: world.updated().to_vec(),
            });
            continue;
        }
        check_removals(&mut sim, outcome, if tick == 42 { &marks } else { &[] })?;
        let world = sim.storage();
        let dirty = world.dirty();
        let updated = world.updated();
        let hash = world.state_hash();
        let ordered = |ids: &[usize]| ids.windows(2).all(|w| w[0] < w[1]);
        if commands.len() != n
            || outcome.hits != n
            || outcome.applied != n
            || outcome.exhausted
            || outcome.removed == 0
            || hash == last_hash
            || updated.is_empty()
            || !ordered(updated)
            || !ordered(dirty)
            || updated.iter().any(|id| dirty.binary_search(id).is_err())
        {
            return Err(format!(
                "invalid step workers={workers} pass={pass} tick={tick} {outcome:?}"
            ));
        }
        let rear = Scene::new(world, &[])?
            .trace(WALL_RAY)
            .ok_or("training rear wall missing")?;
        if rear.voxel != [4080, 80, 3888] {
            return Err(format!(
                "ray did not reach the rear wall at tick {tick}: {rear:?}"
            ));
        }
        rear_z = rear.voxel[2];
        println!(
            "workers={workers} pass={pass} tick={tick} step_ns={elapsed_ns} hits={} applied={} removed={} stained={} updated={} dirty={} contacts={:016x} hash={hash:016x}",
            outcome.hits,
            outcome.applied,
            outcome.removed,
            outcome.stained,
            updated.len(),
            dirty.len(),
            outcome.contacts
        );
        steps.push(Step {
            tick,
            outcome,
            hash,
            dirty: dirty.to_vec(),
            updated: updated.to_vec(),
        });
        last_hash = hash;
    }
    let world = sim.storage();
    if world.recompute_hash() != last_hash || !bedrock_intact(world.image()) {
        return Err(format!(
            "full hash or floor mismatch workers={workers} pass={pass}"
        ));
    }
    let (removed, stained) = recount(map, assets, world, original_slots, &steps)?;
    println!(
        "workers={workers} pass={pass} wall_before_z={} wall_after_z={rear_z} bedrock=intact removed_total={removed} remaining_stains={stained} fire_cuts={fire_cuts} fire_rim={fire_stains} fire_dirty={fire_dirty} full_hash={last_hash:016x}",
        before.voxel[2]
    );
    Ok(Replay { marks, steps })
}

fn run() -> Result<(), String> {
    let raw: Vec<_> = env::args_os().skip(1).collect();
    let (args, mods) = mods::split(&raw)?;
    let [root, file] = args else {
        return Err("usage: destruction_check <assets> <training.vmap> [--mod <name>]...".into());
    };
    let assets = Arc::new(load_set(Path::new(root), &mods)?);
    let bytes = fs::read(file).map_err(|e| e.to_string())?;
    let mut baseline: Option<Replay> = None;
    for workers in [1, 6, 8] {
        let map = Map::decode(&bytes, &assets, workers)?;
        let image = BrickMap::build(&map)?;
        let copy = BrickMap {
            entries: image.entries.clone(),
            dense: image.dense.clone(),
            stats: BrickStats {
                empty: image.stats.empty,
                uniform: image.stats.uniform,
                dense: image.stats.dense,
                slots: image.stats.slots,
            },
        };
        for (pass, initial) in [copy, image].into_iter().enumerate() {
            let replay = replay(&map, initial, &assets, pass + 1)?;
            if let Some(reference) = &baseline {
                if reference.marks != replay.marks || reference.steps.len() != replay.steps.len() {
                    return Err(format!("decal drift workers={workers} pass={}", pass + 1));
                }
                for (expected, step) in reference.steps.iter().zip(&replay.steps) {
                    if expected != step {
                        return Err(format!(
                            "replay drift workers={workers} pass={} tick={} expected_hash={:016x} hash={:016x}",
                            pass + 1,
                            step.tick,
                            expected.hash,
                            step.hash
                        ));
                    }
                }
            } else {
                baseline = Some(replay);
            }
        }
        if map.encode()? != bytes {
            return Err("source editor map changed".into());
        }
    }
    let count = baseline.ok_or("no decal replay")?.marks.len();
    eprintln!(
        "decal_replays=6 hits=4 entries=4 exits={} culled={count} identical=true",
        count - 4
    );
    println!("replays=6 ticks_per_replay=3 identical=true");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("destruction_check: {e}");
            ExitCode::FAILURE
        }
    }
}
