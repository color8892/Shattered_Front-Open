use super::*;
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};

// At most three interior edges per tile and ceil(50 / 2) disjoint runs
// per edge, plus one optional goal. Reserve once outside the tick loop.
const AREA: usize = TILE * TILE;
const PORTS: usize = 3 * TILE.div_ceil(2) + 1;
const COUNT: usize = 8 * PORTS;
fn local(i: usize) -> usize {
    i % TILE + (i / W % TILE) * TILE
}
fn neighbours(i: usize) -> [usize; 4] {
    [i - 1, i + 1, i - W, i + W]
}
#[derive(PartialEq, Eq)]
struct Portal {
    start: usize,
    peer: Option<usize>,
    dist: Vec<u16>,
}
struct Region {
    slots: Vec<Portal>,
    count: usize,

    digest: u64,
}
impl Region {
    fn new() -> Self {
        Self {
            slots: (0..PORTS)
                .map(|_| Portal {
                    start: 0,
                    peer: None,
                    dist: vec![0; AREA],
                })
                .collect(),
            count: 0,

            digest: 0,
        }
    }
    fn ports(&self) -> &[Portal] {
        &self.slots[..self.count]
    }
    fn add(&mut self, start: usize, peer: Option<usize>) {
        let p = &mut self.slots[self.count];
        p.start = start;
        p.peer = peer;
        self.count += 1;
    }
    fn rebuild(&mut self, cells: &[Cell], raw: &[u32], t: usize, kind: usize) {
        self.count = 0;
        for g in [goal(0), goal(2)] {
            if tile(g) == t && cells[g].pass[kind] {
                self.add(g, None)
            }
        }
        for side in 0..4 {
            if [t.is_multiple_of(4), t % 4 == 3, t < 4, t >= 4][side] {
                continue;
            }
            let pair = |k: usize| {
                let p = global(t, [k * TILE, k * TILE + TILE - 1, k, AREA - TILE + k][side]);
                (
                    p,
                    match side {
                        0 => p - 1,
                        1 => p + 1,
                        2 => p - W,
                        _ => p + W,
                    },
                )
            };
            // The other tile may still be pending. Use its authoritative
            // footprint, never the previous generation's passability.
            let mut begin = None;
            for k in 0..=TILE {
                if k < TILE {
                    let (p, q) = pair(k);
                    if cells[p].pass[kind] && clear(raw, q, radius(kind)) {
                        begin.get_or_insert(k);
                        continue;
                    }
                }
                if let Some(lo) = begin.take() {
                    // Preserve the original centre whenever the run spans it.
                    let (p, q) = pair((TILE / 2).clamp(lo, k - 1));
                    self.add(p, Some(q));
                }
            }
        }
        // The 2-tile quota otherwise provides at most 4 jobs for 8 cores.
        // A fixed-size BFS frontier fits on each worker stack. No shared writes.
        self.slots[..self.count].par_iter_mut().for_each(|p| {
            let mut queue = [0u16; AREA];
            p.dist.fill(INF);
            p.dist[local(p.start)] = 0;
            queue[0] = p.start as u16;
            let (mut head, mut tail) = (0, 1);
            while head < tail {
                let i = queue[head] as usize;
                head += 1;
                for j in neighbours(i) {
                    if tile(j) == t && p.dist[local(j)] == INF && cells[j].pass[kind] {
                        p.dist[local(j)] = p.dist[local(i)] + 1;
                        queue[tail] = j as u16;
                        tail += 1;
                    }
                }
            }
        });
        let mut hash = FxHasher::default();
        for p in self.ports() {
            (p.start, p.peer, &p.dist).hash(&mut hash);
        }
        self.digest = hash.finish();
    }
}
pub(super) struct Routes {
    active: Vec<Region>,
    staging: Vec<Region>,
    changed: u8,
    costs: [[u16; COUNT]; 4],
}
impl Routes {
    pub(super) fn new() -> Self {
        let regions = || (0..16).map(|_| Region::new()).collect();
        Self {
            active: regions(),
            staging: regions(),
            changed: 0,
            costs: [[INF; COUNT]; 4],
        }
    }
    pub(super) fn hash(&self, h: &mut impl Hasher) {
        self.changed.hash(h);
        self.costs.hash(h);
        for (n, r) in self.active.iter().enumerate() {
            r.digest.hash(h);
            if self.changed & (1 << (n / 2)) != 0 {
                self.staging[n].digest.hash(h);
            }
        }
    }
    pub(super) fn rebuild(&mut self, pool: &ThreadPool, cells: &[Cell], raw: &[u32], batch: u8) {
        self.changed |= batch;
        pool.install(|| {
            self.staging.par_iter_mut().enumerate().for_each(|(n, r)| {
                if batch & (1 << (n / 2)) != 0 {
                    r.rebuild(cells, raw, n / 2, n % 2)
                }
            })
        });
    }
    pub(super) fn publish(&mut self) {
        for n in 0..16 {
            if self.changed & (1 << (n / 2)) != 0 {
                std::mem::swap(&mut self.active[n], &mut self.staging[n]);
            }
        }
        self.changed = 0;
        for (f, d) in self.costs.iter_mut().enumerate() {
            let ports = |t: usize| self.active[2 * t + f % 2].ports();
            d.fill(INF);
            let mut ids = [0; COUNT];
            let mut len = 0;
            for t in 0..8 {
                for (k, p) in ports(t).iter().enumerate() {
                    let id = t * PORTS + k;
                    ids[len] = id;
                    len += 1;
                    if p.peer.is_none() && p.start == goal(f) {
                        d[id] = 0;
                    }
                }
            }
            let mut done = [false; COUNT];
            while let Some(&i) = ids[..len]
                .iter()
                .filter(|&&i| !done[i] && d[i] != INF)
                .min_by_key(|&&i| d[i])
            {
                done[i] = true;
                let t = i / PORTS;
                let p = &ports(t)[i % PORTS];
                for (k, q) in ports(t).iter().enumerate() {
                    let j = t * PORTS + k;
                    d[j] = d[j].min(d[i].saturating_add(p.dist[local(q.start)]));
                }
                if let Some(pos) = p.peer {
                    let other = tile(pos);
                    if let Some(k) = ports(other)
                        .iter()
                        .position(|q| q.start == pos && q.peer == Some(p.start))
                    {
                        let j = other * PORTS + k;
                        d[j] = d[j].min(d[i].saturating_add(1));
                    }
                }
            }
        }
    }
    pub(super) fn distance(&self, f: usize, i: usize) -> u16 {
        let t = tile(i);
        self.active[t * 2 + f % 2]
            .ports()
            .iter()
            .enumerate()
            .map(|(k, p)| self.costs[f][t * PORTS + k].saturating_add(p.dist[local(i)]))
            .fold(INF, u16::min)
    }
}

