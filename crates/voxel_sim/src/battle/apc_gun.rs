//! Paris APC support fire. These short-range hitscan shots never occupy a roster
//! slot or impersonate a tank. All timers and dispersion use simulation ticks.
use super::{COUNT, Snapshot, aid, fog::Smoke, intersect, logistics::Network};
use crate::{
    destruction::{sample, store::Destructible},
    detection::Sight,
    raycast::{Ray, Scene, Trace},
};
use glam::DVec3;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Gun {
    pub rounds: u16,
    pub flash: u8,
    /// Last bearing in world XZ, relative to the vehicle centre.
    pub aim: [i16; 2],
    pub impact: [u32; 3],
    delay: u8,
}
impl Default for Gun {
    fn default() -> Self {
        Self {
            rounds: 120,
            flash: 0,
            aim: [0; 2],
            impact: [0; 3],
            delay: 0,
        }
    }
}
impl Gun {
    fn ready(&mut self, enabled: bool) -> bool {
        self.flash = self.flash.saturating_sub(1);
        self.delay = self.delay.saturating_sub(1);
        if !enabled {
            self.flash = 0;
        }
        enabled && self.rounds > 0 && self.delay == 0
    }
    fn discharge(&mut self, origin: DVec3, end: DVec3) {
        let delta = end - origin;
        self.aim = [delta.x.round() as i16, delta.z.round() as i16];
        self.impact = end.to_array().map(|v| v as u32);
        self.flash = 3;
        self.rounds -= 1;
        self.delay = if self.rounds.is_multiple_of(3) { 36 } else { 6 };
    }
}

// Conservative bound for support vehicles, including the opposite APC.
fn blocked_by_vehicle(nets: &[Network; 2], team: usize, ray: Ray) -> bool {
    let start = DVec3::from(ray.origin);
    let dir = DVec3::from(ray.direction);
    for (side, n) in nets.iter().enumerate() {
        for (k, v) in [n.truck, n.carrier, n.apc].into_iter().enumerate() {
            if !v.active || (k == 2 && team == side) {
                continue;
            }
            let center = DVec3::from(v.point.map(f64::from)) + DVec3::Y * 9.;
            let t = (center - start).dot(dir).clamp(0., ray.max_distance);
            let offset = start + t * dir - center;
            let radius = if k == 2 { 27. } else { 20. };
            if offset.y.abs() <= 11. && offset.x * offset.x + offset.z * offset.z <= radius * radius
            {
                return true;
            }
        }
    }
    false
}

fn clear(scene: &impl Trace, smoke: &Smoke, ray: Ray) -> bool {
    let end = DVec3::from(ray.origin) + DVec3::from(ray.direction) * ray.max_distance;
    !smoke.blocks(
        ray.origin.map(|v| v as i32),
        end.to_array().map(|v| v as i32),
    ) && scene.trace(ray).is_none()
}

