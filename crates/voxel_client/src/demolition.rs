//! Bounded transfer between the simulation and render threads. One outstanding
//! copy per private brick slot, including when the renderer misses several ticks.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use voxel_shared::protocol::TickCommand;
use voxel_sim::battle::save::Journal;
use voxel_sim::{
    ballistics::Shot,
    battle::{Battle, Order, Snapshot},
    decal::{Decal, MAX_DECALS},
    destruction::{Demolition, VehiclePose, fixture_commands, fixture_marks},
    map::{
        Map,
        bricks::{BrickMap, DENSE, MASK},
    },
    vox_loader::AssetSet,
};

/// A full cell page and its updated grid reference.
#[derive(Clone)]
pub struct Page {
    pub brick: usize,
    pub slot: u32,
    pub cells: [u8; 4096],
}
#[derive(Default, Clone, Copy)]
pub struct Counts {
    pub shots: usize,
    pub created: usize,
    pub removed_marks: usize,
    pub visible: usize,
    pub cuts: usize,
    pub stains: usize,
    pub dirty: usize,
    pub exhausted: bool,
    pub hash: u64,
}
/// One pending snapshot per privately owned slot. Repeated edits replace the
/// payload, never the slot's order in the pending set. No GPU call holds this lock.
struct DirtyRegionQueue {
    pages: Vec<Option<Page>>,
    pending: Vec<(usize, usize)>, // (private slot offset, logical brick)
    coalesced: u64,
}

impl DirtyRegionQueue {
    fn new(capacity: usize) -> Self {
        Self {
            pages: vec![None; capacity],
            pending: Vec::with_capacity(capacity),
            coalesced: 0,
        }
    }

    fn publish(&mut self, i: usize, page: Page) -> Result<(), &'static str> {
        let cell = self
            .pages
            .get_mut(i)
            .ok_or("private page outside the reservation")?;
        let brick = page.brick;
        if cell.replace(page).is_none() {
            self.pending.push((i, brick));
        } else {
            self.coalesced += 1;
        }
        Ok(())
    }

    fn drain(
        &mut self,
        upload: &mut Vec<Page>,
        available: bool,
        focus: [f32; 3],
    ) -> Result<(), &'static str> {
        upload.clear();
        if !available {
            return Ok(());
        }
        if self.pending.len() > FRAME_LIMIT {
            // Orthographic camera. Select only the closest batch around the
            // current focal point. Re-evaluate when the camera moves next frame.
            let row = voxel_sim::map::SIDE as usize / 16;
            self.pending
                .select_nth_unstable_by_key(FRAME_LIMIT, |&(_, brick)| {
                    let xyz = [brick % row, brick / row / row, brick / row % row];
                    let distance2: f32 = xyz
                        .into_iter()
                        .zip(focus)
                        .map(|(axis, target)| (axis as f32 * 16. + 8. - target).powi(2))
                        .sum();
                    // Squared distances are non-negative. Resolve ties by logical index.
                    (distance2.to_bits(), brick)
                });
        }
        let count = self.pending.len().min(FRAME_LIMIT);
        for (i, _) in self.pending.drain(..count) {
            upload.push(self.pages[i].take().ok_or("missing damage payload")?);
        }
        Ok(())
    }
}

// Coalesce superseded slot changes when several ticks precede one frame.
// None inside a pending change deletes the old mark at that slot.
struct MarkChanges {
    visible: usize,
    values: Vec<Option<Decal>>,
    queued: Vec<bool>,
    dirty: Vec<usize>,
}
impl MarkChanges {
    fn new() -> Self {
        Self {
            visible: 0,
            values: vec![None; MAX_DECALS],
            queued: vec![false; MAX_DECALS],
            dirty: Vec::with_capacity(MAX_DECALS),
        }
    }
    fn update(&mut self, i: usize, m: Option<Decal>) {
        if !self.queued[i] {
            self.dirty.push(i);
            self.queued[i] = true;
        }
        // Count filtered slots, including replacements coalesced before draw.
        self.visible += usize::from(m.is_some());
        self.visible -= usize::from(self.values[i].is_some());
        self.values[i] = m;
    }
    fn consume(&mut self, out: &mut Vec<(usize, Option<Decal>)>) {
        out.clear();
        for i in self.dirty.drain(..) {
            self.queued[i] = false;
            out.push((i, self.values[i]));
        }
    }
}
/// Pack nearby visible voxels into at most eight world-space light sources.
/// Slot zero stores count, phase and number of visible burning cells.
fn fire_lights(points: impl Iterator<Item = [u32; 3]>, tick: u64) -> [[f32; 4]; 9] {
    let mut data = [[0.; 4]; 9];
    let mut count = 0;
    for point in points {
        data[0][2] += 1.;
        let p = point.map(|v| v as f32 + 0.5);
        let index = (1..=count).find(|&i| {
            let [x, y, z, _] = data[i];
            (x - p[0]).abs() < 5. && (z - p[2]).abs() < 5. && (y - p[1]).abs() < 7.
        });
        if let Some(i) = index {
            data[i][1] = data[i][1].max(p[1]);
            data[i][3] = (data[i][3] + 0.12).min(4.);
        } else if count < 8 {
            count += 1;
            data[count] = [p[0], p[1], p[2], 1.];
        }
    }
    data[0][0] = count as f32;
    data[0][1] = (tick % 30000) as f32 / 30.;
    data
}

