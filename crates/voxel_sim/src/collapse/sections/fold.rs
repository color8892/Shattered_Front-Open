//! Resolve bounded whole-building failures from the live load paths.
//! Large or partial upper sections retain the bounded strip fallback.
mod motion;
mod rubble;
mod support;
use super::*;
use crate::map::{BEDROCK, TERRAIN_HEIGHT};

// Bound both the per-tick read set and the length of a fragment field.
const READS: u32 = 32768;
const REACH: u32 = 256;

#[derive(Hash)]
pub(super) struct Fold {
    pub(super) site: [u32; 5],
    low: u32,
    motion: Option<motion::Motion>,
    // Along X if true; otherwise along Z.
    x_axis: bool,
    positive: bool,
    row: u32,
    // A wall or another reserved site clips the run, including air pockets behind it.
    blocked: Vec<bool>,
}

struct Strip {
    blocked: bool,
    edits: Vec<Edit>,
    spans: Vec<[u32; 4]>,
}

impl Fold {
    pub(super) fn from_cut(
        sites: &[[u32; 5]],
        broken: &BTreeSet<Pier>,
        [a, b, y, top]: Pier,
    ) -> Option<Self> {
        let site @ [x, z, w, _, _] = sites
            .iter()
            .copied()
            .find(|&[x, z, w, _, _]| (x..x + w).contains(&a) && (z..z + w).contains(&b))?;
        let opposite = |i: u32, start: u32| {
            if i == start + 8 {
                start + w - 12
            } else {
                start + 8
            }
        };
        let x_axis = broken.contains(&[a, opposite(b, z), y, top]);
        if !x_axis && !broken.contains(&[opposite(a, x), b, y, top]) {
            return None;
        }
        let positive = if x_axis { a > x + 8 } else { b > z + 8 };
        Some(Self {
            site,
            low: y,
            // Only whole, bounded structures whose entire swept volume
            // fits in the terrain slab qualify for intermediate poses.
            motion: (y == site[3]
                && w * w * site[4] <= 450_000
                && y + w + site[4] + 2 < TERRAIN_HEIGHT)
                .then(motion::Motion::default),
            x_axis,
            positive,
            row: 0,
            blocked: vec![false; w as usize],
        })
    }

    pub(super) fn unstable(&mut self, grid: &Destructible, pool: &ThreadPool) -> bool {
        if self.motion.is_some() {
            let reaction = support::analyse(self, grid, pool);
            if reaction.stable {
                return false;
            }
            self.motion = Some(motion::Motion::new(reaction));
        }
        true
    }

    fn strip(&self, k: u32, grid: &Destructible, sites: &[[u32; 4]]) -> Strip {
        let [x, z, w, base, _] = self.site;
        let axis = if self.x_axis { x } else { z };
        let edge = if self.positive { axis + w - 1 } else { axis };
        let pos = |u, y| {
            if self.x_axis {
                [u, y, z + k]
            } else {
                [x + k, y, u]
            }
        };
        let mut out = Strip {
            blocked: self.blocked[k as usize],
            edits: Vec::new(),
            spans: Vec::new(),
        };
        for t in self.row..self.end() {
            let dst = if self.positive {
                edge + t + 1
            } else {
                edge.wrapping_sub(t + 1)
            };
            let [dx, _, dz] = pos(dst, base);
            // Never allocate a sparse high column outside the original site.
            if !out.blocked {
                out.blocked = t >= REACH
                    || dst >= SIDE
                    || base + w > TERRAIN_HEIGHT
                    || sites
                        .iter()
                        .any(|&[i, j, s, d]| (i..i + s).contains(&dx) && (j..j + d).contains(&dz))
                    || (0..w).any(|r| grid.material(pos(dst, base + r)) != AIR);
            }
            let y = self.low + t;
            for r in 0..w {
                let src = if self.positive { edge - r } else { edge + r };
                let p = pos(src, y);
                let m = grid.material(p);
                if matches!(m, AIR | BEDROCK) {
                    continue;
                }
                out.edits.push(Edit {
                    voxel: p,
                    before: m,
                    after: AIR,
                });
                if !out.blocked {
                    out.edits.push(Edit {
                        voxel: pos(dst, base + r),
                        before: AIR,
                        after: m,
                    });
                    // One contact per landing column suffices for the roster.
                    if r == 0 {
                        out.spans.push([dx, dz, base, y]);
                    }
                }
            }
        }
        out
    }
    fn end(&self) -> u32 {
        let [_, _, w, base, h] = self.site;
        (self.row + READS / (w * w)).min(base + h - self.low)
    }