impl Bottleneck {
    /// Offline audit after draining all edits. Rebuild every tile directly
    /// from live columns, without copying cached cells or portal data.
    pub fn audit_routes(&self) -> bool {
        if self.dirty != 0 || self.queued != 0 || self.routes.changed != 0 {
            return false;
        }
        let Ok(mut fresh) = Self::from_columns(0, 50, self.pool.clone(), self.quota, &self.raw)
        else {
            return false;
        };
        // Replay metadata and actors cannot be inferred from terrain.
        fresh.initial.clone_from(&self.initial);
        fresh.agents.clone_from(&self.agents);
        fresh.tick = self.tick;
        fresh.since = self.since;
        fresh.burst = self.burst;

        self.snapshot == fresh.snapshot
            && self.cells == fresh.cells
            && self.routes.costs == fresh.routes.costs
            && self.routes.active.len() == fresh.routes.active.len()
            && self
                .routes
                .active
                .iter()
                .zip(&fresh.routes.active)
                .all(|(a, b)| {
                    // Compare payloads too. Corrupt fields may retain a valid old digest.
                    a.count == b.count && a.digest == b.digest && a.ports() == b.ports()
                })
            && self.distances() == fresh.distances()
            && self.state_hash() == fresh.state_hash()
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;

    #[test]
    fn audit_requires_drained_generations_and_preserves_replay() {
        let mut s = Bottleneck::new(11, 100, 2, 2, true).unwrap();
        let edits = [(49, 49, WALL), (150, 50, WALL)];
        s.step_external(TickCommand { tick: 1 }, &edits).unwrap();
        assert!(!s.audit_routes());
        s.step_external(TickCommand { tick: 2 }, &[(49, 25, WALL)])
            .unwrap();
        for tick in 3..=4 {
            s.step_external(TickCommand { tick }, &[]).unwrap();
        }
        assert_eq!(s.dirty, 0);
        assert_ne!(s.queued, 0);
        assert!(!s.audit_routes());
        s.step_external(TickCommand { tick: 5 }, &[]).unwrap();
        let digest = s.state_hash();
        assert!(s.audit_routes());
        assert_eq!(digest, s.state_hash());
    }

    #[test]
    fn audit_detects_corrupt_cells_ports_fields_costs_and_digests() {
        let mut s = Bottleneck::new(11, 50, 2, 4, false).unwrap();
        macro_rules! corrupt {
            ($field:expr, $bit:expr) => {{
                $field ^= $bit;
                assert!(!s.audit_routes(), stringify!($field));
                $field ^= $bit;
            }};
        }
        corrupt!(s.cells[0].mask, 1);
        corrupt!(s.cells[1].pass[1], true);
        corrupt!(s.routes.active[0].slots[0].start, 1);
        corrupt!(s.routes.active[0].slots[0].dist[0], 1);
        corrupt!(s.routes.costs[3][0], 1);
        corrupt!(s.routes.active[0].digest, 1);
        assert!(s.audit_routes());
    }
}

#[cfg(test)]
mod collision_tests {
    use super::*;

