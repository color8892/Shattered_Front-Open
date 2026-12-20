//! M1-04。主場景的材質格與戰車分開，只有姿態常量隨每幀改變。
mod bounds;
/// At 150 m horizontal coverage switch to the tactical overview.
pub(crate) const STRATEGIC_WIDTH: f32 = 1200.;
mod brick_audit;
mod terrain;
pub(crate) const DISTRICT_RADIUS: u32 = 1024;
use bounds::Bounds;
pub use terrain::PoolInfo;
use terrain::Terrain;
mod capture;
mod grid;
mod infantry;
mod marks;
mod pipeline;
mod profiling;
mod retained;
mod smoke;
mod travel;
pub use profiling::Profile;
use profiling::Profiler;
use std::time::Instant;

use grid::CITY;
use pipeline::{Pipelines, Targets, World};
use std::{path::Path, sync::Arc};
use voxel_sim::vox_loader::{TANK_PIVOT, TURRET_PIVOT};
use wgpu::{CurrentSurfaceTexture as Acquired, TextureFormat as Format, TextureUsages as Usage};
use winit::window::Window;

const RENDER_SCALE: f32 = 1.;

/// 正交鏡頭和車體插值。位置與視野用體素格，角度為弧度。+Y 朝上。
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub focus: [f32; 2],
    pub width: f32,
    /// 零點在 +Z 看向原點，正角朝 +X 旋轉。
    pub yaw: f32,
    /// 相對水平面的俯角。
    pub pitch: f32,
    /// 車體底部中心的 XZ 座標。
    pub tank: [f32; 2],
    pub tank_yaw: f32,
    /// 相對車身的砲塔偏航角，弧度。
    pub turret_yaw: f32,
}

#[repr(C, align(16))]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy)]
struct Parameters {
    focus_width_top: [f32; 4],
    angles: [f32; 4],
    pose: [f32; 4],
    pivot: [f32; 4],
    previous_pose: [f32; 4],
    jitter: [f32; 4],
    turret: [f32; 4],
    world: [f32; 4],
    cut_min: [f32; 4],
    cut_max: [f32; 4],
    boxes: [Bounds; 3],
    bodies: [[f32; 8]; voxel_sim::battle::COUNT],
    fleet: [[f32; 8]; 6],
    mounts: [[f32; 4]; 2],
    embers: [[f32; 4]; 9],
    joints: [[[f32; 4]; 10]; voxel_sim::battle::COUNT],
}

impl View {
    fn parameters(self, previous: Option<[f32; 4]>, top: f32) -> Result<Parameters, String> {
        let [x, z] = self.focus;
        let [tx, tz] = self.tank;
        if ![
            x,
            z,
            tx,
            tz,
            self.yaw,
            self.tank_yaw,
            self.turret_yaw,
            self.pitch,
            self.width,
        ]
        .iter()
        .all(|v| v.is_finite())
            || self.width <= 0.
            || !(0.01..=std::f32::consts::FRAC_PI_2).contains(&self.pitch)
        {
            return Err("invalid orthographic view".into());
        }
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let (st, ct) = self.tank_yaw.sin_cos();
        let pose = [tx, tz, st, ct];
        let (sr, cr) = self.turret_yaw.sin_cos();
        let [px, py, pz] = TANK_PIVOT;
        Ok(Parameters {
            focus_width_top: [x, z, self.width, top],
            angles: [sy, cy, sp, cp],
            pose,
            pivot: [px, py, pz, 0.],
            previous_pose: previous.unwrap_or(pose),
            jitter: [0.; 4],
            turret: [sr, cr, TURRET_PIVOT[0], TURRET_PIVOT[2]],
            world: [0.; 4],
            cut_min: [0.; 4],
            cut_max: [0.; 4],
            boxes: [Bounds::default(); 3],
            bodies: [[0.; 8]; voxel_sim::battle::COUNT],
            fleet: [[0.; 8]; 6],
            mounts: [[0., 1., 0., 0.]; 2],
            joints: [[[0.; 4]; 10]; voxel_sim::battle::COUNT],
            embers: [[0.; 4]; 9],
        })
    }
}

