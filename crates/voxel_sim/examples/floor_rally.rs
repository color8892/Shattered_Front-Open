//! Short headless test of the blocks fixture. Run from the workspace root.
use std::{path::Path, sync::Arc};
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order},
    destruction::Demolition,
    map::{Map, bricks::BrickMap},
    vox_loader::load_set,
};
fn play(bytes: &[u8], workers: usize) -> (u64, u64) {
    let assets = Arc::new(load_set(Path::new("assets"), &[]).unwrap());
    let map = Map::decode(bytes, &assets, workers).unwrap();
    let image = BrickMap::build_near(&map, [4200, 4200], 780).unwrap();
    let mut damage = Demolition::new(&map, image, 128, assets.clone(), 123).unwrap();
    damage.enable_structures(&map, false);
    let mut battle = Battle::rehearsal(&map, &damage, assets);
    let order = [TickCommand {
        tick: 1,
        cmd: Order::Indoor {
            mask: 255,
            point: [4320., 97., 4370.],
        },
    }];
    for tick in 1..=1950 {
        battle
            .step_fixed_30hz(tick, if tick == 1 { &order } else { &[] }, &mut damage)
            .unwrap();
        let s = battle.snapshot();
        if s.squad.destinations[..8].iter().all(Option::is_none) {
            let mut slots = 0u8;
            for u in &s.units[..8] {
                let [x, y, z] = u.body.position;
                assert_eq!(y, 97.);
                let i = (0..8)
                    .find(|&i| (x - (4350. - 8. * f64::from(i))).abs() <= 1.)
                    .expect("off target");
                assert!((z - 4309.).abs() <= 1.);
                slots |= 1 << i;
            }
            assert_eq!(slots, 255);
            let hash = battle.state_hash(&damage);
            println!("workers={workers} tick={tick} slots={slots} hash={hash:016x}");
            return (tick, hash);
        }
    }
    panic!("unresolved floor rally");
}
fn main() {
    let bytes = std::fs::read(
        std::env::args_os()
            .nth(1)
            .expect("pass blocks training.vmap"),
    )
    .unwrap();
    assert_eq!(play(&bytes, 8), play(&bytes, 1));
}
