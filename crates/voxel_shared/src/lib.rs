/// Fixed simulation frequency in Hz.
pub const TICK_HZ: u32 = 30;
/// Unsigned dimensions of a voxel model in cells.
pub type ModelSize = glam::UVec3;
pub mod assets;
pub mod config;
pub mod material;
pub mod protocol;
