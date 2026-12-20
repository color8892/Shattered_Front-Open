//! Local voxel recipes. All roofs stay within the last 4 m storey.
type Emit<'a> = dyn FnMut(u32, u32, u32, u8) + 'a;

// Height above the top storey's walking surface. Keep full-height
// rectangular pier caps for the structural solver.
pub(super) fn height(x: u32, z: u32, w: u32, kind: u8) -> u32 {
    let dx = x.min(w - 1 - x);
    let dz = z.min(w - 1 - z);
    if dx < 17 && dz < 17 {
        return 31;
    }
    match kind {
        1 => 21 + dx * 10 / ((w - 1) / 2),
        2 => 21 + (dx.min(dz) / 3).min(10),
        3 => 24 + dx * 7 / ((w - 1) / 2),
        _ => 22 + (z % 20) / 2,
    }
}

pub(super) fn roof(cell: &mut Emit<'_>, w: u32, base: u32, kind: u8) {
    for z in 0..w {
        for x in 0..w {
            let dx = x.min(w - 1 - x);
            let dz = z.min(w - 1 - z);
            let top = height(x, z, w, kind);
            let cap = dx < 17 && dz < 17;
            // Only bridge downward steps, never duplicate another roof cell.
            let mut low = top;
            if cap || kind == 4 {
                for (a, b) in [
                    (x.saturating_sub(1), z),
                    ((x + 1).min(w - 1), z),
                    (x, z.saturating_sub(1)),
                    (x, (z + 1).min(w - 1)),
                ] {
                    low = low.min(height(a, b, w, kind));
                }
            } else {
                low = (top - 1).max(21);
            }
            if dx.min(dz) == 0 {
                low = 21;
            }
            for y in low..=top {
                let m = if cap {
                    if y == 31 && dx.min(dz) >= 3 {
                        46
                    } else if dx.min(dz) < 2 {
                        48
                    } else {
                        51
                    }
                } else if kind == 4 && z % 20 >= 18 && y < top {
                    if x.is_multiple_of(8) || y == 23 || y == 29 {
                        81
                    } else {
                        74
                    }
                } else if y < top {
                    if kind < 3 { 62 } else { 81 }
                } else {
                    match kind {
                        1 if top == 31 => 54,
                        1 => [55, 56, 56, 57, 55][((z / 3 + dx / 4) % 5) as usize],
                        2 if dx == dz || top == 31 => 81,
                        2 => [82, 83, 82, 84][((x / 4 + z / 6) % 4) as usize],
                        3 if (20..w - 20).contains(&z) && (6..11).contains(&(dx % 24)) => {
                            if z.is_multiple_of(10) { 81 } else { 75 }
                        }
                        3 => {
                            if z.is_multiple_of(4) {
                                49
                            } else {
                                50
                            }
                        }
                        _ => {
                            if x.is_multiple_of(8) || z % 20 == 19 {
                                81
                            } else {
                                83
                            }
                        }
                    }
                };
                cell(x, base + y, z, m);
            }
        }
    }
}

// Sash windows open at firing height on the west and south elevations.
fn facing(i: u32, r: u32, w: u32, kind: u8, south: bool, open: bool) -> Option<u8> {
    let d = i.min(w - 1 - i);
    let mid = w / 2;
    let frame = if kind < 3 { 61 } else { 81 };
    if south && (mid - 12..mid + 12).contains(&i) {
        if (mid - 8..mid + 8).contains(&i) && r < 20 {
            return None;
        }
        if r == 20 || (r < 20 && kind >= 3) {
            return Some(frame);
        }
        if r < 20 {
            return Some(if r.is_multiple_of(4) { 43 } else { 41 });
        }
    }
    let u = d.saturating_sub(18) % 20;
    if d >= 18 && (4..16).contains(&u) && (7..20).contains(&r) {
        if matches!(u, 4 | 15) || matches!(r, 7 | 8 | 15 | 19) || (r > 15 && u == 10) {
            return Some(frame);
        }
        if open && (9..15).contains(&r) {
            return None;
        }
        return Some(74);
    }
    let m = match (kind, r) {
        (_, 0..=2) => 48,
        (_, 6) if d >= 18 && (3..17).contains(&u) => 43,
        (1, _) if d.is_multiple_of(10) || matches!(r, 3 | 20 | 27) || d < 3 => 62,
        (1, _) => 44,
        (2, _) if d < 4 || matches!(r, 3 | 20 | 29) => 43,
        (2, _) => [54, 55, 56][((i / 4 + r) % 3) as usize],
        (_, _) if d < 3 || d % 20 < 2 || matches!(r, 3 | 20 | 28) => 81,
        (3, _) if r > 6 => {
            if i.is_multiple_of(4) {
                82
            } else {
                84
            }
        }
        _ => [53, 54, 55, 54][((i / 3 + r) % 4) as usize],
    };
    Some(m)
}

