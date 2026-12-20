use super::*;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

#[test]
fn original_geometry_and_materials() {
    let set = load_set(&root(), &[]).unwrap();
    assert_eq!(set.material_palette[0].rgb_roughness, [0; 4]);
    assert_eq!(
        set.material_palette[74].rgb_roughness,
        [0x19, 0x38, 0x42, 40]
    );
    assert_eq!(set.materials[&74]["_type"], "_glass");
    assert_eq!(set.materials[&112]["_metal"], "0.42");
    assert_eq!(set.building.size, [56, 60, 48]);
    assert_eq!(set.tank.size, [28, 24, 80]);
    for model in [&set.tank, &set.building] {
        assert!(
            model
                .cells
                .iter()
                .all(|id| *id == 0 || set.materials.contains_key(id))
        );
    }
    assert_eq!(set.tank.cells[13 + 28 * (15 + 24 * 79)], 120);
    for x in [22, 34] {
        assert_eq!(set.building.cells[x + 56 * (8 + 60 * 47)], 163);
    }
    for z in 43..=47 {
        for y in 2..=17 {
            for x in 24..=31 {
                assert_eq!(
                    set.building.cells[x + 56 * (y + 60 * z)],
                    0,
                    "doorway {x},{y},{z}"
                );
            }
        }
    }
    assert_eq!(set.building.cells[27 + 56 * (8 + 60 * 25)], 0);
}

fn copy_rules(temp: &Path) {
    let dir = temp.join("base/config");
    fs::create_dir_all(&dir).unwrap();
    fs::copy(
        root().join("base/config/materials.ron"),
        dir.join("materials.ron"),
    )
    .unwrap();
}

fn chunk(bytes: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    bytes.extend(name);
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend([0; 4]);
    bytes.extend(data);
    let length = bytes.len() as u32 - 20;
    bytes[16..20].copy_from_slice(&length.to_le_bytes());
}

fn sample(cells: &[[u8; 4]]) -> Vec<u8> {
    let mut bytes = b"VOX \x96\0\0\0MAIN\0\0\0\0\0\0\0\0".to_vec();
    chunk(&mut bytes, b"SIZE", &[2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0]);
    let mut data = (cells.len() as u32).to_le_bytes().to_vec();
    data.extend(cells.as_flattened());
    chunk(&mut bytes, b"XYZI", &data);
    chunk(&mut bytes, b"RGBA", &[19; 1024]);
    bytes
}

#[test]
fn non_cubic_orientation_and_endpoint_ids() {
    let decoded = decode(&sample(&[[0, 2, 0, 1], [1, 0, 3, 255]])).unwrap();
    assert_eq!(decoded.model.size, [2, 4, 3]);
    assert_eq!(decoded.model.cells[0], 1);
    assert_eq!(decoded.model.cells[23], 255);
    assert_eq!(decoded.model.cells.iter().filter(|&&i| i != 0).count(), 2);
}

#[test]
fn reject_hierarchies_zero_out_of_bounds_duplicates_and_truncation() {
    for cells in [
        vec![[0, 0, 0, 0]],
        vec![[2, 0, 0, 1]],
        vec![[0, 3, 0, 1]],
        vec![[1, 1, 1, 1]; 2],
    ] {
        assert!(decode(&sample(&cells)).is_err());
    }
    let mut file = sample(&[[0, 0, 0, 1]]);
    assert!(decode(&file[..file.len() - 1]).is_err());
    chunk(&mut file, b"nTRN", &[]);
    assert!(preflight(&file).unwrap_err().contains("hierarchy"));
}

