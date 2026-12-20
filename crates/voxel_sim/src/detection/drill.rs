//! A bounded, untimed workload. Only the CLI reads the wall clock.
use super::*;
use crate::map::bricks::{BrickStats, UNIFORM};

/// Two columns per side, standing, firing and moving on either side of
/// scattered walls. Ground and walls are real entries in the brick map.
pub struct Drill {
    tracker: Tracker,
    pool: ThreadPool,
    map: BrickMap,
    actors: Vec<Actor>,
}
fn street() -> BrickMap {
    let mut entries = vec![0; 500 * 500 * 32];
    entries[3 * 250000..4 * 250000].fill(UNIFORM | 34);
    for z in (220..280).step_by(7) {
        entries[250 + 500 * (z + 500 * 4)] = UNIFORM | 18;
    }
    BrickMap {
        entries,
        dense: Vec::new(),
        stats: BrickStats::default(),
    }
}
impl Drill {
    /// Create one fixed worker pool for all updates in this run.
    pub fn new(workers: usize, per_side: usize) -> Result<Self, String> {
        if !matches!(workers, 1 | 6 | 8) || !matches!(per_side, 50 | 100) {
            return Err("unsupported drill".into());
        }
        let n = per_side * 2;
        let actors = (0..n)
            .map(|i| {
                let k = (i % per_side) as i32;
                let dir = if i < per_side { 1 } else { -1 };
                Actor {
                    side: u8::from(i >= per_side),
                    feet: [4000 - dir * (160 + k % 2 * 24), 64, 3550 + 18 * (k / 2)],
                    face: [1024 * dir, 0],
                    live: true,
                    heights: [13, 8, 3],
                    optics: i % 17 == 0,
                    moving: i % 4 == 0,
                    ..Actor::default()
                }
            })
            .collect();
        Ok(Self {
            tracker: Tracker::new(n),
            pool: rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .map_err(|e| e.to_string())?,
            map: street(),
            actors,
        })
    }
    /// Advance each running target, then publish both teams' reports.
    pub fn step(&mut self, tick: u64) {
        for (i, a) in self.actors.iter_mut().enumerate() {
            if a.moving {
                a.feet[2] += 1
            }
            a.firing = (tick + i as u64).is_multiple_of(11);
        }
        self.tracker.step(
            tick,
            &self.pool,
            &self.map,
            &[],
            &mut self.actors,
            &Default::default(),
        );
    }
    /// Digest includes individual scores even when several observers agree.
    pub fn summary(&self) -> (usize, u64) {
        (
            self.tracker
                .intelligence
                .iter()
                .filter(|i| i.state == Detection::Confirmed)
                .count(),
            self.tracker.hash(),
        )
    }
}
