//! M2-08. A two-sided field exercise on the existing training map.
//! The display consumes a copy of Snapshot and never mutates the simulation.
pub mod aid;
pub mod commander;
pub mod damage;
pub mod engagement;
pub mod fog;
mod heat;
mod melee;
pub use melee::AmmoStage;
pub mod apc_gun;
pub mod logistics;
pub mod objectives;
pub mod ragdoll;
pub mod remains;
pub mod rescue;
pub mod reserve;
pub mod roster;
pub mod save;
pub mod specialists;
mod support;
use crate::detection::{Detection, Intel, Sight};
use engagement::{Reaction, Stance};
mod maneuver;
use crate::{
    ballistics::{ImpactBatch, ImpactEvent},
    battlefield::tank_parts,
    destruction::{Demolition, Outcome, store::Destructible},
    flight::{FlightPool, contact_energy_j},
    map::{HEIGHT, Map, SIDE},
    movement::{self, Body, Mobility},
    raycast::{Hit, Part, Ray, Scene, Trace},
    vox_loader::AssetSet,
};
use glam::DVec3;
use maneuver::Maneuver;
pub use maneuver::SquadStatus;
use rayon::ThreadPool;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};
use voxel_shared::protocol::TickCommand;

/// Stable slots per side: infantry followed by one vehicle.
pub const TANK: usize = if cfg!(feature = "paris50") { 50 } else { 8 };
pub const RED: usize = TANK + 1;
pub const COUNT: usize = 2 * RED;
/// One apartment landing can receive at most one eight-person section per order.
pub const STAIR_GROUP_LIMIT: usize = 8;
pub const FOOT: u128 = (1 << TANK) - 1;
const RED_TANK: usize = COUNT - 1;
const _: () = assert!(COUNT <= 128);
const MAX_FLIGHT: usize = 64;
const LIMIT: u128 = (1 << RED) - 1;
pub use commander::Difficulty;
/// Commands from the local side. XZ destinations and XYZ impact points are in cells.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Order {
    Ride {
        mask: u128,
        at: [f64; 2],
    },
    Difficulty {
        level: Difficulty,
    },
    Bayonet {
        mask: u128,
    },
    Dispatch {
        mask: u128,
    },
    ToggleSupply,
    Build {
        kind: u8,
        point: [f64; 3],
    },
    /// Release the training deployment hold once, retaining queued unit orders.
    Begin,
    Pause,
    ToggleEvac,
    ToggleLimit,
    Recruit {
        role: roster::Role,
    },
    Refill {
        mask: u128,
    },
    Merge {
        mask: u128,
    },
    Reinforce {
        kind: reserve::Kind,
    },
    Stance {
        mask: u128,
        stance: Stance,
    },
    Move {
        mask: u128,
        at: [f64; 2],
    },
    /// Press location and world XZ direction from the right-button drag.
    Guard {
        mask: u128,
        at: [f64; 2],
        facing: [f64; 2],
    },
    /// Player-authorised move to the nearest reachable cover. Infantry only.
    Evacuate {
        mask: u128,
    },
    Withdraw {
        mask: u128,
    },
    Attack {
        mask: u128,
        target: usize,
    },
    Smoke {
        mask: u128,
        point: [f64; 3],
    },
    Indoor {
        mask: u128,
        point: [f64; 3],
    },
    Escape {
        mask: u128,
    },
    Ground {
        mask: u128,
        point: [f64; 3],
    },
    Stop {
        mask: u128,
    },
}
impl Order {
    fn mask(self) -> u128 {
        match self {
            Self::Difficulty { .. }
            | Self::Begin
            | Self::Pause
            | Self::ToggleEvac
            | Self::ToggleLimit
            | Self::Build { .. }
            | Self::ToggleSupply
            | Self::Recruit { .. }
            | Self::Reinforce { .. } => 0,
            Self::Bayonet { mask }
            | Self::Ride { mask, .. }
            | Self::Dispatch { mask }
            | Self::Merge { mask }
            | Self::Refill { mask }
            | Self::Attack { mask, .. }
            | Self::Smoke { mask, .. }
            | Self::Indoor { mask, .. }
            | Self::Escape { mask }
            | Self::Ground { mask, .. }
            | Self::Move { mask, .. }
            | Self::Guard { mask, .. }
            | Self::Evacuate { mask }
            | Self::Withdraw { mask }
            | Self::Stance { mask, .. }
            | Self::Stop { mask } => mask,
        }
    }
    fn valid(self) -> bool {
        let inside = |v: f64| (0.0..f64::from(SIDE)).contains(&v);
        if let Self::Ride { mask, at } = self {
            return mask & !FOOT == 0 && mask.count_ones() <= 4 && at.into_iter().all(inside);
        }
        if let Self::Build {
            kind,
            point: [x, y, z],
        } = self
        {
            return kind < 3 && inside(x) && inside(z) && (0.0..f64::from(HEIGHT)).contains(&y);
        }
        if matches!(self, Self::ToggleSupply | Self::Difficulty { .. }) {
            return true;
        }
        if matches!(
            self,
            Self::Begin
                | Self::ToggleLimit
                | Self::ToggleEvac
                | Self::Pause
                | Self::Recruit { .. }
                | Self::Reinforce { .. }
        ) {
            return true;
        }
        self.mask() != 0
            && self.mask() & !LIMIT == 0
            && match self {
                Self::Attack { target, .. } => (RED..COUNT).contains(&target),
                Self::Smoke {
                    point: [x, y, z],
                    mask,
                }
                | Self::Indoor {
                    point: [x, y, z],
                    mask,
                } => {
                    mask & !FOOT == 0
                        && inside(x)
                        && inside(z)
                        && (0.0..=f64::from(HEIGHT)).contains(&y)
                }
                Self::Escape { .. }
                | Self::Dispatch { .. }
                | Self::Build { .. }
                | Self::Difficulty { .. }
                | Self::ToggleSupply => true,
                Self::Ground {
                    point: [x, y, z], ..
                } => inside(x) && inside(z) && (0.0..=f64::from(HEIGHT)).contains(&y),
                Self::Move { at, .. } | Self::Ride { at, .. } => at.into_iter().all(inside),
                Self::Guard {
                    at,
                    facing: [x, z],
                    mask,
                } => {
                    at.into_iter().all(inside)
                        && mask & FOOT != 0
                        && (1e-12..=1e12).contains(&(x * x + z * z))
                }
                Self::Bayonet { mask }
                | Self::Refill { mask }
                | Self::Merge { mask }
                | Self::Evacuate { mask }
                | Self::Withdraw { mask } => mask & !FOOT == 0,
                Self::Begin
                | Self::Pause
                | Self::ToggleLimit
                | Self::ToggleEvac
                | Self::Recruit { .. }
                | Self::Reinforce { .. }
                | Self::Stance { .. }
                | Self::Stop { .. } => true,
            }
    }
}

