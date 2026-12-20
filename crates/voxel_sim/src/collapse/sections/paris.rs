//! Paris has irregular footprints. Only follow actual masonry losses, within
//! one horizontal brick at a time, through the mutable damage grid.
use super::*;

const WIDTH: usize = 16;
const AREA: usize = WIDTH * WIDTH;
const BAND: u32 = 32;
const MAX_PENDING: usize = 256;

#[derive(Default, Hash)]
pub(super) struct Supports {
    // Minimum cut elevation per wall column. Coalesce repeated blasts.
    cuts: BTreeMap<[u32; 2], Box<[u32; AREA]>>,
    wave: Option<Wave>,
}

#[derive(Default, Clone, Copy, Hash)]
struct Column {
    start: u32,
    landing: u32,
    wall: bool,
}

#[derive(Hash)]
struct Wave {
    origin: [u32; 2],
    low: u32,
    columns: Box<[Column; AREA]>,
}

fn position([x, z]: [u32; 2], i: usize) -> [u32; 2] {
    [x + (i % WIDTH) as u32, z + (i / WIDTH) as u32]
}

// A local bending budget in masonry voxel equivalents. At unit span an
// intact bearing can carry one band; doubling the lever arm halves this.
// Read across brick boundaries but never enqueue the neighbouring building.
const MAX_SPAN: u32 = 8;
const DIRECTIONS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn bearing(grid: &impl Grid, [x, z]: [u32; 2], cut: u32, level: u32, (dx, dz): (i32, i32)) -> u32 {
    for span in 1..=MAX_SPAN {
        let a = x.wrapping_add_signed(dx * span as i32);
        let b = z.wrapping_add_signed(dz * span as i32);
        let solid = |h| matches!(grid.material([a, h, b]), 43..=47);
        if !solid(level) {
            break;
        }
        // Test down to the sill. Glazing or a second breach interrupts
        // transmission even if the course above it looks continuous.
        if (cut - 1..level).all(solid) {
            return BAND / span;
        }
    }
    0
}

fn overloaded(grid: &impl Grid, pos @ [x, z]: [u32; 2], cut: u32) -> bool {
    let mut weight = 0;
    let mut lintel = None;
    let mut floor = None;
    for h in cut + 4..(cut + 2 * BAND).min(HEIGHT) {
        match grid.material([x, h, z]) {
            AIR if weight == 0 => continue,
            43..=47 => {
                weight += 2;
                lintel.get_or_insert(h);
                // Paris slabs often end against a wall of another material.
                if floor.is_none()
                    && DIRECTIONS.iter().any(|&(dx, dz)| {
                        grid.material([x.wrapping_add_signed(dx), h, z.wrapping_add_signed(dz)])
                            == 43
                    })
                {
                    floor = Some(h);
                }
            }
            68 | 74 | 80..=83 | 85 => weight += 1,
            _ => break,
        }
    }
    // Count each direction once, even when two courses reach the same pier.
    let capacity: u32 = DIRECTIONS
        .into_iter()
        .map(|dir| {
            lintel
                .into_iter()
                .chain(floor.filter(|h| Some(*h) != lintel))
                .map(|h| bearing(grid, pos, cut, h, dir))
                .max()
                .unwrap_or_default()
        })
        .sum();
    weight > 2 * capacity
}

impl Supports {
    pub(super) fn active(&self) -> bool {
        self.wave.is_some() || !self.cuts.is_empty()
    }

    pub(super) fn impact(&mut self, edits: &[Edit]) {
        for e in edits {
            let [x, y, z] = e.voxel;
            if e.after != AIR || !matches!(e.before, 44..=47)
                || !(2000..6000).contains(&x) || !(2000..6000).contains(&z)
                || !(1..HEIGHT).contains(&y)
                // The central monument shares the stone palette.
                || (x.abs_diff(4021) <= 210 && z.abs_diff(4019) <= 170)
            {
                continue;
            }
            let key = [x & !15, z & !15];
            if self.cuts.len() >= MAX_PENDING && !self.cuts.contains_key(&key) {
                continue;
            }
            let heights = self
                .cuts
                .entry(key)
                .or_insert_with(|| Box::new([HEIGHT; AREA]));
            let i = (x % 16 + 16 * (z % 16)) as usize;
            heights[i] = heights[i].min(y);
        }
    }

