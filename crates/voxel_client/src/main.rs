//! Interactive M1 test range. M0 binaries remain independent measurement tools.
mod audio;
mod brick_gpu;
mod camera;
mod content;
mod demolition;
mod editor;
mod hud;
mod inspect;
mod locale;
#[path = "bin/live/pacer.rs"]
mod pacer;
mod runner;
mod soundscape;
mod spectator;
mod tactics;
mod viewport;

use camera::Camera;
use content::Content;
use hud::Panel;
use locale::Labels;
use pacer::Pacer;
use runner::{Frame, Runner};
use std::{
    env, fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use viewport::Viewport;
use voxel_shared::protocol::SimCommand;
use voxel_sim::{
    range::{AIR, Chunk, EDGE, SIZE, World},
    vox_loader::AssetSet,
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode as Key, PhysicalKey},
    window::{Window, WindowId},
};

// name, map centre, width, yaw, focal height
const BOULEVARD: [TourStop; 5] = [
    ("boulevard.png", [4506., 4349.], 520., -0.38, 131.),
    ("terrace.png", [4444., 4350.], 195., 0.24, 103.),
    ("basalt.png", [4460., 4387.], 118., 0.65, 79.),
    ("flint.png", [4564., 4426.], 106., -0.66, 79.),
    ("roofs.png", [4506., 4330.], 595., 0.16, 110.),
];
const PARIS: [TourStop; 7] = [
    ("atlas.png", [4000., 4000.], 7150., 0., 113.),
    ("etoile.png", [4021., 4019.], 2680., 0., 114.),
    ("arc.png", [4021., 4019.], 960., 0.82, 295.),
    ("avenue.png", [5260., 4590.], 1540., -0.44, 170.),
    ("blocks.png", [4860., 2560.], 1490., 0.29, 185.),
    ("facade.png", [4110., 2850.], 882., -0.34, 200.),
    ("west.png", [2630., 3410.], 1730., 0.9, 165.),
];
const TOUR: [TourStop; 11] = [
    ("patrol.png", [4000., 4000.], 44., 0.32, 72.),
    ("tracked.png", [4000., 4000.], 105., 1.57, 75.),
    ("carrier.png", [4000., 4000.], 89., 1.57, 74.),
    ("bridge.png", [3712., 4232.], 195., -0.49, 64.),
    ("arch.png", [4130., 3700.], 173., -0.36, 101.),
    ("paris.png", [4284., 3700.], 445., 0.19, 161.),
    ("empire.png", [4390., 3700.], 390., -0.43, 146.),
    ("wall.png", [4230., 3550.], 420., 0.22, 88.),
    ("village.png", [4335., 4330.], 346., 0.32, 86.),
    ("woods.png", [3870., 4160.], 205., -0.34, 84.),
    ("river.png", [3700., 4330.], 304., -0.61, 65.),
];
const SKY: [(&str, [f32; 2], f32, f32, f32); 7] = [
    ("paris.png", [3200., 1600.], 5600., 0.23, 1330.),
    ("empire.png", [5104., 1600.], 7100., -0.29, 1740.),
    ("limit.png", [7232., 1416.], 8100., 0.11, 2113.),
    ("arch.png", [1600., 1600.], 960., -0.38, 250.),
    ("wall.png", [6450., 1770.], 1380., 0.20, 114.),
    ("feet.png", [3200., 1600.], 1800., 0.26, 275.),
    ("crown.png", [5104., 1600.], 1400., -0.35, 3100.),
];
const BLOCKS: [(&str, [f32; 2], f32, f32, f32); 7] = [
    ("exterior.png", [4320., 4320.], 486., -0.44, 159.),
    ("ground.png", [4320., 4320.], 304., -0.27, 80.),
    ("second.png", [4320., 4320.], 304., 0.36, 111.),
    ("stairs.png", [4282., 4287.], 133., -0.36, 86.),
    ("top.png", [4320., 4320.], 343., -0.31, 240.),
    ("import.png", [4568., 4308.], 1340., 0.24, 373.),
    ("block.png", [4424., 4310.], 1660., -0.48, 358.),
];
type TourStop = (&'static str, [f32; 2], f32, f32, f32);
const RURAL: [TourStop; 7] = [
    ("grove.png", [3000., 3780.], 540., -0.32, 112.),
    ("path.png", [3175., 3840.], 410., 0.28, 98.),
    ("hedge.png", [3250., 3994.], 370., -0.37, 86.),
    ("fields.png", [3020., 4170.], 552., 0.41, 77.),
    ("hay.png", [3200., 4115.], 332., -0.52, 76.),
    ("orchard.png", [3330., 4190.], 450., 0.3, 94.),
    ("country.png", [3135., 3970.], 1360., -0.27, 90.),
];
const ESTATE: [TourStop; 8] = [
    ("farm.png", [4304., 4568.], 245., -0.48, 80.),
    ("home.png", [4312., 4312.], 298., 0.43, 96.),
    ("depot.png", [4584., 4320.], 322., -0.36, 80.),
    ("works.png", [4592., 4120.], 368., 0.46, 96.),
    ("kitchen.png", [4304., 4568.], 208., 0.22, 75.),
    ("living.png", [4312., 4312.], 243., -0.28, 107.),
    ("stock.png", [4584., 4320.], 271., 0.21, 75.),
    ("shop.png", [4592., 4120.], 304., -0.28, 80.),
];
const ROOMS: [u32; 8] = [0, 0, 0, 0, 1, 2, 1, 1];
const SLICES: [u32; 7] = [0, 1, 2, 1, 6, 0, 0];
struct Options {
    smoke_demo: bool,
    volume: u8,
    watching: Option<spectator::Mode>,
    watch_check: Option<PathBuf>,
    assets: PathBuf,
    mods: Vec<String>,
    fps: u32,
    workers: usize,
    zh: Option<bool>,
    check_assets: bool,
    inspect: bool,
    blast: bool,
    collapse: bool,
    battle: bool,
    contact: bool,
    opening: demolition::Opening,
    edge: bool,
    smoke: Option<PathBuf>,
    follow: bool,
    editor: bool,
    world: bool,
    map: Option<PathBuf>,
    saves: Option<PathBuf>,
}
impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut volume = 60;
        let mut watching = None;
        let mut watch_check = None;
        let mut root = None;
        let mut mods = Vec::new();
        let mut fps = 30;
        let mut workers = 8;
        let mut zh = None;
        let mut check_assets = false;
        let mut inspect = false;
        let mut blast = false;
        let mut collapse = false;
        let mut battle = false;
        let mut contact = false;
        let mut smoke_demo = false;
        let mut opening = demolition::Opening::Central;
        let mut edge = false;
        let mut follow = false;
        let mut editor = false;
        let mut world = false;
        let mut map = None;
        let mut saves = None;
        let mut smoke = None;
        while let Some(key) = args.next() {
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("missing value for {key}"))
            };
            match key.as_str() {
                "--volume" => {
                    volume = value()?
                        .parse::<u8>()
                        .ok()
                        .filter(|&v| v <= 100)
                        .ok_or("volume must be 0..100")?;
                }
                "--agent-port" | "--spectate" | "--agent-demo" | "--watch-check" => {
                    if watching.is_some() {
                        return Err("select one agent mode".into());
                    }
                    watching = Some(match key.as_str() {
                        "--agent-demo" => spectator::Mode::Demo,
                        "--watch-check" => {
                            watch_check = Some(PathBuf::from(value()?));
                            spectator::Mode::Demo
                        }
                        _ => {
                            let port = value()?
                                .parse::<u16>()
                                .ok()
                                .filter(|&p| p != 0)
                                .ok_or("invalid agent port")?;
                            if key == "--agent-port" {
                                spectator::Mode::Host(port)
                            } else {
                                spectator::Mode::Watch(port)
                            }
                        }
                    });
                    battle = true;
                    world = true;
                }
                "--assets" => root = Some(PathBuf::from(value()?)),
                "--mod" => {
                    let name = value()?;
                    if name.starts_with("--") {
                        return Err("missing value for --mod".into());
                    }
                    mods.push(name);
                }
                "--fps" => fps = value()?.parse().map_err(|_| "invalid FPS")?,
                "--workers" => workers = value()?.parse().map_err(|_| "invalid workers")?,
                "--check-assets" => check_assets = true,
                "--lang" => {
                    zh = match value()?.as_str() {
                        "zh-TW" => Some(true),
                        "en-US" => Some(false),
                        _ => return Err("expected zh-TW or en-US".into()),
                    }
                }
                "--smoke" => smoke = Some(PathBuf::from(value()?)),
                "--follow" => follow = true,
                "--editor" => editor = true,
                "--world" => world = true,
                "--battle" | "--contact" | "--skirmish" | "--approach" => {
                    opening = match key.as_str() {
                        "--skirmish" => demolition::Opening::LastWave,
                        "--approach" => demolition::Opening::Approach,
                        _ => demolition::Opening::Central,
                    };
                    contact = key == "--contact";
                    battle = true;
                    world = true;
                }
                "--smoke-demo" => {
                    smoke_demo = true;
                    contact = true;
                    battle = true;
                    world = true;
                }
                "--fire-demo" => {
                    opening = demolition::Opening::Fire;
                    world = true;
                }
                "--collapse" => {
                    collapse = true;
                    world = true;
                }
                "--blast" => {
                    world = true;
                    blast = true;
                }
                "--inspect" => {
                    world = true;
                    inspect = true;
                }
                "--map" => {
                    editor = true;
                    map = Some(PathBuf::from(value()?));
                }
                "--saves" => saves = Some(PathBuf::from(value()?)),
                "--edge-scroll" => edge = true,
                _ => return Err(format!("unknown option {key}")),
            }
        }
        if !matches!(fps, 0 | 30 | 60) || !(1..=12).contains(&workers) {
            return Err("expected 0/30/60 FPS and 1..12 workers".into());
        }
        if smoke_demo && (!contact || watching.is_some() || opening != demolition::Opening::Central)
        {
            return Err("use --smoke-demo on its own".into());
        }
        if watching.is_some() && (smoke.is_some() || contact || !mods.is_empty()) {
            return Err("watch the base battle without mods or scripted smoke".into());
        }
        if opening == demolition::Opening::Fire
            && (collapse || battle || blast || inspect || map.is_some() || follow || editor)
        {
            return Err("use --fire-demo alone on the training map".into());
        }
        if collapse {
            if battle || blast || inspect || map.is_some() || follow || editor {
                return Err("use --collapse alone on the training map".into());
            }
            opening = if mods.iter().any(|m| m == "tumble") {
                demolition::Opening::Tumble
            } else {
                demolition::Opening::Collapse
            };
        }
        if battle && (blast || inspect || map.is_some() || follow || editor) {
            return Err("use --battle with the training map and without preview options".into());
        }
        let assets = root.unwrap_or_else(|| {
            if let Ok(exe) = env::current_exe()
                && let Some(parent) = exe.parent()
                && parent.join("assets/base").is_dir()
            {
                return parent.join("assets");
            }
            PathBuf::from("assets")
        });
        Ok(Self {
            smoke_demo,
            volume,
            watching,
            watch_check,
            assets,
            mods,
            fps,
            workers,
            zh,
            check_assets,
            inspect,
            blast,
            collapse,
            battle,
            contact,
            opening,
            edge,
            smoke,
            follow,
            editor: editor && !world,
            world,
            map,
            saves,
        })
    }
}

