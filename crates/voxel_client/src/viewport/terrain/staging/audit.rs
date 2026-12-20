//! End-of-smoke validation only. Neither the wait nor the readback is used in gameplay.
use super::{CELL_BYTES, Device, Display, MapMode, STRIDE, Staging, Usage, WORD};
use crate::brick_gpu::BrickGpu;
use std::{sync::mpsc, time::Duration};
use voxel_sim::map::bricks::DENSE;

impl Staging {
    pub(in crate::viewport::terrain) fn report(
        &self,
        device: &Device,
        queue: &wgpu::Queue,
        gpu: &BrickGpu,
        damage: &Display,
    ) -> Result<String, String> {
        let count = damage.snapshots().count();
        if count == 0 || damage.backlog > 0 || self.prepared.is_some() || self.stats.pages == 0 {
            return Err("incomplete damage upload".into());
        }
        const TIMING_BYTES: u64 = 16;
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("damage validation"),
            size: TIMING_BYTES + (count * STRIDE) as u64,
            usage: Usage::MAP_READ | Usage::COPY_DST,
            mapped_at_creation: false,
        });
        let mut cmd = device.create_command_encoder(&Default::default());
        if let Some(query) = &self.timestamps {
            let times = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("last damage timestamps"),
                size: wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT,
                usage: Usage::QUERY_RESOLVE | Usage::COPY_SRC,
                mapped_at_creation: false,
            });
            cmd.resolve_query_set(query, 0..2, &times, 0);
            cmd.copy_buffer_to_buffer(&times, 0, &out, 0, TIMING_BYTES);
        }
        // Read in physical slot order. Compute all source addresses independently
        // of the previous upload batch; include both the cells and the reference.
        for (i, page) in damage.snapshots().enumerate() {
            let base = TIMING_BYTES + (i * STRIDE) as u64;
            let bank = page.slot / gpu.page_slots;
            let offset = u64::from(page.slot - bank * gpu.page_slots) * CELL_BYTES as u64;
            let src = gpu.pages.get(bank as usize).ok_or("invalid audit bank")?;
            cmd.copy_buffer_to_buffer(src, offset, &out, base, CELL_BYTES as u64);
            cmd.copy_buffer_to_buffer(
                &gpu.grid,
                (page.brick * WORD) as u64,
                &out,
                base + CELL_BYTES as u64,
                WORD as u64,
            );
        }

        let submitted = queue.submit([cmd.finish()]);
        let (tx, rx) = mpsc::channel();
        out.slice(..).map_async(MapMode::Read, move |r| {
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
        self.select()?.ok_or("damage staging still busy")?;
        let data = out.get_mapped_range(..).map_err(|e| e.to_string())?;
        let (times, cells) = data.split_at(TIMING_BYTES as usize);
        let gpu_ms = if self.timestamps.is_some() {
            let [start, stop] = bytemuck::pod_read_unaligned::<[u64; 2]>(times);
            stop.checked_sub(start)
                .filter(|n| *n > 0)
                .map(|n| n as f64 * f64::from(queue.get_timestamp_period()) * 1e-6)
        } else {
            None
        };
        let (blocks, tail) = cells.as_chunks::<STRIDE>();
        if !tail.is_empty() || blocks.len() != count {
            return Err("incomplete GPU page readback".into());
        }
        for (expected, bytes) in damage.snapshots().zip(blocks) {
            let (values, index) = bytes.split_at(CELL_BYTES);
            if values != expected.cells || index != (DENSE | expected.slot).to_le_bytes() {
                return Err(format!(
                    "damage GPU mismatch at brick {} slot {}",
                    expected.brick, expected.slot
                ));
            }
        }
        drop(data);
        out.unmap();

        let stats = &self.stats;
        let [a, b] = stats.batches;
        Ok(format!(
            concat!(
                "frames={}\npages={}\ncoalesced={}\nstage0={}\nstage1={}\ndeferred={}\n",
                "bytes={}\nverified={}\npeak_pages={}\ncpu_max_us={}\ngpu_last_ms={}\n"
            ),
            a + b,
            stats.pages,
            damage.coalesced(),
            a,
            b,
            stats.deferred,
            stats.pages * STRIDE as u64,
            count,
            stats.peak_pages,
            stats.cpu_max.as_micros(),
            gpu_ms.map_or_else(|| "n/a".into(), |ms| format!("{ms:.6}")),
        ))
    }
}
