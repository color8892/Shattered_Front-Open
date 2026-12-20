//! M2-08. Selection is local. Only validated orders cross the fixed-step mailbox.
mod controls;
mod overlay;
use crate::{
    demolition::Display,
    inspect::{self, Visible},
    viewport::View,
};
pub use controls::check_controls;
use egui::{Pos2, Rect, pos2};
use glam::Vec2;
use voxel_sim::{
    battle::{COUNT, FOOT, Order, Unit, reserve::Kind, roster::Role},
    map::{HEIGHT, Map},
    movement::Mobility,
    raycast::{Scene, Trace},
};
use winit::{
    event::{ElementState, MouseButton, WindowEvent},
    keyboard::{KeyCode, PhysicalKey},
};

const DRAG: f32 = 5.;

fn tank(u: &Unit) -> bool {
    matches!(u.body.mobility, Mobility::Tank)
}

fn centre(u: &Unit) -> [f64; 3] {
    let [x, y, z] = u.body.position;
    [
        x,
        y + if tank(u) {
            10.
        } else if u.reaction.prone() || u.aid.down() {
            2.
        } else {
            7.
        },
        z,
    ]
}

// Invert inspect::sight, using the same ground plane as the map renderer.
// All pick/drag coordinates are physical pixels. Paint at native egui size.
struct CameraPlane {
    right: Vec2,
    forward: Vec2,
    origin: Vec2,
    scale: f32,
    centre: Pos2,
    ground: f32,
    up: f32,
}
impl CameraPlane {
    fn new(view: &View, screen: Vec2, ground: f64) -> Self {
        let (sy, cy) = view.yaw.sin_cos();
        let (sp, cp) = view.pitch.sin_cos();
        Self {
            right: Vec2::new(cy, -sy),
            forward: Vec2::new(sy, cy) * sp,
            origin: Vec2::from_array(view.focus),
            scale: screen.x / view.width,
            centre: pos2(screen.x * 0.5, screen.y * 0.5),
            ground: ground as f32,
            up: cp,
        }
    }
    fn at(&self, [x, y, z]: [f64; 3]) -> Pos2 {
        let d = Vec2::new(x as f32, z as f32) - self.origin;
        self.centre
            + egui::vec2(
                d.dot(self.right),
                d.dot(self.forward) - (y as f32 - self.ground) * self.up,
            ) * self.scale
    }
}

// Role hotkeys span all friendly sections.
#[derive(Default)]
struct Roster {
    friendly: u128,
    rifles: u128,
    groups: [u128; 4],
    wounded: u128,
    busy: u128,
}
impl Roster {
    fn from_units(units: &[Unit; COUNT]) -> Self {
        let mut r = Self::default();
        for (i, u) in units.iter().enumerate() {
            if u.team == 0 && !u.destroyed && !u.embarked {
                r.friendly |= 1 << i;
                let group = match u.role {
                    Role::Rifle => 0,
                    Role::AntiTank => 1,
                    Role::Scout => 2,
                    Role::Tank => 3,
                };
                r.groups[group] |= 1 << i;
                if u.aid.busy() {
                    r.busy |= 1 << i;
                }
                if u.aid.down() {
                    r.wounded |= 1 << i;
                }
                if !tank(u) {
                    r.rifles |= 1 << i;
                }
            }
        }
        r
    }
    fn select_key(&self, key: KeyCode) -> Option<u128> {
        match key {
            KeyCode::Digit1 => Some(self.groups[0]),
            KeyCode::Digit2 => Some(self.groups[1]),
            KeyCode::Digit3 => Some(self.groups[2]),
            KeyCode::Digit4 => Some(self.groups[3]),
            KeyCode::Digit5 => Some(self.rifles),
            KeyCode::Digit6 => Some(self.wounded),
            _ => None,
        }
    }
    fn ready(&self, selected: u128) -> u128 {
        selected & self.friendly & !self.busy
    }
    fn bayonet(&self, selected: u128) -> Option<Order> {
        let mask = self.ready(selected) & self.rifles & !self.wounded;
        (mask != 0).then_some(Order::Bayonet { mask })
    }
    fn evacuate(&self, selected: u128) -> Option<Order> {
        let mask = selected & self.wounded;
        (mask != 0).then_some(Order::Evacuate { mask })
    }
    fn escape(&self, selected: u128, trapped: u128, abandon: bool) -> Option<Order> {
        // Never abandon a vehicle when jumping with a mixed selection.
        let group = if abandon { self.groups[3] } else { self.rifles };
        let mask = self.ready(selected) & trapped & group;
        (mask != 0).then_some(Order::Escape { mask })
    }
    fn sections(&self, hits: u128, ids: &[u8; COUNT]) -> u128 {
        let mut touched = [false; 256];
        let mut selected = hits & self.rifles;
        while selected != 0 {
            let index = selected.trailing_zeros() as usize;
            touched[usize::from(ids[index])] = true;
            selected &= selected - 1;
        }
        let mut mask = hits & self.friendly;
        for (i, &id) in ids.iter().enumerate() {
            if self.rifles & (1 << i) != 0 && touched[usize::from(id)] {
                mask |= 1 << i;
            }
        }
        mask
    }
    fn group(&self, hits: u128) -> u128 {
        (hits & self.friendly)
            | if hits & self.rifles != 0 {
                self.rifles
            } else {
                0
            }
    }
    fn click(&self, selected: u128, hit: u128) -> u128 {
        if selected & hit & self.rifles != 0 && selected.count_ones() > 1 {
            hit
        } else {
            self.group(hit)
        }
    }
}

