use super::{Blast, Edit, Planner};
use crate::{
    map::{AIR, BEDROCK},
    raycast::{Grid, Part, Ray, Scene, Trace},
    vox_loader::{MaterialTable, Model, load_set},
};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::path::Path;

const BRICK: u8 = 52;
const MID: u32 = 16;
const WIDTH: u32 = 2 * MID + 1;

fn table() -> MaterialTable {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    load_set(&root, &[]).unwrap().material_palette
}

fn pool(workers: usize) -> ThreadPool {
    ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .unwrap()
}

fn wall() -> Model {
    Model {
        size: [WIDTH, WIDTH, 6],
        cells: vec![BRICK; (WIDTH * WIDTH * 6) as usize],
    }
}

fn index([x, y, z]: [u32; 3]) -> usize {
    (x + WIDTH * (y + WIDTH * z)) as usize
}

fn hit(seed: u64, yield_g: u32) -> Blast {
    let mid = f64::from(MID) + 0.5;
    Blast {
        center: [mid, mid, 0.0],
        incoming: [0.0, 0.0, 1.0],
        normal: [0.0, 0.0, -1.0],
        yield_g,
        seed,
    }
}

#[test]
fn through_hole_and_scorched_face_follow_a_translated_quarter_turn() {
    let mut piece = wall();
    let impact = hit(31, 1000);
    let [x, y, _] = impact.center;
    let center_ray = Ray {
        origin: [x, y, -4.0],
        direction: impact.incoming,
        max_distance: 16.0,
    };
    let trace = |model: &Model| Scene::new(model, &[]).unwrap().trace(center_ray);
    assert_eq!(trace(&piece).unwrap().material, BRICK);
    let (cuts, stains) = Planner::default()
        .apply_local(&pool(1), &mut piece, &table(), &impact)
        .unwrap();
    assert!(cuts > 0 && stains > 0);
    assert!(trace(&piece).is_none());

    let front = &piece.cells[..(WIDTH * WIDTH) as usize];
    let i = front.iter().position(|v| (188..=191).contains(v)).unwrap() as u32;
    let mark = [i % WIDTH, i / WIDTH, 0];
    let air = Model {
        size: [1; 3],
        cells: vec![AIR],
    };
    // World +X is local +Z. Rotate around the piece's lower corner and move
    // it well outside the static grid so only the detached part can be hit.
    let parts = [Part::yaw(9, &piece, [0.; 3], [64., 16., 64.], [1., 0.]).unwrap()];
    let scene = Scene::new(&air, &parts).unwrap();
    let probe = |[x, y, _]: [u32; 3]| {
        scene.trace(Ray {
            origin: [60., 16.5 + f64::from(y), 63.5 - f64::from(x)],
            direction: [1., 0., 0.],
            max_distance: 16.,
        })
    };
    assert!(probe([MID, MID, 0]).is_none());
    let contact = probe(mark).unwrap();
    assert_eq!((contact.shape_id, contact.voxel), (9, mark));
    assert_eq!(contact.material, front[i as usize]);
    assert_eq!(contact.normal, [-1., 0., 0.]);
}

fn replay_local(workers: usize, table: &MaterialTable) -> Vec<(Vec<Edit>, Model)> {
    let pool = pool(workers);
    let mut planner = Planner::default();
    let mut piece = wall();
    let air = [MID - 1, MID, 0];
    let bedrock = [MID + 1, MID, 0];
    piece.cells[index(air)] = AIR;
    piece.cells[index(bedrock)] = BEDROCK;
    let mut frames = Vec::new();
    for impact in [hit(1, 1000), hit(2, 1000), hit(3, 2200)] {
        let (edits, cuts) = planner.plan(&pool, &piece, table, &impact).unwrap();
        assert!(cuts > 0);
        let counts = (cuts, edits.len() - cuts);
        let mut expected = piece.clone();
        for (i, edit) in edits.iter().enumerate() {
            assert!(table.is_destructible(edit.before));
            assert_eq!(expected.material(edit.voxel), edit.before);
            assert_eq!(edit.after == AIR, i < cuts);
            expected.cells[index(edit.voxel)] = edit.after;
        }

        frames.push((edits.to_vec(), expected.clone()));
        assert_eq!(
            planner.apply_local(&pool, &mut piece, table, &impact),
            Ok(counts)
        );
        assert_eq!(piece, expected);
        assert_eq!(piece.material(air), AIR);
        assert_eq!(piece.material(bedrock), BEDROCK);
        assert_eq!(piece.material([MID, MID, 0]), AIR);
    }
    frames
}

#[test]
fn successive_hits_at_the_same_empty_center_preserve_protected_cells_and_order() {
    let table = table();
    let serial = replay_local(1, &table);
    let parallel = replay_local(8, &table);
    assert_eq!(serial, parallel);
}
