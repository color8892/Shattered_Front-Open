//! M2-08 game flight. Each live round emits one finite DDA segment per
//! simulation tick. Contact selection and the ordered commit belong to battle.
use crate::{ballistics::Shot, decal::preview_energy_j, map::SIDE, raycast::Ray};
use glam::DVec3;
use rayon::{ThreadPool, prelude::*};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};
use voxel_shared::TICK_HZ;

#[cfg(test)]
mod tests;

const CELLS_PER_M: f64 = 8.;
const DT: f64 = 1. / TICK_HZ as f64;
const LIFE: usize = 6 * TICK_HZ as usize;
const GRAVITY: f64 = 9.81;

#[derive(Clone, Copy)]
struct Round {
    id: u16,
    profile: usize,
    initial_j: f64,
}

impl Round {
    fn new(id: u16) -> Option<Self> {
        // Reuse the M2-05 preview energy scale. Neither the table nor this
        // preview provides a projectile mass. A06/A07 use a shared test scale.
        let (profile, initial_j) = match id {
            1 => (0, preview_energy_j(id)?),
            3 => (3, preview_energy_j(id)?),
            8 => (4, 8_000_000.),
            5 => (1, preview_energy_j(id)?),
            6 | 7 => (2, 8_000_000.),
            _ => return None,
        };
        Some(Self {
            id,
            profile,
            initial_j,
        })
    }

    // Balance curves fitted to the A01 and A05 range columns. The same
    // energy fraction drives forward drag, decal exits and kinetic armour.
    fn retained(self, m: f64) -> f64 {
        match self.id {
            1 if m < 500. => (7. - 3. * m / 500.) / 7.,
            1 if m < 1000. => (4. - 2. * (m - 500.) / 500.) / 7.,
            1 => (2. / 7.) / (1. + (m - 1000.) / 500.),
            3 if m < 500. => (9. - 3. * m / 500.) / 9.,
            3 if m < 1000. => (6. - 2. * (m - 500.) / 500.) / 9.,
            3 => (4. / 9.) / (1. + (m - 1000.) / 500.),
            5 => 1. - m / 25_000.,
            _ => 1. / (1. + m / 5000.),
        }
    }

    fn range(self, ratio: f64) -> f64 {
        match self.id {
            1 if ratio > 4. / 7. => (7. - ratio * 7.) * (500. / 3.),
            1 if ratio > 2. / 7. => 500. + (4. - ratio * 7.) * 250.,
            1 => 1000. + (2. / (7. * ratio) - 1.) * 500.,
            3 if ratio > 6. / 9. => (9. - ratio * 9.) * (500. / 3.),
            3 if ratio > 4. / 9. => 500. + (6. - ratio * 9.) * 250.,
            3 => 1000. + (4. / (9. * ratio) - 1.) * 500.,
            5 => (1. - ratio) * 25_000.,
            _ => (1. / ratio - 1.) * 5000.,
        }
    }
}

/// Convert a segment's representative midpoint energy to the contact point.
/// Distances are in cells from the segment origin. No flight history is needed.
pub fn contact_energy_j(shot: &Shot, distance_cells: f64) -> f64 {
    let Some(round) = Round::new(shot.ammo_id) else {
        return 0.;
    };
    let len = shot.ray.max_distance;
    if !distance_cells.is_finite()
        || !len.is_finite()
        || len <= 0.
        || !shot.energy_j.is_finite()
        || shot.energy_j <= 0.
    {
        return 0.;
    }
    let middle = round.range((shot.energy_j / round.initial_j).min(1.));
    let offset = (distance_cells.clamp(0., len) - len * 0.5) / CELLS_PER_M;
    round.initial_j * round.retained((middle + offset).max(0.)).max(0.)
}

/// Normal-incidence game value. A06 and A07 are not kinetic penetrators.
pub fn penetration_mm(ammo_id: u16, energy_j: f64) -> f64 {
    let Some(round) = Round::new(ammo_id) else {
        return 0.;
    };
    if !energy_j.is_finite() || energy_j < 0. {
        return 0.;
    }
    let ratio = (energy_j / round.initial_j).min(1.);
    match ammo_id {
        1 => 7. * ratio,
        3 => 9. * ratio,
        8 => 400.,
        5 => 500. * ratio,
        6 => 450.,
        7 => 30.,
        _ => 0.,
    }
}

