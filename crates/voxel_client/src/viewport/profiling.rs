//! 成對的 GPU 時間戳與非阻塞讀回。CPU 只量主執行緒的實際經過時間。
use super::grid::{CITY, Grid};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use wgpu::{
    BufferUsages as BufferUse, CommandEncoder, Device, Features, Queue, TextureUsages as TextureUse,
};

/// CPU 為前次完成的顯示幀，GPU 為最近可讀的硬體樣本。沒有計時資料時保留 None。
#[derive(Clone, Copy, Debug, Default)]
pub struct Profile {
    pub render_ms: f32,
    pub record_ms: f32,
    pub acquire_ms: f32,
    pub upload_cpu_ms: f32,
    pub gpu_ms: Option<f32>,
    pub voxel_ms: Option<f32>,
    pub overlay_ms: Option<f32>,
    pub upload_ms: Option<f32>,
    pub last_upload_ms: Option<f32>,
    pub gpu_samples: u64,
    pub total_gpu_ms: f64,
    pub peak_gpu_ms: f32,
    pub over_target: u64,
    pub over_hard: u64,
    pub upload_samples: u64,
    pub gpu_supported: bool,
    pub upload_supported: bool,
    /// 僅場景、空區索引、暫存格及離屏色彩的資料量，不代表驅動程式實際配置。
    pub texture_bytes: u64,
}

pub(super) fn features(adapter: &wgpu::Adapter) -> Features {
    let supported = adapter.features();
    if supported.contains(Features::TIMESTAMP_QUERY) {
        supported & (Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
    } else {
        Features::empty()
    }
}

fn grid_bytes(size: [u32; 3]) -> u64 {
    size.map(u64::from).into_iter().product::<u64>()
        + size
            .map(|n| u64::from(n.div_ceil(8)))
            .into_iter()
            .product::<u64>()
}

// Queue::write_texture 在命令緩衝區之前執行。可量測的 GPU 段是從暫存格
// 到實際城市的複製。主機填寫暫存格另計 CPU 時間，不混入 GPU 時間。
struct Staging {
    grid: Grid,
    origins: Vec<[u32; 3]>,
    pending: Vec<bool>,
}
impl Staging {
    fn new(d: &Device) -> Self {
        let make = |[width, height, depth_or_array_layers]: [u32; 3]| {
            d.create_texture(&wgpu::TextureDescriptor {
                label: Some("city upload staging"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers,
                },
                dimension: wgpu::TextureDimension::D3,
                mip_level_count: 1,
                sample_count: 1,
                format: wgpu::TextureFormat::R8Uint,
                usage: TextureUse::COPY_SRC | TextureUse::COPY_DST,
                view_formats: &[],
            })
        };
        let capacity = CITY.iter().product::<u32>() as usize / 4096;
        Self {
            grid: Grid {
                cells: make(CITY),
                blocks: make(CITY.map(|n| n / 8)),
            },
            origins: Vec::with_capacity(capacity),
            pending: vec![false; capacity],
        }
    }
    fn index([x, y, z]: [u32; 3]) -> usize {
        (x / 16 + CITY[0] / 16 * (y / 16 + CITY[1] / 16 * (z / 16))) as usize
    }
    fn queue(&mut self, q: &Queue, origin: [u32; 3], cells: &[u8]) -> Result<(), String> {
        self.grid.chunk(q, origin, cells)?;
        let i = Self::index(origin);
        if !self.pending[i] {
            self.pending[i] = true;
            self.origins.push(origin);
        }
        Ok(())
    }
    fn encode(&mut self, cmd: &mut CommandEncoder, city: &Grid) {
        for origin in self.origins.drain(..) {
            self.pending[Self::index(origin)] = false;
            for (src, dst, scale) in [
                (&self.grid.cells, &city.cells, 1),
                (&self.grid.blocks, &city.blocks, 8),
            ] {
                let [x, y, z] = origin.map(|v| v / scale);
                let base = wgpu::Origin3d { x, y, z };
                let n = 16 / scale;
                cmd.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        origin: base,
                        ..src.as_image_copy()
                    },
                    wgpu::TexelCopyTextureInfo {
                        origin: base,
                        ..dst.as_image_copy()
                    },
                    wgpu::Extent3d {
                        width: n,
                        height: n,
                        depth_or_array_layers: n,
                    },
                );
            }
        }
    }
}

