use super::*;
use egui_wgpu::ScreenDescriptor;
use std::sync::atomic::{AtomicU8, Ordering};
use wgpu::{BufferUsages as U, util::DeviceExt};
struct Sample {
    read: wgpu::Buffer,
    state: Arc<AtomicU8>,
    id: usize,
}
pub struct Gpu {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    cfg: wgpu::SurfaceConfiguration,
    d: wgpu::Device,
    q: wgpu::Queue,
    main: wgpu::ComputePipeline,
    shade: wgpu::ComputePipeline,
    gb: wgpu::BindGroup,
    gs: wgpu::BindGroup,
    pages: wgpu::Buffer,
    stage: wgpu::Buffer,
    cam: wgpu::Buffer,
    groups: [u32; 2],
    hud: egui_wgpu::Renderer,
    ctx: egui::Context,
    texture: egui::TextureId,
    queries: Option<wgpu::QuerySet>,
    resolve: wgpu::Buffer,
    slots: Vec<Sample>,
    captures: Vec<std::thread::JoinHandle<std::result::Result<(), String>>>,
    pub latest: [f32; 3],
    pub upload_timestamps: bool,
    pub chinese: bool,
}
impl Gpu {
    pub fn new(win: Arc<Window>, scene: &voxel_sim::city::Scene, o: &Options) -> Result<Self> {
        let height = o.height;
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(win.clone())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let mut features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        let inside = wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        let upload_timestamps =
            o.urban.is_some() && !features.is_empty() && adapter.features().contains(inside);
        if upload_timestamps {
            features |= inside;
        }
        let count = if upload_timestamps { 8 } else { 6 };
        let (d, q) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: features,
            ..Default::default()
        }))?;
        let size = win.inner_size();
        let mut cfg = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("surface unsupported")?;
        cfg.present_mode = if o.limit == 0 {
            wgpu::PresentMode::AutoNoVsync
        } else {
            wgpu::PresentMode::AutoVsync
        };
        if let Some(f) = surface
            .get_capabilities(&adapter)
            .formats
            .into_iter()
            .find(|f| !f.is_srgb())
        {
            cfg.format = f;
        }
        if surface
            .get_capabilities(&adapter)
            .usages
            .contains(wgpu::TextureUsages::COPY_SRC)
        {
            cfg.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        surface.configure(&d, &cfg);
        let alloc = |size, usage| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let init = |contents: &[u8], usage| {
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let grid = init(bytemuck::cast_slice(scene.index()), U::STORAGE);
        let pages = init(scene.bytes(), U::STORAGE | U::COPY_DST);
        let width = height * 16 / 9;
        let pixels = alloc(u64::from(width * height * 4), U::STORAGE);
        let cam = alloc(16, U::UNIFORM | U::COPY_DST);
        let stage = alloc(bridge::UPLOAD_CAP as u64 * 4096, U::COPY_DST | U::COPY_SRC);
        let canvas = d.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        let view = canvas.create_view(&Default::default());
        let module = d.create_shader_module(wgpu::include_wgsl!("live.wgsl"));
        let pipeline = |entry| {
            d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[
                        ("raster_width", width as f64),
                        ("raster_height", height as f64),
                    ],
                    ..Default::default()
                },
                cache: None,
            })
        };
        let main = pipeline("main");
        let shade = pipeline("light");
        let mut entries: Vec<_> = [&grid, &pages, &pixels, &cam]
            .into_iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
        let gb = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &main.get_bind_group_layout(0),
            entries: &entries,
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::TextureView(&view),
        });
        let gs = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &shade.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut hud = egui_wgpu::Renderer::new(&d, cfg.format, Default::default());
        let texture = hud.register_native_texture(&d, &view, wgpu::FilterMode::Linear);
        let ctx = egui::Context::default();
        let chinese = ui::fonts(&ctx);
        let queries = (!features.is_empty()).then(|| {
            d.create_query_set(&wgpu::QuerySetDescriptor {
                label: None,
                ty: wgpu::QueryType::Timestamp,
                count,
            })
        });
        let resolve = alloc(256, U::COPY_SRC | U::QUERY_RESOLVE);
        let slots = (0..8)
            .map(|_| Sample {
                read: alloc(u64::from(count) * 8, U::COPY_DST | U::MAP_READ),
                state: Arc::new(AtomicU8::new(0)),
                id: 0,
            })
            .collect();
        Ok(Self {
            instance,
            surface,
            cfg,
            d,
            q,
            main,
            shade,
            gb,
            gs,
            pages,
            stage,
            cam,
            hud,
            ctx,
            texture,
            queries,
            resolve,
            slots,
            groups: [width.div_ceil(8), height.div_ceil(8)],
            captures: Vec::new(),
            latest: [0.; 3],
            upload_timestamps,
            chinese,
        })
    }
    pub fn resize(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        if size.width != 0 && size.height != 0 {
            self.cfg.width = size.width;
            self.cfg.height = size.height;
            self.surface.configure(&self.d, &self.cfg);
        }
    }
    /// 避免無上限模式因讀回落後而漏記幀。
    pub fn samples_full(&self) -> bool {
        self.slots
            .iter()
            .all(|s| s.state.load(Ordering::Acquire) != 0)
    }
    pub fn collect(&mut self, rows: &mut [Frame], wait: bool) -> Result<()> {
        self.d.poll(if wait {
            wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(10)),
            }
        } else {
            wgpu::PollType::Poll
        })?;
        if wait {
            for job in self.captures.drain(..) {
                job.join().map_err(|_| "capture worker panicked")??;
            }
        }
        for s in &self.slots {
            match s.state.load(Ordering::Acquire) {
                2 => {
                    let bytes = s.read.slice(..).get_mapped_range()?;
                    let ticks: &[u64] = bytemuck::cast_slice(&bytes);
                    let ms = |a: usize, b: usize| {
                        ticks[b].saturating_sub(ticks[a]) as f32 * self.q.get_timestamp_period()
                            / 1e6
                    };
                    let times = [ms(0, 1), ms(2, 3), ms(4, 5)];
                    if let Some(f) = rows.get_mut(s.id) {
                        f.gpu = times;
                        if self.upload_timestamps {
                            f.span = ms(6, 5);
                            f.upload_ms = if f.pages == 0 { 0. } else { ms(6, 7) };
                        } else {
                            f.span = ms(0, 5);
                        }
                    }
                    self.latest = times;
                    drop(bytes);
                    s.read.unmap();
                    s.state.store(0, Ordering::Release);
                }
                3 => return Err("GPU timestamp map failed".into()),
                _ => {}
            }
        }
        Ok(())
    }
    pub fn draw(
        &mut self,
        win: &Arc<Window>,
        u: &Upload,
        info: &ui::Info<'_>,
        id: usize,
        capture: Option<PathBuf>,
    ) -> Result<Option<f32>> {
        use wgpu::CurrentSurfaceTexture as Surface;
        let start = Instant::now();

        let mut cmd = self.d.create_command_encoder(&Default::default());
        self.q
            .write_buffer(&self.cam, 0, bytemuck::cast_slice(&info.camera));
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.state.load(Ordering::Acquire) == 0);
        let measure = self.queries.as_ref().filter(|_| slot.is_some());
        // 時間戳只涵蓋 GPU staging -> pages 複製。主機寫入算在 submit_ms。
        if let Some(set) = measure.filter(|_| self.upload_timestamps) {
            cmd.write_timestamp(set, 6);
        }
        if !u.pages.is_empty() {
            self.q.write_buffer(&self.stage, 0, &u.data);
            for (j, &b) in u.pages.iter().enumerate() {
                cmd.copy_buffer_to_buffer(
                    &self.stage,
                    j as u64 * 4096,
                    &self.pages,
                    b as u64 * 4096,
                    4096,
                );
            }
        }
        if let Some(set) = measure.filter(|_| self.upload_timestamps) {
            cmd.write_timestamp(set, 7);
        }
        let pre = start.elapsed();
        let target = match self.surface.get_current_texture() {
            Surface::Success(t) | Surface::Suboptimal(t) => t,
            Surface::Timeout | Surface::Occluded => {
                self.q.submit([cmd.finish()]);
                std::thread::sleep(Duration::from_millis(12));
                return Ok(None);
            }
            Surface::Lost | Surface::Outdated => {
                self.q.submit([cmd.finish()]);
                self.surface = self.instance.create_surface(win.clone())?;
                self.resize(win.inner_size());
                return Ok(None);
            }
            _ => return Err("surface validation failed".into()),
        };
        let start = Instant::now();
        let view = target.texture.create_view(&Default::default());
        for (i, (pipe, bind)) in [(&self.main, &self.gb), (&self.shade, &self.gs)]
            .into_iter()
            .enumerate()
        {
            let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: measure.map(|set| wgpu::ComputePassTimestampWrites {
                    query_set: set,
                    beginning_of_pass_write_index: Some(i as u32 * 2),
                    end_of_pass_write_index: Some(i as u32 * 2 + 1),
                }),
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(self.groups[0], self.groups[1], 1);
        }
        let [w, h] = [self.cfg.width, self.cfg.height];
        let scale = (w as f32 / 1440.).min(h as f32 / 810.).clamp(0.75, 1.7);
        let screen =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32) / scale);
        self.ctx.set_zoom_factor(scale);
        let mut out = self.ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| ui::draw(ctx, screen, self.texture, info),
        );
        let jobs = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let desc = ScreenDescriptor {
            size_in_pixels: [w, h],
            pixels_per_point: scale,
        };
        for (key, delta) in out.textures_delta.set.drain() {
            for change in delta {
                self.hud.update_texture(&self.d, &self.q, key, &change);
            }
        }
        let extra = self
            .hud
            .update_buffers(&self.d, &self.q, &mut cmd, &jobs, &desc);
        {
            let pass = cmd.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                timestamp_writes: measure.map(|set| wgpu::RenderPassTimestampWrites {
                    query_set: set,
                    beginning_of_pass_write_index: Some(4),
                    end_of_pass_write_index: Some(5),
                }),
                ..Default::default()
            });
            self.hud.render(&mut pass.forget_lifetime(), &jobs, &desc);
        }
        if let (Some(set), Some(s)) = (measure, slot.as_deref()) {
            let count = if self.upload_timestamps { 8 } else { 6 };
            cmd.resolve_query_set(set, 0..count, &self.resolve, 0);
            cmd.copy_buffer_to_buffer(&self.resolve, 0, &s.read, 0, u64::from(count) * 8);
        }
        let shot = capture
            .filter(|_| self.cfg.usage.contains(wgpu::TextureUsages::COPY_SRC))
            .map(|path| {
                let stride = (w * 4).div_ceil(256) * 256;
                let buffer = self.d.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: stride as u64 * h as u64,
                    usage: U::COPY_DST | U::MAP_READ,
                    mapped_at_creation: false,
                });
                cmd.copy_texture_to_buffer(
                    target.texture.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(stride),
                            rows_per_image: Some(h),
                        },
                    },
                    target.texture.size(),
                );
                (path, buffer, stride)
            });
        self.q.submit(extra.into_iter().chain([cmd.finish()]));
        if let (Some(_), Some(s)) = (measure, slot) {
            s.id = id;
            s.state.store(1, Ordering::Release);
            let flag = s.state.clone();
            s.read.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                flag.store(if r.is_ok() { 2 } else { 3 }, Ordering::Release)
            });
        }
        for key in out.textures_delta.free.drain() {
            self.hud.free_texture(&key);
        }
        let elapsed = (pre + start.elapsed()).as_secs_f32() * 1000.;
        win.pre_present_notify();
        self.q.present(target);
        if let Some((path, buffer, stride)) = shot {
            let (tx, rx) = std::sync::mpsc::channel();
            buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let format = self.cfg.format;
            self.captures.push(std::thread::spawn(move || {
                let write = || -> Result<()> {
                    rx.recv_timeout(Duration::from_secs(10))??;
                    let mapped = buffer.slice(..).get_mapped_range()?;
                    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
                    for row in mapped.chunks_exact(stride as usize) {
                        rgba.extend_from_slice(&row[..w as usize * 4]);
                    }
                    if format.remove_srgb_suffix() == wgpu::TextureFormat::Bgra8Unorm {
                        for px in rgba.as_chunks_mut::<4>().0 {
                            px.swap(0, 2);
                        }
                    }
                    let mut png = png::Encoder::new(BufWriter::new(File::create_new(path)?), w, h);
                    png.set_color(png::ColorType::Rgba);
                    let mut writer = png.write_header()?;
                    writer.write_image_data(&rgba)?;
                    writer.finish()?;
                    Ok(())
                };
                write().map_err(|e| e.to_string())
            }));
        }
        Ok(Some(elapsed))
    }
}
