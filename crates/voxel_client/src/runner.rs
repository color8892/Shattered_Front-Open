//! The event thread publishes input for the first unclaimed tick. The simulation
//! never waits for a frame, GPU submission, disk logging or screenshot.
use crate::demolition::Lane;
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use voxel_shared::{
    TICK_HZ,
    protocol::{SimCommand, TickCommand},
};
use voxel_sim::battle::Order;
use voxel_sim::range::{CIRCUIT, Snapshot, World, sample_commands};
use voxel_sim::{ballistics::Shot, destruction::VehiclePose};

const PERIOD: Duration = Duration::from_nanos(1_000_000_000 / TICK_HZ as u64);
const CAP: usize = 32;

#[derive(Clone, Copy)]
pub struct Frame {
    pub previous: Snapshot,
    pub current: Snapshot,
    pub published: Instant,
    pub dirty: bool,
    pub cpu: Duration,
    pub work: Duration,
    pub max_cpu: Duration,
    pub checks: [u64; 4],
    pub elapsed: Duration,
    pub applied: u64,
}
impl Frame {
    fn new(s: Snapshot) -> Self {
        Self {
            previous: s,
            current: s,
            published: Instant::now(),
            dirty: false,
            cpu: Duration::ZERO,
            work: Duration::ZERO,
            max_cpu: Duration::ZERO,
            checks: [0; 4],
            elapsed: Duration::ZERO,
            applied: 0,
        }
    }
    pub fn turret_yaw(&self, now: Instant) -> f32 {
        let a = self.previous.turret_deg;
        let b = self.current.turret_deg;
        if self.current.reset {
            return f32::from(b).to_radians();
        }
        let t = (now.saturating_duration_since(self.published).as_secs_f32()
            / PERIOD.as_secs_f32())
        .min(1.);
        let delta = (b - a + 180).rem_euclid(360) - 180;
        (f32::from(a) + f32::from(delta) * t).to_radians()
    }
    fn advance(&mut self, s: Snapshot, now: Instant, cpu: Duration) {
        self.previous = self.current;
        self.current = s;
        self.dirty |= s.dirty;
        self.published = now;
        self.cpu = cpu;
        self.max_cpu = self.max_cpu.max(cpu);
    }
    /// Unwrap the one-step route across the circuit boundary. Reset snaps
    /// immediately. Delayed consumers clamp to the last published pose.
    pub fn phase(&self, now: Instant) -> f32 {
        let s = self.current;
        if s.reset || self.previous.phase == s.phase {
            return f32::from(s.phase);
        }
        let t = now.saturating_duration_since(self.published).as_secs_f32() / PERIOD.as_secs_f32();
        (f32::from(self.previous.phase) + t.min(1.0)) % f32::from(CIRCUIT)
    }
}
struct Exchange {
    frame: Frame,
    accepting: u64,
    pending: Vec<TickCommand>,
    shots: Vec<TickCommand<Shot>>,
    orders: Vec<TickCommand<Order>>,
    pose: Option<VehiclePose>,
    // None = retain, Some(None) = detach, Some(Some(_)) = new world.
    world_change: Option<Option<Box<Lane>>>,
    stop: bool,
    error: Option<&'static str>,
}
impl Exchange {
    fn post(&mut self, cmd: SimCommand) -> Result<(), String> {
        if self.pending.len() >= CAP {
            return Err("input queue full".into());
        }
        self.pending.push(TickCommand {
            tick: self.accepting,
            cmd,
        });
        Ok(())
    }
    fn claim(&mut self, batch: &mut Vec<TickCommand>) -> u64 {
        let tick = self.accepting;
        self.accepting += 1;
        batch.clear();
        std::mem::swap(&mut self.pending, batch);
        tick
    }
    fn consume(&mut self) -> Frame {
        let result = self.frame;
        self.frame.dirty = false;
        result
    }
}
pub struct Runner {
    shared: Arc<Mutex<Exchange>>,
    handle: Option<JoinHandle<()>>,
}
impl Runner {
    pub fn new(world: World, smoke: bool, lane: Option<Box<Lane>>) -> Result<Self, String> {
        let shared = Arc::new(Mutex::new(Exchange {
            frame: Frame::new(world.snapshot()),
            accepting: 1,
            pending: Vec::with_capacity(CAP),
            shots: Vec::with_capacity(CAP),
            world_change: None,
            pose: None,
            orders: Vec::with_capacity(CAP),
            stop: false,
            error: None,
        }));
        let stream = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .name("range-30hz".into())
            .spawn(move || {
                if let Err(e) = run(world, smoke, &stream, lane)
                    && let Ok(mut m) = stream.lock()
                {
                    m.error = Some(e);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            handle: Some(handle),
        })
    }
    pub fn post(&self, cmd: SimCommand) -> Result<(), String> {
        self.shared
            .lock()
            .map_err(|_| "input queue unavailable")?
            .post(cmd)
    }
    pub fn replace_world(&self, lane: Option<Box<Lane>>) -> Result<(), String> {
        let mut m = self.shared.lock().map_err(|_| "input queue unavailable")?;
        m.shots.clear();
        m.orders.clear();
        m.pose = None;
        m.world_change = Some(lane);
        Ok(())
    }
    pub fn order(&self, cmd: Order) -> Result<(), String> {
        let mut m = self.shared.lock().map_err(|_| "orders unavailable")?;
        let tick = m.accepting;
        if m.orders.len() >= CAP {
            // Each order replaces the previous order of the affected units.
            // Keep the most recent input during a burst instead of closing the session.
            m.orders.remove(0);
        }
        m.orders.push(TickCommand { tick, cmd });
        Ok(())
    }
    pub fn fire(&self, shot: Shot, pose: VehiclePose) -> Result<bool, String> {
        let mut m = self.shared.lock().map_err(|_| "input queue unavailable")?;
        if m.shots.len() >= CAP || m.pose.is_some_and(|old| old != pose) {
            return Ok(false);
        }
        m.pose = Some(pose);
        let tick = m.accepting;
        m.shots.push(TickCommand { tick, cmd: shot });
        Ok(true)
    }
    pub fn consume(&self) -> Result<Frame, String> {
        let mut mail = self.shared.lock().map_err(|_| "snapshot unavailable")?;
        if let Some(e) = mail.error {
            return Err(e.into());
        }
        if self.handle.as_ref().is_some_and(|h| h.is_finished()) && !mail.stop {
            return Err("simulation stopped unexpectedly".into());
        }
        Ok(mail.consume())
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        if let Ok(mut m) = self.shared.lock() {
            m.stop = true;
        }
        if let Some(h) = self.handle.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}

fn run(
    mut world: World,
    smoke: bool,
    shared: &Mutex<Exchange>,
    mut lane: Option<Box<Lane>>,
) -> Result<(), &'static str> {
    let mut shots = Vec::with_capacity(CAP);
    let mut orders = Vec::with_capacity(CAP);
    let mut inputs = Vec::with_capacity(CAP);
    let script = sample_commands();
    let start = Instant::now();
    let mut next = start + PERIOD;
    loop {
        while let Some(delay) = next.checked_duration_since(Instant::now()) {
            thread::park_timeout(delay);
            if shared.lock().map_err(|_| "closed")?.stop {
                return Ok(());
            }
        }
        let work_start = Instant::now();
        let (tick, change, pose) = {
            let mut m = shared.lock().map_err(|_| "closed")?;
            if m.stop {
                return Ok(());
            }
            shots.clear();
            orders.clear();
            std::mem::swap(&mut m.orders, &mut orders);
            std::mem::swap(&mut m.shots, &mut shots);
            (m.claim(&mut inputs), m.world_change.take(), m.pose.take())
        };
        if let Some(replacement) = change {
            lane = replacement;
        }
        if smoke {
            inputs.extend(script.iter().filter(|c| c.tick == tick).copied());
        }
        let begin = Instant::now();
        let s = world.step_fixed_30hz(tick, &inputs)?;
        if let Some(damage) = lane.as_mut() {
            damage.step(tick, &mut shots, pose, &mut orders)?;
        }
        let cpu = begin.elapsed();
        let check = if smoke && tick.is_multiple_of(30) {
            let h = world.state_hash();
            if h != world.state_hash_full() {
                return Err("full hash mismatch");
            }
            Some(h)
        } else {
            None
        };
        {
            let mut m = shared.lock().map_err(|_| "closed")?;
            let now = Instant::now();
            m.frame.advance(s, now, cpu);
            m.frame.elapsed = now.duration_since(start);
            m.frame.applied += inputs.len() as u64;
            if let Some(h) = check {
                m.frame.checks[(tick / 30 - 1) as usize] = h;
            }
            m.frame.work = work_start.elapsed();
            if smoke && tick == 120 {
                m.stop = true;
                return Ok(());
            }
        }
        next += PERIOD;
        let now = Instant::now();
        if now.saturating_duration_since(next) > PERIOD * 2 {
            next = now + PERIOD;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snap(tick: u64, phase: u16) -> Snapshot {
        Snapshot {
            tick,
            phase,
            turret_deg: 0,
            aim_deg: 0,
            driving: true,
            building: true,
            dirty: false,
            reset: false,
        }
    }
    #[test]
    fn turret_wraps_without_a_full_turn() {
        let t = Instant::now();
        let mut frame = Frame::new(snap(0, 0));
        frame.advance(
            Snapshot {
                turret_deg: 359,
                ..snap(1, 0)
            },
            t,
            Duration::ZERO,
        );
        assert!((frame.turret_yaw(t + PERIOD / 2).to_degrees() + 0.5).abs() < 0.001);
    }
    #[test]
    fn wrap_clamp_and_reset() {
        let t = Instant::now();
        let mut frame = Frame::new(snap(0, CIRCUIT - 1));
        frame.advance(snap(1, 0), t, Duration::ZERO);
        assert!((frame.phase(t + PERIOD / 2) - (f32::from(CIRCUIT) - 0.5)).abs() < 0.001);
        assert_eq!(frame.phase(t + PERIOD * 10), 0.);
        frame.advance(snap(2, 1), t, Duration::ZERO);
        frame.advance(
            Snapshot {
                reset: true,
                ..snap(3, 0)
            },
            t,
            Duration::ZERO,
        );
        assert_eq!(frame.phase(t), 0.);
    }
    #[test]
    fn posted_during_computation_targets_next_unclaimed_tick() {
        let mut m = Exchange {
            frame: Frame::new(snap(0, 0)),
            accepting: 1,
            pending: Vec::new(),
            shots: Vec::with_capacity(CAP),
            world_change: None,
            pose: None,
            orders: Vec::with_capacity(CAP),
            stop: false,
            error: None,
        };
        let mut batch = Vec::new();
        m.post(SimCommand::ToggleDrive).unwrap();
        assert_eq!(m.claim(&mut batch), 1);
        m.post(SimCommand::Reset).unwrap();
        assert_eq!(batch[0].tick, 1);
        assert_eq!(m.claim(&mut batch), 2);
        assert_eq!(batch[0].tick, 2);
        m.frame.advance(
            Snapshot {
                dirty: true,
                ..snap(1, 1)
            },
            Instant::now(),
            Duration::ZERO,
        );
        m.frame.advance(snap(2, 2), Instant::now(), Duration::ZERO);
        assert!(m.consume().dirty);
        assert!(!m.consume().dirty);
    }
}
