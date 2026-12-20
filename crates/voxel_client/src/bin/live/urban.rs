//! 固定腳本和計時皆在 client。權威世界只接收連號 TickCommand。
use super::*;
use bridge::{Actor, Mail, Snap};
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
    thread,
};
use voxel_sim::{
    breach::Report,
    damage::corridor::feet,
    recon::Stats,
    telemetry::{Recorder, Stage},
    urban::{TickCommand, UrbanScenario},
};

// 單一模擬執行緒記錄地形結束時刻。工作池內不讀時鐘。
struct TerrainClock {
    origin: Instant,
    ns: AtomicU64,
}
impl Recorder for TerrainClock {
    type Mark = ();
    fn boundary(&self, stage: Stage) {
        if matches!(stage, Stage::TerrainReady) {
            self.ns
                .store(self.origin.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }
    fn begin(&self) {}
    fn done(&self, _: (), _: usize, _: usize) {}
}
#[derive(Default)]
struct Tick {
    terrain_ns: u64,
    tick: u64,
    us: u64,
    step_ns: u64,
    publish_ns: u64,
    shots: usize,
    removed: u32,
    dirty: usize,
    nav: Report,
    recon: Stats,
    queued: usize,
    oldest_age: u64,
}
impl Tick {
    fn cpu_ns(&self) -> u64 {
        self.step_ns + self.publish_ns
    }
}

pub struct Trace {
    rows: Vec<Tick>,
    checks: Vec<(u64, [u64; 3])>,
    audit: bool,
    reset_us: u64,
    measured_start_us: u64,
}

/// --screen 只改變牆鐘排程。每一個權威步長仍為 1/30 秒。
pub(super) fn run(
    mut world: UrbanScenario,
    mail: Arc<Mutex<Mail>>,
    done: Arc<AtomicBool>,
    start: Instant,
    last: u64,
    warm: u64,
    hz: u64,
) -> std::result::Result<Trace, &'static str> {
    let mut rows = samples(last as usize);
    let mut checks = samples(((last - warm) / 30) as usize);
    let mut actors = Vec::with_capacity(204);
    let n = world.scene().bytes().len() / 4096;
    let mut modified = vec![false; n];
    let mut restore = Vec::with_capacity(n);
    let mut s = Snap::initial();
    let mut epoch = start;
    let mut reset_us = 0;
    for tick in 1..=last {
        let warming = tick <= warm;
        let local = if warming { tick } else { tick - warm };
        let target = epoch + Duration::from_secs_f64(local as f64 / hz as f64);
        thread::sleep(target.saturating_duration_since(Instant::now()));
        if done.load(Ordering::Relaxed) {
            break;
        }
        let begin = Instant::now();
        let clock = TerrainClock {
            origin: begin,
            ns: AtomicU64::new(0),
        };
        let m = world.step_recorded(TickCommand { tick: local as u32 }, &clock)?;
        let stepped = Instant::now();
        s.tick = tick;
        s.removed += u64::from(m.removed);
        if m.removed > 0 {
            s.last = m.removed;
            s.fire_tick = tick;
        }
        actors.clear();
        actors.extend(world.actors().map(|(flow, x, z)| {
            let [x, _, z] = feet(x, z);
            Actor {
                flow,
                pos: glam::Vec2::new(x as f32, z as f32),
            }
        }));
        // 索引表固定。暖機即使改過場景，也要把復原後的頁送到同一個 GPU。
        let dirty = world.dirty();
        let pages = if warming || (warm > 0 && local == 1 && !restore.is_empty()) {
            for &id in dirty {
                if !modified[id] {
                    restore.push(id);
                    modified[id] = true;
                }
            }
            if warming { dirty } else { restore.as_slice() }
        } else {
            dirty
        };
        let (queued, oldest_age) = mail.lock().map_err(|_| "snapshot poisoned")?.publish_scene(
            world.scene(),
            pages,
            &actors,
            s,
            begin,
        );
        let published = Instant::now();
        rows.push(Tick {
            terrain_ns: clock.ns.load(Ordering::Relaxed),
            tick,
            us: (published - start).as_micros() as u64,
            step_ns: (stepped - begin).as_nanos() as u64,
            publish_ns: (published - stepped).as_nanos() as u64,
            shots: m.shots,
            removed: m.removed,
            dirty: pages.len(),
            nav: m.nav,
            recon: m.recon,
            queued,
            oldest_age,
        });
        if tick == warm {
            let t = Instant::now();
            world.reset()?;
            s = Snap::initial();
            epoch = Instant::now();
            reset_us = (epoch - t).as_micros() as u64;
        } else if !warming && local.is_multiple_of(30) {
            checks.push((local, world.digests()));
        }
    }
    // 消費者可能與最後一個雜湊同時結束。先記完該步，再由主執行緒 join。
    let audit = rows.len() == last as usize
        && checks.len() == ((last - warm) / 30) as usize
        && checks.last().is_some_and(|(t, _)| *t == last - warm)
        && world.audit();
    Ok(Trace {
        rows,
        checks,
        audit,
        reset_us,
        measured_start_us: (epoch - start).as_micros() as u64,
    })
}
impl Trace {
    /// 延後所有檔案 IO，保留整段暖機與逐步紀錄。
    pub(super) fn save(&self, dir: &Path, o: &Options, live: &Live) -> Result<()> {
        let mut log = BufWriter::new(File::create_new(dir.join("ticks.csv"))?);
        writeln!(
            log,
            "tick,us,cpu_ns,sim_tick,round,step_ns,publish_ns,shots,removed,dirty,rebuilt,nav_pending,latency,moved,blocked,rejected,candidates,updates,rays,changes,near_gap,far_gap,queued,oldest_age,terrain_ns,ai_ns"
        )?;
        for r in &self.rows {
            let (sim, round) = o.position(r.tick);
            let (n, c) = (&r.nav, &r.recon);
            write!(
                log,
                "{},{},{},{sim},{round},{},{},{},{},{},",
                r.tick,
                r.us,
                r.cpu_ns(),
                r.step_ns,
                r.publish_ns,
                r.shots,
                r.removed,
                r.dirty
            )?;
            write!(
                log,
                "{},{},{},{},{},{},",
                n.rebuilt, n.pending, n.latency, n.moved, n.blocked, n.rejected
            )?;
            writeln!(
                log,
                "{},{},{},{},{},{},{},{},{},{}",
                c.candidates,
                c.updates,
                c.rays,
                c.changes,
                c.near_gap,
                c.far_gap,
                r.queued,
                r.oldest_age,
                r.terrain_ns,
                r.step_ns - r.terrain_ns
            )?;
        }
        log.flush()?;
        let mut checks = BufWriter::new(File::create_new(dir.join("checkpoints.csv"))?);
        writeln!(checks, "tick,world,nav,recon")?;
        for (tick, [world, nav, recon]) in &self.checks {
            writeln!(checks, "{tick},{world:016x},{nav:016x},{recon:016x}")?;
        }
        checks.flush()?;
        self.save_worst(dir, o, &live.frames)?;
        let mut audit = BufWriter::new(File::create_new(dir.join("audit.txt"))?);
        writeln!(audit, "audit={}", self.audit)?;
        writeln!(audit, "start_unix_us={}", live.start_unix_us)?;
        writeln!(audit, "start_main_us={}", live.start_main_us)?;
        writeln!(audit, "measured_start_us={}", self.measured_start_us)?;
        writeln!(audit, "reset_us={}", self.reset_us)?;
        writeln!(audit, "missed_frames={}", live.missed_frames)?;
        writeln!(audit, "upload_timestamps={}", live.gpu.upload_timestamps)?;
        writeln!(
            audit,
            "mode={}",
            if o.screen {
                "screen"
            } else if o.probe {
                "test"
            } else {
                "bench"
            }
        )?;
        writeln!(audit, "scheduled_hz={}", o.hz())?;
        writeln!(audit, "warm={}", o.warm())?;
        writeln!(audit, "rounds={}", o.rounds)?;
        writeln!(audit, "seed={}", o.seed)?;
        writeln!(
            audit,
            "population={}",
            o.urban.ok_or("missing urban population")?
        )?;
        writeln!(audit, "workers={}", o.workers)?;
        writeln!(audit, "upload_cap={}", bridge::UPLOAD_CAP)?;
        writeln!(audit, "internal_height={}", o.height)?;
        if let Some(f) = live.frames.first() {
            writeln!(audit, "output_width={}", f.width)?;
            writeln!(audit, "output_height={}", f.height)?;
        }
        audit.flush()?;
        if !self.audit {
            return Err("incomplete urban simulation or failed audit".into());
        }
        Ok(())
    }

