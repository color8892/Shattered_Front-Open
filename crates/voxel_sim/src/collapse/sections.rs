//! Progressive failure follows a damaged tower pier, one storey per tick.
use super::*;
use std::collections::BTreeSet;

mod fold;
mod paris;
use fold::Fold;
const FLOOR: u32 = 32;
const SLAB: u8 = 46;
const PANEL: usize = 14 * 14;
type Pier = [u32; 4]; // minimum x, minimum z, storey bottom, slab y

#[derive(Default)]
pub(super) struct Sections {
    paris: Option<paris::Supports>,
    fold: Option<Fold>,
    footprints: Vec<[u32; 4]>,
    // Lowest already-detached storey per site, including aborted waves.
    detached: BTreeMap<[u32; 2], u32>,
    towers: Vec<[u32; 5]>,
    // Output for this tick only. Roster injuries enter the battle hash.
    pub(super) spans: Vec<[u32; 4]>,
    pending: BTreeSet<Pier>,
    broken: BTreeSet<Pier>,
    landing: BTreeMap<Pier, Box<[u32; PANEL]>>,
}

impl Sections {
    pub(super) fn new(map: &Map) -> Self {
        Self {
            paris: map.is_paris().then(paris::Supports::default),
            footprints: map
                .sites()
                .map(|([x, _, z], [w, _, d])| [x, z, w, d])
                .collect(),
            towers: map.floor_towers().collect(),
            ..Self::default()
        }
    }
    pub(super) fn active(&self) -> bool {
        self.fold.is_some()
            || !self.pending.is_empty()
            || self.paris.as_ref().is_some_and(paris::Supports::active)
    }

    pub(super) fn hash_into(&self, h: &mut impl Hasher) {
        if let Some(p) = &self.paris {
            p.hash(h);
        }
        if !self.detached.is_empty() {
            (&self.detached, &self.fold).hash(h);
        }
        // Legacy maps have no additional mutable state.
        if !self.pending.is_empty() || !self.broken.is_empty() {
            (&self.pending, &self.broken, &self.landing).hash(h);
        }
    }

    pub(super) fn impact(&mut self, edits: &[Edit]) {
        if let Some(p) = &mut self.paris {
            p.impact(edits);
        }
        for &[x, z, w, base, h] in &self.towers {
            let corner = |a: u32| [8, w - 12].into_iter().find(|&k| (k..k + 4).contains(&a));
            for e in edits {
                let [i, y, j] = e.voxel;
                if e.after != AIR || i < x || j < z || !(base..base + h).contains(&y) {
                    continue;
                }
                let (Some(dx), Some(dz)) = (corner(i - x), corner(j - z)) else {
                    continue;
                };
                let low = base + (y - base) / FLOOR * FLOOR;
                let top = (low + FLOOR).min(base + h) - 1;
                let pier = [x + dx, z + dz, low, top];
                if y < top
                    && !self.broken.contains(&pier)
                    && self.detached.get(&[x, z]).is_none_or(|&limit| low < limit)
                {
                    self.pending.insert(pier);
                }
            }
        }
    }