// 0,1 對應 blit 與 UI。若有主場景，2,3 記錄體素繪製。若有異動，
// 在已用的索引後追加兩個上傳戳，不解析任何未寫入的查詢。
#[derive(Clone, Copy, Default)]
pub(super) struct Plan {
    slot: usize,
    sequence: u64,
    scene: bool,
    copy: bool,
}
impl Plan {
    fn copy_base(self) -> u32 {
        if self.scene { 4 } else { 2 }
    }
    fn count(self) -> u32 {
        self.copy_base() + 2 * u32::from(self.copy)
    }
}

struct Slot {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    plan: Plan,
}

struct Clock {
    set: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    slots: [Slot; 6],
    latest: u64,
    last_copy: u64,
}
impl Clock {
    fn new(d: &Device) -> Self {
        let buffer = |size, usage| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("frame timestamps"),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            set: d.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("frame timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 6,
            }),
            resolved: buffer(256, BufferUse::COPY_SRC | BufferUse::QUERY_RESOLVE),
            slots: std::array::from_fn(|_| Slot {
                buffer: buffer(48, BufferUse::COPY_DST | BufferUse::MAP_READ),
                state: Arc::new(AtomicU8::new(0)),
                plan: Plan::default(),
            }),
            latest: 0,
            last_copy: 0,
        }
    }

    fn poll(&mut self, d: &Device, q: &Queue, out: &mut Profile) -> Result<(), String> {
        d.poll(wgpu::PollType::Poll).map_err(|e| e.to_string())?;
        for s in &self.slots {
            match s.state.load(Ordering::Acquire) {
                2 => {
                    let bytes = s
                        .buffer
                        .slice(..)
                        .get_mapped_range()
                        .map_err(|e| e.to_string())?;
                    let ticks: &[u64] = bytemuck::cast_slice(&bytes);
                    let elapsed =
                        |a: usize, b: usize| interval(ticks[a], ticks[b], q.get_timestamp_period());
                    let plan = s.plan;
                    let base = plan.copy_base() as usize;
                    let overlay = elapsed(0, 1);
                    let voxel = if plan.scene { elapsed(2, 3) } else { None };
                    let upload = if plan.copy {
                        elapsed(base, base + 1)
                    } else {
                        None
                    };
                    let first = if plan.copy {
                        base
                    } else if plan.scene {
                        2
                    } else {
                        0
                    };
                    let span = elapsed(first, 1);
                    if let Some(ms) = span {
                        out.total_gpu_ms += f64::from(ms);
                        out.peak_gpu_ms = out.peak_gpu_ms.max(ms);
                        out.over_target += u64::from(ms > 26.5);
                        out.over_hard += u64::from(ms > 33.33);
                        out.gpu_samples += 1;
                    }
                    if plan.sequence > self.latest {
                        self.latest = plan.sequence;
                        out.gpu_ms = span;
                        out.voxel_ms = voxel;
                        out.overlay_ms = overlay;
                        out.upload_ms = upload;
                    }
                    if upload.is_some() {
                        out.upload_samples += 1;
                        if plan.sequence > self.last_copy {
                            self.last_copy = plan.sequence;
                            out.last_upload_ms = upload;
                        }
                    }
                    drop(bytes);
                    s.buffer.unmap();
                    s.state.store(0, Ordering::Release);
                }
                3 => return Err("GPU timestamp readback failed".into()),
                _ => {}
            }
        }
        Ok(())
    }
}

fn interval(a: u64, b: u64, period_ns: f32) -> Option<f32> {
    let dt = b.checked_sub(a)? as f32 * period_ns / 1e6;
    (dt.is_finite() && dt > 0.).then_some(dt)
}

pub(super) struct Profiler {
    pub profile: Profile,
    pub start: Instant,
    pub upload_cpu: Duration,
    clock: Option<Clock>,
    staging: Option<Staging>,
    grid_bytes: u64,
    sequence: u64,
}

