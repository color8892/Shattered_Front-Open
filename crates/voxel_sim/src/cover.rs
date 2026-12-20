//! SP-03. Allocate infantry shelter from the same committed field as routing.
//! Called for a new order or a lost reservation, never as a retreat trigger.
use crate::{
    map::SIDE,
    movement::Mobility,
    navigation::{CLUSTER_SIZE, Cell, Navigation, STEP},
};

#[cfg(test)]
mod tests;

type Point = [f64; 2];
const SQUAD: usize = crate::battle::TANK;
const RADIUS: f64 = 10.0 * 8.0;
const MIN_COVER: u8 = 5;
const TANK_CLEARANCE: f64 = Mobility::Tank.radius() + Mobility::Infantry.radius();
const DIAMETER: f64 = 2. * Mobility::Infantry.radius();

/// A strict majority lost, with someone left to withdraw. This cannot issue an order.
pub fn heavy_losses(living: usize, initial: usize) -> bool {
    living > 0 && living < initial.saturating_sub(living)
}

// A narrow read-only view also makes geometry tests independent of map generation.
trait Field {
    fn cell(&self, at: Point) -> Option<Cell>;
    fn connected(&self, from: Point, to: Point) -> bool;
    fn cluster_has_cover(&self, at: Point) -> bool;
}

impl Field for Navigation {
    fn cell(&self, at: Point) -> Option<Cell> {
        self.sample(at)
    }

    fn connected(&self, from: Point, to: Point) -> bool {
        self.reachable(from, to, Mobility::Infantry)
    }

    fn cluster_has_cover(&self, at: Point) -> bool {
        self.has_cover(at)
    }
}

fn sheltered(cell: &Cell) -> bool {
    cell.infantry && cell.cover.iter().any(|&h| h >= MIN_COVER)
}

/// Check a reserved destination again after the navigation revision changes.
/// The caller separately checks arrival before showing an occupied position.
pub fn protected(nav: &Navigation, at: Point) -> bool {
    valid(at) && nav.sample(at).as_ref().is_some_and(sheltered)
}

fn valid(p: Point) -> bool {
    p.into_iter().all(|v| (0.0..f64::from(SIDE)).contains(&v))
}

fn distance2([x, z]: Point, [u, v]: Point) -> f64 {
    (x - u) * (x - u) + (z - v) * (z - v)
}

// Prefer a taller obstacle on the assigned watch side. No enemy data is read.
// Normalize the watch vector once per order. A zero vector has no preferred side.
fn shielding(heights: [u8; 4], [x, z]: Point) -> f64 {
    heights
        .into_iter()
        .zip([x, z, -x, -z])
        .filter(|(h, _)| *h >= MIN_COVER)
        .map(|(h, projection)| f64::from(h.min(14)) * (2. + projection))
        .fold(0., f64::max)
}

struct Choice {
    at: Point,
    rank: [f64; 5],
}

struct Search<'a, F> {
    field: &'a F,
    occupied: &'a [Point; SQUAD * 2],
    tank: [Option<Point>; 2],
    origin: Point,
    slot: Point,
    center: Point,
    facing: Point,
    retreat: bool,
    radius2: f64,
    best: Option<Choice>,
}

