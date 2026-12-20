//! Two persistent, write-mapped transfer buffers. One command encoder records
//! the dense cells and the logical grid references before the ray marcher.
mod audit;

use crate::{
    brick_gpu::{self, BrickGpu},
    demolition::{Display, FRAME_LIMIT, Page, SPARE},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use voxel_sim::map::bricks::DENSE;
use wgpu::{Buffer, BufferUsages as Usage, CommandEncoder, Device, MapMode};

const CELL_BYTES: usize = 4096;
const WORD: usize = size_of::<u32>();
const STRIDE: usize = CELL_BYTES + WORD;
const MAPPED: u8 = 0;
const IN_FLIGHT: u8 = 1;
const FAILED: u8 = 2;

struct Slot {
    buffer: Buffer,
    state: Arc<AtomicU8>,
}

// A reference to one private slot. A page's final slot and the next page's
// first slot are adjacent in the source image, not in a GPU binding.
#[derive(Debug, PartialEq)]
struct Target {
    bank: usize,
    offset: u64,
    grid: u64,
}

impl Target {
    fn new(brick: usize, slot: u32, page_slots: u32) -> Self {
        Self {
            bank: (slot / page_slots) as usize,
            offset: u64::from(slot % page_slots) * CELL_BYTES as u64,
            grid: brick as u64 * WORD as u64,
        }
    }
    fn checked(gpu: &BrickGpu, page: &Page) -> Result<Self, &'static str> {
        let end = gpu.allocated.min(gpu.used + SPARE as u32);
        if !(gpu.used..end).contains(&page.slot)
            || page.brick as u64 >= gpu.grid.size() / WORD as u64
            || gpu.page_slots == 0
        {
            return Err("damage outside private map range");
        }
        let target = Self::new(page.brick, page.slot, gpu.page_slots);
        if gpu
            .pages
            .get(target.bank)
            .is_none_or(|b| target.offset + CELL_BYTES as u64 > b.size())
        {
            return Err("invalid damage page boundary");
        }
        Ok(target)
    }
}

fn available(states: [u8; 2], next: usize) -> Result<Option<usize>, &'static str> {
    if states.contains(&FAILED) {
        return Err("damage staging remap failed");
    }
    Ok([next, 1 - next].into_iter().find(|&i| states[i] == MAPPED))
}

#[derive(Default)]
struct Stats {
    batches: [u64; 2],
    deferred: u64,
    peak_pages: usize,
    pages: u64,
    prepare: Duration,
    cpu_max: Duration,
}

pub(super) struct Staging {
    slots: [Slot; 2],
    next: usize,
    prepared: Option<usize>,
    targets: Vec<Target>,
    stats: Stats,
    timestamps: Option<wgpu::QuerySet>,
}

