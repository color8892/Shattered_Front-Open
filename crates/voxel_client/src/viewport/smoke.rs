//! M4-12. Cosmetic local fluid; no data from the GPU feeds detection or replay.
use super::{Parameters, Targets, Terrain, World, pipeline::group};
use wgpu::{
    BindingResource::{Sampler, TextureView},
    Device, Queue, TextureFormat, TextureUsages,
};

const SIZE: [u32; 3] = [64, 32, 64];

pub(super) struct Plume {
    step: wgpu::ComputePipeline,
    ray: wgpu::ComputePipeline,
    states: [wgpu::TextureView; 2],
    inputs: Vec<[u16; 4]>,
    seed: wgpu::Texture,
    density: Vec<u8>,
    sampler: wgpu::Sampler,
    field: wgpu::Buffer,
    previous: Option<([f32; 3], u64)>,
    index: usize,
    pub frames: u64,
}

fn cell(origin: [f32; 3], point: [f32; 3]) -> Option<usize> {
    let [x, y, z] = std::array::from_fn(|i| ((point[i] - origin[i]) / 4.).floor() as i32);
    (0..64).contains(&x).then_some(())?;
    (0..32).contains(&y).then_some(())?;
    (0..64).contains(&z).then_some(())?;
    Some((x + 64 * (y + 32 * z)) as usize)
}

impl Plume {
    pub fn new(d: &Device) -> Self {
        let build = |src: &'static str, label: &'static str| {
            let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(
                    src.replace("TEAM_SLOTS", &voxel_sim::battle::RED.to_string())
                        .into(),
                ),
            });
            d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &shader,
                entry_point: Some(label),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let make = |format, usage| {
            d.create_texture(&wgpu::TextureDescriptor {
                label: Some("smoke volume"),
                size: wgpu::Extent3d {
                    width: SIZE[0],
                    height: SIZE[1],
                    depth_or_array_layers: SIZE[2],
                },
                dimension: wgpu::TextureDimension::D3,
                format,
                usage: TextureUsages::TEXTURE_BINDING | usage,
                mip_level_count: 1,
                sample_count: 1,
                view_formats: &[],
            })
        };
        Self {
            step: build(
                concat!(
                    include_str!("bricks.wgsl"),
                    "\n",
                    include_str!("params.wgsl"),
                    "\n",
                    include_str!("smoke_step.wgsl")
                ),
                "evolve",
            ),
            ray: build(
                concat!(
                    include_str!("params.wgsl"),
                    "\n",
                    include_str!("smoke_ray.wgsl")
                ),
                "integrate",
            ),
            states: std::array::from_fn(|_| {
                make(TextureFormat::Rgba16Float, TextureUsages::STORAGE_BINDING)
                    .create_view(&Default::default())
            }),
            seed: make(TextureFormat::R8Unorm, TextureUsages::COPY_DST),
            inputs: vec![],
            density: vec![0; 64 * 32 * 64],
            field: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke anchors"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: d.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            previous: None,
            index: 0,
            frames: 0,
        }
    }

    pub fn sources(&mut self, fog: Option<&voxel_sim::battle::fog::View>) {
        self.inputs.clear();
        if let Some(f) = fog {
            self.inputs.extend_from_slice(f.smoke_samples());
        }
    }
    pub fn reset(&mut self) {
        self.previous = None;
        self.inputs.clear();
    }
    pub fn prepare(&mut self, p: &mut Parameters, q: &Queue) -> bool {
        if p.world[0] == 0. || p.world[3] > 1. || (self.inputs.is_empty() && p.embers[0][0] == 0.) {
            self.previous = None;
            return false;
        }
        let origin = [
            p.focus_width_top[0] - 128.,
            p.world[1] - 24.,
            p.focus_width_top[1] - 128.,
        ]
        .map(|v| (v / 4.).floor() * 4.);
        self.density.fill(0);
        let mut active = false;
        for &[x, y, z, d] in &self.inputs {
            if let Some(i) = cell(origin, [x, y, z].map(f32::from)) {
                self.density[i] = d.min(255) as u8;
                active = true;
            }
        }
        for &[x, y, z, r] in &p.embers[1..] {
            if r > 0.
                && let Some(i) = cell(origin, [x, y + r + 2., z])
            {
                self.density[i] = self.density[i].max(172);
                active = true;
            }
        }
        if !active {
            self.previous = None;
            return false;
        }
        let tick = (p.embers[0][1] * 30.).round() as u64;
        let (prev, phase, dt) = match self.previous {
            Some((old, t)) if (t..=t + 4).contains(&tick) => (old, tick as f32, (tick - t) as f32),
            _ => (origin, -1., 1.),
        };
        p.jitter[2] = 1.;
        self.previous = Some((origin, tick));
        q.write_buffer(
            &self.field,
            0,
            bytemuck::cast_slice(&[
                origin[0], origin[1], origin[2], dt, prev[0], prev[1], prev[2], phase,
            ]),
        );
        q.write_texture(
            self.seed.as_image_copy(),
            &self.density,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64),
                rows_per_image: Some(32),
            },
            self.seed.size(),
        );
        true
    }

    pub fn encode(
        &mut self,
        d: &Device,
        cmd: &mut wgpu::CommandEncoder,
        w: &World,
        t: &Targets,
        terrain: &mut Terrain,
    ) -> Result<(), String> {
        if terrain.smoke_group.is_none() {
            terrain.smoke_group = Some(
                terrain
                    .gpu
                    .bind_group(d, &self.step.get_bind_group_layout(1))?,
            );
        }
        let next = 1 - self.index;
        let density = self.seed.create_view(&Default::default());
        let step = group(
            d,
            self.step.get_bind_group_layout(0),
            [
                w.params.as_entire_binding(),
                self.field.as_entire_binding(),
                TextureView(&density),
                TextureView(&self.states[self.index]),
                Sampler(&self.sampler),
                TextureView(&self.states[next]),
            ],
        );
        let ray = group(
            d,
            self.ray.get_bind_group_layout(0),
            [
                w.params.as_entire_binding(),
                self.field.as_entire_binding(),
                TextureView(&self.states[next]),
                Sampler(&self.sampler),
                TextureView(&t.surface),
                TextureView(&t.plume),
            ],
        );
        let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("plume transport and depth integration"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.step);
        pass.set_bind_group(0, &step, &[]);
        pass.set_bind_group(1, terrain.smoke_group.as_ref(), &[]);
        pass.dispatch_workgroups(16, 8, 16);
        drop(pass);
        let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("plume projection"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.ray);
        pass.set_bind_group(0, &ray, &[]);
        pass.dispatch_workgroups(t.size[0].div_ceil(16), t.size[1].div_ceil(16), 1);
        self.index = next;
        self.frames += 1;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volume_layout_and_limits() {
        let p = [-8., 40., 100.];
        assert_eq!(cell(p, p), Some(0));
        assert_eq!(cell(p, [247., 167., 355.]), Some(131071));
        assert_eq!(cell(p, [248., 160., 105.]), None);
        assert_eq!(cell(p, [-8.1, 41., 105.]), None);
    }
}
