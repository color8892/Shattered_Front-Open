//! Full-scale Art Deco skyline. Each tier ends at an exclusive local height.
//! The stepped terraces close the shell without filling the interior.
const X: i32 = 5104;
const Z: i32 = 1600;
const GROUND: i32 = 65;

#[derive(Clone, Copy)]
struct Tier {
    end: i32,
    w: i32,
    d: i32,
    bevel: i32,
}

impl Tier {
    const fn new(end: i32, w: i32, d: i32, bevel: i32) -> Self {
        Self { end, w, d, bevel }
    }
    // Half-width of a row centred on the seam between -1 and 0.
    fn span(self, z: i32) -> i32 {
        let v = z.max(-1 - z);
        if v >= self.d {
            0
        } else {
            self.w - (self.bevel + 1 + v - self.d).max(0)
        }
    }
}

// Podium, stepped shoulders, shaft, observation terraces, mooring mast, antenna.
// Dimensions are in 125 mm cells. The 381 m crown is followed by a 62 m aerial.
const TIERS: &[Tier] = &[
    Tier::new(174, 520, 228, 8),
    Tier::new(324, 472, 213, 14),
    Tier::new(504, 408, 204, 16),
    Tier::new(684, 342, 194, 20),
    Tier::new(834, 283, 186, 24),
    Tier::new(2130, 226, 178, 28),
    Tier::new(2260, 208, 165, 26),
    Tier::new(2360, 182, 151, 24),
    Tier::new(2440, 162, 134, 25),
    Tier::new(2510, 136, 115, 23),
    Tier::new(2560, 115, 100, 21),
    Tier::new(2600, 104, 97, 29),
    Tier::new(2636, 87, 83, 36),
    Tier::new(2664, 67, 67, 34),
    Tier::new(2704, 53, 53, 30),
    Tier::new(2750, 42, 42, 23),
    Tier::new(2920, 32, 32, 18),
    Tier::new(2980, 29, 29, 16),
    Tier::new(3020, 26, 26, 15),
    Tier::new(3048, 22, 22, 13),
    Tier::new(3180, 13, 13, 7),
    Tier::new(3320, 9, 9, 4),
    Tier::new(3460, 6, 6, 3),
    Tier::new(3544, 3, 3, 1),
];

fn facade(y: i32, u: i32, margin: i32, end: i32) -> u8 {
    if y >= 3048 {
        return if y % 56 < 4 || y >= 3540 { 84 } else { 80 };
    }
    if y >= 2600 {
        return if end - y <= 5 || y % 42 < 3 {
            84
        } else if u % 12 < 4 {
            46
        } else if y >= 2920 {
            75
        } else {
            82
        };
    }
    if y < 5 || end - y <= 4 {
        return 46;
    }
    if end - y <= 8 || margin < 8 {
        return 43;
    }
    // Dark bronze around the ground-floor entrance and storefront glass.
    if y < 64 {
        if u < 40 {
            return if y > 46 || u % 16 < 3 { 80 } else { 75 };
        }
        return if u % 32 < 23 && y < 42 { 74 } else { 43 };
    }
    // Continuous limestone piers separate recessed glass and metal spandrels.
    let bay = (u + 4) % 24;
    if bay < 8 {
        return if (u + 4) % 120 < 8 { 46 } else { 43 };
    }
    if !(10..22).contains(&bay) {
        return 48;
    }
    match (y - 64) % 30 {
        0..=3 => 46,
        4..=20 => {
            if (u / 24 + y / 30) % 7 == 0 {
                75
            } else {
                74
            }
        }
        _ => 80,
    }
}

pub(super) fn empire(put: &mut impl FnMut(u32, u32, u32, u8)) {
    let mut bottom = 0;
    for (i, &tier) in TIERS.iter().enumerate() {
        let next = TIERS.get(i + 1);
        for z in -tier.d..tier.d {
            let w = tier.span(z);
            let v = z.max(-1 - z);
            let outer = v == tier.d - 1;
            let inner = next.map_or(0, |t| t.span(z));
            for y in bottom..tier.end {
                let roof = y + 1 == tier.end;
                let hole = if outer {
                    0
                } else if roof {
                    inner.min(w - 1)
                } else {
                    w - 1
                };
                // Two disjoint ranges include both corners exactly once.
                for x in (-w..-hole).chain(hole..w) {
                    let u = x.max(-1 - x);
                    let m = if roof && !outer && u < w - 1 {
                        if y >= 3048 { 84 } else { 48 }
                    } else if outer {
                        facade(y, u, w - u, tier.end)
                    } else {
                        facade(y, v, tier.d - v, tier.end)
                    };
                    put((X + x) as u32, (GROUND + y) as u32, (Z + z) as u32, m);
                }
            }
        }
        bottom = tier.end;
    }
}
