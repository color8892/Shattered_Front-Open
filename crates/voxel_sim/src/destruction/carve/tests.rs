use super::*;
use crate::{
    map::{BEDROCK, DIRT},
    vox_loader::{Model, load_set},
};
use std::{path::Path, sync::OnceLock};

fn palette() -> &'static MaterialTable {
    static TABLE: OnceLock<MaterialTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        load_set(&root, &[]).unwrap().material_palette
    })
}

fn pool(workers: usize) -> ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .unwrap()
}

fn blast() -> Blast {
    Blast {
        center: [12.5; 3],
        incoming: [2.0, 0.0, 0.0],
        normal: [-1.0, 0.0, 0.0],
        yield_g: 1000,
        seed: 13,
    }
}

#[test]
fn mixed_wall_uses_each_voxels_own_hardness_even_with_an_empty_center() {
    let mut wall = Model {
        size: [25, 1, 1],
        cells: vec![AIR; 25],
    };
    // Two rear samples at 7 and 3 cells, then protected slots,
    // steel at 6 and 7 cells, brick at 8 and 9, dirt at 10, concrete at 11.
    wall.cells[5] = DIRT;
    wall.cells[9] = DIRT;
    wall.cells[13..=16].copy_from_slice(&[BEDROCK, 136, 164, 224]);
    wall.cells[18..=23].copy_from_slice(&[80, 80, 52, 52, DIRT, 38]);
    let impact = Blast {
        center: [12.5, 0.5, 0.5],
        ..blast()
    };
    let mut carver = Carver::default();
    let edits = carver.plan(&pool(1), &wall, palette(), &impact).unwrap();
    assert_eq!(
        edits.iter().map(|e| e.voxel[0]).collect::<Vec<_>>(),
        [9, 18, 20, 21, 22]
    );
    assert!(
        edits
            .iter()
            .all(|e| wall.material(e.voxel) == e.before && e.after == AIR)
    );
}

#[test]
fn oblique_impact_narrows_the_opening_and_travel_direction_biases_depth() {
    let wall = Model {
        size: [25; 3],
        cells: vec![DIRT; 25 * 25 * 25],
    };
    let pool = pool(1);
    let mut carver = Carver::new();
    let mut contains = |impact, point| {
        carver
            .plan(&pool, &wall, palette(), &impact)
            .unwrap()
            .iter()
            .any(|e| e.voxel == point)
    };
    assert!(contains(blast(), [22, 12, 12]));
    assert!(!contains(blast(), [2, 12, 12]));
    assert!(contains(blast(), [12, 21, 12]));
    let oblique = Blast {
        normal: [-0.6, 0.8, 0.0],
        ..blast()
    };
    assert!(!contains(oblique, [12, 21, 12]));
    assert!(contains(oblique, [22, 12, 12]));
}

#[test]
fn max_stencil_keeps_identical_order_and_resamples_the_committed_wall() {
    let mut wall = Model {
        size: [SIDE as u32; 3],
        cells: vec![DIRT; SIDE.pow(3)],
    };
    let mut impact = Blast {
        center: [MAX_RADIUS as f64 + 0.5; 3],
        yield_g: MAX_YIELD_G,
        ..blast()
    };
    let mut carver = Carver::new();
    let serial = carver
        .plan(&pool(1), &wall, palette(), &impact)
        .unwrap()
        .to_vec();
    let parallel = pool(8);
    let edits = carver.plan(&parallel, &wall, palette(), &impact).unwrap();
    assert!(!edits.is_empty() && edits == serial.as_slice());
    let offset = |[x, y, z]: [u32; 3]| x as usize + SIDE * (y as usize + SIDE * z as usize);
    assert!(
        edits
            .windows(2)
            .all(|p| offset(p[0].voxel) < offset(p[1].voxel))
    );
    for edit in edits {
        wall.cells[offset(edit.voxel)] = edit.after;
    }
    assert!(
        carver
            .plan(&parallel, &wall, palette(), &impact)
            .unwrap()
            .is_empty()
    );
    impact.seed += 1;
    let second = carver.plan(&parallel, &wall, palette(), &impact).unwrap();
    assert!(!second.is_empty());
    assert!(second.iter().all(|e| wall.material(e.voxel) == DIRT));
}

#[test]
fn clipping_noops_and_invalid_inputs_do_not_expose_previous_edits() {
    let wall = Model {
        size: [1; 3],
        cells: vec![DIRT],
    };
    let pool = pool(1);
    let mut carver = Carver::new();
    let mut count = |b| carver.plan(&pool, &wall, palette(), &b).map(<[_]>::len);
    let edge = Blast {
        center: [-0.25, 1.0, 0.0],
        ..blast()
    };
    assert_eq!(count(edge), Ok(1));
    assert_eq!(count(Blast { yield_g: 0, ..edge }), Ok(0));
    let outside = Blast {
        center: [f64::MAX; 3],
        ..edge
    };
    assert_eq!(count(outside), Ok(0));
    for invalid in [
        Blast {
            yield_g: MAX_YIELD_G + 1,
            ..edge
        },
        Blast {
            incoming: [0.0; 3],
            ..edge
        },
        Blast {
            normal: [f64::NAN; 3],
            ..edge
        },
        Blast {
            center: [f64::INFINITY; 3],
            ..edge
        },
    ] {
        assert!(count(invalid).is_err());
    }
    assert!((radius(1000) - 12.0).abs() < 1e-12);
    assert!((radius(MAX_YIELD_G) - MAX_RADIUS as f64).abs() < 1e-12);
}
