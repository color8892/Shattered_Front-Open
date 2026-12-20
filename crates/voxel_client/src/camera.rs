use crate::viewport::View;
use glam::Vec2;
use std::{collections::HashSet, f32::consts::TAU};
use voxel_sim::{map::SIDE, range::CIRCUIT};

// Preview the existing fixed-tick phase along a single block of the training map.
// Each leg ends in a circular fillet. Its length, tangent and position agree at all four seams.
fn district(phase: f32) -> (Vec2, f32) {
    let quarter = std::f32::consts::FRAC_PI_2;
    let r = 38.;
    let line = 232. - 2. * r;
    let step = (phase * 4. / f32::from(CIRCUIT)).rem_euclid(4.);
    let s = step.fract() * (line + quarter * r);
    let turn = ((s - line) / r).max(0.);
    let (sin, cos) = turn.sin_cos();
    let p = Vec2::new(-116. + r * (1. - cos), -116. + r + s.min(line) + r * sin);
    let local = match step as u32 {
        0 => p,
        1 => Vec2::new(p.y, -p.x),
        2 => -p,
        _ => Vec2::new(-p.y, p.x),
    };
    (local + Vec2::splat(4116.), step.floor() * quarter + turn)
}
use winit::{
    event::{MouseButton, MouseScrollDelta, WindowEvent},
    keyboard::{KeyCode as Key, PhysicalKey},
};

// 以體素格為單位。當前測試場為平地，焦點限制與縮放曲線均以有效地圖大小為準。
const FIELD: Vec2 = Vec2::splat(256.);
const NEAR: f32 = 60.;
const OVERVIEW: f32 = 307.;

