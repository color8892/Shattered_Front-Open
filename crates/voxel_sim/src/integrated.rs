//! Headless integration fixture for the M0-04 through M0-06 handoff.
use crate::{
    breach::{Bottleneck, Report, TickCommand as NavCommand},
    damage::corridor::{Corridor, Order, feet},
    recon::{Mode, Recon, Soldier, Stats},
};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

/// The only external input to the fixture. Breach also restarts the troop wave.
#[derive(Clone, Copy, Debug)]
pub struct TickCommand {
    pub tick: u32,
    pub order: Order,
}

/// Observations from one completed tick. No timing or output side effects.
pub struct Metrics {
    pub removed: u32,
    pub pages: usize,
    pub changes: usize,
    pub nav: Report,
    pub recon: Stats,
}

/// A single worker pool can be retained across warmup and replay resets.
#[derive(Clone)]
pub struct Workers(Arc<ThreadPool>);

impl Workers {
    /// Build once, outside the measured simulation.
    pub fn new(count: usize) -> Result<Self, &'static str> {
        if !(1..=12).contains(&count) {
            return Err("workers must be 1..12");
        }
        let pool = ThreadPoolBuilder::new()
            .num_threads(count)
            .build()
            .map_err(|_| "worker pool")?;
        Ok(Self(Arc::new(pool)))
    }
}

/// Maintains a single committed source of terrain for sight and movement.
pub struct Scenario {
    pool: Workers,
    tick: u32,
    terrain: Corridor,
    nav: Bottleneck,
    units: Vec<Soldier>,
    recon: Recon,
}

fn sync(nav: &Bottleneck, units: &mut Vec<Soldier>) {
    units.clear();
    for (i, (flow, x, z)) in nav.positions().enumerate() {
        if flow % 2 == 0 {
            units.push(Soldier::new(
                i as u32 + 1,
                (flow / 2) as u8,
                feet(x, z),
                if flow == 0 { [1, 0] } else { [-1, 0] },
            ));
        }
    }
}

