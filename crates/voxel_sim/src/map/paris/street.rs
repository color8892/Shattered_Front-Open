//! Sidewalks and cast-iron lanterns on the surveyed street network.
use super::{ASPHALT, GRAVEL, HIGH, LOW, Map, Road, SIDE, Scenery};

pub(super) const WALK: i32 = 22;
const IRON: u8 = 80;
const GLASS: u8 = 75;

// Priorities combine with max, so every crossing remains asphalt.
pub(super) fn band(distance_sq: i64, radius: i32) -> u8 {
    let within = |offset: i32| distance_sq <= i64::from((radius + offset).pow(2));
    if within(0) {
        ASPHALT
    } else if within(2) {
        3
    } else if within(3) {
        2
    } else if within(WALK) {
        1
    } else {
        0
    }
}

pub(super) fn paving(x: usize, z: usize, band: u8) -> u8 {
    let row = z / 8;
    let u = x + 6 * (row % 2);
    match band {
        3 => GRAVEL + 3,
        2 => GRAVEL,
        _ if u.is_multiple_of(12) || z.is_multiple_of(8) => GRAVEL + 1,
        _ => GRAVEL + 2 + u8::from((u / 12 + row * 7).is_multiple_of(5)),
    }
}

fn lantern(s: &mut Scenery, x: u32, base: u32, z: u32) {
    for y in 1..=42 {
        let radius = match y {
            1..=2 | 38..=39 => 3,
            3..=6 | 32..=37 | 40 => 2,
            7..=9 | 30..=31 => 1,
            _ => 0,
        };
        for i in x - radius..=x + radius {
            for j in z - radius..=z + radius {
                let a = i.abs_diff(x);
                let b = j.abs_diff(z);
                let pane = (33..=37).contains(&y) && a.min(b) < 2;
                s.block(i, base + y, j, if pane { GLASS } else { IRON });
            }
        }
    }
}

pub(super) fn lamps(map: &Map, s: &mut Scenery, roads: &[Road]) {
    // Walk each polyline at 24 m intervals, carrying spacing through bends.
    const GAP: i32 = 192;
    let mut sites: Vec<(i32, i32)> = Vec::new();
    for road in roads {
        let mut along = GAP / 2;
        for pair in road.points.windows(2) {
            let [x, z] = pair[0];
            let dx = pair[1][0] - x;
            let dz = pair[1][1] - z;
            let len = (dx * dx + dz * dz).isqrt();
            if len == 0 {
                continue;
            }
            while along < len {
                for side in [-1, 1] {
                    let offset = side * (road.width / 2 + 9);
                    let a = x + (dx * along - dz * offset) / len;
                    let b = z + (dz * along + dx * offset) / len;
                    let inside = LOW as i32 + 32..HIGH as i32 - 32;
                    if !inside.contains(&a)
                        || !inside.contains(&b)
                        || sites
                            .iter()
                            .any(|&(i, j)| (a - i).pow(2) + (b - j).pow(2) < 64 * 64)
                    {
                        continue;
                    }
                    // Reject side streets within 4 m on either side of the post.
                    let junction = (-32..=32).step_by(4).any(|t| {
                        map.column((a + dx * t / len) as u32, (b + dz * t / len) as u32)
                            .material
                            == ASPHALT
                    });
                    let (u, v) = (a as u32, b as u32);
                    let ground = map.column(u, v).height;
                    let clear = !junction
                        && (u - 4..=u + 4).all(|i| {
                            (v - 4..=v + 4).all(|j| {
                                let c = map.column(i, j);
                                (14..=17).contains(&c.material)
                                    && c.height == ground
                                    && !s.tops.contains_key(&(i + SIDE * j))
                            })
                        });
                    if clear {
                        lantern(s, u, u32::from(ground), v);
                        sites.push((a, b));
                    }
                }
                along += GAP;
            }
            along -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_keeps_asphalt_and_lantern_fits_walk() {
        let curb = band(17 * 17, 16);
        assert_eq!(curb.max(band(16 * 16, 16)), ASPHALT);
        assert_ne!(paving(1, 1, curb), paving(1, 1, band(19 * 19, 16)));
        assert_eq!(band(39 * 39, 16), 0);
        let mut s = Scenery::default();
        lantern(&mut s, 3000, 112, 3000);
        assert_eq!(s.at(3000, 113, 3000), IRON);
        assert_eq!(s.at(3002, 147, 3000), GLASS);
        assert!(
            s.tops
                .keys()
                .all(|k| (k % SIDE).abs_diff(3000) <= 3 && (k / SIDE).abs_diff(3000) <= 3)
        );
    }
}
