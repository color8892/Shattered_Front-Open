//! Ten world-space particles using the same part IDs as the infantry atlas.
//! Positions in 125 mm cells, velocities in cells per fixed simulation step.
use super::{Battle, Demolition, Unit};
use crate::{
    map::{HEIGHT, SIDE},
    raycast::Grid,
};
use glam::{Vec3, vec3};
use rayon::prelude::*;
use std::hash::{Hash, Hasher};

const N: usize = 10;
const PARENT: [usize; N] = [0, 0, 0, 2, 0, 4, 0, 6, 0, 8];
const RADIUS: [f32; N] = [1.38, 1.18, 0.76, 0.62, 0.76, 0.62, 0.85, 0.76, 0.85, 0.76];
const LINKS: [f32; N] = [0., 3.65, 2.2, 2.5, 2.2, 2.5, 4., 3.15, 4., 3.15];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Index is the high nibble of the atlas ID minus one.
    pub centers: [[f32; 3]; N],
    pub detached: u16,
    pub asleep: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Rig {
    x: [Vec3; N],
    v: [Vec3; N],
    quiet: u8,
    support: u16,
    detached: u16,
}

fn solid(world: &impl Grid, p: Vec3) -> bool {
    if p.y < 0. || p.x < 0. || p.z < 0. || p.x >= SIDE as f32 || p.z >= SIDE as f32 {
        return true;
    }
    p.y < HEIGHT as f32 && world.material(p.as_uvec3().to_array()) != 0
}

impl Rig {
    pub(super) fn spawn(u: &Unit, incoming: [f64; 3], energy: f64, low: bool) -> Self {
        let origin = Vec3::from(u.body.position.map(|x| x as f32));
        let (s, c) = libm::sincosf(u.yaw as f32);
        let right = vec3(c, 0., -s);
        let front = vec3(s, 0., c);
        let up = if low { front } else { Vec3::Y };
        let waist = if low {
            origin + Vec3::Y * 1.5 - front * 2.
        } else {
            origin + up * 6.6
        };
        let mut x = [waist; N];
        x[0] += up * 2.;
        x[1] += up * 5.65;
        for (k, side) in [-1., 1.].into_iter().enumerate() {
            let a = 2 + k * 2;
            x[a] += right * (side * 2.) + up * 2.8;
            x[a + 1] += right * (side * 2.35) + up * 0.4 + front * 0.5;
            x[a + 4] += right * side - up * 1.75;
            x[a + 5] += right * (side * 1.2) - up * 4.9;
        }
        let force =
            Vec3::from(incoming.map(|n| n as f32)) * (energy as f32 / 20000.).clamp(0., 1.4);
        let mut v =
            std::array::from_fn(|i| (force - front * 0.34) * (if i < 6 { 1. } else { 0.15 }));
        let detached = if energy >= 12000. {
            u.aid.wounds & 0x3fe
        } else {
            0
        };
        for (i, speed) in v.iter_mut().enumerate().skip(1) {
            if detached & (1 << i) != 0 {
                *speed += force + Vec3::Y * 0.42;
            }
        }
        Self {
            x,
            v,
            quiet: 0,
            support: 0,
            detached,
        }
    }

    fn pose(self) -> Pose {
        Pose {
            centers: self.x.map(|v| v.to_array()),
            detached: self.detached,
            asleep: self.quiet >= 15,
        }
    }

    fn support(&self, world: &impl Grid) -> u16 {
        let mut mask = 0;
        for (i, p) in self.x.iter().enumerate() {
            if solid(world, *p - Vec3::Y * (RADIUS[i] + 0.08)) {
                mask |= 1 << i;
            }
        }
        mask
    }

    fn advance(&mut self, world: &impl Grid, impacts: &[([f64; 3], bool)]) {
        for &(point, explosive) in impacts {
            if !explosive {
                continue;
            }
            let center = Vec3::from(point.map(|n| n as f32));
            let mut closest = (f32::MAX, 0);
            for i in 0..N {
                let delta = self.x[i] - center;
                let distance = delta.length();
                if distance < closest.0 {
                    closest = (distance, i);
                }
                if distance < 24. {
                    self.v[i] +=
                        (delta.normalize_or_zero() + Vec3::Y * 0.45) * (1. - distance / 24.) * 1.8;
                    self.quiet = 0;
                }
            }
            if closest.0 < 4. && closest.1 != 0 {
                self.detached |= 1 << closest.1;
            }
        }
        if self.quiet >= 15 {
            if self.support(world) == self.support {
                return;
            }
            self.quiet = 0;
        }
        let before = self.x;
        // Two 60 Hz substeps. Local order fixes constraint convergence and avoids reductions.
        for _ in 0..2 {
            let old = self.x;
            for (x, v) in self.x.iter_mut().zip(&mut self.v) {
                v.y -= 9.81 * 8. / 1800.;
                *x += v.clamp_length_max(2.) * 0.5;
            }
            for _ in 0..4 {
                for (i, &parent) in PARENT.iter().enumerate().skip(1) {
                    if self.detached & (1 << i) != 0 {
                        continue;
                    }
                    let delta = self.x[i] - self.x[parent];
                    let corr = delta.normalize_or_zero() * (delta.length() - LINKS[i]);
                    let w = if parent == 0 { 0.2 } else { 0.45 };
                    self.x[i] -= corr * (1. - w);
                    self.x[parent] += corr * w;
                }
                for (i, x) in self.x.iter_mut().enumerate() {
                    // Slide along walls. Displacement is bounded before vertical collision.
                    let mut trial = old[i];
                    for axis in [0, 2] {
                        let d = (x[axis] - old[i][axis]).clamp(-0.95, 0.95);
                        trial[axis] += d;
                        if solid(world, trial) {
                            trial[axis] = old[i][axis];
                        }
                    }
                    x.x = trial.x;
                    x.z = trial.z;
                    x.y = x.y.clamp(old[i].y - 0.95, old[i].y + 0.95);
                    let foot = *x - Vec3::Y * RADIUS[i];
                    if solid(world, foot) {
                        x.y = foot.y.floor() + 1. + RADIUS[i];
                    } else if x.y > old[i].y && solid(world, *x + Vec3::Y * RADIUS[i]) {
                        x.y = old[i].y;
                    }
                }
            }
            self.support = self.support(world);
            for (i, v) in self.v.iter_mut().enumerate() {
                *v = (self.x[i] - old[i]) * 1.98;
                if self.support & (1 << i) != 0 {
                    *v *= 0.64;
                }
            }
        }
        if self.support != 0
            && before
                .iter()
                .zip(self.x)
                .all(|(a, b)| a.distance_squared(b) < 0.0009)
        {
            self.quiet += 1;
            if self.quiet >= 15 {
                self.v.fill(Vec3::ZERO);
            }
        } else {
            self.quiet = 0;
        }
    }

