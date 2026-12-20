//! Compact active instances; the simulation owns the FIFO and anchor lookup.
//! A slot deletion moves only the last packed record. Uploads skip idle frames.
use super::pipeline::{Pipelines, Targets};
use voxel_sim::decal::{Decal, MAX_DECALS};
use wgpu::{BufferUsages, TextureFormat};

type Instance = [f32; 14];

fn pack(m: Decal) -> Instance {
    let [x, y, z] = m.position;
    let [nx, ny, nz] = m.normal;
    let [tx, ty, tz] = m.tangent;
    [
        x,
        y,
        z,
        m.shape_id as f32,
        nx,
        ny,
        nz,
        m.kind as u32 as f32,
        tx,
        ty,
        tz,
        (m.seed % 65536) as f32 / 10430.,
        m.radii[0],
        m.radii[1],
    ]
}

pub(super) fn pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("M2 deferred impacts"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("params.wgsl"),
                "\n",
                include_str!("marks.wgsl")
            )
            .replace("TEAM_SLOTS", &voxel_sim::battle::RED.to_string())
            .into(),
        ),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("visible surface marks"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                   0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x2
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        multisample: Default::default(),
        depth_stencil: None,
        multiview_mask: None,
        cache: None,
    })
}

struct Packed {
    data: Vec<Instance>,
    owner: Vec<usize>,
    index: Vec<usize>,
    touched: Vec<usize>,
    order: Vec<usize>,
}
impl Packed {
    fn new() -> Self {
        Self {
            data: Vec::with_capacity(MAX_DECALS),
            owner: Vec::with_capacity(MAX_DECALS),
            index: vec![usize::MAX; MAX_DECALS],
            touched: Vec::with_capacity(2 * MAX_DECALS),
            order: Vec::with_capacity(MAX_DECALS),
        }
    }
    fn clear(&mut self) {
        for slot in self.owner.drain(..) {
            self.index[slot] = usize::MAX;
        }
        self.data.clear();
    }
    fn update(&mut self, changes: &[(usize, Option<Decal>)]) {
        self.touched.clear();
        for &(slot, value) in changes {
            let index = self.index[slot];
            if let Some(mark) = value {
                if index == usize::MAX {
                    self.index[slot] = self.data.len();
                    self.owner.push(slot);
                    self.data.push(pack(mark));
                } else {
                    self.data[index] = pack(mark);
                }
                self.touched.push(self.index[slot]);
            } else if index != usize::MAX {
                self.owner.swap_remove(index);
                self.data.swap_remove(index);
                self.index[slot] = usize::MAX;
                if index < self.data.len() {
                    self.index[self.owner[index]] = index;
                    self.touched.push(index);
                }
            }
        }
        self.touched.retain(|&i| i < self.data.len());
        // Alpha blending must give the same pixels whether a slot replacement
        // was observed as two changes or coalesced into a single publication.
        // Appends in slot order and in-place overwrites stay on the sparse path.
        if self.touched.iter().any(|&i| {
            (i > 0 && self.owner[i - 1] > self.owner[i])
                || (i + 1 < self.owner.len() && self.owner[i] > self.owner[i + 1])
        }) {
            self.order.clear();
            self.order.extend_from_slice(&self.owner);
            self.order.sort_unstable();
            for (i, &slot) in self.order.iter().enumerate() {
                if self.owner[i] != slot {
                    self.touched.push(i);
                }
            }
            for (i, &slot) in self.order.iter().enumerate() {
                let j = self.index[slot];
                if i != j {
                    self.data.swap(i, j);
                    self.owner.swap(i, j);
                    self.index[self.owner[j]] = j;
                    self.index[slot] = i;
                }
            }
        }
        self.touched.sort_unstable();
        self.touched.dedup();
    }
}
pub(super) struct Marks {
    instances: wgpu::Buffer,
    active: Packed,
    fragments: u32,
}
impl Marks {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        Self {
            instances: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("M2 dense decal instances"),
                size: ((MAX_DECALS + 48) * size_of::<Instance>()) as u64,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            active: Packed::new(),
            fragments: 0,
        }
    }
    pub(super) fn count(&self) -> u32 {
        self.active.data.len() as u32 + self.fragments
    }
    pub(super) fn draw(
        &self,
        cmd: &mut wgpu::CommandEncoder,
        targets: &Targets,
        pipelines: &Pipelines,
    ) {
        let mut pass = cmd.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("M2 depth and normal tested deferred decals"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.color,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipelines.marks);
        pass.set_bind_group(0, &targets.marks, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..6, 0..self.count());
    }
}
impl super::Viewport {
    /// Consume the latest value per ring slot. Collapse scattered mass deletions
    /// into one transfer instead of issuing thousands of small buffer writes.
    pub fn sync_marks(&mut self, display: &crate::demolition::Display) -> Result<(), String> {
        let packed = &mut self.marks.active;
        packed.update(&display.marks);
        if packed.data.len() != display.counts.visible {
            return Err("decal publication mismatch".into());
        }
        // A bounded, transient tail is never entered into the persistent decal index.
        let mut chips = [[0f32; 14]; 48];
        let mut n = 0;
        for &([x, y, z], age) in display.collapse.dust.iter().flatten() {
            let instance = &mut chips[n];
            instance[..3].copy_from_slice(&[x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5]);
            instance[7] = 255.;
            instance[11] = f32::from(age);
            n += 1;
        }
        if let Some(([x, y, z], width, age)) = display.collapse.cloud {
            for i in 0..16 {
                let instance = &mut chips[n];
                instance[..3].copy_from_slice(&[x as f32, y as f32, z as f32]);
                instance[7] = 254.;
                instance[8] = i as f32;
                instance[11] = f32::from(age);
                instance[12] = width as f32;
                n += 1;
            }
        }
        self.marks.fragments = n as u32;
        if n > 0 {
            self.queue.write_buffer(
                &self.marks.instances,
                (packed.data.len() * size_of::<Instance>()) as u64,
                bytemuck::cast_slice(&chips[..n]),
            );
        }
        let changes = &packed.touched;
        if changes.len() > 128 {
            self.queue
                .write_buffer(&self.marks.instances, 0, bytemuck::cast_slice(&packed.data));
        } else {
            for run in changes.chunk_by(|&a, &b| b == a + 1) {
                let from = run[0];
                let data = &packed.data[from..from + run.len()];
                self.queue.write_buffer(
                    &self.marks.instances,
                    (from * size_of::<Instance>()) as u64,
                    bytemuck::cast_slice(data),
                );
            }
        }
        Ok(())
    }
    pub fn clear_marks(&mut self) {
        self.marks.active.clear();
        self.marks.fragments = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_sim::decal::DecalKind;
    #[test]
    fn coalesced_insert_erase_move_and_reset() {
        let mark = Decal {
            shape_id: 2,
            voxel: [1; 3],
            position: [1.; 3],
            normal: [0., 1., 0.],
            tangent: [1., 0., 0.],
            radii: [0.1; 2],
            kind: DecalKind::Hole,
            seed: 0,
        };
        let mut p = Packed::new();
        p.update(&[(36, Some(mark)), (55, Some(mark)), (7, Some(mark))]);
        assert_eq!(p.touched, [0, 1, 2]);
        assert_eq!(p.owner, [7, 36, 55]);
        p.update(&[(36, None)]);
        p.update(&[(36, Some(mark))]);
        assert_eq!(p.owner, [7, 36, 55]);
        p.update(&[
            (36, None),
            (55, None),
            (
                7,
                Some(Decal {
                    shape_id: 1,
                    ..mark
                }),
            ),
        ]);
        assert_eq!(p.touched, [0]);
        assert_eq!(p.data[0][3], 1.);
        p.update(&[(7, None)]);
        assert!(p.touched.is_empty() && p.data.is_empty());
        p.update(&[(36, Some(mark))]);
        p.clear();
        p.update(&[(36, Some(mark))]);
        assert_eq!(p.owner, [36]);
    }
}
