//! Combined-arms exercise. Prices refer to individual roster slots.
use super::{Battle, RED, objectives::Objectives};

#[derive(
    Debug, Clone, Copy, Default, Hash, Eq, PartialEq, serde::Serialize, serde::Deserialize,
)]
pub enum Role {
    #[default]
    Rifle,
    AntiTank,
    Scout,
    Tank,
}
impl Role {
    pub fn price(self, id: usize) -> u32 {
        match self {
            Self::Rifle => 10,
            Self::AntiTank => 23 + u32::from(id % RED == 3),
            Self::Scout => 30,
            Self::Tank => 400,
        }
    }

    fn slot(id: usize) -> Self {
        match id % RED {
            0..=2 => Self::Rifle,
            3..=5 => Self::AntiTank,
            6..=7 => Self::Scout,
            super::TANK => Self::Tank,
            _ => Self::Rifle,
        }
    }
    pub(super) fn round(self, armored: bool) -> u16 {
        match (self, armored) {
            (Self::Tank, true) => 5,
            (Self::Tank, false) => 7,
            (Self::Scout, _) => 3,
            (Self::AntiTank, true) => 8,
            _ => 1,
        }
    }
    pub(super) fn delay(ammo: u16) -> u16 {
        match ammo {
            5 | 7 => 300,
            8 => 180,
            3 => 90,
            _ => 45,
        }
    }
}
/// One launcher per three active AT members. The original gunner
/// has priority, followed by allies in stable roster order.
pub(super) fn launcher(units: &[super::Unit], id: usize) -> bool {
    let u = &units[id];
    if u.role != Role::AntiTank || u.destroyed || u.aid.down() {
        return false;
    }
    let rank = |i: usize| (i % RED != 3, i);
    units
        .iter()
        .enumerate()
        .filter(|(i, v)| {
            v.team == u.team
                && v.role == Role::AntiTank
                && !v.destroyed
                && !v.aid.down()
                && rank(*i) < rank(id)
        })
        .count()
        .is_multiple_of(3)
}
impl Battle {
    /// Symmetric starts along the training map's east-west road.
    pub fn approach(mut self, world: &crate::destruction::store::Destructible) -> Self {
        self = self.combined_arms(false);
        for (id, u) in self.state.units.iter_mut().enumerate() {
            let side = if u.team == 0 { -1. } else { 1. };
            let index = id % RED;
            let x = 4000.
                + side
                    * (1600.
                        + if u.tank() {
                            48.
                        } else {
                            (index % 2) as f64 * 12.
                        });
            let z = if u.tank() {
                4000.
            } else {
                4000. + (if index < 4 { -1. } else { 1. }) * (24. + (index % 4) as f64 * 10.)
            };
            u.body.position = [x, crate::movement::ground(world, x, z), z];
        }
        self.reset_fog();
        self
    }
    /// Use on a staged exercise before the first order. Last wave starts
    /// with both reserves exhausted and otherwise uses the same combat rules.
    pub fn combined_arms(mut self, last_wave: bool) -> Self {
        self.combined = true;
        self.state.objectives = if last_wave {
            Objectives::final_wave()
        } else {
            Objectives::combined()
        };
        for (id, u) in self.state.units.iter_mut().enumerate() {
            u.role = Role::slot(id);
            self.state.logistics.rounds[id] = super::logistics::capacity(u.role);
            self.state.groups[id] = (id / RED * RED
                + match id % RED {
                    0..=2 => 0,
                    3..=5 => 3,
                    6..=7 => 6,
                    super::TANK => super::TANK,
                    k => k / 4 * 4,
                }) as u8;
        }
        self
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn symmetric_prices_and_weapons() {
        for start in [0, RED] {
            assert_eq!(
                (start..start + RED)
                    .map(|i| Role::slot(i).price(i))
                    .sum::<u32>(),
                560 + (super::super::TANK as u32 - 8) * 10
            );
        }
        assert_eq!(Role::Scout.round(false), 3);
        assert_eq!(Role::AntiTank.round(true), 8);
        assert_eq!(Role::AntiTank.round(false), 1);
    }
}
