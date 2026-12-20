//! Occupied square towers. Local Y=0 is the first air cell above the site.
//! Emit only solid runs, once per voxel, without a temporary building volume.

mod estate;

#[derive(Clone, Copy)]
enum Recipe {
    Legacy,
    Office,
    Estate(u8),
}

pub(super) fn estate(
    put: &mut impl FnMut(u32, u32, u32, u8),
    x: u32,
    z: u32,
    w: u32,
    base: u32,
    h: u32,
    kind: u8,
) {
    assert!((1..=4).contains(&kind) && (96..=160).contains(&w) && h.is_multiple_of(32));
    build(put, x, z, w, base, h, Recipe::Estate(kind));
}

pub(super) fn interior(
    put: &mut impl FnMut(u32, u32, u32, u8),
    x: u32,
    z: u32,
    w: u32,
    base: u32,
    h: u32,
) {
    build(put, x, z, w, base, h, Recipe::Office);
}

pub(super) fn legacy(
    put: &mut impl FnMut(u32, u32, u32, u8),
    x: u32,
    z: u32,
    w: u32,
    base: u32,
    h: u32,
) {
    build(put, x, z, w, base, h, Recipe::Legacy);
}

// Depth is measured inward. A second layer around the opening joins
// recessed steel casements to the masonry without doubling the whole wall.
fn facade(i: u32, r: u32, w: u32, lobby: bool, level: u32) -> (Option<u8>, Option<u8>) {
    let d = i.min(w - 1 - i);
    let center = w / 2;
    if lobby && (center - 11..center + 11).contains(&i) {
        if r < 20 {
            return if (center - 8..center + 8).contains(&i) {
                (None, None)
            } else {
                (Some(if r.is_multiple_of(5) { 48 } else { 43 }), Some(61))
            };
        }
        if r <= 26 {
            let m = match r {
                20 | 25 | 26 => 43,
                21 | 24 => 61,
                _ if i.is_multiple_of(4) || !(center - 8..center + 8).contains(&i) => 61,
                _ => 74,
            };
            return (Some(m), None);
        }
    }
    // Symmetric bays with a double-width masonry pier at the centre.
    let bays = (center - 4) / 18;
    let margin = center - bays * 18;
    let u = d.saturating_sub(margin) % 18;
    if d >= margin && (1..=15).contains(&u) && (7..=24).contains(&r) {
        if u == 1 || u == 15 || r == 7 || r == 24 {
            let stone = match r {
                7 | 24 => 43,
                _ => 52,
            };
            return (Some(stone), Some(if r == 7 { 44 } else { 81 }));
        }
        let frame = matches!(u, 2 | 8 | 14) || matches!(r, 8 | 19 | 23);
        return (None, Some(if frame { 80 } else { 74 }));
    }
    if r == 6 && d >= margin && u <= 16 {
        return (Some(42), Some(41));
    }
    let m = match r {
        0..=2 => 48,
        3 | 28 => 41,
        29 | 30 => 49,
        25 if d >= margin && u <= 16 => 42,
        _ if d < 4 + (r / 3 % 2) * 2 => {
            if r.is_multiple_of(3) {
                41
            } else {
                43
            }
        }
        _ => {
            let bond = (i + r % 2 * 2) / 4;
            [53, 54, 54, 55, 53, 54, 52][((bond * 3 + r + level) % 7) as usize]
        }
    };
    (Some(m), None)
}

// Flush roof finish. Keep the 14x14 structural panels around piers
// and their full thickness intact, even at the 512 m height limit.
fn roofing(i: u32, j: u32, w: u32) -> u8 {
    let x = i.min(w - 1 - i);
    let z = j.min(w - 1 - j);
    match x.min(z) {
        0 => 44,
        1 => 41,
        2 => 80,
        _ if x < 17 && z < 17 => 46,
        _ if (18..=29).contains(&i) && (18..=41).contains(&j) => {
            if matches!(i, 18 | 29) || (j - 18) % 6 <= 1 {
                82
            } else {
                74
            }
        }
        _ if i.is_multiple_of(12) || j.is_multiple_of(24) => 46,
        _ => 47,
    }
}