/// A disabled engine prevents movement, a disabled crew prevents firing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub embarked: bool,
    pub team: u8,
    pub reaction: Reaction,
    pub role: roster::Role,
    pub aid: aid::Aid,
    pub body: Body,
    pub yaw: f64,
    pub turret_yaw: f64,
    pub cooldown: u16,
    pub flash: u8,
    pub systems: damage::Systems,
    pub destroyed: bool,
    pub engine: bool,
    pub tracks: u8,
    pub crew: bool,
    pub target: Option<usize>,
    pub aim: Option<[f64; 3]>,
}
impl Unit {
    fn spawn(index: usize, world: &Destructible) -> Self {
        Self::deploy(index, world, false)
    }
    fn deploy(index: usize, world: &Destructible, paris: bool) -> Self {
        let enemy = index >= RED;
        let k = index % RED;
        let armor = k == TANK;
        let dx = if armor {
            96.
        } else {
            47. + (k % 2) as f64 * 13.
        };
        let dx = if !paris && !armor && k >= 8 {
            145. + ((k - 8) % 6) as f64 * 10.
        } else if paris && !armor && TANK > 8 {
            140. + (k % 5) as f64 * 10.
        } else {
            dx
        };
        let dx = dx
            + if paris && (TANK == 8 || armor) {
                220.
            } else {
                0.
            };
        let x = 4000. + if enemy { dx } else { -dx };
        let z = if armor {
            4000.
        } else {
            if !paris && k >= 8 {
                4021. + ((k - 8) / 6) as f64 * 9.
            } else if paris && TANK > 8 {
                3770. + (k / 5) as f64 * 8.
            } else {
                4021. + (k / 2) as f64 * 9.
            }
        };
        let y = movement::ground(world, x, z);
        Self {
            team: u8::from(enemy),
            reaction: Reaction::default(),
            role: if armor {
                roster::Role::Tank
            } else {
                roster::Role::Rifle
            },
            aid: aid::Aid::default(),
            body: Body::new(
                if armor {
                    Mobility::Tank
                } else {
                    Mobility::Infantry
                },
                [x, y, z],
            ),
            yaw: if enemy {
                -std::f64::consts::FRAC_PI_2
            } else {
                std::f64::consts::FRAC_PI_2
            },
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
        }
    }
    fn tank(self) -> bool {
        self.body.mobility == Mobility::Tank
    }
    fn cease(&mut self) {
        self.reaction.clear_lock();
        self.target = None;
        self.aim = None;
    }
    fn halt(&mut self) {
        self.body.stop();
        self.cease();
    }
    fn centre(self) -> [f64; 3] {
        let [x, y, z] = self.body.position;
        [
            x,
            y + if self.tank() {
                9.
            } else if self.reaction.prone() || self.aid.down() {
                2.
            } else {
                7.
            },
            z,
        ]
    }
}

/// One torso injury per roster slot and tick, even when many neighbouring
/// slab cells cross the same body. Vertical extents are half-open.
fn slab_casualties(units: &mut [Unit], spans: &[[u32; 4]]) {
    if spans.is_empty() {
        return;
    }
    for u in units.iter_mut().filter(|u| !u.destroyed && !u.tank()) {
        let [x, y, z] = u.body.position;
        let height = if u.reaction.prone() || u.aid.down() {
            4.
        } else {
            14.
        };
        if spans.iter().any(|&[a, b, bottom, top]| {
            x + 1.5 > a as f64
                && x - 1.5 < a as f64 + 1.
                && z + 2. > b as f64
                && z - 2. < b as f64 + 1.
                && y + height > bottom as f64
                && y < top as f64 + 1.
        }) {
            aid::hit(u, [x, y + 7., z]);
        }
    }
}

#[test]
fn overlapping_slab_cells_hit_once_and_respect_storeys() {
    let mut units = [Unit {
        role: roster::Role::Rifle,
        aid: Default::default(),
        team: 0,
        reaction: Default::default(),
        body: Body::new(Mobility::Infantry, [10., 65., 10.]),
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
    }; 5];
    units[1].body.position[1] = 97.;
    units[2].body.position[1] = 51.;
    units[3].body.position[0] = 20.;
    units[4].body.mobility = Mobility::Tank;
    slab_casualties(&mut units, &[[10, 10, 65, 96], [9, 9, 65, 96]]);
    assert!(units[0].aid.down() && !units[0].destroyed);
    assert!(units[1..].iter().all(|u| !u.aid.down() && !u.destroyed));
}

/// Short-lived visible flight segment, clipped at the first contact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracer {
    pub from: [f64; 3],
    pub to: [f64; 3],
    pub team: u8,
}
/// Immutable per-tick view of the skirmish.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snapshot {
    pub bayonets: u128,
    pub stabs: u32,
    pub pickups: u32,
    empty_ticks: [u8; COUNT],
    pub ragdolls: [Option<ragdoll::Pose>; COUNT],
    pub difficulty: Difficulty,
    pub logistics: logistics::Logistics,
    pub rescue: [u16; 2],
    pub intel: [Intel; COUNT],
    pub objectives: objectives::Objectives,
    pub tick: u64,
    pub elapsed_ticks: u64,
    pub paused: bool,
    pub auto_evac: bool,
    pub timed: bool,
    pub groups: [u8; COUNT],
    pub receipt: reserve::Receipt,
    pub started: Option<u64>,
    pub units: [Unit; COUNT],
    pub squad: SquadStatus,
    pub fired: u32,
    pub hits: u32,
    pub cuts: u32,
    pub traces: [Option<Tracer>; 32],
}

