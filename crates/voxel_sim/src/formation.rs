//! SP-02. Per-squad planning for eight U01 slots. XZ coordinates are in
//! voxels. Battle owns orders and routes, movement owns physical collision.
//! A slot always refers to the same soldier, even after deaths or a split.
use crate::{
    map::SIDE,
    movement::{Body, Motion},
};
use glam::DVec2;
use std::f64::consts::{FRAC_PI_4, PI, TAU};

#[cfg(test)]
mod tests;

const N: usize = crate::battle::TANK;
type Points = [Option<[f64; 2]>; N];
const LATERAL: f64 = 9.;
const DEPTH: f64 = 13.;

/// Place one or two ranks centred on the order. Only selected, live soldiers
/// have a position. An invalid order returns no slots. Recompute on a new
/// command or roster change, not every tick. Cover may override these slots.
pub fn layout(positions: Points, at: [f64; 2]) -> Points {
    let inside = |p: [f64; 2]| p.into_iter().all(|v| (0.0..f64::from(SIDE)).contains(&v));
    let mut ids = [0_usize; N];
    let mut start = [DVec2::ZERO; N];
    let mut n = 0;
    let mut sum = DVec2::ZERO;
    for (i, &p) in positions.iter().enumerate() {
        if let Some(xz) = p.filter(|p| inside(*p)) {
            ids[n] = i;
            start[n] = DVec2::from_array(xz);
            n += 1;
            sum += start[n - 1];
        }
    }
    if n == 0 || !inside(at) {
        return [None; N];
    }
    let center = DVec2::from_array(at);
    let axis = (center - sum / n as f64)
        .try_normalize()
        .unwrap_or(DVec2::X);
    let front = if n <= 4 { n } else { n.div_ceil(2) };
    let rear = n - front;
    let mut slots = [DVec2::ZERO; N];
    let mut lo = DVec2::ZERO;
    let mut hi = DVec2::ZERO;
    for (i, slot) in slots[..n].iter_mut().enumerate() {
        let (rank, index, count) = if i < front {
            (rear as f64, i, front)
        } else {
            (-(front as f64), i - front, rear)
        };
        let lateral = index as f64 - 0.5 * (count - 1) as f64;
        *slot = axis * (rank * DEPTH / n as f64) + axis.perp() * (lateral * LATERAL);
        lo = lo.min(*slot);
        hi = hi.max(*slot);
    }
    // Translate the whole footprint at edges. Clamping individuals can
    // collapse adjacent slots into a single unattainable goal.
    // The outermost nav cell cannot support a complete infantry sweep.
    // Centre the outer rank on or beyond the first viable navigation site.
    let margin = DVec2::splat(f64::from(crate::navigation::STEP) * 1.5);
    let anchor = center.clamp(margin - lo, DVec2::splat(f64::from(SIDE)) - margin - hi);
    for slot in &mut slots[..n] {
        *slot += anchor;
    }

    // Large orders use stable nearest-free assignment, never a 2^50 table.
    if n > 8 {
        let mut out = [None; N];
        let mut free = (1u64 << n) - 1;
        for i in 0..n {
            let j = (0..n)
                .filter(|&j| free & (1 << j) != 0)
                .min_by(|&a, &b| {
                    start[i]
                        .distance_squared(slots[a])
                        .total_cmp(&start[i].distance_squared(slots[b]))
                })
                .unwrap();
            free &= !(1 << j);
            out[ids[i]] = Some(slots[j].to_array());
        }
        return out;
    }
    // Minimum total squared displacement using a bounded subset table.
    // State: the first popcount(mask) live soldiers have consumed mask's slots.
    // Equal costs keep the first assignment (ascending slot order).
    let mut cost = [f64::INFINITY; 1 << 8];
    let mut choice = [0_u8; 1 << 8];
    cost[0] = 0.;
    let full = (1_usize << n) - 1;
    for mask in 1..=full {
        let origin = start[mask.count_ones() as usize - 1];
        let mut bits = mask;
        while bits != 0 {
            let j = bits.trailing_zeros() as usize;
            let candidate = cost[mask ^ (1 << j)] + origin.distance_squared(slots[j]);
            if candidate < cost[mask] {
                cost[mask] = candidate;
                choice[mask] = j as u8;
            }
            bits &= bits - 1;
        }
    }
    let mut mask = full;
    let mut goals = [None; N];
    for &i in ids[..n].iter().rev() {
        let slot = choice[mask] as usize;
        goals[i] = Some(slots[slot].to_array());
        mask ^= 1 << slot;
    }
    goals
}

/// Distribute observation sectors among the eligible live slots (low bit
/// first). With a player-specified yaw, more than half face the forward
/// 90 degrees. Fire and travel directions take precedence in Battle.
pub fn watch(mask: u128, primary_yaw: Option<f64>) -> [Option<f64>; N] {
    let count = mask.count_ones() as usize;
    let front = count / 2 + 1;
    let mut rank = 0;
    std::array::from_fn(|i| {
        if mask & (1 << i) == 0 {
            return None;
        }
        let angle = match primary_yaw.filter(|v| v.is_finite()) {
            None => TAU * rank as f64 / count as f64,
            Some(main) if rank < front => {
                main + FRAC_PI_4 * ((2 * rank + 1) as f64 / front as f64 - 1.)
            }
            Some(main) => {
                let rear = count - front;
                main + PI + PI * ((rank - front) as f64 - (rear - 1) as f64 * 0.5) / rear as f64
            }
        };
        rank += 1;
        Some((angle + PI).rem_euclid(TAU) - PI)
    })
}

