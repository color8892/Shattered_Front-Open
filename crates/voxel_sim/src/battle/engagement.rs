//! SP-04. Per-unit decisions use only local notice of incoming rounds and
//! the direct-fire visibility gate. Sharing a report never supplies line of sight.
use super::{COUNT, Tracer, Unit};
use glam::DVec3;
#[cfg(test)]
mod tests;

const NOTICE: u8 = 120;
const SUPPRESS: u8 = 45;
const MISS_CELLS: f64 = 8.;

/// Automatic fire policy. An explicit player order is resolved by Battle first.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Stance {
    #[default]
    Free,
    ReturnFire,
    Hold,
}
impl Stance {
    /// Cycle in HUD order, independent of localization.
    pub const fn next(self) -> Self {
        match self {
            Self::Free => Self::ReturnFire,
            Self::ReturnFire => Self::Hold,
            Self::Hold => Self::Free,
        }
    }
}

/// Deterministic tick timers. The attacker list never unlocks an unconfirmed target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Reaction {
    pub stance: Stance,
    threats: [u8; COUNT],
    pinned: u8,
    tracking: Option<usize>,
    delay: u8,
}
impl Default for Reaction {
    fn default() -> Self {
        Self {
            stance: Default::default(),
            threats: [0; COUNT],
            pinned: 0,
            tracking: None,
            delay: 0,
        }
    }
}
impl Reaction {
    /// Change policy without removing an external source of suppression.
    pub fn set_stance(&mut self, stance: Stance) {
        if self.stance != stance {
            self.stance = stance;
            self.clear_lock();
        }
    }
    /// Decay once per simulation step before processing newly incoming rounds.
    pub fn tick(&mut self) {
        self.pinned = self.pinned.saturating_sub(1);
        for timer in &mut self.threats {
            *timer = timer.saturating_sub(1);
        }
    }
    /// A pinned rifleman drops prone until the timer expires.
    pub fn prone(&self) -> bool {
        self.pinned > 0
    }
    /// Fraction of nominal surface speed, independent of frame timing.
    pub fn speed_scale(&self) -> f64 {
        if self.prone() { 0.4 } else { 1. }
    }
    /// Additional dispersion radius in cells, including at close range.
    pub fn spread(&self, range: f64) -> f64 {
        if self.prone() {
            (range * 0.035).clamp(2., 64.)
        } else {
            0.
        }
    }
    pub(super) fn forget(&mut self, id: usize) {
        self.threats[id] = 0;
        if self.tracking == Some(id) {
            self.clear_lock();
        }
    }
    /// Discard an interrupted autonomous aim, without touching player orders.
    pub fn clear_lock(&mut self) {
        self.tracking = None;
        self.delay = 0;
    }
    /// Called exactly once per autonomous decision tick, including loss of contact.
    pub fn acquire(&mut self, shooter: usize, target: Option<usize>) -> bool {
        let Some(id) = target.filter(|&id| {
            id < COUNT && shooter < COUNT && id != shooter && self.stance != Stance::Hold
        }) else {
            self.clear_lock();
            return false;
        };
        if self.tracking != Some(id) {
            self.tracking = Some(id);
            self.delay = 12 + ((7 * shooter + 3 * id) % 13) as u8;
        } else {
            self.delay = self.delay.saturating_sub(1);
        }
        self.delay == 0
    }
}

