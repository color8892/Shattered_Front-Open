use super::*;
use crate::{
    map::{DIRT, GRASS},
    raycast::{Ray, Scene, Trace},
};

fn image() -> BrickMap {
    let mut entries = vec![0; GRID];
    entries[..2].fill(DENSE);
    for id in [PLANE, PLANE + 1, PLANE + ROW + 1, GRID - 1] {
        entries[id] = UNIFORM | u32::from(DIRT);
    }
    let mut floor = [DIRT; 4096];
    floor[..256].fill(BEDROCK);
    BrickMap {
        entries,
        dense: vec![floor],
        stats: BrickStats::default(),
    }
}

fn edit(voxel: [u32; 3], before: u8, after: u8) -> Edit {
    Edit {
        voxel,
        before,
        after,
    }
}

#[test]
fn sparse_high_shot_preserves_directory_and_rolls_back() {
    let mut map = image();
    map.entries.resize(START + UPPER, 0);
    map.entries[GRID + PLANE - 1] = START as u32;
    map.entries[START + UPPER - 1] = UNIFORM | u32::from(DIRT);
    let mut world = Destructible::new(map, 1).unwrap();
    let p = [SIDE - 1, HEIGHT - 1, SIDE - 1];
    let id = address(p).0;
    let shot = edit(p, DIRT, AIR);
    let old_hash = world.state_hash();
    assert!(world.apply(&[shot, edit([0, 1, 0], DIRT, AIR)]).is_err());
    assert_eq!(world.material(p), DIRT);
    assert_eq!(world.recompute_hash(), old_hash);
    world.apply(&[shot]).unwrap();
    assert_eq!(world.material(p), AIR);
    assert_eq!(world.updated(), [id]);
    assert_eq!(world.private_ids(), [id]);
    assert_eq!(world.image().entries[GRID + PLANE - 1], START as u32);
    assert_ne!(world.state_hash(), old_hash);
    assert_eq!(world.state_hash(), world.recompute_hash());
    world.begin_tick();
    assert!(world.dirty().is_empty());
}

#[test]
fn shared_slots_survive_removal_and_the_next_ray_sees_the_opening() {
    let mut world = Destructible::new(image(), 2).unwrap();
    let p = [15, 1, 1];
    let q = [16, 1, 1];
    let ray = Ray {
        origin: [15.5, 1.5, 1.5],
        direction: [1., 0., 0.],
        max_distance: 1.,
    };
    let hit = |w: &Destructible| Scene::new(w, &[]).unwrap().trace(ray).unwrap();
    assert_eq!(hit(&world).voxel, p);
    world.apply(&[edit(p, DIRT, AIR)]).unwrap();
    assert_eq!(hit(&world).voxel, q);
    assert_eq!(world.material([31, 1, 1]), DIRT);
    assert_eq!(world.dirty(), [0, 1]);
    assert_eq!(world.updated(), [0]);
    world.apply(&[edit(q, DIRT, GRASS)]).unwrap();
    assert_eq!(hit(&world).material, GRASS);
    assert_eq!(world.updated(), [0, 1]);
    world.begin_tick();
    assert!(world.dirty().is_empty() && world.updated().is_empty());
    assert_eq!(world.material(p), AIR);
    world.apply(&[edit(q, GRASS, AIR)]).unwrap();
    assert_eq!(world.updated(), [1]);
    assert_eq!(world.dirty(), [0, 1]);
    assert_eq!(world.image().stats.slots, 3);
    assert_eq!(world.image().dense[0], image().dense[0]);
    assert_eq!(world.state_hash(), world.recompute_hash());
}

#[test]
fn uniform_expansion_marks_only_faces_and_clips_world_corners() {
    let mut world = Destructible::new(image(), 3).unwrap();
    let original = world.state_hash();
    let id = PLANE + ROW + 1;
    let cap = world.image().dense.capacity();
    world
        .apply(&[edit([16; 3], DIRT, AIR), edit([31; 3], DIRT, GRASS)])
        .unwrap();
    assert_eq!(
        world.dirty(),
        [
            id - PLANE,
            id - ROW,
            id - 1,
            id,
            id + 1,
            id + ROW,
            id + PLANE
        ]
    );
    assert_eq!(world.updated(), [id]);
    assert_eq!(world.image().entries[id], DENSE | 1);
    assert_eq!(world.material([17; 3]), DIRT);
    assert_eq!(world.image().stats.uniform, 3);
    assert_eq!(world.image().stats.dense, 3);
    assert_ne!(world.state_hash(), original);
    world.begin_tick();
    let corner = [SIDE - 1, TILE * 32 - 1, SIDE - 1];
    world
        .apply(&[edit(corner, DIRT, AIR), edit([0, 1, 0], DIRT, AIR)])
        .unwrap();
    assert_eq!(world.updated(), [0, GRID - 1]);
    assert_eq!(world.dirty(), world.updated());
    assert_eq!(world.image().dense.capacity(), cap);
    assert_eq!(world.state_hash(), world.recompute_hash());
}