struct Publication {
    embers: [[f32; 4]; 9],
    sounds: crate::soundscape::Queue,
    observer: Option<crate::spectator::Status>,
    fog: Option<voxel_sim::battle::fog::View>,
    saving: bool,
    status: Option<&'static str>,
    collapse: voxel_sim::collapse::Report,
    battle: Option<Snapshot>,
    digest: u64,
    marks: MarkChanges,
    regions: DirtyRegionQueue,
    counts: Counts,
}
/// Authoritative geometry stays on the existing fixed-step simulation thread.
pub struct Lane {
    fire_started: bool,
    pub feed: Option<crate::spectator::Feed>,
    opening: Opening,
    map_key: u64,
    history: Journal,
    local_tick: u64,
    playback: Option<Journal>,
    disabled: bool,
    battle: Option<Battle>,
    session: Demolition,
    initial: usize,
    shared: Arc<Mutex<Publication>>,
    scripted: bool,
    collapse: bool,
}
/// A separate CPU snapshot for picking plus at most one render-frame of updates.
pub struct Display {
    pub embers: [[f32; 4]; 9],
    pub sounds: crate::soundscape::Queue,
    pub observer: Option<crate::spectator::Status>,
    pub fog: Option<voxel_sim::battle::fog::View>,
    pub collapse: voxel_sim::collapse::Report,
    pub battle: Option<Snapshot>,
    pub digest: u64,
    pub backlog: usize,
    shared: Arc<Mutex<Publication>>,
    pub counts: Counts,
    pub upload: Vec<Page>,
    pub marks: Vec<(usize, Option<Decal>)>,
    coalesced: u64,
    initial: usize,
    cells: HashMap<usize, usize>,
    snapshot: Vec<Option<Page>>,
}
pub(crate) const FRAME_LIMIT: usize = 256;
pub(crate) const SPARE: usize = 4096;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    Central,
    LastWave,
    Approach,
    Collapse,
    Tumble,
    Fire,
}
pub fn create(
    map: &Map,
    bricks: BrickMap,
    allocated: u32,
    assets: Arc<AssetSet>,
    scripted: bool,
    battle_mode: bool,
    opening: Opening,
) -> Result<(Box<Lane>, Display), String> {
    let initial = bricks.dense.len();
    let spare = (allocated as usize).saturating_sub(initial).min(SPARE);
    let mut session = Demolition::new(map, bricks, spare, Arc::clone(&assets), 0x3401)?;
    let tumble = opening == Opening::Tumble;
    if tumble && (spare < 1024 || !map.floor_towers().any(|v| v == [4256, 4256, 64, 65, 96])) {
        return Err("invalid tumble fixture or insufficient spare pages".into());
    }
    let collapse = matches!(opening, Opening::Collapse | Opening::Tumble) && !battle_mode;
    if collapse || !scripted {
        session.enable_structures(map, collapse && !tumble);
    }
    if (battle_mode || collapse || opening == Opening::Fire) && spare == 0 {
        return Err("The exercise needs a full terrain snapshot and spare damage pages".into());
    }
    let battle = battle_mode.then(|| {
        if scripted {
            Battle::rehearsal(map, &session, assets)
        } else {
            let b = Battle::staged(map, &session, assets);
            match opening {
                Opening::Approach => b.approach(session.storage()),
                _ => b.combined_arms(opening == Opening::LastWave),
            }
        }
    });
    let snapshot = battle.as_ref().map(Battle::snapshot);
    let counts = Counts {
        exhausted: spare == 0,
        hash: session.storage().state_hash(),
        ..Counts::default()
    };
    let fog = battle.as_ref().map(|b| b.fog(0).clone());
    let shared = Arc::new(Mutex::new(Publication {
        embers: [[0.; 4]; 9],
        sounds: Default::default(),
        observer: None,
        fog: fog.clone(),
        saving: false,
        status: None,
        collapse: Default::default(),
        regions: DirtyRegionQueue::new(spare),
        battle: snapshot,
        digest: 0,
        marks: MarkChanges::new(),
        counts,
    }));
    let lane = Box::new(Lane {
        map_key: session.storage().state_hash(),
        fire_started: false,
        feed: None,
        opening,
        local_tick: 0,
        history: Journal::default(),
        playback: None,
        disabled: false,
        collapse,
        session,
        battle,
        initial,
        shared: Arc::clone(&shared),
        scripted,
    });
    let display = Display {
        embers: [[0.; 4]; 9],
        sounds: Default::default(),
        observer: None,
        fog,
        collapse: Default::default(),
        battle: snapshot,
        digest: 0,
        backlog: 0,
        shared,
        counts,
        upload: Vec::with_capacity(FRAME_LIMIT),
        marks: Vec::with_capacity(MAX_DECALS),
        coalesced: 0,
        initial,
        cells: HashMap::with_capacity(spare),
        snapshot: vec![None; spare],
    };
    Ok((lane, display))
}

