//! Initial map plus mutable private slots. The editor and the live pool are mutually exclusive.
mod staging;
use super::{Pipelines, View, Viewport, brick_audit};
use crate::brick_gpu::{BrickGpu, CAPACITY};
use staging::Staging;
use std::time::{Duration, Instant};
use voxel_sim::map::{Map, SIDE, bricks::BrickMap};

/// Current static map usage; counts are physical slots except for the logical grid count.
#[derive(Clone, Copy)]
pub struct PoolInfo {
    pub allocated: u32,
    pub used: u32,
    pub occupied: usize,
    pub page_slots: u32,
    pub near: bool,
}

pub(super) struct Terrain {
    // Hold every reserved page, including pages with no live references in the bind group.
    pub(super) gpu: BrickGpu,
    pub(super) smoke_group: Option<wgpu::BindGroup>,
    staging: Option<Staging>,
    pub(super) group: wgpu::BindGroup,
    pub(super) info: Option<PoolInfo>,
    pub(super) tank_y: f32,
    pub(super) focus_y: f32,
    pub(super) report: String,
}
impl Terrain {
    /// Record the entire pending batch before the first draw that can see it.
    pub(super) fn encode_damage(&mut self, cmd: &mut wgpu::CommandEncoder) {
        if let Some(staging) = &mut self.staging {
            staging.encode(cmd, &self.gpu);
        }
    }

    pub(super) fn empty(device: &wgpu::Device, pipes: &Pipelines) -> Result<Self, String> {
        let gpu = BrickGpu::empty(device);
        let group = gpu.bind_group(device, &pipes.march.get_bind_group_layout(1))?;
        Ok(Self {
            gpu,
            staging: None,
            group,
            smoke_group: None,
            info: None,
            tank_y: 0.,
            focus_y: 0.,
            report: String::new(),
        })
    }
}
impl Viewport {
    /// Drop the snapshot before another map can be uploaded. Only block on a mode transition.
    pub fn leave_world(&mut self) -> Result<(), String> {
        if self.terrain.info.is_some() {
            self.device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(5)),
                })
                .map_err(|e| e.to_string())?;
            self.terrain = Terrain::empty(&self.device, &self.pipes)?;
            self.smoke.reset();
            self.previous = None;
        }
        Ok(())
    }

    /// Build one complete snapshot. For custom maps beyond capacity, show only a marked central district.
    pub fn load_world(&mut self, map: &Map, smoke: bool) -> Result<BrickMap, String> {
        self.leave_world()?;
        match self.try_world(map, smoke, false) {
            Ok(image) => Ok(image),
            Err(e) if !smoke => {
                eprintln!("Full map unavailable: {e}");
                self.try_world(map, false, true)
                    .map_err(|reason| format!("{e} / {reason}"))
            }
            err => err,
        }
    }
    fn try_world(&mut self, map: &Map, smoke: bool, near: bool) -> Result<BrickMap, String> {
        let start = Instant::now();
        let bricks = if near {
            BrickMap::build_near(map, [SIDE / 2; 2], super::DISTRICT_RADIUS)?
        } else {
            BrickMap::build(map)?
        };
        let elapsed = start.elapsed();
        let time = Instant::now();
        let gpu = BrickGpu::upload(&self.device, &self.queue, &bricks.entries, &bricks.dense)?;
        let group = gpu.bind_group(&self.device, &self.pipes.march.get_bind_group_layout(1))?;
        let upload = time.elapsed();
        let stats = &bricks.stats;
        let info = PoolInfo {
            allocated: gpu.allocated,
            used: gpu.used,
            page_slots: gpu.page_slots,
            occupied: stats.uniform + stats.dense,
            near,
        };
        let a = self.adapter.limits();
        let d = self.device.limits();
        let desc = self.adapter.get_info();
        let bytes = u64::from(CAPACITY) * 4096;
        let mut report = format!(
            concat!(
                "adapter={}\nbackend={:?}\nadapter_max_buffer={}\nadapter_max_binding={}\n",
                "device_max_buffer={}\ndevice_max_binding={}\n",
                "single_buffer_limit_ok={}\nsingle_binding_limit_ok={}\n",
                "capacity={}\nallocated={}\nused={}\npages={}\npage_slots={}\n",
                "reserved_bytes={}\nlive_bytes={}\nindex_bytes={}\n",
                "empty={}\nuniform={}\ndense={}\nbuildings={}\nnear={}\nbuild_us={}\nupload_us={}\n"
            ),
            desc.name,
            desc.backend,
            a.max_buffer_size,
            a.max_storage_buffer_binding_size,
            d.max_buffer_size,
            d.max_storage_buffer_binding_size,
            a.max_buffer_size >= bytes,
            a.max_storage_buffer_binding_size.min(a.max_buffer_size) >= bytes,
            CAPACITY,
            gpu.allocated,
            gpu.used,
            gpu.pages.len(),
            gpu.page_slots,
            gpu.pages.iter().map(wgpu::Buffer::size).sum::<u64>(),
            u64::from(gpu.used) * 4096,
            gpu.grid.size(),
            stats.empty,
            stats.uniform,
            stats.dense,
            map.buildings().len(),
            near,
            elapsed.as_micros(),
            upload.as_micros()
        );
        if smoke {
            report.push_str(&brick_audit::verify(
                &self.device,
                &self.queue,
                &gpu,
                map,
                &bricks,
            )?);
        }
        let staging = (gpu.allocated > gpu.used && !near)
            .then(|| Staging::new(&self.device, smoke))
            .transpose()?;
        self.terrain = Terrain {
            gpu,
            staging,
            group,
            smoke_group: None,
            info: Some(info),
            tank_y: 0.,
            focus_y: 0.,
            report,
        };
        self.previous = None;
        Ok(bricks)
    }

    /// Drain at most one batch, only when its staging buffer is available.
    pub fn publish_damage(
        &mut self,
        damage: &mut crate::demolition::Display,
        [x, z]: [f32; 2],
    ) -> Result<(), String> {
        let terrain = &mut self.terrain;
        let active = terrain.info.as_mut().ok_or("no map loaded")?;
        let focus = [x, terrain.focus_y, z];
        let Some(staging) = &mut terrain.staging else {
            return damage.consume(false, focus);
        };
        let start = Instant::now();
        let used = staging.prepare(&self.device, &terrain.gpu, damage, focus)?;
        if let Some(used) = used {
            active.used = active.used.max(used);
            self.profiler.upload_cpu += start.elapsed();
        }
        Ok(())
    }

    /// Only the scripted short check reads the submitted damage back from the GPU.
    pub fn staging_report(&self, damage: &crate::demolition::Display) -> Result<String, String> {
        self.terrain
            .staging
            .as_ref()
            .ok_or("no damage staging pool")?
            .report(&self.device, &self.queue, &self.terrain.gpu, damage)
    }

    /// Only the view uses elevations. Neither the camera nor interpolation writes simulation state.
    pub fn ground(&mut self, view: &View, map: &Map) {
        let y = |[x, z]: [f32; 2]| {
            let idx = |v: f32| (v as u32).min(SIDE - 1);
            f32::from(map.column(idx(x), idx(z)).height) + 1.
        };
        self.terrain.focus_y = y(view.focus);
        self.terrain.tank_y = y(view.tank);
    }
    pub fn pool(&self) -> Option<PoolInfo> {
        self.terrain.info
    }
    pub fn world_report(&self) -> &str {
        &self.terrain.report
    }
}