pub(super) fn walls(cell: &mut Emit<'_>, w: u32, start: u32, kind: u8, last: bool) {
    for i in 0..w {
        for (side, (x, z, front, open)) in [
            (i, 0, false, false),
            (i, w - 1, true, true),
            (0, i, false, true),
            (w - 1, i, false, false),
        ]
        .into_iter()
        .enumerate()
        {
            if (i == 0 || i == w - 1) && side >= 2 {
                continue;
            }
            let end = if last { 21 } else { 31 };
            for r in 0..end {
                if let Some(m) = facing(i, r, w, kind, front && start == 0, open) {
                    // Recess the glazing a cell behind the sill and jambs.
                    // Keep the partition's two end columns flush.
                    let inset = (18..w - 18).contains(&i) && i != w - 19;
                    let (a, b) = match side {
                        0 => (x, 1),
                        1 => (x, w - 2),
                        2 => (1, z),
                        _ => (w - 2, z),
                    };
                    if m == 74 && inset {
                        cell(a, start + r, b, m);
                    } else {
                        cell(x, start + r, z, m);
                        if inset && (r == 6 || (r == 19 && kind < 3)) {
                            cell(a, start + r, b, if kind == 1 { 63 } else { 41 });
                        }
                    }
                }
            }
        }
    }
}