// Local-space box test for pointer selection and infantry contacts. Exact tank
// shell contacts use the two articulated voxel models, including their gaps.
fn intersect(unit: Unit, ray: Ray) -> Option<(f64, [f64; 3])> {
    let (s, c) = libm::sincos(unit.yaw);
    let rotate = |[x, y, z]: [f64; 3]| [c * x - s * z, y, s * x + c * z];
    let a = rotate((DVec3::from(ray.origin) - DVec3::from(unit.body.position)).to_array());
    let d = rotate(ray.direction);
    let half = if unit.tank() {
        [14., 20., 28.]
    } else if unit.reaction.prone() || unit.aid.down() {
        [1.5, 5., 7.]
    } else {
        [1.5, 14., 2.]
    };
    let mut t = 0.;
    let mut end = ray.max_distance;
    let mut n = [0.; 3];
    for i in 0..3 {
        let lo = if i == 1 { 0. } else { -half[i] };
        if d[i].abs() < 1e-12 {
            if a[i] < lo || a[i] > half[i] {
                return None;
            }
            continue;
        }
        let v = (lo - a[i]) / d[i];
        let w = (half[i] - a[i]) / d[i];
        if v.min(w) > t {
            t = v.min(w);
            n = [0.; 3];
            n[i] = -d[i].signum();
        }
        end = end.min(v.max(w));
        if end < t {
            return None;
        }
    }
    if n == [0.; 3] {
        n = [0., 1., 0.];
    }
    Some((t, [n[0] * c + n[2] * s, n[1], n[2] * c - n[0] * s]))
}
impl Snapshot {
    /// Resolve friendly visibility and team-shared confirmed contacts only.
    pub fn visible(&self, id: usize) -> bool {
        self.units[id].team == 0 || self.intel[id].state == Detection::Confirmed
    }
    /// Nearest live unit under the cursor. Callers also check the terrain depth.
    pub fn pick(&self, ray: Ray) -> Option<(usize, f64)> {
        let ray = ray.normalized()?;
        self.units
            .iter()
            .copied()
            .enumerate()
            .filter(|(i, u)| !u.destroyed && !u.embarked && self.visible(*i))
            .filter_map(|(i, u)| intersect(u, ray).map(|v| (i, v.0)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
    }
}
struct Field<'a> {
    map: Scene<'a, Destructible>,
    units: &'a [Unit; COUNT],
    parts: &'a [Part<'a>; 4],
}
impl Trace for Field<'_> {
    fn trace(&self, ray: Ray) -> Option<Hit> {
        self.trace_from(ray, u32::MAX)
    }
    fn trace_from(&self, ray: Ray, shooter: u32) -> Option<Hit> {
        let mut ray = ray.normalized()?;
        let mut best = self.map.trace(ray);
        if let Some(hit) = best {
            ray.max_distance = hit.distance;
        }
        for (i, u) in self.units.iter().copied().enumerate() {
            if i as u32 == shooter || u.destroyed || u.embarked {
                continue;
            }
            if u.tank() {
                let start = usize::from(u.team) * 2;
                for part in &self.parts[start..start + 2] {
                    if let Some(hit) = part.intersect(ray)
                        && (best.is_none() || hit.distance < ray.max_distance)
                    {
                        ray.max_distance = hit.distance;
                        best = Some(hit);
                    }
                }
            } else if let Some((distance, normal)) = intersect(u, ray)
                && (best.is_none() || distance < ray.max_distance)
            {
                ray.max_distance = distance;
                best = Some(Hit {
                    distance,
                    position: (DVec3::from(ray.origin) + DVec3::from(ray.direction) * distance)
                        .to_array(),
                    normal,
                    voxel: [0; 3],
                    material: 144,
                    shape_id: 10 + i as u32,
                });
            }
        }
        best
    }
}
/// Optional wall-clock samples for benchmark consumers only. Never hashed or used by the simulation.
#[derive(Default, Clone, Copy)]
pub struct VisionCost {
    pub scan_ns: u64,
    pub sight_ns: u64,
    pub publish_ns: u64,
}

/// Single writer of unit, movement and projectile state on the fixed-step lane.
pub struct Battle {
    remains: remains::Field,
    rigs: [Option<ragdoll::Rig>; COUNT],
    profile: Option<VisionCost>,
    fleet: logistics::Fleet,
    fog: fog::Fog,
    sight: Sight,
    support: support::Support,
    commander: commander::Commander,
    combined: bool,
    aid: aid::AidStation,
    scripted: bool,
    state: Snapshot,
    pool: Arc<ThreadPool>,
    assets: Arc<AssetSet>,
    maneuver: Maneuver,
    flight: FlightPool,
    batch: ImpactBatch,
    events: Vec<ImpactEvent>,
    tails: [u8; 32],
    // Ephemeral presentation data. Never part of deterministic state or an agent observation.
    impacts: Vec<([f64; 3], bool)>,
    next_trace: usize,
}
impl Battle {
    /// Committed navigation and 3D occupancy view after the last damage pass.
    pub fn navigation(&self) -> &crate::navigation::Navigation {
        &self.maneuver.nav
    }

