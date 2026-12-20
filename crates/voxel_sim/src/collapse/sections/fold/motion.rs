//! Hinged rotation until the failing edge crushes, then free motion about
//! the mass centre. Only voxelization runs at half the 30 Hz solver rate.
use super::support::Balance;
use super::*;
use rustc_hash::FxHashSet;

const DT: f64 = 1. / 30.;
const GRAVITY: f64 = 9.81 * 8.; // 125 mm cells
const Q: f64 = 1_000_000.;

#[derive(Default, Hash)]
struct Dynamics {
    // Quantize only the state carried into the next tick for replay hashing.
    angle: i64,
    omega: i64,
    x: i64,
    y: i64,
    vx: i64,
    vy: i64,
    released: bool,
}

impl Dynamics {
    fn start(b: Balance) -> Self {
        Self {
            x: i64::from(b.pivot - b.centre) * 1_000_000,
            y: i64::from(b.height) * 1_000_000,
            released: b.unsupported,
            ..Self::default()
        }
    }

    fn advance(&mut self, b: Balance) {
        let q = |v: f64| libm::round(Q * v) as i64;
        let theta = self.angle as f64 / Q;
        let speed = self.omega as f64 / Q;
        if self.released {
            // No external torque about the centre of mass during free fall.
            self.angle += q(speed * DT);
            self.x += q(self.vx as f64 / Q * DT);
            self.y += q(self.vy as f64 / Q * DT - GRAVITY * DT * DT * 0.5);
            self.vy -= q(GRAVITY * DT);
            return;
        }
        let lever = self.x as f64 / Q;
        let accel = GRAVITY * lever.max(0.) / f64::from(b.inertia.max(1));
        let next = theta + DT * (speed + 0.5 * accel * DT);
        let (s, c) = libm::sincos(next);
        let reach = f64::from(b.pivot - b.centre);
        let h = f64::from(b.height);
        let x = reach * c + h * s;
        let y = h * c - reach * s;
        let omega = speed + accel * DT;
        self.angle = q(next);
        self.omega = q(omega);
        self.x = q(x);
        self.y = q(y);
        // A two-cell crush stroke shears the remaining joints. Preserve
        // tangential velocity when the support reaction goes to zero.
        if s * f64::from(b.pivot) >= 2. || lever <= 0. {
            self.released = true;
            self.vx = q(omega * y);
            self.vy = q(-omega * x);
        }
    }

    fn pose(&self, b: Balance) -> Pose {
        let theta = self.angle as f64 / Q;
        let (s, c) = libm::sincos(theta);
        let reach = f64::from(b.pivot - b.centre);
        let h = f64::from(b.height);
        let dx = self.x as f64 / Q - (reach * c + h * s);
        let dy = self.y as f64 / Q - (h * c - reach * s);
        Pose {
            pivot: b.pivot,
            a: libm::round(32768. * s / (1. + c)) as i32,
            b: libm::round(32768. * s) as i32,
            dx: libm::round(dx) as i32,
            dy: libm::round(dy) as i32,
        }
    }
}

#[derive(Clone, Copy)]
struct Pose {
    pivot: i32,
    a: i32,
    b: i32,
    dx: i32,
    dy: i32,
}
impl Pose {
    // Every shear is bijective. Discretizing a rigid transform directly can
    // duplicate cells, erase holes or create mass in adjacent strips.
    fn cell(self, r: i32, t: i32) -> (i32, i32) {
        let shift = |v: i32| (self.a * (2 * v + 1) + 32768).div_euclid(65536);
        let x = self.pivot - r + shift(t);
        let y = t - (self.b * x + 16384).div_euclid(32768);
        (x + shift(y) - self.pivot - 1 + self.dx, y + self.dy)
    }
}
type Point = [u32; 3];

#[derive(Hash, Clone, Copy)]
struct Part {
    r: u8,
    t: u8,
    mat: u8,
    position: Point,
}
#[derive(Hash, Default)]
struct Lane {
    moving: Vec<Part>,
    limit: i32,
    // Crushed material is released only when the moving shell settles.
    chips: Vec<(i32, u32, u8)>,
}
#[derive(Hash, Default)]
pub(super) struct Motion {
    tick: usize,
    balance: Option<Balance>,
    dynamics: Dynamics,
    lanes: Vec<Lane>,
}
struct Update {
    lane: Lane,
    edits: Vec<Edit>,
    spans: Vec<[u32; 4]>,
    lost: usize,
}

