//! Budgeted reads of a single placed building, excluding the terrain below it.
use super::*;
use crate::{map::Building, raycast::Grid};

/// The same object must receive all cuts until step returns a completed graph.
pub struct Scan {
    lo: [u32; 3],
    hi: [u32; 3],
    pages: Vec<[u32; 3]>,
    cursor: usize,
    graph: Option<Structure>,
    rows: Vec<Vec<usize>>,
}
impl Scan {
    /// Building dimensions already include rotation. Clip the outer pages to
    /// the exact model bounds so neighbouring structures cannot join the graph.
    pub fn new(b: Building, height: u32) -> Self {
        let lo = [
            b.x.saturating_sub(b.width / 2),
            b.y,
            b.z.saturating_sub(b.depth / 2),
        ];
        let hi = [
            lo[0].saturating_add(b.width).min(SIDE),
            b.y.saturating_add(height).min(HEIGHT),
            lo[2].saturating_add(b.depth).min(SIDE),
        ];
        let mut pages = vec![];
        if (0..3).all(|a| lo[a] < hi[a]) {
            for y in lo[1] / TILE..hi[1].div_ceil(TILE) {
                for z in lo[2] / TILE..hi[2].div_ceil(TILE) {
                    for x in lo[0] / TILE..hi[0].div_ceil(TILE) {
                        pages.push([x, y, z].map(|i| i * TILE));
                    }
                }
            }
        }
        let rows =
            vec![Vec::new(); (hi[1].saturating_sub(lo[1]) * hi[2].saturating_sub(lo[2])) as usize];
        Self {
            lo,
            hi,
            pages,
            cursor: 0,
            graph: Some(Structure {
                base: b.y,
                ..Default::default()
            }),
            rows,
        }
    }
    /// A cut on a page not yet read will be observed directly in the grid.
    pub fn remove(&mut self, p: [u32; 3]) -> bool {
        self.graph.as_mut().is_some_and(|g| g.remove(p))
    }
    /// Read up to the remaining global budget. Publish the graph once, even
    /// if the last blast removed every solid in the footprint.
    pub fn step(
        &mut self,
        world: &impl Grid,
        pool: &ThreadPool,
        limit: usize,
    ) -> (usize, Option<Structure>) {
        let Some(graph) = self.graph.as_mut() else {
            return (0, None);
        };
        let end = (self.cursor + limit.min(PAGE_LIMIT)).min(self.pages.len());
        let count = end - self.cursor;
        let read = |p: &[u32; 3]| {
            let axis = |i: usize| p[i].max(self.lo[i])..(p[i] + TILE).min(self.hi[i]);
            let mut cells = Vec::new();
            for z in axis(2) {
                for y in axis(1) {
                    for x in axis(0) {
                        let pos = [x, y, z];
                        let id = world.material(pos);
                        if id != AIR {
                            cells.push((pos, id));
                        }
                    }
                }
            }
            cells
        };
        let pages = &self.pages[self.cursor..end];
        let batches = if count > 1 {
            pool.install(|| pages.par_iter().map(read).collect::<Vec<_>>())
        } else {
            pages.iter().map(read).collect()
        };
        // Build the index incrementally. Only concatenating the preordered
        // row indices is left for the final page, no whole-building sort.
        for batch in batches {
            if batch.is_empty() {
                continue;
            }
            let page = graph.pages.len();
            let first = graph.cells.len();
            graph.pages.push((first..first + batch.len()).collect());
            for (p, id) in batch {
                let i = graph.cells.len();
                let row = (p[1] - self.lo[1]) * (self.hi[2] - self.lo[2]) + p[2] - self.lo[2];
                self.rows[row as usize].push(i);
                graph.cells.push((p, id));
                graph.lookup.insert(p, i);
                graph.page_of.push(page);
                graph.state.push(State::default());
                graph.links.push(None);
            }
        }
        self.cursor = end;
        if end == self.pages.len() {
            graph.by_level.reserve_exact(graph.cells.len());
            for row in self.rows.drain(..) {
                graph.by_level.extend(row);
            }
            return (count, self.graph.take());
        }
        (count, None)
    }
    /// Includes the partial scan and its location in the queue.
    pub fn state_hash(&self) -> u64 {
        let mut h = FxHasher::default();
        (
            self.lo,
            self.hi,
            self.cursor,
            self.graph.as_ref().map(Structure::state_hash),
        )
            .hash(&mut h);
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Scene(u8);
    impl Grid for Scene {
        fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
            assert!((14..18).contains(&x) && (65..67).contains(&y) && z == 5);
            if y == 66 || x == 14 { self.0 } else { AIR }
        }
    }
    fn scan(id: u8, n: usize) -> Structure {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap();
        let b = Building {
            x: 16,
            y: 65,
            z: 5,
            width: 4,
            depth: 1,
            rotation: 1,
        };
        let mut s = Scan::new(b, 2);
        let (pages, result) = s.step(&Scene(id), &pool, 1);
        assert_eq!(pages, 1);
        assert!(result.is_none());
        assert_eq!(s.remove([14, 65, 5]), id != AIR);
        let (pages, result) = s.step(&Scene(id), &pool, 24);
        assert_eq!(pages, 1);
        assert!(s.step(&Scene(id), &pool, 24).1.is_none());
        let mut result = result.unwrap();
        if id != AIR {
            let t = super::super::tests::table();
            assert_eq!(result.step(t, &pool).detached[0].len(), 4);
        }
        result
    }
    #[test]
    fn cut_during_scan_and_empty_building() {
        assert!(scan(AIR, 1).cells().is_empty());
        assert_eq!(scan(46, 1).state_hash(), scan(46, 8).state_hash());
    }
}