// Props stay within the northern bays and the two utility alcoves,
// outside all stair portals, the full-width rally aisle and window posts.
pub(super) fn furnish(cell: &mut Emit<'_>, w: u32, start: u32, kind: u8) {
    let mut block = |[x, y, z]: [u32; 3], [sx, sy, sz]: [u32; 3], m: u8| {
        for i in x..x + sx {
            for j in z..z + sz {
                for r in y..y + sy {
                    cell(i, start + r, j, m);
                }
            }
        }
    };
    for x in (40..=w - 38).step_by(20) {
        let z = 4 + (start / 32 + x / 20) % 2 * 2;
        match kind {
            1 => {
                // Plank table with two trestles and a bench
                for i in [1, 11] {
                    block([x + i, 0, z + 1], [2, 5, 6], 62);
                }
                block([x, 5, z], [14, 1, 8], 67);
                block([x + 5, 6, z + 3], [4, 1, 3], 44);
                for i in [1, 10] {
                    block([x + i, 0, z + 10], [2, 3, 3], 63);
                }
                block([x, 3, z + 10], [14, 1, 3], 66);
            }
            2 => {
                // Bed frame, pillow and folded blanket
                block([x, 0, z], [10, 3, 16], 63);
                block([x, 3, z], [10, 5, 1], 62);
                block([x, 3, z + 1], [10, 1, 15], 45);
                block([x + 1, 4, z + 2], [8, 1, 3], 44);
                block([x, 4, z + 6], [10, 1, 10], 84);
                block([x, 5, z + 6], [10, 1, 2], 85);
                block([x + 11, 0, z], [4, 5, 4], 70);
            }
            3 => {
                // Stacked shipping cases with battens and diagonal braces
                for i in [0, 8] {
                    for j in [0, 8] {
                        let count = 1 + ((i + j + x) / 8 + start / 32) % 2;
                        for y in (0..8 * count).step_by(8) {
                            block([x + i, y, z + j], [8, 8, 7], 65);
                            for k in 0..8 {
                                for l in 0..8 {
                                    if k == l || matches!(k, 0 | 7) || matches!(l, 0 | 7) {
                                        block([x + i + k, y + l, z + j + 7], [1; 3], 62);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {
                // Lathe, headstock, tailstock, spindle and handwheel
                for i in [0, 12] {
                    block([x + i, 0, z], [4, 6, 7], 82);
                }
                block([x, 6, z], [16, 1, 7], 48);
                block([x, 7, z], [5, 6, 7], 84);
                block([x + 13, 7, z + 1], [3, 5, 5], 83);
                block([x + 5, 9, z + 2], [8, 2, 2], 86);
                block([x + 1, 8, z + 7], [3, 3, 1], 81);
                block([x + 2, 9, z + 8], [1; 3], 59);
            }
        }
    }
    for z in [20, w - 34] {
        let x = w - 11;
        match kind {
            1 => {
                // masonry stove
                block([x, 0, z], [7, 7, 10], 48);
                block([x - 1, 1, z + 2], [1, 4, 6], 81);
                block([x + 3, 7, z + 3], [3, 14, 3], 53);
            }
            2 => {
                block([x, 0, z], [6, 15, 12], 63);
                for i in [0, 6] {
                    block([x - 1, 1, z + i], [1, 13, 5], 66);
                    block([x - 2, 6, z + i + 2], [1; 3], 81);
                }
            }
            _ => {
                for i in [0, 6] {
                    for j in [0, 11] {
                        block([x + i, 0, z + j], [1, 16, 1], 81);
                    }
                }
                for y in [1, 7, 13] {
                    block([x + 1, y, z], [5, 1, 12], 50);
                    for j in [1, 6] {
                        block(
                            [x + 1, y + 1, z + j],
                            [4, 4, 4],
                            if kind == 3 { 66 } else { 83 },
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::estate;
    #[test]
    fn four_occupied_estates_preserve_access_and_structure() {
        for (w, levels) in [(96, 1), (111, 2), (160, 2)] {
            let h = 32 * levels;
            let mut signatures = std::collections::BTreeSet::new();
            for kind in 1..=4 {
                let mut grid = vec![0; (w * w * h) as usize];
                let index = |x: u32, y: u32, z: u32| (x + w * (z + w * y)) as usize;
                estate(
                    &mut |x, y, z, m| {
                        assert!(x < w && z < w && y < h && m > 1);
                        let slot = &mut grid[index(x, y, z)];
                        assert_eq!(*slot, 0, "overlap {kind} at {x},{y},{z}");
                        *slot = m;
                    },
                    0,
                    0,
                    w,
                    0,
                    h,
                    kind,
                );
                let voxel = |x, y, z| grid[index(x, y, z)];
                for y in 0..20 {
                    for x in w / 2 - 8..w / 2 + 8 {
                        for z in 48..w {
                            assert_eq!(voxel(x, y, z), 0);
                        }
                    }
                }
                for floor in 0..levels {
                    let base = floor * 32;
                    assert_eq!(voxel(8, base + 31, 8), 46);
                    assert_eq!(voxel(8, base + 30, 8), 42);
                    assert_ne!(voxel(24, base + 4, w - 1), 0);
                    for y in 9..15 {
                        assert_eq!(voxel(24, base + y, w - 1), 0);
                    }
                }
                for i in 0..w {
                    for j in 0..w {
                        assert!((h - 11..h).any(|y| voxel(i, y, j) != 0));
                    }
                }
                assert!(signatures.insert((
                    voxel(40, 5, 6),
                    voxel(42, 4, 14),
                    voxel(43, 7, 10),
                    voxel(42, 6, 8)
                )));
            }
        }
    }
}
