//! Fixed-slot field drill. Only read-only route searches run on workers.
use super::{
    Battle, Demolition, Order, RED,
    reserve::{self, Call, Kind},
};
use crate::{movement::Motion, navigation::Route};
use rayon::prelude::*;
use std::hash::{Hash, Hasher};
use voxel_shared::TICK_HZ;

// Keep the lane even if the current terrain has no route to it.
struct March {
    lane: f64,
    route: Option<Route>,
}

pub(super) struct Support {
    pub enabled: bool,
    pending: [Option<Call>; 32],
    inbound: [Option<March>; RED],
}
impl Default for Support {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            pending: Default::default(),
            inbound: std::array::from_fn(|_| Default::default()),
        }
    }
}
impl Support {
    pub fn queue(&mut self, kind: Kind) {
        self.enqueue(Call::Legacy(kind));
    }
    pub fn enqueue(&mut self, kind: Call) {
        if self.enabled
            && (matches!(kind, Call::Recruit(_)) || !self.pending.contains(&Some(kind)))
            && let Some(slot) = self.pending.iter_mut().find(|s| s.is_none())
        {
            *slot = Some(kind);
        }
    }
    pub fn hash(&self, h: &mut impl Hasher) {
        (self.enabled, self.pending).hash(h);
        for r in &self.inbound {
            r.as_ref()
                .map(|m| (m.lane.to_bits(), m.route.as_ref().map(Route::state_hash)))
                .hash(h);
        }
    }
}

impl Battle {
    pub(super) fn replace(
        &mut self,
        damage: &mut Demolition,
        team: u8,
        kind: Kind,
    ) -> reserve::Receipt {
        self.purchase(damage, team, Call::Legacy(kind))
    }
    fn purchase(&mut self, damage: &mut Demolition, team: u8, call: Call) -> reserve::Receipt {
        let s = &mut self.state;
        let receipt = if let Call::Refill(mask) = call
            && team == 0
            && let Some(receipt) = reserve::front(s, &self.maneuver.nav, damage.storage(), mask)
        {
            receipt
        } else {
            reserve::execute(
                &mut s.groups,
                &mut s.units,
                &mut s.objectives,
                &self.maneuver.nav,
                damage.storage(),
                team,
                call,
            )
        };
        if matches!(call, Call::Merge(_)) {
            return receipt;
        }
        let mut bits = receipt.mask;
        while bits != 0 {
            let id = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            s.logistics.rounds[id] = super::logistics::capacity(s.units[id].role);
            self.fog.replenish(id);
            self.sight.forget(id);
            s.intel[id] = Default::default();
            for u in &mut s.units {
                u.reaction.forget(id);
                if u.target == Some(id) {
                    u.cease();
                }
            }
            if s.units[id].tank() {
                damage.clear_vehicle_marks(team);
            }
            if team == 0 {
                self.maneuver.cancel(id);
            } else {
                if self.combined {
                    continue;
                }
                self.support.inbound[id - RED] = Some(March {
                    lane: s.units[id].body.position[2],
                    route: None,
                });
            }
        }
        receipt
    }
    pub(super) fn reinforce(&mut self, damage: &mut Demolition) {
        if !self.support.enabled {
            return;
        }
        let mut batch = reserve::Receipt::default();
        for call in std::mem::take(&mut self.support.pending)
            .into_iter()
            .flatten()
        {
            let result = self.purchase(damage, 0, call);
            let mask = result.mask;
            // Only combine purchases from this tick. Failure cannot obscure a debit.
            if batch.mask == 0 {
                batch = result;
            } else {
                batch.mask |= mask;
                batch.cost += result.cost;
            }
            self.state.receipt = batch;
            if matches!(call, Call::Merge(_) | Call::Refill(_)) {
                continue;
            }
            for id in 0..RED {
                if mask & (1 << id) != 0 {
                    let u = self.state.units[id];
                    let at = [if u.tank() { 3800. } else { 3870. }, u.body.position[2]];
                    self.issue(Order::Move { mask: 1 << id, at });
                }
            }
        }
        if self.combined {
            self.command_red(damage);
            return;
        }
        // Scripted resupply only. No privileged knowledge of player positions.
        if self.state.elapsed_ticks.is_multiple_of(150) {
            self.replace(damage, 1, Kind::Tank);
            self.replace(damage, 1, Kind::Rifle);
        }
        // Resupply ticks are also whole seconds. Replan at most once per second
        // per inbound unit, on the map's shared workers and only when needed.
        if self.state.elapsed_ticks.is_multiple_of(u64::from(TICK_HZ))
            && self.support.inbound.iter().any(Option::is_some)
        {
            let nav = &self.maneuver.nav;
            let units = &self.state.units[RED..];
            self.pool.install(|| {
                self.support
                    .inbound
                    .par_iter_mut()
                    .zip(units.par_iter())
                    .for_each(|(slot, u)| {
                        let Some(m) = slot else { return };
                        if u.destroyed || u.engine || u.tracks == 3 {
                            return;
                        }
                        let [x, _, z] = u.body.position;
                        let blocked = u.body.motion == Motion::Blocked;
                        if let Some(route) = &m.route
                            && ([x, z] == route.destination()
                                || (!blocked && route.version() == nav.version()))
                        {
                            return;
                        }
                        let target = if u.tank() { 4200. } else { 4130. };
                        let step = if u.tank() { 72. } else { 16. };
                        let offsets = if blocked {
                            [-step, step, 0.]
                        } else {
                            [0., -step, step]
                        };
                        let destination = offsets
                            .into_iter()
                            .map(|dz| [target, m.lane + dz])
                            .find(|&p| nav.reachable([x, z], p, u.body.mobility));
                        m.route = destination.and_then(|p| nav.route([x, z], p, u.body.mobility));
                    })
            });
        }
        for (slot, u) in self
            .support
            .inbound
            .iter_mut()
            .zip(&mut self.state.units[RED..])
        {
            let Some(march) = slot else { continue };
            let [x, _, z] = u.body.position;
            if u.destroyed || u.engine || u.tracks == 3 {
                *slot = None;
                continue;
            }
            let Some(route) = &mut march.route else {
                u.body.stop();
                continue;
            };
            if [x, z] == route.destination() {
                *slot = None;
                continue;
            }
            if u.body.motion == Motion::Blocked {
                route.bypass(&self.maneuver.nav, [x, z], u.body.mobility);
            }
            u.body.order(route.waypoint([x, z]));
        }
    }
}
