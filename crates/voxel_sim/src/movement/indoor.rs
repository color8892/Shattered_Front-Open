//! Local, resumable A* over standable surfaces. A neighbouring surface must
//! pass the same swept footprint as actual movement. No roof projection.
use super::{Body, Mobility, Motion, Span, Sweep, below};
use crate::{map::AIR, raycast::Grid};
use glam::DVec2;
use rayon::{ThreadPool, prelude::*};
use rustc_hash::{FxHashMap, FxHasher};
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    hash::{Hash, Hasher},
};

mod towers;
type Node = [u32; 3];
const DIR: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
const RANGE: u32 = 128;
const MAX: usize = 4096;

fn near(a: Node, b: Node) -> bool {
    a[0].abs_diff(b[0]) <= 1 && a[2].abs_diff(b[2]) <= 1 && a[1].abs_diff(b[1]) <= 3
}
fn heuristic([x, y, z]: Node, [a, b, c]: Node) -> u32 {
    ((x.abs_diff(a) + z.abs_diff(c)) / 2).max(y.abs_diff(b).div_ceil(6))
}

fn footprint<G: Grid>(grid: &G, dims: Node, kind: Mobility, along_x: bool) -> Sweep<'_, G> {
    let (w, l, height, climb) = kind.profile();
    Sweep {
        grid,
        dims,
        half: if along_x {
            DVec2::new(l, w)
        } else {
            DVec2::new(w, l)
        },
        height,
        climb,
    }
}

fn neighbour(grid: &impl Grid, dims: Node, pos: [f64; 3], dir: [i32; 2]) -> Option<[f64; 3]> {
    let [x, y, z] = pos;
    let step = DVec2::new(dir[0] as f64, dir[1] as f64);
    let mut p = DVec2::new(x, z);
    let mut level = y as u32;
    let sweep = footprint(grid, dims, Mobility::Infantry, dir[0] != 0);
    for _ in 0..2 {
        let q = p + step;
        let span = Span::cover(p, q, sweep.half, dims)?;
        let next = sweep.floor(q.x as u32, q.y as u32, level)?.0;
        sweep.clear(span, None, level)?;
        if next != level {
            sweep.clear(span, None, next)?;
        }
        level = next;
        p = q;
    }
    Some([p.x, level as f64, p.y])
}

struct Search {
    origin: Node,
    fraction: [f64; 2],
    open: BinaryHeap<Reverse<(u32, u32, Node)>>,
    parents: FxHashMap<Node, (u32, Node)>,
    trace: u64,
    clipped: bool,
}
impl Search {
    fn new(body: Body) -> Self {
        let [x, _, z] = body.position;
        let origin = body.position.map(|v| v as u32);
        Self {
            origin,
            fraction: [x.fract(), z.fract()],
            open: BinaryHeap::from([Reverse((0, 0, origin))]),
            parents: FxHashMap::from_iter([(origin, (0, origin))]),
            trace: 0,
            clipped: false,
        }
    }
    fn point(&self, [x, y, z]: Node) -> [f64; 3] {
        [
            x as f64 + self.fraction[0],
            y as f64,
            z as f64 + self.fraction[1],
        ]
    }
    fn slice(&mut self, grid: &impl Grid, goal: Node, guided: bool) -> Option<Vec<[f64; 3]>> {
        let Ok(dims) = grid.dimensions() else {
            return Some(vec![]);
        };
        for _ in 0..32 {
            let Some(Reverse((_, cost, mut node))) = self.open.pop() else {
                return Some(vec![]);
            };
            if self.parents[&node].0 != cost {
                continue;
            }
            if near(node, goal) {
                let mut path = vec![];
                while node != self.origin {
                    path.push(self.point(node));
                    node = self.parents[&node].1;
                }
                if path.is_empty() {
                    path.push(self.point(node))
                }
                return Some(path);
            }
            if self.parents.len() >= MAX {
                return Some(vec![]);
            }
            for dir in DIR {
                if self.parents.len() >= MAX {
                    break;
                }
                let Some(next) = neighbour(grid, dims, self.point(node), dir) else {
                    continue;
                };
                let n = next.map(|v| v as u32);
                if n.into_iter()
                    .zip(self.origin)
                    .any(|(a, b)| a.abs_diff(b) > RANGE)
                {
                    self.clipped = true;
                    continue;
                }
                if self.parents.get(&n).is_some_and(|&(g, _)| g <= cost + 1) {
                    continue;
                }
                let mut h = FxHasher::default();
                (self.trace, node, n, cost).hash(&mut h);
                self.trace = h.finish();
                self.parents.insert(n, (cost + 1, node));
                self.open.push(Reverse((
                    cost + 1 + heuristic(n, goal) * if guided { 2 } else { 1 },
                    cost + 1,
                    n,
                )));
            }
        }
        None
    }
}

