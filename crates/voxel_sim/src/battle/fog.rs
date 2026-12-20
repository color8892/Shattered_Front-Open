//! Two side-specific terrain histories. Physical positions use 125 mm voxels.
use super::{Battle, COUNT, RED, Unit};
use crate::{
    destruction::store::Destructible,
    map::{HEIGHT, SIDE},
    navigation::Navigation,
};
use rayon::{ThreadPool, prelude::*};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{Hash, Hasher},
    sync::Arc,
};

type Point = [u32; 3];
const WIDTH: usize = (SIDE / 32) as usize;
const PAGES: usize = 150_000;
fn index([x, _, z]: Point) -> usize {
    (x / 32) as usize + WIDTH * (z / 32) as usize
}
fn brick(id: usize) -> Point {
    let n = SIDE / 16;
    let i = id as u32;
    [i % n * 16, i / n / n * 16, i / n % n * 16]
}
fn valid([x, y, z]: Point) -> bool {
    x < SIDE && y < HEIGHT && z < SIDE
}
fn snap(p: Point) -> Point {
    p.map(|v| v / 4 * 4 + 2)
}
fn key(p: Point) -> Point {
    p.map(|v| v / 32)
}
fn offset([x, y, z]: Point) -> usize {
    ((x % 32) / 4 + 8 * ((z % 32) / 4 + 8 * ((y % 32) / 4))) as usize
}

// Each 32³ voxel block packs the 4³ conservative occupancy samples into 8³ u16.
#[derive(Default, Hash)]
pub(crate) struct Smoke(BTreeMap<Point, Box<[u16; 512]>>);
impl Smoke {
    // Neighbour cells only. Never seed smoke through a sealed wall or ceiling.
    pub(super) fn rise(&mut self, p: Point, nav: &Navigation) {
        let [x, y, z] = snap(p);
        for q in [
            [x, y + 4, z],
            [x + 4, y, z],
            [x.saturating_sub(4), y, z],
            [x, y, z + 4],
            [x, y, z.saturating_sub(4)],
        ] {
            if valid(q) && nav.occupied(q, 0) == Some(false) {
                self.put(q, 54);
                break;
            }
        }
    }
    fn get(&self, p: Point) -> u16 {
        self.0.get(&key(p)).map_or(0, |page| page[offset(p)])
    }
    fn put(&mut self, p: Point, d: u16) {
        if d == 0 || !valid(p) {
            return;
        }
        if self.0.len() >= 512 && !self.0.contains_key(&key(p)) {
            return;
        }
        let cell = &mut self.0.entry(key(p)).or_insert_with(|| Box::new([0; 512]))[offset(p)];
        *cell = (*cell).max(d);
    }
    fn advance(&mut self, open: impl Fn(Point) -> bool) {
        if self.0.is_empty() {
            return;
        }
        let mut next = Self::default();
        for (&[x, y, z], page) in &self.0 {
            for (i, &v) in page.iter().enumerate() {
                if v <= 1 {
                    continue;
                }
                let i = i as u32;
                let p = [
                    x * 32 + i % 8 * 4 + 2,
                    y * 32 + i / 64 * 4 + 2,
                    z * 32 + i / 8 % 8 * 4 + 2,
                ];
                if !open(p) {
                    continue;
                }
                next.put(p, v - 1);
                if v <= 10 {
                    continue;
                }
                for axis in 0..3 {
                    for delta in [-4, 4] {
                        let mut q = p;
                        q[axis] = q[axis].wrapping_add_signed(delta);
                        if valid(q) && next.get(q) < v - 10 && open(q) {
                            next.put(q, v - 10);
                        }
                    }
                }
            }
        }
        *self = next;
    }
    fn line(a: [i32; 3], b: [i32; 3]) -> impl Iterator<Item = Point> {
        let n = (0..3)
            .map(|i| a[i].abs_diff(b[i]))
            .max()
            .unwrap()
            .div_ceil(2)
            .max(1) as i64;
        (0..=n).map(move |i| {
            std::array::from_fn(|k| ((i64::from(a[k]) * (n - i) + i64::from(b[k]) * i) / n) as u32)
        })
    }
    pub(crate) fn blocks(&self, a: [i32; 3], b: [i32; 3]) -> bool {
        !self.0.is_empty() && Self::line(a, b).any(|p| self.get(p) >= 24)
    }
    fn clear(&mut self, p: Point) {
        if let Some(page) = self.0.get_mut(&key(p)) {
            page[offset(p)] = 0;
        }
    }
    pub(super) fn flight(&mut self, a: [f64; 3], b: [f64; 3]) {
        if self.0.is_empty() {
            return;
        }
        for p in Self::line(a.map(|v| v as i32), b.map(|v| v as i32)) {
            self.clear(p);
        }
    }
}
#[derive(Clone)]
pub struct View {
    /// Visible loose weapons (w=0) and complete archived poses (w=1..10).
    /// Presentation only; authoritative objects are already in the battle hash.
    pub remains: Arc<Vec<[f32; 4]>>,
    cells: Arc<Vec<u8>>,
    publications: Vec<usize>,
    clouds: Vec<Point>,
    samples: Arc<Vec<[u16; 4]>>,
    flashes: Vec<[u32; 2]>,
    grenades: u128,
}
impl Default for View {
    fn default() -> Self {
        Self {
            remains: Arc::default(),
            cells: Arc::new(vec![0; WIDTH * WIDTH]),
            publications: vec![],
            clouds: vec![],
            samples: Arc::default(),
            flashes: vec![],
            grenades: super::FOOT,
        }
    }
}
impl View {
    pub fn cells(&self) -> &[u8] {
        &self.cells
    }
    pub fn publications(&self) -> &[usize] {
        &self.publications
    }
    pub fn smoke_samples(&self) -> &[[u16; 4]] {
        &self.samples
    }
    pub fn clouds(&self) -> &[Point] {
        &self.clouds
    }
    pub fn flashes(&self) -> &[[u32; 2]] {
        &self.flashes
    }
    pub fn grenades(&self) -> u128 {
        self.grenades
    }
    pub fn visible(&self, p: Point) -> bool {
        valid(p) && self.cells[index(p)] == 2
    }
}

