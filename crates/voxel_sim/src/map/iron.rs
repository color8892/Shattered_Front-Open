//! One cell = 125 mm. Build one mirrored quarter in horizontal slices.
//! Only touched cells are visited during emission; crossing braces share joints.

const GIRDER: u8 = 82;
const TRIM: u8 = 83;
const SPAN: usize = 500;

struct Slice {
    cells: Vec<u8>,
    touched: Vec<usize>,
}

impl Slice {
    fn rect(&mut self, x: i32, z: i32, w: i32, d: i32, id: u8) {
        for v in z..z + d {
            for u in x..x + w {
                let i = v as usize * SPAN + u as usize;
                if self.cells[i] == 0 {
                    self.touched.push(i);
                }
                self.cells[i] = id;
            }
        }
    }
    // Four faces of a square frame. Offsets are measured from its centre.
    fn faces(&mut self, x: i32, z: i32, w: i32, d: i32, id: u8) {
        self.rect(x, z, w, d, id);
        self.rect(z, x, d, w, id);
    }
    fn ring(&mut self, edge: i32, depth: i32, id: u8) {
        self.faces(0, edge - depth, edge, depth, id);
    }
    fn emit(&mut self, y: u32, put: &mut impl FnMut(u32, u32, u32, u8)) {
        for i in self.touched.drain(..) {
            let u = (i % SPAN) as u32;
            let v = (i / SPAN) as u32;
            let m = std::mem::take(&mut self.cells[i]);
            for x in [3199 - u, 3200 + u] {
                for z in [1599 - v, 1600 + v] {
                    put(x, y, z, m);
                }
            }
        }
    }
}

// Outer leg envelope and width. Integer interpolation keeps the model
// byte-identical on different machines. Adjacent courses move at most one cell.
fn profile(y: i32) -> (i32, i32) {
    const POINTS: [(i32, i32, i32); 10] = [
        (0, 500, 124),
        (96, 446, 116),
        (256, 366, 102),
        (460, 280, 80),
        (656, 221, 67),
        (920, 157, 54),
        (1120, 122, 48),
        (1450, 86, 40),
        (1820, 60, 32),
        (2208, 39, 23),
    ];
    for p in POINTS.windows(2) {
        let (h, a, b) = p[0];
        let (end, c, d) = p[1];
        if y <= end {
            return (
                a - (a - c) * (y - h) / (end - h),
                b - (b - d) * (y - h) / (end - h),
            );
        }
    }
    (39, 23)
}

fn frame(s: &mut Slice, y: i32) {
    let (outer, w) = profile(y);
    let inner = outer - w;
    let gauge = if y < 460 {
        8
    } else if y < 920 {
        6
    } else {
        4
    };
    let period = if y < 920 { 80 } else { 64 };
    let phase = y % period;
    let offset = (w - 4) * phase / (period - 1);
    for p in [inner, outer - gauge] {
        for q in [inner, outer - gauge] {
            s.rect(p, q, gauge, gauge, GIRDER);
        }
        // Inner and outer faces of each leg carry opposing diagonals.
        for t in [inner + offset, outer - 4 - offset] {
            s.faces(t, p, 4, 3, TRIM);
        }
        if phase < 3 || y < 12 {
            s.faces(inner, p, w, gauge, GIRDER);
        }
    }

    // The ground-level opening under each face is clear. Use an inverse
    // parabola to rasterise the curved arch and the short suspenders above.
    if y < 460 {
        let chord = outer - w / 2;
        if y <= 335 {
            let a = ((320 - y).max(0) * 490).isqrt();
            let b = ((335 - y) * 490).isqrt().min(outer - 4);
            if a <= b {
                s.faces(a, chord, b - a + 1, 7, GIRDER);
            }
        }
        for u in (0..chord).step_by(24) {
            if y >= 320 - u * u / 490 {
                s.faces(u, chord, 3, 3, TRIM);
            }
        }
        if y >= 368 {
            let v = (y - 368) * 56 / 92;
            for u in (0..chord).step_by(56) {
                for p in [u + v, u + 56 - v] {
                    if p < chord {
                        s.faces(p, chord, 3, 3, GIRDER);
                    }
                }
            }
        }
        if matches!(y,366..=371|444..=452) {
            s.ring(chord + 5, 6, GIRDER);
        }
    } else if y >= 920 {
        // The upper shaft is laced across all four faces. Lower legs remain
        // open between the first and second galleries.
        let t = (y - 920) % 92;
        let u = inner * (2 * t - 91).abs() / 91;
        s.faces(u, outer - 4, 4, 4, TRIM);
        if t < 4 {
            s.ring(outer, 4, GIRDER);
        }
    } else if y >= 824 {
        let v = (y - 824) * 44 / 96;
        for u in (0..inner).step_by(44) {
            for p in [u + v, u + 44 - v] {
                if p < inner {
                    s.faces(p, outer - 5, 4, 4, TRIM);
                }
            }
        }
        if y < 830 {
            s.ring(outer, 5, GIRDER);
        }
    }
}