#[derive(Default)]
pub(crate) struct Local {
    started: bool,
    stops: Vec<Node>,
    target: Node,
    version: Option<u64>,
    search: Option<Search>,
    path: Vec<[f64; 3]>,
    pub(crate) trapped: bool,
    pub(crate) limited: bool,
    pub(crate) arrived: bool,
}
impl Hash for Local {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (
            self.target,
            self.version,
            self.trapped,
            self.limited,
            self.arrived,
            self.search
                .as_ref()
                .map(|s| (s.origin, s.trace, s.open.len(), s.open.peek(), s.clipped)),
        )
            .hash(h);
        if !self.stops.is_empty() {
            self.stops.hash(h);
        }
        for p in &self.path {
            p.map(f64::to_bits).hash(h)
        }
    }
}
impl Local {
    // After the last portal, the final search has not started yet.
    pub(crate) fn at_exit(&self) -> bool {
        self.started
            && self.stops.is_empty()
            && self.version.is_none()
            && self.path.is_empty()
            && self.search.is_none()
    }

    pub(crate) fn reserve(&mut self, point: [u32; 3]) {
        debug_assert!(self.at_exit());
        self.target = point;
    }

    pub(crate) fn new(point: [f64; 3]) -> Self {
        Self {
            target: point.map(|v| v as u32),
            ..Self::default()
        }
    }
    pub(crate) fn plan(&mut self, grid: &impl Grid, version: u64, b: Body) {
        // A remote change must not restart ongoing searches. Completed paths
        // remain subject to authoritative sweeps. Retry failed searches on edits.
        let here = b.position.map(|v| v as u32);
        if self.version.is_none()
            || (self.arrived && !near(here, self.target))
            || self.search.as_ref().is_some_and(|s| s.origin != here)
            || (self.search.is_none()
                && if self.trapped || self.limited {
                    self.version != Some(version)
                } else {
                    b.motion == Motion::Blocked
                })
        {
            self.version = Some(version);
            self.path.clear();
            self.trapped = false;
            self.arrived = false;
            self.limited = here
                .into_iter()
                .zip(self.target)
                .any(|(a, b)| a.abs_diff(b) > RANGE);
            self.search = (!self.limited).then(|| Search::new(b));
        }
        if let Some(search) = self.search.as_mut()
            && let Some(route) = search.slice(grid, self.target, !self.stops.is_empty())
        {
            self.limited = route.is_empty() && (search.clipped || search.parents.len() >= MAX);
            self.trapped = route.is_empty() && !self.limited;
            self.path = route;
            if !self.stops.is_empty() && !self.path.is_empty() {
                // Keep turns, not two-cell stops. The movement sweep still
                // validates each substep against changes and traffic.
                let mut keep = 1;
                for i in 1..self.path.len() {
                    let [a, _, c] = self.path[keep - 1];
                    let [x, _, z] = self.path.get(i + 1).copied().unwrap_or(b.position);
                    if a != x && c != z {
                        self.path[keep] = self.path[i];
                        keep += 1;
                    }
                }
                self.path.truncate(keep);
            }
            self.search = None;
        }
    }
    pub(crate) fn follow(&mut self, b: &mut Body) {
        while let Some(&[x, y, z]) = self.path.last() {
            if (b.position[0] - x).abs() > 1e-8 || (b.position[2] - z).abs() > 1e-8 {
                b.order([x, z]);
                return;
            }
            if b.position[1] != y {
                self.version = None;
                b.stop();
                return;
            }
            self.path.pop();
        }
        b.stop();
        if self.trapped || self.limited {
            b.motion = Motion::Blocked
        } else if self.search.is_none() {
            if let Some(next) = self.stops.pop() {
                self.target = next;
                self.version = None;
                return;
            }
            self.arrived = true;
            b.motion = Motion::Arrived
        }
    }
}

/// A deep hole or debris under the hull is distinct from an occupied lane.
pub(crate) fn buried(grid: &impl Grid, b: Body) -> bool {
    let Ok(dims) = grid.dimensions() else {
        return true;
    };
    let sweep = footprint(grid, dims, b.mobility, false);
    let y = b.position[1] as u32;
    let p = b.xz();
    if y == 0 || y >= dims[1] || grid.material([p.x as u32, y, p.y as u32]) != AIR {
        return true;
    }
    // Centre and principal load points. Full swept volume is still checked on motion.
    [-12., 0., 12.].into_iter().any(|x| {
        [-24., 0., 24.].into_iter().any(|z| {
            let q = p + DVec2::new(x, z);
            if q.x < 0. || q.y < 0. || q.x >= dims[0] as f64 || q.y >= dims[2] as f64 {
                return false;
            }
            sweep.floor(q.x as u32, q.y as u32, y).is_none()
        })
    })
}