    /// The source map and the current damage session share the same worker pool.
    pub fn new(map: &Map, damage: &Demolition, assets: Arc<AssetSet>) -> Self {
        Self::build(map, damage, assets, false)
    }
    fn build(map: &Map, damage: &Demolition, assets: Arc<AssetSet>, scripted: bool) -> Self {
        damage::prepare_masks(&map.shared_pool());
        let mut sight = Sight::new();
        if !scripted {
            sight.prepare(damage.storage(), &map.shared_pool());
        }
        let mut b = Self {
            remains: Default::default(),
            rigs: [None; COUNT],
            profile: None,
            fog: Default::default(),
            fleet: Default::default(),
            sight,
            support: support::Support::default(),
            commander: Default::default(),
            combined: false,
            aid: Default::default(),
            scripted,
            state: Snapshot {
                bayonets: 0,
                stabs: 0,
                pickups: 0,
                empty_ticks: [0; COUNT],
                ragdolls: [None; COUNT],
                difficulty: Difficulty::Normal,
                logistics: Default::default(),
                rescue: [0; 2],
                intel: [Intel::default(); COUNT],
                objectives: objectives::Objectives::training(),
                tick: 0,
                elapsed_ticks: 0,
                paused: false,
                auto_evac: true,
                timed: false,
                groups: std::array::from_fn(|i| (i / RED * RED + (i % RED / 4) * 4) as u8),
                receipt: reserve::Receipt::default(),
                started: Some(0),
                units: std::array::from_fn(|i| Unit::deploy(i, damage.storage(), map.is_paris())),
                squad: SquadStatus::default(),
                fired: 0,
                hits: 0,
                cuts: 0,
                traces: [None; 32],
            },
            pool: map.shared_pool(),
            assets,
            maneuver: Maneuver::new(map, damage.storage()),
            flight: FlightPool::new(MAX_FLIGHT),
            batch: ImpactBatch::new(MAX_FLIGHT),
            events: Vec::with_capacity(MAX_FLIGHT),
            tails: [0; 32],
            impacts: Vec::with_capacity(32),
            next_trace: 0,
        };
        if map.is_paris() {
            b.state.logistics.deploy_paris();
        }
        b.reset_fog();
        b
    }
    pub fn profile_vision(&mut self) {
        self.profile = Some(VisionCost::default());
    }
    pub fn vision_cost(&self) -> Option<VisionCost> {
        self.profile
    }

