use super::*;

fn assets() -> AssetSet {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut set = crate::vox_loader::load_set(&root, &[]).unwrap();
    set.materials.clear();
    set.building = Model {
        size: [3, 2, 2],
        cells: (38..50).collect(),
    };
    set
}

fn brush(x: u32, z: u32, tool: Tool) -> Brush {
    Brush {
        x,
        z,
        radius: 1,
        strength: 9,
        tool,
    }
}

#[test]
fn clip_boundaries_protect_base_and_release_default_tiles() {
    let mut m = Map::new(&assets(), 1).unwrap();
    assert_eq!(m.chunk_count(), 0);
    assert_eq!(m.voxel(SIDE, 0, 0), AIR);
    assert_eq!(m.voxel(0, HEIGHT, 0), AIR);
    assert_eq!(m.voxel(SIDE - 1, 0, SIDE - 1), BEDROCK);
    assert_eq!(m.voxel(0, 63, 0), DIRT);
    assert_eq!(m.voxel(0, 64, 0), GRASS);
    assert_eq!(m.voxel(0, 65, 0), AIR);
    assert_eq!(m.apply(brush(0, 0, Tool::Paint(SAND))).unwrap(), 3);
    assert_eq!(m.chunk_count(), 1);
    assert_eq!(m.column(1, 1), FLAT);
    m.apply(brush(0, 0, Tool::Paint(GRASS))).unwrap();
    assert_eq!(m.chunk_count(), 0);
    for (tool, height) in [(Tool::Lower, 1), (Tool::Raise, 511)] {
        m.apply(Brush {
            strength: 512,
            ..brush(0, 0, tool)
        })
        .unwrap();
        assert_eq!(m.column(0, 0).height, height);
        assert_eq!(m.voxel(0, 0, 0), BEDROCK);
    }
    for invalid in [
        brush(SIDE, 0, Tool::Raise),
        brush(0, 0, Tool::Paint(0)),
        brush(0, 0, Tool::Paint(1)),
        brush(0, 0, Tool::Paint(38)),
        Brush {
            radius: 0,
            ..brush(0, 0, Tool::Smooth)
        },
        Brush {
            strength: 513,
            ..brush(0, 0, Tool::Smooth)
        },
    ] {
        assert!(m.apply(invalid).is_err());
    }
    // The raised terrain is unchanged, but the workshop now crosses into sparse air.
    m.place(1, 1, 0).unwrap();
    assert_eq!(m.buildings()[0].y, TERRAIN_HEIGHT);
    let loaded = Map::decode(&m.encode().unwrap(), &assets(), 8).unwrap();
    let grid = bricks::BrickMap::build_near(&loaded, [1, 1], 32).unwrap();
    assert_eq!(grid.voxel(0, 512, 0), 38);
    assert_eq!(grid.voxel(0, 513, 0), 41);
    assert_eq!(grid.voxel(0, 514, 0), AIR);
    assert!(m.place(1, 1, 0).is_err());
}

#[test]
fn simultaneous_smoothing_and_bounded_history() {
    let mut m = Map::new(&assets(), 1).unwrap();
    m.apply(brush(15, 15, Tool::Raise)).unwrap();
    assert_eq!(m.chunk_count(), 3);
    assert_eq!(m.column(15, 15).height, 73);
    assert_eq!(m.column(16, 15).height, 65);
    m.apply(brush(15, 15, Tool::Smooth)).unwrap();
    assert_eq!(m.column(15, 15).height, 65);
    assert!(m.undo());
    assert_eq!(m.column(15, 15).height, 73);
    assert!(m.redo());
    for _ in 0..17 {
        m.apply(brush(20, 20, Tool::Raise)).unwrap();
    }
    for _ in 0..16 {
        assert!(m.undo());
    }
    assert!(!m.undo());
    assert_eq!(m.column(20, 20).height, 73);
    m.apply(brush(20, 20, Tool::Paint(ASPHALT))).unwrap();
    assert!(!m.redo());
}

