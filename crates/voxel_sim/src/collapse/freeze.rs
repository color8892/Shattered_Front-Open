//! The raster remains the authoritative collision/visibility representation while idle.
//! Stable IDs and ordered pending sets keep wake order independent of edit order.
use super::*;
use std::collections::BTreeSet;
type Point = [u32; 3];
fn page(p: Point) -> Point {
    p.map(|v| v / 16)
}

#[derive(Default, Hash)]
pub(super) struct Archive {
    next: u64,
    entries: BTreeMap<u64, (usize, Vec<Cell>)>,
    pages: BTreeMap<Point, BTreeSet<u64>>,
    pending: BTreeSet<u64>,
}

impl Archive {
    pub(super) fn active(&self) -> bool {
        !self.pending.is_empty()
    }

    fn save(&mut self, site: usize, cells: Vec<Cell>, report: &mut Report) {
        if cells.is_empty() {
            return;
        }
        let id = self.next;
        self.next += 1;
        for &(p, _) in &cells {
            self.pages.entry(page(p)).or_default().insert(id);
        }
        self.entries.insert(id, (site, cells));
        report.freezes += 1;
        report.frozen += 1;
    }

    // A cut in the page directly below a shape must also wake it at a page seam.
    pub(super) fn disturb(&mut self, p: Point) {
        for key in [page(p), page([p[0], p[1] + 1, p[2]])] {
            if let Some(ids) = self.pages.get(&key) {
                self.pending.extend(ids);
            }
        }
    }

    pub(super) fn thaw(
        &mut self,
        sites: &mut BTreeMap<usize, Site>,
        grid: &impl Grid,
        pool: &ThreadPool,
        report: &mut Report,
    ) -> Result<(), &'static str> {
        for id in std::mem::take(&mut self.pending) {
            let (index, mut cells) = self.entries.remove(&id).ok_or("missing frozen piece")?;
            let site = sites.get_mut(&index).ok_or("missing debris site")?;
            for &(p, _) in &cells {
                let k = page(p);
                if let Some(set) = self.pages.get_mut(&k) {
                    set.remove(&id);
                    if set.is_empty() {
                        self.pages.remove(&k);
                    }
                }
            }
            report.frozen -= 1;
            // A blast may have removed cells or scorched the surviving rim.
            cells.retain_mut(|(p, v)| {
                *v = grid.material(*p);
                *v > 1
            });
            if cells.is_empty() {
                report.retired += 1;
                continue;
            }
            if site.bodies.is_empty() {
                // Re-evaluate the old foundation under this footprint after a crater.
                // The static building mesh will be refit by analyse before the next step.
                let mut floor = 1;
                for &([x, y, z], _) in &cells {
                    let mut h = site.base.min(y);
                    while h > floor && grid.material([x, h - 1, z]) == AIR {
                        h -= 1;
                    }
                    floor = floor.max(h);
                    if floor == site.base {
                        break;
                    }
                }
                site.world = World::new(floor as f32);
                site.fixed = None;
                site.refresh = true;
            }
            let body = site.world.insert(pool, &cells, Kind::Dynamic)?;
            site.drawn.extend_from_slice(&cells);
            site.drawn.sort_unstable();
            site.bodies.push(Body { id: body, cells });
            report.wakes += 1;
        }
        Ok(())
    }

    pub(super) fn park(
        &mut self,
        index: usize,
        site: &mut Site,
        report: &mut Report,
    ) -> Result<(), &'static str> {
        if site.bodies.is_empty()
            || !site
                .bodies
                .iter()
                .all(|b| site.world.pose(b.id).is_some_and(|p| p.sleeping))
        {
            return Ok(());
        }
        // Freeze at a common resting contact island; retain only cells actually published.
        let mut visible: BTreeMap<_, _> = std::mem::take(&mut site.drawn).into_iter().collect();
        for body in site.bodies.drain(..) {
            let pose = site.world.pose(body.id).ok_or("missing sleeping pose")?;
            let mut cells: Vec<_> = body
                .cells
                .iter()
                .filter_map(|c| {
                    let (p, _) = project(pose, c)?;
                    visible.remove(&p).map(|v| (p, v))
                })
                .collect();
            cells.sort_unstable();
            self.save(index, cells, report);
            site.world.remove(body.id);
        }
        Ok(())
    }
}

