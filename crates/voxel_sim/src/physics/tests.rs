use super::*;
use rayon::ThreadPoolBuilder;
use std::collections::BTreeSet;

fn pool(n: usize) -> ThreadPool {
    ThreadPoolBuilder::new().num_threads(n).build().unwrap()
}

fn block(size: [u32; 3]) -> Vec<Cell> {
    let mut cells = Vec::new();
    for x in 0..size[0] {
        for y in 0..size[1] {
            for z in 0..size[2] {
                cells.push(([x + 128, y + 48, z + 128], 1));
            }
        }
    }
    cells
}

#[test]
fn exact_boxes_preserve_openings_and_are_stable() {
    let mut cells = block([24, 18, 10]);
    assert_eq!(greedy(&pool(1), &cells).unwrap().len(), 1);
    cells.retain(|&([x, y, z], _)| !(x % 5 == 0 && y < 58 || y == 52 && z == 129));
    cells.extend([cells[0], ([0; 3], 0)]);
    let a = greedy(&pool(1), &cells).unwrap();
    cells.reverse();
    assert_eq!(a, greedy(&pool(8), &cells).unwrap());
    let mut seen = BTreeSet::new();
    for b in a {
        for x in b.min[0]..b.max[0] {
            for y in b.min[1]..b.max[1] {
                for z in b.min[2]..b.max[2] {
                    assert!(seen.insert([x, y, z]));
                }
            }
        }
    }
    assert_eq!(
        seen,
        cells
            .into_iter()
            .filter_map(|(p, m)| (m != 0).then_some(p))
            .collect()
    );
}

fn replay(n: usize) -> Vec<u64> {
    let p = pool(n);
    let mut w = World::new(32.);
    let h = w.state_hash();
    assert!(w.insert(&p, &[], Kind::Vehicle).is_err());
    assert!(w.insert(&p, &[([SIDE, 0, 0], 1)], Kind::Static).is_err());
    assert_eq!(w.state_hash(), h);
    let id = w.insert(&p, &block([8, 8, 8]), Kind::Dynamic).unwrap();
    assert!(w.spin(id, [0., 0., 0.7]));
    let mut hashes = vec![];
    for _ in 0..60 {
        w.step();
        hashes.push(w.state_hash());
    }
    assert!((35.0..39.0).contains(&w.pose(id).unwrap().position[1]));
    assert!(w.remove(id));
    assert!(w.pose(id).is_none());
    assert!(!w.remove(id));
    hashes
}
#[test]
fn fall_collide_and_remove_repeatably() {
    let h = replay(1);
    assert_eq!(h, replay(6));
    assert_eq!(h, replay(8));
}
