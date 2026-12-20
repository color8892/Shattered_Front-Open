//! A full two-file squad must clear the landing and occupy distinct windows.
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order},
    destruction::Demolition,
    map::{Map, bricks::BrickMap},
    vox_loader::load_set,
};
fn play(workers: usize, width: u32) -> (u64, u64) {
    let assets = std::sync::Arc::new(load_set(std::path::Path::new("assets"), &[]).unwrap());
    let mut map = Map::new(&assets, workers).unwrap();
    let x = 3946 - width / 2;
    map.place_estate(x, 4008 - width, width, 2, 2).unwrap();
    let image = BrickMap::build_near(&map, [4200, 4200], 780).unwrap();
    let mut damage = Demolition::new(&map, image, 128, assets.clone(), 123).unwrap();
    damage.enable_structures(&map, false);
    let mut battle = Battle::rehearsal(&map, &damage, assets);
    let order = [TickCommand {
        tick: 1,
        cmd: Order::Indoor {
            mask: 255,
            point: [3946., 97., 3993.],
        },
    }];
    for tick in 1..=1080 {
        battle
            .step_fixed_30hz(tick, if tick == 1 { &order } else { &[] }, &mut damage)
            .unwrap();
        let s = battle.snapshot();
        if s.squad.posted == 255 {
            assert_eq!(s.squad.searching, 0);
            assert_eq!((s.squad.limited | s.squad.trapped) & 255, 0);
            for (i, u) in s.units[..8].iter().enumerate() {
                let [a, y, b] = u.body.position;
                assert_eq!(y, 97.);
                assert!((b - 4001.).abs() <= 1. || (a - f64::from(x + 6)).abs() <= 1.);
                for other in &s.units[..i] {
                    let [c, _, d] = other.body.position;
                    assert!((c - a).hypot(d - b) >= 5.);
                }
            }
            let hash = battle.state_hash(&damage);
            println!("width={width} workers={workers} posted=8 tick={tick} hash={hash:016x}");
            return (tick, hash);
        }
    }
    panic!("incomplete search {:?}", battle.snapshot().squad);
}
fn main() {
    for width in [112, 128] {
        assert_eq!(play(8, width), play(1, width));
    }
}
