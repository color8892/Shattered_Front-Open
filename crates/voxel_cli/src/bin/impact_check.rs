//! Short M2 integration check. Compare complete event streams before reporting timing.
//! Inputs are deterministic test rays, not weapon balance or a sustained performance run.
#[path = "common/mods.rs"]
mod mods;
use std::{env, fs, path::Path, process::ExitCode, time::Instant};
use voxel_sim::{
    ballistics::{ImpactBatch, ImpactEvent, Shot, impact_digest},
    battlefield::{Battlefield, HULL, TERRAIN, TURRET, WORKSHOP, tank_parts},
    map::{BEDROCK, Map},
    raycast::Ray,
    vox_loader::{AssetSet, Model, load_set},
};
const COUNT: usize = 256;
const REPEATS: usize = 11;
const USAGE: &str = "usage: impact_check <assets> <training.vmap> [--mod <name>]...";

fn workload(map: &Map) -> Result<Vec<Shot>, String> {
    let buildings = map.buildings();
    if buildings.is_empty() {
        return Err("fixture requires workshops".into());
    }
    Ok((0..COUNT)
        .map(|i| {
            let group = i / 8;
            let b = buildings[(group * 13) % buildings.len()];
            let x = (group % 8) as f64;
            let z = (group / 8) as f64;
            // Camera-independent vertical, oblique, inside/outside and long grazing rays.
            let down = [0., -1., 0.];
            let (origin, direction) = match i % 8 {
                0 => ([4000.2 + x * 0.3, 145., 4001.1 + z], down),
                1 => ([3988.1 + x * 3., 154., 3984.5 + z * 9.], down),
                2 => (
                    [f64::from(b.x) + x - 3.75, 218., f64::from(b.z) + z + 0.25],
                    down,
                ),
                3 => ([3651.8 + 11. * x, 190., 3803.2 + z * 7.], [1., -0.4, 0.17]),
                4 => ([x + 23.5, -3., z + 22.5], [0., 1., 0.]),
                5 => ([-0.5, 90., z + 100.5], [-1., 0., 0.]),
                6 => ([3463.25, 86. + z, 3937. + x * 16.], [1., -0.013, 0.0625]),
                _ => (
                    [
                        f64::from(b.x) - 135.,
                        f64::from(b.y) + 6. + x,
                        f64::from(b.z) + z + 0.25,
                    ],
                    [1., 0., 0.],
                ),
            };
            Shot {
                shooter_id: (i as u32 * 13) % 19,
                projectile_id: (COUNT - i) as u32,
                ammo_id: (i % 3) as u16 + 1,
                energy_j: 100. + i as f64,
                ray: Ray {
                    origin,
                    direction,
                    max_distance: 1400.,
                },
            }
        })
        .collect())
}
fn check_hits(events: &[ImpactEvent], assets: &AssetSet, map: &Map) -> Result<(), String> {
    let mut counts = [0u32; 4];
    let mut bedrock = 0;
    for event in events {
        let hit = &event.hit;
        let [x, y, z] = hit.voxel;
        let sample = |m: &Model| {
            let [w, h, d] = m.size;
            if x >= w || y >= h || z >= d {
                return None;
            }
            m.cells.get((x + w * (y + h * z)) as usize).copied()
        };
        let value = match hit.shape_id {
            TERRAIN => Some(map.voxel(x, y, z)),
            HULL => sample(&assets.hull),
            TURRET => sample(&assets.turret),
            id if (id - WORKSHOP) < map.buildings().len() as u32 => {
                let cell = |i: usize| (hit.position[i] + event.incoming[i] * 1e-6).floor() as u32;
                if map.building_at(cell(0), cell(2)) != Some((id - WORKSHOP) as usize) {
                    return Err(format!("wrong workshop instance {id}"));
                }
                sample(&assets.building)
            }
            _ => None,
        };
        if value != Some(hit.material)
            || hit.material == 0
            || assets.material_palette.is_reserved(hit.material)
            || !(0.0..=std::f64::consts::FRAC_PI_2).contains(&event.incidence_rad)
        {
            return Err(format!("invalid impact {event:?}"));
        }
        counts[hit.shape_id.min(WORKSHOP) as usize] += 1;
        if hit.material == BEDROCK {
            bedrock += 1;
        }
    }
    if counts.contains(&0) || bedrock == 0 || events.len() >= COUNT {
        return Err(format!(
            "fixture lacks hit or miss coverage: {counts:?} bedrock={bedrock}"
        ));
    }
    let [ground, hull, turret, building] = counts;
    println!(
        "terrain={ground} hull={hull} turret={turret} workshop={building} bedrock={bedrock} missed={}",
        COUNT - events.len()
    );
    Ok(())
}
fn run() -> Result<(), String> {
    let raw = env::args_os().skip(1).collect::<Vec<_>>();
    let (args, mods) = mods::split(&raw)?;
    if args.len() != 2 {
        return Err(USAGE.into());
    }
    let assets = load_set(Path::new(&args[0]), &mods)?;
    let data = fs::read(&args[1]).map_err(|e| e.to_string())?;
    let table = &assets.material_palette;
    if table.is_destructible(BEDROCK) || table[BEDROCK].hardness != 255 || table.is_destructible(0)
    {
        return Err("reserved material protection failed".into());
    }
    println!(
        "material_digest={:016x} material_rules={:016x} entries=256 repeats={REPEATS}",
        table.digest(),
        table.rules_digest()
    );
    let mut reference = None;
    let mut batch = ImpactBatch::new(COUNT);
    for workers in [1, 6, 8] {
        let map = Map::decode(&data, &assets, workers)?;
        let y = f64::from(map.column(4000, 4000).height) + 1.;
        let parts = tank_parts(&assets, [4000., y, 4000.], 0.25, -0.55)?;
        let scene = Battlefield::new(&map, &parts)?;
        let shots = workload(&map)?;
        let serial = batch.serial(&scene, &shots)?.to_vec();
        if workers == 1 {
            check_hits(&serial, &assets, &map)?;
        }
        let first = reference.get_or_insert_with(|| serial.clone());
        if *first != serial || impact_digest(first) != impact_digest(&serial) {
            return Err("serial baseline changed".into());
        }
        for n in [32, 128, COUNT] {
            let samples = &shots[..n];
            let expected = batch.serial(&scene, samples)?.to_vec();
            // Warm this pool once. Exclude hashing, validation and all fixture work from timing.
            if batch.parallel(map.pool(), &scene, samples)? != expected {
                return Err("warmup mismatch".into());
            }
            let mut times = [0u128; REPEATS];
            let digest = impact_digest(&expected);
            for t in &mut times {
                let start = Instant::now();
                let events = batch.parallel(map.pool(), &scene, samples)?;
                *t = start.elapsed().as_nanos();
                if events != expected || impact_digest(events) != digest {
                    return Err(format!("impact drift workers={workers} shots={n}"));
                }
            }
            times.sort_unstable();
            println!(
                "workers={workers} shots={n} hits={} digest={digest:016x} median_ns={} max_ns={} identical=true",
                expected.len(),
                times[REPEATS / 2],
                times[REPEATS - 1]
            );
        }
        if map.encode()? != data {
            return Err("fixture map bytes changed".into());
        }
    }
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("impact_check: {e}");
            ExitCode::FAILURE
        }
    }
}
