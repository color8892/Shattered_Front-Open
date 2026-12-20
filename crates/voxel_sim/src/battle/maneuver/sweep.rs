//! Room-by-room observation is a movement order. It never grants visibility,
//! overrides fire discipline, or bypasses the normal firing solution.
use super::*;
use crate::{map::AIR, raycast::Grid};
type Cell = [u32; 3];

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
struct Post {
    foot: Cell,
    wall: Cell,
    west: bool,
}
impl Post {
    fn aperture(self, world: &impl Grid) -> Option<bool> {
        let [a, y, b] = self.wall;
        if world.material([a, y + 4, b]) == AIR {
            return None;
        }
        let mut glass = false;
        for offset in 0..3 {
            for depth in 0..2 {
                let p = if self.west {
                    [a + depth, y + 11, b + offset - 1]
                } else {
                    [a + offset - 1, y + 11, b - depth]
                };
                match world.material(p) {
                    AIR => {}
                    74 => glass = true,
                    _ => return None,
                }
            }
        }
        Some(glass)
    }
    fn usable(self, world: &impl Grid) -> bool {
        let [a, y, b] = self.foot;
        world.material([a, y - 1, b]) != AIR
            && (0..14).all(|k| world.material([a, y + k, b]) == AIR)
    }
}

#[derive(Clone, Copy, Default, Hash)]
pub(super) struct Sweep {
    last_floor: Option<u32>,
    // Track completed observations separately from reaching the rally.
    settled: bool,
    post: Option<Post>,
}
fn contact(s: &Snapshot, id: usize) -> Option<Point> {
    let [x, y, z] = s.units[id].body.position;
    s.units
        .iter()
        .enumerate()
        .filter(|(k, v)| {
            v.team != s.units[id].team && s.visible(*k) && !v.destroyed && !v.aid.down()
        })
        .min_by_key(|(k, v)| {
            let [a, b, c] = v.body.position;
            // Same-storey infantry first, then range and stable ID.
            (
                (b - y).abs() >= 16.,
                v.tank(),
                ((a - x).powi(2) + (c - z).powi(2)) as u64,
                *k,
            )
        })
        .map(|(_, v)| xz(v))
}

