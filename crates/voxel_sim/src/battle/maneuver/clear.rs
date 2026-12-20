//! A clear order assigns one scout to the east annex; the others use the
//! ordinary window search. Only the damage phase can change the terrain.
use super::*;
use crate::{map::AIR, raycast::Grid};
type Cell = [u32; 3];
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum Phase {
    Enter,
    Hall,
    Door,
    East,
    Pane(Cell),
    Done,
    Cover,
}

fn send(j: &mut Job, p: Cell, phase: Phase) {
    j.clear = Some(phase);
    j.local = Some(Local::new(p.map(f64::from)));
    j.destination = Some([p[0].into(), p[2].into()]);
    j.stationed = false;
    j.wait = 8;
}
fn door_blocked(world: &impl Grid, [x, y, z]: Cell) -> bool {
    (z - 5..z + 5).any(|b| (y..y + 20).any(|h| world.material([x, h, b]) == 68))
}
// Test the walking surface and the entire standing footprint, avoiding the
// wardrobes at the ends of the annex. Inset panes are one cell in from the edge.
fn pane(world: &impl Grid, [x, y, z, w]: [u32; 4]) -> Option<(Cell, Cell)> {
    let a = x + w - 7;
    let mut best = None;
    for b in z + 16..z + w - 16 {
        let Some(wall) = [x + w - 2, x + w - 1]
            .into_iter()
            .find(|&t| world.material([t, y + 11, b]) == 74)
        else {
            continue;
        };
        let distance = b.abs_diff(z + w / 2);
        if best.is_some_and(|(d, _)| d <= distance) {
            continue;
        }
        if (a - 3..=a + 3).all(|i| {
            (b - 3..=b + 3).all(|k| {
                world.material([i, y - 1, k]) != AIR
                    && (y..y + 14).all(|h| world.material([i, h, k]) == AIR)
            })
        }) {
            best = Some((distance, ([a, y, b], [wall, y + 11, b])));
        }
    }
    best.map(|(_, pair)| pair)
}
fn on_site(pos: [f64; 3], [x, y, z]: Cell) -> bool {
    pos[1] == f64::from(y) && (pos[0] - f64::from(x)).hypot(pos[2] - f64::from(z)) <= 9.
}

