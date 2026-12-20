//! Optional instrumentation hooks. The caller owns all clocks and output.
//! No observations made here are ever read back by simulation rules.

/// Boundaries on the ordered simulation thread.
#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Stage {
    TerrainReady,
    UnitsReady,
    Dispatch,
    Joined,
    Observed,
}

/// Worker timestamps are opaque to the simulation, including their units.
pub trait Recorder: Sync {
    type Mark;
    fn boundary(&self, stage: Stage);
    fn begin(&self) -> Self::Mark;
    fn done(&self, mark: Self::Mark, worker: usize, pairs: usize);
}

/// Default zero-sized sink for gameplay and replay.
pub struct Silent;
impl Recorder for Silent {
    type Mark = ();
    fn boundary(&self, _: Stage) {}
    fn begin(&self) {}
    fn done(&self, _: (), _: usize, _: usize) {}
}
