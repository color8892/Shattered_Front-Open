//! M0-03 fixed near-field visibility regression. No presentation or timing claims.
#[path = "live/raster_check.rs"]
mod raster_check;
use std::{error::Error, sync::mpsc, time::Duration};
use voxel_sim::damage::{LiveInput, Sandbox};
use wgpu::{BufferUsages as U, util::DeviceExt};
type Result<T> = std::result::Result<T, Box<dyn Error>>;

const N: usize = 64 * 64;
const READ: u64 = (N * 16) as u64;

// Different powers of two in the horizontal spans avoid ambiguous tied axes
// with each other and with the odd Y span. Include both signs and grazing rays.
const VIEWS: [(i32, i32); 14] = [
    (60, 0),
    (60, 2),
    (60, -2),
    (56, 22),
    (56, -22),
    (48, 46),
    (-60, 0),
    (-60, 2),
    (-60, -2),
    (-56, 22),
    (-56, -22),
    (-48, -46),
    (-48, -48), // tied descending axes
    (48, -48),
];
fn main() -> Result<()> {
    let instance = wgpu::Instance::default();
    let a = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    let (device, q) = pollster::block_on(a.request_device(&Default::default()))?;
    // Instrument the very same traversal used by both live passes. Return
    // cell XYZ and material instead of a face normal and material.
    raster_check::run(&device, &q)?;
    let src = include_str!("live/live.wgsl");
    let marker = "vec4f(normal,f32(v-1u))";
    assert_eq!(src.matches(marker).count(), 1);
    let shader = src.replace(marker, "vec4f(cell,f32(v-1u))")
        + r#"
@compute @workgroup_size(64)
fn verify(@builtin(global_invocation_id) id:vec3u){
    let end=vec3f(camera.x+f32(id.x%64u)-32.0,0,camera.y+f32(id.x/64u)-32.0)+0.5;
    let delta=vec3f(camera.z,-63.0,camera.w);
    let h=vec4u(trace(end-delta,delta,128.0));
    for(var i=0u;i<4u;i++){ pixels[id.x*4u+i]=h[i]; }
}
"#;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("verify"),
        compilation_options: Default::default(),
        cache: None,
    });
    let alloc = |size, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let init = |contents: &[u8]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents,
            usage: U::STORAGE,
        })
    };
    let result = alloc(READ, U::STORAGE | U::COPY_SRC);
    let read = alloc(READ, U::MAP_READ | U::COPY_DST);
    let camera = alloc(16, U::UNIFORM | U::COPY_DST);
    println!("map,seed,view,solid_before,changed,solid_after");
    for city in [false, true] {
        for seed in [11, 29, 47] {
            let mut scene = Sandbox::new(seed, 6, city)?;
            let z = if city { 4080 } else { 4000 };
            let mut before = vec![vec![[0u32; 4]; N]; VIEWS.len()];
            let mut tick = 0;
            for damaged in [false, true] {
                if damaged {
                    for side in [1, -1] {
                        let x = wall(city, side);
                        tick += 1;
                        let removed = scene.step_fixed_30hz(
                            tick,
                            LiveInput::Fire([x - 20 * side, 6, z], [x, 6, z]),
                        )?;
                        if city || side == 1 {
                            assert!(removed > 0);
                        }
                    }
                }
                let grid = init(bytemuck::cast_slice(scene.scene().index()));
                let bytes = init(scene.scene().bytes());
                let entries: Vec<_> = [&grid, &bytes, &result, &camera]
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
                for (view, (dx, dz)) in VIEWS.into_iter().enumerate() {
                    let x = wall(city, dx.signum());
                    q.write_buffer(
                        &camera,
                        0,
                        bytemuck::cast_slice(&[x as f32, z as f32, dx as f32, dz as f32]),
                    );
                    let mut cmd = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = cmd.begin_compute_pass(&Default::default());
                        pass.set_pipeline(&pipe);
                        pass.set_bind_group(0, &bind, &[]);
                        pass.dispatch_workgroups(64, 1, 1);
                    }
                    cmd.copy_buffer_to_buffer(&result, 0, &read, 0, READ);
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
                    let hits: &[[u32; 4]] = bytemuck::cast_slice(&mapped);
                    for (i, &gpu) in hits.iter().enumerate() {
                        let end = [x + (i % 64) as i32 - 32, 0, z + (i / 64) as i32 - 32];
                        let cpu = scene.reference_hit([end[0] - dx, 63, end[2] - dz], end);
                        if gpu != cpu {
                            return Err(format!("city={city} seed={seed} view={view} ray={i} damaged={damaged} gpu={gpu:?} cpu={cpu:?}").into());
                        }
                    }
                    if damaged {
                        let changed = before[view]
                            .iter()
                            .zip(hits)
                            .filter(|(a, b)| a != b)
                            .count();
                        let count = |h: &[[u32; 4]]| h.iter().filter(|r| r[3] > 0).count();
                        let a = count(&before[view]);
                        let b = count(hits);
                        assert!(changed > 0 && a > 0 && b > 0);
                        let map = if city { "B" } else { "A" };
                        println!("{map},{seed},{view},{a},{changed},{b}");
                    } else {
                        before[view].copy_from_slice(hits);
                    }
                    drop(mapped);
                    read.unmap();
                }
            }
        }
    }
    Ok(())
}
fn wall(city: bool, side: i32) -> i32 {
    if !city {
        2320
    } else if side > 0 {
        4040
    } else {
        4135
    }
}
