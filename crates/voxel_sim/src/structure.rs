//! M3-02. A single building's sparse, removal-only support graph.
//! Construction is outside the fixed tick. Static adjacency is compiled once,
//! on the shared pool, and reused across hits and compression cascades.
pub mod scan;
use crate::{
    map::{AIR, BEDROCK, HEIGHT, SIDE, TILE},
    vox_loader::MaterialTable,
};
use rayon::{ThreadPool, prelude::*};
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};

/// Grid position and palette index in the same convention as BrickMap.
pub type Cell = ([u32; 3], u8);
/// Upper bound on distinct 16-cubed pages analysed in one simulation tick.
pub const PAGE_LIMIT: usize = 24;
const NONE: usize = usize::MAX;

/// Commit each group as a whole. The caller decides which ones get rigid bodies.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Changes {
    pub processed: usize,
    /// One while there is unfinished work (including a follow-up fracture).
    pub pending: usize,
    pub detached: Vec<Vec<Cell>>,
    pub crushed: Vec<Cell>,
}

#[derive(Clone, Copy, Hash)]
struct Links {
    // -Y,+Y,-X,+X,-Z,+Z
    next: [usize; 6],
    span: u16,
    density: u64,
    capacity: u64,
}
impl Links {
    fn build(c: Cell, table: &MaterialTable, lookup: &FxHashMap<[u32; 3], usize>) -> Self {
        let (p, id) = c;
        let next = std::array::from_fn(|i| {
            let mut q = p;
            let axis = [1, 0, 2][i / 2];
            q[axis] = if i.is_multiple_of(2) {
                q[axis].wrapping_sub(1)
            } else {
                q[axis] + 1
            };
            lookup.get(&q).copied().unwrap_or(NONE)
        });
        let props = table.properties(id);
        // 1/8 m per cell. Weight per unit area = density*g/8 Pa.
        // Keep mass as density units, using g=9.81 and 5 kPa/hardness.
        Self {
            next,
            span: props.and_then(|p| p.max_span_voxels).unwrap_or_default(),
            density: props.map_or(0, |p| u64::from(p.density_kg_m3)),
            capacity: u64::from(table[id].hardness) * 5000 * 8 * 100 / 981,
        }
    }
}

