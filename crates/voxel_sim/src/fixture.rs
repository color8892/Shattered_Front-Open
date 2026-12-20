//! Small deterministic M0 world. No clocks, I/O, or GPU dependencies.
use rayon::{ThreadPool, ThreadPoolBuildError, ThreadPoolBuilder, prelude::*};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};

/// Dense 16³ bricks with one palette byte per voxel.
pub const BRICK_BYTES: usize = 16 * 16 * 16;
const N: usize = 64;
/// One ordered command for a simulation tick, indexed from one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickCommand {
    /// Sequence number on the replay timeline.
    pub tick: u64,
    /// A single voxel edit, or an idle tick.
    pub edit: Option<(usize, u8)>,
}
fn digest<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut h = FxHasher::default();
    value.hash(&mut h);
    h.finish()
}
/// Seeded reference world used for replay and cache checks.
pub struct World {
    pool: ThreadPool,
    tick: u64,
    seed: u64,
    bytes: Vec<u8>,
    hashes: [u64; N],
    dirty: [bool; N],
    scratch: [u64; N],
}
impl World {
    /// Creates a fixed-size fixture and a reusable worker pool.
    pub fn new(seed: u64, workers: usize) -> Result<Self, ThreadPoolBuildError> {
        let mut data = vec![0; N * BRICK_BYTES];
        for (i, b) in data.iter_mut().enumerate() {
            *b = (i as u64).wrapping_mul(31).wrapping_add(seed) as u8;
        }
        let mut w = Self {
            pool: ThreadPoolBuilder::new().num_threads(workers).build()?,
            tick: 0,
            seed,
            bytes: data,
            hashes: [0; N],
            dirty: [true; N],
            scratch: [0; N],
        };
        w.refresh();
        Ok(w)
    }
    /// Restores initial bytes and cache while retaining the warmed worker pool.
    pub fn reset(&mut self) {
        self.tick = 0;
        for (i, b) in self.bytes.iter_mut().enumerate() {
            *b = (i as u64).wrapping_mul(31).wrapping_add(self.seed) as u8;
        }
        self.dirty.fill(true);
        self.refresh();
    }
    fn refresh(&mut self) {
        let calc = |i: usize| digest(&self.bytes[i * BRICK_BYTES..(i + 1) * BRICK_BYTES]);
        // Single edits cost less than a cross-thread wake-up.
        if self.dirty.iter().filter(|&&x| x).count() < 8 || self.pool.current_num_threads() == 1 {
            for (i, d) in self.dirty.iter_mut().enumerate() {
                if *d {
                    self.hashes[i] = calc(i);
                    *d = false;
                }
            }
            return;
        }
        self.pool.install(|| {
            self.scratch.par_iter_mut().enumerate().for_each(|(i, h)| {
                if self.dirty[i] {
                    *h = calc(i)
                }
            })
        });
        for (i, d) in self.dirty.iter_mut().enumerate() {
            if *d {
                self.hashes[i] = self.scratch[i];
                *d = false;
            }
        }
    }
    /// Advances exactly one tick. Invalid input leaves state untouched.
    pub fn step_fixed_30hz(&mut self, cmd: TickCommand) -> Result<(), &'static str> {
        if self.tick.checked_add(1) != Some(cmd.tick) {
            return Err("tick gap or duplicate");
        }
        if let Some((addr, material)) = cmd.edit {
            let Some(b) = self.bytes.get_mut(addr) else {
                return Err("voxel outside fixture");
            };
            *b = material;
            self.dirty[addr / BRICK_BYTES] = true;
        }
        self.tick = cmd.tick;
        Ok(())
    }
    /// Publishes a digest after updating all dirty bricks in index order.
    pub fn state_hash(&mut self) -> u64 {
        self.refresh();
        digest(&(self.seed, self.tick, self.hashes))
    }
    /// Finds stale clean bricks without changing the normal parallel refresh cadence.
    pub fn stale_brick(&self) -> Option<usize> {
        self.bytes
            .as_chunks::<BRICK_BYTES>()
            .0
            .iter()
            .enumerate()
            .position(|(i, bytes)| !self.dirty[i] && digest(&bytes[..]) != self.hashes[i])
    }
    /// Rebuilds the complete digest without consulting the dirty cache.
    pub fn full_hash(&self) -> u64 {
        let hashes: [u64; N] =
            std::array::from_fn(|i| digest(&self.bytes[i * BRICK_BYTES..(i + 1) * BRICK_BYTES]));
        digest(&(self.seed, self.tick, hashes))
    }
    /// Diagnostic-only injection on the fixture, never on a production world.
    pub fn inject_missed_dirty(&mut self, brick: usize) -> Result<(), &'static str> {
        let bit = self.dirty.get_mut(brick).ok_or("invalid brick")?;
        if !*bit {
            return Err("expected a dirty brick");
        }
        *bit = false;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_out_of_order_and_handles_boundaries() {
        let mut w = World::new(11, 2).unwrap();
        let before = w.state_hash();
        for (tick, addr) in [(0, 0), (2, 0), (1, N * BRICK_BYTES)] {
            assert!(
                w.step_fixed_30hz(TickCommand {
                    tick,
                    edit: Some((addr, 1))
                })
                .is_err()
            );
            assert_eq!(before, w.full_hash());
        }
        for (i, a) in [0, 4095, 4096, N * BRICK_BYTES - 1].into_iter().enumerate() {
            w.step_fixed_30hz(TickCommand {
                tick: i as u64 + 1,
                edit: Some((a, 123)),
            })
            .unwrap();
            assert_eq!(w.state_hash(), w.full_hash());
        }
    }
    #[test]
    fn serial_parallel_and_stale_cache() {
        let mut a = World::new(47, 1).unwrap();
        let mut b = World::new(47, 8).unwrap();
        for tick in 1..=90 {
            let cmd = TickCommand {
                tick,
                edit: Some((tick as usize % N * BRICK_BYTES, tick as u8)),
            };
            a.step_fixed_30hz(cmd).unwrap();
            b.step_fixed_30hz(cmd).unwrap();
            if tick == 60 {
                b.inject_missed_dirty(60).unwrap();
            }
            if tick == 30 {
                assert_eq!(a.state_hash(), b.state_hash());
            }
            if tick == 60 {
                assert_ne!(b.state_hash(), b.full_hash());
                assert_eq!(a.full_hash(), b.full_hash());
            }
        }
    }
}
