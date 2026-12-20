//! SP-05 standalone two-team short benchmark.
use std::time::Instant;
use voxel_sim::detection::Drill;
fn main() -> Result<(), String> {
    for per_side in [50, 100] {
        let mut baseline = None;
        for workers in [1, 6, 8] {
            let mut d = Drill::new(workers, per_side)?;
            let mut times = [0u128; 36];
            let mut history = [(0usize, 0u64); 36];
            for (i, time) in times.iter_mut().enumerate() {
                let begin = Instant::now();
                d.step(i as u64 + 1);
                *time = begin.elapsed().as_nanos();
                history[i] = d.summary();
            }
            let (confirmed, hash) = history[35];
            if confirmed == 0 || *baseline.get_or_insert(history) != history {
                return Err(format!(
                    "unstable sight result workers={workers} per_side={per_side}"
                ));
            }
            times.sort_unstable();
            println!(
                "workers={workers} per_side={per_side} ticks=36 median_ns={} p95_ns={} max_ns={} confirmed={confirmed} hash={hash:016x}",
                times[17].midpoint(times[18]),
                times[34],
                times[35]
            );
        }
    }
    println!("detection_replays=6 identical=true");
    Ok(())
}