    // Advance one storey along one load path per tick. The landing heights
    // carried by an upward wave avoid tracing every column to ground again.
    pub(super) fn step(
        &mut self,
        grid: &mut Destructible,
        pool: &ThreadPool,
        report: &mut Report,
        mut removed: impl FnMut([u32; 3]),
    ) -> Result<(), &'static str> {
        self.spans.clear();
        if let Some(p) = &mut self.paris
            && p.active()
        {
            return p.step(grid, pool, report, &mut self.spans, removed);
        }
        if let Some(fold) = self.fold.as_mut() {
            if fold.step(
                grid,
                pool,
                &self.footprints,
                report,
                &mut self.spans,
                &mut removed,
            )? {
                self.fold = None;
            }
            return Ok(());
        }
        // Compare cuts on the same storey before propagating them upwards.
        let Some(pier @ [x, z, low, top]) = self.pending.iter().min_by_key(|p| p[2]).copied()
        else {
            return Ok(());
        };
        self.pending.remove(&pier);
        let prior = self.landing.remove(&pier);
        if prior.is_none()
            && !(low..top)
                .any(|y| (x..x + 4).all(|a| (z..z + 4).all(|b| grid.material([a, y, b]) == AIR)))
        {
            return Ok(());
        }
        if let Some(mut fold) = Fold::from_cut(&self.towers, &self.broken, pier) {
            if !fold.unstable(grid, pool) {
                self.broken.insert(pier);
                return Ok(());
            }
            let [a, b, w, _, _] = fold.site;
            self.detached.insert([a, b], low);
            let keep =
                |p: &Pier| p[2] < low || !(a..a + w).contains(&p[0]) || !(b..b + w).contains(&p[1]);
            self.pending.retain(keep);
            self.landing.retain(|p, _| keep(p));
            self.broken.insert(pier);
            self.fold = Some(fold);
            return Ok(());
        }
        let mut landing = prior.unwrap_or_else(|| Box::new([low; PANEL]));
        // Eight disjoint strips read the same snapshot. Indexed collect
        // preserves the raster order even with a smaller worker pool.
        let strips: Vec<_> = pool.install(|| {
            landing
                .par_chunks_mut(PANEL.div_ceil(8))
                .enumerate()
                .map(|(strip, heights)| {
                    let mut edits = Vec::with_capacity(heights.len() * 2);
                    for (offset, dest) in heights.iter_mut().enumerate() {
                        let k = (strip * PANEL.div_ceil(8) + offset) as u32;
                        let a = x - 5 + k / 14;
                        let b = z - 5 + k % 14;
                        let core = (x..x + 4).contains(&a) && (z..z + 4).contains(&b);
                        // Compact bottom up. Any in-storey destination already
                        // vacated by an earlier move is air at commit time.
                        for y in low..=top {
                            let p = [a, y, b];
                            let m = grid.material(p);
                            if m == AIR {
                                continue;
                            }
                            let mobile = if y == top { m == SLAB } else { core && m == 42 };
                            // A different system may have placed rubble in
                            // last tick's landing slot. Keep this column in
                            // its own storey instead of overwriting a solid.
                            if mobile && *dest < low && grid.material([a, *dest, b]) != AIR {
                                *dest = low;
                            }
                            if mobile && *dest < y {
                                edits.push(Edit {
                                    voxel: p,
                                    before: m,
                                    after: AIR,
                                });
                                edits.push(Edit {
                                    voxel: [a, *dest, b],
                                    before: AIR,
                                    after: m,
                                });
                                *dest += 1;
                            } else {
                                // Preserve stairs, furnishings and foreign materials.
                                *dest = y + 1;
                            }
                        }
                    }
                    edits
                })
                .collect()
        });
        let changes: Vec<_> = strips.into_iter().flatten().collect();
        match grid.debris(&changes) {
            Ok(()) => {
                self.broken.insert(pier);
                // A totally vaporised panel still disconnects its successor.
                if let Some(next) = self.above(pier)
                    && !self.broken.contains(&next)
                {
                    self.pending.insert(next);
                    self.landing.insert(next, landing);
                }
                if !changes.is_empty() {
                    report.fallen = true;
                    report.fragments += changes.len() / 2;
                    report.chip([x, top, z]);
                    for pair in changes.as_chunks::<2>().0 {
                        let [a, y, b] = pair[0].voxel;
                        if y == top {
                            self.spans.push([a, b, pair[1].voxel[1], y]);
                        }
                        removed(pair[0].voxel);
                    }
                }
            }
            // Rollback is atomic. Do not start an upward wave on a failed
            // commit or keep retrying against a saturated page pool.
            Err(store::NO_SLOTS) => report.exhausted = true,
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn above(&self, [x, z, _, top]: Pier) -> Option<Pier> {
        self.towers.iter().find_map(|&[i, j, w, base, h]| {
            ((i..i + w).contains(&x)
                && (j..j + w).contains(&z)
                && top + 1 < base + h
                && self
                    .detached
                    .get(&[i, j])
                    .is_none_or(|&limit| top + 1 < limit))
            .then_some([x, z, top + 1, (top + FLOOR).min(base + h - 1)])
        })
    }
}

#[test]
fn severed_pier_drops_one_panel_each_tick_in_worker_independent_order() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = crate::vox_loader::load_set(&path, &[]).unwrap();
    let mut map = Map::new(&assets, 8).unwrap();
    map.place_floors(128, 128, 80, 3).unwrap();
    let single = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let run = |pool: &ThreadPool| {
        let mut d = District::new(&map, 60, false);
        let image = crate::map::bricks::BrickMap::build_near(&map, [160, 160], 96).unwrap();
        let mut grid = Destructible::new(image, 64).unwrap();
        let [x, z, _, base, _] = map.floor_towers().next().unwrap();
        let cut: Vec<_> = (x + 8..x + 12)
            .flat_map(|i| {
                (z + 8..z + 12).map(move |j| Edit {
                    voxel: [i, base + 12, j],
                    before: 42,
                    after: AIR,
                })
            })
            .collect();
        let p = [x + 6, base + 31, z + 6];
        assert_eq!(grid.material(p), SLAB);
        let mut culled = Vec::new();
        for part in [&cut[..15], &cut[15..]] {
            grid.apply(part).unwrap();
            d.impact(part, [0.; 3], [0.; 3]);
            assert!(d.active());
            d.step(&mut grid, &assets.material_palette, pool, |p| {
                culled.push(p)
            })
            .unwrap();
            if part.len() == 15 {
                assert_eq!(grid.material(p), SLAB);
                assert!(culled.is_empty());
            }
        }
        assert!(culled.contains(&p));
        assert!(culled.len() <= PANEL + 16 * 31);
        assert_eq!(grid.material(p), AIR);
        assert_eq!(grid.material([x + 6, base, z + 6]), SLAB);
        assert_eq!(grid.material([x + 6, base + 63, z + 6]), SLAB);
        assert_eq!(grid.material([x + 70, base + 31, z + 70]), SLAB);
        assert!(d.slab_spans().contains(&[x + 6, z + 6, base, base + 31]));
        let blocked = [x + 5, base + 1, z + 5];
        grid.debris(&[Edit {
            voxel: blocked,
            before: AIR,
            after: 42,
        }])
        .unwrap();
        let mut hashes = vec![(d.state_hash(), grid.state_hash())];
        for level in 1..=2 {
            let n = culled.len();
            let ceiling = [x + 6, base + 31 + FLOOR * level, z + 6];
            assert_eq!(grid.material(ceiling), SLAB);
            // Reporting the original hit twice must not restart the wave.
            d.impact(&cut, [0.; 3], [0.; 3]);
            d.step(&mut grid, &assets.material_palette, pool, |p| {
                culled.push(p)
            })
            .unwrap();
            assert!(culled[n..].contains(&ceiling));
            assert!(culled.len() - n <= PANEL + 16 * 31);
            assert_eq!(grid.material(ceiling), AIR);
            assert_eq!(grid.material([x + 6, base + level, z + 6]), SLAB);
            assert_eq!(grid.material([x + 70, ceiling[1], z + 70]), SLAB);
            assert_eq!(grid.material(blocked), 42);
            assert!(d.slab_spans().iter().all(|span| span[3] == ceiling[1]));
            hashes.push((d.state_hash(), grid.state_hash()));
        }
        // Exactly one missing pier cell per column leaves a one-cell gap above.
        assert_eq!(grid.material([x + 8, base + 94, z + 8]), SLAB);
        assert_eq!(grid.material([x + 8, base + 95, z + 8]), AIR);
        assert!(!d.sections.active());
        assert_eq!(d.report.fragments, culled.len());
        d.step(&mut grid, &assets.material_palette, pool, |_| {
            panic!("stationary slab")
        })
        .unwrap();
        assert!(d.slab_spans().is_empty());
        (hashes, culled)
    };
    assert_eq!(run(&single), run(map.pool()));
}

#[test]
fn service_cap_and_512m_roof_stop_the_wave() {
    let mut s = Sections::default();
    s.towers.push([128, 128, 80, 65, 4096]);
    s.towers.push([512, 512, 80, 65, 33]);
    assert_eq!(
        s.above([136, 136, 4097, 4128]),
        Some([136, 136, 4129, 4160])
    );
    assert_eq!(s.above([136, 136, 4129, 4160]), None);
    assert_eq!(s.above([520, 520, 65, 96]), Some([520, 520, 97, 97]));
    assert_eq!(s.above([520, 520, 97, 97]), None);
}