    pub(super) fn step(
        &mut self,
        grid: &mut Destructible,
        pool: &ThreadPool,
        sites: &[[u32; 4]],
        report: &mut Report,
        spans: &mut Vec<[u32; 4]>,
        removed: &mut impl FnMut([u32; 3]),
    ) -> Result<bool, &'static str> {
        if self.motion.is_some() {
            return self.animate_fold(grid, pool, sites, report, spans, removed);
        }
        let [x, z, w, base, h] = self.site;
        let strips: Vec<_> = pool.install(|| {
            (0..w)
                .into_par_iter()
                .with_min_len(w as usize / 8)
                .map(|k| self.strip(k, grid, sites))
                .collect()
        });
        let mut edits = Vec::new();
        for strip in &strips {
            edits.extend_from_slice(&strip.edits);
        }
        match grid.debris(&edits) {
            Ok(()) => (),
            Err(store::NO_SLOTS) => {
                report.exhausted = true;
                return Ok(true);
            }
            Err(e) => return Err(e),
        }
        for (i, s) in strips.into_iter().enumerate() {
            self.blocked[i] = s.blocked;
            spans.extend(s.spans);
        }
        report.tilted = true;
        report.fallen = true;
        let mut gone = 0;
        for e in &edits {
            if e.after == AIR {
                removed(e.voxel);
                gone += 1;
            }
        }
        report.fragments += gone;
        report.crushed += 2 * gone - edits.len();
        if gone != 0 {
            report.chip([x + w / 2, self.low + self.row, z + w / 2]);
        }
        self.row = self.end();
        Ok(self.low + self.row >= base + h)
    }
}

#[test]
fn cut_edge_turns_all_storeys_and_respects_neighbours() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = crate::vox_loader::load_set(&path, &[]).unwrap();
    let mut map = Map::new(&assets, 8).unwrap();
    map.place_floors(128, 128, 64, 3).unwrap();
    map.place_floors(160, 224, 64, 2).unwrap();
    let single = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let play = |pool: &ThreadPool, animate: bool| {
        let mut d = District::new(&map, 60, false);
        let image = crate::map::bricks::BrickMap::build_near(&map, [180, 210], 144).unwrap();
        let mut grid = Destructible::new(image, 1024).unwrap();
        let [_, _, _, base, _] = map.floor_towers().next().unwrap();
        let mut cut = Vec::new();
        for a in [136, 180] {
            for i in a..a + 4 {
                for j in 180..184 {
                    cut.push(Edit {
                        voxel: [i, base + 12, j],
                        before: 42,
                        after: AIR,
                    });
                }
            }
        }
        let neighbour = grid.material([160, base, 224]);
        assert_ne!(neighbour, AIR);
        assert_eq!(grid.material([169, base, 255]), AIR);
        let roof = grid.material([135, base + 95, 191]);
        assert_ne!(roof, AIR);
        grid.apply(&cut).unwrap();
        d.impact(&cut, [0.; 3], [0.; 3]);
        let mut log = Vec::new();
        let mut positions = Vec::new();
        let mut shot = None;
        let mut impact = false;
        for tick in 0..78 {
            if !animate && let Some(fold) = d.sections.fold.as_mut() {
                fold.motion = None;
            }
            if !d.sections.active() {
                break;
            }
            grid.begin_tick();
            let mut count = 0;
            d.step(&mut grid, &assets.material_palette, pool, |_| count += 1)
                .unwrap();
            assert!(count <= if animate { 64 * 64 * 96 } else { READS });
            if animate {
                impact |= d.report.cloud.is_some();
                if count > 0
                    && let Some(m) = d.sections.fold.as_ref().and_then(|f| f.motion.as_ref())
                    && let Some((voxel, before)) = motion::probe(m)
                {
                    assert_eq!(grid.material(voxel), before);
                    positions.push(voxel);
                    if let Some(n) = shot {
                        assert!(motion::live(m) < n);
                    } else if tick >= 19 {
                        shot = Some(motion::live(m));
                        grid.apply(&[Edit {
                            voxel,
                            before,
                            after: AIR,
                        }])
                        .unwrap();
                    }
                }
            }
            log.push((d.state_hash(), grid.state_hash(), count));
        }
        if animate {
            positions.dedup();
            assert!(positions.len() >= 3 && shot.is_some() && impact);
            assert!(positions.iter().any(|p| p[1] < positions[0][1]));
            assert!((128..224).any(|p| grid.material([135, base, p]) != AIR));
            assert!((128..224).all(|p| grid.material([135, base + 25, p]) == AIR));
        }
        assert!(!d.sections.active());
        if animate {
            let frozen = grid.state_hash();
            for _ in 0..30 {
                grid.begin_tick();
                d.step(&mut grid, &assets.material_palette, pool, |_| {})
                    .unwrap();
            }
            assert!(d.report.cloud.is_none());
            assert_eq!(grid.state_hash(), frozen);
        }
        assert!(
            d.report.tilted && d.report.fallen && d.report.crushed > 0 && !d.report.exhausted,
            "animated={animate} {:?}",
            d.report
        );
        assert_eq!(grid.material([135, base + 95, 191]), AIR);
        if !animate {
            assert_eq!(grid.material([135, base, 287]), roof);
        }
        assert_eq!(grid.material([160, base, 224]), neighbour);
        assert_eq!(grid.material([169, base, 255]), AIR);
        d.impact(&cut, [0.; 3], [0.; 3]);
        assert!(!d.sections.active());
        log
    };
    for animate in [false, true] {
        assert_eq!(play(&single, animate), play(map.pool(), animate));
    }
}

#[test]
fn diagonal_loss_is_not_a_hinge() {
    let sites = [[100, 200, 64, 65, 4096]];
    let broken = BTreeSet::from([[108, 208, 65, 96]]);
    assert!(Fold::from_cut(&sites, &broken, [152, 252, 65, 96]).is_none());
    let fold = Fold::from_cut(&sites, &broken, [108, 252, 65, 96]).unwrap();
    assert!(fold.x_axis && !fold.positive);
    assert_eq!(fold.end(), 8);
}