#[derive(Default, Hash, Clone, Copy)]
struct State {
    owner: usize,
    span: u16,
    load: u64,
    seen: bool,
}
#[derive(Default, Copy, Clone, Hash, PartialEq, Eq)]
enum Phase {
    #[default]
    Support,
    Load,
    Split,
    Clean,
}
/// Sparse building. Only originally solid cells need graph nodes.
#[derive(Default)]
pub struct Structure {
    by_level: Vec<usize>,
    base: u32,
    cells: Vec<Cell>,
    lookup: FxHashMap<[u32; 3], usize>,
    pages: Vec<Vec<usize>>,
    page_of: Vec<usize>,
    links: Vec<Option<Links>>,
    compiled: usize,
    state: Vec<State>,
    phase: Phase,
    cursor: usize,
    order: Vec<usize>,
    head: usize,
    breakage: Vec<usize>,
    group: Vec<Cell>,
}
impl Structure {
    /// base_y is the lowest supported building layer, not the air above it.
    pub fn new(mut cells: Vec<Cell>, base_y: u32) -> Result<Self, &'static str> {
        cells.retain(|&(_, id)| id != AIR);
        if base_y >= HEIGHT {
            return Err("base outside map");
        }
        cells.sort_unstable_by_key(|&([x, y, z], _)| (y, z, x));
        let n = cells.len();
        let mut lookup = FxHashMap::default();
        let mut pages: Vec<Vec<usize>> = Vec::new();
        let mut ids = FxHashMap::default();
        let mut page_of = Vec::with_capacity(n);
        for (i, &(p @ [x, y, z], _)) in cells.iter().enumerate() {
            if x >= SIDE || y >= HEIGHT || z >= SIDE {
                return Err("building outside map");
            }
            if lookup.insert(p, i).is_some() {
                return Err("duplicate building cell");
            }
            let page = *ids.entry(p.map(|v| v / TILE)).or_insert_with(|| {
                pages.push(Vec::new());
                pages.len() - 1
            });
            pages[page].push(i);
            page_of.push(page);
        }
        Ok(Self {
            base: base_y,
            by_level: (0..n).collect(),
            cells,
            lookup,
            pages,
            page_of,
            links: vec![None; n],
            compiled: 0,
            state: vec![State::default(); n],
            phase: Phase::Support,
            cursor: 0,
            order: Vec::with_capacity(n),
            head: 0,
            breakage: Vec::new(),
            group: Vec::new(),
        })
    }
    /// Report all static survivors, never loose material already published.
    pub fn cells(&self) -> Vec<Cell> {
        self.cells.iter().copied().filter(|c| c.1 != AIR).collect()
    }
    fn invalidate(&mut self) {
        self.phase = Phase::Support;
        self.cursor = 0;
        self.head = 0;
        self.order.clear();
        self.breakage.clear();
        self.group.clear();
    }
    /// A second cut invalidates any unfinished analysis of the old geometry.
    pub fn remove(&mut self, p: [u32; 3]) -> bool {
        let Some(&i) = self.lookup.get(&p) else {
            return false;
        };
        if matches!(self.cells[i].1, AIR | BEDROCK) {
            return false;
        }
        self.cells[i].1 = AIR;
        self.invalidate();
        true
    }

    /// Analyse one tick for an isolated building.
    pub fn step(&mut self, table: &MaterialTable, pool: &ThreadPool) -> Changes {
        self.step_budget(table, pool, PAGE_LIMIT)
    }
    /// Pass the remaining global budget if several buildings are dirty.
    pub fn step_budget(
        &mut self,
        table: &MaterialTable,
        pool: &ThreadPool,
        limit: usize,
    ) -> Changes {
        let mut out = Changes::default();
        let limit = limit.min(PAGE_LIMIT);
        let mut touched = Vec::with_capacity(limit);
        let end = (self.compiled + limit).min(self.pages.len());
        if end > self.compiled {
            let compile = |page: usize| {
                self.pages[page]
                    .iter()
                    .map(|&i| (i, Links::build(self.cells[i], table, &self.lookup)))
                    .collect::<Vec<_>>()
            };
            let start = self.compiled;
            let batch = if end - start == 1 {
                vec![compile(start)]
            } else {
                pool.install(|| {
                    (start..end)
                        .into_par_iter()
                        .map(compile)
                        .collect::<Vec<_>>()
                })
            };
            for (i, link) in batch.into_iter().flatten() {
                self.links[i] = Some(link);
            }
            touched.extend(start..end);
            self.compiled = end;
        }
        let n = self.cells.len();
        while self.compiled == self.pages.len() && self.phase != Phase::Clean {
            let work = match self.phase {
                Phase::Support => {
                    // Seed every vertical support in this plane before spreading
                    // laterally. Ties resolve by fixed plane and neighbour order.
                    if self.head < self.order.len()
                        && (self.cursor == n
                            || self.cells[self.by_level[self.cursor]].0[1]
                                != self.cells[self.order[self.head]].0[1])
                    {
                        self.order[self.head]
                    } else if self.cursor < n {
                        self.by_level[self.cursor]
                    } else {
                        self.phase = Phase::Load;
                        continue;
                    }
                }
                Phase::Load => {
                    if let Some(&i) = self.order.last() {
                        i
                    } else {
                        if !self.breakage.is_empty() {
                            for &i in &self.breakage {
                                out.crushed.push(self.cells[i]);
                                self.cells[i].1 = AIR;
                            }
                            self.invalidate();
                            break;
                        }
                        self.phase = Phase::Split;
                        self.cursor = 0;
                        self.head = 0;
                        continue;
                    }
                }
                Phase::Split => {
                    if self.head < self.order.len() {
                        self.order[self.head]
                    } else {
                        if !self.order.is_empty() {
                            for i in self.order.drain(..) {
                                self.cells[i].1 = AIR;
                            }
                            out.detached.push(std::mem::take(&mut self.group));
                            self.head = 0;
                        }
                        if self.cursor == n {
                            self.phase = Phase::Clean;
                            break;
                        }
                        self.cursor
                    }
                }
                Phase::Clean => break,
            };
            let page = self.page_of[work];
            if !touched.contains(&page) {
                if touched.len() == limit {
                    break;
                }
                touched.push(page);
            }
            let Some(link) = self.links[work] else {
                break;
            };
            match self.phase {
                Phase::Support if self.by_level.get(self.cursor) == Some(&work) => {
                    self.cursor += 1;
                    let ([_, y, _], id) = self.cells[work];
                    let below = link.next[0];
                    let owner = if y <= self.base || id == BEDROCK {
                        work
                    } else if below != NONE && self.state[below].owner != NONE {
                        below
                    } else {
                        NONE
                    };
                    self.state[work] = State {
                        owner: if id == AIR { NONE } else { owner },
                        load: link.density,
                        ..Default::default()
                    };
                    if id != AIR && owner != NONE {
                        self.order.push(work);
                    }
                }
                Phase::Support => {
                    self.head += 1;
                    let span = self.state[work].span + 1;
                    for &j in &link.next[2..] {
                        if j != NONE
                            && self.cells[j].1 != AIR
                            && self.state[j].owner == NONE
                            && self.links[j].is_some_and(|l| span <= l.span)
                        {
                            self.state[j].span = span;
                            self.state[j].owner = work;
                            self.order.push(j);
                        }
                    }
                }
                Phase::Load => {
                    let _ = self.order.pop();
                    let State {
                        owner, load, span, ..
                    } = self.state[work];
                    if owner != work {
                        self.state[owner].load += load;
                    }
                    // A failure at the lowest overloaded layer invalidates all
                    // loads above it. Re-solve next tick before breaking more.
                    if span == 0 && load > link.capacity && self.cells[work].1 != BEDROCK {
                        if self
                            .breakage
                            .first()
                            .is_some_and(|&i| self.cells[i].0[1] > self.cells[work].0[1])
                        {
                            self.breakage.clear();
                        }
                        self.breakage.push(work);
                    }
                }
                Phase::Split => {
                    if self.head == self.order.len() {
                        self.cursor += 1;
                        if self.state[work].seen
                            || self.state[work].owner != NONE
                            || self.cells[work].1 == AIR
                        {
                            continue;
                        }
                        self.order.push(work);
                        self.state[work].seen = true;
                    }
                    self.head += 1;
                    self.group.push(self.cells[work]);
                    for j in link.next {
                        if j != NONE
                            && self.cells[j].1 != AIR
                            && !self.state[j].seen
                            && self.state[j].owner == NONE
                        {
                            self.state[j].seen = true;
                            self.order.push(j);
                        }
                    }
                }
                Phase::Clean => break,
            }
        }
        out.processed = touched.len();
        out.pending = usize::from(self.phase != Phase::Clean);
        out
    }
    /// Digest includes unfinished flood queues and load accumulators.
    pub fn state_hash(&self) -> u64 {
        let mut h = FxHasher::default();
        (
            self.base,
            &self.by_level,
            &self.cells,
            self.compiled,
            self.phase,
            self.head,
            self.cursor,
        )
            .hash(&mut h);
        (
            &self.order,
            &self.group,
            &self.breakage,
            &self.state,
            &self.links,
        )
            .hash(&mut h);
        h.finish()
    }
}
#[cfg(test)]
mod tests;