impl<F: Field> Search<'_, F> {
    fn scan(&mut self, [x0, z0]: [u32; 2], [x1, z1]: [u32; 2]) {
        let half = f64::from(STEP) * 0.5;
        for z in (z0..=z1).step_by(STEP as usize) {
            let cz = f64::from(z) + half;
            let dz = cz - self.center[1];
            if dz * dz > self.radius2 {
                continue;
            }
            for x in (x0..=x1).step_by(STEP as usize) {
                let p = [f64::from(x) + half, cz];
                let d2 = distance2(self.center, p);
                if d2 > self.radius2 {
                    continue;
                }
                let Some(cell) = self.field.cell(p).filter(sheltered) else {
                    continue;
                };
                let protection = shielding(cell.cover, self.facing);
                // Withdrawal is by nearest reachable center. During a move,
                // a small slot deviation can buy stronger directional shelter.
                let rank = if self.retreat {
                    [d2, -protection, 0., p[1], p[0]]
                } else {
                    [
                        distance2(self.slot, p) - 16. * protection,
                        distance2(self.origin, p),
                        d2,
                        p[1],
                        p[0],
                    ]
                };
                if self.best.as_ref().is_some_and(|c| c.rank <= rank)
                    || self
                        .occupied
                        .iter()
                        .any(|&q| distance2(q, p) < DIAMETER * DIAMETER)
                    || self
                        .tank
                        .iter()
                        .flatten()
                        .any(|&q| distance2(q, p) < TANK_CLEARANCE * TANK_CLEARANCE)
                    || !self.field.connected(self.origin, p)
                {
                    continue;
                }
                self.best = Some(Choice { at: p, rank });
                if self.retreat {
                    self.radius2 = d2;
                }
            }
        }
    }

    fn find(mut self) -> Option<Point> {
        let bound = |v: f64| (v as u32).min(SIDE - 1) / STEP * STEP;
        self.scan(
            self.center.map(|v| bound(v - RADIUS)),
            self.center.map(|v| bound(v + RADIUS)),
        );
        if self.retreat && self.best.is_none() {
            self.expand();
        }
        self.best.map(|c| c.at)
    }

    // The ten-metre leash belongs only to Move. Visit each cluster at most
    // once, rejecting empty clusters and rings outside the best distance.
    fn expand(&mut self) {
        const N: i32 = SIDE.div_ceil(CLUSTER_SIZE) as i32;
        let [cx, cz] = self.center.map(|v| (v as u32 / CLUSTER_SIZE) as i32);
        self.radius2 = f64::INFINITY;
        for r in 0..N {
            let min = f64::from((r - 1).max(0)) * f64::from(CLUSTER_SIZE);
            if min * min > self.radius2 {
                break;
            }
            for dz in -r..=r {
                let step = if dz.abs() == r { 1 } else { 2 * r as usize };
                for dx in (-r..=r).step_by(step) {
                    let index = [cx + dx, cz + dz];
                    if !index.into_iter().all(|n| (0..N).contains(&n)) {
                        continue;
                    }
                    let lo = index.map(|n| n as u32 * CLUSTER_SIZE);
                    let hi = lo.map(|n| (n + CLUSTER_SIZE).min(SIDE) - 1);
                    let nearest = std::array::from_fn(|i| {
                        self.center[i].clamp(f64::from(lo[i]), f64::from(hi[i]))
                    });
                    if distance2(nearest, self.center) <= self.radius2
                        && self.field.cluster_has_cover(lo.map(f64::from))
                    {
                        self.scan(lo, hi);
                    }
                }
            }
        }
    }
}

/// Assign at most one shelter to each selected, living infantryman in roster order.
/// XZ units are 125 mm cells. Pass NaN for absent members and actual positions for
/// unselected ones. Unselected slots may contain already reserved destinations.
/// The two tank entries reserve its current location and its projected stop.
/// A move uses Some(objective) and formation slots. Only an
/// explicit withdrawal uses None. A missing result keeps the original move slot
/// or holds position on withdrawal. Facing is a direction, not a world position.
pub fn assign(
    nav: &Navigation,
    positions: [Point; SQUAD],
    slots: [Point; SQUAD],
    mask: u128,
    objective: Option<Point>,
    facing: Point,
    tank: [Option<Point>; 2],
) -> [Option<Point>; SQUAD] {
    allocate(nav, positions, slots, mask, objective, facing, tank)
}

fn allocate(
    field: &impl Field,
    positions: [Point; SQUAD],
    slots: [Point; SQUAD],
    mask: u128,
    objective: Option<Point>,
    facing: Point,
    tank: [Option<Point>; 2],
) -> [Option<Point>; SQUAD] {
    let mut result = [None; SQUAD];
    if objective.is_some_and(|p| !valid(p)) {
        return result;
    }
    let scale = facing[0].abs().max(facing[1].abs());
    let facing = if facing.into_iter().all(f64::is_finite) && scale > 0. {
        facing.map(|v| v / scale)
    } else {
        [0.; 2]
    };
    let selected = |i: usize| mask & (1 << i) != 0 && valid(positions[i]);
    // Reserve unselected members plus each selected member's fallback.
    // Commit each winning point immediately so later walkers keep clearance.
    let mut occupied = [[f64::NAN; 2]; SQUAD * 2];
    for (i, &origin) in positions.iter().enumerate() {
        if !valid(origin) {
            continue;
        }
        occupied[i] = origin;
        if valid(slots[i]) {
            if !selected(i) {
                occupied[SQUAD + i] = slots[i];
            } else if objective.is_some() {
                occupied[i] = slots[i];
            }
        }
    }
    for (i, &origin) in positions.iter().enumerate() {
        if !selected(i) || !field.connected(origin, origin) {
            continue;
        }
        let center = objective.unwrap_or(origin);
        let fallback = occupied[i];
        occupied[i] = [f64::NAN; 2];
        result[i] = Search {
            field,
            occupied: &occupied,
            tank,
            origin,
            slot: if valid(slots[i]) { slots[i] } else { center },
            center,
            facing,
            retreat: objective.is_none(),
            radius2: RADIUS * RADIUS,
            best: None,
        }
        .find();
        occupied[i] = result[i].unwrap_or(fallback);
    }
    result
}
