//! Connected islands and paired entrances. Only changed sectors and the
//! entrances facing them are revisited. The small global component table is
//! derived from entrances so cover searches never execute a route per candidate.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

pub(super) struct Sector {
    pub(super) sites: Vec<Site>,
    pub(super) occupancy: occupancy::Occupancy,
    pub(super) cover: bool,
    counts: [usize; 2],
    links: [Vec<Portal>; 2],
    hash: u64,
}
pub(super) fn adjacent(i: usize) -> impl Iterator<Item = (usize, u8)> {
    [
        (i + 1, i % N + 1 < N, AX),
        (i + N, i + N < AREA, AZ),
        (i.wrapping_sub(1), !i.is_multiple_of(N), AX),
        (i.wrapping_sub(N), i >= N, AZ),
    ]
    .into_iter()
    .filter_map(|(j, ok, d)| ok.then_some((j, d)))
}

impl Sector {
    pub(super) fn new(mut sites: Vec<Site>) -> Self {
        let mut stack = Vec::with_capacity(AREA);
        let mut counts = [0usize; 2];
        for (kind, count) in counts.iter_mut().enumerate() {
            for start in 0..AREA {
                if sites[start].cost[kind] == 0 || sites[start].island[kind] != 0 {
                    continue;
                }
                *count += 1;
                sites[start].island[kind] = *count as u16;
                stack.push(start);
                while let Some(i) = stack.pop() {
                    for (j, axis) in adjacent(i) {
                        if sites[j].island[kind] == 0 && sites[i].connects(sites[j], kind, axis) {
                            sites[j].island[kind] = *count as u16;
                            stack.push(j);
                        }
                    }
                }
            }
        }
        let cover = sites
            .iter()
            .any(|s| s.cost[FOOT] != 0 && s.cover.into_iter().any(|h| h >= 5));
        let mut h = FxHasher::default();
        sites.hash(&mut h);
        Self {
            sites,
            cover,
            counts,
            links: Default::default(),
            occupancy: Default::default(),
            hash: h.finish(),
        }
    }
    pub(super) fn digest(&self, i: usize) -> u64 {
        let mut h = FxHasher::default();
        (i, self.hash).hash(&mut h);
        h.finish()
    }
}

// Each contiguous opening must connect exactly one local island on each side.
#[derive(Clone, Copy)]
pub(super) struct Portal {
    start: Address,
    end: Address,
    next: Address,
    axis: u8,
}
impl Portal {
    /// Choose the point on the opening nearest to this member's own target,
    /// so a whole rifle section need not converge on one sector midpoint.
    pub(super) fn cross(self, width: usize, target: Address) -> (Address, Address) {
        let dim = usize::from(self.axis == AX);
        let low = self.start.xy(width)[dim];
        let high = self.end.xy(width)[dim];
        let step = if self.axis == AX { N } else { 1 };
        let offset = (target.xy(width)[dim].clamp(low, high) - low) * step;
        (
            Address {
                index: self.start.index + offset,
                ..self.start
            },
            Address {
                index: self.next.index + offset,
                ..self.next
            },
        )
    }
}

fn neighbors(s: usize, width: usize) -> impl Iterator<Item = (usize, usize, usize, u8)> {
    [
        (s + 1, s % width + 1 < width, N - 1, 0, AX),
        (s + width, s + width < width * width, AREA - N, 0, AZ),
        (s.wrapping_sub(1), !s.is_multiple_of(width), 0, N - 1, AX),
        (s.wrapping_sub(width), s >= width, 0, AREA - N, AZ),
    ]
    .into_iter()
    .filter_map(|(t, ok, i, j, axis)| ok.then_some((t, i, j, axis)))
}

fn links(sectors: &[Sector], width: usize, s: usize, kind: usize) -> Vec<Portal> {
    let mut out: Vec<Portal> = Vec::with_capacity(4);
    for (t, a, b, axis) in neighbors(s, width) {
        let step = if axis == AX { N } else { 1 };
        let mut previous = None;
        for d in 0..N {
            let i = a + d * step;
            let j = b + d * step;
            let here = sectors[s].sites[i];
            let there = sectors[t].sites[j];
            let pair = (here.island[kind], there.island[kind]);
            if !here.connects(there, kind, axis) {
                previous = None;
                continue;
            }
            let p = Address {
                sector: s,
                index: i,
            };
            if let Some(portal) = out.last_mut()
                && previous == Some(pair)
            {
                portal.end = p;
            } else {
                out.push(Portal {
                    start: p,
                    end: p,
                    next: Address {
                        sector: t,
                        index: j,
                    },
                    axis,
                });
            }
            previous = Some(pair);
        }
    }
    out
}

