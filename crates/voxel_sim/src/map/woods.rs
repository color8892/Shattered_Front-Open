//! A small copse behind the two western workshops. Baked at map creation only.
use super::{BASE_HEIGHT, GRASS};

const W: usize = 100;
const D: usize = 80;
const H: usize = 58;

fn grain(x: i32, y: i32, z: i32) -> u32 {
    let n = (x * 1837 + y * 7919 + z * 3571) as u32;
    let n = (n ^ (n >> 7)).wrapping_mul(0x85ebca6b);
    n ^ (n >> 16)
}

/// Emit each occupied cell once, with timber taking precedence over leaves.
/// Coordinates are in the reference map; the caller applies the terrain offset.
pub(crate) fn trees(put: &mut impl FnMut(u32, u32, u32, u8)) {
    let mut cells = vec![0u8; W * D * H];
    let mut paint = |x: i32, y: i32, z: i32, m: u8| {
        if (0..W as i32).contains(&x) && (0..H as i32).contains(&y) && (0..D as i32).contains(&z) {
            let slot = &mut cells[x as usize + W * (z as usize + D * y as usize)];
            *slot = (*slot).max(m);
        }
    };
    // Two irregular stands and a diagonal clearing. Small plants share the
    // same branched skeleton, but their skirt reaches the ground.
    for (x, z, h) in [
        (13, 16, 43),
        (36, 13, 34),
        (60, 19, 48),
        (86, 14, 39),
        (22, 38, 49),
        (43, 34, 37),
        (13, 64, 32),
        (49, 64, 42),
        (68, 51, 36),
        (87, 65, 46),
        (88, 36, 28),
        (8, 31, 7),
        (16, 30, 9),
        (29, 22, 5),
        (22, 56, 8),
        (30, 53, 6),
        (56, 30, 6),
        (65, 32, 9),
        (74, 28, 7),
        (42, 72, 8),
        (37, 67, 6),
        (75, 62, 7),
        (83, 55, 10),
        (91, 52, 6),
        (82, 41, 6),
        (59, 54, 9),
    ] {
        let shrub = h <= 10;
        let seed = grain(x, 0, z);
        let lean = if seed & 1 == 0 { 1 } else { -1 };
        let trunk = if shrub { 1 } else { h * 2 / 5 };
        let radius = if shrub { 3 } else { 5 + (seed % 2) as i32 };
        let top = h - radius;
        for y in 0..=top {
            let cx = x + lean * (y / 15);
            let r = if shrub || y > trunk + 6 {
                0
            } else if y < 3 {
                2
            } else {
                1
            };
            for dx in -r..=r {
                for dz in -r..=r {
                    if dx * dx + dz * dz <= r * r + 1 {
                        paint(
                            cx + dx,
                            y,
                            z + dz,
                            61 + (grain(dx + 3, 0, dz + 3) % 3) as u8,
                        );
                    }
                }
            }
        }
        for (i, (a, b)) in [(1, 0), (0, -1), (-1, 0), (0, 1), (0, 0)]
            .into_iter()
            .enumerate()
        {
            let rise = if i == 4 {
                top
            } else if shrub {
                h / 2
            } else {
                trunk + 6 + i as i32 * 2
            };
            let span = if i == 4 {
                0
            } else if shrub {
                2
            } else {
                6
            };
            let cx = x + lean * ((rise - span) / 15);
            for t in 0..=span {
                let y = rise - span + t;
                paint(cx + a * t, y, z + b * t, 62);
                if t > 0 {
                    paint(cx + a * t, y - 1, z + b * t, 62);
                }
            }
            let tall = if shrub { 3 } else { radius + 2 };
            for dy in -tall..=tall {
                for dz in -radius..=radius {
                    for dx in -radius..=radius {
                        let u = cx + a * span + dx;
                        let v = z + b * span + dz;
                        let y = rise + dy;
                        let d = 100 * (dx * dx + dz * dz) / (radius * radius)
                            + 100 * dy * dy / (tall * tall);
                        let scatter = grain(u / 2, y / 2, v / 2);
                        if d < 69 + (scatter % 46) as i32 {
                            let tone = (y * 5 / h + (scatter % 3) as i32).clamp(0, 7);
                            paint(u, y, v, GRASS + tone as u8);
                        }
                    }
                }
            }
        }
    }
    for (i, &material) in cells.iter().enumerate() {
        if material != 0 {
            put(
                3820 + (i % W) as u32,
                u32::from(BASE_HEIGHT) + (i / (W * D)) as u32,
                4120 + (i / W % D) as u32,
                material,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn woodland_preserves_workshop_and_street_clearance() {
        let mut count = 0;
        let mut trunk = false;
        let mut crown = false;
        trees(&mut |x, y, z, m| {
            assert!((3820..3920).contains(&x) && (4120..4200).contains(&z));
            assert!((64..122).contains(&y));
            trunk |= (x, y, z) == (3842, 64, 4158) && (61..=63).contains(&m);
            crown |= y > 104 && (24..=31).contains(&m);
            count += 1;
        });
        assert!(trunk && crown && (10000..80000).contains(&count));
    }
}