/// Explicit, short ledge exit. Check horizontal aperture and full vertical shaft.
pub(crate) fn jump(grid: &impl Grid, b: Body, others: &[Body]) -> Option<[f64; 3]> {
    if b.mobility != Mobility::Infantry {
        return None;
    }
    let dims = grid.dimensions().ok()?;
    let p = b.xz();
    let y = b.position[1] as u32;
    for [dx, dz] in DIR {
        let q = p + DVec2::new(dx as f64, dz as f64) * 5.;
        let sweep = footprint(grid, dims, b.mobility, dx != 0);
        let Some(span) = Span::cover(p, q, sweep.half, dims) else {
            continue;
        };
        let landing = below(grid, q.x as u32, q.y as u32, y);
        if landing == 0
            || landing + 3 >= y
            || others.iter().any(|o| {
                (o.position[1] - landing as f64).abs() < 14.
                    && o.xz().distance(q) < o.mobility.radius() + b.mobility.radius()
            })
        {
            continue;
        }
        let end = Span::cover(q, q, sweep.half, dims)?;
        let clear = (span.z0..span.z1).all(|z| {
            (span.x0..span.x1).all(|x| {
                let first = if end.inside(x, z) { landing } else { y };
                (first..(y + sweep.height).min(dims[1])).all(|h| grid.material([x, h, z]) == AIR)
            })
        });
        if clear && sweep.clear(end, None, landing).is_some() {
            return Some([q.x, landing as f64, q.y]);
        }
    }
    None
}

/// Test a placed ladder along the same exit used for a jump. The caller
/// identifies the engineer. A ladder cannot pass through debris or a soldier.
pub fn ladder_exit(
    grid: &impl Grid,
    patient: Body,
    engineer: Body,
    others: &[Body],
) -> Option<[f64; 3]> {
    if engineer.mobility != Mobility::Infantry || !engineer.enabled {
        return None;
    }
    let p = jump(grid, patient, others)?;
    let d = engineer.xz().distance(DVec2::new(p[0], p[2]));
    (patient.position[1] - p[1] <= 48.
        && (5.0..=16.).contains(&d)
        && (engineer.position[1] - p[1]).abs() <= 3.)
        .then_some(p)
}

/// Advance a disabled hull one voxel under tow. The roster owns the U13
/// identity and collision arbitration. Never tunnel through a wall to recover.
pub fn tow_step(grid: &impl Grid, patient: Body, recovery: Body) -> Option<Body> {
    if patient.mobility != Mobility::Tank
        || recovery.mobility != Mobility::Tank
        || !recovery.enabled
    {
        return None;
    }
    let diff = recovery.xz() - patient.xz();
    if !(64.0..=96.).contains(&diff.length()) {
        return None;
    }
    let q = patient.xz() + diff.normalize();
    let dims = grid.dimensions().ok()?;
    let mut sweep = footprint(grid, dims, Mobility::Tank, diff.x.abs() > diff.y.abs());
    sweep.climb = 12;
    let span = Span::cover(patient.xz(), q, sweep.half, dims)?;
    let y = sweep
        .floor(q.x as u32, q.y as u32, patient.position[1] as u32)?
        .0;
    sweep.clear(span, None, y)?;
    let mut pulled = patient;
    pulled.stop();
    pulled.position = [q.x, y as f64, q.y];
    Some(pulled)
}

