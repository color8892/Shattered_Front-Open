//! Generate one canonical M1-06 map. Never overwrite an earlier file.
#[path = "common/mods.rs"]
mod mods;
use std::{env, ffi::OsString, fs::File, io::Write, path::Path, process::ExitCode};
use voxel_sim::{map::Map, vox_loader::load_set};

const USAGE: &str = "usage: map_fixture <assets> <new-file.vmap> [workers] [--mod <name>]... [--hills|--district|--skyline|--estate|--rural|--paris|--tumble|--blocks file.vxh|--boulevard file.vxh]";

fn options(raw: &[OsString]) -> Result<(&[OsString], usize, Vec<String>), String> {
    let (args, mods) = mods::split(raw)?;
    if !(2..=3).contains(&args.len()) {
        return Err(USAGE.into());
    }
    let workers = match args.get(2) {
        Some(value) => value.to_str().ok_or(USAGE)?.parse().map_err(|_| USAGE)?,
        None => 8,
    };
    if !(1..=12).contains(&workers) {
        return Err("workers must be in 1..=12".into());
    }
    Ok((args, workers, mods))
}

fn run() -> Result<(), String> {
    let mut raw: Vec<_> = env::args_os().skip(1).collect();
    let boulevard = raw.len() >= 4 && raw[raw.len() - 2] == "--boulevard";
    let blocks = if boulevard || (raw.len() >= 4 && raw[raw.len() - 2] == "--blocks") {
        let file = raw.pop();
        raw.pop();
        file
    } else {
        None
    };
    let paris = raw.last().is_some_and(|s| s == "--paris");
    if paris {
        raw.pop();
    }
    let rural = raw.last().is_some_and(|s| s == "--rural");
    let tumble = raw.last().is_some_and(|s| s == "--tumble");
    if rural || tumble {
        raw.pop();
    }
    let estate = raw.last().is_some_and(|s| s == "--estate");
    if estate {
        raw.pop();
    }
    let skyline = raw.last().is_some_and(|s| s == "--skyline");
    if skyline {
        raw.pop();
    }
    let district = raw.last().is_some_and(|s| s == "--district");
    if district {
        raw.pop();
    }
    let hills = raw.last().is_some_and(|s| s == "--hills");
    if hills {
        raw.pop();
    }
    let (args, workers, mods) = options(&raw)?;
    let assets = load_set(Path::new(&args[0]), &mods)?;
    let mut map = if paris {
        Map::paris(&assets, workers)?
    } else {
        Map::fixture(&assets, workers)?
    };
    if rural {
        voxel_sim::map::nature::add_rural(&mut map)?;
    }
    if tumble {
        map.place_floors(4256, 4256, 64, 3)?;
    }
    if estate {
        for (x, z, w, levels, style) in [
            (4256, 4520, 96, 1, 1),
            (4256, 4256, 112, 2, 2),
            (4520, 4256, 128, 1, 3),
            (4520, 4048, 144, 2, 4),
        ] {
            map.place_secured(x, z, w, levels, style)?;
        }
    }
    if hills {
        voxel_sim::map::nature::add_cover(&mut map)?;
    }
    if district {
        map.add_district()?;
    }
    if skyline {
        map.add_skyline()?;
    }
    if let Some(file) = blocks {
        if std::fs::metadata(&file).map_err(|e| e.to_string())?.len() > 28000024 {
            return Err("model too large".into());
        }
        if boulevard {
            map.place_import(4256, 4256, std::fs::read(file).map_err(|e| e.to_string())?)?;
        } else {
            map.place_floors(4256, 4256, 128, 6)?;
            map.place_import(4520, 4260, std::fs::read(file).map_err(|e| e.to_string())?)?;
        }
    }
    let bytes = map.encode()?;
    let path = Path::new(&args[1]);
    let mut file = File::create_new(path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| e.to_string())?;
    println!(
        "workers={workers} chunks={} buildings={} palette_rules_hash={:016x} bytes={} path={}",
        map.chunk_count(),
        map.buildings().len(),
        map.palette_rules_hash(),
        bytes.len(),
        path.display()
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("map_fixture: {error}");
            ExitCode::FAILURE
        }
    }
}

#[test]
fn worker_count_stays_optional_before_mods() {
    for (rest, workers) in [(vec![], 8), (vec!["6"], 6)] {
        let args = ["assets", "map.vmap"]
            .into_iter()
            .chain(rest)
            .chain(["--mod", "冬季", "--mod", "local"])
            .map(OsString::from)
            .collect::<Vec<_>>();
        let (paths, n, mods) = options(&args).unwrap();
        assert_eq!(&paths[..2], &args[..2]);
        assert_eq!(n, workers);
        assert_eq!(mods, ["冬季", "local"]);
    }
    for n in ["0", "13", "abc", "--mod"] {
        assert!(options(&["assets", "map.vmap", n].map(OsString::from)).is_err());
    }
}
