//! Haussmann blocks. Scan at cell centres and offset the same mask for the
//! mansard and recessed balconies, so neither crosses a property line.
const BASE: u32 = 65;
const TRIM: u8 = 44;
const IRON: u8 = 80;

// Convert polygon crossings to half-open cell spans. A shared edge is rounded
// the same way from either side, irrespective of ring winding.
pub(super) fn spans(
    ring: &[[i32; 2]],
    row: i32,
    left: i32,
    line: &mut [u16],
    value: u16,
    xs: &mut Vec<usize>,
) {
    xs.clear();
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        let ([x, z], [r, s]) = if a[1] < b[1] { (*a, *b) } else { (*b, *a) };
        if !(z..s).contains(&row) {
            continue;
        }
        let dz = i64::from(s - z);
        let num = i64::from(2 * (row - z) + 1) * i64::from(r - x) + dz - 1;
        let col = i64::from(x - left) + num.div_euclid(2 * dz);
        xs.push(col.clamp(0, line.len() as i64) as usize);
    }
    xs.sort_unstable();
    for pair in xs.as_chunks::<2>().0 {
        line[pair[0]..pair[1]].fill(value);
    }
}

// Two chamfer passes. Cardinal steps cost three, diagonals four.
// The zero border remains intact even if the map cuts through a block.
fn distance(mask: &mut [u16], w: usize) {
    let end = mask.len() - w;
    for i in w..end {
        if mask[i] != 0 {
            mask[i] =
                (mask[i - 1].min(mask[i - w]) + 3).min(mask[i - w - 1].min(mask[i - w + 1]) + 4);
        }
    }
    for i in (w..end).rev() {
        if mask[i] != 0 {
            mask[i] = mask[i]
                .min(mask[i + 1].min(mask[i + w]) + 3)
                .min(mask[i + w - 1].min(mask[i + w + 1]) + 4);
        }
    }
}

// Position along the nearest edge, measured in cells. Only evaluated on
// facade columns so large courtyards and open rooms are cheap.
fn frontage(outer: &[[i32; 2]], holes: &[Vec<[i32; 2]>], x: i32, z: i32) -> u32 {
    let mut best = i64::MAX;
    let mut along = 0;
    for ring in std::iter::once(outer).chain(holes.iter().map(Vec::as_slice)) {
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            let dx = i64::from(b[0] - a[0]);
            let dz = i64::from(b[1] - a[1]);
            let len = dx * dx + dz * dz;
            if len == 0 {
                continue;
            }
            let u = i64::from(2 * (x - a[0]) + 1);
            let v = i64::from(2 * (z - a[1]) + 1);
            let dot = (u * dx + v * dz).clamp(0, 2 * len);
            let d = u * u + v * v - dot * dot / len;
            if d < best {
                best = d;
                let length = len.isqrt();
                along = (dot / (2 * length) + 12) as u32;
            }
        }
    }
    along
}

// Keep all trim inside the wall. Paris support and breach detection
// distinguish masonry (43..=47) from wood, glass and iron (68, 74, 80..=83, 85).
fn facade(bay: u32, y: u32, h: u32, ground: bool, balcony: bool, stone: u8, style: u32) -> u8 {
    let pane = (bay % 24).abs_diff(12);
    let top = h.saturating_sub(4);
    let sill = if balcony { 1 } else { 5 };
    if ground && (bay % 120).abs_diff(60) <= 7 && y < top {
        return if y == 0 {
            TRIM
        } else if pane == 0 || y + 4 == top {
            IRON
        } else if y + 4 > top {
            74
        } else {
            68
        };
    }
    // Recessed shutter panels and stepped pediments alternate with
    // smooth ashlar. Never replace a window or the actual stair entrance.
    let moulding = if stone == TRIM { 45 } else { TRIM };
    if pane <= 5 && y >= sill && y < top {
        if pane == 0 || y + 5 == top || (ground && style == 1 && y == sill + 2) {
            IRON
        } else {
            74
        }
    } else if !ground && (7..=9).contains(&pane) && (sill..top).contains(&y) && style == 1 {
        if pane == 9 || y.is_multiple_of(3) {
            80
        } else {
            82
        }
    } else if style == 2 && pane <= 8 && y == top + (8 - pane) / 3 {
        moulding
    } else if style == 3 && pane >= 10 && y % 6 != 0 {
        moulding
    } else if (pane <= 6 && y + 1 >= sill && y <= top) || y == 0 || y + 2 == h {
        TRIM
    } else if ground && y.is_multiple_of(5) {
        43
    } else {
        stone
    }
}

