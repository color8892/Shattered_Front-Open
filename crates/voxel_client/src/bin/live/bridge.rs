use super::*;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use voxel_sim::damage::{LiveInput, Load, Sandbox};

#[derive(Clone, Copy)]
pub struct Snap {
    pub tick: u64,
    pub updated: Instant,
    pub cost: f32,
    pub removed: u64,
    pub last: u32,
    pub fire_tick: u64,
}
impl Snap {
    pub(super) fn initial() -> Self {
        Self {
            tick: 0,
            updated: Instant::now(),
            cost: 0.,
            removed: 0,
            last: 0,
            fire_tick: 0,
        }
    }
}
/// M0-07 除錯標記，位置以體素 XZ 表示。索引採權威快照的固定單位順序。
#[derive(Clone, Copy)]
pub struct Actor {
    pub flow: usize,
    pub pos: glam::Vec2,
}
fn actor_pair() -> [Vec<Actor>; 2] {
    std::array::from_fn(|_| Vec::with_capacity(204))
}

pub(super) const UPLOAD_CAP: usize = 512;
pub(super) struct Mail {
    actors: [Vec<Actor>; 2],
    pair: [Snap; 2],
    bytes: Vec<u8>,
    queued: Vec<bool>,
    order: VecDeque<(usize, u64)>,
}
impl Mail {
    fn new(scene: &voxel_sim::city::Scene) -> Self {
        let n = scene.bytes().len() / 4096;
        Self {
            actors: actor_pair(),
            pair: [Snap::initial(); 2],
            bytes: vec![0; n * 4096],
            queued: vec![false; n],
            order: VecDeque::with_capacity(n),
        }
    }
    fn publish(&mut self, w: &Sandbox, s: Snap, start: Instant) {
        self.publish_scene(w.scene(), w.dirty(), &[], s, start);
    }
    fn age(&self) -> u64 {
        self.order
            .front()
            .map_or(0, |&(_, first)| self.pair[1].tick.saturating_sub(first))
    }

