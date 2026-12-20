use glam::Vec2;
use voxel_sim::damage::LiveInput;
#[derive(Clone, Copy)]
pub struct Camera {
    pub pos: Vec2,
    pub angle: f32,
    pub width: f32,
    pub city: bool,
}
impl Camera {
    pub fn new(city: bool) -> Self {
        Self {
            pos: if city {
                Vec2::new(4080., 4100.)
            } else {
                Vec2::new(2320., 4000.)
            },
            angle: 0.82,
            width: 580.,
            city,
        }
    }
    pub fn params(self) -> [f32; 4] {
        [
            self.pos.x,
            self.pos.y,
            self.angle,
            if self.city { self.width } else { -self.width },
        ]
    }
    pub fn motion(&mut self, x: f32, y: f32) {
        let dir = Vec2::from_angle(self.angle);
        self.pos += (dir.perp() * x + dir * y) * self.width;
        self.pos = self.pos.clamp(Vec2::ZERO, Vec2::splat(8000.));
    }
    pub fn fire(self, u: f32, v: f32) -> LiveInput {
        let mut cam = self;
        let dir = Vec2::from_angle(self.angle);
        cam.pos += (dir.perp() * u - dir * (v * 1.0_f32.hypot(0.93) / 0.93)) * self.width;
        let a = cam.pos - Vec2::from_angle(self.angle) * (127.98 / 0.93);
        LiveInput::Fire(
            [a.x.floor() as i32, 127, a.y.floor() as i32],
            [cam.pos.x.floor() as i32, 0, cam.pos.y.floor() as i32],
        )
    }
    pub fn path(&mut self, seconds: f32) {
        self.orbit(seconds, Self::new(self.city).pos);
    }
    /// 與原本 60 秒路徑相同，近景以通道和車障為中心。
    pub fn urban_path(&mut self, seconds: f32) {
        self.orbit(seconds, Vec2::new(3970., 3900.));
        // 90–120 秒在俯視與旋轉段橫跨街區，兩端平滑接回原軌跡。
        if (90.0..120.0).contains(&seconds) {
            let phase = (seconds - 90.) / 1.5;
            let i = phase.floor() as usize;
            let t = phase.fract();
            let targets = [0., 360., 0., -360., 0.];
            self.pos.x +=
                targets[i % 4] + (targets[i % 4 + 1] - targets[i % 4]) * t * t * (3. - 2. * t);
        }
    }
    fn orbit(&mut self, seconds: f32, anchor: Vec2) {
        let s = seconds % 60.;
        let phase = s % 15. / 15.;
        let wide = Vec2::splat(4000.);
        let blend = |x: f32| x * x * (3. - 2. * x);
        let t = blend(phase);
        self.angle = 0.82;
        if s < 15. {
            self.width = 280.;
            self.pos = anchor + Vec2::new(60. * t, 0.);
        } else if s < 30. {
            self.width = 280. + 770. * blend((phase * 4.).min(1.));
            self.pos = anchor + Vec2::new(60. - 230. * t, 0.);
        } else if s < 45. {
            let a = blend((phase * 4.).min(1.));
            self.width = 1050. + 12950. * a;
            self.pos = (anchor - Vec2::new(170., 0.)).lerp(wide, a);
        } else {
            self.angle += t * std::f32::consts::TAU;
            self.width = 14000. * (0.02f32).powf(t);
            self.pos = wide.lerp(anchor, t);
        }
    }
}
#[test]
fn camera_loops() {
    let mut c = Camera::new(true);
    c.path(0.);
    let a = c.params();
    c.path(60.);
    assert_eq!(a, c.params());
}
#[test]
fn projection_roundtrip() {
    let c = Camera::new(true);
    let LiveInput::Fire(_, end) = c.fire(0.19, 0.27) else {
        panic!()
    };
    let v = Vec2::from_angle(c.angle);
    let delta = (Vec2::new(end[0] as f32, end[2] as f32) - c.pos) / c.width;
    assert!((delta.dot(v.perp()) - 0.19).abs() < 0.003);
    assert!((delta.dot(v) * 0.93 / 1.0_f32.hypot(0.93) + 0.27).abs() < 0.003);
}

#[test]
fn urban_sweep_rejoins_the_loop() {
    let mut c = Camera::new(true);
    c.urban_path(0.);
    let start = c.params();
    c.urban_path(120.);
    assert_eq!(c.params(), start);
    c.urban_path(31.5);
    let x = c.pos.x;
    c.urban_path(91.5);
    assert!((c.pos.x - x - 360.).abs() < 0.001);
}