#[derive(Default)]
struct History {
    view: View,
    frozen: BTreeMap<usize, (u64, Arc<[u8; 4096]>)>,
    pending: BTreeSet<usize>,
    markers: BTreeMap<[u32; 2], u64>,
}
impl History {
    fn publish(&mut self, world: &Destructible, tick: u64) {
        self.view.publications.clear();
        for &id in world.updated() {
            let cell = self.view.cells[index(brick(id))];
            if cell == 1 && !self.frozen.contains_key(&id) {
                if self.frozen.len() >= PAGES / 2 {
                    // Never reveal a live page on overflow. Forget the oldest cell.
                    if let Some((&old, _)) = self.frozen.iter().min_by_key(|(_, v)| v.0) {
                        let k = index(brick(old));
                        Arc::make_mut(&mut self.view.cells)[k] = 0;
                        self.frozen.retain(|j, _| index(brick(*j)) != k);
                    }
                }
                if self.view.cells[index(brick(id))] == 1
                    && let Some(page) = world.previous(id)
                {
                    self.frozen.insert(id, (tick, page));
                }
            }
            self.pending.insert(id);
        }
        let view = &mut self.view;
        self.pending.retain(|&id| {
            if !view.visible(brick(id)) {
                return true;
            }
            view.publications.push(id);
            self.frozen.remove(&id);
            false
        });
    }
}
#[derive(Default)]
pub(super) struct Fog {
    teams: [History; 2],
    pub smoke: Smoke,
    queued: Vec<(Point, usize)>,
    distant: [Vec<usize>; 2],
}
fn fan(u: &Unit, nav: &Navigation, smoke: &Smoke) -> Vec<usize> {
    let mut out = Vec::new();
    if u.destroyed || u.embarked || u.crew || u.aid.down() {
        return out;
    }
    let [x, y, z] = u.centre().map(|v| v as i32);
    for i in -32..32 {
        for (dx, dz) in [(32, i), (-32, -i), (i, -32), (-i, 32)] {
            let mut previous = usize::MAX;
            for step in 0..160 {
                let p = [
                    (x + dx * step / 8) as u32,
                    y as u32,
                    (z + dz * step / 8) as u32,
                ];
                if !valid(p) || smoke.get(p) >= 24 {
                    break;
                }
                let k = index(p);
                if k != previous {
                    out.push(k);
                    previous = k;
                }
                if nav.occupied(p, 0) != Some(false) {
                    break;
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}
impl Fog {
    pub fn hash(&self, h: &mut impl Hasher) {
        self.smoke.hash(h);
        self.queued.hash(h);
        self.distant.hash(h);
        for t in &self.teams {
            t.view.cells.hash(h);
            t.view.grenades.hash(h);
            t.markers.hash(h);
            t.frozen.hash(h);
            t.pending.hash(h);
        }
    }
    pub fn replenish(&mut self, id: usize) {
        if id % RED < super::TANK {
            self.teams[id / RED].view.grenades |= 1 << (id % RED);
        }
    }
    pub fn toss(&mut self, units: &[Unit; COUNT], mask: u128, goal: Option<[f64; 3]>) {
        self.toss_for(0, units, mask, goal);
    }
    pub(super) fn toss_for(
        &mut self,
        team: usize,
        units: &[Unit; COUNT],
        mask: u128,
        goal: Option<[f64; 3]>,
    ) -> bool {
        let stock = &mut self.teams[team].view.grenades;
        let base = team * RED;
        for (id, u) in units[base..base + super::TANK].iter().enumerate() {
            if mask & *stock & (1 << id) == 0 || u.destroyed || u.embarked || u.aid.busy() {
                continue;
            }
            let p = goal.unwrap_or(u.body.position);
            if glam::DVec3::from(p).distance(glam::DVec3::from(u.body.position)) > 240. {
                continue;
            }
            let q = snap([p[0] as u32, (p[1] as u32 + 5).min(HEIGHT - 1), p[2] as u32]);
            if valid(q) {
                self.queued.push((q, base + id));
                *stock &= !(1 << id);
                return true;
            }
        }
        false
    }
    pub fn explode(&mut self, position: [f64; 3], now: u64) {
        let p = position.map(|v| v as u32);
        if !valid(p) {
            return;
        }
        if !self.smoke.0.is_empty() {
            for x in -3..=3i32 {
                for y in -3..=3i32 {
                    for z in -3..=3i32 {
                        if x * x + y * y + z * z <= 9 {
                            self.smoke.clear([
                                p[0].wrapping_add_signed(x * 4),
                                p[1].wrapping_add_signed(y * 4),
                                p[2].wrapping_add_signed(z * 4),
                            ]);
                        }
                    }
                }
            }
        }
        for t in &mut self.teams {
            if !t.view.visible(p) {
                t.markers.insert(marker(p), now + 120);
            }
        }
    }
    pub fn watch(&self, damage: &mut super::Demolition) {
        damage.watch_fog(std::array::from_fn(|i| self.teams[i].view.cells.clone()));
    }
    pub fn start(&mut self) {
        for t in &mut self.teams {
            t.view.publications.clear();
        }
    }
    pub fn scan(
        &mut self,
        units: &[Unit; COUNT],
        pool: &ThreadPool,
        nav: &Navigation,
        now: u64,
        scripted: bool,
    ) {
        if scripted {
            for t in &mut self.teams {
                if t.view.cells[0] != 2 {
                    Arc::make_mut(&mut t.view.cells).fill(2);
                }
            }
            return;
        }
        let changed =
            now.is_multiple_of(2) && (!self.queued.is_empty() || !self.smoke.0.is_empty());
        if changed {
            let open = |p| nav.occupied(p, 0) == Some(false);
            for (p, id) in self.queued.drain(..) {
                if open(p) && (self.smoke.0.len() < 512 || self.smoke.0.contains_key(&key(p))) {
                    self.smoke.put(p, 150);
                } else {
                    // A blocked or unallocated seed never consumes the grenade.
                    self.teams[id / RED].view.grenades |= 1 << (id % RED);
                }
            }
            self.smoke.advance(open);
        }
        if !changed && now > 1 && !now.is_multiple_of(6) {
            return;
        }
        self.distant.iter_mut().for_each(Vec::clear);
        let rays = pool.install(|| {
            units
                .par_iter()
                .map(|u| fan(u, nav, &self.smoke))
                .collect::<Vec<_>>()
        });
        for (side, t) in self.teams.iter_mut().enumerate() {
            let cells = Arc::make_mut(&mut t.view.cells);
            for v in cells.iter_mut() {
                *v = (*v).min(1);
            }
            for (u, seen) in units.iter().zip(&rays) {
                if u.team as usize == side {
                    for &k in seen {
                        cells[k] = 2;
                    }
                }
            }
        }
    }
    // Directly observed contacts can be farther away than the local terrain fan.
    pub fn contacts(&mut self, units: &[Unit; COUNT], sight: &crate::detection::Sight) {
        for (side, t) in self.teams.iter_mut().enumerate() {
            if !self.distant[side].is_empty() {
                let cells = Arc::make_mut(&mut t.view.cells);
                for k in self.distant[side].drain(..) {
                    cells[k] = 1;
                }
            }
            for (id, u) in units.iter().enumerate() {
                if !sight.indirect(side as u8, id) {
                    continue;
                }
                let k = index(u.centre().map(|v| v as u32));
                if t.view.cells[k] != 2 {
                    Arc::make_mut(&mut t.view.cells)[k] = 2;
                    self.distant[side].push(k);
                }
            }
        }
    }
    pub fn finish(&mut self, world: &Destructible, units: &[Unit; COUNT], now: u64) {
        for (side, t) in self.teams.iter_mut().enumerate() {
            for u in units {
                let p = u.centre().map(|v| v as u32);
                if u.team as usize != side
                    && u.flash == 9
                    && (u.tank() || u.role == super::roster::Role::AntiTank)
                    && !t.view.visible(p)
                {
                    t.markers.insert(marker(p), now + 120);
                }
            }
            t.markers
                .retain(|p, until| *until > now && !t.view.visible([p[0], 0, p[1]]));
            t.view.flashes = t.markers.keys().copied().collect();
            t.view.clouds = self
                .smoke
                .0
                .iter()
                .filter_map(|(p, c)| {
                    let center = p.map(|v| v * 32 + 16);
                    let nearby = [1i32, -1].iter().any(|&s| {
                        [0, 2].iter().any(|&k| {
                            let mut q = center;
                            q[k] = q[k].wrapping_add_signed(32 * s);
                            t.view.visible(q)
                        })
                    });
                    ((nearby || t.view.visible(center)) && c.iter().any(|&v| v >= 24))
                        .then_some(center)
                })
                .collect();
            // The graphics client sees only side zero, never an enemy-only cell.
            if side == 0 && (!t.view.samples.is_empty() || !t.view.clouds.is_empty()) {
                let mut samples = std::mem::take(&mut t.view.samples);
                let dst = Arc::make_mut(&mut samples);
                dst.clear();
                for &center in &t.view.clouds {
                    if !t.view.visible(center) {
                        continue;
                    }
                    let k = key(center);
                    if let Some(page) = self.smoke.0.get(&k) {
                        for (i, &d) in page.iter().enumerate() {
                            if d < 24 {
                                continue;
                            }
                            let i = i as u32;
                            dst.push([
                                (k[0] * 32 + i % 8 * 4 + 2) as u16,
                                (k[1] * 32 + i / 64 * 4 + 2) as u16,
                                (k[2] * 32 + i / 8 % 8 * 4 + 2) as u16,
                                d.saturating_mul(2),
                            ]);
                            if dst.len() >= 16384 {
                                break;
                            }
                        }
                    }
                    if dst.len() >= 16384 {
                        break;
                    }
                }
                t.view.samples = samples;
            }
            t.publish(world, now);
        }
    }
}
fn marker(p: Point) -> [u32; 2] {
    [p[0], p[2]].map(|v| (v / 128 * 128 + 64).min(SIDE - 1))
}
impl Battle {
    pub(super) fn publish_remains(&mut self) {
        let view = &mut self.fog.teams[0].view;
        let mut buffer = std::mem::take(&mut view.remains);
        if !buffer.is_empty() || self.remains.has_objects() {
            // Avoid copying the old frame when a renderer still owns it.
            if Arc::get_mut(&mut buffer).is_none() {
                buffer = Arc::new(Vec::with_capacity(buffer.len()));
            }
            self.remains
                .render_points(Arc::make_mut(&mut buffer), |p| view.visible(p));
        }
        view.remains = buffer;
    }
    pub fn fog(&self, team: usize) -> &View {
        &self.fog.teams[team].view
    }
    pub fn remembered_pages(&self, team: usize) -> usize {
        self.fog.teams[team].frozen.len()
    }
    pub fn observed_material(&self, team: usize, p: Point, world: &Destructible) -> Option<u8> {
        use crate::raycast::Grid;
        let t = &self.fog.teams[team];
        if !valid(p) || t.view.cells[index(p)] == 0 {
            return None;
        }
        let [x, y, z] = p;
        let n = SIDE / 16;
        let id = (x / 16 + n * (z / 16 + n * (y / 16))) as usize;
        if let Some((_, page)) = t.frozen.get(&id) {
            return Some(page[(x % 16 + 16 * (z % 16 + 16 * (y % 16))) as usize]);
        }
        Some(world.material(p))
    }
}
pub fn verify_fog(pool: &ThreadPool) -> Result<u64, &'static str> {
    let results = pool.install(|| {
        (0..8)
            .into_par_iter()
            .map(|i| {
                let mut smoke = Smoke::default();
                let a = [30, 14, 30 + i * 32];
                let b = [38, 14, a[2]];
                smoke.put(a, 150);
                for _ in 0..6 {
                    smoke.advance(|p| p[0] != 34);
                }
                if smoke.get(b) != 0 {
                    return Err("closed wall leaked smoke");
                }
                for _ in 0..6 {
                    smoke.advance(|p| p[0] != 34 || p[2] == a[2] + 4);
                }
                if smoke.get(b) < 24 || !smoke.blocks([20, 14, a[2] as i32], [48, 14, a[2] as i32])
                {
                    return Err("smoke failed opening or sight");
                }
                smoke.flight(a.map(f64::from), b.map(f64::from));
                if smoke.get(b) != 0 {
                    return Err("flight did not displace smoke");
                }
                let mut h = rustc_hash::FxHasher::default();
                smoke.hash(&mut h);
                Ok(h.finish())
            })
            .collect::<Vec<_>>()
    });
    let mut h = rustc_hash::FxHasher::default();
    for r in results {
        r?.hash(&mut h);
    }
    Ok(h.finish())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_changes_freeze_once_and_publish_on_return() {
        use crate::{
            destruction::Edit,
            map::{
                AIR, DIRT,
                bricks::{BrickMap, BrickStats, UNIFORM},
            },
        };
        let mut entries =
            vec![0; (SIDE / 16 * (SIDE / 16) * (crate::map::TERRAIN_HEIGHT / 16)) as usize];
        entries[0] = UNIFORM | u32::from(DIRT);
        let mut map = Destructible::new(
            BrickMap {
                entries,
                dense: vec![],
                stats: BrickStats::default(),
            },
            1,
        )
        .unwrap();
        let mut hist = History::default();
        Arc::make_mut(&mut hist.view.cells)[0] = 1;
        map.watch([hist.view.cells.clone(), hist.view.cells.clone()]);
        for x in 1..=2 {
            map.begin_tick();
            map.apply(&[Edit {
                voxel: [x, 1, 0],
                before: DIRT,
                after: AIR,
            }])
            .unwrap();
            hist.publish(&map, x as u64);
            assert!(hist.view.publications().is_empty());
            assert_eq!(hist.frozen[&0].1[257], DIRT);
        }
        map.begin_tick();
        Arc::make_mut(&mut hist.view.cells)[0] = 2;
        hist.publish(&map, 3);
        assert_eq!(hist.view.publications(), &[0]);
        assert!(hist.frozen.is_empty());
    }
    #[test]
    fn replaced_soldier_replenishes_only_own_smoke_stock() {
        let mut fog = Fog::default();
        for side in &mut fog.teams {
            side.view.grenades = 0;
        }
        fog.replenish(RED + 2);
        fog.replenish(crate::battle::TANK);
        fog.replenish(RED + crate::battle::TANK);
        assert_eq!(fog.teams[0].view.grenades(), 0);
        assert_eq!(fog.teams[1].view.grenades(), 4);
        fog.replenish(0);
        assert_eq!(fog.teams[0].view.grenades(), 1);
        assert_eq!(fog.teams[1].view.grenades(), 4);
    }
    #[test]
    fn smoke_boundaries_and_replay() {
        let run = |n| {
            verify_fog(
                &rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build()
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(run(1), run(8));
        let mut s = Smoke::default();
        for x in 0..600 {
            s.put([(x % 200) * 32, 0, x / 200 * 32], 50);
        }
        assert_eq!(s.0.len(), 512);
        s.advance(|_| false);
        assert!(s.0.is_empty());
    }
}