fn xz(body: Body) -> DVec2 {
    let [x, _, z] = body.position;
    DVec2::new(x, z)
}

fn point(p: Option<[f64; 2]>) -> Option<DVec2> {
    p.map(DVec2::from_array).filter(|v| v.is_finite())
}

// Local steering only. The real sweep in movement::advance still decides
// if there is headroom and support at the proposed position.
fn sidestep(
    here: DVec2,
    toward: DVec2,
    delta: DVec2,
    radius: f64,
    last_blocked: Option<DVec2>,
) -> DVec2 {
    let dist = delta.length();
    let normal = delta / dist;
    let lateral = normal.perp();
    // Exactly head-on: both pick the same side relative to their own travel.
    let preferred = if lateral.dot(toward) < -1e-8 { -1. } else { 1. };
    // Do not keep pushing into a wall if the other flank is open.
    let retry = last_blocked.is_some_and(|last| lateral.dot(last - here) * preferred > 1e-8);
    let sign = if retry { -preferred } else { preferred };
    let sin = ((radius + 0.35) / dist).min(1.);
    let tangent = normal * (1. - sin * sin).sqrt() + lateral * (sign * sin);
    here + tangent * 4.
}

/// Coordinate live foot soldiers for one fixed step. Supply the previous
/// bodies including stationary friends, the next waypoint and the ultimate
/// goal of each active route. Pass a live tank even if immobilised.
/// A returned None on an active route means stop for this tick only. Never
/// consume a route node on a sidestep or discard the original destination.
pub fn pace_with_tank(
    bodies: [Body; N],
    waypoints: Points,
    destinations: Points,
    tank: Option<Body>,
) -> Points {
    let positions = bodies.map(xz);
    let next = waypoints.map(point);
    let goals = destinations.map(point);
    let remaining: [f64; N] =
        std::array::from_fn(|i| goals[i].map_or(0., |goal| goal.distance(positions[i])));
    std::array::from_fn(|i| {
        let target = next[i]?;
        let body = bodies[i];
        let here = positions[i];
        if !body.enabled || !here.is_finite() {
            return None;
        }
        let step = target - here;
        let Some(dir) = step.try_normalize() else {
            return Some(target.to_array());
        };
        let length = step.length();
        let mut steer = target;
        let mut nearest = f64::INFINITY;
        let mut wait = false;
        let mut close = false;
        for (j, other) in bodies.iter().copied().chain(tank).enumerate() {
            if i == j || (j < N && !other.enabled) {
                continue;
            }
            let delta = xz(other) - here;
            let radius = body.mobility.radius() + other.mobility.radius();
            let d2 = delta.length_squared();
            if !d2.is_finite() || d2 < 1e-12 {
                continue;
            }
            // Ease leaders off the throttle when a moving friend is falling
            // behind. No chain of permanent holds: never wait for a stopped,
            // blocked or unreachable friend, nor impede a crowded exit.
            if j < N && next[j].is_some() {
                close |= d2 < 9. * 9.;
                wait |= body.motion == Motion::Moving
                    && other.motion == Motion::Moving
                    && goals[i]
                        .zip(goals[j])
                        .is_some_and(|(a, b)| a.distance_squared(b) < 48. * 48.)
                    && remaining[j] - remaining[i] > 40.;
            }
            if d2 > (radius + 3.) * (radius + 3.) {
                continue;
            }
            let along = delta.dot(dir);
            let miss = delta - dir * along.min(length);
            if along <= 0. || miss.length_squared() >= (radius + 0.15) * (radius + 0.15) {
                continue;
            }
            // A final point inside an occupied footprint cannot be reached
            // by circling it. Let the physical sweep report Blocked until
            // the occupant moves or the order changes. An exact tangent
            // endpoint is also safe to approach directly.
            if goals[i] == Some(target)
                && (along >= length || (delta - step).length_squared() < radius * radius)
            {
                continue;
            }
            if j < N
                && other.motion != Motion::Blocked
                && let Some(friend) = next[j]
                && let Some(heading) = (friend - positions[j]).try_normalize()
                && heading.dot(dir) > 0.
            {
                // Priority in a funnel: first by progress along the merged
                // axis, then by slot. A leader can always advance first.
                let ahead = delta.dot(heading + dir);
                if ahead > 0.5 || (ahead.abs() <= 0.5 && j < i) {
                    return None;
                }
            }
            let clearance = d2.sqrt() - radius;
            if clearance < nearest {
                nearest = clearance;
                let toward = goals[i]
                    .filter(|_| (delta - step).length_squared() < radius * radius)
                    .map_or(dir, |goal| goal - here);
                let prior = if body.motion == Motion::Blocked {
                    point(body.goal)
                } else {
                    None
                };
                steer = sidestep(here, toward, delta, radius, prior);
            }
        }
        (!wait || close || nearest.is_finite()).then_some(steer.to_array())
    })
}
