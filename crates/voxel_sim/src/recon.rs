//! M0-05 deterministic reconnaissance on an immutable 12.5 cm voxel snapshot.
//! All scores, angle bands and memory durations below are test values, not balance data.
use crate::telemetry::{Recorder, Silent, Stage};
use rayon::{ThreadPool, prelude::*};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};

// A frontal, sunlit, standing target inside 100 m earns 96 points per tick.
const CONFIRM: u32 = 960;
const SUSPECT: u32 = 192;
const MEMORY_TICKS: u64 = 30;
const NEAR: i64 = 800;

/// A fixed identity plus inputs sampled from one simulation tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Soldier {
    pub id: u32,
    pub team: u8,
    /// X/Y/Z of the feet. Eye and target samples are voxel centres.
    pub feet: [i32; 3],
    /// Horizontal X/Z look vector. Zero means no active view.
    pub facing: [i32; 2],
    /// Binoculars extend range but restrict the field of view.
    pub optics: bool,
    /// Fixed lighting and background contrast supplied by the fixture.
    pub shadow: bool,
    pub camouflaged: bool,
    pub running: bool,
    pub firing: bool,
    /// Active combat even between shots.
    pub engaged: bool,
}

impl Soldier {
    /// A stationary, exposed soldier in daylight, without binoculars.
    pub fn new(id: u32, team: u8, feet: [i32; 3], facing: [i32; 2]) -> Self {
        Self {
            id,
            team,
            feet,
            facing,
            optics: false,
            shadow: false,
            camouflaged: false,
            running: false,
            firing: false,
            engaged: false,
        }
    }

    fn valid(&self) -> bool {
        let [x, y, z] = self.feet;
        (0..8000).contains(&x)
            && (0..8000).contains(&z)
            && (0..115).contains(&y)
            && self.facing.iter().all(|v| (-8000..=8000).contains(v))
    }

    fn point(&self, dy: i32) -> [i32; 3] {
        [self.feet[0], self.feet[1] + dy, self.feet[2]]
    }
}

/// Observer-local detection, independent of another soldier's report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Detection {
    #[default]
    Hidden,
    Suspicious,
    Confirmed,
}

/// Read-only diagnostic record for one ordered pair of hostile IDs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Contact {
    pub state: Detection,
    /// Last actual visibility evaluation (can be older than the current tick).
    pub last_update: Option<u64>,
    pub last_seen: Option<u64>,
    /// First confirmation of the current uninterrupted sighting.
    pub confirmed_at: Option<u64>,
    pub score: u32,
}

impl Contact {
    fn apply(&mut self, tick: u64, points: u32) {
        if points == 0 {
            self.score = 0;
            self.confirmed_at = None;
            // Only a prior suspicion or confirmation can leave a memory.
            if self
                .last_seen
                .is_some_and(|seen| tick - seen <= MEMORY_TICKS)
                && self.state != Detection::Hidden
            {
                self.state = Detection::Suspicious;
            } else {
                self.state = Detection::Hidden;
            }
            return;
        }
        self.last_seen = Some(tick);
        self.score = (self.score + points).min(CONFIRM);
        if self.score == CONFIRM {
            self.confirmed_at.get_or_insert(tick);
            self.state = Detection::Confirmed;
        } else if self.score >= SUSPECT {
            self.state = Detection::Suspicious;
        }
    }
}

/// Reference computes all valid ordered pairs on every tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Reference,
    /// Stagger unchanged pairs across three or fifteen ticks. Recheck any input change.
    Staggered,
}

/// Work counters for this tick. Direct-fire checks are separate from sensing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub candidates: usize,
    pub updates: usize,
    pub rays: usize,
    pub changes: usize,
    pub confirmed: usize,
    /// Oldest active sample age, including the interval ending at this tick.
    pub max_gap: u64,
    pub near_gap: u64,
    pub far_gap: u64,
}

#[derive(Clone, Copy, Default, Hash)]
struct Sample {
    points: u32,
    // Zero denotes a pair excluded by distance or direction.
    cadence: u8,
}

fn visible_parts(a: &Soldier, b: &Soldier, clear: &impl Fn([i32; 3], [i32; 3]) -> bool) -> u32 {
    [13, 8, 3]
        .into_iter()
        .filter(|&y| clear(a.point(13), b.point(y)))
        .count() as u32
}