/// Drop a slab across a page seam, let it sleep, remove its footing and a corner,
/// then check that it falls into the crater without restoring the missing corner.
pub fn verify_freeze(pool: &ThreadPool) -> Result<u64, &'static str> {
    struct Floor(BTreeMap<Point, u8>);
    impl Grid for Floor {
        fn material(&self, p: Point) -> u8 {
            if p[1] < 48 {
                46
            } else {
                self.0.get(&p).copied().unwrap_or(AIR)
            }
        }
    }
    let building = Building {
        x: 128,
        y: 64,
        z: 128,
        width: 8,
        depth: 8,
        rotation: 0,
    };
    let mut site = Site::new(building, 32);
    let cells: Vec<Cell> = (124..132)
        .flat_map(|x| (124..132).map(move |z| ([x, 68, z], 46)))
        .collect();
    let id = site.world.insert(pool, &cells, Kind::Dynamic)?;
    site.bodies.push(Body { id, cells });
    let mut archive = Archive::default();
    let mut report = Report::default();
    for _ in 0..180 {
        site.drawn = site.animate(pool, &mut report)?;
        archive.park(0, &mut site, &mut report)?;
        if site.bodies.is_empty() {
            break;
        }
    }
    if report.frozen != 1 || !site.drawn.is_empty() {
        return Err("did not freeze resting slab");
    }
    let mut grid = Floor(archive.entries[&0].1.iter().copied().collect());
    let cut = *grid.0.keys().next().ok_or("missing frozen cells")?;
    grid.0.remove(&cut);
    let survivor = *grid.0.keys().last().ok_or("missing survivor")?;
    let remote = [560, 64, 560];
    grid.0.insert(remote, 46);
    archive.save(0, vec![(remote, 46)], &mut report);
    archive.disturb([800, 64, 800]);
    if archive.active() {
        return Err("remote impact woke slab");
    }
    archive.disturb([survivor[0], survivor[1] - 1, survivor[2]]);
    if !archive.active() {
        return Err("support impact missed slab");
    }
    archive.disturb(cut);
    let mut sites = BTreeMap::from([(0, site)]);
    archive.thaw(&mut sites, &grid, pool, &mut report)?;
    if report.wakes != 1 || report.frozen != 1 {
        return Err("wake was not isolated");
    }
    let s = sites.get_mut(&0).ok_or("missing trial site")?;
    if s.drawn.iter().any(|c| c.0 == cut) || s.drawn.len() != grid.0.len() - 1 {
        return Err("invalid reactivation raster");
    }
    for _ in 0..180 {
        s.drawn = s.animate(pool, &mut report)?;
        archive.park(0, s, &mut report)?;
        if s.bodies.is_empty() {
            break;
        }
    }
    if report.frozen != 2 || !archive.entries[&2].1.iter().all(|c| c.0[1] < survivor[1]) {
        return Err("slab suspended over crater");
    }
    grid.0.remove(&remote);
    archive.disturb(remote);
    archive.thaw(&mut sites, &grid, pool, &mut report)?;
    if report.retired != 1 || report.frozen != 1 || archive.active() {
        return Err("stale frozen registration");
    }
    let mut hash = rustc_hash::FxHasher::default();
    (archive, report).hash(&mut hash);
    Ok(hash.finish())
}

impl District {
    // Ordered page and archive keys keep the bounded edit set repeatable.
    pub(crate) fn rescue_cells(&self, [x, y, z]: Point, limit: usize) -> Vec<Cell> {
        if self.archive.entries.is_empty() {
            return vec![];
        }
        let lo = page([x.saturating_sub(14), y, z.saturating_sub(28)]);
        let hi = page([x + 14, y + 19, z + 28]);
        let mut cells = BTreeMap::new();
        let mut visited = BTreeSet::new();
        for a in lo[0]..=hi[0] {
            for b in lo[1]..=hi[1] {
                for c in lo[2]..=hi[2] {
                    let Some(ids) = self.archive.pages.get(&[a, b, c]) else {
                        continue;
                    };
                    for &id in ids {
                        if self.archive.pending.contains(&id) || !visited.insert(id) {
                            continue;
                        }
                        for &(p, m) in &self.archive.entries[&id].1 {
                            if p[0].abs_diff(x) <= 14
                                && p[2].abs_diff(z) <= 28
                                && p[1] >= y
                                && p[1] - y < 20
                                && m > 1
                            {
                                cells.insert(p, m);
                                if cells.len() == limit {
                                    return cells.into_iter().collect();
                                }
                            }
                        }
                    }
                }
            }
        }
        cells.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sleeping_debris_replays_on_one_and_eight_workers() {
        let run = |n| {
            super::verify_freeze(
                &rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build()
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(run(1), run(8));
    }
}