fn choose(
    world: &impl Grid,
    site: [u32; 4],
    from: Point,
    threat: Option<Point>,
    occupied: &[Option<Post>; TANK],
) -> Option<Post> {
    let [x, y, z, w] = site;
    let mut best = None;
    // Only the west and south walls have unobstructed approaches in all recipes.
    for west in [false, true] {
        for i in (if west { 20 } else { 16 })..w - if west { 16 } else { 23 } {
            if west && (14..49).contains(&i) {
                continue;
            }
            let p = if west {
                Post {
                    foot: [x + 6, y, z + i],
                    wall: [x, y, z + i],
                    west,
                }
            } else {
                Post {
                    foot: [x + i, y, z + w - 7],
                    wall: [x + i, y, z + w - 1],
                    west,
                }
            };
            let Some(glass) = p.aperture(world) else {
                continue;
            };
            let [a, _, b] = p.foot;
            let d = [f64::from(a) - from[0], f64::from(b) - from[1]];
            if d[0].abs() > 119.
                || d[1].abs() > 119.
                || occupied.iter().flatten().any(|q| {
                    q.foot[1] == y && q.foot[0].abs_diff(a) < 7 && q.foot[2].abs_diff(b) < 7
                })
                || !p.usable(world)
            {
                continue;
            }
            let exposed = threat.is_some_and(|[tx, tz]| {
                if west {
                    tx < f64::from(x)
                } else {
                    tz >= f64::from(z + w)
                }
            });
            // Reserve from the far end so the next unit never has to pass
            // an already occupied post on the same wall.
            let cost = (
                !exposed,
                glass,
                west,
                std::cmp::Reverse(i),
                (d[0].powi(2) + d[1].powi(2)) as u32,
            );
            if best.is_none_or(|(prev, _)| cost < prev) {
                best = Some((cost, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

impl Maneuver {
    pub(super) fn sweep(&mut self, s: &Snapshot, world: &Destructible) {
        if !self.jobs.iter().any(|j| j.sweep.is_some()) {
            return;
        }
        let mut occupied = std::array::from_fn(|i| self.jobs[i].sweep?.post);
        for (i, j) in self.jobs[..TANK].iter_mut().enumerate() {
            let (Some(scan), Some((site @ [x, y, z, _], _)), Some(local)) =
                (&mut j.sweep, j.rally, &j.local)
            else {
                continue;
            };
            let u = &s.units[i];
            if u.destroyed || u.aid.busy() {
                continue;
            }
            let [a, b, c] = u.body.position.map(|v| v as u32);
            if j.wait == 0
                && !scan.settled
                && b.abs_diff(y).is_multiple_of(32)
                && (x + 17..=x + 31).contains(&a)
                && (z + 47..=z + 51).contains(&c)
                && scan.last_floor != Some(b)
            {
                scan.last_floor = Some(b);
                j.wait = 10;
            }
            if scan.settled {
                // Lose cover after a breach, or abandon an inaccessible post.
                if scan.post.is_some_and(|p| {
                    local.trapped
                        || local.limited
                        || !p.usable(world)
                        || p.aperture(world).is_none()
                }) {
                    scan.post = None;
                    occupied[i] = None;
                    j.stationed = false;
                    let [px, _, pz] = u.body.position;
                    j.destination = Some([px, pz]);
                    j.local = Some(Local::new(u.body.position));
                }
                continue;
            }
            // Branch at the landing before the squad crowds a single aisle.
            if !(local.at_exit() || j.stationed) || b != y {
                continue;
            }
            scan.settled = true;
            let post = choose(world, site, xz(u), contact(s, i), &occupied);
            if let Some(p) = post {
                scan.post = post;
                occupied[i] = post;
                let [a, _, b] = p.foot.map(f64::from);
                j.destination = Some([a, b]);
                j.local = Some(Local::new(p.foot.map(f64::from)));
                j.stationed = false;
            }
        }
    }
    pub(super) fn observe(&self, s: &mut Snapshot) {
        for (i, j) in self.jobs[..TANK].iter().enumerate() {
            let Some(scan) = j.sweep else { continue };
            let u = &s.units[i];
            if u.destroyed
                || u.aid.busy()
                || u.body.motion == Motion::Moving
                || u.target.is_some()
                || u.aim.is_some()
            {
                continue;
            }
            let [x, z] = xz(u);
            let yaw = if let Some([tx, tz]) = contact(s, i) {
                libm::atan2(tx - x, tz - z)
            } else if let Some(p) = scan.post {
                if p.west {
                    -std::f64::consts::FRAC_PI_2
                } else {
                    0.
                }
            } else {
                // Alternating sectors on opposite sides of the landing.
                let side = if i % 2 == 0 { 1. } else { -1. };
                if j.wait > 5 { side * 0.8 } else { side * 2.3 }
            };
            s.units[i].yaw = yaw;
        }
    }
    pub(super) fn search_status(&self, s: &mut SquadStatus) {
        s.searching = 0;
        s.posted = 0;
        for (i, j) in self.jobs[..TANK].iter().enumerate() {
            let Some(scan) = j.sweep else { continue };
            if !j.stationed || !scan.settled {
                s.searching |= 1 << i;
            } else if scan.post.is_some() {
                s.posted |= 1 << i;
                s.covered |= 1 << i;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_apertures() {
        struct Wall(bool);
        impl Grid for Wall {
            fn material(&self, [x, y, z]: Cell) -> u8 {
                if y == 64 || (self.0 && y == 69 && (x == 100 || z == 227)) {
                    46
                } else {
                    AIR
                }
            }
        }
        let site = [100, 65, 100, 128];
        let mut used = [None; TANK];
        let get = |used: &[Option<Post>; TANK]| {
            choose(&Wall(true), site, [166., 153.], Some([4., 156.]), used).unwrap()
        };
        let p = get(&used);
        assert!(p.west);
        used[0] = Some(p);
        let q = get(&used);
        assert!(q.west && q.foot[2].abs_diff(p.foot[2]) >= 7);
        assert_eq!(choose(&Wall(false), site, [166., 153.], None, &used), None);
    }
    #[test]
    fn search_to_post() {
        use crate::{battle::Battle, destruction::Demolition, map::bricks::BrickMap, vox_loader};
        use voxel_shared::protocol::TickCommand;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let a = std::sync::Arc::new(vox_loader::load_set(&root, &[]).unwrap());
        let mut m = Map::new(&a, 8).unwrap();
        m.place_floors(3882, 3880, 128, 6).unwrap();
        let mut d = Demolition::new(
            &m,
            BrickMap::build_near(&m, [4000, 4000], 400).unwrap(),
            128,
            a.clone(),
            123,
        )
        .unwrap();
        let mut b = Battle::rehearsal(&m, &d, a);
        let order = [TickCommand {
            tick: 1,
            cmd: Order::Indoor {
                mask: 1,
                point: [3946., 97., 3993.],
            },
        }];
        for tick in 1..=950 {
            b.step_fixed_30hz(tick, if tick == 1 { &order } else { &[] }, &mut d)
                .unwrap();
            let s = b.snapshot();
            if tick == 1 {
                assert_eq!(s.squad.searching, 1)
            }
            if s.squad.posted == 1 {
                let [x, y, z] = s.units[0].body.position;
                assert_eq!(y, 97.);
                assert!((z - 4001.).abs() <= 1. || (x - 3888.).abs() <= 1.);
                assert_eq!(s.squad.searching, 0);
                return;
            }
        }
        panic!("missed observation post: {:?}", b.snapshot().squad);
    }
}
