//! Tick-addressed static destruction and a reusable part-local damage kernel.
//! Projectile contacts see the same tick-start geometry. Each contact then
//! commits its own carve and two-layer rim, in canonical impact order.
pub mod cache;
pub mod carve;
pub mod fire;
pub mod rim;
pub mod store;
use crate::{
    ballistics::{ImpactBatch, ImpactEvent, Shot, impact_digest},
    battlefield::{HULL, TURRET, tank_parts},
    decal::{Decal, DecalRing, preview_energy_j},
    map::{Map, bricks::BrickMap},
    raycast::{Grid, Ray, Scene},
    vox_loader::{AssetSet, MaterialTable, Model},
};
use rayon::ThreadPool;
use std::sync::Arc;
use store::Destructible;
use voxel_shared::protocol::TickCommand;

// SplitMix64, indexed by cell rather than a shared mutable RNG. The map
// dimensions fit into 16 bits per coordinate. The caller salts each effect.
pub(super) fn sample(seed: u64, [x, y, z]: [u32; 3]) -> u64 {
    let key = u64::from(x) | (u64::from(y) << 16) | (u64::from(z) << 32);
    let mut v = seed.wrapping_add(key.wrapping_mul(0x9e3779b97f4a7c15));
    v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
    v ^ (v >> 31)
}
/// Static-world coordinates or the local frame of a detached model, in cells.
#[derive(Debug, Clone, Copy)]
pub struct Blast {
    pub center: [f64; 3],
    pub incoming: [f64; 3],
    pub normal: [f64; 3],
    pub yield_g: u32,
    pub seed: u64,
}
/// A validated cell transition, expressed in the addressed grid's coordinate space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Edit {
    pub voxel: [u32; 3],
    pub before: u8,
    pub after: u8,
}
/// Maximum simultaneous shots in this preview. The caller queues excess on later ticks.
pub const MAX_SHOTS: usize = 32;
/// Maximum charge supported by the current material kernel.
pub use carve::MAX_YIELD_G;
/// Fixed game balance data from the ammunition sheet, indexed by the A-number.
pub fn yield_grams(ammo_id: u16) -> Option<u32> {
    const GRAMS: [u32; 19] = [
        0, 0, 0, 0, 0, 1500, 2200, 500, 1800, 40, 700, 0, 6600, 0, 4000, 0, 7000, 180, 0,
    ];
    GRAMS.get(usize::from(ammo_id).checked_sub(1)?).copied()
}
/// Pose sampled with the pointer. Interpolation is not performed by the fixed-step worker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehiclePose {
    pub pivot: [f64; 3],
    pub yaw: f64,
    pub turret_yaw: f64,
}
/// A pointer-directed test shot, with preset incident energy for kinetic rounds.
pub fn preview_shot(ray: Ray, projectile_id: u32, ammo_id: u16) -> Shot {
    Shot {
        ray,
        shooter_id: 1,
        projectile_id,
        ammo_id,
        energy_j: preview_energy_j(ammo_id).unwrap_or_default(),
    }
}

/// Entry marks and a through hit on the two-layer brick face. The subsequent
/// demolition fixture removes the anchors, including the far side of the wall.
pub fn fixture_marks(out: &mut Vec<TickCommand<Shot>>) {
    for (id, ammo, x, y) in [
        (11, 1, 4079.36, 80.3),
        (12, 4, 4080.23, 81.32),
        (13, 5, 4081.04, 80.64),
        (14, 1, 4080.31, 79.48),
    ] {
        out.push(TickCommand {
            tick: 22,
            cmd: preview_shot(
                Ray {
                    origin: [x, y, 3960.],
                    direction: [0., 0., -1.],
                    max_distance: 96.,
                },
                id,
                ammo,
            ),
        });
    }
}