fn engage(
    s: &mut Snapshot,
    scene: &impl Trace,
    team: usize,
    confirmed: impl Fn(usize) -> bool,
    smoke: &Smoke,
) {
    let n = &mut s.logistics.sides[team];
    let enabled = n.apc.active && n.passengers.iter().all(Option::is_none);
    if !n.gun.ready(enabled) {
        return;
    }
    // Rescan at 5 Hz while idle. A wall in front of the nearest candidate
    // must not suppress all later, visible candidates.
    n.gun.delay = 6;
    let point = n.apc.point;
    let origin = DVec3::from(point.map(f64::from)) + DVec3::Y * 17.;
    let mut candidates = [(0., 0usize); COUNT];
    let mut len = 0;
    for (id, u) in s.units.iter().enumerate() {
        if u.team as usize == team
            || !confirmed(id)
            || u.destroyed
            || u.embarked
            || u.tank()
            || !u.body.enabled
            || u.aid.down()
            || s.logistics.sides[1 - team].aboard(id)
        {
            continue;
        }
        let distance = origin.distance_squared(DVec3::from(u.centre()));
        if (1024.0..=409600.0).contains(&distance) {
            candidates[len] = (distance, id);
            len += 1;
        }
    }
    candidates[..len].sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let seed = sample(s.elapsed_ticks, point);
    for &(d2, id) in candidates[..len].iter().take(6) {
        let centre = DVec3::from(s.units[id].centre());
        let direct = Ray {
            origin: origin.to_array(),
            direction: ((centre - origin) / d2.sqrt()).to_array(),
            max_distance: d2.sqrt(),
        };
        if !clear(scene, smoke, direct) {
            continue;
        }
        let jitter = |shift: u32| (((seed >> shift) & 255) as f64 - 127.5) * d2.sqrt() / 24000.;
        let end = centre + DVec3::new(jitter(0), jitter(8), jitter(16));
        let delta = end - origin;
        let ray = Ray {
            origin: direct.origin,
            direction: delta.normalize().to_array(),
            max_distance: delta.length(),
        };
        if !clear(scene, smoke, ray)
            || blocked_by_vehicle(&s.logistics.sides, team, ray)
            || s.units.iter().enumerate().any(|(j, u)| {
                j != id
                    && !u.destroyed
                    && !u.embarked
                    && !s.logistics.sides[u.team as usize].aboard(j)
                    && intersect(*u, ray).is_some()
            })
        {
            continue;
        }
        let contact = intersect(s.units[id], ray);
        let impact = contact.map_or(end, |(t, _)| origin + DVec3::from(ray.direction) * t);
        s.logistics.sides[team].gun.discharge(origin, impact);
        s.fired += 1;
        if contact.is_some() {
            s.hits += 1;
            aid::hit(&mut s.units[id], impact.to_array());
        }
        break;
    }
}
pub(super) fn step(s: &mut Snapshot, world: &Destructible, sight: &Sight, smoke: &Smoke) {
    if !s
        .logistics
        .sides
        .iter()
        .any(|n| n.apc.active || n.gun.flash > 0)
    {
        return;
    }
    let Ok(scene) = Scene::new(world, &[]) else {
        return;
    };
    for team in 0..2 {
        engage(s, &scene, team, |id| sight.indirect(team as u8, id), smoke);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raycast::Grid;
    #[test]
    fn confirmed_clear_contacts_only() {
        use crate::{
            battle::{Battle, RED},
            destruction::Demolition,
            map::{Map, bricks::BrickMap},
            vox_loader,
        };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = std::sync::Arc::new(vox_loader::load_set(&root, &[]).unwrap());
        let map = Map::new(&assets, 1).unwrap();
        let d = Demolition::new(
            &map,
            BrickMap::build_near(&map, [4000, 4000], 400).unwrap(),
            128,
            assets.clone(),
            123,
        )
        .unwrap();
        let mut s = Battle::rehearsal(&map, &d, assets).snapshot();
        let scene = Scene::new(&Wall(false), &[]).unwrap();
        let smoke = Smoke::default();
        let n = &mut s.logistics.sides[0];
        n.apc.active = true;
        n.apc.point = [50, 65, 55];
        s.units[RED].body.position = [150., 65., 55.];
        let probe = |mut state: Snapshot, confirmed: bool| {
            engage(&mut state, &scene, 0, |id| confirmed && id == RED, &smoke);
            state.logistics.sides[0].gun.rounds
        };
        assert_eq!(probe(s, true), 119);
        assert_eq!(probe(s, false), 120);
        let mut friendly = s;
        friendly.units[0].body.position = [110., 65., 55.];
        assert_eq!(probe(friendly, true), 120);
        let mut loaded = s;
        loaded.logistics.sides[0].passengers[0] = Some(0);
        assert_eq!(probe(loaded, true), 120);
        s.units[RED].embarked = true;
        assert_eq!(probe(s, true), 120);
    }
    struct Wall(bool);
    impl Grid for Wall {
        fn material(&self, [x, _, _]: [u32; 3]) -> u8 {
            u8::from(self.0 && x == 100)
        }
    }
    #[test]
    fn support_fire_cannot_cross_masonry() {
        let ray = Ray {
            origin: [50., 80., 55.],
            direction: [1., 0., 0.],
            max_distance: 100.,
        };
        for blocked in [true, false] {
            let wall = Wall(blocked);
            let scene = Scene::new(&wall, &[]).unwrap();
            assert_eq!(clear(&scene, &Smoke::default(), ray), !blocked);
        }
    }
    #[test]
    fn medical_lockout_and_exhaustion() {
        let mut g = Gun::default();
        assert!(!g.ready(false));
        assert!(g.ready(true));
        g.rounds = 1;
        g.discharge(DVec3::ZERO, DVec3::X * 70.);
        assert_eq!(g.aim, [70, 0]);
        for _ in 0..90 {
            assert!(!g.ready(true));
        }
        assert_eq!(g.flash, 0);
    }
}