#[derive(Clone, Copy, Default)]
struct Offset {
    forward: f64,
    drop: f64,
}
struct Path([Offset; LIFE + 1]);

impl Path {
    // All units of one type share the same 30 Hz offsets. Store relative
    // distances in metres, never a pre-selected contact or a fixed endpoint.
    fn new(id: u16, muzzle_mps: f64) -> Self {
        let round = Round {
            id,
            profile: 0,
            initial_j: 1.,
        };
        let mut data = [Offset::default(); LIFE + 1];
        let mut previous = data[0];
        let mut falling = 0.;
        let mut speed = muzzle_mps;
        for step in &mut data[1..] {
            let middle = previous.forward + speed * DT * 0.5;
            step.forward = previous.forward + muzzle_mps * round.retained(middle).sqrt() * DT;
            let next_speed = muzzle_mps * round.retained(step.forward).sqrt();
            let down = falling * (next_speed / speed) + GRAVITY * DT;
            step.drop = previous.drop + (falling + down) * DT * 0.5;
            speed = next_speed;
            falling = down;
            previous = *step;
        }
        Self(data)
    }

    // Solve against the actual piecewise-linear DDA segments, including the
    // first one. A ground aim point therefore doesn't miss at tick boundaries.
    fn aim(&self, delta: DVec3) -> Option<DVec3> {
        let mut lifted = delta;
        for _ in 0..8 {
            let distance = lifted.length();
            let end = self.0.partition_point(|p| p.forward < distance);
            let a = self.0[end.checked_sub(1)?];
            let b = *self.0.get(end)?;
            let t = (distance - a.forward) / (b.forward - a.forward);
            let next = delta + DVec3::Y * (a.drop + (b.drop - a.drop) * t);
            if (next.y - lifted.y).abs() < 1e-9 {
                return next.try_normalize();
            }
            lifted = next;
        }
        None
    }
}

struct Body {
    shooter: u32,
    projectile: u32,
    ammo: Round,
    tick: usize,
    origin: DVec3,
    direction: DVec3,
}

impl Body {
    fn segment(&self, paths: &[Path; 5]) -> Shot {
        let path = &paths[self.ammo.profile].0;
        let a = path[self.tick];
        let b = path[self.tick + 1];
        let point = |s: Offset| {
            self.origin + (self.direction * s.forward - DVec3::Y * s.drop) * CELLS_PER_M
        };
        let start = point(a);
        let displacement = point(b) - start;
        Shot {
            shooter_id: self.shooter,
            projectile_id: self.projectile,
            ammo_id: self.ammo.id,
            energy_j: self.ammo.initial_j * self.ammo.retained((a.forward + b.forward) * 0.5),
            ray: Ray {
                origin: start.to_array(),
                direction: displacement.to_array(),
                max_distance: displacement.length(),
            },
        }
    }
}

/// Reusable pool. The simulation orders launches and retires confirmed contacts.
/// Travel is independent of the number of render frames between ticks.
pub struct FlightPool {
    capacity: usize,
    paths: [Path; 5],
    bodies: Vec<Body>,
    segments: Vec<Shot>,
}

