use super::*;

struct Fixture(PathBuf);
impl Fixture {
    fn new(id: &str) -> Self {
        let root = std::env::temp_dir().join(format!("voxel_m112_{id}_{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for layer in ["base", "mods/one", "mods/二"] {
            fs::create_dir_all(root.join(layer).join("cfg")).unwrap();
        }
        Self(root)
    }
    fn layers(&self) -> Layers {
        Layers::new(&self.0, &["one".into(), "二".into()]).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn layers_obey_explicit_order_for_all_paths_and_never_modify_base() {
    let root = Fixture::new("order");
    let layers = root.layers();
    let back = Layers::new(&root.0, &["二".into(), "one".into()]).unwrap();
    let base = Layers::new(&root.0, &[]).unwrap();
    assert_eq!(layers.resolve("maps/absent.vmap").unwrap(), None);
    assert!(layers.files("locale/absent.txt").unwrap().is_empty());
    for file in [
        "cfg/ui.txt",
        "cfg/vehicle.vox",
        "cfg/town.vmap",
        "cfg/rules.ron",
    ] {
        let order = ["base", "mods/one", "mods/二"].map(|d| root.0.join(d).join(file));
        for (i, path) in order.iter().enumerate() {
            fs::write(path, [i as u8]).unwrap();
        }
        assert_eq!(layers.files(file).unwrap(), order);
        assert_eq!(layers.resolve(file).unwrap().as_ref(), Some(&order[2]));
        assert_eq!(back.resolve(file).unwrap().as_ref(), Some(&order[1]));
        assert_eq!(base.resolve(file).unwrap(), layers.base_file(file).unwrap());
        assert_eq!(fs::read(&order[0]).unwrap(), [0]);
    }
}

#[test]
fn ron_inherits_absent_files_and_reports_bad_winning_layer() {
    let root = Fixture::new("ron");
    let layers = root.layers();
    let name = "cfg/rules.ron";
    assert!(layers.read_ron("cfg/other.txt").is_err());
    assert_eq!(layers.read_ron(name).unwrap(), None);
    fs::write(root.0.join("base").join(name), "(a: 1)").unwrap();
    let file = root.0.join("mods/one").join(name);
    fs::write(&file, "\u{feff}(b: 2)").unwrap();
    assert_eq!(
        layers.read_ron(name).unwrap(),
        Some((file, "(b: 2)".into()))
    );
    let winner = root.0.join("mods/二").join(name);
    fs::write(&winner, "(c: 3)").unwrap();
    assert_eq!(
        layers.read_ron(name).unwrap(),
        Some((winner.clone(), "(c: 3)".into()))
    );
    fs::write(&winner, [0xff]).unwrap();
    assert!(layers.read_ron(name).unwrap_err().contains('二'));
    fs::File::create(&winner)
        .unwrap()
        .set_len(RON_LIMIT + 1)
        .unwrap();
    assert!(layers.read_ron(name).unwrap_err().contains("exceeds"));
}

#[test]
fn reject_windows_aliases_and_noncanonical_paths_even_if_earlier_parts_are_absent() {
    let root = Fixture::new("paths");
    let layers = root.layers();
    assert!(
        Layers::new(&root.0, &["a/b".into()])
            .unwrap_err()
            .contains("mod name")
    );
    assert_eq!(layers.resolve("missing/a/b").unwrap(), None);
    assert!(layers.resolve("missing/a/../b").is_err());
    assert!(layers.resolve("missing/a/aux.txt/b").is_err());
    for name in [
        "", ".", "..", "one.", "one ", "a\\b", "c:", "a?", "a*", "nul", "aux.ron", "CONOUT$",
        "prn .txt", "COM¹", "lpt9", "n\0m", "a|b",
    ] {
        assert!(
            Layers::new(&root.0, &[name.into()])
                .unwrap_err()
                .contains("mod name"),
            "{name:?}"
        );
        assert!(
            layers.resolve(&format!("missing/{name}")).is_err(),
            "{name:?}"
        );
    }
    for path in [
        "../a",
        "/a",
        "a/./b",
        "a/b/",
        "a//b",
        "a/../b",
        "//server/share",
        "C:/file",
        "cfg/n:stream",
    ] {
        assert!(layers.files(path).is_err(), "{path}");
    }
    assert!(
        Layers::new(&root.0, &["missing".into()])
            .unwrap_err()
            .contains("missing")
    );
    fs::write(root.0.join("mods/one/maps"), "not a directory").unwrap();
    assert!(layers.resolve("maps/town.vmap").is_err());
    assert!(layers.base_file("cfg").is_err());
}

#[cfg(any(windows, unix))]
#[test]
fn redirected_directories_are_not_inherited() {
    let root = Fixture::new("link");
    let layers = root.layers();
    let original = root.0.join("base/cfg");
    let link = root.0.join("mods/one/alias");
    #[cfg(windows)]
    {
        if let Err(error) = std::os::windows::fs::symlink_dir(&original, &link) {
            // Creating links requires the Windows developer-mode privilege on some machines.
            if error.raw_os_error() == Some(1314) {
                return;
            }
            panic!("{error}");
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&original, &link).unwrap();
    assert!(
        layers
            .resolve("alias/rules.ron")
            .unwrap_err()
            .contains("redirected")
    );
}