fn dense(chunks: &[Chunk]) -> Vec<u8> {
    let [sx, sy, sz] = SIZE;
    let mut city = vec![0; sx * sy * sz];
    for c in chunks {
        let [x, y, z] = c.origin.map(|v| v as usize);
        for k in 0..EDGE {
            for j in 0..EDGE {
                let dst = x + sx * (y + j + sy * (z + k));
                let src = EDGE * (j + EDGE * k);
                city[dst..dst + EDGE].copy_from_slice(&c.cells[src..src + EDGE]);
            }
        }
    }
    city
}
struct Session {
    audio: audio::Audio,
    volume: u8,
    window: Arc<Window>,
    gpu: Viewport,
    runner: Runner,
    chunks: Arc<[Chunk]>,
    camera: Camera,
    labels: Labels,
    pacer: Pacer,
    start: Instant,
    previous: Instant,
    sample_start: Instant,
    sample_count: u32,
    fps: f32,
    frames: u64,
    uploads: u64,
    stats: bool,
    inspecting: bool,
    blasting: bool,
    damage: Option<demolition::Display>,
    tactics: Option<tactics::Tactics>,
    controls_checked: bool,
    last_view: Option<viewport::View>,
    charge: u16,
    serial: u32,
    busy: bool,
    clean_wall: bool,
    marked_wall: bool,
    before: bool,
    after: bool,
    hud: bool,
    capture: bool,
    storey: Option<u32>,
    floor_view: u8,
    sliced: u8,
    tour: usize,
    editor: Option<editor::Editor>,
    editing: bool,
    assets: Arc<AssetSet>,
    training: Option<PathBuf>,
    editor_frames: u32,
    editor_audit: String,
    failed: bool,
    long_shot: bool,
    close_shot: bool,
}
impl Session {
    fn start(el: &ActiveEventLoop, o: &Options, content: &Content) -> Result<Self, String> {
        let assets = Arc::clone(&content.assets);
        let training = content.training.clone();
        let world = World::new(&assets, o.workers)?;
        let chunks = world.chunks();
        let font = if content.labels.locale_id() == "zh-TW" {
            fs::read("C:/Windows/Fonts/msjh.ttc").ok()
        } else {
            None
        };

        let labels = if font.is_none() && content.labels.locale_id() == "zh-TW" {
            eprintln!("Cannot load msjh.ttc for zh-TW, using en-US.");
            Labels::load(&content.layers, false)?
        } else {
            content.labels.clone()
        };
        let font = font
            .or_else(|| fs::read("C:/Windows/Fonts/segoeui.ttf").ok())
            .or_else(|| fs::read("C:/Windows/Fonts/arial.ttf").ok())
            .or_else(|| fs::read("C:/Windows/Fonts/msjh.ttc").ok())
            .ok_or("no supported Windows UI font")?;
        let attrs = Window::default_attributes()
            .with_title(labels.text("title"))
            .with_inner_size(if o.world && o.smoke.is_some() {
                PhysicalSize::new(1920, 1080)
            } else {
                PhysicalSize::new(1280, 720)
            })
            .with_min_inner_size(LogicalSize::new(640, 360))
            .with_visible(false);
        let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
        let mut gpu = Viewport::new(
            Arc::clone(&window),
            &voxel_sim::destruction::rim::display_palette(&assets.material_palette),
            &dense(&chunks),
            &assets.hull.cells,
            assets.hull.size,
            &assets.turret.cells,
        )?;
        hud::font(gpu.context(), font);
        let mut camera = Camera::new(o.edge);

        let mut editor_audit = String::new();
        let mut damage = None;
        let mut lane = None;
        let editor = if o.editor || o.world {
            let mut e = editor::Editor::open(
                o,
                window.inner_size().into(),
                &labels,
                training.as_deref(),
                Arc::clone(&assets),
            )?;
            if o.world {
                let image = gpu.load_world(e.map(), o.smoke.is_some())?;
                let (mut sim, display) = demolition::create(
                    e.map(),
                    image,
                    gpu.pool().filter(|p| !p.near).map_or(0, |p| p.allocated),
                    Arc::clone(&assets),
                    (o.blast || o.battle) && o.smoke.is_some() && !o.contact,
                    o.battle,
                    o.opening,
                )?;
                if let Some(mode) = o.watching {
                    sim.feed = Some(spectator::Feed::connect(
                        mode,
                        o,
                        training.as_deref().ok_or("missing spectator map")?,
                    )?);
                }
                damage = Some(display);
                lane = Some(sim);
                camera.map(gpu.pool().is_some_and(|v| v.near));
                if o.battle {
                    camera.battle();
                    if o.mods.iter().any(|m| m == "paris") {
                        camera.district_view([4000., 3910.], 1330., 0.);
                    }
                    if o.opening == demolition::Opening::Approach {
                        camera.focus_at([2400., 4000.]);
                    }
                } else if o.collapse || o.opening == demolition::Opening::Fire {
                    if o.opening == demolition::Opening::Tumble {
                        camera.district_view([4288., 4330.], 338., -0.96);
                    } else {
                        camera.collapse();
                    }
                } else if o.blast {
                    camera.workshop();
                }
            } else {
                if o.smoke.is_some() {
                    editor_audit = e.smoke()?;
                }
                gpu.editor_mode(true);
            }
            Some(e)
        } else {
            None
        };
        if o.world
            && !o.battle
            && o.smoke.is_none()
            && o.mods
                .iter()
                .any(|m| matches!(m.as_str(), "boulevard" | "convoy"))
        {
            let (_, at, w, a, _) = BOULEVARD[0];
            camera.district_view(at, w, a);
        } else if o.world && !o.battle && o.smoke.is_none() && o.mods.iter().any(|m| m == "paris") {
            let (_, at, w, a, _) = PARIS[0];
            camera.district_view(at, w, a);
        } else if o.world && !o.battle && o.smoke.is_none() && o.mods.iter().any(|m| m == "rural") {
            let (_, at, w, a, _) = RURAL[0];
            camera.district_view(at, w, a);
        } else if o.world && !o.battle && o.smoke.is_none() && o.mods.iter().any(|m| m == "estate")
        {
            let (_, at, w, a, _) = ESTATE[0];
            camera.district_view(at, w, a);
        } else if o.world && !o.battle && o.smoke.is_none() && o.mods.iter().any(|m| m == "blocks")
        {
            let (_, at, w, a, _) = BLOCKS[0];
            camera.district_view(at, w, a);
        } else if o.world && !o.battle && o.smoke.is_none() && o.mods.iter().any(|m| m == "skyline")
        {
            let (_, at, w, a, _) = SKY[0];
            camera.district_view(at, w, a);
        } else if o.world
            && !o.battle
            && o.smoke.is_none()
            && o.mods.iter().any(|m| m == "district")
        {
            let (_, at, w, a, _) = TOUR[0];
            camera.district_view(at, w, a);
        }
        if o.follow {
            camera.track();
        }
        window.set_visible(true);
        let now = Instant::now();
        let runner = Runner::new(world, o.smoke.is_some(), lane)?;
        if o.smoke_demo {
            use voxel_sim::battle::Order;
            camera.smoke_demo();
            for (i, point) in [
                [3970., 65., 4024.],
                [3970., 65., 4044.],
                [3982., 65., 4004.],
            ]
            .into_iter()
            .enumerate()
            {
                runner.order(Order::Smoke {
                    mask: 1 << i,
                    point,
                })?;
            }
            runner.order(Order::Begin)?;
        }
        Ok(Self {
            audio: if o.smoke.is_some() || o.watch_check.is_some() {
                audio::Audio::default()
            } else {
                audio::Audio::new(&o.assets, o.volume)
            },
            volume: o.volume,
            window,
            gpu,
            runner,
            chunks,
            camera,
            labels,
            pacer: Pacer::new(now, o.fps),
            start: now,
            previous: now,
            sample_start: now,
            sample_count: 0,
            fps: 0.,
            frames: 0,
            uploads: 0,
            stats: o.smoke.is_some() && !o.follow && !o.inspect && !o.blast,
            inspecting: o.inspect,
            blasting: o.blast,
            tactics: o.battle.then(tactics::Tactics::default),
            controls_checked: o.smoke_demo,
            damage,
            last_view: None,
            charge: 7,
            serial: 0,
            busy: false,
            clean_wall: false,
            marked_wall: false,
            before: false,
            after: false,
            hud: !o.smoke_demo && !o.collapse && o.opening != demolition::Opening::Fire,
            capture: false,
            storey: None,
            floor_view: 0,
            sliced: 0,
            tour: 0,
            editor,
            editing: o.editor,
            assets,
            training,
            editor_frames: 0,
            editor_audit,
            failed: false,
            long_shot: false,
            close_shot: false,
        })
    }
    fn draw(&mut self, o: &Options) -> Result<bool, String> {
        let now = Instant::now();
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 || !self.pacer.begin(now) {
            return Ok(false);
        }
        self.gpu.begin_frame();
        if self.editing {
            let editor = self.editor.as_mut().ok_or("missing map")?;
            let shot = o
                .smoke
                .as_ref()
                .filter(|_| self.editor_frames >= 2)
                .map(|d| {
                    d.join(if self.editor_frames == 2 {
                        "scene.png"
                    } else {
                        "overview.png"
                    })
                });
            let mut view =
                self.camera
                    .view(0., 0., glam::vec2(size.width as f32, size.height as f32));
            view.turret_yaw = 0.;
            let presented = self
                .gpu
                .draw(view, |ctx| editor.paint(ctx), shot.as_deref())?;
            if !presented {
                if shot.is_some() {
                    return Err("editor capture without presentation".into());
                }
                return Ok(false);
            }
            self.editor_frames += 1;
            if let (Some(dir), Some(_)) = (&o.smoke, shot) {
                if self.editor_frames == 3 {
                    editor.overview()?;
                    return Ok(false);
                }
                self.gpu.finish_capture()?;
                self.editor_audit
                    .push_str(&format!("frames={}\n", self.editor_frames));
                fs::write(dir.join("audit.txt"), &self.editor_audit).map_err(|e| e.to_string())?;
                return Ok(true);
            }
            return Ok(false);
        }
        if let Some(message) = self.damage.as_ref().and_then(demolition::Display::status) {
            self.window
                .set_title(&format!("{} · {message}", self.labels.text("title")));
        }
        let snap = self.runner.consume()?;
        let state = snap.current;
        let pool = self.gpu.pool();
        if snap.dirty && pool.is_none() {
            for chunk in self.chunks.iter() {
                self.gpu.update_chunk(
                    chunk.origin,
                    if state.building {
                        &chunk.cells[..]
                    } else {
                        &AIR
                    },
                )?;
            }
            self.uploads += 1;
        }
        let dt = now.duration_since(self.previous).as_secs_f32().min(0.1);
        self.previous = now;
        let mut view = self.camera.view(
            snap.phase(now),
            dt,
            glam::vec2(size.width as f32, size.height as f32),
        );
        view.turret_yaw = snap.turret_yaw(now);
        // Two extra views share exactly the same framing, without moving the game camera.
        let far = o.world
            && o.smoke.is_some()
            && state.tick >= if o.collapse { 115 } else { 80 }
            && !self.long_shot
            && self.capture;
        let close = o.world && o.smoke.is_some() && state.tick >= 30 && !self.close_shot;
        // Section views exist only in the offline model inspector.
        let section_shot = !o.world
            && o.smoke.is_some()
            && self.capture
            && self.sliced < 2
            && state.tick >= 74 + u64::from(self.sliced) * 14;
        let burning =
            o.opening == demolition::Opening::Fire && self.tactics.is_none() && pool.is_some();
        let portrait = o.contact
            && !o.smoke_demo
            && o.smoke.is_some()
            && !self.before
            && (12..30).contains(&state.tick);
        let demo = o.blast && o.smoke.is_some() && !far && !close;
        let before = portrait || (demo && state.tick >= 12 && !self.before);
        let fleet_preview = o.contact
            && !o.smoke_demo
            && o.smoke.is_some()
            && !self.after
            && (52..80).contains(&state.tick);
        let after = fleet_preview || (demo && state.tick >= 95 && !self.after);
        let clean_wall = demo && !self.clean_wall && !before && state.tick >= 4 && state.tick < 22;
        let marked_wall =
            demo && !self.marked_wall && !before && state.tick >= 22 && state.tick < 42;
        let macro_view = clean_wall || marked_wall;
        if o.collapse && self.tactics.is_none() && pool.is_some() {
            // The range preview hull is not part of the collapse scene.
            view.tank = [-128.; 2];
            if o.opening == demolition::Opening::Tumble && o.smoke.is_some() {
                view.focus = [4288., 4330.];
                view.width = 338.;
                view.yaw = -0.96;
            } else if o.smoke.is_some() {
                view.focus = [4000.; 2];
                view.width = 78.;
                view.yaw = 0.52;
            }
            view.pitch = 0.46;
        } else if burning {
            view.tank = [-128.; 2];
            view.pitch = 0.4;
            if o.smoke.is_some() {
                view.width = if close {
                    55.
                } else if far {
                    96.
                } else {
                    70.
                };
            }
        } else if o.smoke_demo && o.smoke.is_some() {
            view.focus = [3963., 4028.];
            view.width = if close {
                105.
            } else if far {
                230.
            } else {
                145.
            };
            view.pitch = if far { 0.74 } else { 0.38 };
            view.yaw = -0.51;
        } else if portrait {
            view.focus = [3947., 4036.];
            view.width = 60.;
            view.pitch = 0.29;
            view.yaw = 0.86;
            if o.mods.iter().any(|m| m == "paris")
                && let Some(s) = self.damage.as_ref().and_then(|d| d.battle.as_ref())
            {
                let [x, _, z] = s.units[2].body.position;
                view.focus = [x as f32, z as f32];
                view.width = 47.;
                view.yaw = 1.86;
                view.pitch = 0.40;
            }
        } else if o.battle && close && o.mods.iter().any(|m| m == "hills") {
            view.focus = [4147., 4133.];
            view.width = 172.;
            view.yaw = 0.64;
            view.pitch = 0.57;
        } else if o.battle && close {
            view.focus = [3958., 4034.];
            view.width = 184.;
            view.yaw = -0.36;
            view.pitch = 0.53;
        } else if o.battle && far {
            view.focus = [4000., 4000.];
            view.width = 2400.;
            view.yaw = 0.36;
            view.pitch = 0.88;
        } else if macro_view {
            view.focus = [4080.25, 3929.];
            view.width = 10.;
            view.yaw = -0.13;
            view.pitch = 0.23;
        } else if before || after {
            view.focus = [4096., 3878.];
            view.width = 142.;
            view.yaw = -0.30;
            view.pitch = 0.47;
        } else if far {
            view.focus = [4000.; 2];
            view.width = 8450. * (size.width as f32 / size.height as f32).max(1.);
            view.yaw = 0.;
            view.pitch = 1.44;
        } else if close {
            view.focus = view.tank;
            view.width = 160.;
            view.pitch = 0.53;
        }
        if fleet_preview && let Some(s) = self.damage.as_ref().and_then(|d| d.battle.as_ref()) {
            let n = &s.logistics.sides[0];
            let [x, _, z] = if n.apc.active {
                n.apc.point
            } else {
                n.truck.point
            };
            view.focus = [x as f32, z as f32];
            view.pitch = 0.48;
            view.width = 105.;
            view.yaw = if n.apc.active { -0.60 } else { 0.69 };
        }
        self.gpu.section = if pool.is_some() {
            0
        } else if section_shot {
            self.sliced + 1
        } else {
            self.floor_view
        };
        let tall = o.mods.iter().any(|m| m == "skyline");
        let blocks = o.mods.iter().any(|m| m == "blocks");
        let estate = o.mods.iter().any(|m| m == "estate");
        let rural = o.mods.iter().any(|m| m == "rural");
        let exhibition = o.mods.iter().any(|m| m == "district");
        let paris = o.mods.iter().any(|m| m == "paris");
        self.gpu.paris = paris;
        if paris {
            view.focus = view.focus.map(|v| v.clamp(2000., 5999.));
            if !o.battle {
                view.tank = [-128.; 2];
            }
        }
        let boulevard = o
            .mods
            .iter()
            .any(|m| matches!(m.as_str(), "boulevard" | "convoy"));
        let stops: &[TourStop] = if boulevard {
            &BOULEVARD
        } else if paris {
            &PARIS
        } else if rural {
            &RURAL
        } else if estate {
            &ESTATE
        } else if blocks {
            &BLOCKS
        } else if tall {
            &SKY
        } else {
            &TOUR
        };
        let district = o.world
            && !o.battle
            && (boulevard || paris || rural || estate || blocks || tall || exhibition);
        let card = district
            && o.smoke.is_some()
            && !far
            && !close
            && !(state.tick >= 58 && !self.capture)
            && self.tour < stops.len()
            && state.tick >= 3 + 10 * self.tour as u64;
        if card {
            let (_, at, w, a, _) = stops[self.tour];
            view.focus = at;
            view.width = w;
            view.yaw = a;
            view.pitch = if self.tour < if exhibition { 8 } else { 4 } {
                0.40
            } else {
                0.68
            };
        }
        if section_shot {
            view.focus = [128., 128.];
            view.width = 122.;
            view.yaw = -0.45;
            view.pitch = 1.09;
        }
        if pool.is_some() {
            self.gpu.ground(
                &view,
                self.editor.as_ref().ok_or("missing map source")?.map(),
            );
        }
        if o.collapse && self.tactics.is_none() && pool.is_some() {
            self.gpu
                .focus_height(if o.opening == demolition::Opening::Tumble {
                    106.
                } else {
                    77.
                });
        } else if burning {
            self.gpu.focus_height(72.);
        } else if fleet_preview && paris {
            self.gpu.focus_height(122.);
        } else if portrait {
            self.gpu.focus_height(if paris { 119. } else { 71. });
        } else if macro_view {
            self.gpu.focus_height(80.4);
        }
        if district && (card || o.smoke.is_none()) && pool.is_some() {
            let (_, at, _, _, height) = stops[self.tour % stops.len()];
            if boulevard {
                view.pitch = [0.42, 0.22, 0.35, 0.33, 1.18][self.tour % BOULEVARD.len()];
            } else if paris {
                view.pitch = match self.tour {
                    0 | 1 => 1.57078,
                    2 => 0.39,
                    5 => 0.43,
                    _ => 0.74,
                };
            } else if tall {
                view.pitch = if self.tour < 3 { 0.33 } else { 0.47 };
            }
            let radius = if tall { 1800. } else { 110. };
            let distance = (view.focus[0] - at[0]).hypot(view.focus[1] - at[1]);
            if distance < radius {
                self.gpu
                    .focus_height(65. + (height - 65.) * (1. - distance / radius));
            }
        }
        let showcase =
            district && exhibition && self.tour < 3 && (card || o.smoke.is_none()) && !self.editing;
        if showcase {
            view.pitch = if self.tour == 0 { 0.21 } else { 0.49 };
        }
        self.gpu.cut_site = None;
        if pool.is_some() && self.tactics.is_none() && (card || o.smoke.is_none()) {
            let floor = self.storey.unwrap_or_else(|| {
                if estate {
                    ROOMS[self.tour % ROOMS.len()]
                } else if blocks {
                    SLICES[self.tour % 7]
                } else {
                    0
                }
            });
            if blocks && self.tour % 7 >= 5 {
                view.pitch = 0.43;
            }
            if floor != 0
                && let Some(editor) = self.editor.as_ref()
            {
                for [x, z, w, y, h] in editor.map().floor_towers() {
                    if (x as f32..(x + w) as f32).contains(&view.focus[0])
                        && (z as f32..(z + w) as f32).contains(&view.focus[1])
                    {
                        let top = y + (floor * 32).min(h)
                            - if floor >= h / 32 && editor.map().pitched_roof(x, z) {
                                11
                            } else {
                                1
                            };
                        self.gpu.cut_site = Some([
                            x as f32,
                            z as f32,
                            (x + w) as f32,
                            (z + w) as f32,
                            top as f32,
                        ]);
                        self.gpu.focus_height((top - 16) as f32);
                        view.pitch = if blocks && self.tour % 7 == 3 {
                            0.95
                        } else {
                            1.18
                        };
                        break;
                    }
                }
            }
        }
        if let Some(damage) = self.damage.as_mut() {
            self.gpu.publish_damage(damage, view.focus)?;
            self.gpu.sync_marks(damage)?;
            damage.sounds.flush(&self.audio, &view);
            if (clean_wall && damage.counts.visible != 0)
                || (marked_wall && damage.counts.visible < 4)
            {
                return Err("decal capture missed the intended simulation snapshot".into());
            }
        }
        let battle = self.damage.as_ref().and_then(|d| d.battle.as_ref());
        let fog = self.damage.as_ref().and_then(|d| d.fog.as_ref());
        if let Some(ui) = self.tactics.as_mut() {
            ui.fog = fog.cloned();
        }
        let observer = self.damage.as_ref().and_then(|d| d.observer.as_ref());
        if let Some(status) = observer
            && let Some(ui) = self.tactics.as_mut()
            && status.selected != 0
        {
            ui.set_selection(status.selected);
        }
        self.gpu.embers = self.damage.as_ref().map_or([[0.; 4]; 9], |d| d.embers);
        self.gpu.battle_view(battle, fog);
        if district && boulevard && o.mods.iter().any(|m| m == "convoy") && !self.editing {
            let t = if o.smoke.is_some() {
                state.tick as f32 / 30.
            } else {
                self.start.elapsed().as_secs_f32()
            };
            let d = 96. * (t * 0.36).sin();
            self.gpu.convoy(d, 0.55 * (t * 0.85).sin());
            if card || o.smoke.is_none() {
                match self.tour {
                    2 => view.focus[0] += d,
                    3 => view.focus[0] -= d,
                    _ => {}
                }
            }
        }
        if showcase {
            self.gpu.show_model(self.tour);
        }
        let floor = self
            .editor
            .as_ref()
            .filter(|_| battle.is_some())
            .map_or(0., |e| inspect::height(e.map(), view.focus));
        if let (Some(dir), Some(ui), Some(display), Some(editor)) = (
            &o.smoke,
            self.tactics.as_mut(),
            self.damage.as_ref(),
            self.editor.as_ref(),
        ) {
            if o.contact && !self.controls_checked {
                let initial = display
                    .battle
                    .as_ref()
                    .ok_or("missing initial deployment")?;
                if paris && initial.units.iter().any(|u| u.body.position[1] != 113.) {
                    return Err("Paris deployment above the plaza".into());
                }
                if initial.started.is_some() || initial.fired != 0 {
                    return Err("premature start".into());
                }
                self.runner.order(voxel_sim::battle::Order::Begin)?;
                self.controls_checked = true;
            }
            if !self.controls_checked && !o.contact {
                let log = tactics::check_controls(
                    &view,
                    glam::vec2(size.width as f32, size.height as f32),
                    editor.map(),
                    display,
                    false,
                )?;
                fs::write(dir.join("controls.txt"), log).map_err(|e| e.to_string())?;
                self.controls_checked = true;
            }
            ui.set_selection(voxel_sim::battle::FOOT);
        }
        self.last_view = pool.map(|_| view);
        // A single read-only ray is sufficient for the pointer. Real batches share the same Trace API.
        let probe = if !o.collapse
            && battle.is_none()
            && pool.is_some()
            && self.hud
            && (close || (self.inspecting && !far))
        {
            let screen = glam::vec2(size.width as f32, size.height as f32);
            let pixel = if close {
                // Target the moving turret in the scripted street capture, independent of cursor position.
                Some(screen * 0.5 - glam::vec2(0., 15. * view.pitch.cos() * screen.x / view.width))
            } else {
                self.camera.pointer()
            };
            let map = self.editor.as_ref().ok_or("missing inspection map")?.map();
            let marker = inspect::Probe::sample(
                &view,
                screen,
                pixel,
                map,
                &self.assets,
                pool.is_some_and(|p| p.near),
                self.damage.as_ref(),
            )?;
            if close && let Some(hit) = marker.hit {
                println!(
                    "probe_shape={} material={} voxel={:?}",
                    hit.shape_id, hit.material, hit.voxel
                );
            }
            Some(marker)
        } else {
            None
        };
        let panel = Panel {
            inspecting: probe.is_some(),
            blasting: self.blasting && !close && !far,
            damage: self.damage.as_ref().map(|d| d.counts),
            charge: self.charge,
            busy: self.busy,
            pool,
            failed: self.failed,
            sim_total_ms: snap.work.as_secs_f32() * 1000.,
            profile: self.gpu.profile(),
            labels: &self.labels,
            stats: self.stats && !far && !close,
            fps: self.fps,
            following: self.camera.follow,
            cpu_ms: snap.cpu.as_secs_f32() * 1000.,
            tick: state.tick,
            driving: state.driving,
            chunks: pool.map_or(if state.building { self.chunks.len() } else { 0 }, |v| {
                v.occupied
            }),
            updated: if snap.dirty && pool.is_none() {
                self.chunks.len()
            } else {
                0
            },
        };
        let impact = o.opening == demolition::Opening::Tumble
            && o.smoke.is_some()
            && self.capture
            && !self.after
            && !far
            && self
                .damage
                .as_ref()
                .and_then(|d| d.collapse.cloud)
                .is_some_and(|(_, _, age)| age >= 4);
        let shot = o
            .smoke
            .as_ref()
            .filter(|_| {
                card || section_shot
                    || impact
                    || macro_view
                    || before
                    || after
                    || far
                    || close
                    || (!self.capture
                        && state.tick
                            >= if o.battle {
                                41
                            } else if o.opening == demolition::Opening::Tumble {
                                75
                            } else if o.collapse {
                                63
                            } else {
                                60
                            })
            })
            .map(|dir| {
                dir.join(if impact {
                    "impact.png"
                } else if card {
                    stops[self.tour].0
                } else if section_shot {
                    if self.sliced == 0 {
                        "upper.png"
                    } else {
                        "interior.png"
                    }
                } else if clean_wall {
                    "shots-clean.png"
                } else if marked_wall {
                    "shots-marked.png"
                } else if portrait {
                    "infantry.png"
                } else if before {
                    "before.png"
                } else if after {
                    if fleet_preview {
                        "fleet.png"
                    } else {
                        "after.png"
                    }
                } else if far {
                    "overview.png"
                } else if close {
                    "street.png"
                } else {
                    "scene.png"
                })
            });
        let capture_watch = o.watch_check.is_some() && observer.is_some_and(|v| v.tick == 120);
        if o.watch_check.is_some()
            && (state.tick > 600 || observer.is_some_and(|v| v.ended && v.tick < 120))
        {
            return Err("spectator timeout".into());
        }
        let shot = if capture_watch {
            o.watch_check.clone()
        } else {
            shot
        };
        let presented = self.gpu.draw(
            view,
            |ctx| {
                if (self.hud || battle.is_some_and(|s| s.objectives.outcome.is_some()))
                    && !macro_view
                    && !card
                    && !section_shot
                    && !portrait
                    && !fleet_preview
                    && !showcase
                {
                    if let (Some(ui), Some(snapshot)) = (&self.tactics, battle) {
                        ui.paint(ctx, &self.labels, &view, floor, snapshot);
                        if let Some(status) = observer {
                            status.paint(ctx);
                        }
                        return;
                    }
                    panel.paint(ctx);
                    if let Some(mark) = &probe {
                        mark.paint(ctx, &self.labels, &self.assets, self.blasting);
                    }
                }
            },
            shot.as_deref(),
        )?;
        if shot.is_some() && !presented {
            return Err("capture without presentation".into());
        }
        self.tour += usize::from(card);
        self.sliced += u8::from(section_shot);
        self.long_shot |= far;
        self.close_shot |= close;
        self.clean_wall |= clean_wall;
        self.marked_wall |= marked_wall;
        self.capture |=
            shot.is_some() && !card && !far && !close && !before && !after && !macro_view;
        self.before |= before;
        self.after |= after || impact;
        self.frames += u64::from(presented);
        self.sample_count += u32::from(presented);
        if now.duration_since(self.sample_start) >= Duration::from_millis(500) {
            self.fps =
                self.sample_count as f32 / now.duration_since(self.sample_start).as_secs_f32();
            self.sample_count = 0;
            self.sample_start = now;
        }
        if capture_watch {
            self.gpu.finish_capture()?;
            println!(
                "spectator ticks=120 digest={:016x}",
                observer.unwrap().digest
            );
            return Ok(true);
        }
        if o.smoke.is_some() && state.tick == 120 {
            // Runner holds its final snapshot. Slow GPU readbacks can leave
            // tour stops pending even after the last simulation tick.
            if district
                && (self.tour < stops.len() || !self.long_shot || !self.close_shot || !self.capture)
            {
                return Ok(false);
            }
            self.gpu.finish_capture()?;
            self.report(o, &snap)?;
            if o.world {
                self.toggle_editor(o)?;
                if !self.editing || self.gpu.pool().is_some() {
                    return Err("failed to release the brick pool".into());
                }
            }
            return Ok(true);
        }
        Ok(false)
    }
    fn report(&self, o: &Options, frame: &Frame) -> Result<(), String> {
        use std::fmt::Write;
        let path = o.smoke.as_ref().ok_or("missing output path")?;
        let mut text = format!(
            "ticks={}\napplied={}\nframes={}\nuploads={}\nelapsed_us={}\nlimit={}\nworkers={}\nmax_step_ns={}\nchunks={}\n",
            frame.current.tick,
            frame.applied,
            self.frames,
            self.uploads,
            frame.elapsed.as_micros(),
            o.fps,
            o.workers,
            frame.max_cpu.as_nanos(),
            self.gpu.pool().map_or(self.chunks.len(), |p| p.occupied)
        );
        writeln!(
            &mut text,
            "language={}\nmods={}",
            self.labels.locale_id(),
            o.mods.len()
        )
        .map_err(|e| e.to_string())?;
        for (n, h) in frame.checks.iter().enumerate() {
            writeln!(&mut text, "hash_{}={h:016x}", (n + 1) * 30).map_err(|e| e.to_string())?;
        }
        let p = self.gpu.profile();
        writeln!(&mut text,"gpu_samples={}\nupload_samples={}\ntexture_bytes={}\ngpu_supported={}\nupload_supported={}\nrender_ms={}\nrecord_ms={}\ngpu_ms={}\nlast_upload_ms={}",
            p.gpu_samples,p.upload_samples,p.texture_bytes,p.gpu_supported,p.upload_supported,p.render_ms,p.record_ms,
            p.gpu_ms.map_or(String::from("n/a"),|n|n.to_string()),p.last_upload_ms.map_or(String::from("n/a"),|n|n.to_string())).map_err(|e|e.to_string())?;
        if p.gpu_samples > 0 {
            writeln!(
                &mut text,
                "gpu_mean_ms={:.4}\ngpu_peak_ms={:.4}\ngpu_over_target={}\ngpu_over_hard={}",
                p.total_gpu_ms / p.gpu_samples as f64,
                p.peak_gpu_ms,
                p.over_target,
                p.over_hard
            )
            .map_err(|e| e.to_string())?;
        }
        fs::write(path.join("audit.txt"), text).map_err(|e| e.to_string())?;
        if o.world {
            if !self.long_shot || !self.close_shot || self.gpu.pool().is_none() {
                return Err("missing world snapshots".into());
            }
            fs::write(path.join("world.txt"), self.gpu.world_report())
                .map_err(|e| e.to_string())?;
        }
        if o.opening == demolition::Opening::Fire {
            let d = self.damage.as_ref().ok_or("missing fire display")?;
            let [lights, _, cells, _] = d.embers[0];
            if cells <= 4. || lights < 1. || d.backlog != 0 || d.counts.exhausted {
                return Err(format!("timber spread or upload failed {cells} {lights}"));
            }
            fs::write(
                path.join("fire.txt"),
                format!(
                    "visible_cells={cells} lights={lights} cuts={} backlog={}\n",
                    d.counts.cuts, d.backlog
                ),
            )
            .map_err(|e| e.to_string())?;
        }
        if o.collapse {
            let display = self.damage.as_ref().ok_or("missing collapse display")?;
            let r = display.collapse;
            fs::write(
                path.join("collapse.txt"),
                format!(
                    "spawned={} peak_pages={} tilted={} fallen={} fragments={} crushed={} queued={} exhausted={}\n",
                    r.spawned,
                    r.peak_pages,
                    r.tilted,
                    r.fallen, r.fragments, r.crushed,
                    display.backlog,
                    display.counts.exhausted
                ),
            )
            .map_err(|e| e.to_string())?;
            if (o.opening != demolition::Opening::Tumble && (r.spawned == 0 || r.peak_pages == 0))
                || r.exhausted
                || !r.tilted
                || !r.fallen
                || display.backlog != 0
                || display.counts.exhausted
                || !path.join("street.png").is_file()
                || !path.join("overview.png").is_file()
            {
                return Err(format!("incomplete collapse preview {r:?}"));
            }
        }
        if o.battle {
            let display = self.damage.as_ref().ok_or("missing battle display")?;
            let s = display.battle.as_ref().ok_or("missing battle snapshot")?;
            let losses = s.units[9..].iter().filter(|u| u.destroyed).count();
            if o.smoke_demo {
                let (frames, size) = self.gpu.smoke_stats();
                let fog = display.fog.as_ref().ok_or("no side visibility")?;
                if frames == 0 || size != [960, 540] || fog.grenades() & 7 == 7 {
                    return Err(format!(
                        "missing smoke frames={frames} size={size:?} stock={}",
                        fog.grenades()
                    ));
                }
                fs::write(
                    path.join("smoke.txt"),
                    format!(
                        "frames={frames} width={} height={} grenades={} cells={} ticks={}\n",
                        size[0],
                        size[1],
                        fog.grenades(),
                        fog.clouds().len(),
                        s.tick
                    ),
                )
                .map_err(|e| e.to_string())?;
                return Ok(());
            }
            if o.contact {
                if s.fired == 0
                    || s.hits == 0
                    || (o.mods.iter().any(|m| m == "paris")
                        && (s.started.is_none() || display.backlog > 0))
                    || display.counts.exhausted
                    || (s.tick != 120 && s.objectives.outcome.is_none())
                {
                    return Err("incomplete live exercise".into());
                }
                let known = (voxel_sim::battle::RED..voxel_sim::battle::COUNT)
                    .filter(|&i| s.visible(i) && !s.units[i].destroyed)
                    .count();
                fs::write(
                    path.join("contact.txt"),
                    format!(
                        "ticks={} fired={} hits={} confirmed={} outcome={:?} fleet={:016x}\n",
                        s.tick,
                        s.fired,
                        s.hits,
                        known,
                        s.objectives.outcome,
                        {
                            use std::hash::{Hash, Hasher};
                            let mut hash = std::collections::hash_map::DefaultHasher::new();
                            s.logistics.hash(&mut hash);
                            hash.finish()
                        }
                    ),
                )
                .map_err(|e| e.to_string())?;
                return Ok(());
            }
            if !self.controls_checked
                || s.tick != 120
                || s.cuts == 0
                || s.hits == 0
                || display.counts.exhausted
                || display.backlog > 0
            {
                return Err(format!(
                    "incomplete exercise tick={} hits={} cuts={} losses={losses}",
                    s.tick, s.hits, s.cuts
                ));
            }
            let published = display
                .fog
                .as_ref()
                .ok_or("missing equipment visibility")?
                .remains
                .len();
            let instances = self.gpu.retained_count()?;
            fs::write(
                path.join("equipment.txt"),
                format!("published={published} instances={instances}\n"),
            )
            .map_err(|e| e.to_string())?;
            if instances as usize > published {
                return Err(format!("invalid indirect count {instances}/{published}"));
            }
            fs::write(
                path.join("battle.txt"),
                format!(
                    "ticks={} fired={} hits={} cuts={} losses={losses} hash={:016x}\n",
                    s.tick, s.fired, s.hits, s.cuts, display.digest
                ),
            )
            .map_err(|e| e.to_string())?;
            fs::write(
                path.join("squad.txt"),
                format!(
                    "planned={} rebuilt={} covered={} retreating={} heavy_losses={}\n",
                    s.squad.planned,
                    s.squad.rebuilt,
                    s.squad.covered.count_ones(),
                    s.squad.retreating.count_ones(),
                    s.squad.heavy_losses
                ),
            )
            .map_err(|e| e.to_string())?;
            fs::write(path.join("staging.txt"), self.gpu.staging_report(display)?)
                .map_err(|e| e.to_string())?;
        }
        if o.blast {
            let damage = self.damage.as_ref().ok_or("missing blast snapshot")?;
            if damage.backlog != 0 {
                return Err("unfinished terrain uploads".into());
            }
            let c = damage.counts;
            if !self.clean_wall
                || !self.marked_wall
                || c.created < 4
                || c.created != c.removed_marks
                || c.visible != 0
            {
                return Err(format!(
                    "inconsistent marks clean={} marked={} created={} culled={} live={}",
                    self.clean_wall, self.marked_wall, c.created, c.removed_marks, c.visible
                ));
            }
            fs::write(
                path.join("marks.txt"),
                format!(
                    "created={} culled={} live={}\n",
                    c.created, c.removed_marks, c.visible
                ),
            )
            .map_err(|e| e.to_string())?;
            fs::write(path.join("staging.txt"), self.gpu.staging_report(damage)?)
                .map_err(|e| e.to_string())?;
            if !self.before
                || !self.after
                || c.shots != 4
                || c.cuts == 0
                || c.stains == 0
                || c.exhausted
            {
                return Err(format!(
                    "incomplete blast preview shots={} cuts={} rim={}",
                    c.shots, c.cuts, c.stains
                ));
            }
            fs::write(
                path.join("blast.txt"),
                format!(
                    "shots={} cuts={} rim={} dirty={} hash={:016x}\n",
                    c.shots, c.cuts, c.stains, c.dirty, c.hash
                ),
            )
            .map_err(|e| e.to_string())?;
        }
        let expected = if o.world { 0 } else { 2 };
        if self.frames == 0
            || frame.applied != 7
            || self.uploads != expected
            || !path.join("scene.png").is_file()
        {
            return Err("incomplete input, upload or capture".into());
        }
        Ok(())
    }
    fn ensure_map(&mut self, o: &Options) -> Result<(), String> {
        if self.editor.is_none() {
            self.editor = Some(editor::Editor::open(
                o,
                self.window.inner_size().into(),
                &self.labels,
                self.training.as_deref(),
                Arc::clone(&self.assets),
            )?);
        }
        Ok(())
    }
    fn range(&mut self, o: &Options) -> Result<(), String> {
        if self.gpu.pool().is_some() {
            self.runner.replace_world(None)?;
            self.damage = None;
            self.tactics = None;
            self.gpu.battle_view(None, None);
            self.gpu.clear_marks();
            self.blasting = false;
            self.last_view = None;
            self.gpu.leave_world()?;
            self.camera = Camera::new(o.edge);
            // Inputs in preview still pass through the runner. Restore the range once on exit.
            let state = self.runner.consume()?.current;
            for c in self.chunks.iter() {
                self.gpu
                    .update_chunk(c.origin, if state.building { &c.cells[..] } else { &AIR })?;
            }
        }
        Ok(())
    }
    fn toggle_editor(&mut self, o: &Options) -> Result<(), String> {
        self.ensure_map(o)?;
        self.range(o)?;
        self.editing = !self.editing;
        self.reset_mode();
        Ok(())
    }
    fn toggle_world(&mut self, o: &Options, battle: bool) -> Result<(), String> {
        if self.gpu.pool().is_some() {
            self.range(o)?;
        } else {
            self.ensure_map(o)?;
            let editor = self.editor.as_ref().ok_or("missing editor")?;
            let map = editor.map();
            let image = self.gpu.load_world(map, false)?;
            let allocated = self
                .gpu
                .pool()
                .filter(|p| !p.near)
                .map_or(0, |p| p.allocated);
            let (lane, display) = match demolition::create(
                map,
                image,
                allocated,
                Arc::clone(&self.assets),
                false,
                battle,
                o.opening,
            ) {
                Ok(pair) => pair,
                Err(e) => {
                    self.gpu.leave_world()?;
                    return Err(e);
                }
            };
            self.runner.replace_world(Some(lane))?;
            self.damage = Some(display);
            self.serial = 0;
            self.busy = false;
            self.camera.map(self.gpu.pool().is_some_and(|v| v.near));
            if battle {
                self.camera.battle();
                if o.opening == demolition::Opening::Approach {
                    self.camera.focus_at([2400., 4000.]);
                }
                self.tactics = Some(tactics::Tactics::default());
                self.inspecting = false;
                self.stats = false;
                self.hud = true;
            }
        }
        self.editing = false;
        self.reset_mode();
        Ok(())
    }
    fn reset_mode(&mut self) {
        self.failed = false;
        self.camera.clear_input();
        if let Some(ed) = self.editor.as_mut() {
            ed.suspend();
        }
        self.gpu.editor_mode(self.editing);
        self.previous = Instant::now();
        self.sample_count = 0;
        self.fps = 0.;
        self.sample_start = self.previous;
    }
    fn target(&mut self, magnify: bool) -> Result<(), String> {
        let (Some(view), Some(pointer), Some(d), Some(editor), Some(pool)) = (
            self.last_view,
            self.camera.pointer(),
            self.damage.as_ref(),
            self.editor.as_ref(),
            self.gpu.pool(),
        ) else {
            return Ok(());
        };
        if d.counts.exhausted || !self.camera.aiming() {
            return Ok(());
        }
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let screen = glam::vec2(size.width as f32, size.height as f32);
        let probe = inspect::Probe::sample(
            &view,
            screen,
            Some(pointer),
            editor.map(),
            &self.assets,
            pool.near,
            Some(d),
        )?;
        if magnify {
            if let Some(hit) = probe.hit {
                self.camera.magnify(hit.position, editor.map());
            }
            return Ok(());
        }
        // The movable demo vehicle accepts kinetic marks but cannot be carved.
        use voxel_sim::battlefield::{HULL, TURRET};
        if probe
            .hit
            .is_none_or(|hit| self.charge > 5 && matches!(hit.shape_id, HULL | TURRET))
        {
            return Ok(());
        }
        let shot = voxel_sim::destruction::preview_shot(probe.ray, self.serial, self.charge);
        let [x, z] = view.tank.map(f64::from);
        let pose = voxel_sim::destruction::VehiclePose {
            pivot: [x, inspect::height(editor.map(), view.tank), z],
            yaw: f64::from(view.tank_yaw),
            turret_yaw: f64::from(view.turret_yaw),
        };
        self.busy = !self.runner.fire(shot, pose)?;
        if !self.busy {
            self.serial = self.serial.wrapping_add(1);
            self.audio.play(
                if self.charge > 5 {
                    audio::Cue::Blast
                } else {
                    audio::Cue::Rifle
                },
                0.,
                0.,
            );
        }
        Ok(())
    }
    fn restore_battle(&mut self, o: &Options, realtime: bool) -> Result<(), String> {
        let map = self.editor.as_ref().ok_or("missing map")?.map();
        let allocated = self
            .gpu
            .pool()
            .filter(|p| !p.near)
            .ok_or("full map required")?
            .allocated;
        // Validate the archive in a separate lane before replacing the live world.
        let bricks = voxel_sim::map::bricks::BrickMap::build(map)?;
        let (mut lane, display) = demolition::create(
            map,
            bricks,
            allocated,
            Arc::clone(&self.assets),
            false,
            true,
            o.opening,
        )?;
        let log = lane.read_save()?;
        lane.load(log, realtime)?;
        self.gpu.load_world(map, true)?;
        self.gpu.clear_marks();
        self.runner.replace_world(Some(lane))?;
        self.damage = Some(display);
        self.tactics = Some(tactics::Tactics::default());
        self.reset_mode();
        Ok(())
    }
    fn input(&mut self, e: &WindowEvent, options: &Options) -> Result<(), String> {
        if options.world
            && !options.battle
            && options.smoke.is_none()
            && self.gpu.pool().is_some()
            && self.tactics.is_none()
            && options.mods.iter().any(|m| {
                m == "district"
                    || matches!(m.as_str(), "boulevard" | "convoy")
                    || m == "skyline"
                    || m == "blocks"
                    || m == "estate"
                    || m == "rural"
                    || m == "paris"
            })
            && matches!(e,WindowEvent::KeyboardInput{event,..} if event.state.is_pressed() && !event.repeat && event.physical_key==PhysicalKey::Code(Key::KeyJ))
        {
            let estate = options.mods.iter().any(|m| m == "estate");
            let paris = options.mods.iter().any(|m| m == "paris");
            let boulevard = options
                .mods
                .iter()
                .any(|m| matches!(m.as_str(), "boulevard" | "convoy"));
            let count = if boulevard {
                BOULEVARD.len()
            } else if paris {
                PARIS.len()
            } else if estate {
                ESTATE.len()
            } else if options.mods.iter().any(|m| m == "district") {
                TOUR.len()
            } else {
                RURAL.len()
            };
            self.tour = (self.tour + 1) % count;
            self.storey = None;
            let (_, at, w, a, _) = if boulevard {
                BOULEVARD[self.tour]
            } else if paris {
                PARIS[self.tour]
            } else if options.mods.iter().any(|m| m == "rural") {
                RURAL[self.tour]
            } else if estate {
                ESTATE[self.tour]
            } else if options.mods.iter().any(|m| m == "blocks") {
                BLOCKS[self.tour]
            } else if options.mods.iter().any(|m| m == "skyline") {
                SKY[self.tour]
            } else {
                TOUR[self.tour]
            };
            self.camera.district_view(at, w, a);
            return Ok(());
        }
        if matches!(e,WindowEvent::KeyboardInput{event,..} if event.state.is_pressed() && !event.repeat && event.physical_key==PhysicalKey::Code(Key::F8))
        {
            self.volume = match self.volume {
                0..=24 => 25,
                25..=49 => 50,
                50..=74 => 75,
                75..=99 => 100,
                _ => 0,
            };
            self.audio.set_volume(self.volume);
            self.audio.play(audio::Cue::Ui, 0., 0.);
            self.window.set_title(&format!(
                "{} · {} {}%",
                self.labels.text("title"),
                self.labels.text("volume"),
                self.volume
            ));
            return Ok(());
        }
        if options.opening == demolition::Opening::Fire {
            self.camera.input(e, self.window.inner_size().width);
            return Ok(());
        }
        if options.watching.is_some() {
            self.camera.input(e, self.window.inner_size().width);
            if matches!(e,WindowEvent::KeyboardInput{event,..} if event.state.is_pressed() && !event.repeat && event.physical_key==PhysicalKey::Code(Key::KeyH))
            {
                self.hud = !self.hud;
            }
            return Ok(());
        }
        if self.tactics.is_some()
            && options.smoke.is_none()
            && let WindowEvent::KeyboardInput { event, .. } = e
            && event.state.is_pressed()
            && !event.repeat
            && let PhysicalKey::Code(key @ (Key::F5 | Key::F9 | Key::F10)) = event.physical_key
        {
            let label = if key == Key::F5 {
                if let Some(display) = &self.damage {
                    display.request_save();
                }
                "Saving..."
            } else {
                let replay = key == Key::F10;
                match self.restore_battle(options, replay) {
                    Ok(()) if replay => "Replaying...",
                    Ok(()) => "Restored",
                    Err(e) => {
                        eprintln!("Load failed: {e}");
                        "Load failed"
                    }
                }
            };
            self.window
                .set_title(&format!("{} · {label}", self.labels.text("title")));
            return Ok(());
        }
        if let WindowEvent::KeyboardInput { event, .. } = e
            && event.state.is_pressed()
            && !event.repeat
            && (event.physical_key == PhysicalKey::Code(Key::F6)
                || (self.tactics.is_some() && event.physical_key == PhysicalKey::Code(Key::KeyR)))
        {
            let leave = self.tactics.is_some() && event.physical_key == PhysicalKey::Code(Key::F6);
            if self
                .editor
                .as_ref()
                .is_some_and(|e| !e.training_source(self.training.as_deref()))
            {
                if let Some(editor) = self.editor.as_mut() {
                    editor.preview_error();
                }
                self.failed = true;
                return Ok(());
            }
            let changed = self.range(options).and_then(|()| {
                if leave {
                    Ok(())
                } else {
                    self.toggle_world(options, true)
                }
            });
            if let Err(err) = changed {
                self.failed = true;
                if let Some(editor) = self.editor.as_mut() {
                    editor.preview_error();
                }
                eprintln!("Cannot load battle: {err}");
            }
            return Ok(());
        }
        if let WindowEvent::KeyboardInput { event, .. } = e
            && event.state.is_pressed()
            && !event.repeat
            && let PhysicalKey::Code(key @ (Key::F2 | Key::Tab | Key::F3)) = event.physical_key
        {
            let switched = if key == Key::F3 {
                self.toggle_world(options, false)
            } else {
                self.toggle_editor(options)
            };
            if let Err(err) = switched {
                self.failed = true;
                if self.editing
                    && let Some(e) = self.editor.as_mut()
                {
                    e.preview_error();
                }
                eprintln!("Cannot switch map view: {err}");
            }
            return Ok(());
        }
        if self.editing
            && let Some(ed) = self.editor.as_mut()
        {
            ed.input(e);
            if ed.leave {
                self.toggle_editor(options)?;
            }
            return Ok(());
        }
        if self.tactics.is_some()
            && matches!(e, WindowEvent::KeyboardInput{event,..} if event.physical_key==PhysicalKey::Code(Key::KeyF))
        {
            return Ok(());
        }
        self.camera.input(e, self.window.inner_size().width);
        if let Some(ui) = self.tactics.as_mut() {
            if let WindowEvent::KeyboardInput { event, .. } = e
                && event.state.is_pressed()
                && !event.repeat
                && event.physical_key == PhysicalKey::Code(Key::KeyH)
            {
                self.hud = !self.hud;
            }
            if matches!(e,WindowEvent::KeyboardInput{event,..} if event.state.is_pressed() && event.physical_key==PhysicalKey::Code(Key::Home))
            {
                self.camera.battle();
            }
            ui.set_hud(self.hud);
            let size = self.window.inner_size();
            if let (Some(view), Some(d), Some(editor)) =
                (self.last_view, self.damage.as_ref(), self.editor.as_ref())
                && let Some(order) = ui.input(
                    e,
                    &view,
                    glam::vec2(size.width as f32, size.height as f32),
                    editor.map(),
                    d,
                    false,
                )?
            {
                self.runner.order(order)?;
                self.audio.play(audio::Cue::Ui, 0., 0.);
            }
            if let Some(at) = ui.take_focus() {
                self.camera.focus_at(at);
            }
            return Ok(());
        }
        if self.blasting
            && matches!(
                e,
                WindowEvent::MouseInput {
                    button: winit::event::MouseButton::Left,
                    state: winit::event::ElementState::Pressed,
                    ..
                }
            )
        {
            return self.target(false);
        }
        if let WindowEvent::KeyboardInput { event, .. } = e
            && !event.repeat
            && event.state.is_pressed()
            && let PhysicalKey::Code(key) = event.physical_key
        {
            match key {
                Key::Space => self.runner.post(SimCommand::ToggleDrive)?,
                Key::BracketLeft => self.runner.post(SimCommand::TurnTurret(-1))?,
                Key::BracketRight => self.runner.post(SimCommand::TurnTurret(1))?,
                Key::KeyT => self.runner.post(SimCommand::CenterTurret)?,
                Key::PageDown | Key::PageUp
                    if self.gpu.pool().is_some() && self.tactics.is_none() =>
                {
                    if let (Some(v), Some(ed)) = (self.last_view, self.editor.as_ref()) {
                        for [x, z, w, _, h] in ed.map().floor_towers() {
                            if (x as f32..(x + w) as f32).contains(&v.focus[0])
                                && (z as f32..(z + w) as f32).contains(&v.focus[1])
                            {
                                let n = h / 32;
                                let cur = self
                                    .storey
                                    .unwrap_or_else(|| {
                                        if options.mods.iter().any(|m| m == "estate") {
                                            ROOMS[self.tour % ROOMS.len()]
                                        } else if options.mods.iter().any(|m| m == "blocks") {
                                            SLICES[self.tour % 7]
                                        } else {
                                            0
                                        }
                                    })
                                    .min(n);
                                self.storey = Some(
                                    if event.physical_key == PhysicalKey::Code(Key::PageDown) {
                                        (cur + n) % (n + 1)
                                    } else {
                                        (cur + 1) % (n + 1)
                                    },
                                );
                                break;
                            }
                        }
                    }
                }
                Key::PageDown if self.gpu.pool().is_none() => {
                    self.floor_view = (self.floor_view + 1) % 3
                }
                Key::PageUp if self.gpu.pool().is_none() => {
                    self.floor_view = (self.floor_view + 2) % 3
                }
                Key::KeyB if self.gpu.pool().is_none() => {
                    self.runner.post(SimCommand::ToggleBuilding)?
                }
                Key::KeyR => self.runner.post(SimCommand::Reset)?,
                Key::F1 => {
                    self.stats = !self.stats;
                    self.blasting = false;
                    self.inspecting = false;
                }
                Key::F4 if self.gpu.pool().is_some() => {
                    self.inspecting = !self.inspecting;
                    self.stats = false;
                }
                Key::F5 if self.damage.is_some() => {
                    self.blasting = !self.blasting;
                    self.busy = false;
                    self.hud = true;
                    self.stats = false;
                }
                Key::Digit1 if self.blasting => self.charge = 10,
                Key::Digit2 if self.blasting => self.charge = 11,
                Key::Digit3 if self.blasting => self.charge = 7,
                Key::Digit4 if self.blasting => self.charge = 1,
                Key::Digit5 if self.blasting => self.charge = 4,
                Key::Digit6 if self.blasting => return self.target(true),
                Key::KeyH => self.hud = !self.hud,
                _ => {}
            }
        }
        Ok(())
    }
}
struct App {
    options: Options,
    content: Content,
    live: Option<Session>,
    problem: Option<String>,
}
impl App {
    fn fail(&mut self, el: &ActiveEventLoop, problem: String) {
        self.problem = Some(problem);
        el.exit();
    }
}
impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.live.is_some() {
            return;
        }
        match Session::start(el, &self.options, &self.content) {
            Ok(l) => self.live = Some(l),
            Err(e) => self.fail(el, e),
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        let Some(l) = &mut self.live else { return };
        let smoke = self.options.smoke.is_some();
        match e {
            WindowEvent::CloseRequested => {
                if smoke {
                    self.fail(el, "closed during smoke".into())
                } else if let Some(editor) = l.editor.as_mut()
                    && !editor.close_allowed()
                {
                    if let Err(err) = l.range(&self.options) {
                        eprintln!("Map release: {err}");
                    }
                    l.editing = true;
                    l.camera.clear_input();
                    l.gpu.editor_mode(true);
                } else {
                    el.exit()
                }
            }
            WindowEvent::KeyboardInput { ref event, .. }
                if event.physical_key == PhysicalKey::Code(Key::Escape) =>
            {
                if event.state.is_pressed() && !event.repeat {
                    if smoke {
                        self.fail(el, "interrupted".into())
                    } else if l.editing {
                        if let Err(e) = l.toggle_editor(&self.options) {
                            self.fail(el, e);
                        }
                    } else if let Some(editor) = l.editor.as_mut()
                        && !editor.close_allowed()
                    {
                        if let Err(err) = l.range(&self.options) {
                            eprintln!("Map release: {err}");
                        }
                        l.editing = true;
                        l.camera.clear_input();
                        l.gpu.editor_mode(true);
                    } else {
                        el.exit()
                    }
                }
            }
            WindowEvent::Resized(s) if s.width > 0 && s.height > 0 => {
                if let Some(ed) = l.editor.as_mut() {
                    ed.resize(s.width, s.height);
                }
                if l.tactics.is_some()
                    && !smoke
                    && let Err(err) = l.input(&e, &self.options)
                {
                    self.fail(el, err);
                    return;
                }
                l.gpu.resize(s.width, s.height)
            }
            WindowEvent::RedrawRequested => match l.draw(&self.options) {
                Ok(true) => el.exit(),
                Ok(false) => {}
                Err(e) => self.fail(el, e),
            },
            _ if !smoke => {
                if let Err(e) = l.input(&e, &self.options) {
                    self.fail(el, e);
                }
            }
            _ => {}
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(l) = &self.live else { return };
        let now = Instant::now();
        let smoke = self.options.smoke.is_some() || self.options.watch_check.is_some();
        let timeout = l.start + Duration::from_secs(12);
        if smoke && now >= timeout {
            self.fail(el, "smoke timed out".into());
            return;
        }
        let size = l.window.inner_size();
        if size.width == 0 || size.height == 0 {
            el.set_control_flow(if smoke {
                ControlFlow::WaitUntil(timeout)
            } else {
                ControlFlow::Wait
            });
        } else if now >= l.pacer.next {
            l.window.request_redraw();
            el.set_control_flow(if smoke {
                ControlFlow::WaitUntil(timeout)
            } else {
                ControlFlow::Wait
            });
        } else {
            el.set_control_flow(ControlFlow::WaitUntil(l.pacer.next));
        }
    }
}

