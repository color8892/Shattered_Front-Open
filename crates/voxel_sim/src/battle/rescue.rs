//! Engineering response only clears archived rubble. Moving slabs, solid
//! foundations, abandoned hulls and vehicle damage remain authoritative.
use super::{RED_TANK, Snapshot, TANK};
use crate::{
    destruction::Demolition,
    movement::{Motion, indoor},
    raycast::{Grid, Ray, Scene, Trace},
};
use glam::DVec3;
use voxel_shared::TICK_HZ;

const WORK: u16 = 5 * TICK_HZ as u16;

fn approach(grid: &impl Grid, worker: [f64; 3], hull: [f64; 3]) -> bool {
    let origin = DVec3::from(worker) + DVec3::Y * 8.;
    let delta = DVec3::from(hull) - DVec3::from(worker);
    if delta.length_squared() > 64. * 64. {
        return false;
    }
    Scene::new(grid, &[]).is_ok_and(|s| {
        s.trace(Ray {
            origin: origin.to_array(),
            direction: delta.to_array(),
            max_distance: delta.length(),
        })
        .is_none_or(|h| {
            // The first obstruction may be the rubble being cleared.
            grid.material(h.voxel) > 1 && in_hull(h.voxel, hull.map(|v| v as u32))
        })
    })
}

fn in_hull([x, y, z]: [u32; 3], [a, b, c]: [u32; 3]) -> bool {
    x.abs_diff(a) <= 14 && z.abs_diff(c) <= 28 && y >= b && y - b < 20
}

fn work(counter: &mut u16, eligible: bool) -> bool {
    *counter = if eligible { *counter + 1 } else { 0 };
    if *counter == WORK {
        *counter = 0;
        true
    } else {
        false
    }
}

pub(super) fn advance(s: &mut Snapshot, d: &mut Demolition) -> Result<usize, &'static str> {
    let mut removed = 0;
    for (team, id) in [TANK, RED_TANK].into_iter().enumerate() {
        let tank = &s.units[id];
        let hull = tank.body.position;
        let center = hull.map(|v| v as u32);
        let ready = !tank.destroyed
            && !tank.crew
            && tank.body.motion != Motion::Moving
            && s.logistics.sides[team].engineer.is_some_and(|i| {
                let e = &s.units[i];
                e.body.enabled
                    && !e.destroyed
                    && !e.aid.busy()
                    && !e.reaction.prone()
                    && e.body.motion != Motion::Moving
                    && e.target.is_none()
                    && e.aim.is_none()
                    && d.rubble_near(center)
                    && indoor::buried(d.storage(), tank.body)
                    && approach(d.storage(), e.body.position, hull)
            });
        if work(&mut s.rescue[team], ready) {
            removed += d.excavate(center)?;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Wall(u32);
    impl Grid for Wall {
        fn material(&self, p: [u32; 3]) -> u8 {
            if p[0] == self.0 { 46 } else { 0 }
        }
    }
    #[test]
    fn excavation_requires_clear_access_and_uninterrupted_work() {
        let worker = [48., 64., 128.];
        let hull = [100., 64., 128.];
        assert!(approach(&Wall(96), worker, hull));
        assert!(!approach(&Wall(72), worker, hull));
        assert!(!approach(&Wall(96), [35., 64., 128.], hull));
        let mut n = 0;
        for _ in 1..WORK {
            assert!(!work(&mut n, true));
        }
        assert!(!work(&mut n, false));
        assert_eq!(n, 0);
        for _ in 1..WORK {
            assert!(!work(&mut n, true));
        }
        assert!(work(&mut n, true));
        assert_eq!(n, 0);
    }
}