#[test]
fn override_priority_and_palette_validation() {
    let temp = std::env::temp_dir().join(format!("voxel_m1_assets_{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    copy_rules(&temp);
    for dir in ["base/vox", "mods/one/vox", "mods/two/vox"] {
        fs::create_dir_all(temp.join(dir)).unwrap();
    }
    for name in ["master_palette", "building_test", "tank_test"] {
        fs::write(
            temp.join(format!("base/vox/{name}.vox")),
            sample(&[[0, 2, 0, 2]]),
        )
        .unwrap();
    }
    let tank = |id| {
        let mut bytes = sample(&[[0, 79, 0, id]]);
        bytes[32..44].copy_from_slice(&[28, 0, 0, 0, 80, 0, 0, 0, 24, 0, 0, 0]);
        bytes
    };
    fs::write(temp.join("mods/one/vox/tank_test.vox"), tank(3)).unwrap();
    let file = temp.join("mods/two/vox/tank_test.vox");
    let mut data = tank(4);
    fs::write(&file, &data).unwrap();
    let mods = ["one".to_string(), "two".to_string()];
    let loaded = load_set(&temp, &mods).unwrap();
    assert_eq!(loaded.material_palette[1].rgb_roughness, [19, 19, 19, 204]);
    assert_eq!(loaded.building.cells[0], 2);
    assert_eq!(loaded.tank.cells[0], 4);
    // First RGBA byte is offset 76 in this one-voxel fixture.
    data[76 + 4 * 73] ^= 1;
    fs::write(&file, data).unwrap();
    assert!(
        load_set(&temp, &mods)
            .unwrap_err()
            .contains("palette index 74 ")
    );
    assert!(
        load_set(&temp, &[])
            .unwrap_err()
            .contains("tank_test.vox: XYZ")
    );
    let building = temp.join("mods/one/vox/building_test.vox");
    for id in [1, 136, 164, 224, 255] {
        fs::write(&building, sample(&[[0, 2, 0, id]])).unwrap();
        let err = load_set(&temp, &mods[..1]).unwrap_err();
        assert!(err.contains(&format!("building_test.vox: reserved material index {id}")));
    }
    for offset in [32, 36, 40] {
        let mut oversized = sample(&[[0, 2, 0, 2]]);
        oversized[offset] = 81;
        fs::write(&building, oversized).unwrap();
        assert!(
            load_set(&temp, &mods[..1])
                .unwrap_err()
                .contains("building_test.vox: XYZ")
        );
    }
    for invalid in ["", "..", "../one", "one\\two", "C:root", "foo."] {
        assert!(
            load_set(&temp, &[invalid.into()])
                .unwrap_err()
                .contains("mod name")
        );
    }
    fs::remove_file(&building).unwrap();
    // Oversized winning files fail before allocating their payload or parsing the header.
    fs::File::create(&file)
        .unwrap()
        .set_len(VOX_LIMIT + 1)
        .unwrap();
    let error = load_set(&temp, &mods).unwrap_err();
    assert!(error.contains("tank_test.vox") && error.contains("128 MiB"));
    fs::remove_dir_all(temp).unwrap();
}

fn vox(name: &str) -> Vec<u8> {
    fs::read(root().join("base/vox").join(name)).unwrap()
}

#[test]
fn articulated_zero_pose_matches_every_original_voxel() {
    let assets = load_set(&root(), &[]).unwrap();
    let original = decode(&vox("tank_test.vox")).unwrap();
    assert_eq!(assets.tank, original.model);
    assert_eq!(assets.hull.size, TANK_SIZE);
    assert_eq!(assets.turret.size, TANK_SIZE);
    for (i, &color) in assets.tank.cells.iter().enumerate() {
        let y = i / 28 % 24;
        let expected = if y < 13 { (color, 0) } else { (0, color) };
        assert_eq!(
            (assets.hull.cells[i], assets.turret.cells[i]),
            expected,
            "cell {i}"
        );
    }
    let scene = assets.tank_scene.as_ref().unwrap();
    assert_eq!(scene.models.len(), 5);
    assert_eq!(scene.nodes.len(), 14);
    assert_eq!(scene.nodes[&9], Node::Group(vec![10, 12]));
    assert!(matches!(
        &scene.nodes[&6],
        Node::Transform {
            local: Transform {
                rotation: [[-1, 0, 0], [0, 1, 0], [0, 0, -1]],
                ..
            },
            ..
        }
    ));
    assert!(
        matches!(&scene.nodes[&8],Node::Transform{name,local:Transform{translation:[0,13,2],..},child:9} if name=="turret")
    );
    assert!(
        matches!(&scene.nodes[&12],Node::Transform{name,local:Transform{translation:[0,3,15],..},child:13} if name=="barrel")
    );
    assert_eq!(
        scene.nodes[&13],
        Node::Shape {
            model: 4,
            pivot: [3, 3, 35]
        }
    );
    assert_eq!(assets, load_set(&root(), &[]).unwrap());
}

#[test]
fn reject_corrupt_transform_and_graph() {
    let bytes = vox("tank_parts.vox");
    for (needle, replacement, error) in [
        ("0 -2 13", "0 -3 13", "pivot"),
        ("0 -2 13", "x -2 13", "translation"),
        ("0 -15 3", "0 -16 3", "outside"),
        ("0 -15 3", "0 -14 3", "overlapping"),
        ("_r\x02\0\0\x0052", "_r\x02\0\0\x0055", "rotation"),
        ("track_r", "track_l", "duplicate"),
        ("barrel", "absent", "missing tank part"),
    ] {
        let mut input = bytes.clone();
        let offset = input
            .windows(needle.len())
            .position(|w| w == needle.as_bytes())
            .unwrap();
        input[offset..offset + needle.len()].copy_from_slice(replacement.as_bytes());
        let Err(reason) = decode(&input) else {
            panic!("accepted {replacement}")
        };
        assert!(reason.contains(error), "{replacement} yielded {reason}");
    }
    let mut scene = load_set(&root(), &[]).unwrap().tank_scene.unwrap();
    for (child, expected) in [(0, "cycle"), (4, "shared"), (99, "missing")] {
        scene.nodes.insert(1, Node::Group(vec![2, 4, 6, 8, child]));
        assert!(scene.assemble().unwrap_err().contains(expected));
    }
    scene.nodes.insert(1, Node::Group(vec![2, 4, 6]));
    assert!(scene.assemble().unwrap_err().contains("unreachable"));
}

#[test]
fn later_flat_mod_disables_joint_and_valid_rig_restores_it() {
    let temp = std::env::temp_dir().join(format!("voxel_m107_assets_{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    copy_rules(&temp);
    let base = temp.join("base/vox");
    let flat = temp.join("mods/flat/vox");
    let both = temp.join("mods/both/vox");
    for path in [&base, &flat, &both] {
        fs::create_dir_all(path).unwrap();
    }
    for file in ["master_palette.vox", "building_test.vox", "tank_parts.vox"] {
        fs::write(base.join(file), vox(file)).unwrap();
    }
    for dir in [&flat, &both] {
        fs::write(dir.join("tank_test.vox"), vox("tank_test.vox")).unwrap();
    }
    let rig = both.join("tank_parts.vox");
    let mut bytes = vox("tank_parts.vox");
    fs::write(&rig, &bytes).unwrap();
    let mods = ["flat".to_string(), "both".to_string()];
    let legacy = load_set(&temp, &mods[..1]).unwrap();
    assert_eq!(legacy.hull, legacy.tank);
    assert!(legacy.tank_scene.is_none() && legacy.turret.cells.iter().all(|&c| c == 0));
    assert!(load_set(&temp, &mods).unwrap().tank_scene.is_some());
    let i = bytes
        .windows(8)
        .position(|w| w == b"RGBA\0\x04\0\0")
        .unwrap()
        + 12
        + 4 * 89;
    bytes[i] ^= 1;
    fs::write(&rig, &bytes).unwrap();
    assert!(
        load_set(&temp, &mods)
            .unwrap_err()
            .contains("tank_parts.vox: palette index 90 ")
    );
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn material_palette_follows_the_sheet_and_keeps_the_m1_appearance() {
    use voxel_shared::material::{MaterialEntry, Rha};

    let p = load_set(&root(), &[]).unwrap().material_palette;
    assert_eq!(size_of::<MaterialEntry>(), 16);
    assert_eq!(p.rules_digest(), BASE_RULES_DIGEST);
    assert_eq!(p.digest(), 0xae25_286f_6558_8831);
    for id in 0..=u8::MAX {
        let reserved = matches!(id, 136..=143 | 164..=175 | 224..=255);
        assert_eq!(p.is_reserved(id), reserved);
        assert_eq!(p.is_destructible(id), id > 1 && !reserved);
        assert_eq!(p.properties(id).is_none(), reserved);
    }
    assert_eq!(p[1].hardness, 255);
    assert_eq!(p.properties(1).unwrap().rha_mm, Rha::Unbreakable);
    assert_eq!(p[9].hardness, 40);
    assert_eq!(p[10].hardness, 35);
    assert_eq!(p[33].scorched_variant, 2);
    assert!(!p[74].can_ignite());
    assert_eq!(p[74].scorched_variant, 0);
    let wood = p[60];
    assert!(wood.can_ignite());
    assert_eq!(
        (wood.ignition_temp, wood.fuel, wood.heat_output),
        (300, 200, 150)
    );
    assert_eq!(p.properties(67).unwrap().max_span_voxels, Some(16));
    assert_eq!(p.properties(144).unwrap().rha_mm, Rha::Mm(0.5));
    for (id, target) in [
        (95, 200),
        (103, 202),
        (111, 204),
        (119, 206),
        (127, 208),
        (131, 210),
    ] {
        assert_eq!(p[id].scorched_variant, target);
        assert_eq!(
            p.properties(id).unwrap().rha_mm,
            p.properties(target).unwrap().rha_mm
        );
    }
    assert_eq!(
        p.properties(207).unwrap().rha_mm,
        Rha::Composite {
            kinetic: 200.,
            chemical: 350.
        }
    );
    for (id, blood) in [(2, 218), (38, 220), (152, 222)] {
        assert_eq!(p[id].hardness, p[blood].hardness);
        let (a, b) = (p.properties(id).unwrap(), p.properties(blood).unwrap());
        assert_eq!(a.rha_mm, b.rha_mm);
        assert_eq!(a.density_kg_m3, b.density_kg_m3);
        assert_eq!(a.max_span_voxels, b.max_span_voxels);
    }
}

#[test]
fn strict_material_overrides_preserve_order_and_report_the_winning_file() {
    let temp = std::env::temp_dir().join(format!("voxel_m201_palette_{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    copy_rules(&temp);
    let config = temp.join("mods/steel/config");
    fs::create_dir_all(&config).unwrap();
    let layers = Layers::new(&temp, &["steel".into()]).unwrap();
    let load = || MaterialTable::load(&layers, [[0; 4]; 256]);
    let original = load().unwrap();
    let file = config.join("materials.ron");
    let source = fs::read_to_string(temp.join("base/config/materials.ron")).unwrap();
    let air = source.find("        (indices: (0, 0)").unwrap();
    let rock = source.find("        (indices: (1, 1)").unwrap();
    let soil = source.find("        (indices: (2, 9)").unwrap();
    let swapped = [
        &source[..air],
        &source[rock..soil],
        &source[air..rock],
        &source[soil..],
    ]
    .concat();
    fs::write(&file, swapped).unwrap();
    assert_eq!(load().unwrap().rules_digest(), original.rules_digest());
    fs::write(&file, source.replacen("hardness: 35", "hardness: 43", 1)).unwrap();
    let updated = load().unwrap();
    assert_eq!(updated[13].hardness, 43);
    assert_ne!(original.rules_digest(), updated.rules_digest());
    assert_eq!(original.rgb_roughness(), updated.rgb_roughness());

    for (from, to, reason) in [
        ("format_version: 1", "format_version: 0", "format_version"),
        ("hardness: 255", "hardness: 254", "M01"),
        ("hardness: 0", "hardness: 1", "M00"),
        ("(136, 143)", "(136, 142)", "index 143"),
        ("(164, 175)", "(164, 176)", "index 176"),
        ("(224, 255)", "(255, 224)", "reversed"),
        ("(2, 9)", "(2, 10)", "index 10"),
        ("M02", "M03", "indices 2..=9"),
        (
            "scorched_variant: 176",
            "scorched_variant: 224",
            "224 at index 2",
        ),
        (
            "scorched_variant: 176",
            "scorched_variant: 1",
            "1 at index 2",
        ),
        (
            "scorched_variant: 176",
            "scorched_variant: 218",
            "218 at index 2",
        ),
        (
            "scorched_variant: 200",
            "scorched_variant: 202",
            "202 at index 88",
        ),
        ("kinetic: 200.0", "kinetic: 201.0", "RHA mismatch"),
        ("Mm(10.0)", "Mm(-1.0)", "invalid RHA"),
        (
            "Composite(kinetic: 200.0, chemical: 350.0)",
            "Mm(200.0)",
            "invalid RHA",
        ),
        ("hardness: 35", "hardness: 256", ""),
        ("fuel: 40", "fuel: 300", ""),
        ("ignition_temp: None, ", "", "ignition_temp"),
        ("max_span_voxels: None", "unknown: None", "unknown"),
    ] {
        assert!(source.contains(from));
        fs::write(&file, source.replacen(from, to, 1)).unwrap();
        let err = load().unwrap_err();
        assert!(
            err.contains("materials.ron") && err.contains("steel") && err.contains(reason),
            "{from}: {err}"
        );
    }
    fs::remove_dir_all(temp).unwrap();
}
