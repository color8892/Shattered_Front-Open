//! Local +Z functional grids. Each component is partitioned in scan order into
//! at most 64 disjoint bands. Changes are bits, but the threshold is evaluated
//! against each band's exact number of local voxels, including uneven tails.
use rayon::{ThreadPool, prelude::*};
use std::{
    hash::{Hash, Hasher},
    sync::OnceLock,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Vehicle {
    Scout,
    Supply,
    Carrier,
    Tank,
    Recovery,
    Artillery,
}
impl Vehicle {
    pub const ALL: [Self; 6] = [
        Self::Scout,
        Self::Supply,
        Self::Carrier,
        Self::Tank,
        Self::Recovery,
        Self::Artillery,
    ];
    /// Width, height, forward length. The articulated U12 includes the gun extension.
    pub const fn dimensions(self) -> [u32; 3] {
        match self {
            Self::Scout => [20, 18, 40],
            Self::Supply => [20, 24, 56],
            Self::Carrier => [22, 18, 44],
            Self::Tank => [28, 24, 80],
            Self::Recovery => [28, 22, 60],
            Self::Artillery => [28, 26, 64],
        }
    }
    fn wheels(self) -> usize {
        match self {
            Self::Scout => 4,
            Self::Supply => 6,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Component {
    Gear(u8),
    Weapon,
    Engine,
    Fuel,
    Rack,
    Crew,
    Loader,
    Passengers,
}
const COUNT: usize = 13;
impl Component {
    fn index(self) -> Option<usize> {
        Some(match self {
            Self::Gear(i) if i < 6 => usize::from(i),
            Self::Gear(_) => return None,
            Self::Weapon => 6,
            Self::Engine => 7,
            Self::Fuel => 8,
            Self::Rack => 9,
            Self::Crew => 10,
            Self::Loader => 11,
            Self::Passengers => 12,
        })
    }
    /// Minimum surviving percentage, inclusive. Tuning values for M3.
    pub const fn threshold(self) -> u32 {
        match self {
            Self::Weapon | Self::Fuel => 85,
            Self::Gear(_) => 75,
            Self::Engine | Self::Rack => 70,
            Self::Crew | Self::Loader | Self::Passengers => 60,
        }
    }
}

fn classify(v: Vehicle, [x, y, z]: [u32; 3]) -> Option<Component> {
    use Component::*;
    let [w, h, l] = v.dimensions();
    if v == Vehicle::Tank {
        if y >= 13 {
            return match z {
                13..=20 => Some(Rack),
                21..=32 if x < 12 => Some(Loader),
                21..=44 => Some(Crew),
                45..=79 if (11..17).contains(&x) && (13..19).contains(&y) => Some(Weapon),
                _ => None,
            };
        }
        if z >= 56 {
            return None;
        }
        if !(5..23).contains(&x) && y < 10 {
            return Some(Gear(u8::from(x >= 23)));
        }
        return Some(match z {
            0..=6 if !(9..19).contains(&x) => Fuel,
            0..=17 => Engine,
            18..=23 => Rack,
            _ => Crew,
        });
    }
    let axle_count = v.wheels() as u32 / 2;
    if (x < 4 || x >= w - 4) && y < 8 {
        let side = u8::from(x >= w - 4);
        if axle_count == 0 {
            return Some(Gear(side));
        }
        for axle in 0..axle_count {
            let center = 6 + (l - 13) * axle / (axle_count - 1);
            if z.abs_diff(center) < 5 {
                return Some(Gear(2 * axle as u8 + side));
            }
        }
    }
    if v != Vehicle::Supply && y >= h - 5 && x.abs_diff(w / 2) <= 2 && z >= l / 2 {
        return Some(Weapon);
    }
    if y >= h - 4 {
        return None;
    }
    if z < l / 6 && x < w / 3 {
        return Some(Fuel);
    }
    Some(match v {
        Vehicle::Carrier if z < l / 2 => Passengers,
        Vehicle::Recovery | Vehicle::Artillery if z < l / 4 => Engine,
        Vehicle::Supply | Vehicle::Scout | Vehicle::Carrier if z >= l * 3 / 4 => Engine,
        Vehicle::Supply if z < l / 2 => Rack,
        Vehicle::Artillery if z < l / 2 => Rack,
        Vehicle::Artillery if x < w / 2 && z < l * 3 / 4 => Loader,
        Vehicle::Scout | Vehicle::Carrier | Vehicle::Recovery if x > w * 2 / 3 && z < l * 2 / 3 => {
            Rack
        }
        _ => Crew,
    })
}

#[derive(Hash)]
pub struct Mask {
    vehicle: Vehicle,
    cells: Vec<Option<Component>>,
    ordinal: Vec<u32>,
    totals: [u32; COUNT],
}
impl Mask {
    fn build(vehicle: Vehicle) -> Self {
        let [w, h, l] = vehicle.dimensions();
        let n = (w * h * l) as usize;
        let mut m = Self {
            vehicle,
            cells: Vec::with_capacity(n),
            ordinal: Vec::with_capacity(n),
            totals: [0; COUNT],
        };
        for z in 0..l {
            for y in 0..h {
                for x in 0..w {
                    let part = classify(vehicle, [x, y, z]);
                    let mut rank = 0;
                    if let Some(k) = part.and_then(Component::index) {
                        rank = m.totals[k];
                        m.totals[k] += 1;
                    }
                    m.cells.push(part);
                    m.ordinal.push(rank);
                }
            }
        }
        m
    }
    fn address(&self, [x, y, z]: [u32; 3]) -> Option<usize> {
        let [w, h, l] = self.vehicle.dimensions();
        if x >= w || y >= h || z >= l {
            return None;
        }
        Some(((z * h + y) * w + x) as usize)
    }
    pub fn at(&self, p: [u32; 3]) -> Option<Component> {
        self.cells[self.address(p)?]
    }
    pub fn voxels(&self, part: Component) -> u32 {
        part.index().map_or(0, |k| self.totals[k])
    }
}
static MASKS: [OnceLock<Mask>; 6] = [const { OnceLock::new() }; 6];
pub fn functional_mask(vehicle: Vehicle) -> &'static Mask {
    MASKS[vehicle as usize].get_or_init(|| Mask::build(vehicle))
}
pub fn prepare_masks(pool: &ThreadPool) {
    if MASKS.iter().any(|m| m.get().is_none()) {
        pool.install(|| {
            Vehicle::ALL.par_iter().for_each(|&v| {
                functional_mask(v);
            })
        });
    }
}

/// Damage storage per vehicle. Untouched masks are shared by all units.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Systems {
    pub stores: super::Stores,
    missing: [u64; COUNT],
    disabled: u16,
}
impl Systems {
    pub fn for_vehicle(v: Vehicle) -> Self {
        Self {
            stores: super::Stores::full(v),
            ..Self::default()
        }
    }
    pub fn disabled(&self, part: Component) -> bool {
        part.index().is_some_and(|i| self.disabled & (1 << i) != 0)
    }
    pub fn weapon_disabled(&self) -> bool {
        self.disabled(Component::Weapon) || self.stores.ammo == 0 || self.stores.burning != 0
    }
    pub fn loader_lost(&self) -> bool {
        self.disabled(Component::Loader)
    }
    pub fn fuel_leak(&self) -> bool {
        self.stores.leaking || self.disabled(Component::Fuel)
    }
    pub fn rack_lost(&self) -> bool {
        self.disabled(Component::Rack)
    }
    pub fn passengers_lost(&self) -> bool {
        self.disabled(Component::Passengers)
    }
    pub fn crew_lost(&self) -> bool {
        self.disabled(Component::Crew)
    }
    pub fn engine_stopped(&self) -> bool {
        self.disabled(Component::Engine)
    }
    pub fn immobile(&self, v: Vehicle) -> bool {
        let wheels = v.wheels();
        let broken = (self.disabled & 63).count_ones() as usize;
        self.engine_stopped()
            || if wheels == 0 {
                broken >= 2
            } else {
                broken > wheels / 2
            }
    }
    pub fn remaining(&self, mask: &Mask, part: Component) -> u32 {
        let Some(k) = part.index() else { return 0 };
        let n = mask.totals[k];
        let mut removed = 0;
        let mut bits = self.missing[k];
        while bits != 0 {
            let i = bits.trailing_zeros();
            bits &= bits - 1;
            removed += ((i + 1) * n).div_ceil(64) - (i * n).div_ceil(64);
        }
        n - removed
    }
    /// A penetrated local cell damages a contiguous run of component bands.
    /// Multiple contacts on exactly the same run are idempotent.
    pub fn strike(&mut self, v: Vehicle, p: [u32; 3], bands: u8) -> Option<Component> {
        let mask = functional_mask(v);
        let part = mask.at(p)?;
        if !self.apply(mask, p, part, bands) {
            return None;
        }
        self.stores
            .penetrate(part, crate::destruction::sample(v as u64, p) as u32);
        Some(part)
    }
    pub(super) fn apply(&mut self, mask: &Mask, p: [u32; 3], part: Component, bands: u8) -> bool {
        let (Some(k), Some(address)) = (part.index(), mask.address(p)) else {
            return false;
        };
        let n = mask.totals[k];
        if n == 0 || bands == 0 || self.disabled(part) {
            return false;
        }
        // Tagged engine, fuel and rack voxels may override the template.
        let center = if mask.cells[address] == Some(part) {
            mask.ordinal[address] * 64 / n
        } else {
            p[2] * 64 / mask.vehicle.dimensions()[2]
        };
        let width = u32::from(bands).min(64);
        let start = center.saturating_sub(width / 2).min(64 - width);
        let before = self.missing[k];
        self.missing[k] |= (u64::MAX >> (64 - width)) << start;
        if self.remaining(mask, part) * 100 < n * part.threshold() {
            self.disabled |= 1 << k;
        }
        before != self.missing[k]
    }
}

fn probe(v: Vehicle) -> Result<u64, &'static str> {
    let m = Mask::build(v);
    let mut s = Systems::for_vehicle(v);
    let n = v.wheels().max(2);
    for i in 0..n {
        let p = Component::Gear(i as u8);
        if m.voxels(p) == 0
            || !s.apply(&m, [0, 0, 0], p, 32)
            || s.apply(&m, [0, 0, 0], p, 32)
            || s.immobile(v) != (i + 1 > n / 2)
        {
            return Err("gear damage threshold");
        }
    }
    for (part, present) in [
        (Component::Weapon, v != Vehicle::Supply),
        (Component::Engine, true),
        (Component::Fuel, true),
        (Component::Rack, true),
        (Component::Crew, true),
        (
            Component::Loader,
            matches!(v, Vehicle::Tank | Vehicle::Artillery),
        ),
        (Component::Passengers, v == Vehicle::Carrier),
    ] {
        if (m.voxels(part) > 0) != present {
            return Err("vehicle equipment mismatch");
        }
        if !present {
            continue;
        }
        let i = m
            .cells
            .iter()
            .position(|&p| p == Some(part))
            .ok_or("unmapped equipment")? as u32;
        let [w, h, _] = v.dimensions();
        let p = [i % w, i / w % h, i / w / h];
        if s.strike(v, p, 1) != Some(part)
            || s.disabled(part)
            || s.strike(v, p, 1).is_some()
            || s.strike(v, p, 32) != Some(part)
            || !s.disabled(part)
        {
            return Err("compartment damage threshold");
        }
    }
    Ok(digest(&(m, s)))
}
fn digest(v: &impl Hash) -> u64 {
    let mut h = rustc_hash::FxHasher::default();
    v.hash(&mut h);
    h.finish()
}
/// Rebuild all six profiles and verify threshold behaviour outside the tick.
pub fn verify_masks(pool: &ThreadPool) -> Result<u64, &'static str> {
    let checks: Vec<_> = pool.install(|| Vehicle::ALL.par_iter().map(|&v| probe(v)).collect());
    let mut hashes = [0; 6];
    for (slot, check) in hashes.iter_mut().zip(checks) {
        *slot = check?;
    }
    Ok(digest(&hashes))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_profile_and_worker_count() {
        let run = |n| {
            verify_masks(
                &rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build()
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(run(1), run(8));
    }
    #[test]
    fn exact_threshold_is_still_usable() {
        let v = Vehicle::Tank;
        let m = functional_mask(v);
        let mut s = Systems::for_vehicle(v);
        let gear = Component::Gear(0);
        assert_eq!(m.at([28, 0, 0]), None);
        assert_eq!(m.at([13, 15, 78]), Some(Component::Weapon));
        assert!(s.apply(m, [0, 0, 0], gear, 16));
        assert_eq!(s.remaining(m, gear) * 4, m.voxels(gear) * 3);
        assert!(!s.disabled(gear));
        assert!(s.apply(m, [0, 0, 0], gear, 17));
        assert!(s.disabled(gear));
        assert!(!s.engine_stopped());
    }
    #[test]
    fn separate_impacts_cross_only_their_own_threshold() {
        use Component::*;
        for v in Vehicle::ALL {
            let m = functional_mask(v);
            let [w, h, _] = v.dimensions();
            let gears = (0..v.wheels().max(2)).map(|i| Gear(i as u8));
            for part in gears.chain([Weapon, Engine, Fuel, Rack, Crew, Loader, Passengers]) {
                let total = m.voxels(part);
                if total == 0 {
                    continue;
                }
                let threshold = match part {
                    Gear(_) => 75,
                    Weapon | Fuel => 85,
                    Engine | Rack => 70,
                    Crew | Loader | Passengers => 60,
                };
                let mut locations = [None; 64];
                let mut counts = [0_u32; 64];
                // Count actual local cells rather than reusing remaining()'s
                // rounded band lengths as the reference.
                for (index, &cell) in m.cells.iter().enumerate() {
                    if cell != Some(part) {
                        continue;
                    }
                    let band = (m.ordinal[index] * 64 / total) as usize;
                    let i = index as u32;
                    locations[band] = Some([i % w, i / w % h, i / w / h]);
                    counts[band] += 1;
                }
                let mut s = Systems::for_vehicle(v);
                let mut left = total;
                let mut hits = 0;
                for (cell, count) in locations.into_iter().zip(counts) {
                    let Some(p) = cell else {
                        continue;
                    };
                    assert!(!s.disabled(part));
                    assert_eq!(s.strike(v, p, 1), Some(part));
                    hits += 1;
                    left -= count;
                    assert_eq!(s.remaining(m, part), left);
                    let after = s;
                    assert_eq!(s.strike(v, p, 1), None);
                    assert_eq!(s, after);
                    if left * 100 < threshold * total {
                        break;
                    }
                    assert!(!s.disabled(part));
                }
                assert!(hits > 1);
                assert!(s.disabled(part), "{v:?} {part:?}");
                assert_eq!(s.disabled.count_ones(), 1);
            }
        }
    }
}