fn observe(a: &Soldier, b: &Soldier, clear: &impl Fn([i32; 3], [i32; 3]) -> bool) -> Sample {
    let [x, y, z] = std::array::from_fn(|i| i64::from(b.feet[i] - a.feet[i]));
    let distance_sq = x * x + y * y + z * z;
    let [fx, fz] = a.facing.map(i64::from);
    let dot = fx * x + fz * z;
    let range: i64 = if a.optics { 4800 } else { 2400 };
    if dot < 0 || a.facing == [0, 0] || distance_sq > range * range {
        return Sample::default();
    }
    // Main cone ±45°, peripheral to ±90°. Optics have only a ±30° cone.
    let norm = (x * x + z * z) * (fx * fx + fz * fz);
    if a.optics && 4 * dot * dot < 3 * norm {
        return Sample::default();
    }
    let direction = if 2 * dot * dot >= norm { 2 } else { 1 };
    let light = if b.shadow { 1 } else { 2 };
    let contrast = if b.camouflaged { 1 } else { 2 };
    let motion = if b.firing {
        4
    } else if b.running {
        2
    } else {
        1
    };
    let gear = if a.optics { 2 } else { 1 };
    let distance = if distance_sq <= NEAR * NEAR {
        4
    } else if distance_sq <= 1600 * 1600 {
        2
    } else {
        1
    };
    let points =
        visible_parts(a, b, clear) * direction * light * contrast * motion * gear * distance;
    let urgent = distance_sq <= NEAR * NEAR || a.firing || b.firing || a.engaged || b.engaged;
    Sample {
        points,
        cadence: if urgent { 3 } else { 15 },
    }
}

#[derive(Clone, Copy, Hash)]
struct Pair {
    observer: usize,
    target: usize,
    contact: Contact,
    cached: Sample,
}

const BATCH: usize = 192;
#[derive(Default, Clone)]
#[repr(align(128))]
struct Batch {
    stats: Stats,
    visible: [[u64; 4]; 2],
}
/// M0 fixed-roster observer. Only scratch buffers are written by Rayon workers.
pub struct Recon {
    mode: Mode,
    tick: Option<u64>,
    terrain_version: u64,
    soldiers: Vec<Soldier>,
    pairs: Vec<Pair>,
    incoming: Vec<Soldier>,
    changed: Vec<bool>,
    /// Per target, one bit for each team with a current confirmation.
    confirmed_by: Vec<[u64; 4]>,
    staged: Vec<Pair>,
    batches: Vec<Batch>,
}

