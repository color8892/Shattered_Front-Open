//! One-dimensional load envelope along the proposed fall axis. Each
//! continuous column can push but cannot pull. All units are grid cells
//! and relative game mass, not calibrated engineering material data.
use super::*;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) struct Balance {
    pub stable: bool,
    pub unsupported: bool,
    pub pivot: i32,
    pub centre: i32,
    pub height: i32,
    pub inertia: i32,
}

#[derive(Default)]
struct Row {
    mass: i64,
    vertical: i64,
    square: i64,
    capacity: i64,
}

fn density(mat: u8) -> i64 {
    match mat {
        AIR => 0,
        80..=87 => 6,
        41..=49 => 4,
        61..=75 => 1,
        _ => 2,
    }
}

fn balance(rows: &[Row]) -> Balance {
    let mass = rows.iter().map(|v| v.mass).sum::<i64>();
    let moment = rows
        .iter()
        .enumerate()
        .map(|(r, v)| v.mass * r as i64)
        .sum::<i64>();
    let rounded = |v: i64| ((v + mass / 2) / mass.max(1)) as i32;
    let centre = rounded(moment);
    let height = rounded(rows.iter().map(|v| v.vertical).sum());
    let support = rows.iter().position(|v| v.capacity > 0);
    // The two greedy load allocations bound every achievable reaction
    // moment. A thin remnant cannot carry an arbitrarily large floor.
    let limit = |reverse: bool| {
        let mut need = mass;
        let mut torque = 0;
        for i in 0..rows.len() {
            let r = if reverse { rows.len() - 1 - i } else { i };
            let load = need.min(rows[r].capacity);
            torque += r as i64 * load;
            need -= load;
        }
        (need, torque)
    };
    let (shortfall, lower) = limit(false);
    let (_, upper) = limit(true);
    let stable = mass == 0 || (shortfall == 0 && (lower..=upper).contains(&moment));
    // Resultant of the limiting reactions, not the first weak remnant.
    let carried = mass - shortfall;
    let pivot = if carried == 0 {
        centre
    } else {
        ((lower + carried / 2) / carried) as i32
    };
    let inertia = rounded(
        rows.iter()
            .enumerate()
            .map(|(r, v)| v.square + v.mass * (r as i64 - i64::from(pivot)).pow(2))
            .sum(),
    )
    .max(1);
    Balance {
        stable,
        unsupported: support.is_none(),
        pivot,
        centre,
        height,
        inertia,
    }
}

pub(super) fn analyse(f: &Fold, grid: &Destructible, pool: &ThreadPool) -> Balance {
    let [x, z, w, base, h] = f.site;
    let depth = base + h - f.low;
    let rows: Vec<_> = pool.install(|| {
        (0..w)
            .into_par_iter()
            .with_min_len((w as usize / 8).max(1))
            .map(|r| {
                let mut row = Row::default();
                let a = if f.positive { w - 1 - r } else { r };
                for k in 0..w {
                    let (i, j) = if f.x_axis {
                        (x + a, z + k)
                    } else {
                        (x + k, z + a)
                    };
                    // Cladding, glazing and partitions carry weight only. An
                    // interior masonry wall needs more area than a concrete pier.
                    let mut strength = if (2..w - 2).contains(&r) && (2..w - 2).contains(&k) {
                        4
                    } else {
                        0
                    };
                    for t in 0..depth {
                        let mat = grid.material([i, f.low + t, j]);
                        // Include the slab contact. A severed column compacted by
                        // the preceding tick can refill the cut but no longer
                        // touches the floor above.
                        if t < FLOOR {
                            strength = strength.min(match mat {
                                SLAB if t == FLOOR - 1 => 4,
                                42 => 4,
                                41 | 43..=49 | 54 => 1,
                                _ => 0,
                            });
                        }
                        let m = density(mat);
                        row.mass += m;
                        row.vertical += m * i64::from(t);
                        row.square += m * i64::from(t).pow(2);
                    }
                    row.capacity += strength * 2300;
                }
                row
            })
            .collect()
    });
    balance(&rows)
}

#[test]
fn finite_wall_capacity() {
    let mut rows: Vec<Row> = (0..64).map(|_| Row::default()).collect();
    rows[32].mass = 100;
    rows[54].capacity = 100;
    assert!(!balance(&rows).stable);
    rows[10].capacity = 10;
    assert!(!balance(&rows).stable);
    rows[10].capacity = 50;
    assert!(balance(&rows).stable);
}

#[test]
fn live_pier_balance() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = crate::vox_loader::load_set(&path, &[]).unwrap();
    let mut map = Map::new(&assets, 8).unwrap();
    map.place_floors(128, 128, 64, 3).unwrap();
    let site = map.floor_towers().next().unwrap();
    let base = site[3];
    let f = Fold::from_cut(
        &[site],
        &BTreeSet::from([[136, 180, base, base + 31]]),
        [180, 180, base, base + 31],
    )
    .unwrap();
    let image = crate::map::bricks::BrickMap::build_near(&map, [160, 160], 128).unwrap();
    let mut grid = Destructible::new(image, 1024).unwrap();
    let single = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    assert!(analyse(&f, &grid, map.pool()).stable);
    for z in [180, 136] {
        let mut edits = Vec::new();
        for x in [136, 180] {
            for i in x..x + 4 {
                for j in z..z + 4 {
                    edits.push(Edit {
                        voxel: [i, base + 12, j],
                        before: 42,
                        after: AIR,
                    });
                }
            }
        }
        grid.apply(&edits).unwrap();
        let b = analyse(&f, &grid, map.pool());
        assert_eq!(b, analyse(&f, &grid, &single));
        assert!(!b.stable);
        assert_eq!(b.unsupported, z == 136);
        if z == 180 {
            assert!(b.pivot > b.centre);
        }
    }
}