fn gallery(s: &mut Slice, y: i32, level: i32, half: i32, opening: i32) {
    let h = y - level;
    match h {
        -16..=-2 => {
            s.ring(half, 4, GIRDER);
            if h <= -14 {
                s.ring(half, 10, TRIM);
            }
        }
        -1..=0 => s.ring(half, half - opening, TRIM),
        1..=11 => {
            for u in (0..half).step_by(8) {
                s.faces(u, half - 2, 2, 2, GIRDER);
            }
            if h >= 10 {
                s.ring(half, 2, TRIM);
            }
            if opening > 0 {
                s.ring(opening + 2, 2, GIRDER);
            }
        }
        _ => {}
    }
    if (1..=28).contains(&h) {
        let edge = half - 22;
        let span = edge / 2;
        if h >= 26 || h <= 4 {
            s.faces(0, edge, span, 4, TRIM);
        } else {
            for u in (0..span).step_by(10) {
                s.faces(u, edge, 2, 3, GIRDER);
            }
        }
    }
}

/// The tower stands on y=65 and reaches y=2704 inclusive (330 m).
pub(super) fn eiffel(put: &mut impl FnMut(u32, u32, u32, u8)) {
    let mut s = Slice {
        cells: vec![0; SPAN * SPAN],
        touched: Vec::new(),
    };
    for y in 0..2640 {
        if y <= 2208 {
            frame(&mut s, y);
        }
        for (level, half, opening) in [(460, 290, 135), (920, 170, 58), (2208, 66, 0)] {
            if (level - 16..=level + 28).contains(&y) {
                gallery(&mut s, y, level, half, opening);
            }
        }
        if y > 2208 {
            let r = match y {
                2209..=2240 => 42,
                2241..=2290 => 28,
                2291..=2350 => 19,
                2351..=2420 => 12,
                2421..=2500 => 7,
                2501..=2570 => 4,
                _ => 2,
            };
            if matches!(y, 2240 | 2290 | 2350 | 2420 | 2500 | 2570) {
                s.rect(0, 0, r + 4, r + 4, TRIM);
            } else {
                s.ring(r, 2, GIRDER);
            }
        }
        s.emit(65 + y as u32, put);
    }
}

#[test]
fn full_scale_tower_bounds_and_clearance() {
    let mut count = 0;
    let mut lo = [u32::MAX; 3];
    let mut hi = [0; 3];
    let mut tip = false;
    eiffel(&mut |x, y, z, m| {
        assert!(m == GIRDER || m == TRIM);
        for (i, v) in [x, y, z].into_iter().enumerate() {
            lo[i] = lo[i].min(v);
            hi[i] = hi[i].max(v);
        }
        assert!(y >= 370 || x != 3200);
        tip |= (x, y, z) == (3200, 2704, 1600);
        count += 1;
    });
    assert_eq!(lo, [2700, 65, 1100]);
    assert_eq!(hi, [3699, 2704, 2099]);
    assert!(tip);
    assert!(count < 5_000_000, "tower has {count} cells");
}
