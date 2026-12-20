//! Check a VXHIGH01 static import and one deterministic A7 impact.
use std::{collections::BTreeMap, env, fs, path::Path, sync::Arc};
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    destruction::{Demolition, preview_shot},
    map::{AIR, Map, bricks::BrickMap},
    raycast::{Grid, Ray, Scene, Trace},
    vox_loader::load_set,
};

const OFFSET: u32 = 512;
const USAGE: &str = "usage: sculta_check <assets> <file.vxh> <workers>";

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [root, file, workers] = args.as_slice() else {
        return Err(USAGE.into());
    };
    let workers = workers.to_str().and_then(|s| s.parse().ok()).ok_or(USAGE)?;
    let assets = Arc::new(load_set(Path::new(root), &[])?);
    let mut map = Map::new(&assets, workers)?;
    let base = u32::from(map.column(OFFSET, OFFSET).height) + 1;
    let data = fs::read(file).map_err(|e| format!("{file:?}: {e}"))?;
    map.place_import(OFFSET, OFFSET, data.clone())?;
    let encoded = map.encode()?;
    drop(map);
    let map = Map::decode(&encoded, &assets, workers)?;
    if map.encode()? != encoded {
        return Err("map round trip changed bytes".into());
    }
    drop(encoded);

    // place_import validated the header, count, strict XYZ order and bounds.
    let records = data[24..].as_chunks::<7>().0;
    let position = |c: &[u8; 7]| {
        let coord = |i: usize| u32::from(u16::from_le_bytes([c[i], c[i + 1]]));
        [OFFSET + coord(0), base + coord(2), OFFSET + coord(4)]
    };
    let image = BrickMap::build(&map)?;
    let mut materials = BTreeMap::<u8, usize>::new();
    // Pick an occupied row even for hollow models. The first record on
    // that row must be the first contact from the negative X side.
    let [_, y, z] = position(&records[records.len() / 2]);
    let mut first = None;
    for c in records {
        let p = position(c);
        let m = c[6];
        if map.material(p) != m
            || image.material(p) != m
            || assets.material_palette.is_reserved(m)
            || !assets.material_palette.is_destructible(m)
        {
            return Err(format!("invalid imported material {m} at {p:?}"));
        }
        *materials.entry(m).or_default() += 1;
        if p[1] == y && p[2] == z && first.is_none() {
            first = Some((p, m));
        }
    }
    let (target, material) = first.ok_or("no occupied row")?;
    let ray = Ray {
        origin: [
            f64::from(OFFSET) - 0.5,
            f64::from(y) + 0.5,
            f64::from(z) + 0.5,
        ],
        direction: [1., 0., 0.],
        max_distance: 1025.,
    };
    let mut sim = Demolition::new(&map, image, 256, assets, 0x3401)?;
    let before = sim.storage().state_hash();
    let hit = Scene::new(sim.storage(), &[])?
        .trace(ray)
        .ok_or("missed import")?;
    if hit.voxel != target || hit.material != material {
        return Err(format!("unexpected first contact {hit:?}"));
    }
    let shot = TickCommand {
        tick: 1,
        cmd: preview_shot(ray, 1, 7),
    };
    let out = sim.step_fixed_30hz(1, &[shot])?;
    let world = sim.storage();
    let after = world.state_hash();
    let next = Scene::new(world, &[])?.trace(ray).map(|h| h.voxel);
    let removed = records
        .iter()
        .filter(|c| world.material(position(c)) == AIR)
        .count();
    if out.exhausted
        || out.hits != 1
        || out.applied != 1
        || removed == 0
        || removed >= records.len()
        || removed > out.removed
        || before == after
        || world.material(target) != AIR
        || next.is_some_and(|p| p[0] <= target[0])
    {
        return Err(format!(
            "invalid local damage {out:?}, removed={removed}, next={next:?}"
        ));
    }
    println!("cells={} materials={materials:?}", records.len());
    println!("hit={target:?} material={material} removed_from_model={removed} next={next:?}");
    println!("before={before:016x} after={after:016x}");
    Ok(())
}