impl Motion {
    pub(super) fn new(b: Balance) -> Self {
        Self {
            balance: Some(b),
            dynamics: Dynamics::start(b),
            ..Self::default()
        }
    }
}
impl Fold {
    fn moving_lane(
        &self,
        k: u32,
        grid: &Destructible,
        sites: &[[u32; 4]],
        motion: &Motion,
        pose: Pose,
        landed: bool,
    ) -> Update {
        let [x, z, w, base, h] = self.site;
        let edge = if self.x_axis { x } else { z };
        let pos = |d: i32, y: u32| {
            let u = (edge as i32 + if self.positive { w as i32 + d } else { -d - 1 }) as u32;
            if self.x_axis {
                [u, base + y, z + k]
            } else {
                [x + k, base + y, u]
            }
        };
        let mut initial = Lane::default();
        let last = if let Some(l) = motion.lanes.get(k as usize) {
            l
        } else {
            initial.limit = h as i32;
            for d in 0..initial.limit {
                let [a, _, b] = pos(d, 0);
                if a >= SIDE
                    || b >= SIDE
                    || sites
                        .iter()
                        .any(|&[i, j, s, r]| (i..i + s).contains(&a) && (j..j + r).contains(&b))
                    || (0..w).any(|r| grid.material(pos(d, r)) != AIR)
                {
                    initial.limit = d;
                    break;
                }
            }
            for t in 0..h {
                for r in 0..w {
                    let position = pos(-(r as i32) - 1, t);
                    let mat = grid.material(position);
                    if mat > BEDROCK {
                        initial.moving.push(Part {
                            r: r as u8,
                            t: t as u8,
                            mat,
                            position,
                        });
                    }
                }
            }
            &initial
        };
        let mut lane = Lane {
            limit: last.limit,
            chips: last.chips.clone(),
            moving: Vec::with_capacity(last.moving.len()),
        };
        let mut old = FxHashSet::default();
        let mut edits = Vec::with_capacity(last.moving.len() * 2);
        let mut spans = Vec::new();
        // Never resurrect a part destroyed by a shot between poses.
        for part in &last.moving {
            if grid.material(part.position) == part.mat {
                old.insert(part.position);
                edits.push(Edit {
                    voxel: part.position,
                    before: part.mat,
                    after: AIR,
                });
            }
        }
        let mut lost = 0;
        for &part in &last.moving {
            if !old.contains(&part.position) {
                continue;
            }
            let (d, y) = pose.cell(part.r.into(), part.t.into());
            let p = pos(d, y.max(0) as u32);
            let hits = d >= last.limit
                || d < -(w as i32)
                || y < 0
                || (!old.contains(&p) && grid.material(p) != AIR);
            if hits || landed {
                lane.chips.push((
                    d.clamp(-(w as i32), last.limit - 1),
                    u32::from(part.t),
                    part.mat,
                ));
                if y < 0 && d >= -(w as i32) && d < last.limit && part.position[1] > base {
                    spans.push([p[0], p[2], base, part.position[1]]);
                }
                continue;
            }
            lane.moving.push(Part {
                position: p,
                ..part
            });
            edits.push(Edit {
                voxel: p,
                before: AIR,
                after: part.mat,
            });
            if p[1] < part.position[1] && p[1] <= base + 14 {
                spans.push([p[0], p[2], p[1], part.position[1]]);
            }
        }
        if landed {
            let rubble = super::rubble::settle(self, k, grid, &old, &lane.chips, last.limit);
            lost = lane.chips.len() - rubble.len();
            for e in &rubble {
                let [a, y, b] = e.voxel;
                if y <= base + 14 {
                    spans.push([a, b, y, base + 24]);
                }
            }
            edits.extend(rubble);
            lane.chips.clear();
        }
        Update {
            lane,
            edits,
            spans,
            lost,
        }
    }

