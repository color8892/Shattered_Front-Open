//! M1-08 短測。取樣與主繪圖共用 WGSL，並以原始地圖逐點核對，避免只比對上傳副本。
use crate::brick_gpu::BrickGpu;
use std::{sync::mpsc, time::Duration};
use voxel_sim::map::{HEIGHT, Map, SIDE, TILE, bricks::BrickMap};
use wgpu::{BufferUsages as Usage, Device, ErrorFilter, Queue};

const SHADER: &str = concat!(
    include_str!("bricks.wgsl"),
    r#"
@group(0) @binding(0) var<storage,read_write> probes:array<vec4u>;
@compute @workgroup_size(64)
fn audit(@builtin(global_invocation_id) id:vec3u) {
    if id.x >= arrayLength(&probes) { return; }
    let sample_arg=probes[id.x];
    probes[id.x]=vec4u(sample_arg.xyz,map_voxel(vec3i(sample_arg.xyz),sample_arg.w));
}
"#
);

type Probe = [u32; 4];

fn probes(map: &Map, stride: u32) -> Result<Vec<Probe>, String> {
    let width = SIDE / TILE;
    let mut points =
        Vec::with_capacity((width * width * 2) as usize + map.buildings().len() * 4 + 8192);
    // 每個 16×16 水平分塊各取基岩與地表，變化格內 XZ，覆蓋四個位元組位置。
    for bz in 0..width {
        for bx in 0..width {
            let x = bx * TILE + (bx * 7 + bz * 2) % TILE;
            let z = bz * TILE + (bz * 5 + bx * 4) % TILE;
            let y = u32::from(map.column(x, z).height);
            points.push([x, 0, z, stride]);
            points.push([x, y, z, stride]);
            if (bz * width + bx).is_multiple_of(256) {
                for h in [15, 16, y.saturating_sub(1), y + 1, HEIGHT - 1] {
                    points.push([x, h, z, stride]);
                }
            }
        }
    }
    // 工坊的中心點可能是天井，找出確實含有建築的一柱。
    for b in map.buildings() {
        let x0 = b.x - b.width / 2;
        let z0 = b.z - b.depth / 2;
        let (x, z, y) = (z0..z0 + b.depth)
            .find_map(|z| {
                (x0..x0 + b.width).find_map(|x| {
                    let roof = u32::from(map.surface(x, z).height);
                    (roof >= b.y).then_some((x, z, roof))
                })
            })
            .ok_or("workshop has no occupied column")?;
        for h in [b.y - 1, b.y, y, y + 1] {
            points.push([x, h, z, stride]);
        }
    }
    for x in [0, 15, 16, SIDE - 1, SIDE] {
        for z in [0, 15, 16, SIDE - 1, SIDE] {
            for y in [0, 15, 16, 63, 64, 65, HEIGHT - 1, HEIGHT] {
                points.push([x, y, z, stride]);
            }
        }
    }
    Ok(points)
}

// 只在未使用槽寫入互異的哨兵值。若末槽已有地圖資料，直接比對該槽最後四個材質。
fn tails(gpu: &BrickGpu, dense: &[[u8; 4096]]) -> Result<Vec<u32>, String> {
    if gpu.page_slots == 0
        || gpu.used as usize != dense.len()
        || gpu.used > gpu.allocated
        || gpu.allocated.div_ceil(gpu.page_slots) as usize != gpu.pages.len()
    {
        return Err("inconsistent brick pool metadata".into());
    }
    gpu.pages
        .iter()
        .enumerate()
        .map(|(i, page)| {
            let base = i as u32 * gpu.page_slots;
            let end = base + (gpu.allocated - base).min(gpu.page_slots);
            if page.size() != u64::from(end - base) * 4096 {
                return Err(format!("brick page {i} has incorrect extent"));
            }
            Ok(match dense.get((end - 1) as usize) {
                Some(slot) => bytemuck::pod_read_unaligned(&slot[4092..]),
                None => 0xa713_0000 | i as u32,
            })
        })
        .collect()
}

fn checked<T>(device: &Device, op: impl FnOnce() -> T) -> Result<T, String> {
    let scopes = [
        ErrorFilter::OutOfMemory,
        ErrorFilter::Internal,
        ErrorFilter::Validation,
    ]
    .map(|kind| device.push_error_scope(kind));
    let value = op();
    let mut failure = None;
    for scope in scopes.into_iter().rev() {
        failure = failure.or(pollster::block_on(scope.pop()));
    }
    match failure {
        Some(e) => Err(format!("brick GPU audit: {e}")),
        None => Ok(value),
    }
}