/// 由主視窗管理的離屏體素場景、呈現與原生解析度 egui。
pub struct Viewport {
    retained: retained::Retained,
    smoke: smoke::Plume,
    pub embers: [[f32; 4]; 9],
    joints: [[[f32; 4]; 10]; voxel_sim::battle::COUNT],
    window: Arc<Window>,
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    suspended: bool,
    editor: bool,
    pub cut_site: Option<[f32; 5]>,
    pub paris: bool,
    pub section: u8,
    top: f32,
    previous: Option<[f32; 4]>,
    world: World,
    marks: marks::Marks,
    travel: [travel::Travel; 8],
    showcase: bool,
    battle: Option<[[f32; 8]; voxel_sim::battle::COUNT]>,
    fleet: [[f32; 8]; 6],
    mounts: [[f32; 4]; 2],
    pipes: Pipelines,
    targets: Targets,
    context: egui::Context,
    overlay: egui_wgpu::Renderer,
    profiler: Profiler,
    terrain: Terrain,
    png: Option<capture::PngJob>,
    adapter: wgpu::Adapter,
    local: [Bounds; 2],
}

impl Viewport {
    /// 載入線性排列的 XYZ 材質索引，0 為空氣。調色盤最後一通道表示粗糙度。
    pub fn new(
        window: Arc<Window>,
        palette: &[[u8; 4]; 256],
        city: &[u8],
        tank: &[u8],
        tank_size: [u32; 3],
        turret: &[u8],
    ) -> Result<Self, String> {
        if city.len() != CITY.iter().product::<u32>() as usize
            || tank_size.iter().any(|&n| !(1..=256).contains(&n))
            || tank.len() != tank_size.iter().product::<u32>() as usize
            || turret.len() != tank.len()
        {
            return Err("invalid city or tank dimensions".into());
        }
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: profiling::features(&adapter),
            required_limits: crate::brick_gpu::limits(&adapter.limits())?,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let size = window.inner_size();
        let suspended = size.width == 0 || size.height == 0;
        let [w, h] = if suspended {
            [1280, 720]
        } else {
            [size.width, size.height]
        };
        let mut config = surface
            .get_default_config(&adapter, w, h)
            .ok_or("unsupported surface")?;
        let caps = surface.get_capabilities(&adapter);
        config.format = [
            Format::Bgra8Unorm,
            Format::Rgba8Unorm,
            Format::Bgra8UnormSrgb,
            Format::Rgba8UnormSrgb,
        ]
        .into_iter()
        .find(|f| caps.formats.contains(f))
        .ok_or("no 8-bit color format")?;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.usage = Usage::RENDER_ATTACHMENT | (caps.usages & Usage::COPY_SRC);
        if !suspended {
            surface.configure(&device, &config);
        }
        let world = World::new(&device, &queue, palette, city, tank, tank_size, turret);
        let pipes = Pipelines::new(&device, config.format);
        let terrain = Terrain::empty(&device, &pipes)?;
        let local = [
            Bounds::occupied(tank, tank_size),
            Bounds::occupied(turret, tank_size),
        ];
        let targets = Targets::new(&device, &world, &pipes, [w, h], RENDER_SCALE);
        let profiler = Profiler::new(&device, tank_size, targets.size);
        let context = egui::Context::default();
        let overlay = egui_wgpu::Renderer::new(&device, config.format, Default::default());
        Ok(Self {
            retained: retained::Retained::new(&device),
            smoke: smoke::Plume::new(&device),
            marks: marks::Marks::new(&device),
            embers: [[0.; 4]; 9],
            joints: [[[0.; 4]; 10]; voxel_sim::battle::COUNT],
            travel: Default::default(),
            showcase: false,
            battle: None,
            fleet: [[0.; 8]; 6],
            mounts: [[0., 1., 0., 0.]; 2],
            window,
            instance,
            surface,
            config,
            device,
            queue,
            suspended,
            editor: false,
            cut_site: None,
            paris: false,
            section: 0,
            top: CITY[1].max(tank_size[1]) as f32 + 1.,
            previous: None,
            world,
            pipes,
            targets,
            context,
            overlay,
            profiler,
            terrain,
            png: None,
            adapter,
            local,
        })
    }

