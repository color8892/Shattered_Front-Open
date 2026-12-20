//! Headless fixed-step C-map correctness and timing runner.
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::PathBuf,
    time::Instant,
};
use voxel_sim::breach::{Bottleneck, TickCommand};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("root")?);
    let mode = args.next().ok_or("seed or --replay")?;
    if mode == "--replay" {
        return replay(root);
    }
    let seed: u32 = mode.parse()?;
    fs::create_dir(&root)?;
    let mut out = BufWriter::new(File::create_new(root.join("ticks.csv"))?);
    writeln!(
        out,
        "people,quota,burst,tick,ns,rebuilt,pending,latency,moved,blocked,rejected,signature"
    )?;
    for people in [100, 50] {
        for quota in [2, 4] {
            for burst in [false, true] {
                let mut s = Bottleneck::new(seed, people, 6, quota, burst)?;
                let mut rows = Vec::with_capacity(5400);
                for tick in 1..=900 {
                    s.step_fixed_30hz(TickCommand { tick })?;
                }
                s.reset();
                for tick in 1..=5400 {
                    let start = Instant::now();
                    let r = s.step_fixed_30hz(TickCommand { tick })?;
                    let ns = start.elapsed().as_nanos();

                    let phase = (tick - 1) % 300 / 60;
                    let age = (tick - 1) % 60 + 1;
                    let budget = if burst { 8 / quota } else { 1 };
                    if r.rebuilt > quota
                        || r.pending
                            != if burst {
                                8usize.saturating_sub(quota * age as usize)
                            } else {
                                0
                            }
                        || s.cover(99, 25).ok_or("cover")?.0 != if phase < 2 { 0 } else { 24 }
                        || s.cover(99, 75).ok_or("cover")?.0 != if phase == 3 { 24 } else { 0 }
                    {
                        return Err("queue or cover".into());
                    }
                    if age as usize == budget {
                        let [a, b, c, d] = s.distances().ok_or("pending")?;
                        if r.latency as usize != budget
                            || [a, b] != [c, d]
                            || !match phase {
                                0 => a == 181 && b > 181 && b < u16::MAX,
                                1 => a == 181 && b == 181,
                                3 => a == u16::MAX && b == u16::MAX,
                                _ => a > 181 && b > 181 && a < u16::MAX && b < u16::MAX,
                            }
                        {
                            return Err("route mismatch".into());
                        }
                    }
                    if phase == 3 && age as usize >= budget && r.blocked != 2 * (people + 2) {
                        return Err("missing blocked units".into());
                    }
                    rows.push((tick, ns, r));
                }
                for (t, ns, r) in rows {
                    writeln!(
                        out,
                        "{people},{quota},{burst},{t},{ns},{},{},{},{},{},{},{}",
                        r.rebuilt,
                        r.pending,
                        r.latency,
                        r.moved,
                        r.blocked,
                        r.rejected,
                        r.signature
                    )?;
                }
            }
        }
    }
    out.flush()?;
    Ok(())
}

fn replay(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = Bottleneck::demonstration()?;
    let mut file = BufWriter::new(File::create_new(path)?);
    let (head, tail) = include_str!("breach/replay.html")
        .split_once("/*TRACE*/")
        .ok_or("template")?;
    file.write_all(head.as_bytes())?;
    for tick in 0..=300 {
        let report = if tick == 0 {
            Default::default()
        } else {
            sim.step_fixed_30hz(TickCommand { tick })?
        };
        let mut blocked = Vec::new();
        if tick == 0 || (tick - 1) % 60 == 0 {
            for z in 0..100 {
                for x in [49, 50, 99, 100, 149, 150] {
                    if sim.cover(x, z).ok_or("bounds")?.0 > 0 {
                        blocked.push(z * 200 + x);
                    }
                }
            }
        }
        let actors: Vec<_> = sim
            .positions()
            .map(|(f, x, z)| f * 20000 + z * 200 + x)
            .collect();
        writeln!(
            file,
            "[{},{},{},{blocked:?},{actors:?}],",
            report.pending, report.blocked, report.moved
        )?;
    }
    file.write_all(tail.as_bytes())?;
    file.flush()?;
    Ok(())
}
