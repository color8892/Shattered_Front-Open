//! Deterministic simulation kernel.

pub mod collapse;
pub mod physics;
pub mod probe;
pub mod structure;

/// Validates an in-memory VOX file and returns its model sizes in file order.
pub fn model_sizes(data: &[u8]) -> Result<Vec<voxel_shared::ModelSize>, &'static str> {
    let vox = dot_vox::load_bytes(data)?;
    Ok(vox
        .models
        .iter()
        .map(|m| voxel_shared::ModelSize::new(m.size.x, m.size.y, m.size.z))
        .collect())
}
/// Stable ordering is provided by the input model list.
pub fn dimensions_hash(sizes: &[voxel_shared::ModelSize]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    sizes.hash(&mut h);
    h.finish()
}
pub mod ballistics;
pub mod battle;
pub mod battlefield;
pub mod breach;
pub mod city;
pub mod cover;
pub mod damage;
pub mod decal;
pub mod destruction;
pub mod detection;
pub mod fixture;
pub mod flight;
pub mod formation;
pub mod integrated;
pub mod map;
pub mod movement;
pub mod navigation;
pub mod range;
pub mod raycast;
pub mod recon;
pub mod replay;
pub mod telemetry;
pub mod urban;
pub mod vox_loader;
