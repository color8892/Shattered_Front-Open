//! MagicaVoxel assets and static scene hierarchies. Call once at setup; no filesystem reads during ticks.
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use voxel_shared::assets::Layers;

mod palette;
mod scene;
pub use palette::{BASE_RULES_DIGEST, MaterialTable};
pub use scene::{Node, Scene, Transform};

/// 砲塔座圈中心，與 TANK_PIVOT 共用整車體素座標。
pub const TURRET_PIVOT: [f32; 3] = [14., 13., 30.];
const TANK_SIZE: [u32; 3] = [28, 24, 80];

/// Hull bottom centre in game voxels. The projecting barrel does not shift the turn centre.
pub const TANK_PIVOT: [f32; 3] = [14.0, 0.0, 28.0];

/// Dense right-handed Y-up cells. The X coordinate is contiguous.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub size: [u32; 3],
    pub cells: Vec<u8>,
}

/// Original MATL properties, keyed by one-based source material IDs.
pub type Materials = BTreeMap<u8, BTreeMap<String, String>>;

/// Decoded models and their common master palette.
#[derive(Debug, PartialEq)]
pub struct AssetSet {
    /// The sole appearance and material lookup, shared by all models.
    pub material_palette: MaterialTable,
    pub materials: Materials,
    pub building: Model,
    /// 零姿勢完整車輛。
    pub tank: Model,
    /// 車體、履帶與固定座圈。
    pub hull: Model,
    /// 砲塔與砲管。舊單體素材採全空格。
    pub turret: Model,
    /// 多模型原始節點、部件與相對變換，舊單體素材無場景。
    pub tank_scene: Option<Scene>,
}

// The accepted model volume allows up to 64 MiB of unique XYZI cells.
// Leave another 64 MiB for palettes, materials, multiple models and their scene graph.
const VOX_LIMIT: u64 = 128 * 1024 * 1024;

