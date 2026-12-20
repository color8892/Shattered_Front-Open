//! Offline Sculta scene OBJ (metres, Z up) to sparse VXHIGH01 surface cells.
//! Match the Blender importer: sample the dominant projection, bias inward.
use std::{
    env,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
    thread,
};

type Point = [f64; 3];
const EXTENT: [u32; 3] = [1024, 4096, 1024];
const MAX_BYTES: u64 = 64 << 20;
const LIMIT: usize = 4_000_000;

struct Face {
    ids: Vec<usize>,
    material: u8,
}
struct Mesh {
    points: Vec<Point>,
    faces: Vec<Face>,
    size: [u32; 3],
}

fn material(name: &str) -> Result<u8, String> {
    let Some((id, label)) = name.strip_prefix('m').and_then(|s| s.split_once('_')) else {
        return Err(format!("name each object mNNN_part: {name}"));
    };
    match id.parse::<u8>() {
        Ok(m @ (2..=135 | 144..=163 | 176..=223)) if id.len() == 3 && !label.is_empty() => Ok(m),
        _ => Err(format!("invalid or reserved material: {name}")),
    }
}

fn parse(src: &str) -> Result<Mesh, String> {
    let mut points = Vec::new();
    let mut faces = Vec::new();
    let mut mat = None;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for (line, raw) in src.lines().enumerate() {
        let mut fields = raw.split('#').next().unwrap_or("").split_whitespace();
        let bad = || format!("invalid Sculta OBJ line {}", line + 1);
        match fields.next() {
            None | Some("vn" | "vt" | "s" | "mtllib" | "usemtl") => (),
            Some("o") => mat = Some(material(fields.next().ok_or_else(bad)?)?),
            Some("v") => {
                let mut number = || {
                    fields
                        .next()
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|v| v.is_finite() && v.abs() <= 1e6)
                        .ok_or_else(bad)
                };
                let (x, y, z) = (number()?, number()?, number()?);
                if fields.next().is_some() || points.len() >= 2_000_000 {
                    return Err(bad());
                }
                let p = [x * 8., z * 8., -y * 8.];
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
                points.push(p);
            }
            Some("f") => {
                let mut ids = Vec::new();
                for field in fields {
                    let i = field
                        .split('/')
                        .next()
                        .and_then(|s| s.parse::<usize>().ok())
                        .filter(|&n| n > 0 && n <= points.len())
                        .ok_or_else(bad)?;
                    if ids.len() >= 4096 {
                        return Err(bad());
                    }
                    ids.push(i - 1);
                }
                if ids.len() < 3 || faces.len() >= 1_000_000 {
                    return Err(bad());
                }
                faces.push(Face {
                    ids,
                    material: mat.ok_or_else(bad)?,
                });
            }
            _ => return Err(bad()),
        }
    }
    if faces.is_empty() {
        return Err("no faces".into());
    }
    let size = std::array::from_fn(|a| ((hi[a] - lo[a] - 1e-5).ceil() as u32).max(1));
    if (0..3).any(|a| size[a] > EXTENT[a]) {
        return Err(format!("oversized scene: {size:?}"));
    }
    for p in &mut points {
        for i in 0..3 {
            p[i] = ((p[i] - lo[i]) * 1e5).round() / 1e5;
        }
    }
    Ok(Mesh {
        points,
        faces,
        size,
    })
}

// Even-odd spans preserve concave polygons. Half-open edges count each vertex once.
fn raster(
    mesh: &Mesh,
    face: &Face,
    idx: usize,
    out: &mut Vec<(u32, u32)>,
    budget: &std::sync::atomic::AtomicUsize,
) -> Result<(), String> {
    let vertices = || face.ids.iter().map(|&i| mesh.points[i]);
    let edges = || vertices().zip(vertices().cycle().skip(1));
    let mut n = [0.; 3];
    for (a, b) in edges() {
        for (k, v) in n.iter_mut().enumerate() {
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            *v += (a[i] - b[i]) * (a[j] + b[j]);
        }
    }
    let k = (0..3)
        .max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))
        .unwrap();
    if n[k].abs() < 1e-10 {
        return Ok(());
    }
    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
    let origin = mesh.points[face.ids[0]];
    let (min, max) = vertices().fold((f64::INFINITY, 0_f64), |(a, b), p| {
        (a.min(p[j]), b.max(p[j]))
    });
    let mut hits = Vec::new();
    let start = |v: f64| (v - 0.5).ceil() as u32;
    for row in start(min)..start(max).min(mesh.size[j]) {
        hits.clear();
        let r = f64::from(row) + 0.5;
        for (a, b) in edges() {
            if (a[j] <= r) != (b[j] <= r) {
                hits.push(a[i] + (b[i] - a[i]) * (r - a[j]) / (b[j] - a[j]));
            }
        }
        hits.sort_unstable_by(f64::total_cmp);
        for pair in hits.chunks_exact(2) {
            let cols = start(pair[0])..start(pair[1]).min(mesh.size[i]);
            let count = cols.len();
            if budget.fetch_add(count, std::sync::atomic::Ordering::Relaxed) + count > LIMIT * 4 {
                return Err("too many overlapping surface samples".into());
            }
            for col in cols {
                let plane = origin[k]
                    - ((f64::from(col) + 0.5 - origin[i]) * n[i] + (r - origin[j]) * n[j]) / n[k];
                let mut p = [0; 3];
                p[i] = col;
                p[j] = row;
                p[k] = ((plane - 1e-5_f64.copysign(n[k])).floor() as u32).min(mesh.size[k] - 1);
                let [x, y, z] = p;
                out.push((
                    (x << 22) | (y << 10) | z,
                    ((idx as u32) << 8) | u32::from(face.material),
                ));
            }
        }
    }
    Ok(())
}