    fn reset_fog(&mut self) {
        self.fog = Default::default();
        self.fog.scan(
            &self.state.units,
            &self.pool,
            &self.maneuver.nav,
            0,
            self.scripted,
        );
    }
    /// Isolate the older deterministic gun and maneuver drills from autonomous fire.
    pub fn rehearsal(map: &Map, damage: &Demolition, assets: Arc<AssetSet>) -> Self {
        let mut b = Self::build(map, damage, assets, true);
        b.scripted = true;
        b.state.intel = [Intel::confirmed(); COUNT];
        b
    }
    /// Allow pre-battle orders without moving, accumulating capture time or firing.
    pub fn staged(map: &Map, damage: &Demolition, assets: Arc<AssetSet>) -> Self {
        let mut b = Self::new(map, damage, assets);
        b.state.started = None;
        b.state.objectives = objectives::Objectives::reinforced();
        b.support.enabled = true;
        b
    }
    pub fn visible_impacts(&self) -> impl Iterator<Item = ([f64; 3], bool)> + '_ {
        self.impacts
            .iter()
            .copied()
            .filter(|(point, _)| self.fog(0).visible(point.map(|v| v as u32)))
    }
    /// Snapshot for display and replay checks.
    pub fn snapshot(&self) -> Snapshot {
        self.state
    }
    fn issue(&mut self, order: Order) {
        if let Order::Ride { mask, at } = order {
            let n = &self.state.logistics.sides[0];
            let [x, _, z] = n.apc.point.map(f64::from);
            let previous = n.ride.waiting;
            if self.combined
                && order.valid()
                && (mask == 0
                    || self
                        .maneuver
                        .nav
                        .reachable([x, z], at, crate::movement::Mobility::Tank))
                && logistics::ride::issue(&mut self.state, mask, at)
            {
                // Infantry meet the vehicle instead of forcing it through a packed platoon.
                let waiting = self.state.logistics.sides[0].ride.waiting;
                if waiting != 0 {
                    let lead = self.state.units[waiting.trailing_zeros() as usize]
                        .body
                        .position;
                    // Meet on the flank if the line of approach crosses the platoon.
                    let flank = [x, lead[2]];
                    let meet = if (lead[0] - x).abs() < 160.
                        && (lead[2] - z).abs() < 256.
                        && self.maneuver.nav.reachable(
                            [x, z],
                            flank,
                            crate::movement::Mobility::Tank,
                        )
                        && self.maneuver.nav.reachable(
                            [lead[0], lead[2]],
                            flank,
                            crate::movement::Mobility::Infantry,
                        ) {
                        self.state.logistics.sides[0].ride.meet = Some(flank.map(|v| v as u32));
                        flank
                    } else {
                        [x, z]
                    };
                    self.issue(Order::Move {
                        mask: waiting,
                        at: meet,
                    });
                } else if previous != 0 {
                    self.issue(Order::Stop { mask: previous });
                }
            }
            return;
        }
        if self.combined && self.state.logistics.issue(order) {
            return;
        }
        if order == Order::Begin {
            self.state.started.get_or_insert(self.state.tick);
            return;
        }
        match order {
            Order::Evacuate { mask } => {
                if self.combined {
                    aid::evacuate(&mut self.state.units, mask);
                }
                return;
            }
            Order::ToggleEvac => {
                self.state.auto_evac = !self.state.auto_evac;
                return;
            }
            Order::Difficulty { level } => {
                if self.state.started.is_none() {
                    self.state.difficulty = level;
                }
                return;
            }
            Order::ToggleLimit => {
                if self.state.started.is_none() {
                    self.state.timed = !self.state.timed;
                }
                return;
            }
            Order::Pause => {
                if self.state.started.is_some() {
                    self.state.paused = !self.state.paused;
                }
                return;
            }
            Order::Recruit { role } => {
                self.support.enqueue(reserve::Call::Recruit(role));
                return;
            }
            Order::Refill { mask } => {
                self.support.enqueue(reserve::Call::Refill(mask));
                return;
            }
            Order::Merge { mask } => {
                self.support.enqueue(reserve::Call::Merge(mask));
                return;
            }
            Order::Reinforce { kind } => {
                self.support.queue(kind);
                return;
            }
            _ => {}
        }
        let mask = order.mask();
        // Reject oversized replay or remote orders before cancelling current jobs.
        if let Order::Indoor { point, .. } = order
            && mask.count_ones() as usize > STAIR_GROUP_LIMIT
            && self.maneuver.paris_landing(point)
        {
            return;
        }
        if let Order::Smoke { point, .. } = order {
            self.fog.toss(&self.state.units, mask, Some(point));
            return;
        }
        if matches!(order, Order::Withdraw { .. }) && !self.scripted {
            self.fog.toss(&self.state.units, mask, None);
        }
        if let Order::Attack { target, .. } = order
            && !self.state.visible(target)
        {
            return;
        }
        let moving = matches!(
            order,
            Order::Move { .. } | Order::Guard { .. } | Order::Withdraw { .. }
        );
        for (i, u) in self.state.units.iter_mut().enumerate() {
            if mask & (1 << i) == 0 || u.destroyed || u.embarked || u.aid.busy() {
                continue;
            }
            if matches!(order, Order::Bayonet { .. }) {
                u.cease();
                self.state.bayonets ^= 1 << i;
                continue;
            }
            if let Order::Stance { stance, .. } = order {
                u.cease();
                u.reaction.set_stance(stance);
                continue;
            }
            if (moving && (u.engine || u.tracks == 3))
                || (matches!(order, Order::Ground { .. } | Order::Attack { .. })
                    && (u.crew || u.systems.weapon_disabled()))
            {
                continue;
            }
            if matches!(order, Order::Escape { .. })
                && u.tank()
                && (u.crew || self.state.squad.trapped & (1 << i) == 0)
            {
                continue;
            }
            u.halt();
            self.maneuver.cancel(i);
            match order {
                Order::Indoor { point, .. } => {
                    self.maneuver.indoor(i, mask, point, u.body.position)
                }
                Order::Escape { .. } => self.maneuver.escape(i),
                _ => {}
            }
            match order {
                Order::Attack { target, .. } if !u.crew => u.target = Some(target),
                Order::Ground { point, .. } if !u.crew => u.aim = Some(point),
                _ => {}
            }
        }
        if moving {
            self.maneuver.request(order, &mut self.state);
        }
    }
    fn move_units(&mut self, world: &Destructible) -> Result<(), &'static str> {
        for u in &mut self.state.units {
            damage::constrain(u);
        }
        let mut bodies = self.state.units.map(|u| u.body);
        let mut n = 0;
        for u in self.state.units.iter().filter(|u| !u.destroyed) {
            bodies[n] = u.body;
            bodies[n].speed_scale = u.reaction.speed_scale() * u.aid.speed_scale();
            n += 1;
        }
        if n == 0 {
            return Ok(());
        }
        let mut vans = [[0.; 3]; 6];
        let mut count = 0;
        if self.combined {
            for net in &self.state.logistics.sides {
                for site in [net.truck, net.carrier, net.apc] {
                    if site.active {
                        vans[count] = site.point.map(f64::from);
                        count += 1;
                    }
                }
            }
        }
        movement::advance_with_fleet(&self.pool, world, &mut bodies[..n], &vans[..count])?;
        for (u, b) in self
            .state
            .units
            .iter_mut()
            .filter(|u| !u.destroyed)
            .zip(bodies)
        {
            let dx = b.position[0] - u.body.position[0];
            let dz = b.position[2] - u.body.position[2];
            if dx != 0. || dz != 0. {
                if u.tank() {
                    u.systems.stores.fuel = u.systems.stores.fuel.saturating_sub(1);
                }
                u.yaw = libm::atan2(dx, dz);
                u.turret_yaw = 0.;
            }
            u.body = b;
        }
        Ok(())
    }
    fn fire(&mut self) {
        let start = self.state.units;
        for (i, u) in self.state.units.iter_mut().enumerate() {
            u.cooldown = u.cooldown.saturating_sub(1);
            if u.destroyed
                || u.embarked
                || u.crew
                || u.systems.weapon_disabled()
                || u.aid.busy()
                || self.state.bayonets & (1 << i) != 0
                || (!u.tank() && self.state.logistics.rounds[i] == 0)
            {
                u.cease();
                continue;
            }
            let (mut aim, armored) = if let Some(id) = u.target {
                if start[id].destroyed
                    || start[id].embarked
                    || start[id].aid.down()
                    || (!self.scripted && !self.sight.indirect(u.team, id))
                {
                    u.cease();
                    continue;
                }
                if !self.scripted && !self.sight.direct(i, id) {
                    continue;
                }
                (start[id].centre(), start[id].tank())
            } else if let Some(aim) = u.aim {
                (aim, false)
            } else if !self.scripted && self.state.squad.retreating & (1 << i) == 0 {
                let acquired =
                    engagement::automatic(&start, i, |target| self.sight.direct(i, target));
                if !u.reaction.acquire(i, acquired) {
                    continue;
                }
                let Some(id) = acquired else { continue };
                (start[id].centre(), start[id].tank())
            } else {
                continue;
            };
            let [x, y, z] = u.body.position;
            let angle = libm::atan2(aim[0] - x, aim[2] - z);
            let tank = u.tank();
            if tank {
                u.turret_yaw = angle - u.yaw;
            } else {
                u.yaw = angle;
            }
            if u.cooldown != 0 {
                continue;
            }
            let origin = [
                x,
                y + if tank {
                    16.
                } else if u.reaction.prone() {
                    3.5
                } else {
                    10.5
                },
                z,
            ];
            let ammo = u
                .role
                .round(armored && (tank || roster::launcher(&start, i)));
            // Rifle dispersion grows beyond the design's 300 m breakpoint. Keep
            // close-range picking precise, derive distant variation from stable IDs.
            if !tank {
                let range = (DVec3::from(aim) - DVec3::from(origin)).length();
                let suppression = u.reaction.spread(range) + u.aid.spread(range);
                let spread =
                    (range - if ammo == 3 { 4800. } else { 2400. }).max(0.) * 0.004 + suppression;
                let noise = crate::destruction::sample(
                    self.state.elapsed_ticks,
                    [i as u32, self.state.fired, 0],
                );
                aim[1] += suppression * (f64::from((noise >> 32) as u16) / 32767.5 - 1.);
                aim[0] += spread * (f64::from(noise as u16) / 32767.5 - 1.);
                aim[2] += spread * (f64::from((noise >> 16) as u16) / 32767.5 - 1.);
            }
            if self
                .flight
                .launch(i as u32, self.state.fired, ammo, origin, aim)
            {
                if tank {
                    u.systems.stores.ammo -= 1;
                } else {
                    self.state.logistics.rounds[i] -= 1;
                }
                self.state.fired = self.state.fired.wrapping_add(1);
                u.cooldown =
                    roster::Role::delay(ammo) * if u.systems.loader_lost() { 2 } else { 1 };
                let left = self.state.logistics.rounds[i];
                if !tank && left > 0 && left * 10 <= logistics::capacity(u.role) * 3 {
                    u.cooldown *= 2;
                }
                u.flash = 9;
                u.aim = None;
            }
        }
    }
    fn open_partition(
        &self,
        damage: &mut Demolition,
        out: &mut Outcome,
    ) -> Result<(), &'static str> {
        if let Some(request) = self.maneuver.breach(&self.state, damage.storage()) {
            damage.open_partition(request, out)?;
        }
        Ok(())
    }
    /// Consume commands for a single fixed tick. Validate the entire batch before writing.
    pub fn step_fixed_30hz(
        &mut self,
        tick: u64,
        commands: &[TickCommand<Order>],
        damage: &mut Demolition,
    ) -> Result<Outcome, &'static str> {
        if tick <= self.state.tick
            || (self.state.objectives.outcome.is_none()
                && self.state.tick != 0
                && tick - self.state.tick != 1)
            || commands.len() > 32
            || commands.iter().any(|o| o.tick != tick || !o.cmd.valid())
        {
            return Err("invalid battle command or tick");
        }
        self.impacts.clear();
        self.fog.start();
        if !self.scripted && self.state.objectives.outcome.is_some() {
            return damage.idle(tick);
        }
        self.state.tick = tick;
        for cmd in commands {
            self.issue(cmd.cmd);
        }
        if self.state.started.is_none() || self.state.paused {
            if !self.scripted {
                self.sight.sync_terrain(damage.storage());
            }
            return damage.idle(tick);
        }
        self.state.elapsed_ticks += 1;
        for u in &mut self.state.units {
            if u.tank() && !u.destroyed {
                u.systems.stores.advance(false, !u.crew);
                damage::stores::sync(u);
            }
            u.reaction.tick();
            u.flash = u.flash.saturating_sub(1);
        }
        self.reinforce(damage);
        self.remains.roster(&self.state);
        // A replacement can die on its first tick. Drop the old solver before contacts.
        for (rig, unit) in self.rigs.iter_mut().zip(&self.state.units) {
            if !unit.destroyed {
                *rig = None;
            }
        }
        self.maneuver
            .prepare(&mut self.state, &self.pool, damage.storage());
        if self.combined {
            aid::automatic(&mut self.state.units, self.state.auto_evac);
            self.aid.step(
                &mut self.state,
                &self.maneuver.nav,
                &self.pool,
                damage.storage(),
            );
        }
        if self.combined {
            self.fleet.advance(
                &mut self.state,
                &self.maneuver.nav,
                damage.storage(),
                &self.pool,
            );
        }
        self.move_units(damage.storage())?;
        self.maneuver.watch(&mut self.state);
        let start = self.profile.map(|_| std::time::Instant::now());
        self.heat(damage);
        self.fog.scan(
            &self.state.units,
            &self.pool,
            &self.maneuver.nav,
            self.state.elapsed_ticks,
            self.scripted,
        );
        let sample = start.map(|v| v.elapsed().as_nanos() as u64);
        if !self.scripted {
            self.state.intel = self.sight.screened(
                self.state.elapsed_ticks,
                &self.pool,
                damage.storage(),
                &self.state.units,
                &self.fog.smoke,
            );
        }
        if !self.scripted {
            self.maneuver
                .close_watch(&mut self.state, |i, k| self.sight.direct(i, k));
            self.fog.contacts(&self.state.units, &self.sight);
            if self.combined {
                apc_gun::step(
                    &mut self.state,
                    damage.storage(),
                    &self.sight,
                    &self.fog.smoke,
                );
            }
        }
        self.fog.watch(damage);
        if let (Some(p), Some(t), Some(ns)) = (&mut self.profile, start, sample) {
            p.scan_ns = ns;
            p.sight_ns = (t.elapsed().as_nanos() as u64).saturating_sub(ns);
        }
        self.forage(damage.storage());
        self.fire();
        if self.state.bayonets != 0 {
            self.close_combat(damage.storage());
        }
        for (entry, life) in self.state.traces.iter_mut().zip(&mut self.tails) {
            *life = life.saturating_sub(1);
            if *life == 0 {
                *entry = None;
            }
        }
        if self.flight.is_empty() {
            let mut out = damage.commit_battle(
                tick,
                &[],
                &[],
                damage::stores::explosions(&mut self.state.units, tick)
                    .chain(self.state.logistics.blasts(tick)),
            )?;
            if self.combined {
                self.state.logistics.finish(damage, &self.state.units, &[]);
            }
            self.open_partition(damage, &mut out)?;
            slab_casualties(&mut self.state.units, damage.slab_spans());
            damage::stores::casualties(&mut self.state.units, &damage.secondary);
            for b in &damage.secondary {
                self.impacts.push((b.center, true));
                self.fog.explode(b.center, self.state.elapsed_ticks);
            }
            if self.combined {
                out.removed += rescue::advance(&mut self.state, damage)?;
            }
            self.publish_fog(damage);
            self.state.cuts = self.state.cuts.saturating_add(out.removed as u32);
            self.maneuver.finish(&mut self.state, damage.storage());
            if !self.scripted {
                self.score();
            }
            return Ok(out);
        }
        let units = self.state.units;
        let parts_for = |i: usize| {
            let u = units[i];
            tank_parts(&self.assets, u.body.position, u.yaw, u.turret_yaw)
        };
        let [a, b] = parts_for(TANK)?;
        let [c, d] = parts_for(RED_TANK)?;
        let parts = [a, b, c.renamed(3), d.renamed(4)];
        let field = Field {
            units: &units,
            map: Scene::new(damage.storage(), &[])?,
            parts: &parts,
        };
        let segments = self.flight.advance(&self.pool);
        let hits = self.batch.parallel(&self.pool, &field, segments)?;
        self.events.clear();
        for shot in segments {
            let id = shot.shooter_id as usize;
            let idx = self.next_trace;
            self.next_trace = (idx + 1) % self.tails.len();
            let end = hits
                .iter()
                .find(|h| h.projectile_id == shot.projectile_id)
                .map_or_else(
                    || (DVec3::from(shot.ray.origin) + DVec3::from(shot.ray.direction)).to_array(),
                    |e| e.hit.position,
                );
            self.tails[idx] = 5;
            let segment = Tracer {
                from: shot.ray.origin,
                to: end,
                team: units[id].team,
            };
            if !self.scripted {
                engagement::incoming(&mut self.state.units, id, segment);
            }
            self.fog.smoke.flight(segment.from, segment.to);
            self.state.traces[idx] = self.state.visible(id).then_some(segment);
        }
        for hit in hits {
            let mut event = *hit;
            let seg = segments
                .iter()
                .find(|s| s.projectile_id == event.projectile_id)
                .ok_or("unknown projectile")?;
            event.energy_j = contact_energy_j(seg, event.hit.distance);
            self.state.hits = self.state.hits.wrapping_add(1);
            let explosive = crate::destruction::yield_grams(event.ammo_id).unwrap_or(0) > 0;
            if explosive || event.hit.shape_id == 0 {
                self.impacts.push((event.hit.position, explosive));
            }
            if explosive {
                self.fog
                    .explode(event.hit.position, self.state.elapsed_ticks);
            }
            let id = event.hit.shape_id as usize;
            if id == 0 {
                self.events.push(event);
                continue;
            }
            let target = if id >= 10 {
                id - 10
            } else if id <= 2 {
                TANK
            } else {
                RED_TANK
            };
            let u = &mut self.state.units[target];
            if u.tank() {
                let local = parts[id - 1]
                    .local_impact(&event)
                    .ok_or("unknown vehicle part")?;
                damage::disable(
                    u,
                    &local,
                    &self.assets.material_palette,
                    id.is_multiple_of(2),
                );
                self.events.push(event);
            } else if !u.destroyed && !u.embarked {
                let low = u.reaction.prone() || u.aid.down();
                aid::hit(u, event.hit.position);
                if !self.combined {
                    u.halt();
                    u.destroyed = true;
                    u.body.enabled = false;
                }
                if u.destroyed {
                    self.rigs[target] =
                        Some(ragdoll::Rig::spawn(u, event.incoming, event.energy_j, low));
                }
            }
            // A local reply, not a commander. The closest surviving teammate of
            // the same class takes the first shot at the attacker after a delay.
            let shooter = event.shooter_id as usize;
            if self.scripted && target >= RED && shooter < RED {
                let candidates = (RED..COUNT).filter(|&k| {
                    let s = self.state.units[k];
                    !s.destroyed
                        && !s.crew
                        && !s.systems.weapon_disabled()
                        && s.tank() == units[target].tank()
                        && s.target.is_none()
                });
                if let Some(reply) = candidates.min_by(|&a, &b| {
                    let distance = |j: usize| {
                        (DVec3::from(units[j].body.position)
                            - DVec3::from(units[target].body.position))
                        .length_squared()
                    };
                    distance(a).total_cmp(&distance(b)).then(a.cmp(&b))
                }) {
                    let responder = &mut self.state.units[reply];
                    responder.target = Some(shooter);
                    responder.cooldown = responder.cooldown.max(18);
                }
            }
        }
        for hit in hits {
            self.flight.retire(hit.shooter_id, hit.projectile_id);
        }
        let mut out = damage.commit_battle(
            tick,
            &self.events,
            &parts,
            damage::stores::explosions(&mut self.state.units, tick)
                .chain(self.state.logistics.blasts(tick)),
        )?;
        if self.combined {
            self.state
                .logistics
                .finish(damage, &self.state.units, &self.events);
        }
        self.open_partition(damage, &mut out)?;
        slab_casualties(&mut self.state.units, damage.slab_spans());
        damage::stores::casualties(&mut self.state.units, &damage.secondary);
        for b in &damage.secondary {
            self.impacts.push((b.center, true));
            self.fog.explode(b.center, self.state.elapsed_ticks);
        }
        if self.combined {
            out.removed += rescue::advance(&mut self.state, damage)?;
        }
        self.publish_fog(damage);
        self.state.cuts = self.state.cuts.saturating_add(out.removed as u32);
        self.maneuver.finish(&mut self.state, damage.storage());
        if !self.scripted {
            self.score();
        }
        Ok(out)
    }
    fn publish_fog(&mut self, damage: &Demolition) {
        for (i, u) in self.state.units.iter().enumerate() {
            if u.destroyed || u.embarked || u.aid.down() {
                self.state.bayonets &= !(1 << i);
                self.state.empty_ticks[i] = 0;
            }
        }
        self.remains
            .update(&self.state, damage.storage(), &self.impacts);
        self.step_ragdolls(damage);
        let start = self.profile.map(|_| std::time::Instant::now());
        self.fog.finish(
            damage.storage(),
            &self.state.units,
            self.state.elapsed_ticks,
        );
        self.publish_remains();
        if let (Some(p), Some(t)) = (&mut self.profile, start) {
            p.publish_ns = t.elapsed().as_nanos() as u64;
        }
    }
    fn score(&mut self) {
        let s = &mut self.state;
        s.objectives.advance(&s.units);
        if s.timed && s.elapsed_ticks >= 15 * 60 * u64::from(voxel_shared::TICK_HZ) {
            s.objectives.time_limit(&s.units);
        }
    }
    /// Full deterministic exercise digest. The call is outside the measured step.
    pub fn state_hash(&self, damage: &Demolition) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        let s = &self.state;
        (
            s.tick,
            s.started,
            s.fired,
            s.hits,
            s.cuts,
            self.flight.state_hash(),
            damage.storage().state_hash(),
            self.tails,
            self.next_trace,
        )
            .hash(&mut h);
        (self.scripted, self.sight.state_hash(), s.objectives).hash(&mut h);
        (
            s.elapsed_ticks,
            s.difficulty,
            s.auto_evac,
            s.timed,
            s.paused,
            s.groups,
            s.receipt,
            damage.collapse_hash(),
            damage.fire_hash(),
        )
            .hash(&mut h);
        damage.caches().hash(&mut h);
        (s.bayonets, s.pickups, s.stabs, s.empty_ticks).hash(&mut h);
        self.state.logistics.hash(&mut h);
        s.rescue.hash(&mut h);
        self.hash_rigs(&mut h);
        self.remains.hash(&mut h);
        self.fleet.hash(&mut h);
        self.fog.hash(&mut h);
        self.support.hash(&mut h);
        self.commander.hash(&mut h);
        (self.combined, self.aid.state_hash()).hash(&mut h);
        self.maneuver.hash(&s.squad, &mut h);
        for u in &s.units {
            let b = u.body;
            (
                u.team,
                u.reaction,
                (u.role, u.aid, u.systems),
                u.tank(),
                (u.destroyed, u.embarked),
                u.engine,
                u.tracks,
                u.crew,
                (u.cooldown, u.flash),
                u.target,
                b.enabled,
                b.motion as u8,
            )
                .hash(&mut h);
            b.position.map(f64::to_bits).hash(&mut h);
            [b.speed, u.yaw, u.turret_yaw]
                .map(f64::to_bits)
                .hash(&mut h);
            b.goal.map(|p| p.map(f64::to_bits)).hash(&mut h);
            u.aim.map(|p| p.map(f64::to_bits)).hash(&mut h);
        }
        for tr in &s.traces {
            tr.map(|p| (p.team, p.from.map(f64::to_bits), p.to.map(f64::to_bits)))
                .hash(&mut h);
        }
        for m in damage.decals().iter() {
            (
                m.shape_id,
                m.voxel,
                m.seed,
                m.kind as u32,
                m.position.map(f32::to_bits),
                m.radii.map(f32::to_bits),
                m.tangent.map(f32::to_bits),
                m.normal.map(f32::to_bits),
            )
                .hash(&mut h);
        }
        h.finish()
    }
}

