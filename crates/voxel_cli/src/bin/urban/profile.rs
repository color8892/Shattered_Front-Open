//! External profiling only. Worker slots are independent cache lines.
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Instant,
};
use voxel_sim::telemetry::{Recorder, Stage};

#[derive(Default)]
#[repr(align(128))]
struct Slot {
    count: AtomicU64,
    pairs: AtomicU64,
    active: AtomicU64,
    last: AtomicU64,
}

pub(crate) struct Profile {
    epoch: Instant,
    stages: [AtomicU64; 5],
    workers: Vec<Slot>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Costs {
    pub dispatch: u64,
    pub merge: u64,
    pub wait: u64,
}

impl Profile {
    pub fn new(n: usize) -> Self {
        Self {
            epoch: Instant::now(),
            stages: Default::default(),
            workers: (0..n).map(|_| Slot::default()).collect(),
        }
    }
    pub fn now(&self) -> u64 {
        self.epoch.elapsed().as_nanos() as u64
    }
    pub fn at(&self, s: Stage) -> u64 {
        self.stages[s as usize].load(Relaxed)
    }
    pub fn costs(&self) -> Costs {
        let end = self.at(Stage::Joined);
        let last = self
            .workers
            .iter()
            .map(|w| w.last.load(Relaxed))
            .max()
            .unwrap_or(end);
        Costs {
            dispatch: end - self.at(Stage::Dispatch),
            merge: self.at(Stage::Observed) - end,
            wait: end.saturating_sub(last),
        }
    }
    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let mut out = BufWriter::new(File::create_new(root.join("workers.csv"))?);
        writeln!(out, "worker,batches,pairs,active_ns")?;
        for (j, s) in self.workers.iter().enumerate() {
            writeln!(
                out,
                "{j},{},{},{}",
                s.count.load(Relaxed),
                s.pairs.load(Relaxed),
                s.active.load(Relaxed)
            )?;
        }
        out.flush()
    }
}
impl Recorder for Profile {
    type Mark = u64;
    fn boundary(&self, s: Stage) {
        self.stages[s as usize].store(self.now(), Relaxed);
    }
    fn begin(&self) -> u64 {
        self.now()
    }
    fn done(&self, start: u64, worker: usize, count: usize) {
        let end = self.now();
        let s = &self.workers[worker];
        s.last.store(end, Relaxed);
        s.active.fetch_add(end - start, Relaxed);
        s.count.fetch_add(1, Relaxed);
        s.pairs.fetch_add(count as u64, Relaxed);
    }
}