impl Opening {
    fn save_path(self, map_key: u64) -> Result<std::path::PathBuf, String> {
        let root = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(root
            .parent()
            .ok_or("missing executable directory")?
            .join("saves")
            .join(format!("{self:?}-{map_key:016x}.vrs")))
    }
    fn write(self, map_key: u64, bytes: &[u8]) -> Result<(), String> {
        use std::fs;
        let path = self.save_path(map_key)?;
        let temp = path.with_extension("vrs.tmp");
        fs::create_dir_all(path.parent().ok_or("missing save directory")?)
            .map_err(|e| e.to_string())?;
        fs::write(&temp, bytes)
            .and_then(|_| fs::rename(&temp, &path))
            .map_err(|e| e.to_string())
    }
    fn read(self, map_key: u64) -> Result<Journal, String> {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(self.save_path(map_key)?)
            .and_then(|file| {
                file.take(voxel_sim::battle::save::MAX_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|e| e.to_string())?;
        Journal::decode(&bytes, self as u8)
    }
}
impl Lane {
    pub fn read_save(&self) -> Result<Journal, String> {
        self.opening.read(self.map_key)
    }
    pub fn load(&mut self, log: Journal, realtime: bool) -> Result<(), String> {
        let ticks = log.first..=log.last;
        self.playback = Some(log);
        if !realtime {
            let mut commands = vec![];
            let mut orders = vec![];
            for tick in ticks {
                self.step(tick, &mut commands, None, &mut orders)?;
            }
            if self.disabled {
                return Err("save mismatch".into());
            }
        }
        Ok(())
    }
    fn check_save(&mut self) -> Result<(), &'static str> {
        let request = {
            let mut state = self.shared.lock().map_err(|_| "save queue")?;
            std::mem::take(&mut state.saving)
        };
        let mut status = None;
        if let Some(log) = &self.playback
            && self.local_tick == log.last
        {
            self.disabled |= log
                .verify(self.battle.as_ref().ok_or("no battle")?, &self.session)
                .is_err();
            self.playback = None;
            status = Some(if self.disabled {
                "Replay mismatch"
            } else {
                "Restored"
            });
        }
        if request {
            status = Some(if self.playback.is_some() || self.disabled {
                "Save unavailable"
            } else {
                let result = self
                    .history
                    .encode(
                        self.battle.as_ref().ok_or("no battle")?,
                        &self.session,
                        self.opening as u8,
                    )
                    .and_then(|data| self.opening.write(self.map_key, &data));
                match result {
                    Ok(()) => "Saved",
                    Err(e) => {
                        eprintln!("Save failed: {e}");
                        "Save failed"
                    }
                }
            });
        }
        if status.is_some() {
            self.shared.lock().map_err(|_| "save queue")?.status = status;
        }
        Ok(())
    }
    /// Consume only commands addressed to the tick claimed by the runner.
    pub fn step(
        &mut self,
        tick: u64,
        commands: &mut Vec<TickCommand<Shot>>,
        pose: Option<VehiclePose>,
        orders: &mut Vec<TickCommand<Order>>,
    ) -> Result<(), &'static str> {
        if let Some(feed) = self.feed.as_mut()
            && !feed.take(orders)?
        {
            self.shared
                .lock()
                .map_err(|_| "spectator publication")?
                .observer = Some(feed.status.clone());
            return Ok(());
        }
        let outcome = if let Some(battle) = &mut self.battle {
            if self.scripted {
                voxel_sim::battle::fixture(tick, orders);
            }
            // The runner's clock continues across loading and mode changes.
            let local = if self.local_tick > 0 {
                self.local_tick + 1
            } else {
                self.playback
                    .as_ref()
                    .map_or(if self.feed.is_some() { 1 } else { tick }, |log| log.first)
            };
            if let Some(log) = &self.playback {
                orders.clear();
                orders.extend_from_slice(log.orders(local));
            } else {
                for row in orders.iter_mut() {
                    row.tick = local;
                }
            }
            self.local_tick = local;
            let result = battle.step_fixed_30hz(local, orders, &mut self.session)?;
            if let Some(feed) = &self.feed
                && battle.state_hash(&self.session) != feed.status.digest
            {
                return Err("spectator diverged from host");
            }
            if !self.disabled
                && battle.snapshot().tick == local
                && self.history.record(local, orders).is_err()
            {
                self.disabled = true;
            }
            result
        } else if self.collapse || self.opening == Opening::Fire {
            let mut result = self.session.step_with_vehicle(tick, commands, None)?;
            if self.opening == Opening::Tumble && tick == 39 {
                self.session.tumble_exercise(&mut result)?;
            }
            result
        } else {
            if self.scripted {
                fixture_commands(tick, commands);
                if tick == 22 {
                    fixture_marks(commands);
                }
            }
            if commands.is_empty() && !self.session.structures_active() {
                return Ok(());
            }
            self.session.step_with_vehicle(tick, commands, pose)?
        };
        if self.opening == Opening::Fire && !self.fire_started && self.battle.is_none() {
            self.session.timber_exercise()?;
            self.fire_started = true;
        }
        if self.battle.is_some() && !self.scripted {
            self.check_save()?;
        }
        let view = self.battle.as_ref().map(|b| b.fog(0));
        let clock = self
            .battle
            .as_ref()
            .map_or(tick, |b| b.snapshot().elapsed_ticks);
        let embers = fire_lights(
            self.session
                .fires()
                .filter(|&p| view.is_none_or(|v| v.visible(p))),
            clock,
        );
        let digest = if self.scripted && tick == 120 {
            self.battle
                .as_ref()
                .map_or(0, |b| b.state_hash(&self.session))
        } else {
            0
        };
        let mut state = self
            .shared
            .lock()
            .map_err(|_| "destruction publication failed")?;
        state.battle = self.battle.as_ref().map(Battle::snapshot);
        let Publication {
            sounds,
            battle: current,
            ..
        } = &mut *state;
        if let (Some(battle), Some(snapshot)) = (&self.battle, current.as_ref())
            && snapshot.elapsed_ticks > 0
            && !snapshot.paused
            && snapshot.tick == self.local_tick
        {
            sounds.record(snapshot, battle.visible_impacts(), outcome.removed != 0);
        }
        state.embers = embers;
        state.digest = digest;
        state.observer = self.feed.as_ref().map(|v| v.status.clone());
        state.collapse = self.session.collapse_report();
        state.fog = view.cloned();
        self.session.drain_decals(|i, m| {
            let shown = m.filter(|mark| {
                view.is_none_or(|v| match mark.shape_id {
                    0 => v.visible(mark.voxel),
                    3 | 4 => state.battle.as_ref().is_some_and(|s| s.visible(17)),
                    _ => true,
                })
            });
            state.marks.update(i, shown);
        });
        state.counts.created += outcome.marked;
        state.counts.removed_marks += outcome.culled;
        state.counts.visible = state.marks.visible;
        let store = self.session.storage();
        let image = store.image();
        state.counts.shots += outcome.applied;
        state.counts.cuts += outcome.removed;
        state.counts.stains += outcome.stained;
        state.counts.dirty += store.dirty().len();
        state.counts.exhausted |= outcome.exhausted;
        state.counts.hash = store.state_hash();
        for &brick in view.map_or_else(|| store.updated(), |v| v.publications()) {
            let brick = image.entry_index(brick).ok_or("missing physical brick")?;
            let word = image.entries[brick];
            if word & DENSE == 0 {
                return Err("expected a private dense brick");
            }
            let slot = word & MASK;
            let i = (slot as usize)
                .checked_sub(self.initial)
                .ok_or("modified an immutable page")?;
            state.regions.publish(
                i,
                Page {
                    brick,
                    slot,
                    cells: image.dense[slot as usize],
                },
            )?;
        }
        Ok(())
    }
}