impl Maneuver {
    pub(super) fn clear_rooms(&mut self, s: &Snapshot, world: &Destructible) {
        for (i, j) in self.jobs[..TANK].iter_mut().enumerate() {
            let (Some(phase), Some((site @ [x, y, z, w], rank)), Some(local)) =
                (j.clear, j.rally, &j.local)
            else {
                continue;
            };
            let u = &s.units[i];
            if u.destroyed || u.aid.busy() || u.body.position[1] != f64::from(y) || j.wait > 0 {
                continue;
            }
            let door = [x + w - 19, y, z + w / 2];
            match phase {
                Phase::Enter if local.at_exit() || j.stationed => {
                    if rank.unwrap_or(0) == 0 {
                        send(j, [x + (w / 2).max(38), y, z + w / 2], Phase::Hall);
                    } else {
                        j.clear = Some(Phase::Cover);
                        j.sweep = Some(sweep::Sweep::default());
                    }
                }
                Phase::Hall if j.stationed => send(j, [door[0] - 6, y, door[2]], Phase::Door),
                Phase::Door if j.stationed && !door_blocked(world, door) => {
                    send(j, [door[0] + 8, y, door[2]], Phase::East);
                }
                Phase::East if j.stationed => {
                    if let Some((foot, target)) = pane(world, site) {
                        send(j, foot, Phase::Pane(target));
                    } else {
                        j.clear = Some(Phase::Done);
                    }
                }
                Phase::Pane(p) if j.stationed && world.material(p) != 74 => {
                    j.clear = Some(Phase::Done)
                }
                _ => {}
            }
        }
    }
    /// At most one request per tick. Never punch through another wall or
    /// remove a structural panel when a pane has already been replaced.
    pub(in crate::battle) fn breach(
        &self,
        s: &Snapshot,
        world: &Destructible,
    ) -> Option<(Cell, u8)> {
        self.jobs[..TANK].iter().enumerate().find_map(|(i, j)| {
            let u = &s.units[i];
            if !j.stationed || j.wait != 0 || u.destroyed || u.aid.busy() {
                return None;
            }
            let ([x, y, z, w], _) = j.rally?;
            let door = [x + w - 19, y, z + w / 2];
            match j.clear? {
                Phase::Door if on_site(u.body.position, door) && door_blocked(world, door) => {
                    Some((door, 68))
                }
                Phase::Pane(p)
                    if on_site(u.body.position, [p[0], y, p[2]])
                        && world.material(p) == 74
                        && (u.body.position[0] as u32..p[0])
                            .all(|a| world.material([a, p[1], p[2]]) == AIR) =>
                {
                    Some((p, 74))
                }
                _ => None,
            }
        })
    }
    pub(in crate::battle) fn close_watch(
        &self,
        s: &mut Snapshot,
        direct: impl Fn(usize, usize) -> bool,
    ) {
        for (i, j) in self.jobs[..TANK].iter().enumerate() {
            let Some(phase) = j.clear else { continue };
            let u = &s.units[i];
            if u.destroyed || u.aid.busy() || u.aim.is_some() || u.target.is_some() {
                continue;
            }
            let [x, y, z] = u.body.position;
            let threat = s
                .units
                .iter()
                .enumerate()
                .filter_map(|(k, v)| {
                    if v.team == u.team || v.destroyed || v.aid.down() || !s.visible(k) {
                        return None;
                    }
                    let [a, b, c] = v.body.position;
                    let dist = (x - a).powi(2) + (z - c).powi(2);
                    ((b - y).abs() < 16. && dist <= 64. * 64. && direct(i, k))
                        .then_some((dist as u32, k))
                })
                .min();
            if let Some((_, k)) = threat {
                let [a, _, b] = s.units[k].body.position;
                s.units[i].yaw = libm::atan2(a - x, b - z);
            } else if phase != Phase::Cover && u.body.motion != Motion::Moving {
                s.units[i].yaw = match phase {
                    Phase::East => std::f64::consts::PI,
                    Phase::Hall => 0.,
                    _ => std::f64::consts::FRAC_PI_2,
                };
            }
        }
    }
    pub(super) fn clear_status(&self, status: &mut SquadStatus) {
        status.clearing = 0;
        status.cleared = 0;
        for (i, j) in self.jobs[..TANK].iter().enumerate() {
            match j.clear {
                Some(Phase::Done) if j.stationed => status.cleared |= 1 << i,
                None | Some(Phase::Cover) => {}
                _ => status.clearing |= 1 << i,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clear_occupied_annex() {
        use crate::{battle::Battle, destruction::Demolition, map::bricks::BrickMap, vox_loader};
        use voxel_shared::protocol::TickCommand;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let a = std::sync::Arc::new(vox_loader::load_set(&root, &[]).unwrap());
        let mut m = Map::new(&a, 8).unwrap();
        m.place_secured(3882, 3880, 128, 2, 2).unwrap();
        let mut d = Demolition::new(
            &m,
            BrickMap::build_near(&m, [4000, 4000], 400).unwrap(),
            128,
            a.clone(),
            123,
        )
        .unwrap();
        d.enable_structures(&m, false);
        let mut b = Battle::rehearsal(&m, &d, a);
        let order = [TickCommand {
            tick: 1,
            cmd: Order::Indoor {
                mask: 1,
                point: [3946., 97., 3992.],
            },
        }];
        let door = [3991, 97, 3944];
        assert!(door_blocked(d.storage(), door));
        let (_, glass) = pane(d.storage(), [3882, 97, 3880, 128]).unwrap();
        assert_eq!(d.storage().material(glass), 74);
        for tick in 1..=1080 {
            b.step_fixed_30hz(tick, if tick == 1 { &order } else { &[] }, &mut d)
                .unwrap();
            let s = b.snapshot();
            if tick == 1 {
                assert_eq!(s.squad.clearing, 1);
            }
            if s.squad.cleared == 1 {
                assert_eq!(s.squad.clearing, 0);
                assert!(!door_blocked(d.storage(), door));
                assert_eq!(d.storage().material(glass), AIR);
                let [x, y, _] = s.units[0].body.position;
                assert!(x > 3991. && y == 97.);
                return;
            }
        }
        panic!("annex not cleared {:?}", b.snapshot().squad);
    }
}