    /// 通過幀率限制後、讀取模擬快照前開始計時，避免把限速休眠算入工作。
    pub fn begin_frame(&mut self) {
        self.profiler.start = Instant::now();
    }

    /// 前一幀 CPU 時間與最近已讀回的 GPU 樣本。
    pub fn profile(&self) -> Profile {
        self.profiler.profile
    }

    /// 編輯器畫滿視窗，只清除背景並繪製原生 UI。保留主場景的 GPU 資源。
    pub fn editor_mode(&mut self, enabled: bool) {
        if self.editor != enabled {
            self.previous = None;
        }
        self.editor = enabled;
    }

    /// 供主程式設定字型、縮放與 UI 樣式。
    pub fn context(&self) -> &egui::Context {
        &self.context
    }

    /// 實體像素。最小化時暫停呈現，保留既有 GPU 資源。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.suspended = width == 0 || height == 0;
        if self.suspended {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.targets = Targets::new(
            &self.device,
            &self.world,
            &self.pipes,
            [width, height],
            RENDER_SCALE,
        );
        self.profiler.resize(self.targets.size);
        self.previous = None;
    }

    /// Count integrated smoke frames and report actual ray-march dimensions.
    pub fn smoke_stats(&self) -> (u64, [u32; 2]) {
        (self.smoke.frames, self.targets.size.map(|v| v.div_ceil(2)))
    }
    /// Pack stable unit IDs into the camera upload.
    pub fn battle_view(
        &mut self,
        frame: Option<&voxel_sim::battle::Snapshot>,
        fog: Option<&voxel_sim::battle::fog::View>,
    ) {
        self.showcase = false;
        self.smoke.sources(fog);
        self.retained.source = frame.and(fog).map(|v| v.remains.clone());
        if let Some(v) = fog {
            // One byte per cell. The low two bits are the last published observation.
            let mut pixels = v.cells().to_vec();
            for &[x, _, z] in v.clouds() {
                if x < 8000 && z < 8000 {
                    pixels[(z / 32 * 250 + x / 32) as usize] |= 4;
                }
            }
            self.queue.write_buffer(&self.world.visibility, 0, &pixels);
        }
        self.fleet = [[0.; 8]; 6];
        self.mounts = [[0., 1., 0., 0.]; 2];
        if let Some(s) = frame {
            for (side, n) in s.logistics.sides.iter().enumerate() {
                for (k, site) in [n.truck, n.carrier, n.apc].into_iter().enumerate() {
                    if !site.active || (side != 0 && !fog.is_some_and(|v| v.visible(site.point))) {
                        continue;
                    }
                    let [x, y, z] = site.point.map(|p| p as f32);
                    let [dx, dz] = n.headings[k].map(f32::from);
                    let dir = glam::Vec2::new(dx, dz).normalize_or(glam::Vec2::X);
                    if k == 2 && n.gun.aim != [0, 0] {
                        let [x, z] = n.gun.aim.map(f32::from);
                        let aim = glam::Vec2::new(x, z).normalize();
                        self.mounts[side] = [
                            aim.x * dir.y - aim.y * dir.x,
                            aim.dot(dir),
                            n.gun.flash as f32,
                            0.,
                        ];
                    }
                    self.fleet[3 * side + k] =
                        [x, y, z, (k + 1) as f32, dir.x, dir.y, side as f32, 0.];
                }
            }
        }
        for (i, van) in self.fleet.iter_mut().enumerate() {
            van[7] = self.travel[i].update(*van, 0.)[0];
        }
        let joints = &mut self.joints;
        self.battle = frame.map(|snap| {
            std::array::from_fn(|i| {
                let u = snap.units[i];
                if let Some(pose) = snap.ragdolls[i] {
                    let mut lo = [f32::MAX; 3];
                    let mut hi = [f32::MIN; 3];
                    let mut shown = false;
                    for (j, p) in pose.centers.into_iter().enumerate() {
                        if u.team != 0 && !fog.is_some_and(|v| v.visible(p.map(|x| x as u32))) {
                            joints[i][j] = [0., 0., 0., -1.];
                            continue;
                        }
                        shown = true;
                        for k in 0..3 {
                            lo[k] = lo[k].min(p[k]);
                            hi[k] = hi[k].max(p[k]);
                        }
                        joints[i][j] = [p[0], p[1], p[2], f32::from((pose.detached >> j) & 1)];
                    }
                    if !shown {
                        return [0.; 8];
                    }
                    let r = (0..3).map(|k| (hi[k] - lo[k]) * 0.5).fold(0., f32::max) + 3.;
                    return [
                        (hi[0] + lo[0]) * 0.5,
                        (hi[1] + lo[1]) * 0.5,
                        (hi[2] + lo[2]) * 0.5,
                        4.,
                        0.,
                        1.,
                        r,
                        0.,
                    ];
                }
                joints[i][0][3] = f32::from(u.aid.wounds);
                if !snap.visible(i) || snap.logistics.sides[u.team as usize].aboard(i) {
                    return [0.; 8];
                }
                let [x, y, z] = u.body.position.map(|v| v as f32);
                let (s, c) = (u.yaw as f32).sin_cos();
                let (st, ct) = if u.body.mobility == voxel_sim::movement::Mobility::Tank {
                    (u.turret_yaw as f32).sin_cos()
                } else {
                    infantry::pose(&u, snap.elapsed_ticks, i).into()
                };
                let kind = if u.destroyed {
                    0.
                } else if u.body.mobility == voxel_sim::movement::Mobility::Tank {
                    2.
                } else if u.reaction.prone() || u.aid.down() {
                    3.
                } else {
                    1.
                };
                [x, y, z, kind, s, c, st, ct]
            })
        });
        // Tank slots have no infantry skeleton. Reuse the second joint for tread travel.
        for (side, i) in [voxel_sim::battle::TANK, voxel_sim::battle::COUNT - 1]
            .into_iter()
            .enumerate()
        {
            let pose = self.battle.as_ref().map_or([0.; 8], |b| b[i]);
            let d = self.travel[6 + side].update(pose, 11.);
            if pose[3] == 2. {
                joints[i][1] = [d[0], d[1], 0., 0.];
            }
        }
    }

