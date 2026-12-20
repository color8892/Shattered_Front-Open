use voxel_sim::{
    battle::{Battle, Order},
    destruction::Demolition,
    map::{Map, bricks::BrickMap},
    vox_loader::load_set,
};

fn play(n: usize) -> Vec<u64> {
    let a = std::sync::Arc::new(load_set(std::path::Path::new("assets"), &[]).unwrap());
    let raw = std::fs::read(
        std::env::args()
            .nth(1)
            .expect("provide Paris training.vmap"),
    )
    .unwrap();
    let m = Map::decode(&raw, &a, n).unwrap();
    assert!(m.is_paris());
    assert!(m.encode().unwrap() == raw);
    println!("stairs={}", m.paris_stairs().len());
    assert!(!m.paris_stairs().is_empty());
    let mut d = Demolition::new(&m, BrickMap::build(&m).unwrap(), 1024, a.clone(), 123).unwrap();
    d.enable_structures(&m, false);
    let mut b = Battle::staged(&m, &d, a).combined_arms(false);
    assert_eq!(b.snapshot().units.len(), 102);
    for team in 0..2 {
        assert_eq!(
            b.snapshot()
                .units
                .iter()
                .filter(|u| u.team == team && u.role != voxel_sim::battle::roster::Role::Tank)
                .count(),
            50
        );
    }
    let mut resolved = 0;
    for &[x, z, slab, eaves, floors, _] in m.paris_stairs() {
        let hit = [x + 10, slab + eaves, z + 49];
        if m.paris_landing(hit, floors)
            == Some([x + 10, slab + 1 + (floors - 1) * eaves / floors, z + 49])
        {
            resolved += 1;
        }
    }
    println!("floor_targets={resolved}");
    assert_eq!(resolved, m.paris_stairs().len());
    assert!(m.paris_landing([4021, 508, 4019], 1).is_none());
    let mut order = Vec::new();
    voxel_sim::battle::fixture(8, &mut order);
    order.truncate(1);
    order[0].tick = 1;
    order[0].cmd = Order::Begin;
    let mut hashes = Vec::new();
    let mut costs = Vec::with_capacity(120);
    for tick in 1..=120 {
        let start = std::time::Instant::now();
        b.step_fixed_30hz(tick, if tick == 1 { &order } else { &[] }, &mut d)
            .unwrap();
        costs.push(start.elapsed().as_micros());
        hashes.push(b.state_hash(&d));
        let s = b.snapshot();
        assert!(s.units.iter().all(|u| {
            let [x, _, z] = u.body.position;
            (2000.0..6000.0).contains(&x) && (2000.0..6000.0).contains(&z)
        }));
    }
    let s = b.snapshot();
    println!(
        "workers={n} units={} fired={} hits={} ticks={} map_roundtrip=true digest={:016x}",
        s.units.len(),
        s.fired,
        s.hits,
        s.tick,
        hashes.last().unwrap()
    );
    assert!(s.hits > 0);
    let report = b.ai_report();
    costs.sort_unstable();
    println!(
        "workers={n} tactics={} urban_routes={} urban_cover={} step_p95_us={} step_max_us={}",
        report.tactics, report.urban_routes, report.urban_cover, costs[113], costs[119]
    );
    assert!(report.urban_routes > 0 && report.urban_cover <= report.urban_routes);
    hashes
}
fn main() {
    let a = play(1);
    assert_eq!(a, play(6));
    assert_eq!(a, play(8));
    println!("identical hashes");
}
