//! M0 sight fixture v1. Positions are X/Y/Z cell centres in the existing kilometre maps.
use voxel_sim::{
    damage::{LiveInput, Sandbox},
    recon::Soldier,
};

pub fn pose(units: &mut [Soldier], city: bool, seed: u32, tick: u64) {
    let n = units.len() / 2;
    for (id, s) in units.iter_mut().enumerate() {
        let i = (id % n) as i32;
        let side = id / n;
        let dir = if side == 0 { 1 } else { -1 };
        // Opposing lateral patrols. The row phases change deterministically with the seed.
        let phase = ((tick as i32 + (seed as i32 * 7 + id as i32 * 13) % 24) / 3) % 8;
        let offset = if id.is_multiple_of(4) {
            0
        } else {
            dir * ((phase - 4).abs() - 2)
        };
        let tier = i % 10 >= 5;
        let feet = if city {
            // Exterior groups and one defending group inside the first west wall.
            let x = if side == 1 {
                3414 + i % 10 * 8
            } else if tier {
                2440 - i % 5 * 9
            } else {
                3368 - i % 5 * 9
            };
            [x, 0, 3415 + i / 10 * 7 + offset]
        } else {
            let depth = (if tier { 600 } else { 240 }) + i % 5 * 10;
            [4000 - dir * depth, 0, 3950 + i / 10 * 10 + offset]
        };
        *s = Soldier::new(id as u32, side as u8, feet, [dir, 0]);
        s.shadow = city && side == 1;
        s.camouflaged = (id as u32 + seed).is_multiple_of(7);
        s.engaged = id.is_multiple_of(13);
        s.running = id.is_multiple_of(11);
    }
}

pub fn action(city: bool, seed: u32, tick: u64) -> (LiveInput, &'static str) {
    let z = 3424 + (seed % 6) as i32;
    match (city, (tick - 1) % 300 + 1) {
        (true, 31) => (LiveInput::Fire([3380, 8, z], [3400, 8, z]), "breach"),
        (true, 91) => (
            LiveInput::Fire([3380, 8, z + 38], [3400, 8, z + 38]),
            "second_breach",
        ),
        (true, 241) => (LiveInput::Reset, "reset"),
        _ => (LiveInput::Idle, "idle"),
    }
}

/// Exact empty-space rejection for this two-sided script only. A scan of the
/// pristine scene proves which X slices can contain solids. The run may only
/// remove voxels or restore the original map. Fall back to DDA outside the box.
pub struct Bounds {
    low: [i32; 3],
    high: [i32; 3],
    slab: Option<i32>,
    many: bool,
}

impl Bounds {
    pub fn scan(world: &Sandbox, city: bool) -> Self {
        let (low, high) = if city {
            ([2390, 3, 3410], [3490, 13, 3485])
        } else {
            ([3360, 3, 3940], [4640, 13, 4050])
        };
        let mut slab = None;
        let mut many = false;
        for x in low[0]..=high[0] {
            if (low[1]..=high[1])
                .any(|y| world.reference_hit([x, y, low[2]], [x, y, high[2]])[3] != 0)
            {
                if slab.is_some() {
                    many = true;
                    break;
                }
                slab = Some(x);
            }
        }
        Self {
            low,
            high,
            slab,
            many,
        }
    }

    pub fn clear(&self, world: &Sandbox, a: [i32; 3], b: [i32; 3]) -> bool {
        let full = || world.reference_hit(a, b)[3] == 0;
        if self.many
            || [a, b]
                .iter()
                .any(|p| (0..3).any(|i| p[i] < self.low[i] || p[i] > self.high[i]))
        {
            return full();
        }
        let Some(x) = self.slab else { return true };
        if (a[0] - x).signum() == (b[0] - x).signum() && a[0] != x {
            return true;
        }
        if a[0] == x || b[0] == x {
            return full();
        }
        // Count cell-centre DDA crossings through the near face (inclusive ties)
        // and before the far face (exclusive ties). A diagonal within the slab
        // can visit more cells than its endpoints, so use the original ray.
        let dx = (b[0] - a[0]).abs();
        let centre = 2 * (x - a[0]).abs();
        let at = |side: i32| {
            std::array::from_fn(|i| {
                let delta = b[i] - a[i];
                let count = ((centre + side) * delta.abs() + dx - i32::from(side > 0)) / (2 * dx);
                a[i] + count * delta.signum()
            })
        };
        let entry: [i32; 3] = at(-1);
        let exit: [i32; 3] = at(1);
        if entry[1] != exit[1] && entry[2] != exit[2] {
            return full();
        }
        world.reference_hit(entry, exit)[3] == 0
    }
}

#[test]
fn clipped_slab_matches_unclipped_in_both_directions() {
    for city in [false, true] {
        let mut world = Sandbox::new(29, 1, city).unwrap();
        let bounds = Bounds::scan(&world, city);
        assert_eq!(bounds.slab, city.then_some(3400));
        assert!(!bounds.many);
        for (step, t) in [1, 31, 91, 241].into_iter().enumerate() {
            world
                .step_fixed_30hz(step as u64 + 1, action(city, 29, t).0)
                .unwrap();
            for j in 0..96 {
                let a = if city {
                    [3368 - (j % 4) * 9, 13, 3414 + j * 5 % 65]
                } else {
                    [3780, 13, 3945 + j]
                };
                let b = if city {
                    [
                        3414 + j % 10 * 8,
                        [3, 8, 13][j as usize % 3],
                        3414 + j * 7 % 65,
                    ]
                } else {
                    [4310, 8, 4047 - j]
                };
                for (start, end) in [(a, b), (b, a)] {
                    assert_eq!(
                        bounds.clear(&world, start, end),
                        world.reference_hit(start, end)[3] == 0
                    );
                }
            }
        }
    }
}