impl Profiler {
    pub fn new(d: &Device, tank_size: [u32; 3], size: [u32; 2]) -> Self {
        let features = d.features();
        let gpu_supported = features.contains(Features::TIMESTAMP_QUERY);
        let upload_supported = features.contains(Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        let mut s = Self {
            profile: Profile {
                gpu_supported,
                upload_supported,
                ..Profile::default()
            },
            start: Instant::now(),
            upload_cpu: Duration::ZERO,
            clock: gpu_supported.then(|| Clock::new(d)),
            staging: upload_supported.then(|| Staging::new(d)),
            grid_bytes: grid_bytes(CITY) * (1 + u64::from(upload_supported))
                + 2 * grid_bytes(tank_size),
            sequence: 0,
        };
        s.resize(size);
        s
    }
    pub fn resize(&mut self, [w, h]: [u32; 2]) {
        self.profile.texture_bytes = self.grid_bytes + u64::from(w) * u64::from(h) * 12; // RGBA8 colour + RG32Uint surface
    }
    pub fn update(
        &mut self,
        q: &Queue,
        city: &Grid,
        origin: [u32; 3],
        cells: &[u8],
    ) -> Result<(), String> {
        let begin = Instant::now();
        if let Some(staging) = &mut self.staging {
            staging.queue(q, origin, cells)?;
        } else {
            city.chunk(q, origin, cells)?;
        }
        self.upload_cpu += begin.elapsed();
        Ok(())
    }
    pub fn begin(
        &mut self,
        d: &Device,
        q: &Queue,
        scene: bool,
        presented: bool,
    ) -> Result<Option<Plan>, String> {
        let Some(clock) = &mut self.clock else {
            return Ok(None);
        };
        clock.poll(d, q, &mut self.profile)?;
        if !presented {
            return Ok(None);
        }
        self.sequence += 1;
        let copy = self.staging.as_ref().is_some_and(|s| !s.origins.is_empty());
        let slot = clock
            .slots
            .iter()
            .position(|s| s.state.load(Ordering::Acquire) == 0);
        Ok(slot.map(|slot| Plan {
            slot,
            sequence: self.sequence,
            scene,
            copy,
        }))
    }
    pub fn uploads(&mut self, cmd: &mut CommandEncoder, city: &Grid, plan: Option<Plan>) {
        let Some(staging) = &mut self.staging else {
            return;
        };
        if staging.origins.is_empty() {
            return;
        }
        let query = plan.zip(self.clock.as_ref());
        if let Some((p, c)) = query {
            cmd.write_timestamp(&c.set, p.copy_base());
        }
        staging.encode(cmd, city);
        if let Some((p, c)) = query {
            cmd.write_timestamp(&c.set, p.copy_base() + 1);
        }
    }
    pub fn compute(&self, plan: Option<Plan>) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        plan?;
        Some(wgpu::ComputePassTimestampWrites {
            query_set: &self.clock.as_ref()?.set,
            beginning_of_pass_write_index: Some(2),
            end_of_pass_write_index: Some(3),
        })
    }
    pub fn render(&self, plan: Option<Plan>) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        plan?;
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &self.clock.as_ref()?.set,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: Some(1),
        })
    }
    pub fn resolve(&self, cmd: &mut CommandEncoder, plan: Option<Plan>) {
        if let Some((p, c)) = plan.zip(self.clock.as_ref()) {
            cmd.resolve_query_set(&c.set, 0..p.count(), &c.resolved, 0);
            cmd.copy_buffer_to_buffer(
                &c.resolved,
                0,
                &c.slots[p.slot].buffer,
                0,
                u64::from(p.count()) * 8,
            );
        }
    }
    pub fn submitted(&mut self, plan: Option<Plan>) {
        if let Some((p, c)) = plan.zip(self.clock.as_mut()) {
            let slot = &mut c.slots[p.slot];
            slot.plan = p;
            slot.state.store(1, Ordering::Release);
            let state = Arc::clone(&slot.state);
            slot.buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |r| {
                    state.store(if r.is_ok() { 2 } else { 3 }, Ordering::Release);
                });
        }
    }
    pub fn finish(&mut self, acquire: Duration, record: Duration) {
        self.profile.render_ms = self.start.elapsed().as_secs_f32() * 1000.;
        self.profile.acquire_ms = acquire.as_secs_f32() * 1000.;
        self.profile.record_ms = record.as_secs_f32() * 1000.;
        self.profile.upload_cpu_ms = self.upload_cpu.as_secs_f32() * 1000.;
        self.upload_cpu = Duration::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_count_only_includes_written_slots() {
        for (scene, copy, expected) in [
            (false, false, 2),
            (false, true, 4),
            (true, false, 4),
            (true, true, 6),
        ] {
            let p = Plan {
                scene,
                copy,
                ..Plan::default()
            };
            assert_eq!(p.count(), expected);
        }
    }
    #[test]
    fn invalid_gpu_clocks_never_read_as_zero_ms() {
        assert_eq!(interval(5, 5, 1.), None);
        assert_eq!(interval(5, 4, 1.), None);
        assert_eq!(interval(5, 8, f32::NAN), None);
        assert_eq!(interval(5, 2_000_005, 0.5), Some(1.));
    }
    #[test]
    fn counts_storage_and_sparse_index_without_brick_pool() {
        assert_eq!(grid_bytes(CITY), 256 * 80 * 256 + 32 * 10 * 32);
        assert_eq!(grid_bytes([28, 24, 80]), 28 * 24 * 80 + 4 * 3 * 10);
        assert_eq!(Staging::index([240, 64, 240]), 1279);
    }
}
