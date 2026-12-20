//! Compare the live primary pass with single-cell traversal on a stratified
//! grid of pixels. Keep the projection, clipping, and internal size under test.
use super::*;

pub fn run(device: &wgpu::Device, q: &wgpu::Queue) -> Result<()> {
    let src = include_str!("live.wgsl");
    let (preamble, rest) = src.split_once("@compute").ok_or("missing main")?;
    let (_, trace) = preamble.split_once("fn trace(").ok_or("missing trace")?;
    let reference = format!("fn scalar({trace}").replace("select(1.0,16.0,v==0u)", "1.0");
    assert!(!reference.contains("v==0u"));
    let (_, body) = rest.split_once("    let uv=").ok_or("projection")?;
    let projection = body
        .split_once("    let block=")
        .ok_or("primary hit")?
        .0
        .replace("id.xy", "sample_xy");
    let source = format!(
        "{preamble}\n{reference}\n@compute @workgroup_size(8,8)
fn compare(@builtin(global_invocation_id) id:vec3u){{
    let sample_xy=(id.xy*2u+1u)*vec2u(raster_width,raster_height)/128u;
    let uv={projection}
    let full=scalar(start,view,128.0);
    let i=(id.x+id.y*64u)*2u;
    pixels[i]=bitcast<u32>(hit.w);
    pixels[i+1u]=bitcast<u32>(full.w);
}}"
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let alloc = |size, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let output = alloc(READ / 2, U::STORAGE | U::COPY_SRC);
    let read = alloc(READ / 2, U::MAP_READ | U::COPY_DST);
    let cam = alloc(16, U::UNIFORM | U::COPY_DST);
    for height in [1080, 720, 540] {
        let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("compare"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[
                    ("raster_width", f64::from(height * 16 / 9)),
                    ("raster_height", f64::from(height)),
                ],
                ..Default::default()
            },
            cache: None,
        });
        for city in [false, true] {
            let init = |contents: &[u8]| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents,
                    usage: U::STORAGE,
                })
            };
            for seed in [11, 29, 47] {
                let mut world = Sandbox::new(seed, 6, city)?;
                let z = if city { 4080 } else { 4000 };
                for damaged in [false, true] {
                    if damaged {
                        for (i, side) in [1, -1].into_iter().enumerate() {
                            let x = wall(city, side);
                            world.step_fixed_30hz(
                                i as u64 + 1,
                                LiveInput::Fire([x - 20 * side, 6, z], [x, 6, z]),
                            )?;
                        }
                    }
                    let grid = init(bytemuck::cast_slice(world.scene().index()));
                    let bytes = init(world.scene().bytes());
                    let entries: Vec<_> = [&grid, &bytes, &output, &cam]
                        .into_iter()
                        .enumerate()
                        .map(|(i, b)| wgpu::BindGroupEntry {
                            binding: i as u32,
                            resource: b.as_entire_binding(),
                        })
                        .collect();
                    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: None,
                        layout: &pipe.get_bind_group_layout(0),
                        entries: &entries,
                    });
                    for (view, (dx, dz)) in VIEWS[..12].iter().copied().enumerate() {
                        let x = wall(city, dx.signum()) as f32;
                        let angle = (dz as f32).atan2(dx as f32);
                        let width = if city { 128_f32 } else { -128_f32 };
                        q.write_buffer(&cam, 0, bytemuck::cast_slice(&[x, z as f32, angle, width]));
                        let mut cmd = device.create_command_encoder(&Default::default());
                        {
                            let mut pass = cmd.begin_compute_pass(&Default::default());
                            pass.set_pipeline(&pipe);
                            pass.set_bind_group(0, &bind, &[]);
                            pass.dispatch_workgroups(8, 8, 1);
                        }
                        cmd.copy_buffer_to_buffer(&output, 0, &read, 0, READ / 2);
                        q.submit([cmd.finish()]);
                        let slice = read.slice(..);
                        let (tx, rx) = mpsc::channel();
                        slice.map_async(wgpu::MapMode::Read, move |r| {
                            let _ = tx.send(r);
                        });
                        device.poll(wgpu::PollType::Wait {
                            submission_index: None,
                            timeout: Some(Duration::from_secs(10)),
                        })?;
                        rx.recv_timeout(Duration::from_secs(3))??;
                        let mapped = slice.get_mapped_range()?;
                        let hits: &[[u32; 2]] = bytemuck::cast_slice(&mapped);
                        if let Some(i) = hits.iter().position(|p| p[0] != p[1]) {
                            return Err(format!("height={height} city={city} seed={seed} view={view} damaged={damaged} pixel={i} {:?}",hits[i]).into());
                        }
                        assert!(hits.iter().any(|h| h[0] != 0));
                        drop(mapped);
                        read.unmap();
                    }
                }
            }
        }
        eprintln!(
            "{height}p: 12 camera directions x 2 maps x 3 seeds x 2 states x 4096 pixel materials matched"
        );
    }
    Ok(())
}
