//! M1-08 獨立 Vulkan 容量探針。只建立一個池且只觸碰 20 bytes，無視窗、不建立場景。
use std::{process::ExitCode, sync::mpsc, time::Duration};
use wgpu::{BufferUsages as Usage, Device, ErrorFilter, Limits};

const BYTES: u64 = 800_000 * 4096;
const SAMPLES: [(u64, u32); 5] = [
    (0, 0xa1b2_c3d4),
    (BYTES / 2, 0x3141_5926),
    ((1u64 << 31) - 4, 0xabcd_9876),
    (1u64 << 31, 0x1020_3040),
    (BYTES - 4, 0x55aa_1122),
];

fn checked<T>(d: &Device, op: impl FnOnce() -> T) -> Result<T, String> {
    let scopes = [
        ErrorFilter::OutOfMemory,
        ErrorFilter::Internal,
        ErrorFilter::Validation,
    ]
    .map(|kind| d.push_error_scope(kind));
    let value = op();
    let mut error = None;
    for scope in scopes.into_iter().rev() {
        error = error.or(pollster::block_on(scope.pop()));
    }
    match error {
        Some(e) => Err(e.to_string()),
        None => Ok(value),
    }
}

fn probe() -> Result<(), String> {
    println!("requested_bytes={BYTES}");
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .map_err(|e| format!("Vulkan adapter: {e}"))?;
    let info = adapter.get_info();
    let limits = adapter.limits();
    let buffer_ok = limits.max_buffer_size >= BYTES;
    let binding_ok = buffer_ok && limits.max_storage_buffer_binding_size >= BYTES;
    println!("adapter={}\nbackend={:?}", info.name, info.backend);
    println!(
        "adapter_max_buffer={}\nadapter_max_binding={}",
        limits.max_buffer_size, limits.max_storage_buffer_binding_size
    );
    println!("single_buffer_limit_ok={buffer_ok}\nsingle_binding_limit_ok={binding_ok}");
    if !buffer_ok || info.device_type == wgpu::DeviceType::Cpu {
        println!("single_allocated=false");
        return Err("requires a hardware Vulkan adapter permitting a 3125 MiB buffer".into());
    }

    // 提高配置上限。單次 storage 綁定上限獨立請求，絕不超過 adapter 公告值。
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: Limits {
            max_buffer_size: BYTES,
            max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size.min(BYTES),
            ..Default::default()
        },
        ..Default::default()
    }))
    .map_err(|e| format!("request device: {e}"))?;
    let actual = device.limits();
    println!(
        "device_max_buffer={}\ndevice_max_binding={}",
        actual.max_buffer_size, actual.max_storage_buffer_binding_size
    );
    if actual.max_buffer_size < BYTES {
        println!("single_allocated=false");
        return Err("negotiated buffer limit is too small".into());
    }
    let allocation = checked(&device, || {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("one 3125 MiB brick pool"),
            size: BYTES,
            usage: Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            mapped_at_creation: false,
        })
    });
    println!("single_allocated={}", allocation.is_ok());
    let pool = allocation.map_err(|e| format!("single buffer allocation: {e}"))?;

    // 不建立整池綁定或清零整池。先寫全部位置，再依序回讀以檢查位址別名。
    let readback = checked(&device, || {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sampled addresses"),
            size: 4 * SAMPLES.len() as u64,
            usage: Usage::COPY_DST | Usage::MAP_READ,
            mapped_at_creation: false,
        })
    })?;
    let submitted = checked(&device, || {
        let mut cmd = device.create_command_encoder(&Default::default());
        for (i, (offset, value)) in SAMPLES.into_iter().enumerate() {
            queue.write_buffer(&pool, offset, &value.to_le_bytes());
            cmd.copy_buffer_to_buffer(&pool, offset, &readback, 4 * i as u64, 4);
        }
        queue.submit([cmd.finish()])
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
    let bytes = readback
        .slice(..)
        .get_mapped_range()
        .map_err(|e| e.to_string())?;
    for (i, (offset, value)) in SAMPLES.into_iter().enumerate() {
        let got = u32::from_le_bytes(bytes.as_chunks::<4>().0[i]);
        if got != value {
            return Err(format!(
                "offset {offset}: expected {value:08x}, got {got:08x}"
            ));
        }
        println!("sample_{i}={offset},0x{got:08x}");
    }
    drop(bytes);
    readback.unmap();
    println!("sample_count={}", SAMPLES.len());
    Ok(())
}

fn main() -> ExitCode {
    let result = probe();
    println!("readback_ok={}", result.is_ok());
    if let Err(e) = result {
        eprintln!("M1-08 single buffer probe failed: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