    // 一輪各輸出最慢的模擬、提交、GPU 與實際呈現間隔，詳情可按序號回查。
    fn save_worst(&self, dir: &Path, o: &Options, frames: &[Frame]) -> Result<()> {
        let mut out = BufWriter::new(File::create_new(dir.join("worst.csv"))?);
        writeln!(out, "round,metric,ms,tick,sim_tick,frame")?;
        for round in 1..=o.rounds {
            if let Some(row) = self
                .rows
                .iter()
                .filter(|r| o.position(r.tick).1 == round)
                .max_by_key(|r| r.cpu_ns())
            {
                writeln!(
                    out,
                    "{round},cpu,{},{},{},",
                    row.cpu_ns() as f64 / 1e6,
                    row.tick,
                    o.position(row.tick).0
                )?;
            }
            for metric in ["submit", "span", "frame_interval"] {
                let max = frames
                    .iter()
                    .enumerate()
                    .filter(|(i, f)| {
                        o.position(f.tick).1 == round && (*i > 0 || metric != "frame_interval")
                    })
                    .map(|(i, f)| {
                        let ms = match metric {
                            "submit" => f.submit as f64,
                            "span" => f.span as f64,
                            _ => f.us.saturating_sub(frames[i - 1].us) as f64 / 1e3,
                        };
                        (ms, i, f)
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((ms, i, f)) = max {
                    writeln!(
                        out,
                        "{round},{metric},{ms},{},{},{i}",
                        f.tick,
                        o.position(f.tick).0
                    )?;
                }
            }
        }
        out.flush()?;
        Ok(())
    }
}
