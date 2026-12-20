//! M1-04 的工作紋理與呈現管線。兩階段之間只透過離屏圖傳遞色彩。
use super::{
    Parameters,
    grid::{CITY, Grid},
};
use wgpu::{
    BindingResource, BufferUsages, Device, Queue, TextureFormat as Format, TextureUsages as Usage,
    util::DeviceExt,
};

pub(super) struct World {
    pub city: Grid,
    tank: Grid,
    turret: Grid,
    soldier: Grid,
    pub params: wgpu::Buffer,
    palette: wgpu::Buffer,
    pub visibility: wgpu::Buffer,
}

impl World {
    pub fn new(
        device: &Device,
        queue: &Queue,
        palette: &[[u8; 4]; 256],
        city: &[u8],
        tank: &[u8],
        tank_size: [u32; 3],
        turret: &[u8],
    ) -> Self {
        let display = super::grid::display_city(city);
        Self {
            city: Grid::new(device, queue, CITY, &display),
            tank: Grid::new(device, queue, tank_size, tank),
            turret: Grid::new(device, queue, tank_size, turret),
            soldier: super::grid::soldier(device, queue),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("orthographic view and tank transform"),
                size: std::mem::size_of::<Parameters>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            visibility: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("250x250 faction visibility and smoke"),
                // Padded to vec4<u32> alignment. Keep the eight storage slots for the world.
                size: 3907 * 16,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            palette: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sRGB palette with roughness"),
                contents: bytemuck::cast_slice(palette),
                usage: BufferUsages::STORAGE,
            }),
        }
    }
}

pub(super) struct Pipelines {
    pub march: wgpu::ComputePipeline,
    pub blit: wgpu::RenderPipeline,
    pub marks: wgpu::RenderPipeline,
}

impl Pipelines {
    pub fn new(d: &Device, format: Format) -> Self {
        let compute = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("brick map + rigid vehicles"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("bricks.wgsl"),
                    "\n",
                    include_str!("params.wgsl"),
                    "\n",
                    include_str!("daylight.wgsl"),
                    "\n",
                    include_str!("finish.wgsl"),
                    "\n",
                    include_str!("voxel_raymarch.wgsl")
                )
                .replace("TEAM_SLOTS", &voxel_sim::battle::RED.to_string())
                .into(),
            ),
        });
        let march = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("city + mobile voxels"),
            layout: None,
            module: &compute,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke and display"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("params.wgsl"), "\n", include_str!("blit.wgsl"))
                    .replace("TEAM_SLOTS", &voxel_sim::battle::RED.to_string())
                    .into(),
            ),
        });
        let blit = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("display blit"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(if format.is_srgb() {
                    "srgb_surface"
                } else {
                    "normal"
                }),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            depth_stencil: None,
            multiview_mask: None,
            cache: None,
        });
        Self {
            march,
            blit,
            marks: super::marks::pipeline(d),
        }
    }
}

pub(super) struct Targets {
    pub size: [u32; 2],
    pub compute: wgpu::BindGroup,
    pub display: wgpu::BindGroup,
    pub marks: wgpu::BindGroup,
    pub color: wgpu::TextureView,
    pub surface: wgpu::TextureView,
    pub plume: wgpu::TextureView,
    // 預留線性 HDR、深度、動態向量與反應遮罩的格式。第一版沒有額外 GPU 配置。
    _temporal: [(Format, Option<wgpu::Texture>); 4],
}

pub(super) fn group<const N: usize>(
    d: &Device,
    layout: wgpu::BindGroupLayout,
    resources: [BindingResource<'_>; N],
) -> wgpu::BindGroup {
    let mut binding = 0;
    let entries = resources.map(|resource| {
        let entry = wgpu::BindGroupEntry { binding, resource };
        binding += 1;
        entry
    });
    d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &entries,
    })
}

impl Targets {
    pub fn new(
        d: &Device,
        world: &World,
        pipes: &Pipelines,
        display_size: [u32; 2],
        render_scale: f32,
    ) -> Self {
        let size = display_size.map(|v| ((v as f32 * render_scale).round() as u32).max(1));
        let image_desc = wgpu::TextureDescriptor {
            label: Some("M1 offscreen color"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Format::Rgba8Unorm,
            usage: Usage::STORAGE_BINDING | Usage::TEXTURE_BINDING | Usage::RENDER_ATTACHMENT,
            view_formats: &[],
        };
        let image = d.create_texture(&image_desc);
        let surface = d
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("M2 surface depth, owner and local normal"),
                format: Format::Rg32Uint,
                usage: Usage::STORAGE_BINDING | Usage::TEXTURE_BINDING,
                ..image_desc
            })
            .create_view(&Default::default());
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        let color = view(&image);
        let sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        use BindingResource::TextureView;
        let compute = group(
            d,
            pipes.march.get_bind_group_layout(0),
            [
                world.params.as_entire_binding(),
                world.palette.as_entire_binding(),
                TextureView(&view(&world.city.cells)),
                TextureView(&view(&world.city.blocks)),
                TextureView(&view(&world.tank.cells)),
                TextureView(&view(&world.tank.blocks)),
                TextureView(&color),
                TextureView(&view(&world.turret.cells)),
                TextureView(&view(&world.turret.blocks)),
                TextureView(&surface),
                TextureView(&view(&world.soldier.cells)),
                TextureView(&view(&world.soldier.blocks)),
                world.visibility.as_entire_binding(),
            ],
        );
        let plume = d
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("half resolution plume"),
                size: wgpu::Extent3d {
                    width: size[0].div_ceil(2),
                    height: size[1].div_ceil(2),
                    depth_or_array_layers: 1,
                },
                ..image_desc
            })
            .create_view(&Default::default());
        let display = group(
            d,
            pipes.blit.get_bind_group_layout(0),
            [
                world.params.as_entire_binding(),
                TextureView(&color),
                BindingResource::Sampler(&sampler),
                TextureView(&plume),
            ],
        );
        Self {
            size,
            compute,
            display,
            color,
            marks: group(
                d,
                pipes.marks.get_bind_group_layout(0),
                [world.params.as_entire_binding(), TextureView(&surface)],
            ),
            surface,
            plume,
            _temporal: [
                Format::Rgba16Float,
                Format::R32Float,
                Format::Rg16Float,
                Format::R8Unorm,
            ]
            .map(|f| (f, None)),
        }
    }
}