pub(super) struct Graph {
    offset: Vec<usize>,
    roots: Vec<usize>,
}

fn node(offset: &[usize], sectors: &[Sector], pos: Address, k: usize) -> usize {
    offset[pos.sector] + usize::from(sectors[pos.sector].sites[pos.index].island[k]) - 1
}

fn find(parent: &mut [usize], mut v: usize) -> usize {
    while parent[v] != v {
        parent[v] = parent[parent[v]];
        v = parent[v];
    }
    v
}

impl Graph {
    fn new(sectors: &[Sector], k: usize) -> Self {
        let mut offset = Vec::with_capacity(sectors.len());
        let mut total = 0;
        for block in sectors {
            offset.push(total);
            total += block.counts[k];
        }
        let mut roots: Vec<_> = (0..total).collect();
        for sector in sectors {
            for l in &sector.links[k] {
                if l.start.sector > l.next.sector {
                    continue;
                }
                let a = find(&mut roots, node(&offset, sectors, l.start, k));
                let b = find(&mut roots, node(&offset, sectors, l.next, k));
                roots[a.max(b)] = a.min(b);
            }
        }
        for v in 0..total {
            roots[v] = find(&mut roots, v)
        }
        Self { offset, roots }
    }
    pub(super) fn root(&self, sectors: &[Sector], a: Address, k: usize) -> usize {
        self.roots[node(&self.offset, sectors, a, k)]
    }

    // A* operates on (sector,connected island) nodes, including the case
    // where a barrier forces a path out of and back into the same sector.
    pub(super) fn path(
        &self,
        nav: &Navigation,
        start: Address,
        end: Address,
        k: usize,
    ) -> Option<Vec<Portal>> {
        let id = |a| node(&self.offset, &nav.sectors, a, k);
        let source = id(start);
        let target = id(end);
        let mut path = Vec::new();
        if source == target {
            return Some(path);
        }
        let mut dist = vec![u32::MAX; self.roots.len()];
        let mut parent = vec![None; self.roots.len()];
        let mut heap = BinaryHeap::new();
        let w = nav.width;
        let heuristic =
            |s: usize| ((s % w).abs_diff(end.sector % w) + (s / w).abs_diff(end.sector / w)) as u32;
        heap.push(Reverse((
            heuristic(start.sector),
            0u32,
            start.sector,
            source,
        )));
        dist[source] = 0;
        while let Some(Reverse((_, g, s, v))) = heap.pop() {
            if dist[v] != g {
                continue;
            }
            if v == target {
                let mut curr = v;
                while curr != source {
                    let portal: Portal = parent[curr]?;
                    path.push(portal);
                    curr = id(portal.start);
                }
                path.reverse();
                return Some(path);
            }
            for &p in &nav.sectors[s].links[k] {
                if id(p.start) != v {
                    continue;
                }
                let u = id(p.next);
                if g + 1 < dist[u] {
                    dist[u] = g + 1;
                    parent[u] = Some(p);
                    let next = p.next.sector;
                    heap.push(Reverse((g + 1 + heuristic(next), g + 1, next, u)));
                }
            }
        }
        None
    }
}

/// Recompute only incident portals. Sorted order also stabilizes A* ties.
pub(super) fn rebuild(sectors: &mut [Sector], width: usize, ids: &[usize]) -> [Graph; 2] {
    let mut affected = ids.to_vec();
    if ids.len() < sectors.len() {
        for &s in ids {
            affected.extend(neighbors(s, width).map(|(n, _, _, _)| n));
        }
        affected.sort_unstable();
        affected.dedup();
    }
    for s in affected {
        sectors[s].links = std::array::from_fn(|k| links(sectors, width, s, k));
    }
    std::array::from_fn(|k| Graph::new(sectors, k))
}
