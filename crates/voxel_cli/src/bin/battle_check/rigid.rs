//! Replay on the shipped neutral hull and building voxel arrays.
use voxel_sim::{
    map::Map,
    physics::{Kind, World},
    vox_loader::{AssetSet, Model},
};

fn model(m: &Model, offset: [u32; 3]) -> Vec<([u32; 3], u8)> {
    let [w, h, _] = m.size;
    m.cells
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != 0)
        .map(|(i, &v)| {
            let i = i as u32;
            (
                [
                    offset[0] + i % w,
                    offset[1] + i / w % h,
                    offset[2] + i / (w * h),
                ],
                v,
            )
        })
        .collect()
}

pub(super) fn exercise(map: &Map, assets: &AssetSet) -> Result<String, String> {
    let mut world = World::new(64.);
    let building = model(&assets.building, [120, 64, 120]);
    let vehicle = model(&assets.tank, [500, 76, 500]);
    let house = world.insert(map.pool(), &building, Kind::Static)?;
    let tank = world.insert(map.pool(), &vehicle, Kind::Vehicle)?;
    let home = world.pose(house).ok_or("missing building")?;
    let start = world.pose(tank).ok_or("missing hull")?;
    let counts = [world.box_count(house), world.box_count(tank)];
    if counts[0] >= building.len() || counts[1] >= vehicle.len() {
        return Err("uncompressed asset".into());
    }
    let mut trace = 0u64;
    for _ in 0..48 {
        world.step();
        trace = trace.rotate_left(7) ^ world.state_hash();
    }
    let end = world.pose(tank).ok_or("lost hull")?;
    if world.pose(house) != Some(home)
        || !end.position.iter().all(|a| a.is_finite())
        || end.position[1] < 63.
        || end.position[1] >= start.position[1] - 4.
    {
        return Err(format!("physics asset fall {start:?} -> {end:?}"));
    }
    Ok(format!(
        "building_boxes={}/{} vehicle_boxes={}/{} rigid_hash={:016x}",
        counts[0],
        building.len(),
        counts[1],
        vehicle.len(),
        trace
    ))
}
