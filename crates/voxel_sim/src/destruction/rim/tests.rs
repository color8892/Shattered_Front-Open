use super::*;
use crate::vox_loader::{Model, load_set};
use std::path::Path;

fn table() -> MaterialTable {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    load_set(&root, &[]).unwrap().material_palette
}

fn pool(threads: usize) -> ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
}

const BLAST: Blast = Blast {
    center: [16.5; 3],
    incoming: [0., -1., 0.],
    normal: [0., 1., 0.],
    yield_g: 500,
    seed: 17,
};

fn cut(voxel: [u32; 3]) -> Edit {
    Edit {
        voxel,
        before: 38,
        after: AIR,
    }
}

#[test]
fn two_layers_match_cuboid_distance_across_bricks_workers_and_input_order() {
    let table = table();
    let grid = Model {
        size: [33; 3],
        cells: vec![38; 33_usize.pow(3)],
    };
    let mut carved = Vec::new();
    for z in 12..=20 {
        for y in 12..=20 {
            for x in 12..=20 {
                carved.push(cut([x, y, z]));
            }
        }
    }
    let mut rim = Rim::new();
    let first = rim
        .plan(&pool(1), &grid, &table, &BLAST, &carved)
        .unwrap()
        .to_vec();
    carved.reverse();
    carved.push(cut([20; 3]));
    let workers = pool(8);
    let second = rim.plan(&workers, &grid, &table, &BLAST, &carved).unwrap();
    assert_eq!(first, second);
    let mut seen = [false; 4];
    let mut last = None;
    for edit in second {
        let [x, y, z] = edit.voxel;
        let depth: u32 = edit.voxel.map(|v| v.abs_diff(v.clamp(12, 20))).iter().sum();
        assert_eq!(edit.before, 38);
        assert!(matches!(
            (depth, edit.after),
            (1, 184..=185) | (2, 186..=187)
        ));
        let key = (depth, z, y, x);
        assert!(last.is_none_or(|k| k < key));
        last = Some(key);
        seen[usize::from(edit.after - 184)] = true;
    }
    assert_eq!(seen, [true; 4]);
    let other = Blast { seed: 18, ..BLAST };
    assert_ne!(
        first,
        rim.plan(&workers, &grid, &table, &other, &carved).unwrap()
    );
}

#[test]
fn clipped_edge_requires_a_solid_path_and_never_replaces_the_cut() {
    let table = table();
    let workers = pool(1);
    let mut rim = Rim::default();
    let shot = Blast {
        center: [2.5, 0.5, 0.5],
        ..BLAST
    };
    for bridge in [0, 1, 136, 224, 74, 184] {
        let grid = Model {
            size: [4, 1, 1],
            cells: vec![38, bridge, 52, 52],
        };
        let edits = rim
            .plan(&workers, &grid, &table, &shot, &[cut([0; 3])])
            .unwrap();
        if matches!(bridge, 74 | 184) {
            assert_eq!(
                edits,
                &[Edit {
                    voxel: [2, 0, 0],
                    before: 52,
                    after: 190
                }]
            );
        } else {
            assert!(edits.is_empty());
        }
    }
}

#[test]
fn empty_invalid_and_maximum_envelopes_reuse_fixed_storage() {
    let table = table();
    let workers = pool(1);
    let grid = Model {
        size: [SIDE as u32; 3],
        cells: vec![38; SIDE.pow(3)],
    };
    let mut rim = Rim::new();
    let capacity = rim.edits.capacity();
    let shot = Blast {
        center: [1.5, 2.5, 2.5],
        ..BLAST
    };
    let mut run = |cuts: &[Edit]| {
        rim.plan(&workers, &grid, &table, &shot, cuts)
            .map(|edits| edits.len())
    };
    assert_eq!(run(&[]), Ok(0));
    assert!(run(&[cut([2; 3]), cut([SIDE as u32 - 3; 3])]).unwrap() > 0);
    assert!(run(&[cut([1; 3]), cut([SIDE as u32 - 3; 3])]).is_err());
    assert!(run(&[cut([SIDE as u32; 3])]).is_err());
    assert!(
        run(&[Edit {
            before: 1,
            ..cut([0; 3])
        }])
        .is_err()
    );
    assert_eq!(rim.edits.capacity(), capacity);
}

#[test]
fn distance_and_depth_reduce_coverage_for_the_same_random_draw() {
    let mut counts = [0; 3];
    for seed in 0..128 {
        let shot = Blast {
            center: [2.5, 0.5, 0.5],
            seed,
            ..BLAST
        };
        let near = shade(&shot, 0.25, [0; 3], 184, true);
        let far = shade(&shot, 1.0, [0; 3], 184, true);
        let outer = shade(&shot, 1.0, [0; 3], 184, false);
        assert!(near != AIR || far == AIR);
        assert!(far != AIR || outer == AIR);
        for (n, shade) in counts.iter_mut().zip([near, far, outer]) {
            *n += i32::from(shade != AIR);
        }
    }
    assert!(counts[0] > counts[1] && counts[1] > counts[2]);
}

#[test]
fn shades_preserve_material_families_and_blood_is_explicit() {
    let mut table = table();
    for id in 0..=u8::MAX {
        let target = table[id].scorched_variant;
        for dark in [true, false] {
            for inner in [true, false] {
                let color = palette::tone(target, inner, dark);
                assert_eq!(table.properties(color), table.properties(target));
                assert!(!(218..=223).contains(&color));
            }
            let stain = blood_variant(id, dark);
            assert_eq!(stain.is_some(), matches!(id, 2..=9 | 38..=45 | 152..=155));
            if let Some(color) = stain {
                assert!((218..=223).contains(&color));
                assert_eq!(
                    table.properties(color).unwrap().rha_mm,
                    table.properties(id).unwrap().rha_mm
                );
            }
        }
    }
    assert_eq!(palette::tone(185, false, true), 185);
    table[185].rgb_roughness = [1, 7, 5, 99];
    let digest = table.digest();
    let original = table.rgb_roughness();
    let displayed = display_palette(&table);
    assert_eq!(table.digest(), digest);
    assert_eq!(displayed[185], original[185]);
    for (i, color) in displayed.iter().enumerate() {
        assert_eq!(color[3], original[i][3]);
        if (176..=223).contains(&i) {
            assert_ne!(color[..3], [0; 3]);
        } else {
            assert_eq!(*color, original[i]);
        }
    }
}