    // Match the integrated wall at x=99/100 with a single off-centre opening.
    const ROW: usize = 16;
    fn gate(width: usize) -> Vec<(usize, usize, u32)> {
        let mut edits = vec![];
        for z in ROW - 4..=ROW + 4 {
            for x in 99..=100 {
                edits.push((x, z, if 2 * z.abs_diff(ROW) < width { 0 } else { WALL }));
            }
        }
        edits
    }

    #[test]
    fn active_tanks_reject_narrow_gate_and_infantry_rejects_seal_until_reopen() {
        for quota in [2, 4] {
            let mut columns = vec![0; N];
            for z in 0..H {
                for x in 99..=100 {
                    columns[at(x, z)] = WALL;
                }
            }
            for (x, z, v) in gate(9) {
                columns[at(x, z)] = v;
            }
            let pool = Arc::new(ThreadPoolBuilder::new().num_threads(2).build().unwrap());
            let mut s = Bottleneck::from_columns(11, 50, pool, quota, &columns).unwrap();
            // One proxy per flow. No delay, and no alternate crossing.
            s.agents = [97, 95, 102, 104]
                .into_iter()
                .enumerate()
                .map(|(flow, x)| {
                    let start = at(x, ROW);
                    Agent {
                        start,
                        pos: start,
                        flow,
                        hold_until: 0,
                    }
                })
                .collect();
            assert!(s.distances().unwrap().iter().all(|&d| d != INF));

            // Remote seam edits force both quotas to retain old routes on
            // the first tick. All four actors are due to move at each edit.
            for tick in 1..=72 {
                let edits = match tick {
                    1 => gate(3),
                    13 => {
                        s.restart_agents();
                        gate(0)
                    }
                    25 => gate(9),
                    _ => vec![],
                };
                let mut changes = edits;
                if !changes.is_empty() {
                    let bits = if tick == 13 { 0 } else { WALL };
                    changes.extend([(49, 49, bits), (150, 50, bits)]);
                }
                let r = s.step_external(TickCommand { tick }, &changes).unwrap();
                match tick {
                    1 => {
                        assert!(r.pending > 0);
                        assert_eq!((r.moved, r.rejected, r.blocked), (2, 2, 0));
                    }
                    12 => {
                        let [foot, tank, back, returning] = s.distances().unwrap();
                        assert!(foot != INF && back != INF);
                        assert_eq!([tank, returning], [INF; 2]);
                        assert_eq!(s.agents[0].pos, at(100, ROW));
                        assert_eq!(s.agents[2].pos, at(99, ROW));
                    }
                    13 => {
                        assert!(r.pending > 0);
                        assert_eq!((r.moved, r.rejected, r.blocked), (0, 2, 2));
                    }
                    24 => assert_eq!(s.distances(), Some([INF; 4])),
                    25 => assert!(r.pending > 0 && r.blocked == 4),
                    _ => {}
                }
                for a in &s.agents {
                    if (tick <= 12 && a.flow % 2 == 1) || (13..=25).contains(&tick) {
                        assert_eq!(a.pos, a.start);
                    }
                }
            }
            assert!(s.distances().unwrap().iter().all(|&d| d != INF));
            for a in &s.agents {
                // The entire footprint must have cleared both wall columns.
                let x = a.pos % W;
                let r = radius(a.flow);
                assert!(if a.flow < 2 { x - r > 100 } else { x + r < 99 });
            }
        }
    }
}
