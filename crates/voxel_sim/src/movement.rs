//! Local movement follows waypoints on the latest committed world.
//! Units are proposed in parallel, then
//! their swept clearances are resolved in stable roster order.
use crate::{map::AIR, raycast::Grid};
use glam::DVec2;
use rayon::{ThreadPool, prelude::*};
use voxel_shared::TICK_HZ;

pub mod indoor;
#[cfg(test)]
mod tests;

/// Bounds the stack scratch. Both teams, including the current vehicle proxies.
pub const MAX_BODIES: usize = 256;
const CELLS_PER_METRE: f64 = 8.;
const KMH: f64 = CELLS_PER_METRE / (3.6 * TICK_HZ as f64);

/// U01 rifleman or U12 tracked hull.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mobility {
    Infantry,
    Tank,
}
impl Mobility {
    /// Circumscribed radius, in cells. The gun is outside the hull.
    pub const fn radius(self) -> f64 {
        match self {
            Self::Infantry => 2.5,
            Self::Tank => 31.31,
        }
    }

    // Half width, half length, clearance and maximum support difference.
    fn profile(self) -> (f64, f64, u32, u32) {
        match self {
            Self::Infantry => (1.5, 2., 14, 3),
            Self::Tank => (14., 28., 20, 5),
        }
    }

    fn limit(self, material: u8) -> f64 {
        let road = matches!(material,34..=37|182..=183);
        let loose = matches!(material,10..=13|32..=33);
        let kmh = match self {
            Self::Infantry => {
                if loose {
                    8.
                } else if road {
                    12.
                } else {
                    11.
                }
            }
            Self::Tank => {
                if loose {
                    28.
                } else if road {
                    60.
                } else {
                    40.
                }
            }
        };
        kmh * KMH
    }
}

/// Public movement feedback. A blocked order remains active for a new breach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Idle,
    Moving,
    Blocked,
    Arrived,
}

/// Ground-centred position in voxel coordinates. Use a stable slot for each unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub position: [f64; 3],
    pub mobility: Mobility,
    pub goal: Option<[f64; 2]>,
    pub motion: Motion,
    /// Horizontal cells per fixed step.
    pub speed: f64,
    pub(crate) speed_scale: f64,
    /// A disabled unit stops and still blocks the lane.
    pub enabled: bool,
}
impl Body {
    /// Set a stationary unit's foot or hull centre on a traversable surface.
    pub const fn new(mobility: Mobility, position: [f64; 3]) -> Self {
        Self {
            position,
            mobility,
            goal: None,
            motion: Motion::Idle,
            speed: 0.,
            speed_scale: 1.,
            enabled: true,
        }
    }
    /// Replace the order. Invalid or disabled orders cannot move the unit.
    pub fn order(&mut self, goal: [f64; 2]) {
        if self.enabled && goal.into_iter().all(f64::is_finite) {
            self.goal = Some(goal);
            self.motion = Motion::Moving;
        }
    }
    /// Cancel the order and stop.
    pub fn stop(&mut self) {
        self.goal = None;
        self.speed = 0.;
        self.motion = Motion::Idle;
    }
    fn xz(self) -> DVec2 {
        DVec2::new(self.position[0], self.position[2])
    }
    fn block(&mut self) {
        self.speed = 0.;
        self.motion = Motion::Blocked;
    }
}

/// Top visible surface of a spawn column. Zero denotes missing or invalid ground.
pub fn ground(grid: &impl Grid, x: f64, z: f64) -> f64 {
    let Ok([w, h, d]) = grid.dimensions() else {
        return 0.;
    };
    if !(0.0..w as f64).contains(&x) || !(0.0..d as f64).contains(&z) {
        return 0.;
    }
    f64::from(below(grid, x as u32, z as u32, h))
}

// Never land a unit on a roof above it when a blast removes its support.
fn below(grid: &impl Grid, x: u32, z: u32, mut y: u32) -> u32 {
    while y > 0 && grid.material([x, y - 1, z]) == AIR {
        y -= 1;
    }
    y
}

#[derive(Clone, Copy)]
struct Span {
    x0: u32,
    x1: u32,
    z0: u32,
    z1: u32,
}
impl Span {
    fn cover(p: DVec2, q: DVec2, half: DVec2, [w, _, d]: [u32; 3]) -> Option<Self> {
        let lo = p.min(q) - half;
        let hi = p.max(q) + half;
        if lo.x < 0. || lo.y < 0. || hi.x > w as f64 || hi.y > d as f64 {
            return None;
        }
        Some(Self {
            x0: lo.x as u32,
            x1: hi.x.ceil() as u32,
            z0: lo.y as u32,
            z1: hi.y.ceil() as u32,
        })
    }
    fn inside(self, x: u32, z: u32) -> bool {
        (self.x0..self.x1).contains(&x) && (self.z0..self.z1).contains(&z)
    }
}

