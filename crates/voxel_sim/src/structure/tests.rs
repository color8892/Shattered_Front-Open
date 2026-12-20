use super::*;
use std::{path::Path, sync::OnceLock};
pub(super) fn table() -> &'static MaterialTable {
    static T: OnceLock<MaterialTable> = OnceLock::new();
    T.get_or_init(|| {
        crate::vox_loader::load_set(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"),
            &[],
        )
        .unwrap()
        .material_palette
    })
}
fn pool(n: usize) -> ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(n)
        .build()
        .unwrap()
}

#[test]
fn crossing_a_page_boundary_and_cutting_the_last_post() {
    let pool = pool(1);
    let mut cells: Vec<_> = (12..=20).map(|x| ([x, 17, 8], 46)).collect();
    cells.extend((14..17).map(|y| ([16, y, 8], 46)));
    let mut s = Structure::new(cells, 14).unwrap();
    assert!(s.step(table(), &pool).detached.is_empty());
    assert_eq!(s.step(table(), &pool).processed, 0);
    assert!(s.remove([16, 15, 8]));
    assert!(!s.remove([16, 15, 8]));
    let changes = s.step(table(), &pool);
    assert_eq!(changes.detached.len(), 1);
    assert_eq!(changes.detached[0].len(), 10);
    assert_eq!(s.cells(), vec![([16, 14, 8], 46)]);
    assert_eq!(changes.pending, 0);
}

#[test]
fn red_brick_cantilever_ends_at_four() {
    let pool = pool(1);
    let mut cells = vec![([0, 0, 0], BEDROCK)];
    cells.extend((0..=6).map(|x| ([x, 1, 0], 52)));
    let mut s = Structure::new(cells, 0).unwrap();
    assert!(!s.remove([0, 0, 0]));
    assert_eq!(
        s.step(table(), &pool).detached,
        vec![vec![([5, 1, 0], 52), ([6, 1, 0], 52)]]
    );
}
#[test]
fn remaining_pier_crushes_before_the_slab_falls() {
    let pool = pool(1);
    let mut cells = vec![([1, 1, 3], 74), ([5, 1, 3], 74)];
    for x in 0..7 {
        for z in 0..7 {
            cells.push(([x, 2, z], 46));
        }
    }
    let mut s = Structure::new(cells, 1).unwrap();
    assert!(s.step(table(), &pool).crushed.is_empty());
    assert!(s.remove([5, 1, 3]));
    let changes = s.step(table(), &pool);
    assert_eq!(changes.crushed, vec![([1, 1, 3], 74)]);
    assert_eq!(changes.pending, 1);
    assert_eq!(s.step(table(), &pool).detached[0].len(), 49);
    assert!(s.cells().is_empty());
}

fn replay(n: usize) -> (Vec<u64>, Vec<Vec<Cell>>) {
    let pool = pool(n);
    let mut cells: Vec<_> = (0..500).map(|x| ([x, 9, 0], 46)).collect();
    if n == 1 {
        cells.reverse();
    }
    let mut s = Structure::new(cells, 0).unwrap();
    let mut trace = vec![];
    let mut detached = vec![];
    assert_eq!(s.step_budget(table(), &pool, 0).processed, 0);
    assert_eq!(s.step_budget(table(), &pool, 36).processed, PAGE_LIMIT);
    assert!(s.remove([257, 9, 0]));
    for _ in 0..100 {
        let result = s.step_budget(table(), &pool, 6);
        assert!(result.processed <= 6);
        trace.push(s.state_hash());
        detached.extend(result.detached);
        if result.pending == 0 {
            break;
        }
    }
    assert!(s.cells().is_empty());
    assert_eq!(
        detached.iter().map(Vec::len).collect::<Vec<_>>(),
        [257, 242]
    );
    (trace, detached)
}
#[test]
fn dirty_queue_bounded_and_stable_with_new_hit() {
    let serial = replay(1);
    assert_eq!(serial, replay(6));
    assert_eq!(serial, replay(8));
}
