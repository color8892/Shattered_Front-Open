//! Tick-addressed inputs for the M1 inspection scene.

/// Authoritative actions. Camera and presentation settings are view-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimCommand {
    /// Stop or start the vehicle on the prescribed route.
    ToggleDrive,
    /// Remove or restore the fixture to exercise dirty chunk publication.
    ToggleBuilding,
    /// Request a relative change in 15° increments, independently of the hull.
    TurnTurret(i8),
    /// Return the barrel to point along the hull.
    CenterTurret,
    /// Restore the scene without rewinding the simulation clock.
    Reset,
}

/// Commands with the same tick execute in input order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TickCommand<C = SimCommand> {
    /// One-based simulation tick at which this command takes effect.
    pub tick: u64,
    /// Change to apply before movement.
    pub cmd: C,
}