/// Emit occupied cells only. Height includes the roof. The lightweight
/// variant retains the same silhouette and omits the interior structure.
pub(super) fn raster(
    outer: &[[i32; 2]],
    holes: &[Vec<[i32; 2]>],
    height: u32,
    seed: u32,
    detail: bool,
    mut put: impl FnMut(u32, u32, u32, u8),
) -> Option<[u32; 4]> {
    if height == 0 || outer.len() < 3 {
        return None;
    }
    let bounds = |axis: usize| {
        outer.iter().fold((6000, 2000), |(lo, hi), v| {
            (lo.min(v[axis]).max(2000), hi.max(v[axis]).min(6000))
        })
    };
    let (left, right) = bounds(0);
    let (near, far) = bounds(1);
    if left >= right || near >= far {
        return None;
    }
    let w = (right - left) as usize + 2;
    let mut mask = vec![0; w * ((far - near) as usize + 2)];
    let mut xs = Vec::new();
    for z in near..far {
        let start = (z - near + 1) as usize * w + 1;
        let line = &mut mask[start..start + w - 2];
        spans(outer, z, left, line, 16000, &mut xs);
        for hole in holes {
            spans(hole, z, left, line, 0, &mut xs);
        }
    }
    distance(&mut mask, w);
    let depth = |d: u16| u32::from(d.saturating_sub(3)) / 3;
    let pitch = |r: u32| (2 * r.min(9) + r.saturating_sub(9) / 4).min((height / 4).min(30));
    let (centre, &clearance) = mask.iter().enumerate().max_by_key(|&(_, d)| *d)?;
    let max_depth = depth(clearance);
    let eaves = height - 1 - pitch(max_depth);
    let floors = ((eaves + 13) / 27).max(1);
    // A 20 x 56 core plus the recessed facade fits inside a chamfer
    // radius of 120 (28*3 + 10 + 20). Never bridge a courtyard.
    let stairs = (detail && floors >= 2 && clearance >= 120).then(|| {
        let x = (left - 1) as u32 + (centre % w) as u32 - 10;
        let z = (near - 1) as u32 + (centre / w) as u32 - 28;
        [x, z, eaves, floors]
    });
    let stone = [45, 46, 47, 44][seed as usize % 4];
    let slate = 81 + (seed / 4 % 3) as u8;
    let style = seed / 3 % 4;
    let crown = pitch(max_depth);
    let mansard = floors >= 3 && crown >= 18;
    for (i, &d) in mask.iter().enumerate() {
        if d == 0 {
            continue;
        }
        let x = (left - 1) as u32 + (i % w) as u32;
        let z = (near - 1) as u32 + (i / w) as u32;
        let r = depth(d);
        let wall = d <= 4;
        let setback = max_depth >= 14 && floors >= 3;
        let back = (18..=20).contains(&d);
        let roof_band = mansard && (2..=8).contains(&r);
        let bay = if wall || (setback && back) || roof_band {
            frontage(outer, holes, x as i32, z as i32)
        } else {
            0
        };
        let u = (x - left as u32) % 48;
        let v = (z - near as u32) % 48;
        let (core, hall, entrance) = if let Some([a, b, ..]) = stairs {
            let dx = x.wrapping_sub(a);
            let dz = z.wrapping_sub(b);
            (
                dx < 20 && dz < 44,
                (a - 5..a + 25).contains(&x) && (b - 3..b + 56).contains(&z),
                (4..16).contains(&dx) && z >= b + 44,
            )
        } else {
            (false, false, false)
        };
        let partition = detail
            && !hall
            && ((u == 24 && !(4..14).contains(&v)) || (v == 24 && !(4..14).contains(&u)));
        let levels = if detail || wall || (setback && d <= 20) {
            floors
        } else {
            0
        };
        for level in 0..levels {
            let start = level * eaves / floors;
            let h = (level + 1) * eaves / floors - start;
            let balcony = setback && (level == 1 || level + 1 == floors);
            let base = BASE + start;
            let facade_cell = if balcony { back } else { wall };
            if core {
                if level == 0 {
                    put(x, base, z, 43);
                }
                if level + 1 < floors {
                    let [a, b, ..] = stairs?;
                    let j = z - b;
                    let mid = h / 2;
                    // Two 1.25 m flights with solid risers for swept feet.
                    let rise = if j < 10 {
                        mid
                    } else if x < a + 10 {
                        ((44 - j) * mid).div_ceil(34)
                    } else {
                        mid + ((j - 9) * (h - mid)).div_ceil(34)
                    };
                    for dy in rise.saturating_sub(2).max(1)..=rise {
                        put(x, base + dy, z, 43);
                    }
                }
            } else if level == 0 && entrance {
                put(x, base, z, 43);
                if wall {
                    for dy in 18..h {
                        put(x, base + dy, z, stone);
                    }
                }
            } else if facade_cell {
                for y in 0..h {
                    put(
                        x,
                        base + y,
                        z,
                        facade(bay, y, h, level == 0, balcony, stone, style),
                    );
                }
            } else if balcony && d < 18 {
                put(x, base, z, TRIM);
                if wall {
                    put(x, base + 8, z, IRON);
                    if bay.is_multiple_of(3) {
                        for y in 1..8 {
                            put(x, base + y, z, IRON);
                        }
                    }
                }
            } else if partition {
                for y in 0..h {
                    put(x, base + y, z, 45);
                }
            } else if stairs.is_some()
                || (level > 0 && (detail || (d <= 20 && setback && level == 2)))
            {
                put(x, base, z, 43);
            }
        }
        let ridge = pitch(r);
        let lowest = pitch(r.saturating_sub(1));
        if setback && d <= 20 && lowest > 0 {
            put(x, BASE + eaves, z, TRIM);
        }
        for y in lowest..=ridge {
            let mat = if wall {
                TRIM
            } else if (x + z).is_multiple_of(12) {
                85
            } else {
                slate
            };
            put(x, BASE + eaves + y, z, mat);
        }
        if roof_band {
            // Keep the original roof membrane, courtyard mask and surveyed
            // ridge height. Dormers are empty shells over the steep slope.
            let pane = (bay % 24).abs_diff(12);
            let flue = (bay % 120).abs_diff(24);
            let at = BASE + eaves;
            if pane <= 5 && (style != 3 || (bay / 24).is_multiple_of(2)) {
                let cap = if style % 2 == 0 { 17 - pane / 2 } else { 15 };
                if r == 2 || pane == 5 {
                    for y in ridge + 1..cap {
                        let m = if pane >= 4 || !(7..14).contains(&y) {
                            TRIM
                        } else if pane == 0 || y == 11 {
                            IRON
                        } else {
                            74
                        };
                        put(x, at + y, z, m);
                    }
                }
                // Two courses connect the stepped cap to the sloping roof.
                for y in (cap - 1).max(ridge + 1)..=cap {
                    put(x, at + y, z, if y == cap { slate } else { TRIM });
                }
            } else if flue <= 3 && r >= 6 && crown >= 22 {
                // Paired zinc flues with a shared coping.
                for y in ridge + 1..=20 {
                    put(x, at + y, z, if y == 20 { TRIM } else { 45 });
                }
                if flue == 2 && r == 7 {
                    for y in 21..=crown.min(24) {
                        put(x, at + y, z, IRON);
                    }
                }
            }
        }
    }
    stairs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        map::district::Scenery,
        movement::{self, Body, Mobility, indoor::Local},
        raycast::Grid,
    };

    struct House(Scenery);
    impl Grid for House {
        fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
            if y == 64 { 43 } else { self.0.at(x, y, z) }
        }
    }

    #[test]
    fn roof_variants_keep_height_and_stairs() {
        let mut sites = Vec::new();
        let mut profiles = Vec::new();
        for seed in [0, 3, 6, 9] {
            let mut row = [0; 128];
            let site = raster(
                &[[2100, 2100], [2228, 2100], [2228, 2228], [2100, 2228]],
                &[],
                160,
                seed,
                true,
                |x, y, z, _| {
                    assert!(y < BASE + 160);
                    if z == 2102 {
                        row[(x - 2100) as usize] = y;
                    }
                },
            )
            .unwrap();
            sites.push(site);
            profiles.push(row);
        }
        assert!(sites.iter().all(|s| *s == sites[0]));
        assert!(profiles[0][24] > profiles[1][24]);
        assert!(profiles[1][24] > profiles[3][24]);
    }

    #[test]
    fn paris_squad_clears_landing() {
        let mut grid = House(Scenery::default());
        let [x, z, eaves, floors] = raster(
            &[[2100, 2100], [2200, 2100], [2200, 2200], [2100, 2200]],
            &[],
            110,
            0,
            true,
            |x, y, z, m| grid.0.block(x, y, z, m),
        )
        .unwrap();
        let sites = [[x, z, BASE, eaves, floors, 0]];
        let landing = [x + 10, BASE + 1 + eaves / floors, z + 49];
        const N: usize = crate::battle::STAIR_GROUP_LIMIT;
        let play = |workers| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let mut men: [Body; N] = std::array::from_fn(|i| {
                Body::new(
                    Mobility::Infantry,
                    [x + 10, BASE, 2206 + 8 * i as u32].map(f64::from),
                )
            });
            let mut tasks: [Local; N] = std::array::from_fn(|_| Local::new(landing.map(f64::from)));
            let mut posts = [None; N];
            for tick in 0..1000 {
                for (i, (task, b)) in tasks.iter_mut().zip(&mut men).enumerate() {
                    if tick < u32::from(Local::paris_delay(i as u32)) || task.arrived {
                        continue;
                    }
                    if task.at_exit() && posts[i].is_none() {
                        let post = task
                            .paris_post(&grid, landing, |p| posts.contains(&Some(p)))
                            .unwrap();
                        posts[i] = Some(post);
                    }
                    task.paris_portals(*b, &sites);
                    task.plan_towers(&grid, 0, *b, &[]);
                    task.follow(b);
                    assert!(!task.trapped && !task.limited, "{i} {:?}", b.position);
                }
                movement::advance(&pool, &grid, &mut men).unwrap();
                if tasks.iter().all(|t| t.arrived) {
                    for (i, b) in men.iter().enumerate() {
                        let [a, h, c] = posts[i].unwrap().map(f64::from);
                        let [px, py, pz] = b.position;
                        assert_eq!(py, h);
                        assert!((px - a).abs() <= 1. && (pz - c).abs() <= 1.);
                        assert!(pz < f64::from(z + 44));
                    }
                    return (tick, men.map(|b| b.position));
                }
            }
            panic!("stalled {:?}", men.map(|b| b.position));
        };
        assert_eq!(play(1), play(8));
    }

    #[test]
    fn paris_switchback_round_trip() {
        let mut grid = House(Scenery::default());
        let [x, z, eaves, floors] = raster(
            &[[2100, 2100], [2200, 2100], [2200, 2200], [2100, 2200]],
            &[],
            110,
            0,
            true,
            |x, y, z, m| grid.0.block(x, y, z, m),
        )
        .unwrap();
        let sites = [[x, z, BASE, eaves, floors, 0]];
        let door = [x + 10, BASE, 2206].map(f64::from);
        let mut b = Body::new(Mobility::Infantry, door);
        for target in [
            [x + 10, BASE + 1 + 2 * eaves / floors, z + 49].map(f64::from),
            door,
        ] {
            let mut task = Local::new(target);
            for _ in 0..1200 {
                task.paris_portals(b, &sites);
                task.plan_towers(&grid, 0, b, &[]);
                task.follow(&mut b);
                if task.arrived {
                    break;
                }
                assert!(!task.trapped && !task.limited, "{:?}", b.position);
                b = movement::plan(&grid, grid.dimensions().unwrap(), b);
            }
            assert!(task.arrived);
            assert_eq!(b.position[1], target[1]);
        }
    }
}
