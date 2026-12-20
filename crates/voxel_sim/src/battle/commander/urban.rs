//! Reserve distinct navigation cell centres before dispatching parallel route jobs.
use super::super::objectives::RADIUS;
use super::{CENTRES, Navigation};
use crate::movement::Mobility;

#[derive(Default)]
pub(super) struct Slots {
    taken: u128,
}

impl Slots {
    pub(super) fn reserve(
        &mut self,
        nav: &Navigation,
        from: [f64; 2],
        site: usize,
        preferred: [f64; 2],
        pressure: [u8; 2],
        blocked: Option<[f64; 2]>,
    ) -> Option<([f64; 2], bool)> {
        self.choose(CENTRES[site].map(f64::from), preferred, pressure, |p| {
            if Some(p) == blocked || !nav.reachable(from, p, Mobility::Infantry) {
                return None;
            }
            // Red advances toward -X. A rise facing west protects the approach.
            nav.sample(p).map(|cell| cell.cover[2] >= 5)
        })
    }

    fn choose(
        &mut self,
        [x, z]: [f64; 2],
        preferred: [f64; 2],
        pressure: [u8; 2],
        mut cover: impl FnMut([f64; 2]) -> Option<bool>,
    ) -> Option<([f64; 2], bool)> {
        // Five soldiers per deployment row. Alternate rows across the flag.
        let lane = if (self.taken.count_ones() / 5).is_multiple_of(2) {
            -16
        } else {
            16
        };
        let radius = (RADIUS * RADIUS) as i32;
        let mut best = None;
        let mut score = i32::MAX;
        // 4-voxel navigation cells, two cells of spacing, no heap or world scan.
        for id in 0i32..100 {
            let bit = 1u128 << id;
            let dx = 8 * (id % 10) - 38;
            let dz = 8 * (id / 10) - 38;
            if self.taken & bit != 0 || dx * dx + dz * dz > radius {
                continue;
            }
            let p = [x + f64::from(dx), z + f64::from(dz)];
            let Some(protected) = cover(p) else { continue };
            let danger = pressure[usize::from(dz > 0)];
            let approach = (dx - (preferred[0] - x) as i32).abs()
                + (dz - (preferred[1] - z) as i32).abs()
                + (dz - lane).abs();
            let cost = approach + 8 * i32::from(danger.min(6))
                - if protected {
                    if pressure == [0, 0] { 16 } else { 64 }
                } else {
                    0
                };
            if cost < score {
                score = cost;
                best = Some((bit, p, protected));
            }
        }
        let (bit, p, protected) = best?;
        self.taken |= bit;
        Some((p, protected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifty_spaced_destinations_inside_capture_radius() {
        let mut slots = Slots::default();
        let mut positions = Vec::new();
        for _ in 0..50 {
            let (p, _) = slots
                .choose([0.; 2], [4., 0.], [0; 2], |_| Some(false))
                .unwrap();
            assert!(p[0] * p[0] + p[1] * p[1] <= f64::from(RADIUS * RADIUS));
            assert!(
                positions
                    .iter()
                    .all(|q: &[f64; 2]| (q[0] - p[0]).abs().max((q[1] - p[1]).abs()) >= 8.)
            );
            positions.push(p);
        }
        assert!(positions[0][1] < 0. && positions[5][1] > 0.);
    }

    #[test]
    fn exposed_approach_avoids_contacts_and_skips_disconnected_cover() {
        let pick = |pressure, cover| {
            Slots::default()
                .choose([0.; 2], [0.; 2], pressure, |p| {
                    (p[0] > 0.).then_some(cover && p[1] < 0.)
                })
                .unwrap()
        };
        assert!(pick([6, 0], false).0[1] > 0.);
        assert!(pick([0, 6], false).0[1] < 0.);
        let (p, covered) = pick([6, 0], true);
        assert!(covered && p[0] > 0. && p[1] < 0.);
        assert!(
            Slots::default()
                .choose([0.; 2], [0.; 2], [0; 2], |_| None)
                .is_none()
        );
    }
}