#[test]
fn workshop_rotation_roof_and_atomic_failures() {
    let mut m = Map::new(&assets(), 1).unwrap();
    m.apply(brush(15, 15, Tool::Raise)).unwrap();
    let id = m.place(16, 16, 0).unwrap();
    assert_eq!(m.buildings()[id].y, 74);
    assert_eq!(m.voxel(16, 72, 16), GRAVEL);
    assert_eq!(m.voxel(15, 74, 15), 38);
    assert_eq!(
        m.surface(15, 15),
        Column {
            height: 75,
            material: 41
        }
    );
    assert_eq!(m.apply(brush(16, 16, Tool::Lower)).unwrap(), 1);
    assert_eq!(m.column(16, 16), FLAT);
    assert!(m.place(17, 15, 0).is_err());
    assert!(m.place(4000, 4000, 4).is_err());
    m.rotate(id).unwrap();
    assert_eq!(m.voxel(16, 74, 15), 38);
    assert_eq!(m.building_at(17, 15), None);
    assert_eq!(m.building_at(15, 17), Some(id));
    assert!(m.undo());
    assert_eq!(m.voxel(15, 74, 15), 38);
    assert!(m.redo());
    let edge = m.place(SIDE - 1, SIDE - 2, 1).unwrap();
    assert!(m.rotate(edge).is_err());
    assert_eq!(m.buildings()[edge].rotation, 1);
    assert!(m.undo());
    assert_eq!(m.building_at(SIDE - 1, SIDE - 1), None);
    assert!(m.redo());
    assert_eq!(m.building_at(SIDE - 1, SIDE - 1), Some(edge));
}

#[test]
fn worker_independent_canonical_round_trip() {
    let assets = assets();
    let save = |workers| {
        let mut map = Map::new(&assets, workers).unwrap();
        for tool in [Tool::Raise, Tool::Paint(GRAVEL), Tool::Smooth] {
            map.apply(Brush {
                radius: 64,
                ..brush(4000, 4000, tool)
            })
            .unwrap();
        }
        map.place(4300, 4300, 3).unwrap();
        map.encode().unwrap()
    };
    let bytes = save(1);
    assert_eq!(bytes, save(8));
    let mut map = Map::decode(&bytes, &assets, 2).unwrap();
    assert_eq!(map.encode().unwrap(), bytes);
    assert_eq!(map.column(4000, 4000).material, GRAVEL);
    assert_eq!(map.buildings()[0].rotation, 3);
    assert!(!map.undo() && !map.redo());
}

#[test]
fn rejects_corrupt_headers_truncation_and_asset_drift() {
    let mut assets = assets();
    let mut map = Map::new(&assets, 1).unwrap();
    map.apply(brush(15, 15, Tool::Paint(ROCK))).unwrap();
    let bytes = map.encode().unwrap();
    for (at, expected) in [
        (0, "magic"),
        (8, "version"),
        (10, "codec"),
        (11, "tile"),
        (12, "dimensions"),
        (16, "dimensions"),
        (20, "dimensions"),
        (24, "scale"),
        (26, "palette_rules_hash"),
        (40, "checksum"),
    ] {
        let mut data = bytes.clone();
        data[at] ^= 1;
        assert!(Map::decode(&data, &assets, 1).is_err_and(|e| e.contains(expected)));
    }
    for size in [0, 7, 26, 39, bytes.len() - 1] {
        assert!(Map::decode(&bytes[..size], &assets, 1).is_err());
    }
    assets.material_palette[2].rgb_roughness[0] ^= 1;
    assert!(Map::decode(&bytes, &assets, 1).is_err());
    assets.material_palette[2].rgb_roughness[0] ^= 1;
    assets.building.cells[0] = 52;
    assert!(Map::decode(&bytes, &assets, 1).is_err());
    assets.building.cells[0] = 38;
    assets
        .materials
        .entry(2)
        .or_default()
        .insert("_rough".into(), "0.5".into());
    assert!(Map::decode(&bytes, &assets, 1).is_err());
}
