//! Absolute render deadlines. Simulation time belongs exclusively to Bridge.
use std::time::{Duration, Instant};

pub struct Pacer {
    pub next: Instant,
    period: Duration,
    ideal: Instant,
}
impl Pacer {
    pub fn new(start: Instant, fps: u32) -> Self {
        Self {
            next: start,
            ideal: start,
            period: if fps == 0 {
                Duration::ZERO
            } else {
                Duration::from_secs_f64(1.0 / f64::from(fps))
            },
        }
    }

    // OS redraw requests can also arrive on resize or window exposure.
    pub fn begin(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        // Amortize a short scheduling delay across several frames. Never
        // issue back-to-back renders to catch up after window suspension.
        if now - self.ideal >= self.period * 2 {
            self.ideal = now;
        }
        self.ideal += self.period;
        self.next = self.ideal.max(now + self.period * 7 / 8);
        true
    }
}

#[test]
fn deadlines_ignore_early_events_and_do_not_accumulate_jitter() {
    let t = Instant::now();
    for fps in [30, 60] {
        let mut p = Pacer::new(t, fps);
        for i in 0..fps * 180 {
            assert!(!p.begin(p.next - Duration::from_micros(1)));
            assert!(p.begin(
                t + Duration::from_secs_f64(f64::from(i) / f64::from(fps))
                    + Duration::from_millis(1)
            ));
        }
        assert!((p.next.duration_since(t).as_secs_f64() - 180.).abs() < 0.00001);
    }
}

#[test]
fn resume_without_replaying_missed_frames() {
    let t = Instant::now();
    let mut p = Pacer::new(t, 30);
    assert!(p.begin(t));
    let resumed = t + Duration::from_millis(200);
    assert!(p.begin(resumed));
    assert!(!p.begin(resumed + Duration::from_millis(30)));
    assert!(p.begin(resumed + Duration::from_millis(34)));
}

#[test]
fn one_late_wakeup_recovers_without_a_burst() {
    let start = Instant::now();
    let mut p = Pacer::new(start, 30);
    let mut now = start + Duration::from_millis(40);
    for _ in 0..12 {
        assert!(p.begin(now));
        assert!(p.next - now >= Duration::from_millis(29));
        now = p.next;
    }
    assert_eq!(now, start + p.period * 12);
}

#[test]
fn uncapped_has_no_render_delay() {
    let t = Instant::now();
    let mut p = Pacer::new(t, 0);
    assert!(p.begin(t));
    assert!(p.begin(t));
}
