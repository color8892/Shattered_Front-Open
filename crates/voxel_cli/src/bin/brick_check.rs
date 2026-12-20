//! Read-only full map comparison. Time only the brick construction, never the audit.
use std::{env, fs::File, io::Read, path::Path, process::ExitCode, time::Instant};
use voxel_sim::{
    map::{
        HEIGHT, Map, SIDE, TILE,
        bricks::{BrickMap, MAX_DENSE},
    },
    vox_loader::{AssetSet, load_set},
};

const USAGE: &str = "usage: brick_check <assets> <training.vmap>";
const LIMIT: u64 = 384 << 20;

fn audit(map: &Map, image: &BrickMap, workshop_height: u32) -> Result<usize, String> {
    let mut count = 0;
    let mut check = |x, y, z| -> Result<(), String> {
        let expected = map.voxel(x, y, z);
        let actual = image.voxel(x, y, z);
        if expected != actual {
            return Err(format!(
                "at {x},{y},{z}: material {actual}, expected {expected}"
            ));
        }
        count += 1;
        Ok(())
    };

    // Sample every horizontal tile, varying the in-tile cell and depth deterministically.
    for bz in 0..SIDE / TILE {
        for bx in 0..SIDE / TILE {
            let x = bx * TILE + (bx + 3 * bz) % TILE;
            let z = bz * TILE + (2 * bx + 7 * bz) % TILE;
            let h = u32::from(map.column(x, z).height);
            let roof = u32::from(map.surface(x, z).height);
            for y in [0, h / 2, h - 1, h, roof + 1, (bx * 73 + bz * 19) % HEIGHT] {
                check(x, y, z)?;
            }
            if roof > h {
                check(x, h + 1, z)?;
                check(x, roof, z)?;
            }
        }
    }
    // Whole vertical cuts across every workshop include irregular footings and empty interiors.
    for b in map.buildings() {
        let x0 = b.x - b.width / 2;
        let z0 = b.z - b.depth / 2;
        for i in 0..5 {
            let x = x0 + i * (b.width - 1) / 4;
            let z = z0 + i * (b.depth - 1) / 4;
            let h = u32::from(map.column(x, z).height);
            for y in h..=b.y + workshop_height {
                check(x, y, z)?;
            }
        }
    }
    for (x, z) in [(0, 0), (0, SIDE - 1), (SIDE - 1, 0), (SIDE - 1, SIDE - 1)] {
        for y in 0..HEIGHT {
            check(x, y, z)?;
        }
    }
    Ok(count)
}

struct Run {
    image: BrickMap,
    elapsed_us: u128,
    samples: usize,
    buildings: usize,
}

fn measure(bytes: &[u8], assets: &AssetSet, workers: usize) -> Result<Run, String> {
    let map = Map::decode(bytes, assets, workers)?;
    let start = Instant::now();
    let mut image = BrickMap::build(&map)?;
    let elapsed_us = start.elapsed().as_micros();
    let samples = audit(&map, &image, assets.building.size[1])?;
    let buildings = map.buildings().len();
    drop(map);
    if workers == 1 {
        // Only the exact reference payload needs to survive the second build.
        image.dense.shrink_to_fit();
    }
    Ok(Run {
        image,
        elapsed_us,
        samples,
        buildings,
    })
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [root, path] = args.as_slice() else {
        return Err(USAGE.into());
    };
    let assets = load_set(Path::new(root), &[])?;
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("map exceeds editor file budget".into());
    }
    let one = measure(&bytes, &assets, 1)?;
    let eight = measure(&bytes, &assets, 8)?;
    if one.buildings != eight.buildings
        || one.samples != eight.samples
        || one.image.stats != eight.image.stats
    {
        return Err("worker-dependent occupancy or sample count".into());
    }
    if one.image.entries != eight.image.entries {
        return Err("worker-dependent brick grid entries".into());
    }
    if one.image.dense.as_flattened() != eight.image.dense.as_flattened() {
        return Err("worker-dependent brick payload bytes".into());
    }

    let image = &eight.image;
    let stats = &image.stats;
    let grid_bytes = std::mem::size_of_val(image.entries.as_slice());
    let dense_bytes = std::mem::size_of_val(image.dense.as_slice());
    println!(
        "workers=1,8 build_1_us={} build_8_us={} empty={} uniform={} dense={} slots={} \
         capacity={MAX_DENSE} grid_bytes={grid_bytes} dense_bytes={dense_bytes} total_bytes={} \
         capacity_pct={:.4} retained_pct={:.4} samples_per_map={} buildings={} identical=true",
        one.elapsed_us,
        eight.elapsed_us,
        stats.empty,
        stats.uniform,
        stats.dense,
        stats.slots,
        grid_bytes + dense_bytes,
        100.0 * stats.slots as f64 / MAX_DENSE as f64,
        100.0 * stats.slots as f64 / stats.dense.max(1) as f64,
        eight.samples,
        eight.buildings
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("brick_check: {error}");
            ExitCode::FAILURE
        }
    }
}