/// A short repeatable demo on the standard training map. The first two
/// overlapping cones are independent contacts, deliberately submitted in reverse ID order.
pub fn fixture_commands(tick: u64, out: &mut Vec<TickCommand<Shot>>) {
    let mut add = |id, ammo, origin, direction| {
        out.push(TickCommand {
            tick,
            cmd: preview_shot(
                Ray {
                    origin,
                    direction,
                    max_distance: 100.,
                },
                id,
                ammo,
            ),
        })
    };
    match tick {
        42 => {
            add(2, 7, [4090.5, 83.5, 3960.5], [0., 0., -1.]);
            add(1, 7, [4080.5, 80.5, 3960.5], [0., 0., -1.]);
        }
        62 => add(3, 7, [4100.5, 106.5, 3943.5], [0.05, -1., 0.02]),
        73 => add(4, 11, [4091.5, 101.5, 3960.5], [0.46, -0.18, -1.]),
        _ => {}
    }
}

/// Aggregate counts for one tick. Area overlap never combines individual shots.
#[derive(Default, Debug, Clone, Copy, Eq, PartialEq)]
pub struct Outcome {
    pub hits: usize,
    pub applied: usize,
    pub removed: usize,
    pub stained: usize,
    pub contacts: u64,
    pub marked: usize,
    pub culled: usize,
    pub exhausted: bool,
}
/// Scratch storage shared by successive blasts. Allocate on load, outside the fixed step.
pub struct Planner {
    carve: carve::Carver,
    rim: rim::Rim,
    edits: Vec<Edit>,
}
impl Default for Planner {
    fn default() -> Self {
        Self {
            carve: carve::Carver::new(),
            rim: rim::Rim::new(),
            edits: Vec::with_capacity((2 * carve::MAX_RADIUS + 5).pow(3)),
        }
    }
}
impl Planner {
    /// Return geometry edits before rim edits, and the split point.
    pub fn plan(
        &mut self,
        pool: &ThreadPool,
        grid: &impl Grid,
        table: &MaterialTable,
        blast: &Blast,
    ) -> Result<(&[Edit], usize), &'static str> {
        let cuts = self.carve.plan(pool, grid, table, blast)?;
        self.edits.clear();
        if !cuts.is_empty() {
            let edges = self.rim.plan(pool, grid, table, blast, cuts)?;
            if cuts.len() + edges.len() > self.edits.capacity() {
                return Err("damage plan exceeds reserved volume");
            }
            self.edits.extend_from_slice(cuts);
            self.edits.extend_from_slice(edges);
        }
        Ok((&self.edits, cuts.len()))
    }
    /// Commit to an owned piece in its local frame. A later transform moves the
    /// hole and the surface variants along with the piece, without extra draws.
    pub fn apply_local(
        &mut self,
        pool: &ThreadPool,
        model: &mut Model,
        table: &MaterialTable,
        blast: &Blast,
    ) -> Result<(usize, usize), &'static str> {
        let (edits, n) = self.plan(pool, model, table, blast)?;
        let [w, h, _] = model.size;
        for edit in edits {
            let [x, y, z] = edit.voxel;
            model.cells[x as usize + w as usize * (y as usize + h as usize * z as usize)] =
                edit.after;
        }
        Ok((n, edits.len() - n))
    }
}