#[derive(Clone, Copy)]
struct Signal {
    tick: u64,
    position: [f64; 3],
    attack: bool,
}

// Keep the point under the initial press fixed even if the camera moves
// while dragging. Only release posts an order to the fixed-step mailbox.
#[derive(Clone, Copy)]
struct Pending {
    from: Pos2,
    point: [f64; 3],
    order: Order,
}
impl Pending {
    fn release(self, to: Pos2, plane: &CameraPlane) -> Order {
        if let Order::Move { mask, at } = self.order
            && mask & FOOT != 0
            && self.from.distance(to) >= DRAG
        {
            let v = to - self.from;
            let horizontal = plane.right * v.x
                + plane.forward * (v.y / plane.forward.length_squared().max(0.0001));
            let dir = horizontal.normalize_or_zero();
            if dir != Vec2::ZERO {
                return Order::Guard {
                    mask,
                    at,
                    facing: [dir.x.into(), dir.y.into()],
                };
            }
        }
        self.order
    }
}

/// Client-side state for a single battle session. Never mutates the simulation.
#[derive(Default)]
pub struct Tactics {
    selected: u128,
    focus: Option<[f32; 2]>,
    cursor: Option<Pos2>,
    start: Option<Pos2>,
    pending: Option<Pending>,
    alt: bool,
    force: bool,
    ride: bool,
    indoor: bool,
    indoor_level: u32,
    paris: bool,
    floor_miss: Option<u64>,
    sweep: u8,
    build: Option<u8>,
    smoke: bool,
    pub(crate) fog: Option<voxel_sim::battle::fog::View>,
    hidden: bool,
    signal: Option<Signal>,
}
fn shortcut(key: KeyCode, started: bool) -> Option<Order> {
    match key {
        KeyCode::Space => Some(if started { Order::Pause } else { Order::Begin }),
        KeyCode::KeyY => Some(Order::ToggleEvac),
        KeyCode::KeyL if !started => Some(Order::ToggleLimit),
        KeyCode::KeyZ => Some(Order::Reinforce { kind: Kind::Rifle }),
        KeyCode::KeyB => Some(Order::Reinforce { kind: Kind::Tank }),
        _ => None,
    }
}
impl Tactics {
    /// Consume a local minimap camera request without queuing a simulation order.
    pub fn take_focus(&mut self) -> Option<[f32; 2]> {
        self.focus.take()
    }

    /// Set the initial selection for rehearsals. All orders mask out hostiles and casualties.
    pub fn set_selection(&mut self, mask: u128) {
        self.selected = mask;
        self.start = None;
        self.pending = None;
        self.signal = None;
    }

    /// Visible panel bounds intercept clicks. The hidden overlay never blocks input.
    pub fn set_hud(&mut self, visible: bool) {
        self.hidden = !visible;
    }

