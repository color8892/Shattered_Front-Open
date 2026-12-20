//! Parked supply vehicles and field caches share the static voxel grid.
use super::{Blast, Demolition, Edit, sample};
use crate::{
    map::{AIR, Map},
    movement::ground,
    raycast::Grid,
};
#[derive(Debug, Clone, Copy, Hash)]
pub struct Cache {
    origin: [u32; 3],
    size: [u32; 3],
    pub cargo_kg: u16,
}
impl Cache {
    fn contains(&self, p: [u32; 3]) -> bool {
        (0..3).all(|i| p[i].wrapping_sub(self.origin[i]) < self.size[i])
    }
    pub(super) fn strike(&mut self, p: [u32; 3], tick: u64) -> Option<Blast> {
        if self.cargo_kg == 0 || !self.contains(p) {
            return None;
        }
        let yield_g = u32::from(std::mem::take(&mut self.cargo_kg)) * 2;
        Some(Blast {
            center: p.map(|v| f64::from(v) + 0.5),
            incoming: [0., -1., 0.],
            normal: [0., 1., 0.],
            yield_g,
            seed: sample(tick, p),
        })
    }
}
impl Demolition {
    /// Scenario setup. Cargo mass is expressed in kg, 1..=4000.
    pub fn place_cache(
        &mut self,
        origin: [u32; 3],
        truck: bool,
        cargo_kg: u16,
    ) -> Result<(), &'static str> {
        if !(1..=4000).contains(&cargo_kg) || self.caches.len() >= 16 {
            return Err("invalid cache or cache limit");
        }
        let size = if truck { [20, 24, 56] } else { [12, 12, 12] };
        let bounds = self.storage.dimensions().map_err(|_| "cache grid")?;
        if (0..3).any(|i| origin[i] > bounds[i].saturating_sub(size[i])) {
            return Err("cache bounds");
        }
        let mut edits = Vec::new();
        for z in 0..size[2] {
            for y in 0..size[1] {
                for x in 0..size[0] {
                    if truck
                        && ((y < 5
                            && ((4..16).contains(&x)
                                || ![6, 27, 47].iter().any(|&a| z.abs_diff(a) < 5)))
                            || (y >= 19 && z >= 40))
                    {
                        continue;
                    }
                    let voxel = [origin[0] + x, origin[1] + y, origin[2] + z];
                    if self.storage.material(voxel) != AIR {
                        return Err("cache overlaps solid");
                    }
                    edits.push(Edit {
                        voxel,
                        before: AIR,
                        after: if truck && (y < 5 || z >= 40) { 90 } else { 134 },
                    });
                }
            }
        }
        self.storage.debris(&edits)?;
        let mut cargo_origin = origin;
        let cargo_size = if truck {
            cargo_origin[1] += 5;
            [20, 19, 40]
        } else {
            size
        };
        self.caches.push(Cache {
            origin: cargo_origin,
            size: cargo_size,
            cargo_kg,
        });
        Ok(())
    }
    pub fn caches(&self) -> &[Cache] {
        &self.caches
    }
}
/// A small initial blast cuts the depot, then the depot reaches the truck.
pub fn verify_depot(_map: &Map, damage: &mut Demolition, tick: u64) -> Result<u64, String> {
    let mut y = 0;
    for x in 3994..4027 {
        for z in 3994..4050 {
            y = y.max(ground(damage.storage(), f64::from(x), f64::from(z)) as u32);
        }
    }
    damage.place_cache([3994, y, 3994], false, 4000)?;
    damage.place_cache([4007, y, 3994], true, 2000)?;
    let seed = Blast {
        center: [3999.5, f64::from(y) + 7., 3999.5],
        incoming: [0., -1., 0.],
        normal: [0., 1., 0.],
        yield_g: 125,
        seed: tick,
    };
    let out = damage.commit_battle(tick, &[], &[], std::iter::once(seed))?;
    if out.applied != 3
        || out.exhausted
        || damage.secondary.len() != 3
        || damage.secondary[1].yield_g != 8000
        || damage.secondary[2].yield_g != 4000
        || out.removed == 0
    {
        return Err(format!(
            "cache chain failed {} {} {}",
            out.applied, out.removed, out.exhausted
        ));
    }
    Ok(damage.storage.state_hash())
}