/// 僅供完整地圖短測。完成後釋放所有探針及回讀資源。
pub(super) fn verify(
    device: &Device,
    queue: &Queue,
    gpu: &BrickGpu,
    map: &Map,
    bricks: &BrickMap,
) -> Result<String, String> {
    let pipeline = checked(device, || {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("brick samples"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("brick samples"),
            layout: None,
            module: &module,
            entry_point: Some("audit"),
            compilation_options: Default::default(),
            cache: None,
        })
    })?;
    let mut points = probes(map, gpu.page_slots)?;
    let base_count = points.len();
    if gpu.has_towers() {
        // Probe the highest occupied cell of every allocated 16x16 column
        // plus the dense/sparse transition and both sides of the roof.
        let side = (SIDE / TILE) as usize;
        let plane = side * side;
        for (tile, &start) in bricks.entries[32 * plane..33 * plane].iter().enumerate() {
            if start == 0 {
                continue;
            }
            let column = &bricks.entries[start as usize..start as usize + 256];
            let by = column
                .iter()
                .rposition(|v| *v != 0)
                .ok_or("empty upper column")?;
            let word = column[by];
            let i = if word & voxel_sim::map::bricks::DENSE != 0 {
                bricks.dense[(word & voxel_sim::map::bricks::MASK) as usize]
                    .iter()
                    .rposition(|m| *m != 0)
                    .ok_or("empty upper page")? as u32
            } else {
                4095
            };
            let x = (tile % side) as u32 * TILE + i % TILE;
            let z = (tile / side) as u32 * TILE + (i / TILE) % TILE;
            let roof = (32 + by as u32) * TILE + i / (TILE * TILE);
            for h in [511, 512, roof - 1, roof, roof + 1] {
                points.push([x, h, z, gpu.page_slots]);
            }
        }
    }
    sample(
        device,
        queue,
        &pipeline,
        gpu,
        &bricks.dense,
        &points,
        |x, y, z| map.voxel(x, y, z),
    )?;
    page_test(device, queue, &pipeline).map_err(|e| format!("six-page lookup: {e}"))?;
    Ok(format!(
        "gpu_probes={}\nupper_probes={}\npage_tails={}\ngpu_match=true\ngpu_page_test=true\n",
        points.len(),
        points.len() - base_count,
        gpu.pages.len()
    ))
}

// 另建 44 KiB 的測試池。所有材質都避開 0 和輸入步幅 2，漏寫、頁錯位皆會被查出。
fn page_test(
    device: &Device,
    queue: &Queue,
    pipeline: &wgpu::ComputePipeline,
) -> Result<(), String> {
    let material = |x: u32, y: u32, z: u32| (3 + (x * 13 + y * 43 + z * 17) % 251) as u8;
    let dense = std::array::from_fn(|slot| {
        std::array::from_fn(|i| {
            let k = i as u32;
            material(slot as u32 * 16 + k % 16, k / 256, k / 16 % 16)
        })
    });
    let gpu = BrickGpu::audit_pages(device, queue, &dense)?;
    if gpu.pages.len() != 6 || gpu.page_slots != 2 {
        return Err("expected five full pages and a one-slot tail".into());
    }
    let mut points = Vec::with_capacity(11 * 4096);
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..11 * 16 {
                points.push([x, y, z, gpu.page_slots]);
            }
        }
    }
    sample(device, queue, pipeline, &gpu, &dense, &points, material)
}

fn sample(
    device: &Device,
    queue: &Queue,
    pipeline: &wgpu::ComputePipeline,
    gpu: &BrickGpu,
    dense: &[[u8; 4096]],
    points: &[Probe],
    voxel: impl Fn(u32, u32, u32) -> u8,
) -> Result<(), String> {
    let expected = tails(gpu, dense)?;
    let bytes = std::mem::size_of_val(points) as u64;
    let terrain = gpu.bind_group(device, &pipeline.get_bind_group_layout(1))?;
    let (readback, submitted) = checked(device, || {
        let data = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe coordinates and results"),
            size: bytes,
            usage: Usage::STORAGE | Usage::COPY_SRC | Usage::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("brick audit readback"),
            size: bytes + 4 * expected.len() as u64,
            usage: Usage::MAP_READ | Usage::COPY_DST,
            mapped_at_creation: false,
        });
        let inputs = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("probe coordinates"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: data.as_entire_binding(),
            }],
        });
        queue.write_buffer(&data, 0, bytemuck::cast_slice(points));
        let mut cmd = device.create_command_encoder(&Default::default());
        {
            let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("brick lookup"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &inputs, &[]);
            pass.set_bind_group(1, &terrain, &[]);
            pass.dispatch_workgroups((points.len() as u32).div_ceil(64), 1, 1);
        }
        cmd.copy_buffer_to_buffer(&data, 0, &readback, 0, bytes);
        for (i, page) in gpu.pages.iter().enumerate() {
            let offset = page.size() - 4;
            let end = i as u32 * gpu.page_slots + (page.size() / 4096) as u32;
            if end > gpu.used {
                queue.write_buffer(page, offset, &expected[i].to_le_bytes());
            }
            cmd.copy_buffer_to_buffer(page, offset, &readback, bytes + i as u64 * 4, 4);
        }
        (readback, queue.submit([cmd.finish()]))
    })?;

    let (tx, rx) = mpsc::channel();
    readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let timeout = Duration::from_secs(5);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submitted),
            timeout: Some(timeout),
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(timeout)
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let data = readback
        .slice(..)
        .get_mapped_range()
        .map_err(|e| e.to_string())?;
    let (results, ends) = data.split_at(bytes as usize);
    if ends != bytemuck::cast_slice::<u32, u8>(&expected) {
        return Err("brick page tail mismatch".into());
    }
    for (&[x, y, z, _], out) in points
        .iter()
        .zip(results.as_chunks::<{ size_of::<Probe>() }>().0.iter())
    {
        let value = u32::from(voxel(x, y, z));
        let actual: Probe = bytemuck::pod_read_unaligned(out);
        if actual != [x, y, z, value] {
            return Err(format!(
                "brick lookup [{x},{y},{z}] expected {value}, GPU returned {actual:?}"
            ));
        }
    }
    drop(data);
    readback.unmap();
    Ok(())
}
