//! M1 deterministic replay of the inspection actors and an immutable training map.
//! The map is read once per run. No editor operations enter the M1 input stream.
use crate::{
    map::Map,
    range::{Snapshot, World},
    vox_loader::AssetSet,
};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};
use voxel_shared::protocol::TickCommand;

/// Map and rules identity for matching a recording to its input files.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Identity {
    /// Digest of the canonical sparse terrain and ordered workshop instances.
    pub map_hash: u64,
    /// Palette and material rules, including the workshop model.
    pub palette_rules_hash: u64,
}

/// World used by the headless checks. The inspection commands act on their
/// own workshop, not on the terrain or the map's permanent workshops.
pub struct ReplayWorld {
    actors: World,
    map: Map,
    identity: Identity,
    sim_seed: u64,
}

fn map_digest(map: &Map) -> Result<u64, String> {
    // Encoded tiles are in stable row order. Encode from the live in-memory
    // state so full checks do not just read a cached input file checksum.
    let mut h = FxHasher::default();
    h.write(&map.encode()?);
    // The file only stores X/Z and rotation. Also check the reconstructed
    // elevation and footprint used by the simulation at runtime.
    for b in map.buildings() {
        (b.x, b.y, b.z, b.width, b.depth, b.rotation).hash(&mut h);
    }
    Ok(h.finish())
}

impl ReplayWorld {
    /// Rebuild both layers for a fresh run. Release the scene setup pool
    /// before creating the map's persistent worker pool.
    pub fn load(
        assets: &AssetSet,
        terrain: &[u8],
        workers: usize,
        sim_seed: u64,
    ) -> Result<Self, String> {
        let actors = World::new(assets, workers)?;
        let map = Map::decode(terrain, assets, workers)?;
        let identity = Identity {
            map_hash: map_digest(&map)?,
            palette_rules_hash: map.palette_rules_hash(),
        };
        Ok(Self {
            actors,
            map,
            identity,
            sim_seed,
        })
    }

    /// Stable identity derived from the decoded map and its active assets.
    pub fn identity(&self) -> Identity {
        self.identity
    }

    /// Terrain tile, placed map workshop and inspection chunk counts.
    pub fn counts(&self) -> (usize, usize, usize) {
        (
            self.map.chunk_count(),
            self.map.buildings().len(),
            self.actors.chunks().len(),
        )
    }

    /// Consume exactly one tick's input in the recorded order.
    pub fn step_fixed_30hz(
        &mut self,
        tick: u64,
        commands: &[TickCommand],
    ) -> Result<Snapshot, &'static str> {
        self.actors.step_fixed_30hz(tick, commands)
    }

    fn digest(&self, map_hash: u64, actor_hash: u64) -> u64 {
        let mut h = FxHasher::default();
        (
            self.sim_seed,
            self.map.palette_rules_hash(),
            map_hash,
            actor_hash,
        )
            .hash(&mut h);
        h.finish()
    }

    /// Use the static map digest and dirty-placement cache on the tick path.
    pub fn state_hash(&self) -> u64 {
        self.digest(self.identity.map_hash, self.actors.state_hash())
    }

    /// Audit every sparse tile, workshop placement and model voxel independently.
    pub fn state_hash_full(&self) -> Result<u64, String> {
        Ok(self.digest(map_digest(&self.map)?, self.actors.state_hash_full()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        map::{Brush, Tool},
        vox_loader::load_set,
    };
    use std::path::Path;

    #[test]
    fn full_rebuild_detects_modified_map_and_seed_is_authoritative() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = load_set(&root, &[]).unwrap();
        let bytes = Map::new(&assets, 1).unwrap().encode().unwrap();
        let mut w = ReplayWorld::load(&assets, &bytes, 1, 7).unwrap();
        assert_eq!(w.state_hash(), w.state_hash_full().unwrap());
        let a = w.state_hash();
        w.sim_seed += 1;
        assert_ne!(a, w.state_hash());
        w.map
            .apply(Brush {
                x: 123,
                z: 456,
                radius: 5,
                strength: 2,
                tool: Tool::Raise,
            })
            .unwrap();
        assert_ne!(w.state_hash(), w.state_hash_full().unwrap());
    }
}
