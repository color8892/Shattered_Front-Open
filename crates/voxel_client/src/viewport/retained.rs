//! Compact visible equipment and archived limbs into one indirect draw.
//! No CPU count readback during gameplay. The simulation and current ragdolls stay untouched.
use super::pipeline::{Targets, World, group};
use std::sync::Arc;
use wgpu::{BindingResource, BufferUsages as U, Device, TextureFormat};

type Stream = Arc<Vec<[f32; 4]>>;
// At most 4 MiB input + 8 MiB output. Degrade the view only on overflow.
const MAX: usize = 1 << 18;

fn capacity(n: usize) -> usize {
    n.clamp(64, MAX).next_power_of_two()
}

struct Buffers {
    cap: usize,
    src: wgpu::Buffer,
    compact: wgpu::Buffer,
}

impl Buffers {
    fn new(d: &Device, cap: usize) -> Self {
        let alloc = |stride, usage| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("M4 retained stream"),
                size: cap as u64 * stride,
                usage: U::STORAGE | usage,
                mapped_at_creation: false,
            })
        };
        Self {
            cap,
            src: alloc(16u64, U::COPY_DST),
            compact: alloc(32u64, U::VERTEX),
        }
    }
}

pub(super) struct Retained {
    pub submitted: bool,
    pub source: Option<Stream>,
    uploaded: Option<Stream>,
    buffers: Buffers,
    args: wgpu::Buffer,
    cull: wgpu::ComputePipeline,
    draw: wgpu::RenderPipeline,
    depth: Option<([u32; 2], wgpu::TextureView)>,
}
impl Retained {
    pub fn new(d: &Device) -> Self {
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("M4 retained objects"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("params.wgsl"),
                    "\n",
                    include_str!("retained.wgsl")
                )
                .replace("TEAM_SLOTS", &voxel_sim::battle::RED.to_string())
                .into(),
            ),
        });
        Self {
            submitted: false,
            source: None,
            uploaded: None,
            depth: None,
            buffers: Buffers::new(d, capacity(0)),
            args: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("M4 indirect arguments"),
                size: 16,
                usage: U::STORAGE | U::COPY_DST | U::COPY_SRC | U::INDIRECT,
                mapped_at_creation: false,
            }),
            cull: d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("M4 observation, frustum and LOD"),
                layout: None,
                module: &module,
                entry_point: Some("cull"),
                compilation_options: Default::default(),
                cache: None,
            }),
            draw: d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("M4 retained geometry"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 32,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x4],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(TextureFormat::Rgba8Unorm.into())],
                }),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: TextureFormat::Depth24Plus,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                primitive: Default::default(),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            }),
        }
    }

    pub fn encode(
        &mut self,
        d: &Device,
        q: &wgpu::Queue,
        cmd: &mut wgpu::CommandEncoder,
        w: &World,
        t: &Targets,
    ) {
        let Some(items) = self.source.as_ref().filter(|v| !v.is_empty()) else {
            self.uploaded = None;
            return;
        };
        self.submitted = true;
        let n = items.len().min(MAX);
        if !self
            .uploaded
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, items))
        {
            if n > self.buffers.cap {
                self.buffers = Buffers::new(d, capacity(n));
            }
            q.write_buffer(&self.buffers.src, 0, bytemuck::cast_slice(&items[..n]));
            self.uploaded = Some(items.clone());
        }
        q.write_buffer(&self.args, 0, bytemuck::cast_slice(&[6u32, 0, 0, 0]));
        let surface = BindingResource::TextureView(&t.surface);
        let compute = group(
            d,
            self.cull.get_bind_group_layout(0),
            [
                w.params.as_entire_binding(),
                surface.clone(),
                w.visibility.as_entire_binding(),
                BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.buffers.src,
                    offset: 0,
                    size: wgpu::BufferSize::new(n as u64 * 16),
                }),
                self.buffers.compact.as_entire_binding(),
                self.args.as_entire_binding(),
            ],
        );
        let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("M4 retained cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.cull);
        pass.set_bind_group(0, &compute, &[]);
        pass.dispatch_workgroups((n as u32).div_ceil(64), 1, 1);
        drop(pass);
        if self.depth.as_ref().is_none_or(|(size, _)| *size != t.size) {
            let texture = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("M4 retained depth"),
                size: wgpu::Extent3d {
                    width: t.size[0],
                    height: t.size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: TextureFormat::Depth24Plus,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some((t.size, texture.create_view(&Default::default())));
        }
        let bindings = group(
            d,
            self.draw.get_bind_group_layout(0),
            [w.params.as_entire_binding(), surface],
        );
        let mut pass = cmd.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("M4 retained draw"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &t.color,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth.as_ref().unwrap().1,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.draw);
        pass.set_bind_group(0, &bindings, &[]);
        pass.set_vertex_buffer(0, self.buffers.compact.slice(..));
        pass.draw_indirect(&self.args, 0);
    }
}

impl super::Viewport {
    /// Audit only. Number of instances emitted by culling in the last frame,
    /// including those subsequently occluded by the terrain depth test.
    pub fn retained_count(&self) -> Result<u32, String> {
        if !self.retained.submitted {
            return Ok(0);
        }
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            size: 16,
            usage: U::COPY_DST | U::MAP_READ,
            mapped_at_creation: false,
            label: Some("M4 retained audit"),
        });
        let mut cmd = self.device.create_command_encoder(&Default::default());
        cmd.copy_buffer_to_buffer(&self.retained.args, 0, &staging, 0, 16);
        self.queue.submit([cmd.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let timeout = std::time::Duration::from_secs(10);
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(timeout),
            })
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(timeout)
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let data = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let [6, count, 0, 0] = bytemuck::pod_read_unaligned::<[u32; 4]>(&data) else {
            return Err("invalid indirect arguments".into());
        };
        if count as usize > self.retained.buffers.cap {
            return Err("indirect overflow".into());
        }
        Ok(count)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserve_whole_workgroups_with_bounded_storage() {
        for n in [0, 1, 63, 64, 65, 4097, MAX, usize::MAX] {
            let cap = capacity(n);
            assert!((n.min(MAX)..=MAX).contains(&cap));
            assert!(cap.is_multiple_of(64));
            assert!(cap.div_ceil(64) <= 65535);
        }
    }
}