#[test]
fn failed_shot_restores_pages_indices_hash_and_prior_notifications() {
    let mut world = Destructible::new(image(), 2).unwrap();
    let p = [2, 2, 2];
    world.apply(&[edit(p, DIRT, GRASS)]).unwrap();
    let hash = world.state_hash();
    let shot = [
        edit(p, GRASS, DIRT),
        edit(p, DIRT, AIR),
        edit([15, 16, 15], DIRT, AIR),
        edit([16, 16, 15], DIRT, AIR),
    ];
    assert_eq!(world.apply(&shot), Err(NO_SLOTS));
    for invalid in [
        edit([0; 3], BEDROCK, AIR),
        edit([0, 100, 0], AIR, DIRT),
        edit([SIDE, 1, 2], DIRT, AIR),
        edit([3, 1, 2], DIRT, BEDROCK),
        edit([4, 1, 2], GRASS, AIR),
    ] {
        assert!(world.apply(&[shot[0], invalid]).is_err());
        assert_eq!(world.material(p), GRASS);
        assert_eq!(world.dirty(), [0]);
        assert_eq!(world.updated(), [0]);
        assert_eq!(world.state_hash(), hash);
        assert_eq!(world.image().entries[PLANE], UNIFORM | u32::from(DIRT));
        assert_eq!(world.image().dense.len(), 2);
        assert_eq!(world.image().stats.slots, 2);
    }
    assert_eq!(world.recompute_hash(), hash);
    world.apply(&shot[..3]).unwrap();
    assert_eq!(world.dirty(), [0, PLANE, PLANE + 1, PLANE + ROW]);
    assert_eq!(world.updated(), [0, PLANE]);
    assert_eq!(world.state_hash(), world.recompute_hash());
    world.image.dense[2][0] = AIR;
    assert_ne!(world.state_hash(), world.recompute_hash());
}

#[test]
fn no_budget_still_accepts_noops_and_malformed_maps_are_rejected() {
    let mut world = Destructible::new(image(), 0).unwrap();
    world.apply(&[]).unwrap();
    world.apply(&[edit([1, 2, 3], DIRT, DIRT)]).unwrap();
    assert_eq!(world.apply(&[edit([1, 2, 3], DIRT, AIR)]), Err(NO_SLOTS));
    assert!(world.updated().is_empty() && world.dirty().is_empty());
    let mut bad = image();
    bad.entries[0] = DENSE | 1;
    assert!(Destructible::new(bad, 0).is_err());
    assert!(Destructible::new(image(), MAX_DENSE).is_err());
}

#[test]
fn timber_pier_burns_and_releases_recoverable_slab() {
    use crate::{destruction::Demolition, map::Map};
    use std::sync::Arc;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = Arc::new(crate::vox_loader::load_set(&root, &[]).unwrap());
    let run = |workers| {
        let map = Map::new(&assets, workers).unwrap();
        let mut d = Demolition::new(&map, image(), 64, assets.clone(), 0).unwrap();
        d.enable_structures(&map, true);
        let district = d.district.as_mut().unwrap();
        // Use the standard supported deck without the scheduled demo rocket.
        district.demo = false;
        let BrickStats {
            empty,
            uniform,
            dense,
            ..
        } = d.storage.image().stats;
        district.place(&mut d.storage).unwrap();
        let placed = &d.storage.image().stats;
        assert!(placed.empty < empty);
        assert_eq!(placed.uniform, uniform);
        assert_eq!(placed.dense - dense, empty - placed.empty);
        let mut pier = vec![];
        for y in 65..88 {
            for x in 3999..4001 {
                for z in 3999..4001 {
                    pier.push(edit([x, y, z], 46, 60));
                }
            }
        }
        d.storage.apply(&pier).unwrap();
        // Spread the concrete deck load over a 4x4 timber column.
        let mut shell = vec![];
        for y in 65..88 {
            for x in 3998..4002 {
                for z in 3998..4002 {
                    if !(3999..4001).contains(&x) || !(3999..4001).contains(&z) {
                        shell.push(edit([x, y, z], 0, 60));
                    }
                }
            }
        }
        d.storage.debris(&shell).unwrap();
        pier.extend(shell);
        d.step_fixed_30hz(1, &[]).unwrap();
        assert_eq!(d.collapse_report().spawned, 0);
        assert_eq!(d.collapse_report().crushed, 0);
        for e in &pier {
            assert!(
                d.ignite(e.voxel),
                "{:?} material={} report={:?}",
                e.voxel,
                d.storage.material(e.voxel),
                d.collapse_report()
            );
        }
        let mut last = 1;
        for tick in 2..=480 {
            last = tick;
            let out = d.step_fixed_30hz(tick, &[]).unwrap();
            assert_eq!(out.hits, 0);
            if d.collapse_report().frozen > 0 {
                break;
            }
        }
        let report = d.collapse_report();
        assert!(
            report.fallen && report.frozen > 0 && !report.exhausted,
            "{report:?}"
        );
        let digest = d.collapse_hash();
        assert_eq!(d.excavate([4200, 65, 4000]).unwrap(), 0);
        assert!(d.rubble_near([4000, 65, 4000]));
        let n = d.excavate([4000, 65, 4000]).unwrap();
        assert!(n > 0);
        d.step_fixed_30hz(last + 1, &[]).unwrap();
        assert!(!d.rubble_near([4000, 65, 4000]));
        assert_eq!(d.storage.state_hash(), d.storage.recompute_hash());
        (last, digest, n, d.storage.state_hash())
    };
    assert_eq!(run(1), run(8));
}