impl Scenario {
    /// Build a clean C fixture. The uncrewed vehicle proxies have no eyes.
    pub fn new(
        seed: u32,
        people: usize,
        pool: Workers,
        quota: usize,
        mode: Mode,
    ) -> Result<Self, &'static str> {
        let terrain = Corridor::new(seed, pool.0.clone());
        let nav = Bottleneck::from_columns(seed, people, pool.0.clone(), quota, terrain.columns())?;
        let mut units = Vec::with_capacity(2 * people);
        sync(&nav, &mut units);
        let recon = Recon::new(mode, &units)?;
        Ok(Self {
            pool,
            tick: 0,
            terrain,
            nav,
            units,
            recon,
        })
    }

    /// Stable spawn order, including uncrewed vehicles. Actor ID is index plus one.
    pub fn actors(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        self.nav.positions()
    }
    /// Read-only exposure history for replay diagnostics.
    pub fn recon(&self) -> &Recon {
        &self.recon
    }
    /// Read-only geometry for validation and replay metadata.
    pub fn terrain(&self) -> &Corridor {
        &self.terrain
    }

    /// Apply input, commit voxels, refresh movement and then observe the resulting world.
    pub fn step_fixed_30hz(&mut self, cmd: TickCommand) -> Result<Metrics, &'static str> {
        if self.tick.checked_add(1) != Some(cmd.tick) {
            return Err("nonconsecutive joint tick");
        }
        let removed = self.terrain.commit(cmd.order);
        if cmd.order == Order::Breach {
            self.nav.restart_agents();
            self.nav
                .stage_vanguard(self.terrain.mouth(), crate::damage::corridor::BACK);
        }
        let nav = self
            .nav
            .step_external(NavCommand { tick: cmd.tick }, self.terrain.deltas())?;
        sync(&self.nav, &mut self.units);
        let terrain = &self.terrain;
        let recon = self.recon.step(
            u64::from(cmd.tick),
            terrain.version(),
            &self.units,
            &self.pool.0,
            &|a, b| terrain.clear(a, b),
        )?;
        self.tick = cmd.tick;
        Ok(Metrics {
            removed,
            pages: terrain.dirty().len(),
            changes: terrain.deltas().len(),
            nav,
            recon,
        })
    }

    /// Check the local window against independent crossing feasibility for this barrier.
    /// Pending routes may not be queried. Current cover is required even during rebuilds.
    pub fn consistent(&self) -> bool {
        let width = crate::damage::corridor::WIDTH;
        let correct = |x, z, bits: u32| {
            let mask = (0..8).fold(0u8, |v, i| v | (u8::from((bits >> (4 * i)) & 15 != 0) << i));
            self.nav.cover(x, z) == Some(((32 - bits.leading_zeros()) as u8, mask))
        };
        if let Some(distances) = self.nav.distances() {
            self.terrain
                .columns()
                .iter()
                .enumerate()
                .all(|(i, &bits)| correct(i % width, i / width, bits))
                && distances.iter().enumerate().all(|(f, &d)| {
                    (d != u16::MAX) == self.terrain.crossing_steps(f % 2 != 0).is_some()
                })
        } else {
            self.terrain
                .deltas()
                .iter()
                .all(|&(x, z, bits)| correct(x, z, bits))
        }
    }
    /// Recompute derived caches at the end of a run, outside timing.
    /// History-dependent state is checked by comparing the recorded replay.
    pub fn audit(&self) -> bool {
        let mut roster = Vec::with_capacity(self.units.len());
        sync(&self.nav, &mut roster);
        self.terrain.valid()
            && self.consistent()
            && self.nav.audit_routes()
            && self.units == roster
            && self
                .recon
                .audit(&roster, &self.pool.0, &|a, b| self.terrain.clear_full(a, b))
    }
    /// World, movement (including pending rebuilds), and individual reconnaissance.
    /// Called outside the timed path, in recorded tick order.
    pub fn digests(&self) -> [u64; 3] {
        let mut h = rustc_hash::FxHasher::default();
        (
            self.tick,
            self.terrain.version(),
            self.terrain.hash(),
            self.terrain.dirty(),
            self.terrain.deltas(),
        )
            .hash(&mut h);
        [h.finish(), self.nav.state_hash(), self.recon.state_hash()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recon::Detection;

    #[test]
    fn simultaneous_edits_and_movement_replay_across_workers() {
        let make = |n| Scenario::new(11, 50, Workers::new(n).unwrap(), 2, Mode::Reference).unwrap();
        let (mut a, mut b) = (make(1), make(6));
        let before = a.digests();
        assert!(
            a.step_fixed_30hz(TickCommand {
                tick: 2,
                order: Order::Breach
            })
            .is_err()
        );
        assert_eq!(before, a.digests());
        for tick in 1..=302 {
            let cmd = TickCommand {
                tick,
                order: Order::scheduled(tick),
            };
            let r = a.step_fixed_30hz(cmd).unwrap();
            b.step_fixed_30hz(cmd).unwrap();
            assert!(a.consistent(), "tick {tick}");
            assert_eq!(a.digests(), b.digests(), "tick {tick}");
            assert_eq!(a.units.len(), 100);
            if tick == 1 {
                assert_eq!(r.recon.rays, 15000);
                assert!(r.removed > 0);
            }
            if tick == 60 || tick == 120 {
                for side in 0..2 {
                    let lead = a
                        .nav
                        .positions()
                        .filter(|(flow, _, _)| flow / 2 == side)
                        .take(3);
                    for (i, (_, x, _)) in lead.enumerate() {
                        let crossed = if side == 0 { x > 100 } else { x < 99 };
                        assert_eq!(
                            crossed,
                            i != 1 || tick == 120,
                            "side {side} unit {i} at {tick}"
                        );
                    }
                }
            }
            if tick == 185 {
                assert_eq!(r.nav.blocked, 98);
            }
            if tick == 245 {
                assert_eq!(r.nav.blocked, 0);
            }
        }
        assert!(a.audit());
        assert!(b.audit());
    }

    #[test]
    fn resealing_the_real_gate_forbids_fire_immediately() {
        let pool = Workers::new(2).unwrap();
        let mut terrain = Corridor::new(29, pool.0.clone());
        let z = terrain.mouth();
        let pair = [
            Soldier::new(1, 0, feet(60, z), [1, 0]),
            Soldier::new(2, 1, feet(140, z), [-1, 0]),
        ];
        let mut recon = Recon::new(Mode::Reference, &pair).unwrap();
        for tick in 1..=121 {
            terrain.commit(Order::scheduled(tick));
            let clear = |a, b| terrain.clear(a, b);
            recon
                .step(tick.into(), terrain.version(), &pair, &pool.0, &clear)
                .unwrap();
            if tick == 10 {
                assert_eq!(recon.state(1, 2), Some(Detection::Confirmed));
            }
            if tick >= 10 {
                assert_eq!(recon.can_fire(1, 2, &clear), tick < 121);
            }
        }
    }
}
