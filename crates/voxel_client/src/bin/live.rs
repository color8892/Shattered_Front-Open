//! Interactive 30 Hz voxel sandbox and real-surface smoke / timing runner.
#[path = "live/bridge.rs"]
mod bridge;
#[path = "live/camera.rs"]
mod camera;
#[path = "live/gpu.rs"]
mod gpu;
#[path = "live/pacer.rs"]
mod pacer;
#[path = "live/ui.rs"]
mod ui;
#[path = "live/urban.rs"]
mod urban;
use bridge::{Bridge, Upload};
use camera::Camera;
use gpu::Gpu;
use std::{
    collections::HashSet,
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use voxel_sim::damage::{LiveInput, Sandbox};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{KeyCode as Key, PhysicalKey},
    window::{Fullscreen, Window, WindowId},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[derive(Default)]
struct Options {
    out: Option<PathBuf>,
    city: bool,
    seed: u32,
    seconds: u64,
    probe: bool,
    still: bool,
    workers: usize,
    limit: u32,
    height: u32,
    urban: Option<usize>,
    rounds: u64,
    screen: bool,
}
impl Options {
    fn parse() -> Result<Self> {
        let o = Self::from_args(std::env::args().skip(1))?;
        if let Some(p) = &o.out {
            fs::create_dir(p)?;
        }
        Ok(o)
    }
    fn from_args(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut explicit_rounds = false;
        let mut o = Self {
            city: true,
            seed: 11,
            workers: 6,
            limit: 30,
            height: 1080,
            rounds: 1,
            ..Default::default()
        };
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--open" => o.city = false,
                "--static" => o.still = true,
                "--seed" => o.seed = args.next().ok_or("seed")?.parse()?,
                "--height" => o.height = args.next().ok_or("height")?.parse()?,
                "--fps" => o.limit = args.next().ok_or("fps")?.parse()?,
                "--workers" => o.workers = args.next().ok_or("workers")?.parse()?,
                "--urban" => o.urban = Some(args.next().ok_or("people")?.parse()?),
                "--rounds" => {
                    explicit_rounds = true;
                    o.rounds = args.next().ok_or("rounds")?.parse()?;
                }
                "--test" | "--bench" | "--screen" => {
                    if o.out.is_some() {
                        return Err("choose one run mode".into());
                    }
                    o.probe = arg == "--test";
                    o.screen = arg == "--screen";
                    o.out = Some(args.next().ok_or("output directory")?.into());
                }
                _ => return Err(format!("unknown flag {arg}").into()),
            }
        }
        if !matches!(o.height, 540 | 720 | 1080) {
            return Err("--height requires 540, 720 or 1080".into());
        }
        if !matches!(o.limit, 0 | 30 | 60) {
            return Err("--fps requires 0, 30 or 60".into());
        }
        if !(1..=12).contains(&o.workers) || !matches!(o.seed, 11 | 29 | 47) {
            return Err("invalid workers or seed".into());
        }
        if let Some(n) = o.urban {
            if !matches!(n, 50 | 100) || !o.city || o.still || o.out.is_none() {
                return Err(
                    "--urban 50|100 requires --bench, --screen or --test without --open/--static"
                        .into(),
                );
            }
            if !matches!(o.rounds, 1 | 15 | 20)
                || (o.rounds > 1 && (o.seed != 29 || o.screen || o.probe))
            {
                return Err("--rounds 1|15|20 (long runs require --bench and --seed 29)".into());
            }
        } else if o.screen || explicit_rounds {
            return Err("--screen and --rounds require --urban".into());
        }
        if o.out.is_some() {
            o.seconds = if o.probe {
                4
            } else if o.screen {
                30
            } else {
                180 * o.rounds
            };
        }
        Ok(o)
    }
    fn warm(&self) -> u64 {
        if self.seconds > 0 && !self.probe && !self.screen {
            900
        } else {
            0
        }
    }
    fn hz(&self) -> u64 {
        if self.screen { 180 } else { 30 }
    }
    fn target(&self) -> u64 {
        self.warm() + self.seconds * self.hz()
    }
    fn position(&self, tick: u64) -> (u64, u64) {
        let sim = tick.saturating_sub(self.warm());
        (sim, sim.div_ceil(5400))
    }
}
// 暖機之前預先寫入長測的逐幀紀錄空間，避免逐輪首次觸頁干擾記憶體曲線。
fn samples<T: Default>(count: usize) -> Vec<T> {
    let mut rows = Vec::with_capacity(count);
    if count > 40_000 {
        rows.resize_with(count, T::default);
        std::hint::black_box(&rows);
        rows.clear();
    }
    rows
}
#[derive(Default)]
struct Frame {
    us: u64,
    tick: u64,
    ns_sim: f32,
    pages: usize,
    pending: usize,
    submit: f32,
    gpu: [f32; 3],
    span: f32,
    removed: u64,
    width: u32,
    height: u32,
    snapshot_age_us: u64,
    oldest_age: u64,
    uploaded_age: u64,
    upload_ms: f32,
}
struct Live {
    win: Arc<Window>,
    gpu: Gpu,
    sim: Bridge,
    u: Upload,
    cam: Camera,
    shown: Camera,
    pressed: HashSet<Key>,
    drag: bool,
    alt: bool,
    cursor: [f32; 2],
    pacer: pacer::Pacer,
    last: Instant,
    fps: f32,
    hud: bool,
    pulse: Option<(f32, f32, u64)>,
    frames: Vec<Frame>,
    delay: Option<(u64, usize)>,
    start_unix_us: u128,
    start_main_us: u128,
    missed_frames: usize,
}
impl Live {
    fn new(el: &ActiveEventLoop, o: &Options, main_start: Instant) -> Result<Self> {
        let win = Arc::new(
            el.create_window(
                Window::default_attributes()
                    .with_title(if o.urban.is_some() {
                        ui::strings(false).lines().nth(13).unwrap_or_default()
                    } else {
                        "Voxel RTS  /  M0-03"
                    })
                    .with_visible(false)
                    .with_resizable(o.out.is_none())
                    .with_inner_size(winit::dpi::PhysicalSize::new(1920, 1080))
                    .with_min_inner_size(winit::dpi::PhysicalSize::new(800, 450)),
            )?,
        );
        let (gpu, sim) = if let Some(people) = o.urban {
            let world = voxel_sim::urban::UrbanScenario::new(o.seed, people, o.workers)?;
            let gpu = Gpu::new(win.clone(), world.scene(), o)?;
            win.set_visible(true);
            (gpu, Bridge::start_urban(world, o)?)
        } else {
            let world = Sandbox::new(o.seed, o.workers, o.city)?;
            let gpu = Gpu::new(win.clone(), world.scene(), o)?;
            win.set_visible(true);
            let sim = Bridge::start(
                world,
                o.seconds > 0 && !o.still && !o.probe,
                o.warm(),
                o.seconds,
                o.probe,
            )?;
            (gpu, sim)
        };
        let start_main_us = sim.start.duration_since(main_start).as_micros();
        let start_unix_us = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .saturating_sub(sim.start.elapsed())
            .as_micros();
        Ok(Self {
            win,
            gpu,
            sim,
            u: Upload::new(),
            cam: Camera::new(o.city),
            shown: Camera::new(o.city),
            pressed: HashSet::new(),
            drag: false,
            alt: false,
            cursor: [0., 0.],
            last: Instant::now(),
            pacer: pacer::Pacer::new(Instant::now() + Duration::from_millis(8), o.limit),
            fps: o.limit.max(30) as f32,
            hud: true,
            pulse: None,
            frames: samples(if o.out.is_some() {
                let fps = if o.limit == 0 { 240 } else { o.limit as u64 };
                ((o.seconds + o.warm() / 30 + 1) * fps) as usize
            } else {
                0
            }),
            delay: None,
            start_main_us,
            start_unix_us,
            missed_frames: 0,
        })
    }
    fn click(&mut self) {
        let s = self.win.inner_size();
        let width = (s.width as f32).min(s.height as f32 * 16. / 9.);
        if width < 1. {
            return;
        }
        let u = (self.cursor[0] - s.width as f32 * 0.5) / width;
        let v = (self.cursor[1] - s.height as f32 * 0.5) / width;
        if u.abs() <= 0.5 && v.abs() <= 0.28125 {
            self.sim.send(self.shown.fire(u, v));
            self.pulse = Some((u, v, self.u.pair[1].tick));
        }
    }
    fn input(&mut self, e: WindowEvent) {
        match e {
            WindowEvent::Focused(false) => {
                self.pressed.clear();
                self.drag = false;
                self.alt = false;
            }
            WindowEvent::ModifiersChanged(m) => self.alt = m.state().alt_key(),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    if event.state == ElementState::Released {
                        self.pressed.remove(&key);
                        return;
                    }
                    if !self.pressed.insert(key) {
                        return;
                    }
                    match key {
                        Key::KeyR => {
                            self.sim.auto.store(false, Ordering::Relaxed);
                            self.sim.send(LiveInput::Reset);
                            self.pulse = None;
                        }
                        Key::Home => self.cam = Camera::new(self.cam.city),
                        Key::Space => {
                            self.sim.auto.fetch_xor(true, Ordering::Relaxed);
                        }
                        Key::F1 => self.hud = !self.hud,
                        Key::F11 => self.win.set_fullscreen(if self.win.fullscreen().is_none() {
                            Some(Fullscreen::Borderless(None))
                        } else {
                            None
                        }),
                        _ => {}
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(_, v) => v,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 75.,
                };
                self.cam.width = (self.cam.width * 0.85f32.powf(d)).clamp(84., 14000.);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if state == ElementState::Pressed {
                    if self.alt {
                        self.drag = true
                    } else {
                        self.click()
                    }
                } else {
                    self.drag = false
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.drag {
                    self.cam.angle += (position.x as f32 - self.cursor[0]) * 0.006;
                }
                self.cursor = [position.x as f32, position.y as f32];
            }
            _ => {}
        }
    }
    fn frame(&mut self, o: &Options) -> Result<bool> {
        let size = self.win.inner_size();
        if size.width == 0 || size.height == 0 {
            std::thread::sleep(Duration::from_millis(25));
            return Ok(false);
        }
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().clamp(0.0001, 0.1);
        self.last = now;
        self.fps = 1. / (0.9 / self.fps + 0.1 * dt);
        self.gpu.collect(&mut self.frames, false)?;
        if o.urban.is_some() && self.gpu.samples_full() {
            self.gpu.collect(&mut self.frames, true)?;
        }
        let prev = self.u.pair[1].tick;
        if o.probe && prev >= 12 && self.delay.is_none() {
            self.delay = Some((prev, self.frames.len()));

            if o.urban.is_none() {
                self.sim.send(self.shown.fire(0., 0.));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let copying = Instant::now();
        self.sim.read(&mut self.u)?;
        let received = Instant::now();
        let camera_tick = self.u.interpolate(received, o.hz());
        let copy_ms = copying.elapsed().as_secs_f32() * 1000.;
        if let Some((_, index)) = self.delay
            && self.frames.len() == index + 6
            && o.urban.is_none()
        {
            self.sim.send(LiveInput::Reset);
        }
        let snap = self.u.pair[1];
        if snap.tick < prev {
            return Err("snapshot reversal".into());
        }
        if o.urban.is_some() && o.probe {
            // 前四秒隊伍還在兩端，短探針需同時看到雙方及主牆。
            self.cam.pos = glam::Vec2::splat(4000.);
            self.cam.width = 1200.;
        } else if o.urban.is_some() {
            self.cam
                .urban_path((camera_tick - o.warm() as f32).rem_euclid(5400.) / 30.);
        } else if o.seconds > 0 && !o.probe {
            self.cam
                .path((self.sim.start.elapsed().as_secs_f32() + 30.) % 60.);
        } else {
            let key = |k| if self.pressed.contains(&k) { 1.0 } else { 0.0 };
            self.cam.angle += (key(Key::KeyE) - key(Key::KeyQ)) * dt * 1.7;
            self.cam.motion(
                (key(Key::KeyD) - key(Key::KeyA)) * dt * 0.52,
                (key(Key::KeyW) - key(Key::KeyS)) * dt * 0.52,
            );
        }
        let pulse = self.pulse.and_then(|(u, v, t)| {
            let a = (camera_tick - t as f32).max(0.) / 10.;
            (a < 1.).then_some((u, v, a))
        });
        let info = ui::Info {
            urban: o.urban.is_some(),
            actors: &self.u.shown,
            camera: self.cam.params(),
            chinese: self.gpu.chinese,
            fps: self.fps,
            cpu: snap.cost,
            gpu: self.gpu.latest,
            tick: snap.tick,
            removed: snap.removed,
            last: snap.last,
            auto: self.sim.auto.load(Ordering::Relaxed),
            pending: self.u.pending,
            hud: self.hud,
            pulse,
        };
        let id = self.frames.len();
        let capture = if self.delay.is_some_and(|(_, index)| id == index + 2) {
            o.out.as_ref().map(|dir| dir.join("impact.png"))
        } else if o.probe && id == 90 {
            o.out.as_ref().map(|dir| dir.join("live.png"))
        } else {
            None
        };
        if let Some(submit) = self.gpu.draw(&self.win, &self.u, &info, id, capture)? {
            self.shown = self.cam;
            if o.out.is_some() {
                self.frames.push(Frame {
                    us: self.sim.start.elapsed().as_micros() as u64,
                    tick: snap.tick,
                    ns_sim: snap.cost,
                    pages: self.u.pages.len(),
                    pending: self.u.pending,
                    submit: submit + copy_ms,
                    removed: snap.removed,
                    width: size.width,
                    height: size.height,
                    snapshot_age_us: received.saturating_duration_since(snap.updated).as_micros()
                        as u64,
                    oldest_age: self.u.oldest_age,
                    uploaded_age: self.u.uploaded_age,
                    upload_ms: -1.,
                    ..Default::default()
                });
            }
        } else {
            self.missed_frames += 1;
        }
        Ok(self
            .frames
            .last()
            .is_some_and(|f| f.tick >= o.target() && (o.urban.is_none() || f.pending == 0)))
    }
    fn save(&mut self, o: &Options) -> Result<()> {
        let ticks = self.sim.finish()?;
        let Some(dir) = &o.out else { return Ok(()) };
        self.gpu.collect(&mut self.frames, true)?;
        fs::write(dir.join("internal-height.txt"), o.height.to_string())?;
        fs::write(dir.join("fps-limit.txt"), o.limit.to_string())?;
        let mut log = BufWriter::new(File::create_new(dir.join("frames.csv"))?);
        writeln!(
            log,
            "frame,us,tick,sim_ms,pages,pending,submit_ms,main_ms,shadow_ms,ui_ms,span_ms,removed,w,h{}",
            if o.urban.is_some() {
                ",sim_tick,round,snapshot_age_us,oldest_age,uploaded_age,upload_ms"
            } else {
                ""
            }
        )?;
        for (i, f) in self.frames.iter().enumerate() {
            write!(
                log,
                "{i},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                f.us,
                f.tick,
                f.ns_sim,
                f.pages,
                f.pending,
                f.submit,
                f.gpu[0],
                f.gpu[1],
                f.gpu[2],
                f.span,
                f.removed,
                f.width,
                f.height
            )?;
            if o.urban.is_some() {
                let (sim, round) = o.position(f.tick);
                write!(
                    log,
                    ",{sim},{round},{},{},{},{}",
                    f.snapshot_age_us, f.oldest_age, f.uploaded_age, f.upload_ms
                )?;
            }
            writeln!(log)?;
        }
        log.flush()?;
        match ticks {
            bridge::Trace::Urban(trace) => trace.save(dir, o, self)?,
            bridge::Trace::Sandbox(ticks) => {
                let mut sim = BufWriter::new(File::create_new(dir.join("ticks.csv"))?);
                writeln!(sim, "tick,us,cpu_ns")?;
                for (t, u, n) in ticks {
                    writeln!(sim, "{t},{u},{n}")?;
                }
                sim.flush()?;
            }
        }
        if o.probe && self.delay.is_none() {
            return Err("probe never ran".into());
        }
        if self
            .frames
            .iter()
            .any(|f| f.tick >= o.warm() && (f.span <= 0. || f.gpu.iter().any(|&t| t <= 0.)))
        {
            return Err("missing GPU timestamp".into());
        }
        if let Some((before, index)) = self.delay {
            let after = self.frames.get(index).ok_or("no recovery")?;
            fs::write(
                dir.join("probe.txt"),
                format!(
                    "before={before} frame={index} after={} pages={} removed={}",
                    after.tick, after.pages, after.removed
                ),
            )?;
            if after.tick < before + 5
                || after.pending != 0
                || (o.urban.is_none()
                    && (after.pages == 0
                        || after.removed == 0
                        || !self
                            .frames
                            .iter()
                            .skip(index + 1)
                            .any(|f| f.removed == 0 && f.pages > 0)))
            {
                return Err("snapshot recovery failed".into());
            }
        }
        if self
            .frames
            .last()
            .is_none_or(|f| f.tick < o.target() || (o.urban.is_some() && f.pending > 0))
        {
            return Err("incomplete run".into());
        }
        Ok(())
    }
}
struct App {
    main_start: Instant,
    options: Options,
    live: Option<Live>,
    failure: Option<String>,
}
impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.live.is_none() {
            match Live::new(el, &self.options, self.main_start) {
                Ok(l) => self.live = Some(l),
                Err(e) => {
                    self.failure = Some(e.to_string());
                    el.exit();
                }
            }
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        let Some(l) = self.live.as_mut() else { return };
        match e {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::KeyboardInput { ref event, .. }
                if event.physical_key == PhysicalKey::Code(Key::Escape) =>
            {
                el.exit()
            }
            WindowEvent::Resized(s) => {
                if self.options.out.is_some() {
                    eprintln!("surface {:?} at {:?}", s, l.sim.start.elapsed());
                }
                l.gpu.resize(s)
            }
            WindowEvent::Occluded(hidden) if self.options.out.is_some() => {
                eprintln!("occluded={hidden} at {:?}", l.sim.start.elapsed());
            }
            WindowEvent::RedrawRequested if !l.pacer.begin(Instant::now()) => {}
            WindowEvent::RedrawRequested => match l.frame(&self.options) {
                Ok(true) => el.exit(),
                Ok(false) => {}
                Err(e) => {
                    self.failure = Some(e.to_string());
                    el.exit();
                }
            },
            e if self.options.out.is_none() => l.input(e),
            _ => {}
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(l) = &self.live {
            if self.options.out.is_some() {
                let deadline = l.sim.start
                    + Duration::from_secs(
                        self.options.warm() / 30
                            + self.options.seconds
                            + if self.options.screen { 15 } else { 10 },
                    );
                if Instant::now() >= deadline {
                    el.exit();
                    return;
                }
                el.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(deadline));
            }
            if Instant::now() >= l.pacer.next {
                l.win.request_redraw();
            } else {
                el.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(l.pacer.next));
            }
        }
    }
}
fn main() -> Result<()> {
    let mut app = App {
        main_start: Instant::now(),
        options: Options::parse()?,
        live: None,
        failure: None,
    };
    let el = EventLoop::new()?;
    el.run_app(&mut app)?;
    if let Some(msg) = app.failure {
        return Err(msg.into());
    }
    if let Some(mut live) = app.live {
        live.save(&app.options)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Options;
    fn parse(line: &str) -> super::Result<Options> {
        Options::from_args(line.split_whitespace().map(str::to_owned))
    }
    #[test]
    fn schedule_and_csv_positions() {
        let o = parse("--urban 100 --rounds 20 --bench out --seed 29 --fps 0").unwrap();
        assert_eq!(o.target(), 108900);
        for (absolute, expected) in [
            (900, (0, 0)),
            (901, (1, 1)),
            (6300, (5400, 1)),
            (6301, (5401, 2)),
            (108900, (108000, 20)),
        ] {
            assert_eq!(o.position(absolute), expected);
        }
        let screen = parse("--screen out --urban 50").unwrap();
        assert_eq!(
            (screen.warm(), screen.target(), screen.hz()),
            (0, 5400, 180)
        );
        let test = parse("--urban 50 --test out").unwrap();
        assert_eq!((test.warm(), test.target(), test.hz()), (0, 120, 30));
        let legacy = parse("--bench out --open").unwrap();
        assert_eq!(
            (legacy.warm(), legacy.target(), legacy.limit),
            (900, 6300, 30)
        );
    }
    #[test]
    fn invalid_schedules() {
        for line in [
            "--urban 50",
            "--screen out",
            "--test out --urban 51",
            "--test out --urban 100 --open",
            "--bench out --urban 50 --rounds 15",
            "--bench out --rounds 1",
            "--test out --bench out",
            "--screen out --urban 100 --rounds 15 --seed 29",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
    }
}