// North-facing writing desks with tucked chairs, east service room
// shelving. Leave both stair landings, lobby and pier panels unobstructed.
fn furniture(cell: &mut impl FnMut(u32, u32, u32, u8), w: u32, start: u32) {
    for x in (40..=w - 38).step_by(22) {
        let z = 4 + (start / 32 + x / 22) % 2 * 2;
        for i in 0..14 {
            for j in 0..7 {
                cell(x + i, start + 5, z + j, if j == 6 { 69 } else { 71 });
                if matches!(i, 0 | 13) && matches!(j, 0 | 6) {
                    for r in 0..5 {
                        cell(x + i, start + r, z + j, 61);
                    }
                }
            }
        }
        // A folded field map and two bound folios. One voxel is 125 mm,
        // so the paper stack uses a pale wood proxy rather than a stone tile.
        for i in 5..10 {
            for j in 2..6 {
                cell(x + i, start + 6, z + j, if i == 7 { 66 } else { 67 });
            }
        }
        for i in 11..13 {
            for j in 1..4 {
                cell(x + i, start + 6, z + j, 68);
                cell(x + i, start + 7, z + j, if i == 11 { 69 } else { 73 });
            }
        }
        // Steel lamp base, neck and an enamel hood with a glass diffuser.
        for i in 1..4 {
            for j in 1..3 {
                cell(x + i, start + 6, z + j, 81);
            }
        }
        for r in 7..10 {
            cell(x + 2, start + r, z + 1, 82);
        }
        for i in 1..4 {
            for j in 1..4 {
                cell(x + i, start + 10, z + j, if i == 2 { 85 } else { 83 });
            }
        }
        cell(x + 2, start + 9, z + 3, 75);
        for i in 4..9 {
            for j in 7..12 {
                cell(x + i, start + 3, z + j, 70);
                if matches!(i, 4 | 8) && matches!(j, 7 | 11) {
                    for r in 0..3 {
                        cell(x + i, start + r, z + j, 61);
                    }
                }
            }
            for r in 4..8 {
                cell(x + i, start + r, z + 11, 69);
            }
        }
    }
    for z in [20, w - 32] {
        for j in 0u32..12 {
            for i in w - 6..w - 2 {
                for r in 0u32..=15 {
                    if matches!(j, 0 | 11) || r.is_multiple_of(5) || i == w - 3 {
                        cell(
                            i,
                            start + r,
                            z + j,
                            if r.is_multiple_of(5) { 71 } else { 68 },
                        );
                    } else if r % 5 <= 3 && i == w - 5 && !(j + r / 5).is_multiple_of(5) {
                        let row = r / 5;
                        let binding =
                            [72, 69, 73, 68, 70, 67, 69][((j + 3 * row + start / 32) % 7) as usize];
                        // Short folios alternate with tall ledgers; stamped spine bands.
                        if r % 5 < 3 || !(j + row).is_multiple_of(3) {
                            let band = r % 5 == 2 && j.is_multiple_of(2);
                            cell(i, start + r, z + j, if band { 67 } else { binding });
                        }
                    }
                }
            }
        }
    }
}