    /// Process raw pointer events from the most recently displayed map view.
    /// The caller assigns the returned order to the next unclaimed simulation tick.
    pub fn input(
        &mut self,
        e: &WindowEvent,
        view: &View,
        screen: Vec2,
        map: &Map,
        damage: &Display,
        near: bool,
    ) -> Result<Option<Order>, String> {
        let Some(s) = damage.battle.as_ref() else {
            return Ok(None);
        };
        if s.objectives.outcome.is_some() {
            return Ok(None);
        }
        self.paris = map.is_paris();
        let roster = Roster::from_units(&s.units);
        self.selected &= roster.friendly;
        let mask = roster.ready(self.selected);
        if matches!(
            e,
            WindowEvent::Focused(false)
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::Resized(_)
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                }
        ) {
            self.pending = None;
        }
        match e {
            WindowEvent::Focused(false) => {
                self.force = false;
                self.ride = false;
                self.indoor = false;
                self.sweep = 0;
                self.indoor_level = 0;
                self.build = None;
                self.smoke = false;
                self.alt = false;
                self.cursor = None;
                self.start = None;
            }
            WindowEvent::CursorLeft { .. } | WindowEvent::Resized(_) => {
                self.start = None;
                self.cursor = None;
            }
            WindowEvent::ModifiersChanged(m) => {
                self.alt = m.state().alt_key();
                if self.alt {
                    self.start = None;
                    self.pending = None;
                }
            }
            WindowEvent::KeyboardInput { event, .. } => match event.physical_key {
                PhysicalKey::Code(KeyCode::F12) if event.state.is_pressed() && !event.repeat => {
                    self.start = None;
                    self.pending = None;
                    return Ok(roster.bayonet(self.selected));
                }
                PhysicalKey::Code(KeyCode::F7)
                    if event.state.is_pressed() && !event.repeat && s.started.is_none() =>
                {
                    return Ok(Some(Order::Difficulty {
                        level: s.difficulty.next(),
                    }));
                }
                PhysicalKey::Code(key @ (KeyCode::Digit7 | KeyCode::Digit8 | KeyCode::Digit9)) => {
                    let kind = match key {
                        KeyCode::Digit7 => 0,
                        KeyCode::Digit8 => 1,
                        _ => 2,
                    };
                    if event.state.is_pressed() {
                        self.build = Some(kind);
                        self.start = None;
                        self.pending = None;
                    } else if self.build == Some(kind) {
                        self.build = None;
                    }
                }
                PhysicalKey::Code(KeyCode::KeyP) if event.state.is_pressed() && !event.repeat => {
                    return Ok(Some(Order::ToggleSupply));
                }
                PhysicalKey::Code(KeyCode::KeyO)
                    if event.state.is_pressed() && !event.repeat && mask != 0 =>
                {
                    return Ok(Some(Order::Dispatch { mask }));
                }
                PhysicalKey::Code(KeyCode::KeyI) => {
                    self.indoor = event.state.is_pressed();
                    self.floor_miss = None;
                    if !self.indoor {
                        self.sweep = 0;
                        self.indoor_level = 0;
                    }
                }
                PhysicalKey::Code(k @ (KeyCode::PageUp | KeyCode::PageDown))
                    if self.indoor && event.state.is_pressed() =>
                {
                    self.floor_miss = None;
                    self.indoor_level = if k == KeyCode::PageUp {
                        (self.indoor_level + 1).min(128)
                    } else {
                        self.indoor_level
                            .saturating_sub(1)
                            .max(u32::from(self.sweep != 0))
                    };
                }
                PhysicalKey::Code(KeyCode::KeyJ) if self.indoor => {
                    if self.paris {
                        return Ok(None);
                    }
                    if event.state.is_pressed() && !event.repeat {
                        self.sweep = (self.sweep + 1) % 3;
                        self.indoor_level = self.indoor_level.max(1);
                    }
                }
                PhysicalKey::Code(key @ (KeyCode::KeyJ | KeyCode::KeyK))
                    if event.state.is_pressed() && !event.repeat =>
                {
                    self.pending = None;
                    self.start = None;
                    return Ok(roster.escape(self.selected, s.squad.trapped, key == KeyCode::KeyK));
                }
                PhysicalKey::Code(KeyCode::F11) => self.ride = event.state.is_pressed(),
                PhysicalKey::Code(KeyCode::Backspace)
                    if event.state.is_pressed()
                        && !event.repeat
                        && s.logistics.sides[0].ride.active() =>
                {
                    return Ok(Some(Order::Ride {
                        mask: 0,
                        at: [0., 0.],
                    }));
                }
                PhysicalKey::Code(KeyCode::KeyN) => self.smoke = event.state.is_pressed(),
                PhysicalKey::Code(key @ (KeyCode::KeyU | KeyCode::KeyM))
                    if event.state.is_pressed() && !event.repeat =>
                {
                    self.pending = None;
                    self.start = None;
                    let mask = self.selected & roster.rifles;
                    return Ok((mask != 0).then_some(if key == KeyCode::KeyU {
                        Order::Refill { mask }
                    } else {
                        Order::Merge { mask }
                    }));
                }
                PhysicalKey::Code(KeyCode::KeyG) => self.force = event.state.is_pressed(),
                PhysicalKey::Code(KeyCode::AltLeft | KeyCode::AltRight) => {
                    self.alt = event.state.is_pressed();
                    if self.alt {
                        self.start = None;
                        self.pending = None;
                    }
                }
                PhysicalKey::Code(
                    key @ (KeyCode::Space
                    | KeyCode::KeyZ
                    | KeyCode::KeyB
                    | KeyCode::KeyY
                    | KeyCode::KeyL),
                ) if event.state.is_pressed() && !event.repeat => {
                    self.pending = None;
                    self.start = None;
                    return Ok(shortcut(key, s.started.is_some()));
                }
                PhysicalKey::Code(KeyCode::KeyT) if event.state.is_pressed() && !event.repeat => {
                    self.pending = None;
                    self.start = None;
                    return Ok(roster.evacuate(self.selected));
                }
                PhysicalKey::Code(key)
                    if event.state.is_pressed()
                        && !event.repeat
                        && roster.select_key(key).is_some() =>
                {
                    if let Some(group) = roster.select_key(key) {
                        self.set_selection(group);
                    }
                }
                PhysicalKey::Code(KeyCode::KeyC)
                    if event.state.is_pressed() && !event.repeat && mask != 0 =>
                {
                    self.pending = None;
                    let stance = s.units[mask.trailing_zeros() as usize]
                        .reaction
                        .stance
                        .next();
                    return Ok(Some(Order::Stance { mask, stance }));
                }
                PhysicalKey::Code(KeyCode::KeyV)
                    if event.state.is_pressed() && !event.repeat && mask & roster.rifles != 0 =>
                {
                    self.pending = None;
                    self.start = None;
                    self.signal = None;
                    return Ok(Some(Order::Withdraw {
                        mask: mask & roster.rifles,
                    }));
                }
                PhysicalKey::Code(KeyCode::KeyX)
                    if event.state.is_pressed() && !event.repeat && mask != 0 =>
                {
                    self.pending = None;
                    self.signal = None;
                    self.start = None;
                    return Ok(Some(Order::Stop { mask }));
                }
                _ => {}
            },
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Some(pos2(position.x as f32, position.y as f32))
            }
            WindowEvent::MouseInput { button, state, .. }
                if !self.alt && screen.min_element() > 0. =>
            {
                let Some(p) = self.cursor else {
                    return Ok(None);
                };
                if !self.hidden && state.is_pressed() {
                    if let Some(at) = overlay::board::location(screen, p) {
                        self.start = None;
                        match *button {
                            MouseButton::Left => self.focus = Some(at),
                            MouseButton::Right if self.ride => {
                                let foot = mask & FOOT;
                                return Ok((s.logistics.sides[0].apc.active
                                    && (1..=4).contains(&foot.count_ones()))
                                .then_some(Order::Ride {
                                    mask: foot,
                                    at: at.map(f64::from),
                                }));
                            }
                            MouseButton::Right if mask != 0 => {
                                return Ok(Some(Order::Move {
                                    mask,
                                    at: at.map(f64::from),
                                }));
                            }
                            _ => {}
                        }
                        return Ok(None);
                    }
                    if *button == MouseButton::Left
                        && let Some(action) =
                            overlay::board::action(screen, p, self.selected & roster.rifles)
                    {
                        self.start = None;
                        return Ok(Some(action));
                    }
                }
                let floor = inspect::height(map, view.focus);
                let blocked = !self.hidden
                    && overlay::over_panel(
                        screen,
                        p,
                        s.squad.heavy_losses || s.started.is_none() || s.paused,
                    );
                match (*button, *state) {
                    (MouseButton::Right, ElementState::Released) => {
                        let Some(mut cmd) = self.pending.take() else {
                            return Ok(None);
                        };
                        if blocked || mask == 0 {
                            return Ok(None);
                        }
                        // A unit can be hit or start first aid during a drag.
                        match &mut cmd.order {
                            Order::Move {
                                mask: recipients, ..
                            }
                            | Order::Ride {
                                mask: recipients, ..
                            }
                            | Order::Indoor {
                                mask: recipients, ..
                            }
                            | Order::Attack {
                                mask: recipients, ..
                            } => {
                                *recipients &= mask;
                                if *recipients == 0 {
                                    return Ok(None);
                                }
                            }
                            _ => return Ok(None),
                        }
                        let order = cmd.release(p, &CameraPlane::new(view, screen, floor));
                        self.signal = Some(Signal {
                            tick: s.tick,
                            position: cmd.point,
                            attack: matches!(order, Order::Attack { .. }),
                        });
                        return Ok(Some(order));
                    }
                    (MouseButton::Left, ElementState::Pressed)
                        if !blocked && !self.force && !self.smoke && self.build.is_none() =>
                    {
                        self.start = Some(p);
                        return Ok(None);
                    }
                    (MouseButton::Left, ElementState::Released) => {
                        let Some(a) = self.start.take() else {
                            return Ok(None);
                        };
                        if a.distance(p) >= DRAG {
                            let region = Rect::from_two_pos(a, p);
                            let plane = CameraPlane::new(view, screen, floor);
                            let mut hits = 0u128;
                            for (i, u) in s.units.iter().enumerate() {
                                if region.contains(plane.at(centre(u))) {
                                    hits |= 1 << i;
                                }
                            }
                            self.set_selection(roster.sections(hits, &s.groups));
                            return Ok(None);
                        }
                        if blocked {
                            return Ok(None);
                        }
                    }
                    (MouseButton::Right, ElementState::Pressed)
                    | (MouseButton::Left, ElementState::Pressed)
                        if !blocked
                            && (mask != 0
                                || (self.build.is_some() && *button == MouseButton::Left)) =>
                    {
                        self.start = None
                    }
                    _ => return Ok(None),
                }
                if view.width >= crate::viewport::STRATEGIC_WIDTH
                    && !self.hidden
                    && !self.indoor
                    && self.build.is_none()
                    && !self.force
                    && !self.smoke
                    && let Some(id) =
                        overlay::strategic::pick(s, &CameraPlane::new(view, screen, floor), p)
                {
                    if *state == ElementState::Released {
                        let hit = 1 << id;
                        self.set_selection(
                            roster.click(self.selected, hit) & roster.sections(hit, &s.groups),
                        );
                    } else if *button == MouseButton::Right
                        && s.units[id].team != 0
                        && !s.units[id].aid.down()
                    {
                        self.pending = Some(Pending {
                            from: p,
                            point: centre(&s.units[id]),
                            order: Order::Attack { mask, target: id },
                        });
                    }
                    return Ok(None);
                }
                let ray = inspect::sight(
                    view,
                    screen,
                    Vec2::new(p.x, p.y),
                    floor,
                    f64::from(HEIGHT) + 1.,
                );
                let grid = Visible {
                    map,
                    near,
                    changes: Some(damage),
                };
                let surface = Scene::new(&grid, &[])?.trace(ray);
                let unit = visible_unit(s.pick(ray), surface.map(|h| h.distance));
                if *state == ElementState::Released {
                    let hit = unit.map_or(0, |i| 1 << i);
                    self.set_selection(
                        roster.click(self.selected, hit) & roster.sections(hit, &s.groups),
                    );
                    return Ok(None);
                }
                let force = *button == MouseButton::Left;
                if !force
                    && !self.ride
                    && !self.indoor
                    && let Some(i) = unit
                {
                    let u = &s.units[i];
                    if u.team != 0 && !u.destroyed && !u.aid.down() {
                        self.pending = Some(Pending {
                            from: p,
                            point: centre(u),
                            order: Order::Attack { mask, target: i },
                        });
                    }
                    return Ok(None);
                }
                let Some(hit) = surface else { return Ok(None) };
                // On the outermost east or south face, the face coordinate
                // equals SIDE while the command domain is half open.
                let mut point = hit.position;
                for axis in [0, 2] {
                    point[axis] = point[axis].clamp(0., f64::from(voxel_sim::map::SIDE) - 1e-6);
                }
                let order = if !force && self.ride {
                    if !map.is_paris() || !s.logistics.sides[0].apc.active || hit.normal[1] < 0.5 {
                        return Ok(None);
                    }
                    let mask = mask & FOOT;
                    if mask == 0 || mask.count_ones() > 4 {
                        return Ok(None);
                    }
                    Order::Ride {
                        mask,
                        at: [point[0], point[2]],
                    }
                } else if !force && self.indoor && self.indoor_level > 0 {
                    let mask = mask & roster.rifles;
                    if mask == 0 {
                        return Ok(None);
                    }
                    // Resolve the struck voxel rather than the hit plane, which
                    // can be exactly one cell outside the south/east facade.
                    if map.is_paris() {
                        if mask.count_ones() as usize > voxel_sim::battle::STAIR_GROUP_LIMIT {
                            return Ok(None);
                        }
                        let Some(landing) = map.paris_landing(hit.voxel, self.indoor_level) else {
                            self.floor_miss = Some(s.tick);
                            return Ok(None);
                        };
                        self.floor_miss = None;
                        point = landing.map(f64::from);
                    } else {
                        let Some([x, z, w, base, h]) =
                            map.floor_towers().find(|&[x, z, w, _, _]| {
                                (x..x + w).contains(&hit.voxel[0])
                                    && (z..z + w).contains(&hit.voxel[2])
                            })
                        else {
                            return Ok(None);
                        };
                        if self.indoor_level > h / 32 {
                            return Ok(None);
                        }
                        point = [
                            x + w / 2,
                            base + 32 * (self.indoor_level - 1),
                            z + w - 14 - u32::from(self.sweep),
                        ]
                        .map(f64::from);
                    }
                    Order::Indoor { mask, point }
                } else if force && let Some(kind) = self.build {
                    if hit.normal[1] <= 0.5 {
                        return Ok(None);
                    }
                    point[1] = f64::from(hit.voxel[1] + 1);
                    Order::Build { kind, point }
                } else if force && self.smoke {
                    let mask = mask & roster.rifles;
                    if mask == 0 {
                        return Ok(None);
                    }
                    Order::Smoke { mask, point }
                } else if force {
                    Order::Ground { mask, point }
                } else if hit.normal[1] > 0.5
                    || (point[1] - f64::from(hit.voxel[1]) - 1.).abs() < 1e-9
                {
                    // At an exact X/Y edge the DDA tie rule reports X even when
                    // the ray enters the walkable top face (e.g. map centre).
                    if self.indoor {
                        let mask = mask & roster.rifles;
                        if mask == 0 {
                            return Ok(None);
                        }
                        point[1] = f64::from(hit.voxel[1] + 1);
                        Order::Indoor { mask, point }
                    } else {
                        Order::Move {
                            mask,
                            at: [point[0], point[2]],
                        }
                    }
                } else {
                    return Ok(None);
                };
                if !force {
                    self.pending = Some(Pending {
                        from: p,
                        point,
                        order,
                    });
                    return Ok(None);
                }
                self.signal = Some(Signal {
                    tick: s.tick,
                    position: point,
                    attack: force && !self.smoke && self.build.is_none(),
                });
                return Ok(Some(order));
            }
            _ => {}
        }
        Ok(None)
    }
}

// Prefer the unit on an exact face tie. Opaque map geometry still blocks the ray.
fn visible_unit(unit: Option<(usize, f64)>, surface: Option<f64>) -> Option<usize> {
    unit.filter(|&(i, d)| {
        i < COUNT && d.is_finite() && d >= 0. && surface.is_none_or(|wall| d <= wall)
    })
    .map(|(i, _)| i)
}

#[test]
fn assistance_and_clock_shortcuts() {
    assert!(matches!(
        shortcut(KeyCode::KeyY, true),
        Some(Order::ToggleEvac)
    ));
    assert!(matches!(
        shortcut(KeyCode::KeyL, false),
        Some(Order::ToggleLimit)
    ));
    assert!(shortcut(KeyCode::KeyL, true).is_none());
}
#[cfg(test)]
mod tests;