    // Require a half-metre opening both vertically and along the wall.
    // Isolated holes, intact columns and cuts filled by debris stay supported.
    fn begin(&mut self, grid: &impl Grid, pool: &ThreadPool) -> Option<Wave> {
        let (origin, mut cuts) = self.cuts.pop_first()?;
        for (i, y) in cuts.iter_mut().enumerate() {
            let [x, z] = position(origin, i);
            if *y + 4 > HEIGHT || (*y..*y + 4).any(|h| grid.material([x, h, z]) != AIR) {
                *y = HEIGHT;
            }
        }
        let mut columns = Box::new([Column::default(); AREA]);
        // Every candidate reads the same cut mask. Finish classification
        // before adding floor lips so a surviving wall cannot be recruited.
        pool.install(|| {
            columns
                .par_chunks_mut(AREA / 8)
                .enumerate()
                .for_each(|(strip, cells)| {
                    for (offset, cell) in cells.iter_mut().enumerate() {
                        let i = strip * (AREA / 8) + offset;
                        let y = cuts[i];
                        if y == HEIGHT {
                            continue;
                        }
                        let [x, z] = position(origin, i);
                        let nearby = cuts
                            .iter()
                            .enumerate()
                            .filter(|&(j, &h)| {
                                let [a, b] = position(origin, j);
                                h < HEIGHT
                                    && y.abs_diff(h) <= 4
                                    && x.abs_diff(a).max(z.abs_diff(b)) <= 3
                            })
                            .take(4)
                            .count();
                        if nearby == 4 && overloaded(grid, [x, z], y) {
                            *cell = Column {
                                start: y,
                                landing: y,
                                wall: true,
                            };
                        }
                    }
                });
        });
        let mut low = HEIGHT;
        for (i, &y) in cuts.iter().enumerate() {
            if !columns[i].wall {
                continue;
            }
            let [x, z] = position(origin, i);
            low = low.min(y);
            // Include only the immediate floor lip. Never recruit another wall.
            for (j, c) in columns.iter_mut().enumerate() {
                let [a, b] = position(origin, j);
                if cuts[j] == HEIGHT && c.start == 0 && x.abs_diff(a) + z.abs_diff(b) <= 2 {
                    *c = Column {
                        start: y,
                        landing: y,
                        wall: false,
                    };
                }
            }
        }
        (low < HEIGHT).then_some(Wave {
            origin,
            low,
            columns,
        })
    }

    pub(super) fn step(
        &mut self,
        grid: &mut Destructible,
        pool: &ThreadPool,
        report: &mut Report,
        spans: &mut Vec<[u32; 4]>,
        mut removed: impl FnMut([u32; 3]),
    ) -> Result<(), &'static str> {
        let Some(mut wave) = self.wave.take().or_else(|| self.begin(grid, pool)) else {
            return Ok(());
        };
        let changes = wave.advance(grid, pool);
        if changes.is_empty() {
            return Ok(());
        }
        match grid.debris(&changes) {
            Ok(()) => {
                report.fallen = true;
                report.fragments += changes.len() / 2;
                report.chip(changes[0].voxel);
                for [src, dst] in changes.as_chunks::<2>().0 {
                    let [x, y, z] = src.voxel;
                    if src.before == 43 {
                        spans.push([x, z, dst.voxel[1], y]);
                    }
                    removed(src.voxel);
                }
                if wave.low < HEIGHT {
                    self.wave = Some(wave);
                }
            }
            Err(store::NO_SLOTS) => report.exhausted = true,
            Err(e) => return Err(e),
        }
        Ok(())
    }
}

