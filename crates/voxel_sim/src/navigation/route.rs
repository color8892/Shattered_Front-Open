//! HPA* sector corridors and local goal-directed weighted flow. Each
//! simultaneous reader has its own scratch and only reads committed terrain.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

/// Compact steering points; the final point is the original exact order.
#[derive(Clone, Debug)]
pub struct Route {
    points: Vec<[f64; 2]>,
    index: usize,
    version: u64,
}

impl Route {
    /// Published generation the steering points were computed against.
    pub fn version(&self) -> u64 {
        self.version
    }
    /// The unsnapped destination.
    pub fn destination(&self) -> [f64; 2] {
        self.points[self.points.len() - 1]
    }
    /// Advance upon arrival, retaining the final point until the caller clears
    /// the order. A physical obstruction never auto-advances a waypoint.
    pub fn waypoint(&mut self, here: [f64; 2]) -> [f64; 2] {
        while self.index + 1 < self.points.len() {
            let p = self.points[self.index];
            let dx = p[0] - here[0];
            let dz = p[1] - here[1];
            if dx * dx + dz * dz > 1e-12 {
                break;
            }
            self.index += 1;
        }
        self.points[self.index]
    }
    /// Skip exactly one intermediate point if the next segment is still
    /// clear. The caller detects occupancy and always retains the final order.
    pub fn bypass(&mut self, nav: &Navigation, here: [f64; 2], kind: Mobility) -> bool {
        let Some(&next) = self.points.get(self.index + 1) else {
            return false;
        };
        if self.version != nav.version() || !nav.straight(here, next, class(kind)) {
            return false;
        }
        self.index += 1;
        true
    }
    /// Include progress and every steering point in deterministic replay checks.
    pub fn state_hash(&self) -> u64 {
        let mut h = FxHasher::default();
        (self.version, self.index).hash(&mut h);
        for p in &self.points {
            p.map(f64::to_bits).hash(&mut h)
        }
        h.finish()
    }
}

struct Flow {
    cost: Vec<u32>,
    next: Vec<usize>,
    heap: BinaryHeap<Reverse<(u32, usize)>>,
}
impl Flow {
    fn new() -> Self {
        Self {
            cost: vec![u32::MAX; AREA],
            next: vec![0; AREA],
            heap: BinaryHeap::with_capacity(256),
        }
    }

    // Integrate from the next entrance (or the exact goal cell) backwards
    // until the source has settled, then descend the field in forward order.
    fn append(
        &mut self,
        nav: &Navigation,
        start: Address,
        end: Address,
        k: usize,
        raw: &mut Vec<[f64; 2]>,
    ) -> Option<()> {
        if start == end {
            return Some(());
        }
        let sites = &nav.sectors[start.sector].sites;
        self.cost.fill(u32::MAX);
        self.heap.clear();
        self.cost[end.index] = 0;
        self.heap.push(Reverse((0, end.index)));
        while let Some(Reverse((cost, i))) = self.heap.pop() {
            if cost != self.cost[i] {
                continue;
            }
            if i == start.index {
                break;
            }
            for (j, axis) in graph::adjacent(i) {
                if !sites[i].connects(sites[j], k, axis) {
                    continue;
                }
                let slope = u32::from(sites[i].height.abs_diff(sites[j].height));
                let candidate = cost + u32::from(sites[i].cost[k]) + slope * 3;
                if candidate < self.cost[j] {
                    self.cost[j] = candidate;
                    self.next[j] = i;
                    self.heap.push(Reverse((candidate, j)));
                }
            }
        }
        if self.cost[start.index] == u32::MAX {
            return None;
        }
        let mut a = start;
        while a != end {
            a.index = self.next[a.index];
            raw.push(a.center(nav.width));
        }
        Some(())
    }
}