struct Sweep<'a, G> {
    grid: &'a G,
    dims: [u32; 3],
    half: DVec2,
    height: u32,
    climb: u32,
}

// Footprint checks use a conservative yaw-aligned bounding box. Validate the
// swept area on the first substep. Later substeps only add new columns when
// the support height stays the same. Newly carved apertures take effect on
// the next tick; no cache of old collision or material survives the tick.
impl<G: Grid> Sweep<'_, G> {
    fn floor(&self, x: u32, z: u32, reference: u32) -> Option<(u32, u8)> {
        let mut y = reference;
        let ceiling = self.dims[1];
        while y < ceiling && self.grid.material([x, y, z]) != AIR {
            y += 1;
            if y - reference > self.climb {
                return None;
            }
        }
        loop {
            if y == 0 || reference.saturating_sub(y) > self.climb {
                return None;
            }
            let id = self.grid.material([x, y - 1, z]);
            if id != AIR {
                return Some((y, id));
            }
            y -= 1;
        }
    }

    fn clear(&self, span: Span, previous: Option<Span>, level: u32) -> Option<u32> {
        let mut relief = 0;
        for z in span.z0..span.z1 {
            for x in span.x0..span.x1 {
                if previous.is_some_and(|old| old.inside(x, z)) {
                    continue;
                }
                let (y, _) = self.floor(x, z, level)?;
                relief = relief.max(y.abs_diff(level));
                // Floor already checked the first air cell.
                for h in y + 1..(y + self.height).min(self.dims[1]) {
                    if self.grid.material([x, h, z]) != AIR {
                        return None;
                    }
                }
            }
        }
        Some(relief)
    }
}

pub(crate) fn plan(grid: &impl Grid, dims: [u32; 3], mut b: Body) -> Body {
    let start = b.xz();
    let mut y = below(grid, start.x as u32, start.y as u32, b.position[1] as u32);
    b.position[1] = f64::from(y);
    if !b.enabled {
        b.stop();
        return b;
    }
    let Some(goal) = b.goal.map(DVec2::from_array) else {
        return b;
    };
    if y == 0 || goal.x < 0. || goal.y < 0. || goal.x >= dims[0] as f64 || goal.y >= dims[2] as f64
    {
        b.block();
        return b;
    }
    let delta = goal - start;
    let distance = delta.length();
    if distance <= 1e-9 {
        b.stop();
        b.motion = Motion::Arrived;
        return b;
    }
    let dir = delta / distance;
    let (width, length, height, climb) = b.mobility.profile();
    let axis = dir.abs();
    let sweep = Sweep {
        grid,
        dims,
        half: DVec2::new(axis.y, axis.x) * width + axis * length,
        height,
        climb,
    };
    let material = grid.material([start.x as u32, y - 1, start.y as u32]);
    let accel = match b.mobility {
        Mobility::Infantry => 0.18,
        Mobility::Tank => 0.13,
    };
    let mut reach = (b.speed + accel)
        .min(b.mobility.limit(material) * b.speed_scale)
        .min((2. * accel * distance).sqrt())
        .min(distance);
    let mut covered = None;
    let mut walked = 0.;
    let mut relief = 0;
    let mut p = start;
    while walked < reach {
        let next = reach.min(walked + 1.);
        let q = start + dir * next;
        let Some(span) = Span::cover(p, q, sweep.half, dims) else {
            b.block();
            return b;
        };
        let Some((level, surface)) = sweep.floor(q.x as u32, q.y as u32, y) else {
            b.block();
            return b;
        };
        let old = if y == level { covered } else { None };
        let Some(rise) = sweep.clear(span, old, level) else {
            b.block();
            return b;
        };
        relief = relief.max(rise).max(y.abs_diff(level));
        // Cap this tick by both local ground resistance and the worst ledge.
        reach =
            reach.min(b.mobility.limit(surface) * b.speed_scale / (1. + 0.35 * f64::from(relief)));
        if reach <= walked {
            break;
        }
        walked = next.min(reach);
        p = if walked == distance {
            goal
        } else {
            start + dir * walked
        };
        if walked == next {
            y = level;
        } else if let Some((landing, _)) = sweep.floor(p.x as u32, p.y as u32, y) {
            y = landing;
        } else {
            b.block();
            return b;
        }
        b.position = [p.x, f64::from(y), p.y];
        covered = Some(span);
    }
    if walked >= distance {
        b.stop();
        b.motion = Motion::Arrived;
    } else {
        b.speed = walked;
        b.motion = Motion::Moving;
    }
    b
}

