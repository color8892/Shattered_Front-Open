//! M0-01. Opt-in destructive-to-test-buffers-only GPU capacity probe.
use std::{
    error::Error,
    sync::mpsc,
    time::{Duration, Instant},
};
use voxel_sim::fixture::BRICK_BYTES;
use wgpu::{Buffer, BufferUsages as Usage, Device, Queue};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MIB: u64 = 1024 * 1024;
const CAP: usize = 800_000;
const BANK: usize = 16_384;
const BURST: usize = 2048;
const EXTRA: usize = 40_000;
const BYTES: u64 = BRICK_BYTES as u64;
const STAGING: u64 = BURST as u64 * BYTES;

fn wait(device: &Device) -> Result<()> {
    device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(30)),
    })?;
    Ok(())
}
fn buffer(device: &Device, size: u64, usage: Usage) -> Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("M0-01"),
        size,
        usage,
        mapped_at_creation: false,
    })
}
fn bank_range(slot: usize, count: usize) -> Option<(usize, u64)> {
    if count == 0 || slot >= CAP || count > CAP - slot || count > BANK - slot % BANK {
        return None;
    }
    Some((slot / BANK, (slot % BANK) as u64 * BYTES))
}
// Compact CPU authority: store one word per brick and expand it losslessly.
// Every 32-bit word encodes both identity and position within the brick.
fn expand(words: &mut [u32], keys: &[u32]) {
    for (brick, &key) in words.as_chunks_mut::<1024>().0.iter_mut().zip(keys) {
        for (offset, w) in brick.iter_mut().enumerate() {
            *w = key ^ (offset as u32).rotate_left(22)
        }
    }
}
struct Pool<'a> {
    device: &'a Device,
    queue: &'a Queue,
    banks: Vec<Buffer>,
    read: Buffer,
    words: Vec<u32>,
    owners: Vec<Option<usize>>,
    keys: Vec<u32>,
}
impl<'a> Pool<'a> {
    fn new(device: &'a Device, queue: &'a Queue, seed: u32) -> Self {
        let banks = (0..CAP)
            .step_by(BANK)
            .map(|i| {
                buffer(
                    device,
                    (CAP - i).min(BANK) as u64 * BYTES,
                    Usage::STORAGE | Usage::COPY_SRC | Usage::COPY_DST,
                )
            })
            .collect();
        Self {
            device,
            queue,
            banks,
            read: buffer(device, STAGING, Usage::MAP_READ | Usage::COPY_DST),
            words: vec![0; STAGING as usize / 4],
            owners: vec![None; CAP],
            keys: (0..(CAP + EXTRA) as u32)
                .map(|i| i ^ seed.rotate_left(20))
                .collect(),
        }
    }
    fn transfer(&mut self, start: usize, end: usize, batch: usize, write: bool) -> Result<usize> {
        let mut id = start;
        let mut rounds = 0;
        while id < end {
            let slot = id % CAP;
            let n = (end - id)
                .min(batch)
                .min(BANK - slot % BANK)
                .min(CAP - slot);
            let (bank, offset) = bank_range(slot, n).ok_or("invalid bank range")?;
            let size = n as u64 * BYTES;
            let keys = self.keys.get(id..id + n).ok_or("invalid CPU range")?;
            let words = &mut self.words[..n * 1024];
            expand(words, keys);
            let data: &[u8] = bytemuck::cast_slice(words);
            if write {
                self.queue.write_buffer(&self.banks[bank], offset, data);
                self.queue.submit([]);
                wait(self.device)?;
                for j in 0..n {
                    self.owners[slot + j] = Some(id + j);
                }
            } else {
                for j in 0..n {
                    if self.owners[slot + j] != Some(id + j) {
                        return Err(format!("stale mapping {}", id + j).into());
                    }
                }
                let mut encoder = self.device.create_command_encoder(&Default::default());
                encoder.copy_buffer_to_buffer(&self.banks[bank], offset, &self.read, 0, size);
                self.queue.submit([encoder.finish()]);
                let slice = self.read.slice(..size);
                let (tx, rx) = mpsc::channel();
                slice.map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
                wait(self.device)?;
                rx.recv_timeout(Duration::from_secs(5))??;
                {
                    let bytes = slice.get_mapped_range()?;
                    if &bytes[..] != data {
                        return Err(format!("content mismatch in {id}..{}", id + n).into());
                    }
                }
                self.read.unmap();
            }
            id += n;
            rounds += 1;
        }
        Ok(rounds)
    }
}
fn reserve(device: &Device, queue: &Queue, mut bytes: u64, out: &mut Vec<Buffer>) -> Result<()> {
    while bytes > 0 {
        let len = bytes.min(64 * MIB);
        let b = buffer(device, len, Usage::COPY_DST | Usage::COPY_SRC);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&b, 0, None);
        queue.submit([encoder.finish()]);
        wait(device)?;
        out.push(b);
        bytes -= len;
    }
    Ok(())
}
fn main() -> Result<()> {
    let seed: u32 = std::env::args()
        .nth(1)
        .ok_or("explicit seed 11,29,47 required")?
        .parse()?;
    if ![11, 29, 47].contains(&seed) {
        return Err("unsupported seed".into());
    }
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    let info = adapter.get_info();
    println!(
        "seed={seed} gpu={info:?} max_buffer={} max_binding={}",
        adapter.limits().max_buffer_size,
        adapter.limits().max_storage_buffer_binding_size
    );
    if info.device_type != wgpu::DeviceType::DiscreteGpu {
        return Err("discrete adapter required".into());
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let start = Instant::now();
    let mut pool = Pool::new(&device, &queue, seed);
    println!(
        "banks={} configured={CAP} pool_mib={}",
        pool.banks.len(),
        CAP as u64 * BYTES / MIB
    );
    let mut last = 0;
    for count in [200_000, 600_000, CAP] {
        pool.transfer(last, count, BURST, true)?;
        pool.transfer(last, count, BURST, false)?;
        pool.transfer(0, 1, 1, false)?;
        println!(
            "active={count} verified_bytes={} elapsed_ms={}",
            count as u64 * BYTES,
            start.elapsed().as_millis()
        );
        last = count;
    }
    let mut padding = Vec::new();
    let mut allocated = CAP as u64 * BYTES + STAGING;
    for target in [4772, 5163] {
        reserve(&device, &queue, target * MIB - allocated, &mut padding)?;
        allocated = target * MIB;
        println!("resident_test_mib={target}");
        std::thread::sleep(Duration::from_secs(3));
    }
    pool.transfer(CAP, CAP + 1, 1, true)?;
    if pool.owners[0] != Some(CAP) || pool.transfer(0, 1, 1, false).is_ok() {
        return Err("stale id visible".into());
    }
    pool.transfer(CAP + 1, CAP + EXTRA, BURST, true)?;
    pool.transfer(CAP, CAP + EXTRA, BURST, false)?;
    let near = pool.transfer(0, 4096, 512, true)?;
    pool.transfer(0, 4096, BURST, false)?;
    pool.transfer(4096, EXTRA, BURST, true)?;
    pool.transfer(0, CAP, BURST, false)?;
    if let Some(e) = pollster::block_on(scope.pop()) {
        return Err(e.into());
    }
    println!(
        "PASS seed={seed} restored={EXTRA} near_batches={near} verified={CAP} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    Ok(())
}
#[test]
fn boundaries() {
    assert_eq!(bank_range(0, 1), Some((0, 0)));
    assert_eq!(bank_range(BANK, 1), Some((1, 0)));
    assert_eq!(bank_range(BANK - 1, 2), None);
    assert!(bank_range(CAP - 1, 1).is_some());
    assert_eq!(bank_range(CAP - 1, 2), None);
    assert_eq!(bank_range(CAP, 1), None);
    assert_eq!(bank_range(usize::MAX, 1), None);
}