    pub fn convoy(&mut self, distance: f32, turret: f32) {
        self.showcase = true;
        let mut bodies = [[0.; 8]; voxel_sim::battle::COUNT];
        let i = voxel_sim::battle::TANK;
        let (s, c) = turret.sin_cos();
        bodies[i] = [4460. + distance, 66., 4387., 2., 1., 0., s, c];
        self.joints[i][1] = [distance, distance, 0., 0.];
        self.fleet[0] = [4564. - distance, 66., 4426., 3., -1., 0., 0., distance];
        self.battle = Some(bodies);
    }

    /// Display-only models never enter the battle snapshot or affect orders.
    pub fn show_model(&mut self, stop: usize) {
        self.showcase = true;
        let mut bodies = [[0.; 8]; voxel_sim::battle::COUNT];
        match stop {
            0 => {
                for (i, body) in bodies.iter_mut().enumerate().take(3) {
                    let [a, b] = infantry::display_pose(i, [0, voxel_sim::battle::RED, 0][i]);
                    *body = [3989. + 11. * i as f32, 65., 4000., 1., 0., 1., a, b];
                }
            }
            1 => bodies[voxel_sim::battle::TANK] = [4000., 65., 4000., 2., 0.5, 0.8660254, 0., 1.],
            _ => self.fleet[0] = [4000., 65., 4000., 3., 0.5, 0.8660254, 0., 0.],
        }
        self.battle = Some(bodies);
    }