// Two parallel flights rising 2 m. Remove one, then both, without deleting
// the upper landing or the ground floor below it.
struct Stairwell(u32);
impl Grid for Stairwell {
    fn dimensions(&self) -> Result<Node, &'static str> {
        Ok([64, 40, 36])
    }
    fn material(&self, [x, y, z]: Node) -> u8 {
        let stairs = (16..48).contains(&x) && ((z < 15 && self.0 == 0) || (z >= 21 && self.0 < 2));
        u8::from(y == 0 || (x >= 48 && y == 16) || (stairs && y <= (x - 16) / 2 + 1))
    }
}
fn traverse(mode: u32) -> Result<u64, &'static str> {
    let mut b = Body::new(Mobility::Infantry, [8., 1., 8.]);
    let mut local = Local::new([56., 17., 8.]);
    let mut hash = FxHasher::default();
    for _ in 0..600 {
        local.plan(&Stairwell(mode), mode as u64, b);
        local.follow(&mut b);
        local.hash(&mut hash);
        b.position.map(f64::to_bits).hash(&mut hash);
        if local.trapped || local.arrived {
            if (mode == 2 && local.trapped && b.position == [8., 1., 8.])
                || (mode < 2 && local.arrived && b.position == [56., 17., 8.])
            {
                return Ok(hash.finish());
            }
            return Err("unexpected floor or escape");
        }
        b = super::plan(&Stairwell(mode), Stairwell(mode).dimensions()?, b);
    }
    Err("indoor route timeout")
}
/// Independent stair scenarios share the battle worker pool. Fold by scenario ID.
pub fn verify_indoor(pool: &ThreadPool) -> Result<u64, &'static str> {
    let results = pool.install(|| (0..3u32).into_par_iter().map(traverse).collect::<Vec<_>>());
    let mut h = FxHasher::default();
    for digest in results {
        digest?.hash(&mut h)
    }
    Ok(h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distant_edits_do_not_starve_and_limits_are_not_traps() {
        let mut b = Body::new(Mobility::Infantry, [8., 1., 8.]);
        let mut task = Local::new([56., 17., 8.]);
        for version in 0..600 {
            task.plan(&Stairwell(1), version, b);
            task.follow(&mut b);
            if task.arrived {
                break;
            }
            b = super::super::plan(&Stairwell(1), [64, 40, 36], b);
        }
        assert!(task.arrived);
        b.position[1] = 1.;
        task.plan(&Stairwell(2), 601, b);
        assert!(!task.arrived);
        let mut far = Local::new([500., 1., 8.]);
        far.plan(&Stairwell(1), 602, b);
        far.follow(&mut b);
        assert!(far.limited && !far.trapped && !far.arrived);
    }
    #[test]
    fn stair_replay() {
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let eight = rayon::ThreadPoolBuilder::new()
            .num_threads(8)
            .build()
            .unwrap();
        assert_eq!(verify_indoor(&one).unwrap(), verify_indoor(&eight).unwrap());
    }
    #[test]
    fn severed_stairs_need_an_order_or_reopening() {
        let mut b = Body::new(Mobility::Infantry, [50., 17., 8.]);
        let mut task = Local::new([8., 1., 8.]);
        for _ in 0..100 {
            task.plan(&Stairwell(2), 1, b);
            task.follow(&mut b);
        }
        assert!(task.trapped);
        assert_eq!(b.position, [50., 17., 8.]);
        assert_eq!(jump(&Stairwell(2), b, &[]), Some([45., 1., 8.]));
        assert!(
            jump(
                &Stairwell(2),
                b,
                &[Body::new(Mobility::Infantry, [45., 1., 8.])]
            )
            .is_none()
        );
        for _ in 0..100 {
            task.plan(&Stairwell(1), 2, b);
            task.follow(&mut b);
            if b.goal.is_some() {
                break;
            }
        }
        assert!(!task.trapped && b.goal.is_some());
    }
    #[test]
    fn recovery_actions_require_reach_and_clearance() {
        let b = Body::new(Mobility::Infantry, [50., 17., 8.]);
        let engineer = Body::new(Mobility::Infantry, [38., 1., 8.]);
        assert_eq!(
            ladder_exit(&Stairwell(2), b, engineer, &[engineer]),
            Some([45., 1., 8.])
        );
        assert!(ladder_exit(&Stairwell(2), b, b, &[]).is_none());
        struct Pit;
        impl Grid for Pit {
            fn dimensions(&self) -> Result<Node, &'static str> {
                Ok([150, 48, 80])
            }
            fn material(&self, [x, y, _]: Node) -> u8 {
                u8::from(y == 0 || (x >= 45 && y < 9))
            }
        }
        let tank = Body::new(Mobility::Tank, [40., 1., 40.]);
        let rescue = Body::new(Mobility::Tank, [110., 9., 40.]);
        assert!(buried(&Pit, tank));
        assert_eq!(
            tow_step(&Pit, tank, rescue).unwrap().position,
            [41., 1., 40.]
        );
        assert!(tow_step(&Pit, tank, tank).is_none());
    }
    #[test]
    fn hull_cannot_jump_or_pass_stairs() {
        let tank = Body::new(Mobility::Tank, [32., 1., 8.]);
        assert!(jump(&Stairwell(0), tank, &[]).is_none());
        assert!(buried(&Stairwell(0), tank));
        assert!(!buried(&Stairwell(2), tank));
    }
}