fn pitch(width: f32, far: f32) -> f32 {
    let smooth = |t: f32| {
        let t = t.clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    if width <= OVERVIEW {
        0.40 + 0.265 * smooth((width - NEAR) / (OVERVIEW - NEAR))
    } else {
        0.665 + 0.70 * smooth((width - OVERVIEW) / (far - OVERVIEW))
    }
}

fn edge_velocity(cursor: Vec2, screen: Vec2) -> Vec2 {
    let band = (screen.min_element() * 0.025).clamp(6., 22.);
    let speed = |p: f32, max: f32| {
        if p < 0. || p > max {
            0.
        } else {
            (1. - (max - p) / band).max(0.) - (1. - p / band).max(0.)
        }
    };
    Vec2::new(speed(cursor.x, screen.x), speed(cursor.y, screen.y)).clamp_length_max(1.)
}

/// 正交鏡頭以可見寬度控制拉近與拉高，鍵盤與滑鼠均繞同一焦點。
pub struct Camera {
    focus: Vec2,
    yaw: f32,
    width: f32,
    target: f32,
    down: HashSet<Key>,
    cursor: Option<Vec2>,
    middle: bool,
    left: bool,
    alt: bool,
    far: f32,
    edge: bool,
    active: bool,
    pub follow: bool,
    world: bool,
    near: bool,
}
impl Camera {
    pub fn district_view(&mut self, at: [f32; 2], width: f32, yaw: f32) {
        self.focus_at(at);
        self.width = width;
        self.target = width;
        self.yaw = yaw;
    }
    /// Jump to a tactical map location without changing zoom or orientation.
    pub fn focus_at(&mut self, at: [f32; 2]) {
        let p = Vec2::from_array(at);
        if p.is_finite() {
            self.follow = false;
            self.focus = p.clamp(Vec2::ZERO, Vec2::splat((SIDE - 1) as f32));
        }
    }
    /// 建立測試場鏡頭。邊緣捲動由啟動設定決定。
    pub fn new(edge: bool) -> Self {
        Self {
            focus: Vec2::new(128., 128.),
            yaw: 0.68,
            width: OVERVIEW,
            target: OVERVIEW,
            down: HashSet::new(),
            cursor: None,
            middle: false,
            left: false,
            alt: false,
            far: 470.,
            edge,
            active: true,
            follow: false,
            world: false,
            near: false,
        }
    }
    /// Physical pointer position for the read-only world inspection overlay.
    pub fn pointer(&self) -> Option<Vec2> {
        self.cursor
    }
    /// 切換模式時釋放輸入，避免回到場景後沿用已放開的按鍵。
    pub fn clear_input(&mut self) {
        self.down.clear();
        self.cursor = None;
        self.middle = false;
        self.left = false;
        self.alt = false;
    }
    /// 以車身中心為鏡頭焦點。
    pub fn track(&mut self) {
        self.follow = true;
        self.width = 143.;
        self.target = 143.;
    }
    /// The fallback district spans 256 metres at the map centre.
    pub fn map(&mut self, near: bool) {
        *self = Self::new(self.edge);
        self.world = true;
        self.near = near;
        self.focus = Vec2::new(4040., 4050.);
        self.width = 490.;
        self.target = self.width;
        self.far = if near { 1220. } else { SIDE as f32 * 2. };
        self.yaw = 0.49;
    }
    pub fn smoke_demo(&mut self) {
        self.focus = Vec2::new(3963., 4028.);
        self.width = 145.;
        self.target = self.width;
        self.yaw = -0.51;
        self.follow = false;
    }
    /// Face the main avenue with both forces and the central workshops in sight.
    pub fn battle(&mut self) {
        self.focus = Vec2::splat(4000.);
        self.width = 355.;
        self.target = self.width;
        self.yaw = 0.10;
        self.follow = false;
    }
    /// Frame the freestanding column and deck, leaving room for the falling slab.
    pub fn collapse(&mut self) {
        self.focus = Vec2::splat(4000.);
        self.width = 78.;
        self.target = self.width;
        self.yaw = 0.52;
        self.follow = false;
    }
    /// Put the training workshop within one pointer gesture.
    pub fn workshop(&mut self) {
        self.focus = Vec2::new(4098., 3870.);
        self.width = 150.;
        self.target = self.width;
        self.yaw = -0.28;
        self.follow = false;
    }
    /// Centre a close view on a picked face. Use the same terrain reference as the renderer.
    pub fn magnify(&mut self, [x, y, z]: [f64; 3], map: &voxel_sim::map::Map) {
        self.follow = false;
        self.width = 16.;
        self.target = self.width;
        let forward = Vec2::new(self.yaw.sin(), self.yaw.cos());
        let centre = Vec2::new(x as f32, z as f32);
        self.focus = centre;
        for _ in 0..3 {
            let ground = crate::inspect::height(map, self.focus.to_array()) as f32;
            self.focus = centre - forward * ((y as f32 - ground) / self.pitch().tan());
        }
    }
    /// Alt + left is orbit, not a demolition command.
    pub fn aiming(&self) -> bool {
        !self.alt && !self.down.contains(&Key::AltLeft) && !self.down.contains(&Key::AltRight)
    }
    fn overview(&mut self) {
        if self.world {
            self.follow = false;
            self.yaw = 0.;
            self.focus = Vec2::splat(SIDE as f32 * 0.5);
            self.width = if self.near {
                self.far
            } else {
                self.far * (1.06 / 1.5)
            };
            self.target = self.width;
        }
    }
    fn pitch(&self) -> f32 {
        pitch(self.width, self.far.clamp(470., 2900.))
    }
    fn pan(&mut self, v: Vec2) {
        if v == Vec2::ZERO {
            return;
        }
        let (s, c) = self.yaw.sin_cos();
        self.focus += (Vec2::new(c, -s) * v.x + Vec2::new(s, c) * v.y) * self.width;
        let (lo, hi) = if self.near {
            (Vec2::splat(3340.), Vec2::splat(4660.))
        } else if self.world {
            (Vec2::ZERO, Vec2::splat((SIDE - 1) as f32))
        } else {
            (Vec2::ZERO, FIELD)
        };
        self.focus = self.focus.clamp(lo, hi);
        self.follow = false;
    }
    /// 右鍵留給戰術指令，不啟動任何鏡頭拖曳。
    pub fn input(&mut self, e: &WindowEvent, width: u32) {
        match e {
            WindowEvent::Focused(f) => {
                self.active = *f;
                if !f {
                    self.clear_input();
                }
            }
            WindowEvent::ModifiersChanged(m) => self.alt = m.state().alt_key(),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    if event.state.is_pressed() {
                        self.down.insert(key);
                        if !event.repeat {
                            match key {
                                Key::KeyF => {
                                    self.follow = !self.follow;
                                    if self.follow {
                                        self.target = 143.;
                                    }
                                }
                                Key::Home if self.world => self.map(self.near),
                                Key::End => self.overview(),
                                Key::Home => *self = Self::new(self.edge),
                                _ => {}
                            }
                        }
                    } else {
                        self.down.remove(&key);
                    }
                }
            }
            WindowEvent::MouseInput { button, state, .. } => match button {
                MouseButton::Middle => self.middle = state.is_pressed(),
                MouseButton::Left => self.left = state.is_pressed(),
                _ => {}
            },
            WindowEvent::CursorLeft { .. } => self.cursor = None,
            WindowEvent::CursorMoved { position, .. } => {
                let here = Vec2::new(position.x as f32, position.y as f32);
                if let Some(old) = self.cursor.replace(here) {
                    let delta = old - here;
                    if self.middle {
                        self.pan(
                            Vec2::new(delta.x, delta.y / self.pitch().sin()) / width.max(1) as f32,
                        );
                    } else if self.left
                        && (self.alt
                            || self.down.contains(&Key::AltLeft)
                            || self.down.contains(&Key::AltRight))
                    {
                        self.yaw = (self.yaw + delta.x * 0.008).rem_euclid(TAU);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let amount = match delta {
                    MouseScrollDelta::LineDelta(_, dy) => *dy,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.,
                };
                self.target = (self.target * 0.86_f32.powf(amount))
                    .clamp(if self.world { 12. } else { NEAR }, self.far);
            }
            _ => {}
        }
    }
    /// 每顯示幀更新一次。遠端視野覆蓋整張地圖，俯角逐漸轉為鳥瞰。
    pub fn view(&mut self, phase: f32, dt: f32, screen: Vec2) -> View {
        let dt = dt.clamp(0., 0.1);
        let aspect = (screen.x / screen.y.max(1.)).max(1.);
        self.far = if self.near {
            (1220. * (screen.x / screen.y.max(1.)).min(1.)).max(NEAR)
        } else if self.world {
            SIDE as f32 * aspect * 1.5
        } else {
            (FIELD.length() * aspect * 1.08).max(470.)
        };
        self.width = self.width.min(self.far);
        self.target = self
            .target
            .clamp(if self.world { 12. } else { NEAR }, self.far);
        let key = |a, b| u8::from(self.down.contains(&a) || self.down.contains(&b)) as f32;
        let mut v = Vec2::new(
            key(Key::KeyD, Key::ArrowRight) - key(Key::KeyA, Key::ArrowLeft),
            key(Key::KeyS, Key::ArrowDown) - key(Key::KeyW, Key::ArrowUp),
        );
        if self.edge
            && self.active
            && !self.middle
            && !self.left
            && let Some(pos) = self.cursor
        {
            v += edge_velocity(pos, screen);
        }
        self.yaw = (self.yaw + (key(Key::KeyE, Key::KeyE) - key(Key::KeyQ, Key::KeyQ)) * dt * 1.75)
            .rem_euclid(TAU);
        self.width += (self.target - self.width) * (1. - (-dt * 12.).exp());
        let pan = v.clamp_length_max(1.) * dt * 0.52;
        self.pan(Vec2::new(pan.x, pan.y / self.pitch().sin()));
        let angle = phase * TAU / f32::from(CIRCUIT);
        let (tank, heading) = if self.world {
            district(phase)
        } else {
            (
                Vec2::splat(128.) + Vec2::new(angle.cos(), angle.sin()) * 86.,
                -angle,
            )
        };
        if self.follow {
            self.focus = tank;
        }
        if self.near {
            // Bound the entire projected ground footprint when orbiting at the edge of a culled district.
            let half = self.width * 0.5;
            let depth = half * screen.y / (screen.x.max(1.) * self.pitch().sin());
            let (s, c) = self.yaw.sin_cos();
            let extent = Vec2::new(
                c.abs() * half + s.abs() * depth,
                s.abs() * half + c.abs() * depth,
            );
            let radius = (Vec2::splat(1024.) - extent).max(Vec2::ZERO);
            let mid = Vec2::splat(SIDE as f32 * 0.5);
            self.focus = self.focus.clamp(mid - radius, mid + radius);
        }
        View {
            focus: self.focus.to_array(),
            yaw: self.yaw,
            pitch: self.pitch(),
            width: self.width,
            tank: tank.to_array(),
            tank_yaw: heading,
            turret_yaw: 0.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zoom_smoothly_raises_angle_and_clamps_the_field() {
        let screen = Vec2::new(1280., 720.);
        let mut camera = Camera::new(true);
        let first = camera.view(0., 0., screen);
        camera.target = 10_000.;
        let mut prior = first.pitch;
        for _ in 0..90 {
            let view = camera.view(0., 1. / 60., screen);
            assert!(view.pitch >= prior && view.pitch < std::f32::consts::FRAC_PI_2);
            prior = view.pitch;
        }
        assert!(prior > 1.3);
        camera.pan(Vec2::splat(-99.));
        assert_eq!(camera.focus, Vec2::ZERO);
        camera.target = 0.;
        assert!(camera.view(0., 0.1, screen).width >= NEAR);
    }

    #[test]
    fn edges_ramp_up_and_do_not_scroll_while_dragging_or_unfocused() {
        let screen = Vec2::new(1280., 720.);
        let edge = edge_velocity(Vec2::new(1279., 100.), screen);
        assert!(edge.x > 0.8 && edge.y == 0.);
        assert!(edge.x > edge_velocity(Vec2::new(1270., 100.), screen).x);
        let mut c = Camera::new(true);
        c.left = true;
        c.cursor = Some(Vec2::new(0., 160.));
        c.view(0., 0.1, screen);
        assert_eq!(c.focus, Vec2::splat(128.));
        c.input(&WindowEvent::Focused(false), 1280);
        assert!(c.cursor.is_none() && !c.left && !c.alt);
        c.view(0., 0.1, screen);
        assert_eq!(c.focus, Vec2::splat(128.));
    }

    #[test]
    fn manual_pan_speed_scales_with_width() {
        let mut near = Camera::new(false);
        let mut far = Camera::new(false);
        near.width = NEAR;
        let initial = near.focus;
        near.pan(Vec2::X * 0.1);
        far.pan(Vec2::X * 0.1);
        assert!(far.focus.distance(initial) > near.focus.distance(initial) * 4.);
    }

    #[test]
    fn follows_continuous_route_and_manual_pan_cancels_tracking() {
        let mut c = Camera::new(false);
        c.follow = true;
        let v = c.view(105., 0.016, Vec2::splat(800.));
        assert!((v.tank[1] - 214.).abs() < 0.001);
        assert_eq!(v.focus, v.tank);
        c.pan(Vec2::splat(3.));
        assert!(!c.follow);
        assert_eq!(c.focus, Vec2::splat(256.));
    }
    #[test]
    fn preview_route_has_no_jumps_and_stays_on_the_central_block() {
        for i in 0..CIRCUIT {
            let (p, yaw) = district(f32::from(i));
            let (q, next) = district(f32::from((i + 1) % CIRCUIT));
            assert!(p.min_element() >= 4000. && p.max_element() <= 4232.);
            assert!((p.distance(q) - 2.06).abs() < 0.02);
            assert!((yaw - next).cos() > 0.99);
        }
        let mut c = Camera::new(false);
        c.map(true);
        c.pan(Vec2::splat(100.));
        assert!(c.focus.max_element() <= 4660.);
        c.overview();
        assert_eq!(c.focus, Vec2::splat(4000.));
        for screen in [Vec2::new(720., 1280.), Vec2::new(1920., 1080.)] {
            c.map(true);
            c.overview();
            c.pan(Vec2::splat(-8.));
            let v = c.view(0., 0., screen);
            assert!(v.focus[0] - v.width * 0.5 >= 2976.);
            assert!(v.focus[1] - v.width * 0.5 * screen.y / (screen.x * v.pitch.sin()) >= 2975.99);
        }
    }
}
