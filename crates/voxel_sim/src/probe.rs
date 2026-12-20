//! M0 installation check using synthetic integer batches only.
use rayon::{ThreadPool, ThreadPoolBuildError, ThreadPoolBuilder, prelude::*};

/// Reusable parallel work buffer for smoke tests.
pub struct Probe {
    pool: ThreadPool,
    values: Vec<u64>,
    state: u64,
}
impl Probe {
    /// Creates an isolated pool. Zero requests the system default.
    pub fn new(workers: usize) -> Result<Self, ThreadPoolBuildError> {
        Ok(Self {
            pool: ThreadPoolBuilder::new().num_threads(workers).build()?,
            values: vec![0; 4096],
            state: 11,
        })
    }
    /// Computes indexed batches and merges them in input order.
    pub fn step(&mut self, tick: u64) {
        let previous = self.state;
        self.pool.install(|| {
            self.values
                .par_iter_mut()
                .with_min_len(128)
                .enumerate()
                .for_each(|(i, x)| {
                    *x = (i as u64 ^ previous ^ tick)
                        .wrapping_mul(0x9e3779b97f4a7c15)
                        .rotate_left(17);
                })
        });
        self.state = self
            .values
            .iter()
            .fold(previous, |a, b| a.rotate_left(3).wrapping_add(*b));
    }
    /// Returns the last synthetic state.
    pub fn state(&self) -> u64 {
        self.state
    }
}
#[test]
fn consistent_across_pools() {
    let mut baseline = Probe::new(1).unwrap();
    let expected: Vec<_> = (0..120)
        .map(|t| {
            baseline.step(t);
            baseline.state()
        })
        .collect();
    assert_ne!(expected[0], expected[1]);
    for n in [2, 4, 6, 8, 12] {
        let mut p = Probe::new(n).unwrap();
        for (i, v) in expected.iter().enumerate() {
            p.step(i as u64);
            assert_eq!(p.state(), *v);
        }
    }
}
