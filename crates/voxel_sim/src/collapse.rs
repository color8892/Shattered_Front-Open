//! Local structure graphs and falling voxel groups. The simulation alone commits
//! voxel changes. Motion is sampled once per simulation tick, never per frame.
use crate::{
    destruction::{
        Edit,
        store::{self, Destructible},
    },
    map::{AIR, Building, HEIGHT, Map, SIDE},
    physics::{Kind, World},
    raycast::Grid,
    structure::{Cell, PAGE_LIMIT, Structure, scan::Scan},
    vox_loader::MaterialTable,
};
use glam::{Quat, Vec3};
use rayon::{ThreadPool, prelude::*};
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
};

mod freeze;
mod sections;
pub use freeze::verify_freeze;

const MIN_BODY: usize = 32;
#[derive(Clone, Copy, Debug, Default, Hash)]
pub struct Report {
    pub frozen: usize,
    pub freezes: usize,
    pub wakes: usize,
    pub retired: usize,
    pub spawned: usize,
    pub peak_pages: usize,
    pub tilted: bool,
    pub fallen: bool,
    pub crushed: usize,
    pub fragments: usize,
    pub boxes: usize,
    pub exhausted: bool,
    /// At most one short-lived plume for the most recent slab impact.
    pub cloud: Option<([u32; 3], u32, u8)>,
    pub dust: [Option<([u32; 3], u8)>; 32],
}
impl Report {
    fn plume(&mut self, p: [u32; 3], width: u32) {
        self.cloud = Some((p, width, 0));
    }
    fn chip(&mut self, p: [u32; 3]) {
        if let Some(slot) = self.dust.iter_mut().find(|s| s.is_none()) {
            *slot = Some((p, 0));
        }
    }
}
fn project(pose: crate::physics::Pose, &(p, v): &Cell) -> Option<Cell> {
    let pivot = Vec3::from_array(pose.origin);
    let position = Vec3::from_array(pose.position);
    let q = Quat::from_array(pose.rotation);
    let center = Vec3::from_array(p.map(|x| x as f32)) + Vec3::splat(0.5);
    let at = position + q * (center - pivot);
    let [x, y, z] = at.to_array().map(|a| libm::floorf(a) as i32);
    (x >= 0 && y > 0 && z >= 0 && x < SIDE as i32 && z < SIDE as i32 && y < HEIGHT as i32)
        .then_some(([x as u32, y as u32, z as u32], v))
}
struct Body {
    id: u32,
    cells: Vec<Cell>,
}
struct Site {
    base: u32,
    scan: Option<Scan>,
    graph: Option<Structure>,
    pending: bool,
    world: World,
    fixed: Option<u32>,
    bodies: Vec<Body>,
    drawn: Vec<Cell>,
    cuts: Vec<[u32; 3]>,
    refresh: bool,
    impulse: [f32; 3],
}
impl Site {
    fn new(b: Building, h: u32) -> Self {
        Self {
            base: b.y,
            scan: Some(Scan::new(b, h)),
            graph: None,
            pending: true,
            world: World::new(b.y as f32),
            fixed: None,
            bodies: Vec::new(),
            drawn: Vec::new(),
            cuts: Vec::new(),
            refresh: true,
            impulse: [0.; 3],
        }
    }
    fn cut(&mut self, p: [u32; 3]) {
        if let Some(s) = &mut self.scan {
            s.remove(p);
        }
        if let Some(g) = &mut self.graph
            && g.remove(p)
        {
            self.pending = true;
            self.refresh = true;
        }
    }
    fn analyse(
        &mut self,
        grid: &Destructible,
        table: &MaterialTable,
        pool: &ThreadPool,
        left: &mut usize,
        report: &mut Report,
    ) -> Result<Vec<Cell>, &'static str> {
        let mut removed = Vec::new();
        if self.pending
            && *left != 0
            && let Some(scan) = &mut self.scan
        {
            let (used, g) = scan.step(grid, pool, *left);
            *left -= used;
            if g.is_some() {
                self.graph = g;
                self.scan = None;
            }
        }
        if self.pending
            && *left != 0
            && let Some(g) = &mut self.graph
        {
            let change = g.step_budget(table, pool, *left);
            *left -= change.processed;
            self.pending = change.pending != 0;
            report.crushed += change.crushed.len();
            for &(p, _) in change.crushed.iter().take(32) {
                report.chip(p);
            }
            removed.extend(change.crushed);
            for cells in change.detached {
                removed.extend_from_slice(&cells);
                if cells.len() < MIN_BODY {
                    report.fragments += cells.len();
                    for &(p, _) in cells.iter().take(32) {
                        report.chip(p);
                    }
                    continue;
                }
                let mass: u64 = cells
                    .iter()
                    .map(|&(_, v)| {
                        table
                            .properties(v)
                            .map_or(1000, |m| u64::from(m.density_kg_m3))
                    })
                    .sum();
                let id = self.world.insert_dense(
                    pool,
                    &cells,
                    Kind::Dynamic,
                    (mass as f32 / cells.len() as f32).max(1.),
                )?;
                self.world.spin(id, self.impulse);
                report.boxes += self.world.box_count(id);
                report.spawned += 1;
                self.bodies.push(Body { id, cells });
            }
            self.refresh |= !removed.is_empty();
        }
        if !self.bodies.is_empty()
            && self.refresh
            && let Some(g) = &self.graph
        {
            if let Some(id) = self.fixed.take() {
                self.world.remove(id);
            }
            let remain = g.cells();
            if !remain.is_empty() {
                self.fixed = Some(self.world.insert(pool, &remain, Kind::Static)?);
            }
            self.refresh = false;
        }
        Ok(removed)
    }
    fn animate(
        &mut self,
        pool: &ThreadPool,
        report: &mut Report,
    ) -> Result<Vec<Cell>, &'static str> {
        let mut next = Vec::new();
        if self.bodies.is_empty() {
            return Ok(next);
        }
        if !self.cuts.is_empty() {
            self.cuts.sort_unstable();
            for body in &mut self.bodies {
                let pose = self.world.pose(body.id).ok_or("missing impact pose")?;
                let old = body.cells.len();
                body.cells.retain(|c| {
                    project(pose, c).is_none_or(|(p, _)| self.cuts.binary_search(&p).is_err())
                });
                if body.cells.len() == old {
                    continue;
                }
                if body.cells.is_empty() {
                    self.world.remove(body.id);
                } else {
                    self.world.refit(pool, body.id, &body.cells)?;
                }
            }
            self.bodies.retain(|b| !b.cells.is_empty());
            self.cuts.clear();
        }
        self.world.step();
        for body in &self.bodies {
            let pose = self
                .world
                .pose(body.id)
                .ok_or("missing falling structure")?;
            let pivot = Vec3::from_array(pose.origin);
            let position = Vec3::from_array(pose.position);
            let q = Quat::from_array(pose.rotation);
            report.tilted |= (q * Vec3::Y).y < 0.99;
            report.fallen |= pivot.y - position.y > 8.;
            let point = |c: &Cell| project(pose, c);
            if body.cells.len() >= 4096 {
                next.extend(
                    pool.install(|| body.cells.par_iter().filter_map(point).collect::<Vec<_>>()),
                );
            } else {
                next.extend(body.cells.iter().filter_map(point));
            }
        }
        next.sort_unstable();
        next.dedup_by_key(|c| c.0);
        Ok(next)
    }
}
pub(crate) struct District {
    sections: sections::Sections,
    archive: freeze::Archive,
    buildings: Vec<Building>,
    height: u32,
    sites: BTreeMap<usize, Site>,
    pub demo: bool,
    pub report: Report,
}
impl District {
    pub fn new(map: &Map, height: u32, demo: bool) -> Self {
        let buildings = if demo {
            vec![Building {
                x: 4000,
                z: 4000,
                y: 65,
                rotation: 0,
                width: 16,
                depth: 12,
            }]
        } else {
            map.buildings().to_vec()
        };
        Self {
            sections: if demo {
                Default::default()
            } else {
                sections::Sections::new(map)
            },
            archive: Default::default(),
            buildings,
            height: if demo { 25 } else { height },
            sites: BTreeMap::new(),
            demo,
            report: Report::default(),
        }
    }
    pub fn active(&self) -> bool {
        self.demo
            || self.sections.active()
            || self.archive.active()
            || self.report.cloud.is_some()
            || self.report.dust.iter().any(Option::is_some)
            || self
                .sites
                .values()
                .any(|s| s.pending || !s.bodies.is_empty())
    }
    pub fn slab_spans(&self) -> &[[u32; 4]] {
        &self.sections.spans
    }
    pub fn state_hash(&self) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        self.report.hash(&mut h);
        self.archive.hash(&mut h);
        self.sections.hash_into(&mut h);
        for (i, s) in &self.sites {
            (
                i,
                s.pending,
                s.impulse.map(f32::to_bits),
                s.world.state_hash(),
                s.scan.as_ref().map(Scan::state_hash),
                s.graph.as_ref().map(Structure::state_hash),
                &s.drawn,
                &s.cuts,
            )
                .hash(&mut h);
        }
        h.finish()
    }
    /// Test pier supporting an elevated upper storey. Use the normal explosion path.
    pub fn place(&mut self, grid: &mut Destructible) -> Result<(), &'static str> {
        let mut edits = Vec::new();
        for y in 65..90 {
            let (xs, zs) = if y < 88 {
                (3999..4001, 3999..4001)
            } else {
                (3992..4008, 3994..4006)
            };
            for x in xs {
                for z in zs.clone() {
                    edits.push(Edit {
                        voxel: [x, y, z],
                        before: AIR,
                        after: 46,
                    });
                }
            }
        }
        grid.debris(&edits)?;
        self.sites
            .insert(0, Site::new(self.buildings[0], self.height));
        Ok(())
    }
    pub fn impact(&mut self, edits: &[Edit], center: [f64; 3], incoming: [f64; 3]) {
        if edits.is_empty() {
            return;
        }
        self.sections.impact(edits);
        for e in edits {
            self.archive.disturb(e.voxel);
        }
        for site in self.sites.values_mut().filter(|s| !s.drawn.is_empty()) {
            for e in edits {
                if site.drawn.binary_search_by_key(&e.voxel, |c| c.0).is_ok() {
                    site.cuts.push(e.voxel);
                }
            }
        }
        let reach = crate::destruction::carve::MAX_RADIUS as f64;
        for (i, &b) in self.buildings.iter().enumerate() {
            if (center[0] - b.x as f64).abs() > reach + b.width as f64 * 0.5 + 1.
                || (center[2] - b.z as f64).abs() > reach + b.depth as f64 * 0.5 + 1.
            {
                continue;
            }
            let x0 = b.x - b.width / 2;
            let z0 = b.z - b.depth / 2;
            for e in edits {
                let [x, y, z] = e.voxel;
                if !(x0..x0 + b.width).contains(&x)
                    || !(z0..z0 + b.depth).contains(&z)
                    || !(b.y..b.y + self.height).contains(&y)
                {
                    continue;
                }
                let s = self
                    .sites
                    .entry(i)
                    .or_insert_with(|| Site::new(b, self.height));
                s.cut(e.voxel);
                self.report.chip(e.voxel);
                // Approximate the torque of a low lateral blast around the slab centre.
                s.impulse = [-incoming[2] as f32 * 1.25, 0., incoming[0] as f32 * 1.25];
            }
        }
    }
    pub fn step(
        &mut self,
        grid: &mut Destructible,
        table: &MaterialTable,
        pool: &ThreadPool,
        mut cull: impl FnMut([u32; 3]),
    ) -> Result<(), &'static str> {
        self.report.cloud = self
            .report
            .cloud
            .and_then(|(p, w, t)| (t < 29).then_some((p, w, t + 1)));
        for d in &mut self.report.dust {
            *d = d.and_then(|(p, t)| (t < 20).then_some((p, t + 1)));
        }
        self.sections.step(grid, pool, &mut self.report, |p| {
            self.archive.disturb(p);
            cull(p);
        })?;
        let mut left = PAGE_LIMIT;
        self.archive
            .thaw(&mut self.sites, grid, pool, &mut self.report)?;
        for (&index, s) in &mut self.sites {
            if !s.pending && s.bodies.is_empty() {
                continue;
            }
            let gone = s.analyse(grid, table, pool, &mut left, &mut self.report)?;
            if gone.is_empty() && s.bodies.is_empty() {
                continue;
            }
            let mut next = s.animate(pool, &mut self.report)?;
            let mut old = std::mem::take(&mut s.drawn);
            old.extend(gone);
            old.sort_unstable();
            old.dedup_by_key(|c| c.0);
            let mut edits = Vec::with_capacity(old.len() + next.len());
            // Merge the two sorted rasters without erasing unrelated walls.
            let mut it = old.iter().peekable();
            next.retain(|&(p, v)| {
                while let Some(&&(q, _)) = it.peek()
                    && q < p
                {
                    it.next();
                    let before = grid.material(q);
                    if before > 1 {
                        edits.push(Edit {
                            voxel: q,
                            before,
                            after: AIR,
                        });
                    }
                }
                let before = grid.material(p);
                if it.peek().is_some_and(|c| c.0 == p) {
                    it.next();
                } else if before != AIR {
                    return false;
                }
                if before != v {
                    edits.push(Edit {
                        voxel: p,
                        before,
                        after: v,
                    });
                }
                true
            });
            for &(p, _) in it {
                let before = grid.material(p);
                if before > 1 {
                    edits.push(Edit {
                        voxel: p,
                        before,
                        after: AIR,
                    });
                }
            }
            match grid.debris(&edits) {
                Ok(()) => {
                    for e in edits {
                        if e.before != AIR {
                            self.archive.disturb(e.voxel);
                            cull(e.voxel);
                        }
                    }
                }
                Err(store::NO_SLOTS) => {
                    self.report.exhausted = true;
                    for b in s.bodies.drain(..) {
                        s.world.remove(b.id);
                    }
                    continue;
                }
                Err(e) => return Err(e),
            }
            s.drawn = next;
            self.archive.park(index, s, &mut self.report)?;
        }
        self.report.peak_pages = self.report.peak_pages.max(PAGE_LIMIT - left);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn second_blast_does_not_repaint_a_moving_slab() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let b = Building {
            x: 4000,
            z: 4000,
            y: 65,
            rotation: 0,
            width: 8,
            depth: 8,
        };
        let mut site = Site::new(b, 32);
        let cells: Vec<_> = (3996..4004)
            .flat_map(|x| (3996..4004).map(move |z| ([x, 90, z], 46)))
            .collect();
        let id = site.world.insert(&pool, &cells, Kind::Dynamic).unwrap();
        site.bodies.push(Body { id, cells });
        let mut report = Report::default();
        site.drawn = site.animate(&pool, &mut report).unwrap();
        let voxel = site.drawn[1].0;
        let mut district = District {
            sections: Default::default(),
            archive: Default::default(),
            buildings: vec![b],
            height: 32,
            sites: BTreeMap::from([(0, site)]),
            demo: false,
            report,
        };
        district.impact(
            &[Edit {
                voxel,
                before: 46,
                after: AIR,
            }],
            voxel.map(f64::from),
            [0., 0., 1.],
        );
        let next = district
            .sites
            .get_mut(&0)
            .unwrap()
            .animate(&pool, &mut report)
            .unwrap();
        assert_eq!(next.len(), 63);
        assert!(next.iter().all(|c| c.0 != voxel));
    }
}