fn read_vox(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size > VOX_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "VOX file exceeds 128 MiB",
        ));
    }
    let mut bytes = vec![0; size as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn load(layers: &Layers, name: &str) -> Result<(Decoded, PathBuf), String> {
    let path = if name == "tank_parts.vox" {
        layers.resolve_preferred(&["vox/tank_parts.vox", "vox/tank_test.vox"])?
    } else {
        layers.resolve(&format!("vox/{name}"))?
    }
    .ok_or_else(|| format!("missing asset: {name}"))?;
    let actual = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid VOX filename")?;
    let bytes = read_vox(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let decoded = decode(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if decoded.rig.is_some() != (actual == "tank_parts.vox") {
        return Err(format!(
            "{}: scene hierarchy incompatible with asset type",
            path.display()
        ));
    }
    if actual == "tank_test.vox" && decoded.model.size != TANK_SIZE {
        return Err(format!(
            "{}: XYZ {:?} incompatible with pivot {TANK_PIVOT:?}; expected {TANK_SIZE:?}",
            path.display(),
            decoded.model.size
        ));
    }
    Ok((decoded, path))
}

/// Read `base/vox` and apply `mods/<name>/vox` in list order. Last matching file wins.
/// All three files must agree on colors and on declared material properties.
pub fn load_set(root: &Path, mods: &[String]) -> Result<AssetSet, String> {
    load_layers(&Layers::new(root, mods)?)
}

/// Decode and validate VOX assets using the same layer order as maps, locale and RON files.
pub fn load_layers(layers: &Layers) -> Result<AssetSet, String> {
    let (master, master_path) = load(layers, "master_palette.vox")?;
    let mut palette = master.rgba;
    for (id, c) in palette.iter_mut().enumerate().skip(1) {
        c[3] = match master
            .materials
            .get(&(id as u8))
            .and_then(|m| m.get("_rough"))
        {
            None => 204,
            Some(v) => {
                let r = v
                    .parse::<f32>()
                    .ok()
                    .filter(|r| r.is_finite())
                    .ok_or_else(|| {
                        format!("{}: invalid roughness at {id}", master_path.display())
                    })?;
                (r.clamp(0.0, 1.0) * 255.0) as u8
            }
        };
    }
    let material_palette = MaterialTable::load(layers, palette)?;
    let model = |name| {
        let (item, path) = load(layers, name)?;
        let name = path.display();
        if let Some(index) = item.rgba.iter().zip(&master.rgba).position(|(a, b)| a != b) {
            return Err(format!(
                "{name}: palette index {index} conflicts with {}",
                master_path.display()
            ));
        }
        for (id, props) in &item.materials {
            if master.materials.get(id) != Some(props) {
                return Err(format!(
                    "{name}: MATL {id} disagrees with {}",
                    master_path.display()
                ));
            }
        }
        if let Some(id) = item
            .model
            .cells
            .iter()
            .find(|&&id| id != 0 && !material_palette.is_destructible(id))
        {
            return Err(format!("{name}: reserved material index {id}"));
        }
        Ok((item, path))
    };
    // These dimensions apply to the preview circuit, not the VOX format.
    let (item, source) = model("building_test.vox")?;
    let building = item.model;
    if building.size.iter().any(|&n| n > 80) {
        return Err(format!(
            "{}: XYZ {:?} exceeds 80 voxels per axis",
            source.display(),
            building.size
        ));
    }
    let Decoded {
        model: tank, rig, ..
    } = model("tank_parts.vox")?.0;
    let (hull, turret, tank_scene) = match rig {
        Some((hull, turret, scene)) => (hull, turret, Some(scene)),
        None => (
            tank.clone(),
            Model {
                size: TANK_SIZE,
                cells: vec![0; tank.cells.len()],
            },
            None,
        ),
    };
    Ok(AssetSet {
        material_palette,
        materials: master.materials,
        building,
        tank,
        hull,
        turret,
        tank_scene,
    })
}

struct Decoded {
    rig: Option<(Model, Model, Scene)>,
    model: Model,
    rgba: [[u8; 4]; 256],
    materials: Materials,
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

// dot_vox tolerates unknown/malformed chunks and turns XYZI index 0 into
// palette entry 1. Preserve actual node IDs before the parser discards them.
#[derive(Debug, Default)]
struct Manifest {
    ids: Vec<u32>,
    models: usize,
    materials: usize,
}
fn preflight(bytes: &[u8]) -> Result<Manifest, &'static str> {
    if bytes.len() < 20
        || &bytes[..4] != b"VOX "
        || !matches!(word(&bytes[4..]), 150 | 200)
        || &bytes[8..12] != b"MAIN"
        || word(&bytes[12..]) != 0
        || word(&bytes[16..]) as usize != bytes.len() - 20
    {
        return Err("invalid VOX header or MAIN length");
    }
    let mut info = Manifest::default();
    let (mut size, mut pack, mut rgba, mut volume) = (false, None, false, 0usize);
    let mut rest = &bytes[20..];
    while !rest.is_empty() {
        let header = rest.get(..12).ok_or("truncated chunk header")?;
        if word(&header[8..]) != 0 {
            return Err("nested chunks unsupported");
        }
        let end = 12 + word(&header[4..]) as usize;
        let data = rest.get(12..end).ok_or("truncated chunk content")?;
        rest = &rest[end..];
        match &header[..4] {
            b"nTRN" | b"nGRP" | b"nSHP" => {
                if data.len() < 8 || info.ids.len() >= 1024 {
                    return Err("invalid or excessive scene hierarchy");
                }
                info.ids.push(word(data));
            }
            b"PACK" if data.len() == 4 && pack.is_none() => pack = Some(word(data) as usize),
            b"SIZE" if !size && data.len() == 12 => {
                let axes = [word(data), word(&data[4..]), word(&data[8..])];
                if axes.iter().any(|n| !(1..=256).contains(n)) {
                    return Err("VOX axis outside 1..256");
                }
                volume += axes.iter().product::<u32>() as usize;
                if volume > 256 * 256 * 256 || info.models >= 256 {
                    return Err("excessive model volume");
                }
                size = true;
            }
            b"XYZI" if size && data.len() >= 4 => {
                let n = word(data) as usize;
                if !(1..=256 * 256 * 256).contains(&n)
                    || data.len() != 4 + n * 4
                    || data[4..].as_chunks::<4>().0.iter().any(|v| v[3] == 0)
                {
                    return Err("empty or invalid XYZI payload");
                }
                size = false;
                info.models += 1;
            }
            b"RGBA" if !rgba && data.len() == 1024 => rgba = true,
            b"MATL" if data.len() >= 8 => info.materials += 1,
            b"LAYR" | b"rOBJ" | b"rCAM" | b"NOTE" => {}
            _ => {
                return Err("unsupported or duplicate VOX chunk; index remapping unsupported");
            }
        }
    }
    if size || info.models == 0 || !rgba || pack.is_some_and(|n| n != info.models) {
        return Err("expected SIZE, XYZI and explicit RGBA");
    }
    Ok(info)
}

fn decode(bytes: &[u8]) -> Result<Decoded, &'static str> {
    let info = preflight(bytes)?;
    let file = dot_vox::load_bytes(bytes)?;
    if file.models.len() != info.models || info.ids.len() != file.scenes.len() {
        return Err("invalid model or scene hierarchy payload");
    }
    if file.palette.len() != 256 || info.materials != file.materials.len() {
        return Err("invalid palette or MATL payload");
    }
    let mut materials = Materials::new();
    for mat in file.materials {
        let id = u8::try_from(mat.id).map_err(|_| "invalid MATL id")?;
        if id == 0
            || materials
                .insert(id, mat.properties.into_iter().collect())
                .is_some()
        {
            return Err("duplicate or zero MATL id");
        }
    }
    let mut rgba = [[0; 4]; 256];
    for (to, from) in rgba[1..].iter_mut().zip(&file.palette) {
        *to = from.into();
    }
    let mut models = file
        .models
        .iter()
        .map(decode_model)
        .collect::<Result<Vec<_>, _>>()?;
    let (model, rig) = if info.ids.is_empty() {
        if models.len() != 1 {
            return Err("multiple models require scene hierarchy");
        }
        (models.remove(0), None)
    } else {
        let scene = Scene::parse(models, info.ids, file.scenes)?;
        let (tank, hull, turret) = scene.assemble()?;
        (tank, Some((hull, turret, scene)))
    };
    Ok(Decoded {
        model,
        rig,
        rgba,
        materials,
    })
}

fn decode_model(src: &dot_vox::Model) -> Result<Model, &'static str> {
    let size = [src.size.x, src.size.z, src.size.y];
    let [sx, sy, sz] = size;
    let mut cells = vec![0; (sx * sy * sz) as usize];
    for v in &src.voxels {
        let (x, y, vy) = (v.x as u32, v.z as u32, v.y as u32);
        if x >= sx || y >= sy || vy >= sz {
            return Err("voxel outside SIZE");
        }
        let z = sz - 1 - vy;
        let dest = &mut cells[(x + sx * (y + sy * z)) as usize];
        if *dest != 0 {
            return Err("duplicate voxel position");
        }
        *dest = v.i.checked_add(1).ok_or("invalid voxel palette id")?;
    }
    Ok(Model { size, cells })
}

#[cfg(test)]
mod tests;