fn build(
    put: &mut impl FnMut(u32, u32, u32, u8),
    x: u32,
    z: u32,
    w: u32,
    base: u32,
    h: u32,
    recipe: Recipe,
) {
    assert!((64..=160).contains(&w) && (32..=4096).contains(&h));
    let detailed = matches!(recipe, Recipe::Office);
    let mut cell = |i: u32, y: u32, j: u32, m: u8| put(x + i, base + y, z + j, m);
    for start in (0..h).step_by(32) {
        let roof = (start + 31).min(h - 1);
        let stairs = h - start >= 64;
        let estate_top = matches!(recipe, Recipe::Estate(_)) && !stairs;
        if let Recipe::Estate(kind) = recipe {
            estate::walls(&mut cell, w, start, kind, !stairs);
            estate::furnish(&mut cell, w, start, kind);
            if !stairs {
                estate::roof(&mut cell, w, start, kind);
            }
        }
        if !estate_top {
            // The upper floor is the ceiling of the lower room. A short
            // remainder is a closed service cap, never a low walkable room.
            for j in 0..w {
                for i in 0..w {
                    if !stairs || !(14..34).contains(&i) || !(14..46).contains(&j) {
                        cell(
                            i,
                            roof,
                            j,
                            if detailed && roof == h - 1 {
                                roofing(i, j, w)
                            } else {
                                46
                            },
                        );
                    }
                }
            }
        }
        for y in start..roof {
            let r = y - start;
            if detailed {
                for i in 0..w {
                    let (outer, inner) = facade(i, r, w, false, start / 32);
                    let (front, recess) = if start == 0 {
                        facade(i, r, w, true, 0)
                    } else {
                        (outer, inner)
                    };
                    // The partition itself closes the back of this jamb.
                    if i == w - 19 {
                        cell(i, y, 0, outer.or(inner).unwrap());
                        if let Some(m) = front.or(recess) {
                            cell(i, y, w - 1, m);
                        }
                    } else {
                        if let Some(m) = outer {
                            cell(i, y, 0, m);
                        }
                        if let Some(m) = inner {
                            cell(i, y, 1, m);
                        }
                        if let Some(m) = front {
                            cell(i, y, w - 1, m);
                        }
                        if let Some(m) = recess {
                            cell(i, y, w - 2, m);
                        }
                    }
                    if (1..w - 1).contains(&i) {
                        if let Some(m) = outer {
                            cell(0, y, i, m);
                            cell(w - 1, y, i, m);
                        }
                        if let Some(m) = inner {
                            cell(1, y, i, m);
                            cell(w - 2, y, i, m);
                        }
                    }
                }
            } else if matches!(recipe, Recipe::Legacy) {
                // Glazing, mullions, sill and spandrel. The south entrance
                // is 2 m wide with a clear height of 2.5 m.
                let face = |i: u32| {
                    if (8..24).contains(&r) && i >= 4 && i < w - 4 && i % 12 >= 2 {
                        if r == 19 { 83 } else { 74 }
                    } else if !(3..28).contains(&r) {
                        46
                    } else {
                        54
                    }
                };
                for i in 0..w {
                    cell(i, y, 0, face(i));
                    if y >= 20 || !(w / 2 - 8..w / 2 + 8).contains(&i) {
                        cell(i, y, w - 1, face(i));
                    }
                }
                for j in 1..w - 1 {
                    cell(0, y, j, face(j));
                    cell(w - 1, y, j, face(j));
                }
            }
            for a in [8, w - 12] {
                for b in [8, w - 12] {
                    for i in a..a + 4 {
                        for j in b..b + 4 {
                            cell(i, y, j, 42);
                        }
                    }
                }
            }
            // Leave a continuous approach to the stair landing from the lobby.
            if estate_top && r > 20 {
                continue;
            }
            for j in 1..w - 1 {
                if r >= 20 || !(w / 2 - 5..w / 2 + 5).contains(&j) {
                    cell(w - 19, y, j, if r == 20 { 61 } else { 68 });
                }
            }
        }
        if detailed && w >= 96 && roof - start > 15 {
            furniture(&mut cell, w, start);
        }
        if stairs {
            // Two 1.25 m clear flights. Rise 125 mm per 250 mm of run.
            // Give the sweep around the infantry's feet solid risers,
            // including where the second flight joins the upper slab.
            for j in 14..46 {
                for i in 14..34 {
                    let level: u32 = if i < 24 {
                        (45 - j) / 2
                    } else {
                        16 + (j - 14) / 2
                    };
                    for dy in level.saturating_sub(2)..=level {
                        cell(i, start + dy, j, if dy == level { 44 } else { 43 });
                    }
                }
            }
            for j in 5..14 {
                for i in 14..34 {
                    for dy in 13..=15 {
                        cell(i, start + dy, j, 44);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        movement::{self, Body, Mobility, Motion},
        vox_loader::Model,
    };

    #[test]
    fn furnished_rooms_leave_approach_and_pier_panels_clear() {
        for w in [96, 127, 128, 160] {
            let mut cells = vec![0; (w * w * 64) as usize];
            let pos = |i: u32, y: u32, j: u32| (i + w * (j + w * y)) as usize;
            interior(
                &mut |i, y, j, m| {
                    assert!(i < w && y < 64 && j < w);
                    assert_eq!(cells[pos(i, y, j)], 0, "overlap {i},{y},{j}");
                    cells[pos(i, y, j)] = m;
                    if y % 32 == 31
                        && i.min(w - 1 - i) < 17
                        && j.min(w - 1 - j) < 17
                        && i.min(w - 1 - i) >= 3
                        && j.min(w - 1 - j) >= 3
                    {
                        assert_eq!(m, 46);
                    }
                },
                0,
                0,
                w,
                0,
                64,
            );
            assert_eq!(cells[pos(40, 5, 6)], 71);
            assert_eq!(cells[pos(42, 10, 8)], 85);
            assert_eq!(cells[pos(45, 6, 8)], 67);
            assert_eq!(cells[pos(52, 7, 7)], 73);
            assert_eq!(cells[pos(w - 3, 1, 20)], 68);
            assert_eq!(cells[pos(20, 63, 21)], 74);
            for y in 0..20 {
                for i in w / 2 - 8..w / 2 + 8 {
                    for j in 48..w {
                        assert_eq!(cells[pos(i, y, j)], 0);
                    }
                }
            }
            assert!((0..w).any(|i| cells[pos(i, 12, 0)] == 0 && cells[pos(i, 12, 1)] == 74));
        }
    }

    #[test]
    fn infantry_climbs_and_descends_both_flights() {
        let mut grid = Model {
            size: [64, 97, 64],
            cells: vec![0; 64 * 97 * 64],
        };
        for z in 0..64 {
            grid.cells[z * 97 * 64..z * 97 * 64 + 64].fill(2);
        }
        interior(
            &mut |x, y, z, m| {
                assert!(x < 64 && z < 64 && (1..=96).contains(&y) && m > 1);
                let p = &mut grid.cells[(x + 64 * (y + 97 * z)) as usize];
                assert_eq!(*p, 0, "double write at {x},{y},{z}");
                *p = m;
            },
            0,
            0,
            64,
            1,
            96,
        );
        let mut body = Body::new(Mobility::Infantry, [19., 1., 49.]);
        for (x, y, z) in [
            (19., 17., 9.),
            (29., 17., 9.),
            (29., 33., 49.),
            (19., 33., 49.),
            (19., 49., 9.),
            (29., 49., 9.),
            (29., 65., 49.),
            (29., 49., 9.),
            (19., 49., 9.),
            (19., 33., 49.),
        ] {
            body.order([x, z]);
            for _ in 0..180 {
                body = movement::plan(&grid, grid.size, body);
                if body.motion != Motion::Moving {
                    break;
                }
            }
            assert_eq!(body.position, [x, y, z]);
        }
    }

    #[test]
    fn maximum_tower_keeps_door_clear_and_roof_closed() {
        let mut roof = 0;
        let mut count = 0;
        interior(
            &mut |x, y, z, _| {
                assert!(
                    (100..260).contains(&x) && (200..360).contains(&z) && (512..4608).contains(&y)
                );
                assert!(z != 359 || !(172..188).contains(&x) || y >= 532);
                if y == 4607 {
                    roof += 1;
                }
                count += 1;
            },
            100,
            200,
            160,
            512,
            4096,
        );
        assert_eq!(roof, 160 * 160);
        assert!(count < 8_000_000);
    }
}