    /// Fix the centre of the paired close-up captures at the entry face.
    pub fn focus_height(&mut self, y: f32) {
        self.terrain.focus_y = y;
    }

    /// 更新單一 16³ 對齊區塊，origin 以 XYZ 體素座標表示。
    pub fn update_chunk(&mut self, origin: [u32; 3], cells: &[u8]) -> Result<(), String> {
        self.profiler
            .update(&self.queue, &self.world.city, origin, cells)
    }

    fn acquire(&mut self) -> Result<Option<wgpu::SurfaceTexture>, String> {
        for _ in 0..2 {
            match self.surface.get_current_texture() {
                Acquired::Success(frame) | Acquired::Suboptimal(frame) => return Ok(Some(frame)),
                Acquired::Timeout | Acquired::Occluded => return Ok(None),
                Acquired::Lost => {
                    self.surface = self
                        .instance
                        .create_surface(self.window.clone())
                        .map_err(|e| e.to_string())?;
                }
                Acquired::Outdated => {}
                Acquired::Validation => return Err("surface validation error".into()),
            }
            let size = self.window.inner_size();
            self.resize(size.width, size.height);
            if self.suspended {
                return Ok(None);
            }
        }
        Ok(None)
    }

    /// Drain the bounded screenshot writer before reporting a short run as successful.
    pub fn finish_capture(&mut self) -> Result<(), String> {
        if let Some(writer) = self.png.take() {
            writer.join().map_err(|_| "PNG encoder panicked")??;
        }
        Ok(())
    }