// Minimum XZ distance during the tick, including crossings between endpoints.
// Also reserve later units' starting positions in case their motion is denied.
fn conflicts(a: Body, end: Body, b: Body, other_end: Body) -> bool {
    // Occupants separated vertically by a full body can share XZ.
    if a.position[1].max(end.position[1]) + a.mobility.profile().2 as f64
        <= b.position[1].min(other_end.position[1])
        || b.position[1].max(other_end.position[1]) + b.mobility.profile().2 as f64
            <= a.position[1].min(end.position[1])
    {
        return false;
    }
    let r = a.mobility.radius() + b.mobility.radius();
    let p = a.xz() - b.xz();
    let v = end.xz() - other_end.xz() - p;
    let v2 = v.length_squared();
    if v2 == 0. {
        return false;
    }
    let t = (-p.dot(v) / v2).clamp(0., 1.);
    (p + v * t).length_squared() < r * r && p.dot(v) < 0.
}

/// Advance a complete roster by one 30 Hz tick. Ground proposals share the
/// map's existing worker pool. Only the calling thread commits positions.
pub fn advance(
    pool: &ThreadPool,
    grid: &impl Grid,
    bodies: &mut [Body],
) -> Result<(), &'static str> {
    advance_with_fleet(pool, grid, bodies, &[])
}

fn approaching_van(start: Body, end: Body, [x, y, z]: [f64; 3]) -> bool {
    if start.position[1].min(end.position[1]) >= y + 18.
        || start.position[1].max(end.position[1]) + f64::from(start.mobility.profile().2) <= y
    {
        return false;
    }
    let delta = end.xz() - start.xz();
    let p = start.xz() - glam::DVec2::new(x, z);
    let closing = -p.dot(delta);
    if closing <= 0. {
        return false;
    }
    let t = (closing / delta.length_squared()).min(1.);
    (p + delta * t).length_squared() < (start.mobility.radius() + 20.).powi(2)
}

pub(crate) fn advance_with_fleet(
    pool: &ThreadPool,
    grid: &impl Grid,
    bodies: &mut [Body],
    vans: &[[f64; 3]],
) -> Result<(), &'static str> {
    let dims = grid.dimensions()?;
    if bodies.len() > MAX_BODIES
        || dims.contains(&0)
        || bodies.iter().any(|b| {
            b.position
                .iter()
                .zip(dims)
                .any(|(&v, limit)| v < 0. || !v.is_finite() || v > f64::from(limit))
                || b.position[0] >= dims[0] as f64
                || b.position[2] >= dims[2] as f64
                || !b.speed.is_finite()
                || b.speed < 0.
                || b.goal.is_some_and(|g| !g.into_iter().all(f64::is_finite))
        })
    {
        return Err("invalid movement roster");
    }
    let mut proposals = [Body::new(Mobility::Infantry, [0.; 3]); MAX_BODIES];
    let out = &mut proposals[..bodies.len()];
    let calculate = |(dst, src): (&mut Body, &Body)| *dst = plan(grid, dims, *src);
    if bodies.len() > 1 && pool.current_num_threads() > 1 && bodies.iter().any(|b| b.goal.is_some())
    {
        pool.install(|| {
            out.par_iter_mut()
                .zip_eq(bodies.par_iter())
                .for_each(calculate)
        });
    } else {
        out.iter_mut().zip(bodies.iter()).for_each(calculate);
    }
    for i in 0..bodies.len() {
        let current = bodies[i];
        let proposal = out[i];
        if current.xz() == proposal.xz() {
            continue;
        }
        let denied = vans.iter().any(|&v| approaching_van(current, proposal, v))
            || bodies.iter().enumerate().any(|(j, &other)| {
                i != j && conflicts(current, proposal, other, if j < i { out[j] } else { other })
            });
        if denied {
            let mut held = current;
            held.position[1] = f64::from(below(
                grid,
                current.position[0] as u32,
                current.position[2] as u32,
                current.position[1] as u32,
            ));
            held.block();
            out[i] = held;
        }
    }
    bodies.copy_from_slice(out);
    Ok(())
}

#[test]
fn fleet_blocks_sweeps_but_allows_exit_and_overpass() {
    let body = |x| Body::new(Mobility::Infantry, [x, 65., 0.]);
    assert!(approaching_van(body(0.), body(70.), [35., 65., 0.]));
    assert!(!approaching_van(body(18.), body(19.), [0., 65., 0.]));
    assert!(!approaching_van(body(0.), body(70.), [35., 46., 0.]));
}
