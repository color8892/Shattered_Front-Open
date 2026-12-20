//! Offscreen GPU timestamp and pixel capture smoke test, no present timing.
use std::{
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    path::PathBuf,
    sync::mpsc,
};
use wgpu::{BufferUsages as U, util::DeviceExt};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BYTES: u64 = 1920 * 1080 * 4;
use voxel_sim::city::Scene;
#[path = "view/damage_view.rs"]
mod damage_view;
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("output directory")?);
    let seed: usize = args.next().ok_or("seed")?.parse()?;
    fs::create_dir(&root)?;
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    println!("{:?}", adapter.get_info());
    let (device, q) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TIMESTAMP_QUERY,
        ..Default::default()
    }))?;
    let module = device.create_shader_module(wgpu::include_wgsl!("static.wgsl"));
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    if args.next().as_deref() == Some("--damage") {
        return damage_view::run(&root, seed.try_into()?, &device, &q, &pipeline);
    }
    let alloc = |size, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let image = alloc(BYTES, U::STORAGE | U::COPY_SRC);
    let cam = alloc(16, U::UNIFORM | U::COPY_DST);
    let read = alloc(BYTES + 16, U::MAP_READ | U::COPY_DST);
    let resolve = alloc(256, U::QUERY_RESOLVE | U::COPY_SRC);
    let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
        label: None,
        ty: wgpu::QueryType::Timestamp,
        count: 2,
    });
    let mut csv = BufWriter::new(File::create_new(root.join("timings.csv"))?);
    writeln!(csv, "map,view,sample,gpu_ns")?;
    for (map, city) in [("A", false), ("B", true)] {
        let s = Scene::make(city, seed);
        println!("{map} bricks={}", s.bytes().len() / 4096);
        let upload = |contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage: U::STORAGE,
            })
        };
        let grid = upload(bytemuck::cast_slice(s.index()));
        let data = upload(s.bytes());
        let entries: Vec<_> = [&grid, &data, &image, &cam]
            .into_iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        for view in 0..12 {
            let w = [280.0f32, 1050., 14000.][view / 4];
            let centre = if city { [4080., 4100.] } else { [2320., 4000.] };
            let [x, z] = if view >= 8 { [4000., 4000.] } else { centre };
            let angle = 0.68 + (view % 4) as f32 * std::f32::consts::FRAC_PI_2;
            q.write_buffer(
                &cam,
                0,
                bytemuck::cast_slice(&[x, z, angle, if city { w } else { -w }]),
            );
            for sample in 0..12 {
                let capture = sample == 11;
                let mut cmd = device.create_command_encoder(&Default::default());
                {
                    let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: None,
                        timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                            query_set: &queries,
                            beginning_of_pass_write_index: Some(0),
                            end_of_pass_write_index: Some(1),
                        }),
                    });
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &bind, &[]);
                    pass.dispatch_workgroups(240, 135, 1);
                }
                cmd.resolve_query_set(&queries, 0..2, &resolve, 0);
                cmd.copy_buffer_to_buffer(&resolve, 0, &read, 0, 16);
                if capture {
                    cmd.copy_buffer_to_buffer(&image, 0, &read, 16, BYTES);
                }
                q.submit([cmd.finish()]);
                let slice = read.slice(..if capture { 16 + BYTES } else { 16 });
                let (tx, rx) = mpsc::channel();
                slice.map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
                device.poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(std::time::Duration::from_secs(10)),
                })?;
                rx.recv_timeout(std::time::Duration::from_secs(3))??;
                {
                    let bytes = slice.get_mapped_range()?;
                    let ticks: &[u64] = bytemuck::cast_slice(&bytes[..16]);
                    let ns = (ticks[1].checked_sub(ticks[0]).ok_or("timestamps")? as f64
                        * q.get_timestamp_period() as f64) as u64;
                    if ns == 0 {
                        return Err("invalid timestamp".into());
                    }
                    if sample >= 2 {
                        writeln!(csv, "{map},{view},{sample},{ns}")?;
                    }
                    if capture {
                        if !bytes[16..]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .any(|c| c[0] > 150 && c[3] == 255)
                        {
                            return Err("no geometry visible".into());
                        }
                        let mut png = png::Encoder::new(
                            BufWriter::new(File::create_new(
                                root.join(format!("{map}-{view}.png")),
                            )?),
                            1920,
                            1080,
                        );
                        png.set_color(png::ColorType::Rgba);
                        let mut writer = png.write_header()?;
                        writer.write_image_data(&bytes[16..])?;
                        writer.finish()?;
                    }
                }
                read.unmap();
            }
        }
    }
    csv.flush()?;
    Ok(())
}