impl Wave {
    // Eight indexed strips read one snapshot. Each strip owns its columns,
    // and moves are committed bottom-up, so a vacated slot can be reused.
    fn advance(&mut self, grid: &impl Grid, pool: &ThreadPool) -> Vec<Edit> {
        let low = self.low;
        let high = (low + BAND).min(HEIGHT);
        let origin = self.origin;
        const STRIP: usize = AREA / 8;
        let strips: Vec<_> = pool.install(|| {
            self.columns
                .par_chunks_mut(STRIP)
                .enumerate()
                .map(|(strip, cols)| {
                    let mut edits = Vec::new();
                    for (offset, c) in cols.iter_mut().enumerate() {
                        if c.start == 0 {
                            continue;
                        }
                        let [x, z] = position(origin, strip * STRIP + offset);
                        // Other systems may have filled the gap since the last tick.
                        for y in c.landing..low {
                            if grid.material([x, y, z]) != AIR {
                                c.landing = y + 1;
                            }
                        }
                        for y in low.max(c.start)..high {
                            let p = [x, y, z];
                            let m = grid.material(p);
                            if m == AIR {
                                continue;
                            }
                            if m != 43 && !(c.wall && matches!(m,44..=47 | 68 | 74 | 80..=83 | 85))
                            {
                                c.start = 0;
                                break;
                            }
                            if c.landing < y {
                                edits.push(Edit {
                                    voxel: p,
                                    before: m,
                                    after: AIR,
                                });
                                edits.push(Edit {
                                    voxel: [x, c.landing, z],
                                    before: AIR,
                                    after: m,
                                });
                            }
                            c.landing += 1;
                        }
                        // Bound the next tick's recheck, even beside an open courtyard.
                        c.landing = c.landing.max(low);
                    }
                    edits
                })
                .collect()
        });
        self.low = high;
        strips.into_iter().flatten().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Wall;
    impl Grid for Wall {
        fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
            assert!((1992..2024).contains(&x) && (1992..2024).contains(&z));
            match (x, y, z) {
                (2002..=2005, 104..=163, 2004) => 45,
                (2002..=2005, 127 | 154, 2005) => 43,
                (_, _, 2006) => 46,
                _ => AIR,
            }
        }
    }

    #[test]
    fn paris_wall_gap_propagates_locally_in_stable_order() {
        let run = |n| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .build()
                .unwrap();
            let mut s = Supports::default();
            let cuts: Vec<_> = (2002..=2005)
                .map(|x| Edit {
                    voxel: [x, 100, 2004],
                    before: 45,
                    after: AIR,
                })
                .collect();
            s.impact(&cuts[..3]);
            assert!(s.begin(&Wall, &pool).is_none());
            s.impact(&cuts);
            let mut w = s.begin(&Wall, &pool).unwrap();
            let a = w.advance(&Wall, &pool);
            assert!(
                a.iter()
                    .any(|e| e.voxel == [2002, 100, 2005] && e.after == 43)
            );
            assert!(a.iter().all(|e| e.voxel[1] < 132 && e.voxel[2] != 2006));
            let b = w.advance(&Wall, &pool);
            assert!(
                b.iter()
                    .any(|e| e.voxel == [2002, 154, 2005] && e.after == AIR)
            );
            (a, b)
        };
        assert_eq!(run(1), run(8));
    }

    struct Bay {
        top: u32,
        span: u32,
        split: bool,
    }
    impl Grid for Bay {
        fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
            if !(2006..2010).contains(&x) {
                return AIR;
            }
            let pier = 2015 + self.span;
            if z == 2015 && (104..=self.top).contains(&y) {
                45
            } else if z == pier && (99..=110).contains(&y) && !(self.split && y == 102) {
                46
            } else if y == 110 && (2016..pier).contains(&z) {
                43
            } else {
                AIR
            }
        }
    }

    #[test]
    fn paris_same_cut_depends_on_load_and_cross_brick_floor_span() {
        let run = |threads| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let edits: Vec<_> = (2006..2010)
                .map(|x| Edit {
                    voxel: [x, 100, 2015],
                    before: 45,
                    after: AIR,
                })
                .collect();
            let sample = |top, span, split| {
                let bay = Bay { top, span, split };
                let mut s = Supports::default();
                s.impact(&edits);
                s.begin(&bay, &pool)
                    .map(|mut wave| wave.advance(&bay, &pool))
            };
            // Twelve masonry cells fit a two-cell bridge (capacity 16).
            assert!(sample(115, 2, false).is_none());
            let heavy = sample(130, 2, false).unwrap();
            let long = sample(115, 4, false).unwrap();
            let broken = sample(115, 2, true).unwrap();
            assert_eq!(heavy.len(), 4 * 27 * 2);
            assert_eq!(long.len(), 4 * 12 * 2);
            assert_eq!(long, broken);
            (heavy, long)
        };
        assert_eq!(run(1), run(8));
    }
}
