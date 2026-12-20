//! M4-07. Resolve competing pickups and short-range strikes in stable slot order.
use super::{Battle, Snapshot, Unit, aid, logistics, roster::Role};
use crate::raycast::{Grid, Ray, Scene, Trace};
use glam::DVec3;

const SEARCH: u8 = 90;
const REACH: f64 = 16.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmmoStage {
    Normal,
    Conserve,
    Scavenge,
    Exhausted,
}

fn stage(role: Role, rounds: u16, empty_ticks: u8) -> AmmoStage {
    if role == Role::Tank || u32::from(rounds) * 10 > u32::from(logistics::capacity(role)) * 3 {
        AmmoStage::Normal
    } else if rounds != 0 {
        AmmoStage::Conserve
    } else if empty_ticks < SEARCH {
        AmmoStage::Scavenge
    } else {
        AmmoStage::Exhausted
    }
}

impl Snapshot {
    /// Vehicle stores have their own warning system.
    pub fn ammo_stage(&self, i: usize) -> AmmoStage {
        stage(
            self.units[i].role,
            self.logistics.rounds[i],
            self.empty_ticks[i],
        )
    }
}

pub(super) fn reachable(grid: &impl Grid, from: [f64; 3], to: [f64; 3]) -> Option<f64> {
    let delta = DVec3::from(to) - DVec3::from(from);
    let d2 = delta.length_squared();
    if d2 > REACH * REACH {
        return None;
    }
    if d2 > 0.
        && Scene::new(grid, &[])
            .ok()?
            .trace(Ray {
                origin: from,
                direction: delta.to_array(),
                max_distance: delta.length(),
            })
            .is_some()
    {
        return None;
    }
    Some(d2)
}

fn strike(attacker: &mut Unit, victim: &mut Unit) {
    let [x, _, z] = attacker.body.position;
    let p = victim.centre();
    attacker.yaw = libm::atan2(p[0] - x, p[2] - z);
    attacker.cooldown = 31;
    aid::hit(victim, p);
}

impl Battle {
    pub(super) fn close_combat(&mut self, grid: &impl Grid) {
        let s = &mut self.state;
        for i in 0..super::TANK {
            let u = s.units[i];
            if u.destroyed
                || u.embarked
                || u.aid.busy()
                || !u.body.enabled
                || s.bayonets & (1 << i) == 0
                || u.cooldown > 0
            {
                continue;
            }
            let victim = s
                .units
                .iter()
                .enumerate()
                .skip(super::RED)
                .filter(|(j, v)| {
                    !v.destroyed
                        && !v.embarked
                        && !v.tank()
                        && !v.aid.down()
                        && self.sight.direct(i, *j)
                })
                .filter_map(|(j, v)| reachable(grid, u.centre(), v.centre()).map(|d| (j, d)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((j, _)) = victim {
                let (blue, red) = s.units.split_at_mut(super::RED);
                strike(&mut blue[i], &mut red[j - super::RED]);
                s.stabs = s.stabs.saturating_add(1);
            }
        }
    }

    pub(super) fn forage(&mut self, grid: &impl Grid) {
        let s = &mut self.state;
        for (i, u) in s.units.iter().enumerate() {
            let age = &mut s.empty_ticks[i];
            let rounds = &mut s.logistics.rounds[i];
            if u.destroyed
                || u.embarked
                || u.tank()
                || u.aid.busy()
                || !u.body.enabled
                || *rounds > 0
            {
                *age = 0;
                continue;
            }
            *age = age.saturating_add(1);
            // Keep checking after warning, with retries staggered across the roster.
            if (*age == 1 || s.elapsed_ticks % 15 == i as u64 % 15)
                && let Some(ammo) = self.remains.take_ammo(u.role, u.centre(), grid)
            {
                *rounds = ammo;
                *age = 0;
                s.pickups = s.pickups.saturating_add(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Order;
    use super::*;
    use crate::movement::{Body, Mobility};
    #[test]
    fn thresholds_and_authority() {
        for (n, t, expected) in [
            (37, 0, AmmoStage::Normal),
            (36, 0, AmmoStage::Conserve),
            (1, 0, AmmoStage::Conserve),
            (0, 89, AmmoStage::Scavenge),
            (0, 90, AmmoStage::Exhausted),
            (120, 200, AmmoStage::Normal),
        ] {
            assert_eq!(stage(Role::Rifle, n, t), expected);
        }
        for mask in [0, 1 << crate::battle::TANK, 1 << crate::battle::RED] {
            assert!(!Order::Bayonet { mask }.valid());
        }
        let order = Order::Bayonet { mask: 255 };
        assert!(order.valid());
        assert_eq!(
            ron::de::from_str::<Order>(&ron::ser::to_string(&order).unwrap()).unwrap(),
            order
        );
    }
    #[test]
    fn thrust_wounds_without_pair_state() {
        let mut a = Unit {
            role: Role::Rifle,
            aid: Default::default(),
            team: 0,
            reaction: Default::default(),
            body: Body::new(Mobility::Infantry, [64., 65., 64.]),
            yaw: 0.,
            turret_yaw: 0.,
            cooldown: 0,
            flash: 0,
            systems: Default::default(),
            embarked: false,
            destroyed: false,
            engine: false,
            tracks: 0,
            crew: false,
            target: None,
            aim: None,
        };
        let mut b = a;
        b.team = 1;
        b.body.position[0] += 8.;
        strike(&mut a, &mut b);
        assert!(b.aid.down() && !b.destroyed);
        assert!(a.cooldown > 0 && a.target.is_none());
    }
}