    /// 重複修改只換頁面內容，保留首次排隊時間以偵測等待過久。
    pub(super) fn publish_scene(
        &mut self,
        scene: &voxel_sim::city::Scene,
        dirty: &[usize],
        actors: &[Actor],
        mut s: Snap,
        start: Instant,
    ) -> (usize, u64) {
        self.actors.swap(0, 1);
        self.actors[1].clear();
        self.actors[1].extend_from_slice(actors);
        for &id in dirty {
            let r = id * 4096..id * 4096 + 4096;
            self.bytes[r.clone()].copy_from_slice(&scene.bytes()[r]);
            if !self.queued[id] {
                self.order.push_back((id, s.tick));
                self.queued[id] = true;
            }
        }
        s.updated = Instant::now();
        s.cost = (s.updated - start).as_secs_f32() * 1000.;
        self.pair = [self.pair[1], s];
        (self.order.len(), self.age())
    }
    fn take(&mut self, u: &mut Upload) {
        u.pages.clear();
        u.data.clear();
        u.pair = self.pair;
        for (to, from) in u.actors.iter_mut().zip(&self.actors) {
            to.clone_from(from);
        }
        u.uploaded_age = self.age();
        while u.pages.len() < UPLOAD_CAP {
            let Some((id, _)) = self.order.pop_front() else {
                break;
            };
            u.pages.push(id);
            u.data
                .extend_from_slice(&self.bytes[id * 4096..id * 4096 + 4096]);
            self.queued[id] = false;
        }
        u.pending = self.order.len();
        u.oldest_age = self.age();
    }
}
pub struct Upload {
    pub oldest_age: u64,
    pub uploaded_age: u64,
    actors: [Vec<Actor>; 2],
    pub shown: Vec<Actor>,
    pub pair: [Snap; 2],
    pub pages: Vec<usize>,
    pub data: Vec<u8>,
    pub pending: usize,
}
impl Upload {
    pub fn new() -> Self {
        Self {
            pair: [Snap::initial(); 2],
            pages: Vec::with_capacity(UPLOAD_CAP),
            data: Vec::with_capacity(UPLOAD_CAP * 4096),
            pending: 0,
            oldest_age: 0,
            uploaded_age: 0,
            actors: actor_pair(),
            shown: Vec::with_capacity(204),
        }
    }
    /// 相鄰快照間插值，重置或重生的跳躍直接使用新位置。
    pub fn interpolate(&mut self, now: Instant, hz: u64) -> f32 {
        let [a, b] = self.pair;
        let t = (now.saturating_duration_since(b.updated).as_secs_f32() * hz as f32).min(1.);
        self.shown.clear();
        for (id, &actor) in self.actors[1].iter().enumerate() {
            let mut next = actor;
            if let Some(prev) = self.actors[0].get(id)
                && prev.flow == actor.flow
                && prev.pos.distance_squared(actor.pos) <= 64.
            {
                next.pos = prev.pos.lerp(actor.pos, t);
            }
            self.shown.push(next);
        }
        a.tick as f32 + (b.tick - a.tick) as f32 * t
    }
}
pub enum Trace {
    Sandbox(Vec<(u64, u64, u64)>),
    Urban(urban::Trace),
}
type SimThread = thread::JoinHandle<std::result::Result<Trace, &'static str>>;
pub struct Bridge {
    shared: Arc<Mutex<Mail>>,
    stop: Arc<AtomicBool>,
    tx: mpsc::SyncSender<LiveInput>,
    pub auto: Arc<AtomicBool>,
    handle: Option<SimThread>,
    last_tick: Option<u64>,
    pub start: Instant,
}
impl Bridge {
    pub fn start(
        mut world: Sandbox,
        auto_mode: bool,
        warm: u64,
        measure: u64,
        probe: bool,
    ) -> Result<Self> {
        let shared = Arc::new(Mutex::new(Mail::new(world.scene())));
        let stop = Arc::new(AtomicBool::new(false));
        let auto = Arc::new(AtomicBool::new(auto_mode));
        let (mail, done, demo) = (shared.clone(), stop.clone(), auto.clone());
        let (tx, rx) = mpsc::sync_channel(64);
        let start = Instant::now();
        let handle = thread::Builder::new()
            .name("sim-30Hz".into())
            .spawn(move || {
                let mut s = Snap::initial();
                let mut rows = Vec::with_capacity(20000);
                while !done.load(Ordering::Relaxed) {
                    let tick = s.tick + 1;
                    let target = start + Duration::from_secs_f64(tick as f64 / 30.);
                    thread::sleep(target.saturating_duration_since(Instant::now()));
                    if done.load(Ordering::Relaxed) {
                        break;
                    }
                    let begin = Instant::now();
                    let cmd = if measure != 0 && tick == warm {
                        LiveInput::Reset
                    } else if let Ok(input) = rx.try_recv() {
                        input
                    } else if demo.load(Ordering::Relaxed) {
                        LiveInput::Script(if measure > 0 {
                            Load::Normal
                        } else {
                            Load::Dense
                        })
                    } else {
                        LiveInput::Idle
                    };
                    let Ok(removed) = world.step_fixed_30hz(tick, cmd) else {
                        break;
                    };
                    s.tick = tick;
                    if matches!(cmd, LiveInput::Reset) {
                        s.removed = 0;
                        s.last = 0;
                        s.fire_tick = 0;
                    }
                    if removed != 0 {
                        s.removed += u64::from(removed);
                        s.last = removed;
                        s.fire_tick = tick;
                    }
                    let Ok(mut m) = mail.lock() else { break };
                    m.publish(&world, s, begin);
                    drop(m);
                    if (measure > 0 || probe) && rows.len() < rows.capacity() {
                        rows.push((
                            tick,
                            start.elapsed().as_micros() as u64,
                            begin.elapsed().as_nanos() as u64,
                        ));
                    }
                }
                Ok(Trace::Sandbox(rows))
            })?;
        Ok(Self {
            shared,
            stop,
            tx,
            auto,
            handle: Some(handle),
            last_tick: None,
            start,
        })
    }
    /// M0-07 只執行固定腳本，忽略輸入。最後一筆快照可留給渲染端排空。
    pub fn start_urban(world: voxel_sim::urban::UrbanScenario, o: &Options) -> Result<Self> {
        let shared = Arc::new(Mutex::new(Mail::new(world.scene())));
        let stop = Arc::new(AtomicBool::new(false));
        let (mail, done) = (shared.clone(), stop.clone());
        let (tx, _) = mpsc::sync_channel(1);
        let (last, warm, hz) = (o.target(), o.warm(), o.hz());
        let start = Instant::now();
        let handle = thread::Builder::new()
            .name("sim-urban".into())
            .spawn(move || {
                urban::run(world, mail, done, start, last, warm, hz).map(Trace::Urban)
            })?;
        Ok(Self {
            shared,
            stop,
            tx,
            auto: Arc::new(AtomicBool::new(true)),
            handle: Some(handle),
            last_tick: Some(last),
            start,
        })
    }
    pub fn send(&self, input: LiveInput) {
        let _ = self.tx.try_send(input);
    }
    pub fn read(&self, u: &mut Upload) -> Result<()> {
        let finished = self.handle.as_ref().is_some_and(|h| h.is_finished());
        self.shared.lock().map_err(|_| "snapshot poisoned")?.take(u);
        if finished && self.last_tick != Some(u.pair[1].tick) {
            return Err("simulation stopped before the last snapshot".into());
        }
        Ok(())
    }
    pub fn finish(&mut self) -> Result<Trace> {
        self.stop.store(true, Ordering::Relaxed);
        match self.handle.take() {
            Some(h) => Ok(h.join().map_err(|_| "simulation panicked")??),
            None => Ok(Trace::Sandbox(vec![])),
        }
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
#[test]
fn delayed_consumer_retains_changes() {
    let mut w = Sandbox::new(11, 2, true).unwrap();
    let mut mail = Mail::new(w.scene());
    let mut u = Upload::new();
    for tick in 1..=7 {
        w.step_fixed_30hz(
            tick,
            if tick == 2 {
                LiveInput::Fire([3864, 127, 3580], [3864, 0, 3580])
            } else {
                LiveInput::Idle
            },
        )
        .unwrap();
        mail.publish(
            &w,
            Snap {
                tick,
                ..Snap::initial()
            },
            Instant::now(),
        );
    }
    mail.take(&mut u);
    assert_eq!(u.pair.map(|s| s.tick), [6, 7]);
    assert!(!u.pages.is_empty());
    for (j, i) in u.pages.iter().copied().enumerate() {
        assert_eq!(
            &u.data[j * 4096..j * 4096 + 4096],
            &w.scene().bytes()[i * 4096..i * 4096 + 4096]
        );
    }
    mail.take(&mut u);
    assert!(u.data.is_empty());
}

#[test]
fn coalesced_page_keeps_its_first_wait_time_and_latest_bytes() {
    let mut w = Sandbox::new(11, 2, true).unwrap();
    let mut mail = Mail::new(w.scene());
    let mut ids: Vec<_> = (0..512).collect();
    // 先找出真實爆破會修改的頁，測定上限後下一幀也要取得新資料。
    let mut preview = Sandbox::new(11, 2, true).unwrap();
    preview
        .step_fixed_30hz(1, LiveInput::Fire([3864, 127, 3580], [3864, 0, 3580]))
        .unwrap();
    let page = preview.dirty()[0];
    if page < 512 {
        ids[page] = 512;
    }
    ids.push(page);
    let range = page * 4096..(page + 1) * 4096;
    let original = w.scene().bytes()[range.clone()].to_vec();
    let begin = Instant::now();
    assert_eq!(
        mail.publish_scene(
            w.scene(),
            &ids,
            &[],
            Snap {
                tick: 1,
                ..Snap::initial()
            },
            begin
        ),
        (513, 0)
    );
    w.step_fixed_30hz(1, LiveInput::Fire([3864, 127, 3580], [3864, 0, 3580]))
        .unwrap();
    assert_eq!(
        mail.publish_scene(
            w.scene(),
            &ids,
            &[],
            Snap {
                tick: 7,
                ..Snap::initial()
            },
            begin
        ),
        (513, 6)
    );
    let mut u = Upload::new();
    mail.take(&mut u);
    assert_eq!(
        (u.pages.len(), u.uploaded_age, u.pending, u.oldest_age),
        (512, 6, 1, 6)
    );
    mail.take(&mut u);
    assert_eq!(u.pages, [page]);
    assert_ne!(u.data, original);
    assert_eq!(u.data, &w.scene().bytes()[range]);
    assert_eq!((u.uploaded_age, u.pending, u.oldest_age), (6, 0, 0));
}