    pub(super) fn animate_fold(
        &mut self,
        grid: &mut Destructible,
        pool: &ThreadPool,
        sites: &[[u32; 4]],
        report: &mut Report,
        spans: &mut Vec<[u32; 4]>,
        removed: &mut impl FnMut(Point),
    ) -> Result<bool, &'static str> {
        let mut motion = self.motion.take().unwrap();
        let b = motion.balance.ok_or("missing fold support assessment")?;
        if b.stable {
            return Ok(true);
        }
        motion.tick += 1;
        motion.dynamics.advance(b);
        if !motion.tick.is_multiple_of(2) {
            self.motion = Some(motion);
            return Ok(false);
        }
        let pose = motion.dynamics.pose(b);
        // Compress the remaining shell into discrete fragments when the
        // centre reaches rubble height. Bound an exceptional slow collapse.
        let landed = motion.dynamics.y <= 6_000_000 || motion.tick >= 62;
        let [x, z, w, base, _] = self.site;
        let updates: Vec<_> = pool.install(|| {
            (0..w)
                .into_par_iter()
                .with_min_len(w as usize / 8)
                .map(|k| self.moving_lane(k, grid, sites, &motion, pose, landed))
                .collect()
        });
        let edits: Vec<_> = updates
            .iter()
            .flat_map(|u| u.edits.iter().copied())
            .collect();
        match grid.debris(&edits) {
            Ok(()) => (),
            Err(store::NO_SLOTS) => {
                // The failed raster was rolled back atomically. Only pages
                // already owned by the last pose are needed to clear it.
                report.exhausted = true;
                let clear: Vec<_> = edits.into_iter().filter(|e| e.after == AIR).collect();
                if !motion.lanes.is_empty() {
                    grid.debris(&clear)?;
                    for e in clear {
                        removed(e.voxel);
                        report.crushed += 1;
                    }
                }
                return Ok(true);
            }
            Err(e) => return Err(e),
        }
        for e in edits.iter().filter(|e| e.after == AIR) {
            removed(e.voxel);
        }
        report.tilted |= motion.dynamics.angle != 0;
        if motion.tick == 2 {
            report.fragments += updates
                .iter()
                .map(|u| u.lane.moving.len() + u.lane.chips.len())
                .sum::<usize>();
        }
        motion.lanes.clear();
        for u in updates {
            report.crushed += u.lost;
            spans.extend(u.spans);
            motion.lanes.push(u.lane);
        }
        if landed {
            report.plume([x + w / 2, base + 6, z + w / 2], w);
            report.fallen = true;
            report.chip([x + w / 2, base, z + w / 2]);
            Ok(true)
        } else {
            self.motion = Some(motion);
            Ok(false)
        }
    }
}

#[cfg(test)]
pub(super) fn probe(m: &Motion) -> Option<(Point, u8)> {
    m.lanes
        .iter()
        .flat_map(|l| &l.moving)
        .max_by_key(|p| (p.t, 255 - p.r))
        .map(|p| (p.position, p.mat))
}

#[cfg(test)]
pub(super) fn live(m: &Motion) -> usize {
    m.lanes.iter().map(|l| l.moving.len() + l.chips.len()).sum()
}

#[test]
fn released_shell_falls_without_spin() {
    let b = Balance {
        stable: false,
        unsupported: true,
        pivot: 50,
        centre: 30,
        height: 48,
        inertia: 3200,
    };
    let mut state = Dynamics::start(b);
    for _ in 0..15 {
        state.advance(b);
    }
    assert_eq!(state.angle, 0);
    assert!((48. - state.y as f64 / Q - GRAVITY / 8.).abs() < 0.0001);
    assert_eq!(state.pose(b).cell(0, 95), (-1, 85));
}

#[test]
fn inertia_resists_tilt_and_mass_centre_descends() {
    let b = Balance {
        stable: false,
        unsupported: false,
        pivot: 54,
        centre: 32,
        height: 48,
        inertia: 3500,
    };
    let mut light = Dynamics::start(b);
    let mut heavy = Dynamics::start(b);
    for _ in 0..10 {
        let prev = light.y;
        light.advance(b);
        heavy.advance(Balance {
            inertia: b.inertia * 2,
            ..b
        });
        assert!(light.y < prev);
        assert!(light.angle > heavy.angle);
    }
    assert!(light.pose(b).cell(0, 95).1 < 95);
}