    fn hash(&self, h: &mut impl Hasher) {
        (self.quiet, self.detached, self.support).hash(h);
        for p in self.x.iter().chain(&self.v) {
            p.to_array().map(f32::to_bits).hash(h);
        }
    }
}

impl Battle {
    pub(super) fn step_ragdolls(&mut self, damage: &Demolition) {
        let world = damage.storage();
        let impacts = &self.impacts;
        let mut count = 0;
        for (slot, u) in self.rigs.iter_mut().zip(&self.state.units) {
            if !u.destroyed || u.tank() || u.aid.evacuated {
                *slot = None;
            } else {
                slot.get_or_insert_with(|| {
                    Rig::spawn(u, [0.; 3], 0., u.reaction.prone() || u.aid.fallen)
                });
                count += 1;
            }
        }
        let step = |r: &mut Option<Rig>| {
            if let Some(r) = r {
                r.advance(world, impacts)
            }
        };
        if count >= 4 {
            self.pool
                .install(|| self.rigs.par_iter_mut().for_each(step));
        } else {
            self.rigs.iter_mut().for_each(step);
        }
        for (out, r) in self.state.ragdolls.iter_mut().zip(&self.rigs) {
            *out = r.map(Rig::pose);
        }
    }
    pub(super) fn hash_rigs(&self, h: &mut impl Hasher) {
        for r in &self.rigs {
            r.is_some().hash(h);
            if let Some(r) = r {
                r.hash(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Floor(u32);
    #[test]
    fn parallel_falls_match_serial_after_blast_and_floor_loss() {
        let simulate = |workers| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let mut bodies: [Rig; 4] = std::array::from_fn(|j| Rig {
                x: std::array::from_fn(|i| {
                    vec3(100. + j as f32 * 8., 22. - i as f32, 100. + i as f32 * 0.25)
                }),
                v: [Vec3::Z * 0.3; N],
                quiet: 0,
                support: 0,
                detached: 0,
            });
            let mut hash = rustc_hash::FxHasher::default();
            for t in 0..90 {
                let world = Floor(if t < 45 { 8 } else { 4 });
                let blast = [([103., 11., 101.], true)];
                let impacts = if t == 25 { &blast[..] } else { &[] };
                let update = |rig: &mut Rig| rig.advance(&world, impacts);
                if workers == 1 {
                    bodies.iter_mut().for_each(update);
                } else {
                    pool.install(|| bodies.par_iter_mut().for_each(update));
                }
                for body in &bodies {
                    assert!(body.x.iter().all(|v| v.is_finite() && v.y >= 4.));
                    body.hash(&mut hash);
                }
            }
            hash.finish()
        };
        let reference = simulate(1);
        assert_eq!(reference, simulate(6));
        assert_eq!(reference, simulate(8));
    }

    impl Grid for Floor {
        fn material(&self, [_, y, _]: [u32; 3]) -> u8 {
            u8::from(y < self.0)
        }
    }

    #[test]
    fn sleep_wake_and_detach() {
        let mut rig = Rig {
            x: std::array::from_fn(|i| vec3(100. + i as f32 * 5., 8. + RADIUS[i], 100.)),
            v: [Vec3::ZERO; N],
            quiet: 0,
            support: 0,
            detached: 0x3fe,
        };
        for _ in 0..24 {
            rig.advance(&Floor(8), &[]);
        }
        assert!(rig.pose().asleep);
        let mut hit = rig;
        let p = hit.x[1].to_array().map(f64::from);
        hit.detached = 0;
        hit.advance(&Floor(8), &[(p, true)]);
        assert_eq!(hit.detached, 2);
        assert!(!hit.pose().asleep);
        rig.advance(&Floor(2), &[]);
        assert!(!rig.pose().asleep);
        assert!(rig.x[0].y < 8. + RADIUS[0]);
    }
}