    /// 繪製體素及 UI。有呼叫 present 時回傳 true。擷取時會同步存含 UI 的 PNG，已存在的檔案不覆寫。
    pub fn draw(
        &mut self,
        view: View,
        ui: impl FnMut(&egui::Context),
        capture: Option<&Path>,
    ) -> Result<bool, String> {
        if capture.is_some() {
            self.finish_capture()?;
        }
        let acquire_start = Instant::now();
        let frame = if self.suspended {
            None
        } else {
            self.acquire()?
        };
        let acquire = acquire_start.elapsed();
        if frame.is_none() && capture.is_none() {
            return Ok(false);
        }
        let mut p = view.parameters(self.previous, self.top)?;
        if let Some([x, z, x1, z1, y]) = self.cut_site
            && self.terrain.info.is_some()
        {
            p.cut_min = [x, z, y, 1.];
            p.cut_max = [x1, z1, 0., 0.];
        }
        if self.terrain.info.is_none() && self.section != 0 {
            // Workshop 56 x 60 x 48 is centred in the 256 x 80 x 256 grid.
            p.cut_min = [100., 104., if self.section == 1 { 41. } else { 21. }, 1.];
            p.cut_max = [156., 152., 0., 0.];
        }
        if let Some(pool) = self.terrain.info {
            p.cut_max[3] = f32::from(self.paris);
            p.world = [
                pool.page_slots as f32,
                self.terrain.focus_y,
                self.marks.count() as f32,
                0.,
            ];
            p.pivot[3] = self.terrain.tank_y;
            let ceiling = if self.terrain.gpu.has_towers() {
                voxel_sim::map::HEIGHT as f32 + 1.
            } else {
                513.
            };
            p.focus_width_top[3] = ceiling.max(p.pivot[3] + self.top);
        }
        p.embers = self.embers;
        p.mounts = self.mounts;
        p.boxes = bounds::tree(self.local, &p);
        if let Some(bodies) = self.battle {
            if view.width >= STRATEGIC_WIDTH {
                // Skip both surface IDs and decal/debris drawing. The cache remains intact.
                p.world[2] = 0.;
                p.world[3] = 2.;
            } else {
                p.world[3] = if self.showcase { 0.5 } else { 1. };
                // Compact in camera space once, leaving a margin for cast shadows.
                let mut active = 0;
                for van in self.fleet {
                    if van[3] == 0. {
                        continue;
                    }
                    let x = van[0] - view.focus[0];
                    let z = van[2] - view.focus[1];
                    let [sy, cy, sp, cp] = p.angles;
                    if (cy * x - sy * z).abs() > view.width * 0.5 + 165.
                        || ((sy * x + cy * z) * sp - (van[1] - p.world[1]) * cp).abs()
                            > view.width * 0.5 * self.config.height as f32
                                / self.config.width as f32
                                + 165.
                    {
                        continue;
                    }
                    p.fleet[active] = van;
                    active += 1;
                }
            }
            p.bodies = bodies;
            p.joints = self.joints;
            for team in 0..2 {
                let mut lo = [f32::MAX; 3];
                let mut hi = [f32::MIN; 3];
                for body in
                    &bodies[team * voxel_sim::battle::RED..(team + 1) * voxel_sim::battle::RED]
                {
                    if body[3] == 0. {
                        continue;
                    }
                    let span = if body[3] == 2. {
                        55.
                    } else if body[3] == 4. {
                        body[6]
                    } else {
                        15.
                    };
                    for i in 0..3 {
                        lo[i] = lo[i].min(body[i] - span);
                        hi[i] = hi[i].max(body[i] + if i == 1 { span.max(25.) } else { span });
                    }
                }
                p.boxes[team] = Bounds::new(lo.into(), hi.into());
            }
        }
        let [width, height] = [self.config.width, self.config.height];
        let d = &self.device;
        let q = &self.queue;
        let plan = self.profiler.begin(d, q, !self.editor, frame.is_some())?;
        let record_start = Instant::now();
        let mut cmd = d.create_command_encoder(&Default::default());
        self.terrain.encode_damage(&mut cmd);
        self.profiler.uploads(&mut cmd, &self.world.city, plan);
        self.retained.submitted = false;
        if !self.editor {
            let retained =
                p.world[3] == 1. && self.retained.source.as_ref().is_some_and(|v| !v.is_empty());
            if retained {
                p.world[2] = p.world[2].max(1.);
            }
            let smoky = self.smoke.prepare(&mut p, q);
            q.write_buffer(&self.world.params, 0, bytemuck::bytes_of(&p));
            let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("voxel scene"),
                timestamp_writes: self.profiler.compute(plan),
            });
            pass.set_pipeline(&self.pipes.march);
            pass.set_bind_group(0, &self.targets.compute, &[]);
            pass.set_bind_group(1, &self.terrain.group, &[]);
            let [w, h] = self.targets.size;
            pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
            drop(pass);
            if p.world[2] > 0. {
                self.marks.draw(&mut cmd, &self.targets, &self.pipes);
            }
            if retained {
                self.retained
                    .encode(d, q, &mut cmd, &self.world, &self.targets);
            }
            if smoky {
                self.smoke
                    .encode(d, &mut cmd, &self.world, &self.targets, &mut self.terrain)?;
            }
        }
        let size = egui::vec2(width as f32, height as f32) / self.context.pixels_per_point();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut output = self.context.run_pass(input, ui);
        let desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: output.pixels_per_point,
        };
        let jobs = self
            .context
            .tessellate(output.shapes, output.pixels_per_point);
        for (key, changes) in output.textures_delta.set.drain() {
            for change in changes {
                self.overlay.update_texture(d, q, key, &change);
            }
        }
        let extra = self.overlay.update_buffers(d, q, &mut cmd, &jobs, &desc);
        // 沒有 COPY_SRC 的 surface 仍能擷取同一幀，重用這次 UI 的繪製清單。
        let fallback = (capture.is_some()
            && (frame.is_none() || !self.config.usage.contains(Usage::COPY_SRC)))
        .then(|| {
            d.create_texture(&wgpu::TextureDescriptor {
                label: Some("capture fallback"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.config.format,
                usage: Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
                view_formats: &[],
            })
        });
        let surface = frame.as_ref().map(|f| &f.texture);
        for (index, image) in surface.into_iter().chain(fallback.as_ref()).enumerate() {
            let target = image.create_view(&Default::default());
            let mut pass = cmd.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("blit + native UI"),
                timestamp_writes: self.profiler.render(plan.filter(|_| index == 0)),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if !self.editor {
                pass.set_pipeline(&self.pipes.blit);
                pass.set_bind_group(0, &self.targets.display, &[]);
                pass.draw(0..3, 0..1);
            }
            self.overlay
                .render(&mut pass.forget_lifetime(), &jobs, &desc);
        }
        self.profiler.resolve(&mut cmd, plan);
        let readback = capture
            .zip(fallback.as_ref().or(surface))
            .map(|(path, source)| (path, capture::Readback::encode(d, &mut cmd, source)));
        let commands = cmd.finish();
        let record = record_start.elapsed();
        q.submit(extra.into_iter().chain([commands]));
        self.profiler.submitted(plan);
        for key in output.textures_delta.free.drain() {
            self.overlay.free_texture(&key);
        }
        let presented = frame.is_some();
        if let Some(frame) = frame {
            self.window.pre_present_notify();
            q.present(frame);
            self.previous = (!self.editor).then_some(p.pose);
        }
        self.profiler.finish(acquire, record);
        if let Some((path, readback)) = readback {
            self.png = Some(
                readback
                    .save(d, path)
                    .map_err(|e| format!("{}: {e}", path.display()))?,
            );
        }
        Ok(presented)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        View {
            focus: [128., 128.],
            width: 280.,
            yaw: 0.,
            pitch: 0.75,
            tank: [214., 128.],
            tank_yaw: 0.,
            turret_yaw: 0.,
        }
    }
    #[test]
    fn zero_yaw_keeps_both_forward_axes_in_world_space() {
        let u = view().parameters(None, 81.).unwrap();
        assert_eq!(u.pose, [214., 128., 0., 1.]);
        assert_eq!(&u.angles[..2], &[0., 1.]);
        assert_eq!(u.previous_pose, u.pose);
        assert_eq!(u.pivot, [14., 0., 28., 0.]);
        let rotated = View {
            tank_yaw: std::f32::consts::FRAC_PI_2,
            ..view()
        }
        .parameters(Some(u.pose), 81.)
        .unwrap();
        assert!((rotated.pose[2] - 1.).abs() < 1e-5 && rotated.pose[3].abs() < 1e-5);
        assert_eq!(rotated.previous_pose, u.pose);
    }

    #[test]
    fn turret_pose_is_relative_to_hull() {
        let v = View {
            tank_yaw: 1.,
            turret_yaw: std::f32::consts::FRAC_PI_2,
            ..view()
        };
        let p = v.parameters(None, 81.).unwrap();
        assert!((p.turret[0] - 1.).abs() < 1e-5 && p.turret[1].abs() < 1e-5);
        assert_eq!(p.turret[2..], [TURRET_PIVOT[0], TURRET_PIVOT[2]]);
        // The original camera block is unchanged. WGSL appends two vec4f per body.
        assert_eq!(std::mem::offset_of!(Parameters, bodies), 256);
        assert_eq!(
            std::mem::size_of::<Parameters>(),
            256 + voxel_sim::battle::COUNT * (32 + 160) + 9 * 16 + 6 * 32 + 2 * 16
        );
        assert_eq!(p.bodies, [[0.; 8]; voxel_sim::battle::COUNT]);
        assert_eq!(p.fleet, [[0.; 8]; 6]);
        assert!(include_str!("viewport/params.wgsl").contains("fleet:array<UnitPose,6>"));
        assert!(
            View {
                turret_yaw: f32::NAN,
                ..v
            }
            .parameters(None, 81.)
            .is_err()
        );
    }

    #[test]
    fn cannot_project_a_horizontal_or_non_finite_camera() {
        assert!(
            View {
                pitch: 0.,
                ..view()
            }
            .parameters(None, 81.)
            .is_err()
        );
        assert!(
            View {
                width: f32::NAN,
                ..view()
            }
            .parameters(None, 81.)
            .is_err()
        );
    }
}
