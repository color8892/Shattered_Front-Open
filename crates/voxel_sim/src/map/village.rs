//! Solid scenery for the open block southeast of the central crossing.
//! Emit exactly once per occupied cell; all entrances face the shared yard.

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Farm,
    Home,
    Depot,
    Mill,
}

use Style::*;

const LOTS: [(Style, u32, u32, i32, i32, i32); 4] = [
    (Farm, 4290, 4274, 26, 17, 20),
    (Home, 4380, 4274, 24, 19, 39),
    (Depot, 4290, 4380, 31, 23, 27),
    (Mill, 4380, 4380, 30, 24, 32),
];

pub(crate) fn houses(put: &mut impl FnMut(u32, u32, u32, u8)) {
    for (kind, cx, cz, w, d, eaves) in LOTS {
        let facing = if cz < 4300 { 1 } else { -1 };
        for z in -d - 2..=d + 2 {
            for x in -w - 2..=w + 2 {
                let a = x.abs();
                let b = z.abs();
                let inside = a <= w && b <= d;
                let front = z == d;
                let side = a == w;
                // Timber gable, hipped slate roof, barrel vault and three
                // north-light sawteeth. The upright faces are glazed.
                let bay = (x + w).rem_euclid(20);
                let rise = match kind {
                    Farm => (d + 2 - b) * 3 / 4,
                    Home => (d + 2 - b).min(w + 2 - a) * 2 / 3,
                    Depot => (625 - b * b) / 58,
                    Mill => bay / 2,
                };
                let top = eaves + rise;
                let stack = match kind {
                    Farm | Home => (x + 14).abs() <= 2 && (z + 4).abs() <= 2,
                    Mill => (x - 24).pow(2) + (z + 18).pow(2) <= 17,
                    Depot => false,
                };
                let cap = if kind == Mill { 66 } else { eaves + 19 };
                for y in 0..=if stack { cap } else { top } {
                    let id = if stack && y > 0 {
                        if y >= cap - 1 {
                            43
                        } else if kind == Mill && (y - 50).rem_euclid(8) < 3 {
                            45
                        } else {
                            54
                        }
                    } else if y >= top - 1 {
                        match kind {
                            Farm => {
                                if b == 0 {
                                    57
                                } else {
                                    53 + ((b / 2) % 3) as u8
                                }
                            }
                            Home => {
                                if a == w + 2 || b == d + 2 {
                                    44
                                } else {
                                    82
                                }
                            }
                            Depot => {
                                if x.rem_euclid(7) == 0 {
                                    85
                                } else {
                                    83
                                }
                            }
                            Mill => {
                                if bay == 19 {
                                    85
                                } else {
                                    81
                                }
                            }
                        }
                    } else if !inside {
                        continue;
                    } else if y == 0 {
                        43
                    } else if kind == Mill && bay == 19 && y >= eaves {
                        if z.rem_euclid(6) == 0 { 80 } else { 75 }
                    } else if side || b == d {
                        let u = if side { z.abs() } else { a };
                        let store = matches!(kind, Depot | Mill);
                        let lintel = if store { 23 } else { 17 };
                        let span = if store { 12 } else { 5 };
                        let level = if kind == Home { y % 19 } else { y };
                        let sill = match kind {
                            Depot => 18,
                            Mill => 10,
                            _ => 5,
                        };
                        let head = match kind {
                            Depot => 23,
                            Mill => 26,
                            _ => 14,
                        };
                        let pane = u.abs_diff(if side { 9 } else { w - 8 });
                        if front && a <= span && y <= lintel {
                            continue;
                        } else if front && a <= span + 2 && y <= lintel + 2 {
                            if store { 80 } else { 66 }
                        } else if side && b < d - 1 && kind == Mill && y >= eaves {
                            80
                        } else if u >= (if side { d } else { w }) - 1 || level < 2 || y == eaves - 2
                        {
                            if store { 42 } else { 63 }
                        } else if pane <= 4 && (sill - 1..=head + 1).contains(&level) {
                            if pane == 4 || level < sill || level > head {
                                44
                            } else if pane == 0 || level == (head + sill) / 2 {
                                80
                            } else {
                                74
                            }
                        } else {
                            match kind {
                                Farm => {
                                    if u % 12 == 0 || y == 15 {
                                        65
                                    } else {
                                        45
                                    }
                                }
                                Home => 53 + ((u / 6 + y / 3) % 4) as u8,
                                Depot => {
                                    if u % 6 == 0 {
                                        80
                                    } else {
                                        84
                                    }
                                }
                                Mill => {
                                    if u % 15 == 0 {
                                        42
                                    } else {
                                        56
                                    }
                                }
                            }
                        }
                    } else if kind == Home && y == 19 {
                        62
                    } else {
                        continue;
                    };
                    put(
                        cx.wrapping_add_signed(x),
                        64 + y as u32,
                        cz.wrapping_add_signed(z * facing),
                        id,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn village_fits_the_block_and_all_four_doors_open_to_the_yard() {
        let mut cells = std::collections::HashSet::new();
        houses(&mut |x, y, z, id| {
            assert!((4256..=4414).contains(&x) && (4252..=4406).contains(&z));
            assert!((64..=130).contains(&y) && id != 0);
            assert!(cells.insert((x, y, z)));
        });
        assert!(cells.len() < 150_000);
        for (_, x, z, _, d, _) in LOTS {
            let face = z.wrapping_add_signed(if z < 4300 { d } else { -d });
            assert!(cells.contains(&(x, 64, face)));
            assert!((65..=81).all(|y| !cells.contains(&(x, y, face))));
            assert!(cells.contains(&(x, 75, 2 * z - face)));
        }
    }
}