/// A private destruction session, independent of the source editor map.
pub struct Demolition {
    fire: fire::Fire,
    caches: Vec<cache::Cache>,
    pub(crate) secondary: Vec<Blast>,
    storage: Destructible,
    district: Option<crate::collapse::District>,
    demo_start: u64,
    assets: Arc<AssetSet>,
    pool: Arc<ThreadPool>,
    batch: ImpactBatch,
    contacts: Vec<ImpactEvent>,
    shots: Vec<Shot>,
    planner: Planner,
    decals: DecalRing,
    seed: u64,
    tick: u64,
}
impl Demolition {
    /// Reuse the map pool; the worker count never depends on the render rate.
    pub fn new(
        map: &Map,
        image: BrickMap,
        spare: usize,
        assets: Arc<AssetSet>,
        seed: u64,
    ) -> Result<Self, String> {
        Ok(Self {
            fire: Default::default(),
            caches: Vec::new(),
            secondary: Vec::with_capacity(18),
            storage: Destructible::new(image, spare)?,
            district: None,
            demo_start: 0,
            assets,
            pool: map.shared_pool(),
            batch: ImpactBatch::new(MAX_SHOTS),
            contacts: Vec::with_capacity(MAX_SHOTS),
            shots: Vec::with_capacity(MAX_SHOTS),
            planner: Planner::default(),
            decals: DecalRing::default(),
            seed,
            tick: 0,
        })
    }
    pub fn enable_structures(&mut self, map: &Map, demo: bool) {
        self.district = Some(crate::collapse::District::new(
            map,
            self.assets.building.size[1],
            demo,
        ));
        self.demo_start = self.tick;
    }
    /// Apply structural cuts alongside the current tick's edits. Revalidate each
    /// cell because earlier impacts in this tick may have changed the material.
    fn clear_cells(
        &mut self,
        points: impl Iterator<Item = [u32; 3]>,
        material: u8,
        out: &mut Outcome,
    ) -> Result<(), &'static str> {
        let edits: Vec<_> = points
            .filter(|&p| self.storage.material(p) == material)
            .map(|voxel| Edit {
                voxel,
                before: material,
                after: 0,
            })
            .collect();
        if edits.is_empty() {
            return Ok(());
        }
        match self.storage.apply(&edits) {
            Err(store::NO_SLOTS) => {
                out.exhausted = true;
                return Ok(());
            }
            Err(e) => return Err(e),
            Ok(()) => {}
        }
        if let Some(d) = &mut self.district {
            d.impact(&edits, edits[0].voxel.map(f64::from), [0.; 3]);
        }
        if !self.decals.is_empty() {
            for e in &edits {
                out.culled += self.decals.remove_voxel(0, e.voxel);
            }
        }
        out.removed += edits.len();
        Ok(())
    }
    pub(crate) fn open_partition(
        &mut self,
        ([x, y, z], mat): ([u32; 3], u8),
        out: &mut Outcome,
    ) -> Result<(), &'static str> {
        match mat {
            68 => self.clear_cells(
                (y..y + 20).flat_map(|b| (z.saturating_sub(5)..z + 5).map(move |c| [x, b, c])),
                68,
                out,
            ),
            74 => self.clear_cells(
                (x.saturating_sub(2)..=x + 2).flat_map(|a| {
                    (y.saturating_sub(2)..=y + 2)
                        .flat_map(move |b| (z.saturating_sub(2)..=z + 2).map(move |c| [a, b, c]))
                }),
                74,
                out,
            ),
            _ => Err("unsupported partition"),
        }
    }
    /// Isolated two-pier load test in the tumble fixture, after begin_tick.
    pub fn tumble_exercise(&mut self, out: &mut Outcome) -> Result<(), &'static str> {
        self.clear_cells(
            [4264, 4308]
                .into_iter()
                .flat_map(|x| (x..x + 4).flat_map(|a| (4308..4312).map(move |z| [a, 77, z]))),
            42,
            out,
        )
    }
    pub fn structures_active(&self) -> bool {
        self.fire.active() || self.district.as_ref().is_some_and(|d| d.active())
    }
    pub fn collapse_report(&self) -> crate::collapse::Report {
        self.district.as_ref().map(|d| d.report).unwrap_or_default()
    }
    /// Current step's falling slab cells as [x, z, landing_y, source_y].
    pub(crate) fn slab_spans(&self) -> &[[u32; 4]] {
        self.district.as_ref().map_or(&[], |d| d.slab_spans())
    }
    pub fn collapse_hash(&self) -> u64 {
        self.district.as_ref().map_or(0, |d| d.state_hash())
    }
    pub(crate) fn idle(&mut self, tick: u64) -> Result<Outcome, &'static str> {
        if tick <= self.tick {
            return Err("damage tick must advance");
        }
        self.storage.begin_tick();
        self.tick = tick;
        Ok(Outcome::default())
    }
    /// Read-only geometry and tick changes for publication.
    pub(crate) fn watch_fog(&mut self, cells: [std::sync::Arc<Vec<u8>>; 2]) {
        self.storage.watch(cells);
    }
    pub(crate) fn install_post(&mut self, edits: &[Edit]) -> Result<(), &'static str> {
        self.storage.debris(edits)
    }
    pub fn storage(&self) -> &Destructible {
        &self.storage
    }
    /// This lane can be idle between commands. Never repeat or rewind a tick.
    pub fn step_fixed_30hz(
        &mut self,
        tick: u64,
        cmds: &[TickCommand<Shot>],
    ) -> Result<Outcome, &'static str> {
        self.step_with_vehicle(tick, cmds, None)
    }

    /// Static grid plus optional vehicle at the pose used for aiming. A moving
    /// part owns its local marks. Explosives cannot carve terrain through it.
    pub fn step_with_vehicle(
        &mut self,
        tick: u64,
        cmds: &[TickCommand<Shot>],
        pose: Option<VehiclePose>,
    ) -> Result<Outcome, &'static str> {
        if tick <= self.tick
            || cmds.len() > MAX_SHOTS
            || cmds.iter().any(|c| {
                c.tick != tick
                    || yield_grams(c.cmd.ammo_id).is_none()
                    || c.cmd.ray.normalized().is_none()
                    || !c.cmd.energy_j.is_finite()
                    || c.cmd.energy_j < 0.
            })
        {
            return Err("invalid destruction tick or shot");
        }
        self.shots.clear();
        self.shots.extend(cmds.iter().map(|c| c.cmd));
        if self.district.as_ref().is_some_and(|d| d.demo) && tick - self.demo_start == 52 {
            self.shots.push(preview_shot(
                Ray {
                    origin: [4000.5, 75.5, 4030.5],
                    direction: [0., 0., -1.],
                    max_distance: 60.,
                },
                u32::MAX,
                8,
            ));
        }
        let assets = Arc::clone(&self.assets);
        let parts = pose
            .map(|p| tank_parts(&assets, p.pivot, p.yaw, p.turret_yaw))
            .transpose()?;
        let parts = parts.as_ref().map_or(&[][..], |p| p.as_slice());
        let scene = Scene::new(&self.storage, parts)?;
        let hits = self.batch.parallel(&self.pool, &scene, &self.shots)?;
        let mut records = std::mem::take(&mut self.contacts);
        records.extend_from_slice(hits);
        let result = self.commit_hits(tick, &records, parts);
        records.clear();
        self.contacts = records;
        result
    }
    /// Resolve an already sorted contact stream without tracing it a second time.
    pub(crate) fn commit_hits(
        &mut self,
        tick: u64,
        hits: &[ImpactEvent],
        parts: &[crate::raycast::Part<'_>],
    ) -> Result<Outcome, &'static str> {
        self.commit_battle(tick, hits, parts, std::iter::empty())
    }
    pub(crate) fn commit_battle(
        &mut self,
        tick: u64,
        hits: &[ImpactEvent],
        parts: &[crate::raycast::Part<'_>],
        blasts: impl Iterator<Item = Blast>,
    ) -> Result<Outcome, &'static str> {
        if tick <= self.tick {
            return Err("damage tick must advance");
        }
        self.secondary.clear();
        self.secondary.extend(blasts);
        let mut result = Outcome {
            hits: hits.len(),
            contacts: impact_digest(hits),
            ..Outcome::default()
        };
        self.storage.begin_tick();
        self.tick = tick;
        if let Some(d) = &mut self.district
            && d.demo
            && tick - self.demo_start == 1
        {
            d.place(&mut self.storage)?;
        }
        let mut primary = hits.iter().enumerate();
        let mut cursor = 0;
        loop {
            let blast = if let Some((index, event)) = primary.next() {
                let yield_g = yield_grams(event.ammo_id).ok_or("unknown ammunition")?;
                let shape = event.hit.shape_id;
                if yield_g == 0 {
                    let table = &self.assets.material_palette;
                    let count = if shape == 0 {
                        // The decal kernel rechecks the anchor after earlier same-tick explosions.
                        self.decals.record(event, &self.storage, table)
                    } else {
                        let part = parts
                            .iter()
                            .find(|p| p.shape_id() == shape)
                            .ok_or("missing vehicle part")?;
                        let local = part.local_impact(event).ok_or("invalid part impact")?;
                        let grid = match shape {
                            HULL | 3 => &self.assets.hull,
                            TURRET | 4 => &self.assets.turret,
                            _ => return Err("unknown mobile part"),
                        };
                        self.decals.record(&local, grid, table)
                    };
                    result.marked += count;
                    continue;
                }
                if shape != 0 {
                    continue;
                }
                Blast {
                    center: event.hit.position,
                    normal: event.hit.normal,
                    incoming: event.incoming,
                    yield_g,
                    seed: self.seed
                        ^ tick.wrapping_mul(0x9e3779b97f4a7c15)
                        ^ (u64::from(event.shooter_id) << 32)
                        ^ u64::from(event.projectile_id)
                        ^ (index as u64).rotate_left(19),
                }
            } else if let Some(&blast) = self.secondary.get(cursor) {
                cursor += 1;
                blast
            } else {
                break;
            };
            let (edits, removed) = self.planner.plan(
                &self.pool,
                &self.storage,
                &self.assets.material_palette,
                &blast,
            )?;
            match self.storage.apply(edits) {
                Ok(()) => {}
                Err(store::NO_SLOTS) => {
                    result.exhausted = true;
                    break;
                }
                Err(e) => return Err(e),
            }
            if let Some(d) = &mut self.district {
                d.impact(&edits[..removed], blast.center, blast.incoming);
            }
            for cache in &mut self.caches {
                if cache.cargo_kg != 0
                    && let Some(next) = edits[..removed]
                        .iter()
                        .find_map(|cut| cache.strike(cut.voxel, tick))
                {
                    self.secondary.push(next);
                }
            }
            if !self.decals.is_empty() {
                for cut in &edits[..removed] {
                    result.culled += self.decals.remove_voxel(0, cut.voxel);
                }
            }
            self.fire.spark(
                edits,
                &self.storage,
                &self.assets.material_palette,
                blast.yield_g,
            );
            result.applied += 1;
            result.removed += removed;
            result.stained += edits.len() - removed;
        }
        let burns = self
            .fire
            .advance(&self.storage, &self.assets.material_palette, &self.pool);
        if !burns.is_empty() {
            match self.storage.apply(&burns) {
                Ok(()) => {
                    for e in &burns {
                        if e.after == 0 {
                            result.removed += 1;
                            if let Some(d) = &mut self.district {
                                d.impact(std::slice::from_ref(e), e.voxel.map(f64::from), [0.; 3]);
                            }
                        } else {
                            result.stained += 1;
                        }
                        if !self.decals.is_empty() {
                            result.culled += self.decals.remove_voxel(0, e.voxel);
                        }
                    }
                }
                Err(store::NO_SLOTS) => result.exhausted = true,
                Err(e) => return Err(e),
            }
        }
        if let Some(d) = &mut self.district
            && d.active()
        {
            d.step(
                &mut self.storage,
                &self.assets.material_palette,
                &self.pool,
                |p| {
                    if !self.decals.is_empty() {
                        result.culled += self.decals.remove_voxel(0, p);
                    }
                },
            )?;
            result.exhausted |= d.report.exhausted;
        }
        Ok(result)
    }

    /// Remove marks left on the previous tank before reusing its battle slot.
    pub fn clear_vehicle_marks(&mut self, team: u8) {
        self.decals.clear_vehicle_marks(team);
    }

    /// Read-only decal state for independent replay validation.
    pub fn decals(&self) -> &DecalRing {
        &self.decals
    }
    /// Publish changed slots only. This never changes which decals are live.
    pub fn drain_decals(&mut self, emit: impl FnMut(usize, Option<Decal>)) {
        self.decals.drain_changes(emit);
    }
}
#[cfg(test)]
mod tests;
