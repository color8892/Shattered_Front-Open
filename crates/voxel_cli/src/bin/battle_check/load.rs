//! Deterministic material and queue probes. Uses the current map worker pool.
use voxel_sim::{
    map::Map,
    structure::{PAGE_LIMIT, Structure},
    vox_loader::AssetSet,
};

pub(super) fn exercise(map: &Map, assets: &AssetSet) -> Result<String, String> {
    let table = &assets.material_palette;
    let pool = map.pool();
    // Two timber posts share 130 reinforced concrete voxels. The remaining
    // post is still geometrically connected after the cut, but overloaded.
    let mut cells = vec![([3, 65, 4], 60), ([9, 65, 4], 60)];
    for x in 0..13 {
        for z in 0..10 {
            cells.push(([x, 66, z], 46));
        }
    }
    let mut floor = Structure::new(cells, 65)?;
    let intact = floor.step(table, pool);
    if intact.pending != 0
        || !intact.detached.is_empty()
        || !intact.crushed.is_empty()
        || !floor.remove([9, 65, 4])
    {
        return Err("M3-02 unstable paired supports".into());
    }
    let fracture = floor.step(table, pool);
    if fracture.crushed != [([3, 65, 4], 60)]
        || !fracture.detached.is_empty()
        || fracture.pending == 0
    {
        return Err("M3-02 load did not fracture the remaining post".into());
    }
    let drop = floor.step(table, pool);
    if drop.pending != 0
        || drop.detached.len() != 1
        || drop.detached[0].len() != 130
        || !floor.cells().is_empty()
    {
        return Err("M3-02 slab did not separate as one group".into());
    }
    // This red brick lintel crosses a page boundary. Only the first four
    // cantilevered cells are legal in the base palette.
    let mut cells = vec![([13, 65, 1], 46)];
    cells.extend((13..21).map(|x| ([x, 66, 1], 52)));
    let mut lintel = Structure::new(cells, 65)?;
    let cut = lintel.step(table, pool);
    if cut.pending != 0
        || cut.detached.len() != 1
        || cut.detached[0] != [([18, 66, 1], 52), ([19, 66, 1], 52), ([20, 66, 1], 52)]
    {
        return Err("M3-02 incorrect lintel fracture".into());
    }

    // One disconnected beam, spanning exactly 32 pages. Traces include all
    // unfinished queues, so differing intermediate schedules cannot pass.
    let mut beam = Structure::new((0..512).map(|x| ([x, 68, 0], 46)).collect(), 65)?;
    let mut digest = floor.state_hash().rotate_left(7) ^ lintel.state_hash();
    let mut groups = 0;
    for tick in 1..=32 {
        let c = beam.step(table, pool);
        digest = digest.rotate_left(11) ^ beam.state_hash() ^ c.processed as u64;
        if c.processed > PAGE_LIMIT || (tick == 1 && (c.processed != PAGE_LIMIT || c.pending == 0))
        {
            return Err("M3-02 page budget violated".into());
        }
        for group in c.detached {
            if group.len() != 512 {
                return Err("M3-02 partial beam published".into());
            }
            groups += 1;
        }
        if c.pending == 0 && groups == 1 && beam.cells().is_empty() {
            return Ok(format!(
                "crushed_posts=1 slab_cells=130 brick_span=4 page_cap={PAGE_LIMIT} queue_ticks={tick} load_hash={digest:016x}"
            ));
        }
    }
    Err("M3-02 beam did not converge".into())
}