impl Display {
    pub fn request_save(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.saving = true;
        }
    }
    pub fn status(&self) -> Option<&'static str> {
        self.shared.lock().ok()?.status.take()
    }
    /// Drain a bounded batch before encoding the next frame. No lock during WGPU calls.
    pub fn consume(&mut self, available: bool, focus: [f32; 3]) -> Result<(), String> {
        {
            let mut data = self
                .shared
                .lock()
                .map_err(|_| "cannot read destruction publication")?;
            self.embers = data.embers;
            self.counts = data.counts;
            self.sounds.take(&mut data.sounds);
            self.battle = data.battle;
            self.fog.clone_from(&data.fog);
            self.digest = data.digest;
            self.observer.clone_from(&data.observer);
            self.collapse = data.collapse;
            data.marks.consume(&mut self.marks);
            data.regions.drain(&mut self.upload, available, focus)?;
            self.backlog = data.regions.pending.len();
            self.coalesced = data.regions.coalesced;
        }
        for page in &self.upload {
            let i = page.slot as usize - self.initial;
            self.cells.insert(page.brick, i);
            self.snapshot[i] = Some(page.clone());
        }
        Ok(())
    }
    /// Latest displayed pages in physical slot order, for GPU validation at shutdown.
    pub fn snapshots(&self) -> impl Iterator<Item = &Page> {
        self.snapshot.iter().flatten()
    }
    /// Extra publications eliminated before transfer.
    pub fn coalesced(&self) -> u64 {
        self.coalesced
    }
    /// None means that this brick still belongs to the unmodified editor map.
    pub fn voxel(&self, [x, y, z]: [u32; 3]) -> Option<u8> {
        let row = voxel_sim::map::SIDE / 16;
        let id = x / 16 + row * (z / 16 + row * (y / 16));
        let cell = x % 16 + 16 * (z % 16 + 16 * (y % 16));
        self.cells
            .get(&(id as usize))
            .and_then(|&i| self.snapshot[i].as_ref())
            .map(|page| page.cells[cell as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_marks_count_only_live_slots_across_frames() {
        let mut marks = MarkChanges::new();
        let mark = Decal {
            shape_id: 0,
            voxel: [1; 3],
            position: [1.; 3],
            normal: [0., 1., 0.],
            tangent: [1., 0., 0.],
            radii: [1.; 2],
            kind: voxel_sim::decal::DecalKind::Hole,
            seed: 1,
        };
        let mut out = Vec::new();
        marks.update(5, Some(mark));
        marks.update(8, None);
        marks.consume(&mut out);
        assert_eq!(marks.visible, 1);
        marks.update(5, Some(mark));
        marks.update(5, None);
        marks.consume(&mut out);
        assert_eq!(out, vec![(5, None)]);
        assert_eq!(marks.visible, 0);
    }
    #[test]
    fn restored_lane_replays_fog_smoke_and_resumes_after_a_clock_change() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = Arc::new(voxel_sim::vox_loader::load_set(&root, &[]).unwrap());
        let map = Map::new(&assets, 8).unwrap();
        let build = || {
            let bricks = BrickMap::build(&map).unwrap();
            let allocated = bricks.dense.len() as u32 + 256;
            create(
                &map,
                bricks,
                allocated,
                assets.clone(),
                false,
                true,
                Opening::Central,
            )
            .unwrap()
            .0
        };
        let mut lane = build();
        let pos = lane.battle.as_ref().unwrap().snapshot().units[0]
            .body
            .position;
        let step = |lane: &mut Lane, tick, cmds: &[Order]| {
            let mut rows = cmds.iter().map(|&cmd| TickCommand { tick, cmd }).collect();
            lane.step(tick, &mut Vec::new(), None, &mut rows).unwrap();
        };
        let fog = |lane: &Lane| lane.battle.as_ref().unwrap().fog(0).clone();
        step(
            &mut lane,
            41,
            &[
                Order::Difficulty {
                    level: voxel_sim::battle::Difficulty::Hard,
                },
                Order::Begin,
                Order::Smoke {
                    mask: 1,
                    point: [pos[0], 0., pos[2]],
                },
            ],
        );
        step(
            &mut lane,
            42,
            &[Order::Build {
                kind: 0,
                point: [pos[0], pos[1], pos[2] + 95.],
            }],
        );
        assert!(lane.battle.as_ref().unwrap().snapshot().logistics.sides[0].sites[0].active);
        assert_eq!(fog(&lane).grenades() & 1, 1, "blocked seed must refund");
        step(
            &mut lane,
            43,
            &[Order::Smoke {
                mask: 1,
                point: pos,
            }],
        );
        step(&mut lane, 44, &[]);
        assert_eq!(
            lane.battle.as_ref().unwrap().snapshot().difficulty,
            voxel_sim::battle::Difficulty::Hard
        );
        let seen = fog(&lane);
        assert_eq!(seen.grenades() & 1, 0);
        assert!(!seen.clouds().is_empty());
        let bytes = lane
            .history
            .encode(lane.battle.as_ref().unwrap(), &lane.session, 0)
            .unwrap();
        step(&mut lane, 45, &[]);
        let digest = |lane: &Lane| lane.battle.as_ref().unwrap().state_hash(&lane.session);
        let expected = digest(&lane);
        drop(lane);
        for realtime in [false, true] {
            let mut other = build();
            other
                .load(Journal::decode(&bytes, 0).unwrap(), realtime)
                .unwrap();
            if realtime {
                for tick in 901..905 {
                    step(&mut other, tick, &[]);
                }
            }
            assert!(!other.disabled && other.playback.is_none());
            assert_eq!(fog(&other).cells(), seen.cells());
            assert_eq!(fog(&other).clouds(), seen.clouds());
            step(&mut other, 905, &[]);
            assert_eq!(digest(&other), expected);
        }
    }

    fn sample(slot: usize, value: u8) -> Page {
        Page {
            brick: slot,
            slot: slot as u32,
            cells: [value; 4096],
        }
    }

    #[test]
    fn latest_wins_and_busy_frames_never_pop() {
        let mut q = DirtyRegionQueue::new(2);
        let mut batch = vec![sample(1, 0)];
        assert!(q.publish(2, sample(2, 1)).is_err());
        q.publish(0, sample(0, 1)).unwrap();
        q.publish(1, sample(1, 2)).unwrap();
        q.drain(&mut batch, false, [0.; 3]).unwrap();
        assert!(batch.is_empty());
        assert_eq!(q.pending.len(), 2);
        q.publish(0, sample(0, 3)).unwrap();
        q.drain(&mut batch, true, [0.; 3]).unwrap();
        assert_eq!(q.coalesced, 1);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].cells, [3; 4096]);
        assert_eq!(batch[1].cells, [2; 4096]);
        q.drain(&mut batch, true, [0.; 3]).unwrap();
        assert!(batch.is_empty());
    }

    #[test]
    fn prioritize_nearby_and_revisit_deferred_edits() {
        let n = FRAME_LIMIT + 2;
        let mut q = DirtyRegionQueue::new(n);
        let mut batch = Vec::with_capacity(FRAME_LIMIT);
        for i in (0..n).rev() {
            q.publish(i, sample(i, 1)).unwrap();
        }
        q.drain(&mut batch, true, [8.; 3]).unwrap();
        assert_eq!(batch.len(), FRAME_LIMIT);
        assert!(batch.iter().all(|p| p.brick < FRAME_LIMIT));
        assert_eq!(q.pending.len(), 2);
        q.publish(FRAME_LIMIT, sample(FRAME_LIMIT, 9)).unwrap();
        q.drain(&mut batch, true, [8.; 3]).unwrap();
        assert_eq!(batch.len(), 2);
        assert!(
            batch
                .iter()
                .any(|p| p.brick == FRAME_LIMIT && p.cells[0] == 9)
        );
        assert!(q.pending.is_empty());
    }
}
