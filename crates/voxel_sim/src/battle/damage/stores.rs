//! Ordered vehicle stores. Fuel units are movement ticks at 30 Hz.
use super::{Component, Unit, Vehicle};
use crate::destruction::{Blast, sample};
use rayon::{ThreadPool, prelude::*};
use std::hash::{Hash, Hasher};

pub const FULL_FUEL: u16 = 30000;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stores {
    pub ammo: u16,
    pub capacity: u16,
    pub fuel: u16,
    pub burning: u16,
    pub escaped: bool,
    pub yield_g: u32,
    pub leaking: bool,
    pending: bool,
    rack_fire: bool,
}
impl Default for Stores {
    fn default() -> Self {
        Self::full(Vehicle::Tank)
    }
}
impl Stores {
    pub fn full(vehicle: Vehicle) -> Self {
        let capacity = match vehicle {
            Vehicle::Tank => 40,
            Vehicle::Scout => 180,
            Vehicle::Supply => 4000,
            Vehicle::Carrier => 240,
            Vehicle::Recovery => 120,
            Vehicle::Artillery => 24,
        };
        Self {
            ammo: capacity,
            capacity,
            fuel: FULL_FUEL,
            burning: 0,
            escaped: false,
            yield_g: 0,
            leaking: false,
            pending: false,
            rack_fire: false,
        }
    }
    fn load(&self, rack: bool) -> u32 {
        let (n, d) = if rack {
            (self.ammo, self.capacity)
        } else {
            (self.fuel, FULL_FUEL)
        };
        (10000 * u32::from(n) / u32::from(d.max(1))).min(10000)
    }
    fn explode(&mut self, rack: bool) {
        self.yield_g = self.load(rack) * if rack { 8000 } else { 3000 } / 10000;
        self.pending = self.yield_g > 0;
        self.ammo = 0;
        self.fuel = 0;
        self.burning = 0;
        self.leaking = false;
    }
    /// One roll per newly penetrated mask band. Draw is in basis points.
    pub fn penetrate(&mut self, part: Component, draw: u32) {
        if self.yield_g != 0 || !matches!(part, Component::Rack | Component::Fuel) {
            return;
        }
        let rack = part == Component::Rack;
        let density = self.load(rack);
        if density == 0 {
            return;
        }
        self.leaking |= !rack;
        let instant = if rack {
            density * density / 10000
        } else {
            density / 5
        };
        if draw % 10000 < instant {
            self.explode(rack);
        } else if self.burning == 0
            && draw % 10000 < instant + if rack { 5000 } else { density / 2 }
        {
            self.burning = 120;
            self.rack_fire = rack;
        }
    }
    pub fn advance(&mut self, moved: bool, crew_alive: bool) {
        let drain = if self.leaking { 20 } else { 0 };
        self.fuel = self.fuel.saturating_sub(drain + u16::from(moved));
        if self.burning == 0 {
            return;
        }
        self.burning -= 1;
        if self.burning == 60 && crew_alive {
            self.escaped = true;
        }
        if self.burning == 0 && self.load(self.rack_fire) >= 4 {
            self.explode(self.rack_fire)
        }
    }
}
pub(in crate::battle) fn sync(u: &mut Unit) {
    let s = u.systems.stores;
    if s.escaped || s.yield_g != 0 {
        u.destroyed |= s.yield_g != 0;
        u.engine = true;
        u.crew = true;
        u.body.enabled = false;
        u.halt();
    }
    if s.fuel == 0 {
        u.body.enabled = false;
        u.body.stop();
    }
}
pub(crate) fn casualties(units: &mut [Unit], blasts: &[Blast]) {
    for b in blasts {
        let radius = crate::destruction::carve::radius(b.yield_g) * 2.;
        for u in units.iter_mut().filter(|u| !u.destroyed && !u.tank()) {
            let d = glam::DVec3::from(u.centre()).distance(glam::DVec3::from(b.center));
            if d < radius {
                let mut p = u.body.position;
                p[1] += if d < radius * 0.5 { 12. } else { 7. };
                super::super::aid::hit(u, p);
            }
        }
    }
}
pub(crate) fn explosions(units: &mut [Unit], tick: u64) -> impl Iterator<Item = Blast> + '_ {
    units.iter_mut().enumerate().filter_map(move |(id, u)| {
        if !std::mem::take(&mut u.systems.stores.pending) {
            return None;
        }
        Some(Blast {
            center: u.centre(),
            incoming: [0., -1., 0.],
            normal: [0., 1., 0.],
            yield_g: u.systems.stores.yield_g,
            seed: sample(tick, [id as u32, 0, 0]),
        })
    })
}
pub fn verify_stores(pool: &ThreadPool) -> Result<u64, &'static str> {
    let reports: Vec<_> = pool.install(|| {
        Vehicle::ALL
            .par_iter()
            .map(|&v| {
                let mut h = rustc_hash::FxHasher::default();
                for part in [Component::Rack, Component::Fuel] {
                    let mut prev = (0, 0);
                    for q in 0..=4 {
                        let mut hits = 0;
                        let mut power = 0;
                        for roll in (0..10000).step_by(100) {
                            let mut s = Stores::full(v);
                            s.ammo = s.capacity * q / 4;
                            s.fuel = (u32::from(FULL_FUEL) * u32::from(q) / 4) as u16;
                            s.penetrate(part, roll);
                            if s.yield_g > 0 {
                                hits += 1;
                                power = s.yield_g
                            }
                            if q == 0 && (hits != 0 || s.burning > 0) {
                                return Err("empty stores ignited");
                            }
                            s.hash(&mut h);
                        }
                        if q > 0 && (hits <= prev.0 || power <= prev.1) {
                            return Err("non-monotonic cook-off");
                        }
                        prev = (hits, power);
                    }
                }
                let mut s = Stores::full(v);
                s.ammo /= 4;
                s.penetrate(Component::Rack, 2000);
                for _ in 0..60 {
                    s.advance(true, true)
                }
                if !s.escaped || s.burning != 60 || s.fuel != FULL_FUEL - 60 {
                    return Err("crew evacuation");
                }
                for _ in 0..60 {
                    s.advance(false, false)
                }
                if s.yield_g != 2000 || !s.pending {
                    return Err("delayed cook-off");
                }
                s.hash(&mut h);
                Ok(h.finish())
            })
            .collect()
    });
    let mut h = rustc_hash::FxHasher::default();
    for report in reports {
        report?.hash(&mut h)
    }
    Ok(h.finish())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_stores() {
        let digest = |n| {
            verify_stores(
                &rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build()
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(digest(1), digest(8));
    }
    #[test]
    fn fuel_runs_out_before_ignition() {
        let mut s = Stores {
            fuel: 1200,
            ..Stores::default()
        };
        s.penetrate(Component::Fuel, 100);
        assert!(s.leaking && s.burning > 0);
        for _ in 0..120 {
            s.advance(false, false)
        }
        assert_eq!((s.yield_g, s.fuel, s.burning, s.escaped), (0, 0, 0, false));
    }
}
