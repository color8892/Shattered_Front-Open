//! Exposure and the standalone timber-stack exercise. All coordinates are world cells.
use super::{Battle, Demolition, aid};
use crate::{destruction::Edit, movement};

impl Demolition {
    /// Install only after begin_tick, so every newly allocated page is published.
    pub fn timber_exercise(&mut self) -> Result<(), &'static str> {
        let y = movement::ground(self.storage(), 4000., 4000.) as u32;
        let mut edits = Vec::new();
        // Cross-stacked, air gaps between timbers. The end faces frame the ignition site.
        for layer in 0..5 {
            for x in 3986..4014 {
                for z in 3993..4007 {
                    if (if layer % 2 == 0 { z - 3993 } else { x - 3986 }) % 4 == 3 {
                        continue;
                    }
                    for h in 0..2 {
                        edits.push(Edit {
                            voxel: [x, y + layer * 2 + h, z],
                            before: 0,
                            after: 60,
                        });
                    }
                }
            }
        }
        self.install_post(&edits)?;
        for x in 3998..4002 {
            if !self.ignite([x, y + 9, 4006]) {
                return Err("timber ignition failed");
            }
        }
        Ok(())
    }
}

fn touches([x, y, z]: [u32; 3], pos: [f64; 3]) -> bool {
    let [a, b, c] = pos.map(|v| v as u32);
    y.saturating_add(1) >= b && y <= b + 12 && a.abs_diff(x).pow(2) + c.abs_diff(z).pow(2) <= 9
}

impl Battle {
    pub(super) fn heat(&mut self, damage: &Demolition) {
        let t = self.state.elapsed_ticks;
        if t % 6 != 1 {
            return;
        }
        let mut exposed = [false; super::COUNT];
        for point in damage.fires() {
            self.fog.smoke.rise(point, &self.maneuver.nav);
            if t % 30 == 1 {
                for (flag, u) in exposed.iter_mut().zip(&self.state.units) {
                    *flag |= !u.destroyed && !u.tank() && touches(point, u.body.position);
                }
            }
        }
        for (i, (u, hot)) in self.state.units.iter_mut().zip(exposed).enumerate() {
            if hot
                && !self
                    .state
                    .logistics
                    .sides
                    .iter()
                    .any(|side| side.patient == Some(i))
            {
                let [x, y, z] = u.body.position;
                aid::hit(u, [x, y + 1., z]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contact_excludes_roof_and_adjacent_lane() {
        let p = [40., 64., 90.];
        assert!(touches([43, 67, 90], p));
        assert!(!touches([43, 67, 91], p));
        assert!(!touches([40, 78, 90], p));
        assert!(!touches([40, 50, 90], p));
    }
}
