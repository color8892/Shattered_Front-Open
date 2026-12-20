//! Optional terrain for a copy of the standard training map.
//! Use the same columns as movement, visibility, demolition and the map codec.
mod rural;
use super::{Brush, GRASS, GRAVEL, Map, ROCK, Tool};
pub use rural::add_rural;
pub(super) use rural::install_rural;

/// Apply once to a newly generated fixture before serializing it.
/// The two mirrored approaches have identical amounts of cover.
pub fn add_cover(map: &mut Map) -> Result<(), String> {
    if map.column(4147, 4133).material == ROCK {
        return Err("natural cover is already present".into());
    }
    // dx, dz, radius, extra height, surface. Broad banks support a
    // staggered spine of outcrops. Leave the central crossroads clear.
    const MOUNDS: [(u32, u32, u32, u16, u8); 12] = [
        (146, 154, 39, 7, GRASS + 2),
        (112, 161, 32, 6, GRASS + 1),
        (177, 157, 25, 5, GRASS + 4),
        (147, 133, 14, 9, GRAVEL),
        (147, 133, 9, 8, ROCK),
        (138, 141, 7, 7, ROCK + 1),
        (156, 136, 6, 5, ROCK + 3),
        (113, 163, 9, 6, ROCK + 1),
        (65, 54, 13, 4, GRASS + 2),
        (61, 57, 6, 6, ROCK + 2),
        (64, 56, 4, 3, ROCK),
        (84, 52, 7, 3, GRAVEL + 1),
    ];
    for sx in [-1, 1] {
        for sz in [-1, 1] {
            for (dx, dz, radius, strength, material) in MOUNDS {
                let x = (4000 + sx * dx as i32) as u32;
                let z = (4000 + sz * dz as i32) as u32;
                let brush = Brush {
                    x,
                    z,
                    radius,
                    strength,
                    tool: Tool::Raise,
                };
                map.apply(brush)?;
                map.apply(Brush {
                    tool: Tool::Paint(material),
                    ..brush
                })?;
            }
        }
    }
    map.history.clear();
    map.redo.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banks_roundtrip_and_leave_training_lanes_open() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = crate::vox_loader::load_set(&root, &[]).unwrap();
        let build = |workers| {
            let mut map = Map::new(&assets, workers).unwrap();
            let flat = map.column(4000, 4000);
            add_cover(&mut map).unwrap();
            for i in 3800..=4200 {
                for d in [3968, 4000, 4032] {
                    assert_eq!(map.column(i, d), flat);
                    assert_eq!(map.column(d, i), flat);
                }
            }
            assert!(!map.undo());
            assert!(add_cover(&mut map).is_err());
            map.encode().unwrap()
        };
        let bytes = build(1);
        assert_eq!(bytes, build(8));
        let map = Map::decode(&bytes, &assets, 1).unwrap();
        let p = map.column(4147, 4133);
        assert_eq!(p, map.column(3853, 3867));
        assert!(p.height >= map.column(4000, 4000).height + 16);
        assert_eq!(map.voxel(4147, u32::from(p.height), 4133), ROCK);
    }
}