fn bake(mesh: &Mesh, workers: usize) -> Result<Vec<u8>, String> {
    if !(1..=8).contains(&workers) {
        return Err("workers must be 1..8".into());
    }
    let budget = &std::sync::atomic::AtomicUsize::new(0);
    let mut samples = thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|id| {
                s.spawn(move || {
                    let mut out = Vec::new();
                    for i in (id..mesh.faces.len()).step_by(workers) {
                        raster(mesh, &mesh.faces[i], i, &mut out, budget)?;
                    }
                    Ok::<_, String>(out)
                })
            })
            .collect();
        let mut all = Vec::new();
        for h in handles {
            all.extend(h.join().map_err(|_| "voxel worker failed")??);
        }
        Ok::<_, String>(all)
    })?;
    // Later faces override earlier ones, independent of thread scheduling.
    samples.sort_unstable();
    let mut bytes = b"VXHIGH01".to_vec();
    for n in mesh.size {
        bytes.extend(n.to_le_bytes());
    }
    bytes.extend([0; 4]);
    let mut count = 0u32;
    for group in samples.chunk_by(|a, b| a.0 == b.0) {
        let &(p, tag) = group.last().unwrap();
        count += 1;
        if count as usize > LIMIT {
            return Err("over four million cells".into());
        }
        for v in [p >> 22, (p >> 10) & 4095, p & 1023] {
            bytes.extend((v as u16).to_le_bytes());
        }
        bytes.push(tag as u8);
    }
    if count == 0 {
        return Err("no surface samples at 125 mm".into());
    }
    bytes[20..24].copy_from_slice(&count.to_le_bytes());
    Ok(bytes)
}

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if !(2..=3).contains(&args.len()) {
        return Err("sculta_import <scene.obj> <new.vxh> [workers=8]".into());
    }
    let workers = args.get(2).map_or(Ok(8), |s| {
        s.to_string_lossy().parse().map_err(|_| "workers")
    })?;
    let mut src = String::new();
    fs::File::open(&args[0])
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_string(&mut src))
        .map_err(|e| e.to_string())?;
    if src.len() as u64 > MAX_BYTES {
        return Err("file exceeds 64 MiB".into());
    }
    let mesh = parse(&src)?;
    let bytes = bake(&mesh, workers)?;
    let path = Path::new(&args[1]);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    println!(
        "workers={workers} faces={} size={:?} cells={}",
        mesh.faces.len(),
        mesh.size,
        (bytes.len() - 24) / 7
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn axis_scale_concavity_and_stable_overrides() {
        let mesh=parse("o m043_floor\nv 0 0 0\nv 2 0 0\nv 2 1 0\nv 1 1 0\nv 1 2 0\nv 0 2 0\nf 1 2 3 4 5 6\no m080_plate\nf 1 2 3 4 5 6").unwrap();
        let bytes = bake(&mesh, 1).unwrap();
        assert_eq!(mesh.size, [16, 1, 16]);
        assert_eq!(bytes, bake(&mesh, 8).unwrap());
        assert_eq!(bytes.len(), 24 + 192 * 7);
        assert!(bytes[24..].chunks_exact(7).all(|c| c[6] == 80));
    }
    #[test]
    fn reject_invalid_assets() {
        for bad in [
            "",
            "v nan 0 0",
            "o m001_rock",
            "o m136_reserved",
            "o tank",
            "o m043_floor\nf 1 2 3",
            "o m043_test\nv 0 0 0\nv 130 0 0\nf 1 2 1",
        ] {
            assert!(parse(bad).is_err());
        }
    }
}
