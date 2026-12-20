//! M0-02. Offscreen differential uploads and byte-exact GPU verification.
use std::{
    collections::VecDeque,
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use voxel_sim::damage::{Battle, Load, TickCommand};
use wgpu::{Buffer, BufferUsages as U, Device, Queue, util::DeviceExt};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BLOCK: usize = 4096;
struct Dirty {
    order: VecDeque<usize>,
    since: Vec<Option<u32>>,
}
impl Dirty {
    fn new(n: usize) -> Self {
        Self {
            order: VecDeque::with_capacity(n),
            since: vec![None; n],
        }
    }
    fn add(&mut self, b: usize, t: u32) {
        if self.since[b].is_none() {
            self.since[b] = Some(t);
            self.order.push_back(b)
        }
    }
    fn pop(&mut self, t: u32) -> Option<(usize, u32)> {
        let b = self.order.pop_front()?;
        let age = t - self.since[b].take()? + 1;
        Some((b, age))
    }
}
struct Gpu<'a> {
    d: &'a Device,
    q: &'a Queue,
    pipe: &'a wgpu::ComputePipeline,
    bind: wgpu::BindGroup,
    pages: Buffer,
    stage: Buffer,
    readback: Buffer,
    image: Buffer,
    packed: Vec<u8>,
    ids: Vec<usize>,
}
fn wait(d: &Device) -> Result<()> {
    d.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(10)),
    })?;
    Ok(())
}
impl<'a> Gpu<'a> {
    fn new(
        d: &'a Device,
        q: &'a Queue,
        pipe: &'a wgpu::ComputePipeline,
        w: &Battle,
        seed: u32,
    ) -> Self {
        let alloc = |size, usage| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let init = |contents: &[u8], usage| {
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let grid = init(bytemuck::cast_slice(w.scene().index()), U::STORAGE);
        let pages = init(w.scene().bytes(), U::STORAGE | U::COPY_DST | U::COPY_SRC);
        let image = alloc(super::BYTES, U::STORAGE | U::COPY_SRC);
        let i = seed % 8;
        let j = seed / 8 % 8;
        let x = (3400 + 320 * (i / 2) + 144 * (i % 2)) as f32;
        let z = (3408 + 320 * (j / 2) + 144 * (j % 2)) as f32;
        let cam = init(
            bytemuck::cast_slice(&[x + 42., z + 8., 1.12f32, 240.]),
            U::UNIFORM,
        );
        let entries: Vec<_> = [&grid, &pages, &image, &cam]
            .into_iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &entries,
        });
        Self {
            d,
            q,
            pipe,
            bind,
            pages,
            image,
            stage: alloc(512 * 4096, U::COPY_SRC | U::COPY_DST),
            readback: alloc(w.scene().bytes().len() as u64, U::MAP_READ | U::COPY_DST),
            packed: Vec::with_capacity(512 * BLOCK),
            ids: Vec::with_capacity(512),
        }
    }
    fn frame(&mut self, w: &Battle, dirty: &mut Dirty, t: u32, cap: usize) -> (usize, u32, u64) {
        let begin = Instant::now();
        self.ids.clear();
        self.packed.clear();
        let mut oldest = 0;
        while self.ids.len() < cap {
            let Some((b, age)) = dirty.pop(t) else { break };
            self.ids.push(b);
            oldest = oldest.max(age);
            self.packed
                .extend_from_slice(&w.scene().bytes()[b * BLOCK..(b + 1) * BLOCK]);
        }
        let mut cmd = self.d.create_command_encoder(&Default::default());
        if !self.ids.is_empty() {
            self.q.write_buffer(&self.stage, 0, &self.packed);
            let mut i = 0;
            while i < self.ids.len() {
                let first = i;
                i += 1;
                while i < self.ids.len() && self.ids[i] == self.ids[i - 1] + 1 {
                    i += 1;
                }
                cmd.copy_buffer_to_buffer(
                    &self.stage,
                    (first * BLOCK) as u64,
                    &self.pages,
                    (self.ids[first] * BLOCK) as u64,
                    ((i - first) * BLOCK) as u64,
                );
            }
        }
        {
            let mut pass = cmd.begin_compute_pass(&Default::default());
            pass.set_pipeline(self.pipe);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.dispatch_workgroups(240, 135, 1);
        }
        self.q.submit([cmd.finish()]);
        (self.ids.len(), oldest, begin.elapsed().as_nanos() as u64)
    }
    fn inspect(&self, src: &Buffer, check: impl FnOnce(&[u8]) -> Result<()>) -> Result<()> {
        let mut cmd = self.d.create_command_encoder(&Default::default());
        cmd.copy_buffer_to_buffer(src, 0, &self.readback, 0, src.size());
        self.q.submit([cmd.finish()]);
        let slice = self.readback.slice(..src.size());
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        wait(self.d)?;
        rx.recv_timeout(Duration::from_secs(3))??;
        let result = check(&slice.get_mapped_range()?);
        self.readback.unmap();
        result
    }
    fn verify(&self, w: &Battle) -> Result<()> {
        self.inspect(&self.pages, |bytes| {
            if bytes == w.scene().bytes() {
                Ok(())
            } else {
                Err("residency mismatch".into())
            }
        })
    }
    fn capture(&self, path: &Path) -> Result<()> {
        self.inspect(&self.image, |bytes| {
            let mut png = png::Encoder::new(BufWriter::new(File::create_new(path)?), 1920, 1080);
            png.set_color(png::ColorType::Rgba);
            let mut writer = png.write_header()?;
            writer.write_image_data(bytes)?;
            writer.finish()?;
            Ok(())
        })
    }
}
pub(super) fn run(
    root: &Path,
    seed: u32,
    d: &Device,
    q: &Queue,
    pipe: &wgpu::ComputePipeline,
) -> Result<()> {
    let mut csv = BufWriter::new(File::create_new(root.join("uploads.csv"))?);
    writeln!(
        csv,
        "case,cap,tick,submitted,remaining,age_frames,submit_ns"
    )?;
    let mut exceeded = false;
    for cap in [256usize, 512] {
        let intact = Battle::new(seed, 1, false)?;
        let mut gpu = Gpu::new(d, q, pipe, &intact, seed);
        let mut dirty = Dirty::new(intact.scene().bytes().len() / BLOCK);
        gpu.frame(&intact, &mut dirty, 0, cap);
        wait(d)?;
        gpu.capture(&root.join(format!("before-{cap}.png")))?;
        let mut before = Vec::with_capacity(super::BYTES as usize);
        gpu.inspect(&gpu.image, |bytes| {
            before.extend_from_slice(bytes);
            Ok(())
        })?;
        // Scatter 2,048 distinct stale pages. Clear GPU data first to force real restoration.
        let mut cmd = d.create_command_encoder(&Default::default());
        for i in 0..2048 {
            let b = 3 * i;
            cmd.clear_buffer(&gpu.pages, (b * BLOCK) as u64, Some(BLOCK as u64));
            dirty.add(b, 1);
        }
        q.submit([cmd.finish()]);
        wait(d)?;
        for frame in 1..=(2048 / cap) as u32 {
            let (n, age, ns) = gpu.frame(&intact, &mut dirty, frame, cap);
            exceeded |= ns > 5_000_000;
            if n != cap || age != frame {
                return Err("burst batch mismatch".into());
            }
            wait(d)?;
            writeln!(
                csv,
                "Burst,{cap},{frame},{n},{},{age},{ns}",
                dirty.order.len()
            )?;
        }
        if !dirty.order.is_empty() {
            return Err("burst backlog".into());
        }
        gpu.verify(&intact)?;
        gpu.inspect(&gpu.image, |bytes| {
            if bytes != before {
                Err("restored image differs".into())
            } else {
                Ok(())
            }
        })?;
        for load in [Load::Normal, Load::Dense, Load::Spike] {
            let mut w = Battle::new(seed, 6, false)?;
            w.warmup(load)?;
            q.write_buffer(&gpu.pages, 0, w.scene().bytes());
            q.submit([]);
            wait(d)?;
            let mut times = Vec::with_capacity(5400);
            let mut ages = Vec::with_capacity(5400);
            let mut changed = 0;
            let mut captured = false;
            for tick in 1..=5410 {
                if tick <= 5400 {
                    w.step_fixed_30hz(TickCommand { tick, load })?;
                }
                let begin = Instant::now();
                if tick <= 5400 {
                    for &b in w.dirty() {
                        dirty.add(b, tick);
                    }
                }
                // Compress idle frames only when there is no update and no backlog.
                if dirty.order.is_empty() {
                    continue;
                }
                let (n, age, _) = gpu.frame(&w, &mut dirty, tick, cap);
                let ns = begin.elapsed().as_nanos() as u64;
                wait(d)?;
                times.push(ns);
                ages.push(age);
                changed += n;
                writeln!(
                    csv,
                    "{load:?},{cap},{tick},{n},{},{age},{ns}",
                    dirty.order.len()
                )?;
                if dirty.order.is_empty() && (!captured || tick >= 5400) {
                    captured = true;
                    gpu.inspect(&gpu.image, |bytes| {
                        if bytes == before {
                            Err("wall did not change".into())
                        } else {
                            Ok(())
                        }
                    })?;
                    gpu.verify(&w)?;
                    gpu.capture(&root.join(format!("{load:?}-{cap}-{tick}.png")))?;
                }
            }
            if !captured || times.is_empty() || !dirty.order.is_empty() || !w.valid_masks() {
                return Err("stale scene".into());
            }
            gpu.verify(&w)?;
            times.sort_unstable();
            ages.sort_unstable();
            let p = (times.len() * 99).div_ceil(100) - 1;
            println!(
                "{load:?} cap={cap} submitted={changed} p99_submit_ns={} p99_age={}",
                times[p], ages[p]
            );
            csv.flush()?;
            if times[p] > 5_000_000 || ages[p] > 3 {
                exceeded = true;
            }
        }
    }
    if exceeded {
        return Err("upload time or age exceeded".into());
    }
    Ok(())
}
#[test]
fn duplicate_pages_keep_oldest_tick() {
    let mut dirty = Dirty::new(3);
    dirty.add(2, 7);
    dirty.add(1, 8);
    dirty.add(2, 9);
    assert_eq!(dirty.pop(9), Some((2, 3)));
    assert_eq!(dirty.pop(9), Some((1, 2)));
    assert_eq!(dirty.pop(9), None);
    dirty.add(2, 11);
    assert_eq!(dirty.pop(11), Some((2, 1)));
}