impl Staging {
    pub(super) fn new(device: &Device, smoke: bool) -> Result<Self, String> {
        let measure = smoke
            && device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        brick_gpu::checked(device, || Self {
            slots: std::array::from_fn(|_| Slot {
                buffer: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("private brick staging"),
                    size: (FRAME_LIMIT * STRIDE) as u64,
                    usage: Usage::MAP_WRITE | Usage::COPY_SRC,
                    mapped_at_creation: true,
                }),
                state: Arc::new(AtomicU8::new(MAPPED)),
            }),
            next: 0,
            prepared: None,
            targets: Vec::with_capacity(FRAME_LIMIT),
            stats: Stats::default(),
            timestamps: measure.then(|| {
                device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("last damage batch"),
                    ty: wgpu::QueryType::Timestamp,
                    count: 2,
                })
            }),
        })
        .map_err(|e| format!("damage staging allocation: {e}"))
    }

    fn select(&self) -> Result<Option<usize>, &'static str> {
        available(
            self.slots
                .each_ref()
                .map(|s| s.state.load(Ordering::Acquire)),
            self.next,
        )
    }

    pub(super) fn prepare(
        &mut self,
        device: &Device,
        gpu: &BrickGpu,
        damage: &mut Display,
        focus: [f32; 3],
    ) -> Result<Option<u32>, String> {
        let start = Instant::now();
        // An interrupted/suspended draw may have kept one batch for the next submit.
        let mut slot = None;
        if self.prepared.is_none() {
            slot = self.select()?;
            if slot.is_none() {
                device
                    .poll(wgpu::PollType::Poll)
                    .map_err(|e| e.to_string())?;
                slot = self.select()?;
            }
        }
        damage.consume(slot.is_some(), focus)?;
        self.stats.deferred += u64::from(damage.backlog > 0);
        let Some(i) = slot.filter(|_| !damage.upload.is_empty()) else {
            return Ok(None);
        };
        let buffer = &self.slots[i].buffer;
        let mut dst = buffer.get_mapped_range_mut(..).map_err(|e| e.to_string())?;
        let mut used = gpu.used;
        for (n, page) in damage.upload.iter().enumerate() {
            self.targets.push(Target::checked(gpu, page)?);
            let pos = n * STRIDE;
            dst.slice(pos..pos + CELL_BYTES)
                .copy_from_slice(&page.cells);
            dst.slice(pos + CELL_BYTES..pos + STRIDE)
                .copy_from_slice(&(DENSE | page.slot).to_le_bytes());
            used = used.max(page.slot + 1);
        }
        drop(dst);
        buffer.unmap();
        self.prepared = Some(i);
        self.stats.prepare = start.elapsed();
        Ok(Some(used))
    }

    pub(super) fn encode(&mut self, cmd: &mut CommandEncoder, gpu: &BrickGpu) {
        let Some(i) = self.prepared.take() else {
            return;
        };
        let start = Instant::now();
        let slot = &self.slots[i];
        let count = self.targets.len();
        if let Some(query) = &self.timestamps {
            cmd.write_timestamp(query, 0);
        }
        for (n, target) in self.targets.drain(..).enumerate() {
            let src = (n * STRIDE) as u64;
            cmd.copy_buffer_to_buffer(
                &slot.buffer,
                src,
                &gpu.pages[target.bank],
                target.offset,
                CELL_BYTES as u64,
            );
            cmd.copy_buffer_to_buffer(
                &slot.buffer,
                src + CELL_BYTES as u64,
                &gpu.grid,
                target.grid,
                WORD as u64,
            );
        }
        if let Some(query) = &self.timestamps {
            cmd.write_timestamp(query, 1);
        }
        slot.state.store(IN_FLIGHT, Ordering::Release);
        let state = Arc::clone(&slot.state);
        cmd.map_buffer_on_submit(&slot.buffer, MapMode::Write, .., move |result| {
            state.store(
                if result.is_ok() { MAPPED } else { FAILED },
                Ordering::Release,
            );
        });
        self.next = 1 - i;
        self.stats.batches[i] += 1;
        self.stats.pages += count as u64;
        self.stats.peak_pages = self.stats.peak_pages.max(count);
        self.stats.cpu_max = self.stats.cpu_max.max(self.stats.prepare + start.elapsed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_write_busy_or_failed_slots() {
        assert_eq!(available([MAPPED; 2], 0), Ok(Some(0)));
        assert_eq!(available([MAPPED; 2], 1), Ok(Some(1)));
        assert_eq!(available([MAPPED, IN_FLIGHT], 1), Ok(Some(0)));
        assert_eq!(available([IN_FLIGHT; 2], 0), Ok(None));
        assert!(available([MAPPED, FAILED], 0).is_err());
    }

    #[test]
    fn page_boundary_and_matching_index() {
        assert_eq!(
            Target::new(12, 399_999, 400_000),
            Target {
                bank: 0,
                offset: 399_999 * 4096,
                grid: 48
            }
        );
        assert_eq!(
            Target::new(18, 400_000, 400_000),
            Target {
                bank: 1,
                offset: 0,
                grid: 72
            }
        );
        assert_eq!(
            Target::new(10, 10, 2),
            Target {
                bank: 5,
                offset: 0,
                grid: 40
            }
        );
        assert_eq!(STRIDE * FRAME_LIMIT, 1_049_600);
    }
}