// Check the nominal muzzle line without revealing an unseen enemy. Dispersion
// and subsequent movement can still change where the projectile actually lands.
fn friendly_clear(units: &[Unit; COUNT], shooter: usize, target: &Unit) -> bool {
    let u = units[shooter];
    let [x, y, z] = u.body.position;
    let height = if u.tank() {
        16.
    } else if u.reaction.prone() {
        3.5
    } else {
        10.5
    };
    let origin = [x, y + height, z];
    let delta = DVec3::from(target.centre()) - DVec3::from(origin);
    let Some(dir) = delta.try_normalize() else {
        return false;
    };
    let ray = crate::raycast::Ray {
        origin,
        direction: dir.to_array(),
        max_distance: delta.length(),
    };
    !units.iter().enumerate().any(|(i, ally)| {
        i != shooter
            && ally.team == u.team
            && !ally.destroyed
            && super::intersect(*ally, ray).is_some()
    })
}
/// Select a live, confirmed, directly visible enemy. The visibility callback
/// is evaluated only for roster slots that pass the local fire policy.
pub fn automatic(
    units: &[Unit; COUNT],
    shooter: usize,
    mut direct: impl FnMut(usize) -> bool,
) -> Option<usize> {
    let u = units.get(shooter)?;
    let state = &u.reaction;
    if state.stance == Stance::Hold
        || u.destroyed
        || u.embarked
        || u.crew
        || u.systems.weapon_disabled()
        || u.aid.busy()
        || u.target.is_some()
        || u.aim.is_some()
    {
        return None;
    }
    let launcher = super::roster::launcher(units, shooter);
    let mut best = None;
    for (i, v) in units.iter().enumerate() {
        if v.team == u.team
            || v.destroyed
            || v.embarked
            || v.aid.down()
            || ((!u.tank() && !launcher || v.crew || v.systems.weapon_disabled()) && v.tank())
            || (state.stance == Stance::ReturnFire && state.threats[i] == 0)
        {
            continue;
        }
        let d = DVec3::from(v.body.position).distance_squared(DVec3::from(u.body.position));
        // Keep a valid lock among targets of equal threat class. By roster
        // order the lower ID wins exact ties, even across worker counts.
        let key = (
            (u.tank() || launcher) != v.tank(),
            state.tracking != Some(i),
            d.to_bits(),
            i,
        );
        if best.is_none_or(|k| key < k) && direct(i) && friendly_clear(units, shooter, v) {
            best = Some(key);
        }
    }
    best.map(|(_, _, _, i)| i)
}

// Armour need only notice an attack; a passing bullet does not pin the crew.
// Intersect a finite segment with the local hull enlarged by one cell.
fn hull(u: &Unit, from: DVec3, delta: DVec3) -> bool {
    let (s, c) = libm::sincos(u.yaw);
    let local = |p: DVec3| [c * p.x - s * p.z, p.y, s * p.x + c * p.z];
    let origin = local(from - DVec3::from(u.body.position));
    let dir = local(delta);
    let mut enter: f64 = 0.;
    let mut leave: f64 = 1.;
    for ((v, d), (lo, hi)) in
        origin
            .into_iter()
            .zip(dir)
            .zip([(-15., 15.), (-1., 21.), (-29., 29.)])
    {
        if d.abs() < 1e-10 {
            if v < lo || v > hi {
                return false;
            }
        } else {
            let a = (lo - v) / d;
            let b = (hi - v) / d;
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
            if leave < enter {
                return false;
            }
        }
    }
    true
}

/// Consume only a new flight segment clipped to its first impact. Do not
/// replay old tracer tails. Squad members share notice, not suppression.
pub fn incoming(units: &mut [Unit; COUNT], shooter: usize, trace: Tracer) {
    let from = DVec3::from(trace.from);
    let delta = DVec3::from(trace.to) - from;
    let length = delta.length_squared();
    if !length.is_finite()
        || length < 1e-12
        || units.get(shooter).is_none_or(|u| u.team != trace.team)
    {
        return;
    }
    let mut alarm = false;
    for u in units
        .iter_mut()
        .filter(|u| u.team != trace.team && !u.destroyed && !u.embarked)
    {
        if u.tank() {
            if hull(u, from, delta) {
                u.reaction.threats[shooter] = NOTICE;
            }
            continue;
        }
        let rel = DVec3::from(u.centre()) - from;
        let t = rel.dot(delta) / length;
        let miss = rel - delta * t.clamp(0., 1.);
        // Outside the finite segment only count a body contact. Extending
        // the line past the contacted wall would suppress distant units.
        let near = (0.0..=1.0).contains(&t) && miss.length_squared() <= MISS_CELLS * MISS_CELLS;
        let contact = miss.y.abs() <= 7. && miss.x * miss.x + miss.z * miss.z <= 6.25;
        if near || contact {
            u.reaction.pinned = SUPPRESS;
            alarm = true;
        }
    }
    if alarm {
        for u in units
            .iter_mut()
            .filter(|u| u.team != trace.team && !u.destroyed && !u.embarked && !u.tank())
        {
            u.reaction.threats[shooter] = NOTICE;
        }
    }
}