impl Recon {
    /// Reserve all per-tick storage. IDs must be globally unique across teams.
    pub fn new(mode: Mode, soldiers: &[Soldier]) -> Result<Self, &'static str> {
        if soldiers.len() > 200 || !soldiers.iter().all(Soldier::valid) {
            return Err("invalid M0 reconnaissance roster or coordinates");
        }
        let mut soldiers = soldiers.to_vec();
        soldiers.sort_unstable_by_key(|s| s.id);
        if soldiers.windows(2).any(|w| w[0].id == w[1].id) {
            return Err("duplicate reconnaissance ID");
        }
        let mut pairs = Vec::new();
        for (observer, a) in soldiers.iter().enumerate() {
            for (target, b) in soldiers.iter().enumerate() {
                if a.team != b.team {
                    pairs.push(Pair {
                        observer,
                        target,
                        contact: Contact::default(),
                        cached: Sample::default(),
                    });
                }
            }
        }
        Ok(Self {
            mode,
            tick: None,
            terrain_version: 0,
            incoming: soldiers.clone(),
            changed: vec![false; soldiers.len()],
            confirmed_by: vec![[0; 4]; soldiers.len()],
            staged: pairs.clone(),
            batches: vec![Batch::default(); pairs.len().div_ceil(BATCH)],
            soldiers,
            pairs,
        })
    }

    /// Advance one consecutive tick. The caller supplies the current terrain version
    /// and a pure full-resolution line test (true if unobstructed, X/Y/Z in voxels).
    /// Advance the version whenever visibility can change for unchanged endpoints.
    /// A changed version invalidates every pair, even on an unscheduled tick.
    pub fn step(
        &mut self,
        tick: u64,
        terrain_version: u64,
        soldiers: &[Soldier],
        pool: &ThreadPool,
        clear: &(impl Fn([i32; 3], [i32; 3]) -> bool + Sync),
    ) -> Result<Stats, &'static str> {
        self.step_recorded(tick, terrain_version, soldiers, pool, clear, &Silent)
    }
    /// Same transition, with optional stage and worker probes.
    pub fn step_recorded(
        &mut self,
        tick: u64,
        terrain_version: u64,
        soldiers: &[Soldier],
        pool: &ThreadPool,
        clear: &(impl Fn([i32; 3], [i32; 3]) -> bool + Sync),
        recorder: &impl Recorder,
    ) -> Result<Stats, &'static str> {
        if self
            .tick
            .is_some_and(|prev| prev.checked_add(1) != Some(tick))
            || terrain_version < self.terrain_version
        {
            return Err("nonconsecutive reconnaissance tick or stale terrain");
        }
        if soldiers.len() != self.soldiers.len() {
            return Err("roster size changed");
        }
        self.incoming.copy_from_slice(soldiers);
        if !self.incoming.is_sorted_by_key(|s| s.id) {
            self.incoming.sort_unstable_by_key(|s| s.id);
        }
        if self
            .incoming
            .iter()
            .zip(&self.soldiers)
            .any(|(s, old)| !s.valid() || (s.id, s.team) != (old.id, old.team))
        {
            return Err("invalid reconnaissance ID, team or coordinates");
        }
        let units = &self.incoming;
        let force = self.mode == Mode::Reference
            || self.tick.is_none()
            || terrain_version != self.terrain_version;
        for (i, soldier) in units.iter().enumerate() {
            self.changed[i] = *soldier != self.soldiers[i];
        }
        // Read the previous generation. Each job owns its output range and its
        // local counters. The simulation publishes exactly once after joining.
        recorder.boundary(Stage::Dispatch);
        pool.install(|| {
            self.staged
                .par_chunks_mut(BATCH)
                .zip(self.pairs.par_chunks(BATCH))
                .zip(self.batches.par_iter_mut())
                .enumerate()
                .for_each(|(block, ((out, previous), result))| {
                    let mark = recorder.begin();
                    *result = Batch::default();
                    let stats = &mut result.stats;
                    for (k, (dest, p)) in out.iter_mut().zip(previous).enumerate() {
                        let index = block * BATCH + k;
                        let cadence = p.cached.cadence;
                        let mut next = *p;
                        let c = &mut next.contact;
                        let gap = tick - c.last_update.unwrap_or(tick);
                        match cadence {
                            3 => stats.near_gap = stats.near_gap.max(gap),
                            15 => stats.far_gap = stats.far_gap.max(gap),
                            _ => {}
                        }
                        let scheduled = match cadence {
                            3 => tick % 3 == index as u64 % 3,
                            15 => tick % 15 == index as u64 % 15,
                            _ => false,
                        };
                        let observer = &units[p.observer];
                        if force || self.changed[p.observer] || self.changed[p.target] || scheduled
                        {
                            next.cached = observe(observer, &units[p.target], clear);
                            c.last_update = Some(tick);
                            stats.updates += usize::from(next.cached.cadence != 0);
                        }
                        stats.candidates += usize::from(next.cached.cadence != 0);
                        c.apply(tick, next.cached.points);
                        if c.state == Detection::Confirmed {
                            stats.confirmed += 1;
                            if observer.team < 2 {
                                result.visible[observer.team as usize][p.target / 64] |=
                                    1 << (p.target % 64);
                            }
                        }
                        stats.changes += usize::from(c.state != p.contact.state);
                        *dest = next;
                    }
                    recorder.done(mark, rayon::current_thread_index().unwrap_or(0), out.len());
                });
        });
        recorder.boundary(Stage::Joined);
        std::mem::swap(&mut self.pairs, &mut self.staged);
        let mut stats = Stats::default();
        let mut visibility = [[0u64; 4]; 2];
        for batch in &self.batches {
            let s = batch.stats;
            stats.updates += s.updates;
            stats.changes += s.changes;
            stats.candidates += s.candidates;
            stats.confirmed += s.confirmed;
            stats.near_gap = stats.near_gap.max(s.near_gap);
            stats.far_gap = stats.far_gap.max(s.far_gap);
            for (dst, src) in visibility
                .iter_mut()
                .flatten()
                .zip(batch.visible.iter().flatten())
            {
                *dst |= *src;
            }
        }
        self.confirmed_by.fill([0; 4]);
        if units.iter().all(|s| s.team < 2) {
            for (i, mask) in self.confirmed_by.iter_mut().enumerate() {
                let bit = 1u64 << (i % 64);
                mask[0] = u64::from(visibility[0][i / 64] & bit != 0)
                    | (u64::from(visibility[1][i / 64] & bit != 0) << 1);
            }
        } else {
            // The M0 two-team compression does not restrict the public roster API.
            for p in &self.pairs {
                if p.contact.state == Detection::Confirmed {
                    let team = units[p.observer].team as usize;
                    self.confirmed_by[p.target][team / 64] |= 1 << (team % 64);
                }
            }
        }

        stats.rays = 3 * stats.updates;
        stats.max_gap = stats.near_gap.max(stats.far_gap);
        std::mem::swap(&mut self.soldiers, &mut self.incoming);
        self.tick = Some(tick);
        self.terrain_version = terrain_version;
        recorder.boundary(Stage::Observed);
        Ok(stats)
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.soldiers.binary_search_by_key(&id, |s| s.id).ok()
    }

    /// Compare full and staggered sensing on the same tick. Retain the actual
    /// observations, but omit the mode and last ray scheduling timestamp.
    pub fn observation_hash(&self) -> u64 {
        let mut h = FxHasher::default();
        (
            self.tick,
            self.terrain_version,
            &self.soldiers,
            &self.confirmed_by,
        )
            .hash(&mut h);
        // Construction orders both axes by stable ID, independent of input order.
        for pair in &self.pairs {
            let c = &pair.contact;
            (
                self.soldiers[pair.observer].id,
                self.soldiers[pair.target].id,
                c.state,
                c.score,
                c.last_seen,
                c.confirmed_at,
                pair.cached.points,
                pair.cached.cadence,
            )
                .hash(&mut h);
        }
        h.finish()
    }

    /// Individual memory. Unknown and friendly pairs have no contact record.
    pub fn contact(&self, observer: u32, target: u32) -> Option<&Contact> {
        let key = (self.index(observer)?, self.index(target)?);
        let k = self
            .pairs
            .binary_search_by_key(&key, |p| (p.observer, p.target))
            .ok()?;
        Some(&self.pairs[k].contact)
    }

    /// Current individual detection state.
    pub fn state(&self, observer: u32, target: u32) -> Option<Detection> {
        self.contact(observer, target).map(|c| c.state)
    }

    /// Any allied confirmation permits aiming, but direct fire requires fresh personal LoS.
    pub fn can_fire(
        &self,
        shooter: u32,
        target: u32,
        clear: &(impl Fn([i32; 3], [i32; 3]) -> bool + Sync),
    ) -> bool {
        let (Some(a), Some(b)) = (self.index(shooter), self.index(target)) else {
            return false;
        };
        let team = self.soldiers[a].team as usize;
        self.confirmed_by[b][team / 64] & (1 << (team % 64)) != 0
            && visible_parts(&self.soldiers[a], &self.soldiers[b], clear) > 0
    }

    /// Re-evaluate the entire sight cache and rebuild the allied confirmation
    /// index from contact histories. The caller supplies the independent ray oracle.
    pub(crate) fn audit(
        &self,
        units: &[Soldier],
        pool: &ThreadPool,
        clear: &(impl Fn([i32; 3], [i32; 3]) -> bool + Sync),
    ) -> bool {
        if units != self.soldiers || self.tick.is_none() {
            return false;
        }
        let mut confirmed = vec![[0u64; 4]; units.len()];
        for p in &self.pairs {
            if p.contact.state == Detection::Confirmed {
                let team = units[p.observer].team as usize;
                confirmed[p.target][team / 64] |= 1 << (team % 64);
            }
        }
        confirmed == self.confirmed_by
            && pool.install(|| {
                self.pairs.par_iter().all(|p| {
                    let fresh = observe(&units[p.observer], &units[p.target], clear);
                    (p.cached.cadence, p.cached.points) == (fresh.cadence, fresh.points)
                })
            })
    }
    /// Stable replay digest. Excludes reusable scratch and the caller-owned thread pool.
    pub fn state_hash(&self) -> u64 {
        let mut h = FxHasher::default();
        (
            self.mode,
            self.tick,
            self.terrain_version,
            &self.soldiers,
            &self.pairs,
            &self.confirmed_by,
        )
            .hash(&mut h);
        h.finish()
    }
}

#[cfg(test)]
mod tests;