impl FlightPool {
    /// Reserve one output per live round and prepare the A01/A03/A05/A06/A07/A08 paths.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            paths: [
                Path::new(1, 715.),
                Path::new(5, 1650.),
                Path::new(7, 1140.),
                Path::new(3, 840.),
                Path::new(8, 255.),
            ],
            bodies: Vec::with_capacity(capacity),
            segments: Vec::with_capacity(capacity),
        }
    }
    /// Current live round count.
    pub fn len(&self) -> usize {
        self.bodies.len()
    }
    /// True if no round is in flight.
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }
    /// Remove all rounds and stale output, retaining allocations.
    pub fn clear(&mut self) {
        self.bodies.clear();
        self.segments.clear();
    }
    /// Aim at a stationary point in voxel coordinates, with drop compensation.
    /// Duplicate IDs, full capacity and invalid shots leave the pool unchanged.
    pub fn launch(
        &mut self,
        shooter_id: u32,
        projectile_id: u32,
        ammo_id: u16,
        origin: [f64; 3],
        target: [f64; 3],
    ) -> bool {
        self.add(shooter_id, projectile_id, ammo_id, origin, target, true)
    }
    /// Fire directly along the sight line to measure uncompensated drop.
    pub fn launch_level(
        &mut self,
        shooter_id: u32,
        projectile_id: u32,
        ammo_id: u16,
        origin: [f64; 3],
        target: [f64; 3],
    ) -> bool {
        self.add(shooter_id, projectile_id, ammo_id, origin, target, false)
    }
    fn add(
        &mut self,
        shooter: u32,
        projectile: u32,
        ammo_id: u16,
        origin: [f64; 3],
        target: [f64; 3],
        correct: bool,
    ) -> bool {
        if self.len() >= self.capacity
            || self
                .bodies
                .iter()
                .any(|b| (b.shooter, b.projectile) == (shooter, projectile))
        {
            return false;
        }
        let Some(ammo) = Round::new(ammo_id) else {
            return false;
        };
        let origin = DVec3::from_array(origin);
        let delta = (DVec3::from_array(target) - origin) / CELLS_PER_M;
        let side = f64::from(SIDE);
        if !(0.0..side).contains(&origin.x)
            || !(0.0..side).contains(&origin.z)
            || !(0.0..=f64::from(crate::map::HEIGHT)).contains(&origin.y)
            || !delta.is_finite()
            || delta.length_squared() <= 1e-16
        {
            return false;
        }
        let direction = if correct {
            self.paths[ammo.profile].aim(delta)
        } else {
            delta.try_normalize()
        };
        let Some(direction) = direction.filter(|d| d.is_normalized()) else {
            return false;
        };
        self.bodies.push(Body {
            shooter,
            projectile,
            ammo,
            tick: 0,
            origin,
            direction,
        });
        true
    }
    /// One segment per live round, in original launch order. A final segment
    /// crossing the boundary is still traced even if its round has expired.
    pub fn advance(&mut self, pool: &ThreadPool) -> &[Shot] {
        self.segments.clear();
        if self.bodies.is_empty() {
            return &self.segments;
        }
        let bodies = &self.bodies;
        let paths = &self.paths;
        if bodies.len() >= 16 && pool.current_num_threads() > 1 {
            let out = &mut self.segments;
            pool.install(|| {
                bodies
                    .par_iter()
                    .map(|body| body.segment(paths))
                    .collect_into_vec(out)
            });
        } else {
            self.segments
                .extend(bodies.iter().map(|body| body.segment(paths)));
        }
        let mut segments = self.segments.iter();
        self.bodies.retain_mut(|body| {
            body.tick += 1;
            let Some(segment) = segments.next() else {
                return false;
            };
            let r = segment.ray;
            let p = DVec3::from_array(r.origin) + DVec3::from_array(r.direction);
            let side = f64::from(SIDE);
            body.tick < LIFE
                && p.y >= 0.
                && (0.0..side).contains(&p.x)
                && (0.0..side).contains(&p.z)
        });
        &self.segments
    }
    /// Consume one confirmed projectile without changing order among survivors.
    pub fn retire(&mut self, shooter_id: u32, projectile_id: u32) -> bool {
        if let Some(i) = self
            .bodies
            .iter()
            .position(|b| (b.shooter, b.projectile) == (shooter_id, projectile_id))
        {
            self.bodies.remove(i);
            true
        } else {
            false
        }
    }
    /// Hash the complete dynamic flight state, independent of scratch buffers and worker count.
    pub fn state_hash(&self) -> u64 {
        let mut h = FxHasher::default();
        self.capacity.hash(&mut h);
        self.len().hash(&mut h);
        for b in &self.bodies {
            (b.shooter, b.projectile, b.ammo.id, b.tick).hash(&mut h);
            b.origin.to_array().map(f64::to_bits).hash(&mut h);
            b.direction.to_array().map(f64::to_bits).hash(&mut h);
        }
        h.finish()
    }
}