impl Navigation {
    /// Plan independently for a hull or a soldier. Invalid or disconnected
    /// orders return None. No collision, turn rate or body state is modified.
    pub fn route(&self, from: [f64; 2], to: [f64; 2], kind: Mobility) -> Option<Route> {
        if !self.reachable(from, to, kind) {
            return None;
        }
        let k = class(kind);
        let mut points = Vec::with_capacity(4);
        let start = self.address(from)?;
        let end = self.address(to)?;
        if !self.straight(from, to, k) {
            let corridor = self.graph[k].path(self, start, end, k)?;
            let mut flow = Flow::new();
            let mut raw = vec![start.center(self.width)];
            let mut cur = start;
            for entrance in corridor {
                let (exit, next) = entrance.cross(self.width, end);
                flow.append(self, cur, exit, k, &mut raw)?;
                raw.push(next.center(self.width));
                cur = next;
            }
            flow.append(self, cur, end, k, &mut raw)?;
            raw.push(to);
            // Pull a string over the field, never cutting through a corner.
            let mut anchor = from;
            let mut prev = from;
            for (i, &p) in raw.iter().enumerate() {
                // Cap lookahead on long straight lanes. Do not repeatedly
                // rescan kilometres of the same prefix on a single request.
                if (i.is_multiple_of(N) || !self.straight(anchor, p, k)) && prev != anchor {
                    points.push(prev);
                    anchor = prev;
                }
                prev = p;
            }
        }
        points.push(to);
        Some(Route {
            points,
            index: 0,
            version: self.version,
        })
    }

    fn turn_room(&self, x: usize, z: usize) -> bool {
        x > 0
            && z > 0
            && x + 1 < self.width * N
            && z + 1 < self.width * N
            && [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)]
                .into_iter()
                .all(|(a, b)| self.site(self.at(a, b)).cost[FOOT] > 0)
    }

    // Supercover traversal. Inspect both side cells of an exact diagonal
    // corner crossing. The emitted movement segments are still swept by M2.
    fn straight(&self, from: [f64; 2], to: [f64; 2], k: usize) -> bool {
        let Some(start) = self.address(from) else {
            return false;
        };
        let Some(end) = self.address(to) else {
            return false;
        };
        let [mut x, mut z] = start.xy(self.width);
        let [gx, gz] = end.xy(self.width);
        let dx = to[0] - from[0];
        let dz = to[1] - from[1];
        let axis = if dx == 0. {
            AZ
        } else if dz == 0. {
            AX
        } else {
            DIAGONAL
        };
        let mut current = self.site(start);
        if k == TRACK && current.axes & axis == 0 {
            return false;
        }
        if axis == DIAGONAL && k == FOOT && !self.turn_room(x, z) {
            return false;
        }
        let step = f64::from(STEP);
        let sx = if dx < 0. { -1isize } else { 1 };
        let sz = if dz < 0. { -1isize } else { 1 };
        let mut tx = (((x + usize::from(dx >= 0.)) as f64 * step) - from[0]).abs() * dz.abs();
        let mut tz = (((z + usize::from(dz >= 0.)) as f64 * step) - from[1]).abs() * dx.abs();
        while (x, z) != (gx, gz) {
            let go_x = x != gx && (z == gz || tx <= tz);
            let go_z = z != gz && (x == gx || tz <= tx);
            let nx = if go_x { x.wrapping_add_signed(sx) } else { x };
            let nz = if go_z { z.wrapping_add_signed(sz) } else { z };
            let next = self.site(self.at(nx, nz));
            if !current.connects(next, k, axis) {
                return false;
            }
            if axis == DIAGONAL && k == FOOT && !self.turn_room(nx, nz) {
                return false;
            }
            if go_x && go_z {
                for side in [self.site(self.at(x, nz)), self.site(self.at(nx, z))] {
                    if !current.connects(side, k, axis) || !side.connects(next, k, axis) {
                        return false;
                    }
                }
            }
            if go_x {
                tx += step * dz.abs()
            }
            if go_z {
                tz += step * dx.abs()
            }
            x = nx;
            z = nz;
            current = next;
        }
        true
    }
}
