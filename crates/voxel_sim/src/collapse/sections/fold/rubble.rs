//! Final impact on a single disjoint lane. The settled material becomes
//! ordinary destructible grid cells, with no bodies to update after contact.
use super::*;
use rustc_hash::FxHashSet;

const LAYERS: u32 = 24;
type CellPos = [u32; 3];
type Chip = (i32, u32, u8);

pub(super) fn settle(
    f: &Fold,
    k: u32,
    grid: &Destructible,
    old: &FxHashSet<CellPos>,
    chips: &[Chip],
    limit: i32,
) -> Vec<Edit> {
    deposit(f, k, chips, limit, |p| {
        if old.contains(&p) {
            AIR
        } else {
            grid.material(p)
        }
    })
}

fn deposit(
    f: &Fold,
    k: u32,
    chips: &[Chip],
    limit: i32,
    material: impl Fn(CellPos) -> u8,
) -> Vec<Edit> {
    let [x, z, w, base, _] = f.site;
    if chips.is_empty() || base == 0 || base + LAYERS > TERRAIN_HEIGHT || k >= w {
        return Vec::new();
    }
    let edge = if f.x_axis { x } else { z };
    let room = if f.positive { SIDE - edge - w } else { edge };
    let count = (w + room.min(limit.max(0) as u32).min(REACH)) as usize;
    // Lane index 0 starts at the intact edge. No debris crosses the limit
    // supplied by the collision sweep, even if a neighbouring lot is empty.
    let pos = |i: usize, y| {
        let u = if f.positive {
            edge + i as u32
        } else {
            edge + w - 1 - i as u32
        };
        if f.x_axis {
            [u, y, z + k]
        } else {
            [x + k, y, u]
        }
    };
    let budget = (w * 16) as usize;
    let mut edits = Vec::with_capacity(chips.len().min(budget));
    let mut levels = vec![0; count];
    for (i, level) in levels.iter_mut().enumerate() {
        if material(pos(i, base - 1)) == AIR || material(pos(i, base)) != AIR {
            *level = u32::MAX;
        }
    }
    // Spread the retention budget over the entire input, so a dense lower
    // storey cannot consume all slots before the upper walls land.
    let retained = chips.len().min(budget);
    for n in 0..retained {
        let (d, height, mat) = chips[n * chips.len() / retained];
        if matches!(mat, AIR | BEDROCK | 74 | 75) {
            continue;
        }
        let mut i = (d + w as i32).clamp(0, count as i32 - 1) as usize;
        if levels[i] == u32::MAX {
            continue;
        }
        // Only roll downhill. Equal slopes use a deterministic lateral bias
        // keyed to the lane and impact, independent of thread scheduling.
        let seed = (n as u32).wrapping_mul(2654435761) ^ k.wrapping_mul(2246822519);
        let right = seed.count_ones().is_multiple_of(2);
        for _ in 0..(3 + height / 8).min(12) {
            let mut next = i;
            let left = i.saturating_sub(1);
            let rightmost = (i + 1).min(count - 1);
            let candidates = if right {
                [rightmost, left]
            } else {
                [left, rightmost]
            };
            for j in candidates {
                if levels[j] < levels[next] {
                    next = j;
                }
            }
            if i == next {
                break;
            }
            i = next;
        }
        if levels[i] >= LAYERS {
            continue;
        }
        let voxel = pos(i, base + levels[i]);
        if material(voxel) != AIR {
            levels[i] = u32::MAX;
            continue;
        }
        edits.push(Edit {
            voxel,
            before: AIR,
            after: mat,
        });
        levels[i] += 1;
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grounded_limited_and_deterministic() {
        let mut f = Fold {
            site: [128, 128, 64, 65, 96],
            low: 65,
            motion: None,
            x_axis: true,
            positive: true,
            row: 0,
            blocked: vec![false; 64],
        };
        for (axis, positive) in [(true, true), (true, false), (false, true), (false, false)] {
            f.x_axis = axis;
            f.positive = positive;
            let a = usize::from(!axis) * 2;
            let terrain = |p: CellPos| {
                if p[a] == 149 || p[1] == 64 && p[a] != 148 {
                    42
                } else {
                    AIR
                }
            };
            let chips: Vec<_> = (0..4096).map(|n| (n * 11 % 74 - 64, 75, 46)).collect();
            let run = || deposit(&f, 9, &chips, 3, terrain);
            let pile = run();
            assert_eq!(
                pile.iter().map(|e| e.voxel).collect::<Vec<_>>(),
                run().iter().map(|e| e.voxel).collect::<Vec<_>>()
            );
            assert!(!pile.is_empty() && pile.len() <= 16 * 64);
            let mut seen = FxHashSet::default();
            for e in pile {
                let p = e.voxel;
                assert!((if positive { 128..195 } else { 125..192 }).contains(&p[a]));
                assert_eq!(p[2 - a], 137);
                assert!((65..89).contains(&p[1]));
                assert_eq!(terrain(p), AIR);
                assert_eq!((e.before, e.after), (AIR, 46));
                let below = [p[0], p[1] - 1, p[2]];
                assert!(terrain(below) != AIR || seen.contains(&below));
                assert!(seen.insert(p));
            }
        }
        assert!(
            deposit(&f, 0, &[(0, 0, 74), (0, 0, 75)], 0, |p| if p[1] < 65 {
                42
            } else {
                AIR
            })
            .is_empty()
        );
    }
}