fn main() -> Result<(), String> {
    let mut options = Options::parse(env::args().skip(1))?;
    let content = Content::load(&mut options)?;
    if options.check_assets {
        return content.check(&options);
    }
    if let Some(dir) = &options.smoke {
        fs::create_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut app = App {
        options,
        content,
        live: None,
        problem: None,
    };
    EventLoop::new()
        .map_err(|e| e.to_string())?
        .run_app(&mut app)
        .map_err(|e| e.to_string())?;
    if let Some(e) = app.problem {
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_cap_and_invalid_arguments() {
        let o = Options::parse(std::iter::empty()).unwrap();
        assert_eq!((o.fps, o.workers), (30, 8));
        for args in [
            ["--volume", "101"],
            ["--workers", "0"],
            ["--fps", "90"],
            ["--lang", "bad"],
            ["--mod", "--check-assets"],
        ] {
            assert!(Options::parse(args.into_iter().map(String::from)).is_err());
        }
    }
    #[test]
    fn collapse_has_isolated_script_and_world() {
        let o = Options::parse(["--collapse"].into_iter().map(String::from)).unwrap();
        assert!(o.collapse && o.world && !o.blast && !o.battle);
        for key in ["--battle", "--blast", "--follow", "--editor", "--inspect"] {
            assert!(Options::parse(["--collapse", key].into_iter().map(String::from)).is_err());
        }
    }
    #[test]
    fn blast_requires_3d_mode() {
        let o = Options::parse(
            ["--blast", "--map", "example.vmap"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert!(o.blast && o.world && !o.editor);
    }
    #[test]
    fn inspecting_uses_the_same_world_map() {
        let o = Options::parse(
            ["--inspect", "--map", "test.vmap"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert!(o.inspect && o.world && !o.editor);
    }
    #[test]
    fn world_option_overrides_map_editor_in_either_order() {
        for a in [
            ["--world", "--map", "sample.vmap"],
            ["--map", "sample.vmap", "--world"],
        ] {
            let options = Options::parse(a.into_iter().map(String::from)).unwrap();
            assert!(options.world && !options.editor);
            assert_eq!(options.map, Some(PathBuf::from("sample.vmap")));
        }
    }
    #[test]
    fn dense_upload_reconstructs_every_cell_including_chunk_margins() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = voxel_sim::vox_loader::load_set(&root, &[]).unwrap();
        let scene = dense(&World::new(&assets, 8).unwrap().chunks());
        let b = assets.building;
        let [sx, sy, sz] = b.size.map(|n| n as usize);
        assert_eq!(
            b.cells.iter().filter(|&&v| v != 0).count(),
            scene.iter().filter(|&&v| v != 0).count()
        );
        for z in 0..sz {
            for y in 0..sy {
                let a = sx * (y + sy * z);
                let dst = (SIZE[0] - sx) / 2 + SIZE[0] * (y + SIZE[1] * (z + (SIZE[2] - sz) / 2));
                assert_eq!(&b.cells[a..a + sx], &scene[dst..dst + sx]);
            }
        }
    }
}
