//! Untimed truth table for this fixture only. All rays are full, unclipped
//! Sandbox DDA. Poses repeat every 24 ticks independently of the 300-tick edits.
use super::{Config, Result, scene};
use std::hash::{DefaultHasher, Hash, Hasher};
use voxel_sim::{damage::Sandbox, recon::Soldier};

const PERIOD: usize = 24;

fn geometry(world: &Sandbox) -> u64 {
    let mut h = DefaultHasher::new();
    world.scene().index().hash(&mut h);
    world.scene().bytes().hash(&mut h);
    h.finish()
}

pub struct Frame {
    units: Vec<Soldier>,
    ids: Vec<u8>,
    masks: Vec<u8>,
    origin: [i32; 2],
    width: usize,
}

impl Frame {
    fn build(world: &Sandbox, units: Vec<Soldier>) -> Result<Self> {
        let n = units.len();
        let range = |i: usize| {
            let values = units.iter().map(|s| s.feet[i]);
            let start = values.clone().min().unwrap_or(0);
            (start, (values.max().unwrap_or(start) - start + 1) as usize)
        };
        let (x, width) = range(0);
        let (z, height) = range(2);
        let mut ids = vec![u8::MAX; width * height];
        for (i, s) in units.iter().enumerate() {
            let slot = &mut ids[(s.feet[2] - z) as usize * width + (s.feet[0] - x) as usize];
            if *slot != u8::MAX || s.feet[1] != 0 {
                return Err("ambiguous oracle position".into());
            }
            *slot = i as u8;
        }
        let mut masks = vec![0u8; n * n];
        world.pool().scope(|scope| {
            for (row, a) in masks.chunks_mut(n).zip(&units) {
                let targets = &units;
                scope.spawn(move |_| {
                    let eye = [a.feet[0], 13, a.feet[2]];
                    for (bits, b) in row.iter_mut().zip(targets) {
                        if a.team == b.team {
                            continue;
                        }
                        for (bit, y) in [13, 8, 3].into_iter().enumerate() {
                            if world.reference_hit(eye, [b.feet[0], y, b.feet[2]])[3] == 0 {
                                *bits |= 1 << bit;
                            }
                        }
                    }
                });
            }
        });
        Ok(Self {
            units,
            ids,
            masks,
            origin: [x, z],
            width,
        })
    }

    fn id(&self, p: [i32; 3]) -> Option<usize> {
        let x = usize::try_from(p[0] - self.origin[0]).ok()?;
        let z = usize::try_from(p[2] - self.origin[1]).ok()?;
        if x >= self.width {
            return None;
        }
        let i = *self.ids.get(z * self.width + x)?;
        (i != u8::MAX).then_some(i as usize)
    }

    pub fn clear(&self, world: &Sandbox, a: [i32; 3], b: [i32; 3]) -> bool {
        if a[1] == 13
            && let (Some(i), Some(j)) = (self.id(a), self.id(b))
            && self.units[i].team != self.units[j].team
            && let Some(bit) = [13, 8, 3].iter().position(|y| *y == b[1])
        {
            return self.masks[i * self.units.len() + j] & (1 << bit) != 0;
        }
        world.reference_hit(a, b)[3] == 0
    }
}

pub struct Oracle {
    layers: Vec<(u64, Vec<Frame>)>,
    pub setup_ticks: u64,
}

impl Oracle {
    pub fn build(world: &mut Sandbox, cfg: &Config) -> Result<Self> {
        let mut layers = Vec::new();
        let mut setup_ticks = 0;
        for phase in [1, 31, 91] {
            if phase != 1 {
                if !cfg.city {
                    break;
                }
                setup_ticks += 1;
                world.step_fixed_30hz(setup_ticks, scene::action(true, cfg.seed, phase).0)?;
            }
            let mut frames = Vec::with_capacity(PERIOD);
            for t in 0..PERIOD {
                let mut units = vec![Soldier::new(0, 0, [0; 3], [1, 0]); cfg.population * 2];
                scene::pose(&mut units, cfg.city, cfg.seed, t as u64);
                frames.push(Frame::build(world, units)?);
            }
            layers.push((geometry(world), frames));
        }
        if cfg.city {
            setup_ticks += 1;
            world.step_fixed_30hz(setup_ticks, scene::action(true, cfg.seed, 241).0)?;
        }
        Ok(Self {
            layers,
            setup_ticks,
        })
    }

    pub fn frame(
        &self,
        world: &Sandbox,
        version: u64,
        tick: u64,
        changed: bool,
        units: &[Soldier],
    ) -> Result<&Frame> {
        let (expected, frames) = &self.layers[version as usize % self.layers.len()];
        let frame = &frames[tick as usize % PERIOD];
        if frame.units.as_slice() != units
            || ((tick == 1 || changed) && geometry(world) != *expected)
        {
            return Err("oracle pose or terrain mismatch".into());
        }
        Ok(frame)
    }
}

#[test]
fn cached_directions_and_all_three_heights_match_dda() {
    let mut world = Sandbox::new(11, 2, true).unwrap();
    world
        .step_fixed_30hz(1, scene::action(true, 11, 31).0)
        .unwrap();
    let mut units = vec![Soldier::new(0, 0, [0; 3], [1, 0]); 20];
    scene::pose(&mut units, true, 11, 1);
    let frame = Frame::build(&world, units.clone()).unwrap();
    for a in &units {
        for b in &units {
            if a.team == b.team {
                continue;
            }
            for h in [3, 8, 13] {
                let p = [a.feet[0], 13, a.feet[2]];
                let q = [b.feet[0], h, b.feet[2]];
                assert_eq!(frame.clear(&world, p, q), world.reference_hit(p, q)[3] == 0);
            }
        }
    }
}
