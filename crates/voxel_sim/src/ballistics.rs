//! M2-02. Read one scene snapshot and publish ordered impacts before applying damage.
use crate::map::AIR;
use crate::raycast::{Hit, Ray, Trace};
use glam::DVec3;
use rayon::{ThreadPool, prelude::*};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};

/// A firing query or one flight segment. The caller supplies this segment's kinetic energy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    /// Stable firing unit ID.
    pub shooter_id: u32,
    /// Stable projectile ID within the firing unit.
    pub projectile_id: u32,
    /// Numeric ammunition ID, e.g. 5 for A05.
    pub ammo_id: u16,
    /// Kinetic energy in joules, independent of the ammunition's explosive yield.
    pub energy_j: f64,
    /// World-space segment in the same units as the trace implementation.
    pub ray: Ray,
}

/// A single first contact. Identical contacts remain separate for sequential damage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImpactEvent {
    /// Firing unit from the shot.
    pub shooter_id: u32,
    /// Projectile from the shot.
    pub projectile_id: u32,
    /// Ammunition from the shot.
    pub ammo_id: u16,
    /// Incident kinetic energy in joules, before any material response.
    pub energy_j: f64,
    /// Contact distance, point, outward normal, shape, voxel and palette index.
    pub hit: Hit,
    /// Unit travel direction at contact, in world space.
    pub incoming: [f64; 3],
    /// Angle from the outward normal to the reverse travel direction, in radians.
    pub incidence_rad: f64,
}

fn impact(scene: &(impl Trace + ?Sized), shot: &Shot) -> Option<ImpactEvent> {
    if !shot.energy_j.is_finite() || shot.energy_j < 0.0 {
        return None;
    }
    let incoming = shot.ray.normalized()?.direction;
    // Preserve the original component ratios for DDA face and corner ties.
    let hit = scene.trace_from(shot.ray, shot.shooter_id)?;
    let normal = DVec3::from_array(hit.normal);
    if hit.material == AIR
        || !(0.0..=shot.ray.max_distance).contains(&hit.distance)
        || !hit.position.into_iter().all(f64::is_finite)
        || !normal.is_normalized()
    {
        return None;
    }
    let cosine = -normal.dot(DVec3::from_array(incoming));
    Some(ImpactEvent {
        shooter_id: shot.shooter_id,
        projectile_id: shot.projectile_id,
        ammo_id: shot.ammo_id,
        energy_j: shot.energy_j,
        hit,
        incoming,
        incidence_rad: libm::acos(cosine.clamp(0.0, 1.0)),
    })
}

/// Reusable scratch space for at most one event per input. No pool is owned here.
pub struct ImpactBatch {
    slots: Box<[Option<ImpactEvent>]>,
    order: Vec<(u32, u32, u64, usize)>,
    events: Vec<ImpactEvent>,
}

impl ImpactBatch {
    /// Reserve all output slots and sort keys once, outside the tick loop.
    pub fn new(max_shots: usize) -> Self {
        Self {
            slots: vec![None; max_shots].into_boxed_slice(),
            order: Vec::with_capacity(max_shots),
            events: Vec::with_capacity(max_shots),
        }
    }

    /// Trace with the caller's pool. Misses and invalid shots produce no event.
    /// An oversized batch fails before any ray is traced.
    pub fn parallel(
        &mut self,
        pool: &ThreadPool,
        scene: &(impl Trace + ?Sized),
        shots: &[Shot],
    ) -> Result<&[ImpactEvent], &'static str> {
        self.run(Some(pool), scene, shots)
    }

    /// Single-thread reference using the same admission rules and commit order.
    pub fn serial(
        &mut self,
        scene: &(impl Trace + ?Sized),
        shots: &[Shot],
    ) -> Result<&[ImpactEvent], &'static str> {
        self.run(None, scene, shots)
    }

    fn run(
        &mut self,
        pool: Option<&ThreadPool>,
        scene: &(impl Trace + ?Sized),
        shots: &[Shot],
    ) -> Result<&[ImpactEvent], &'static str> {
        let slots = self
            .slots
            .get_mut(..shots.len())
            .ok_or("impact batch capacity exceeded")?;
        // Rayon partitions disjoint ranges, even when work stealing changes ownership.
        let trace = |(slot, shot): (&mut Option<ImpactEvent>, &Shot)| {
            *slot = impact(scene, shot);
        };
        if let Some(pool) = pool.filter(|_| shots.len() > 1) {
            pool.install(|| slots.par_iter_mut().zip_eq(shots).for_each(trace));
        } else {
            slots.iter_mut().zip(shots).for_each(trace);
        }

        // Nonnegative finite distances sort by bits. Canonicalize signed zero;
        // the unique final index preserves input order on ties without a sort allocation.
        self.order.clear();
        for (index, slot) in slots.iter().enumerate() {
            if let Some(event) = slot {
                self.order.push((
                    event.shooter_id,
                    event.projectile_id,
                    event.hit.distance.abs().to_bits(),
                    index,
                ));
            }
        }
        self.order.sort_unstable();
        self.events.clear();
        self.events.extend(
            self.order
                .iter()
                .filter_map(|&(_, _, _, index)| slots[index]),
        );
        Ok(&self.events)
    }
}

/// Compare complete ordered impact streams, including exact floating-point bits.
pub fn impact_digest(events: &[ImpactEvent]) -> u64 {
    let mut h = FxHasher::default();
    events.len().hash(&mut h);
    for event in events {
        event.shooter_id.hash(&mut h);
        event.projectile_id.hash(&mut h);
        event.ammo_id.hash(&mut h);
        event.energy_j.to_bits().hash(&mut h);
        event.incoming.map(f64::to_bits).hash(&mut h);
        event.incidence_rad.to_bits().hash(&mut h);
        let hit = &event.hit;
        hit.distance.to_bits().hash(&mut h);
        hit.position.map(f64::to_bits).hash(&mut h);
        hit.normal.map(f64::to_bits).hash(&mut h);
        hit.voxel.hash(&mut h);
        hit.material.hash(&mut h);
        hit.shape_id.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests;
