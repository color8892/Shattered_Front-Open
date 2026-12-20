//! M0-07 urban stress scene. One command, one shared pool, one terrain version.
use crate::{
    breach::{Bottleneck, Report},
    city::Scene,
    damage::{corridor::feet, urban::Urban},
    recon::{Mode, Recon, Soldier, Stats},
    telemetry::{Recorder, Silent, Stage},
};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

/// One-based absolute time. The same 180 s script drives both populations.
#[derive(Clone, Copy, Debug)]
pub struct TickCommand {
    pub tick: u32,
}

/// Counters attached to the just-committed snapshot.
pub struct Metrics {
    pub removed: u32,
    pub shots: usize,
    pub nav: Report,
    pub recon: Stats,
}

/// Isolation controls for failure diagnosis only. Never changed during play.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Workload {
    Full,
    NoDamage,
    NoNavigation,
    NoRecon,
}
/// The terrain, actors and contact history advance in this order.
pub struct UrbanScenario {
    world: Urban,
    workload: Workload,
    nav: Bottleneck,
    units: Vec<Soldier>,
    recon: Recon,
    pool: Arc<ThreadPool>,
    tick: u32,
    seed: u32,
}

fn sync(nav: &Bottleneck, units: &mut Vec<Soldier>, local: u32) {
    units.clear();
    let exchange = local >= 3601;
    for (i, (flow, x, z)) in nav.positions().enumerate() {
        if flow % 2 != 0 {
            continue;
        }
        let team = (flow / 2) as u8;
        let dx = if (team == 0) ^ exchange { 1 } else { -1 };
        let mut s = Soldier::new(i as u32 + 1, team, feet(x, z), [dx, 0]);
        s.engaged = (901..=4500).contains(&local);
        s.firing = s.engaged
            && (local + i as u32).is_multiple_of(if (1801..=3600).contains(&local) {
                7
            } else {
                23
            });
        // Running is the scripted assault order, not an instantaneous displacement.
        s.running = (1801..=4500).contains(&local) && (i % 2 == 0 || local >= 2701);
        s.shadow = z >= 50;
        s.camouflaged = i % 13 == 0;
        units.push(s);
    }
}

impl UrbanScenario {
    /// Create an urban scene once and reuse its Rayon pool across all rounds.
    pub fn new(seed: u32, people: usize, workers: usize) -> Result<Self, &'static str> {
        Self::with_workload(seed, people, workers, Workload::Full)
    }
    /// Use a fixed workload to isolate one subsystem at a time.
    pub fn with_workload(
        seed: u32,
        people: usize,
        workers: usize,
        workload: Workload,
    ) -> Result<Self, &'static str> {
        if !matches!(people, 50 | 100)
            || !(1..=12).contains(&workers)
            || !matches!(seed, 11 | 29 | 47)
        {
            return Err("invalid urban configuration");
        }
        let pool = Arc::new(
            ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .map_err(|_| "urban pool")?,
        );
        let world = Urban::new(seed, pool.clone());
        let nav = Bottleneck::from_columns(seed, people, pool.clone(), 2, world.columns())?;
        let mut units = Vec::with_capacity(people * 2);
        sync(&nav, &mut units, 0);
        let recon = Recon::new(Mode::Staggered, &units)?;
        Ok(Self {
            world,
            workload,
            nav,
            units,
            recon,
            pool,
            tick: 0,
            seed,
        })
    }
    /// Only for the transition from warm-up to measurement. The renderer
    /// retains its page table. Live rounds continue without calling reset.
    pub fn reset(&mut self) -> Result<(), &'static str> {
        self.world.reset();
        self.nav.reset();
        self.tick = 0;
        sync(&self.nav, &mut self.units, 0);
        self.recon = Recon::new(Mode::Staggered, &self.units)?;
        Ok(())
    }
    /// Advance without instrumentation.
    pub fn step_fixed_30hz(&mut self, cmd: TickCommand) -> Result<Metrics, &'static str> {
        self.step_recorded(cmd, &Silent)
    }
    /// Advance with caller-owned timing probes. No clock influences scheduling.
    pub fn step_recorded(
        &mut self,
        cmd: TickCommand,
        recorder: &impl Recorder,
    ) -> Result<Metrics, &'static str> {
        if self.tick.checked_add(1) != Some(cmd.tick) {
            return Err("nonconsecutive urban command");
        }
        let t = cmd.tick;
        let removed = if self.workload == Workload::NoDamage {
            0
        } else {
            self.world.step(t)?
        };
        recorder.boundary(Stage::TerrainReady);
        let nav = if self.workload == Workload::NoNavigation {
            Report::default()
        } else {
            self.nav.urban_step(t, self.world.deltas())?
        };
        sync(&self.nav, &mut self.units, (t - 1) % 5400 + 1);
        recorder.boundary(Stage::UnitsReady);
        let world = &self.world;
        let recon = if self.workload == Workload::NoRecon {
            recorder.boundary(Stage::Dispatch);
            recorder.boundary(Stage::Joined);
            recorder.boundary(Stage::Observed);
            Stats::default()
        } else {
            self.recon.step_recorded(
                u64::from(t),
                world.version(),
                &self.units,
                &self.pool,
                &|a, b| world.clear(a, b),
                recorder,
            )?
        };
        self.tick = t;
        Ok(Metrics {
            removed,
            shots: world.shots(),
            nav,
            recon,
        })
    }
    /// Immutable committed voxel data.
    pub fn scene(&self) -> &Scene {
        self.world.scene()
    }
    /// Sorted pages changed by the last step.
    pub fn dirty(&self) -> &[usize] {
        self.world.dirty()
    }
    /// Stable spawn order and local movement cells.
    pub fn actors(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        self.nav.positions()
    }
    /// Replay checkpoints deliberately omit timers, frame numbers and worker count.
    pub fn digests(&self) -> [u64; 3] {
        let mut h = rustc_hash::FxHasher::default();
        (
            self.tick,
            self.seed,
            self.workload,
            self.world.hash(),
            self.world.version(),
            self.world.dirty(),
        )
            .hash(&mut h);
        [h.finish(), self.nav.state_hash(), self.recon.state_hash()]
    }
    /// Full derived-data check outside the timed step.
    pub fn audit(&self) -> bool {
        self.workload == Workload::Full
            && self.world.valid()
            && self.nav.audit_routes()
            && self.nav.matches_columns(self.world.columns())
            && self
                .recon
                .audit(&self.units, &self.pool, &|a, b| self.world.clear_full(a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_step_is_atomic_and_warmup_is_repeatable() {
        let mut s = UrbanScenario::new(29, 50, 2).unwrap();
        let start = s.digests();
        assert!(s.step_fixed_30hz(TickCommand { tick: 2 }).is_err());
        assert_eq!(s.digests(), start);
        let r = s.step_fixed_30hz(TickCommand { tick: 1 }).unwrap();
        assert!(r.nav.moved > 0);
        let one = s.digests();
        s.reset().unwrap();
        assert_eq!(s.digests(), start);
        s.step_fixed_30hz(TickCommand { tick: 1 }).unwrap();
        assert_eq!(one, s.digests());
        assert!(s.audit());
    }
}
