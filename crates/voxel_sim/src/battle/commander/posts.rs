//! Red support siting. No blue unit, player camera or hidden terrain in the scoring inputs.
use super::{Battle, Demolition, RED, Role, Unit, mobile};
use crate::{
    map::{HEIGHT, SIDE},
    raycast::Grid,
};

type Pos = [u32; 3];

fn demand(active: [bool; 3], wounded: bool, broken: bool) -> Option<u8> {
    let order = if wounded {
        [1, 0, 2]
    } else if broken {
        [2, 0, 1]
    } else {
        [0, 1, 2]
    };
    order.into_iter().find(|&k| !active[k as usize])
}

fn exposed([x, y, z]: Pos, visible: impl Fn(Pos) -> bool) -> bool {
    // The footprint is 16x16 and sight cells are 32x32, hence four corners cover every cell.
    (8..SIDE - 8).contains(&x)
        && (8..SIDE - 8).contains(&z)
        && y > 0
        && y + 12 < HEIGHT
        && [x - 8, x + 7]
            .into_iter()
            .all(|a| [z - 8, z + 7].into_iter().all(|b| visible([a, y, b])))
}

fn flat([x, y, z]: Pos, world: &impl Grid) -> bool {
    (x - 8..x + 8).all(|a| {
        (z - 8..z + 8).all(|b| {
            world.material([a, y - 1, b]) != 0
                && (y..y + 12).all(|h| world.material([a, h, b]) == 0)
        })
    })
}

fn distance([x, _, z]: Pos, [a, _, b]: Pos) -> u32 {
    x.abs_diff(a).pow(2) + z.abs_diff(b).pow(2)
}
fn pos(u: &Unit) -> Pos {
    u.body.position.map(|v| v as u32)
}

fn site(
    origin: Pos,
    engineer: bool,
    phase: usize,
    mut allowed: impl FnMut(Pos) -> bool,
) -> Option<Pos> {
    // East is behind red's line. Never obstruct the central tank axis when a shoulder is free.
    let [x, y, z] = origin;
    let dirs = [(1, 1), (1, -1), (1, 0), (0, 1), (0, -1)];
    for radius in [48, 32, 64] {
        if !engineer && radius == 64 {
            break;
        }
        for i in 0..dirs.len() {
            let (dx, dz) = dirs[(phase + i) % dirs.len()];
            if !engineer && radius == 48 && dx != 0 && dz != 0 {
                continue;
            }
            let Some(a) = x.checked_add_signed(radius * dx) else {
                continue;
            };
            let Some(b) = z.checked_add_signed(radius * dz) else {
                continue;
            };
            let p = [a, y, b];
            if allowed(p) {
                return Some(p);
            }
        }
    }
    None
}

impl Battle {
    pub(super) fn red_post(&mut self, damage: &Demolition) {
        let now = self.state.elapsed_ticks;
        let n = &self.state.logistics.sides[1];
        let report = &mut self.commander.report;
        let active = n.sites.map(|s| s.active);
        report.posts = report
            .posts
            .max(active.into_iter().filter(|b| *b).count() as u32);
        if now < 2 || !(now - 2).is_multiple_of(self.state.difficulty.strategy()) {
            return;
        }
        let own = &self.state.units[RED..];
        let tank = &own[super::super::TANK];
        let broken = !tank.destroyed && !tank.crew && (tank.engine || tank.tracks != 0);
        let Some(kind) = demand(
            active,
            own.iter().any(|u| !u.destroyed && u.aid.down()),
            broken,
        ) else {
            return;
        };
        let phase = (report.post_orders % 5) as usize;
        let fog = self.fog(1);
        let mut probes = 0;
        let spot = own
            .iter()
            .enumerate()
            .filter(|(_, u)| {
                u.role == Role::Rifle && mobile(u) && !u.reaction.prone() && u.body.enabled
            })
            .min_by_key(|(i, _)| (n.engineer != Some(RED + *i), *i))
            .and_then(|(i, u)| {
                site(pos(u), n.engineer == Some(RED + i), phase, |p| {
                    if probes >= 4 || !exposed(p, |q| fog.visible(q)) {
                        return false;
                    }
                    if own.iter().any(|v| {
                        !v.destroyed
                            && distance(pos(v), p) <= if v.tank() { 50 * 50 } else { 18 * 18 }
                    }) || n
                        .sites
                        .iter()
                        .chain([&n.truck, &n.carrier, &n.apc])
                        .any(|v| v.active && distance(v.point, p) < 32 * 32)
                        || (kind == 2 && broken && distance(pos(tank), p) > 78 * 78)
                    {
                        return false;
                    }
                    probes += 1;
                    flat(p, damage.storage())
                })
            });
        if let Some(point) = spot
            && self.state.logistics.sides[1].queue_post(kind, point)
        {
            self.commander.report.post_orders += 1;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_unobserved_corner_or_out_of_bounds_probes() {
        assert!(!exposed([32, 65, 32], |[x, _, z]| x < 32 || z < 32));
        assert!(exposed([32, 65, 32], |_| true));
        assert!(!exposed([7, 65, 32], |_| panic!()));
        assert!(!exposed([32, 65, SIDE - 8], |_| panic!()));
    }
    #[test]
    fn prioritize_care_and_repair_without_replacing_existing_sites() {
        assert_eq!(demand([false; 3], false, false), Some(0));
        assert_eq!(demand([false; 3], true, true), Some(1));
        assert_eq!(demand([false; 3], false, true), Some(2));
        assert_eq!(demand([false, true, true], true, true), Some(0));
        assert_eq!(demand([true; 3], true, true), None);
    }
    #[test]
    fn stay_within_builder_radius_and_retry_other_visible_shoulder() {
        let p = [4000, 65, 4000];
        assert_eq!(site(p, true, 0, |q| q[2] < 4000), Some([4048, 65, 3952]));
        assert_eq!(site(p, true, 1, |_| true), Some([4048, 65, 3952]));
        assert_eq!(
            site(p, false, 0, |q| {
                assert!(distance(p, q) <= 64 * 64);
                false
            }),
            None
        );
    }
}