/// Scripted player orders shared by the headless and rendered integration checks.
pub fn fixture(tick: u64, commands: &mut Vec<TickCommand<Order>>) {
    let mut push = |cmd| commands.push(TickCommand { tick, cmd });
    match tick {
        8 => push(Order::Move {
            mask: 1,
            at: [3970., 4021.],
        }),
        12 => push(Order::Guard {
            mask: 1 << 6,
            at: [3950., 4090.],
            facing: [-1., 0.],
        }),
        65 => push(Order::Withdraw { mask: 1 << 7 }),
        22 => push(Order::Ground {
            mask: 1 << TANK,
            point: [4080.5, 80.5, 3928.5],
        }),
        40 => push(Order::Attack {
            mask: 1,
            target: RED,
        }),
        59 => push(Order::Move {
            mask: 1 << TANK,
            at: [3942., 3978.],
        }),
        78 => push(Order::Attack {
            mask: 1 << 2,
            target: RED + 2,
        }),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paris_squad_order_posts_and_releases_all_slots() {
        use crate::{map::bricks::BrickMap, vox_loader};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = Arc::new(vox_loader::load_set(&root, &[]).unwrap());
        let play = |workers| {
            let mut m = Map::new(&assets, workers).unwrap();
            let [x, z, base, eaves, floors, _] = m.apartment_fixture();
            let mut d = Demolition::new(
                &m,
                BrickMap::build_near(&m, [4000, 4000], 400).unwrap(),
                128,
                assets.clone(),
                123,
            )
            .unwrap();
            let mut b = Battle::rehearsal(&m, &d, assets.clone());
            let mask = (1u128 << STAIR_GROUP_LIMIT) - 1;
            let y = base + 1 + eaves / floors;
            let point = [x + 10, y, z + 49].map(f64::from);
            for (i, u) in b.state.units[..STAIR_GROUP_LIMIT].iter_mut().enumerate() {
                u.body.position = [x + 10, base, 3986 + i as u32 * 8].map(f64::from);
            }
            let order = [TickCommand {
                tick: 1,
                cmd: Order::Indoor { mask, point },
            }];
            for tick in 1..=800 {
                b.step_fixed_30hz(tick, if tick == 1 { &order } else { &[] }, &mut d)
                    .unwrap();
                let squad = b.state.squad;
                if tick == 1 {
                    assert_eq!(squad.paris_waiting, mask & !1);
                }
                assert_eq!(squad.limited & mask, 0, "tick {tick}");
                if squad.paris_posted == mask {
                    assert_eq!(squad.paris_waiting, 0);
                    let mut slots = std::collections::BTreeSet::new();
                    for u in &b.state.units[..STAIR_GROUP_LIMIT] {
                        let [a, h, c] = u.body.position;
                        assert_eq!(h, y as f64);
                        assert!(slots.insert((a as u32, c as u32)));
                    }
                    let hash = b.state_hash(&d);
                    if TANK > STAIR_GROUP_LIMIT {
                        b.issue(Order::Indoor {
                            mask: mask | 1 << STAIR_GROUP_LIMIT,
                            point,
                        });
                        assert_eq!(hash, b.state_hash(&d));
                    }
                    b.step_fixed_30hz(
                        tick + 1,
                        &[TickCommand {
                            tick: tick + 1,
                            cmd: Order::Stop { mask },
                        }],
                        &mut d,
                    )
                    .unwrap();
                    assert_eq!(b.state.squad.paris_posted, 0);
                    return (tick, hash, b.state_hash(&d));
                }
            }
            panic!(
                "not posted: {:?} {:?}",
                b.state.squad,
                b.state.units[..8]
                    .iter()
                    .map(|u| u.body.position)
                    .collect::<Vec<_>>()
            );
        };
        assert_eq!(play(1), play(8));
    }

    #[test]
    fn reject_foreign_selection_nonfinite_positions_and_invalid_targets() {
        assert!(!Order::Stop { mask: 1 << RED }.valid());
        assert!(!Order::Withdraw { mask: 1 << TANK }.valid());
        assert!(Order::Withdraw { mask: 255 }.valid());
        for bad in [[0., 0.], [f64::NAN, 1.], [0., f64::INFINITY]] {
            assert!(
                !Order::Guard {
                    mask: 255,
                    at: [4000.; 2],
                    facing: bad
                }
                .valid()
            );
        }
        assert!(
            Order::Guard {
                mask: LIMIT,
                at: [4000.; 2],
                facing: [1., 0.]
            }
            .valid()
        );
        assert!(!Order::Attack { mask: 1, target: 0 }.valid());
        assert!(
            !Order::Ground {
                mask: 1,
                point: [0., f64::NAN, 0.]
            }
            .valid()
        );
        assert!(
            Order::Move {
                mask: LIMIT,
                at: [3900., 4000.]
            }
            .valid()
        );
        assert!(
            !Order::Move {
                mask: 0,
                at: [0.; 2]
            }
            .valid()
        );
    }
}
