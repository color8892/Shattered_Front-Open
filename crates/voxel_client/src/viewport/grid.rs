//! 原始結構採 X 連續、Y 列、Z 層。8³ 摘要格只供 GPU 加速空區跳躍。
use wgpu::{Device, Extent3d, Origin3d, Queue, Texture, TextureUsages as Usage};

pub(super) const CITY: [u32; 3] = [256, 80, 256];
const BLOCK: u32 = 8;
const CHUNK: u32 = 16;

pub(super) struct Grid {
    pub cells: Texture,
    pub blocks: Texture,
}

fn extent([width, height, depth_or_array_layers]: [u32; 3]) -> Extent3d {
    Extent3d {
        width,
        height,
        depth_or_array_layers,
    }
}

fn volume(d: &Device, size: [u32; 3], label: &str) -> Texture {
    d.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent(size),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::R8Uint,
        usage: Usage::TEXTURE_BINDING | Usage::COPY_DST,
        view_formats: &[],
    })
}

fn upload(q: &Queue, tex: &Texture, [x, y, z]: [u32; 3], size: [u32; 3], bytes: &[u8]) {
    // queue.write_texture 允許緊密排列，16³ 小更新不必額外填滿 256-byte 列。
    q.write_texture(
        wgpu::TexelCopyTextureInfo {
            origin: Origin3d { x, y, z },
            ..tex.as_image_copy()
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size[0]),
            rows_per_image: Some(size[1]),
        },
        extent(size),
    );
}

fn block_size(size: [u32; 3]) -> [u32; 3] {
    size.map(|n| n.div_ceil(BLOCK))
}

fn mark_blocks(size: [u32; 3], cells: &[u8], occupied: &mut [u8]) {
    let [sx, sy, _] = size.map(|n| n as usize);
    let [bx, by, _] = block_size(size).map(|n| n as usize);
    for (row, line) in cells.chunks_exact(sx).enumerate() {
        let y = row % sy / BLOCK as usize;
        let z = row / sy / BLOCK as usize;
        for (x, chunk) in line.chunks(BLOCK as usize).enumerate() {
            if chunk.iter().any(|&v| v != 0) {
                occupied[x + bx * (y + by * z)] = 1;
            }
        }
    }
}

impl Grid {
    pub fn new(d: &Device, q: &Queue, size: [u32; 3], cells: &[u8]) -> Self {
        let small = block_size(size);
        let mut occupied = vec![0; small.iter().product::<u32>() as usize];
        mark_blocks(size, cells, &mut occupied);
        let grid = Self {
            cells: volume(d, size, "model materials"),
            blocks: volume(d, small, "8-cell occupancy"),
        };
        upload(q, &grid.cells, [0; 3], size, cells);
        upload(q, &grid.blocks, [0; 3], small, &occupied);
        grid
    }

    pub fn chunk(&self, q: &Queue, origin: [u32; 3], cells: &[u8]) -> Result<(), String> {
        if !valid_chunk(origin, cells.len()) {
            return Err("expected an aligned 16³ city chunk".into());
        }
        let mut occupied = [0; 8];
        mark_blocks([CHUNK; 3], cells, &mut occupied);
        upload(q, &self.cells, origin, [CHUNK; 3], cells);
        upload(
            q,
            &self.blocks,
            origin.map(|x| x / BLOCK),
            [CHUNK / BLOCK; 3],
            &occupied,
        );
        Ok(())
    }
}
fn valid_chunk(origin: [u32; 3], bytes: usize) -> bool {
    bytes == CHUNK.pow(3) as usize
        && origin
            .into_iter()
            .zip(CITY)
            .all(|(v, n)| v.is_multiple_of(CHUNK) && v <= n - CHUNK)
}

/// Inspection display only. Battle cover lives in the actual map columns.
pub(super) fn display_city(city: &[u8]) -> Vec<u8> {
    let mut cells = city.to_vec();
    for z in 0..256 {
        for x in 0..256 {
            let h = elevation(x, z);
            for y in 0..h {
                let mat = if y + 1 == h {
                    25 + (grain(x / 4, 0, z / 4) % 4) as u8
                } else {
                    5
                };
                grow(&mut cells, x, y, z, mat);
            }
        }
    }
    // Low shrubs at the street approach; alternate saplings and mature crowns.
    for (x, z, h, r) in [
        (8, 84, 9, 6),
        (7, 94, 5, 4),
        (10, 171, 8, 6),
        (245, 80, 8, 6),
        (249, 88, 6, 4),
        (248, 174, 9, 6),
        (156, 7, 9, 6),
        (165, 9, 5, 4),
        (91, 247, 8, 6),
        (15, 18, 38, 12),
        (36, 13, 25, 9),
        (21, 44, 29, 10),
        (52, 23, 13, 8),
        (203, 20, 30, 10),
        (223, 12, 20, 8),
        (238, 32, 36, 12),
        (245, 54, 12, 7),
        (18, 213, 23, 10),
        (27, 235, 33, 12),
        (48, 244, 16, 8),
        (11, 194, 12, 6),
        (207, 236, 15, 7),
        (226, 222, 25, 10),
        (240, 241, 34, 11),
        (244, 202, 10, 6),
        (54, 231, 7, 5),
        (212, 213, 6, 5),
    ] {
        tree(&mut cells, x, z, h, r);
    }
    for (cx, cz, r) in [
        (61, 14, 9),
        (71, 11, 5),
        (13, 62, 8),
        (18, 71, 5),
        (187, 15, 8),
        (198, 11, 4),
        (234, 67, 7),
        (20, 183, 6),
        (64, 237, 8),
        (72, 241, 5),
        (194, 236, 8),
        (235, 188, 6),
    ] {
        let crown = elevation(cx, cz) + r;
        for x in cx - r..=cx + r {
            for z in cz - r..=cz + r {
                let floor = elevation(x, z);
                if floor == 0 {
                    continue;
                }
                let dx = (x - cx).abs();
                let dz = (z - cz).abs();
                let edge = (dx * 2 + dz).max(dx + dz * 3);
                let top = crown - (edge - r).max(0) / 2 + grain(x / 3, 0, z / 3) / 128;
                if edge > 2 * r {
                    continue;
                }
                for y in floor..top {
                    let seam = (y * 2 + x / 3 - z / 4).rem_euclid(9);
                    let tone = u8::from(seam > 2) + u8::from(y + 1 == top);
                    grow(&mut cells, x, y, z, 19 + tone);
                }
            }
        }
    }
    cells
}

fn grain(x: i32, y: i32, z: i32) -> i32 {
    let n = (x * 431 + z * 983 + y * 743) as u32;
    (n.wrapping_mul(2654435761) >> 24) as i32
}

fn elevation(x: i32, z: i32) -> i32 {
    let dx = x - 128;
    let dz = z - 128;
    let distance = dx * dx + dz * dz;
    if !(0..256).contains(&x) || !(0..256).contains(&z) || distance < 119 * 119 || dz.abs() <= 23 {
        return 0;
    }
    // Fade the undulating banks toward both pavement and the texture perimeter.
    let edge = x.min(z).min(255 - x).min(255 - z);
    let wave = ((x + 2 * z) as f32 * 0.083).sin() * 2. + ((2 * x - z) as f32 * 0.053).cos() * 1.7;
    let ripple = grain(x / 5, 0, z / 5) / 175;
    (5 + wave.round() as i32 + ripple)
        .min(edge / 2)
        .min((distance - 119 * 119) / 650 + 1)
        .min((dz.abs() - 22) / 2)
}

fn grow(cells: &mut [u8], x: i32, y: i32, z: i32, mat: u8) {
    let slot = &mut cells[(x + 256 * (y + 80 * z)) as usize];
    if *slot == 0 {
        *slot = mat;
    }
}

fn tree(cells: &mut [u8], x: i32, z: i32, h: i32, r: i32) {
    let floor = elevation(x, z);
    let base = if h > 10 { h / 3 } else { 1 };
    let lean = if grain(x, h, z) % 2 == 0 { 1 } else { -1 };
    // A tapered, leaning spine and alternate side branches.
    for y in 0..h - 1 {
        let cx = x + lean * (y / 13);
        grow(cells, cx, y + floor, z, 62);
        if h >= 16 && y < base + 4 {
            grow(cells, cx + 1, y + floor, z, 61);
            grow(cells, cx, y + floor, z + 1, 63);
        }
    }
    for (i, (a, b)) in [(1, 0), (-1, 0), (0, 1), (0, -1), (0, 0)]
        .into_iter()
        .enumerate()
    {
        let span = if i == 4 { 0 } else { r / 2 };
        let rise = if i == 4 {
            h - r / 2
        } else {
            base + r / 2 + (grain(x, i as i32, z) % 3)
        };
        for t in 0..=span {
            grow(
                cells,
                x + lean * (base / 13) + a * t,
                floor + base + t,
                z + b * t,
                62,
            );
        }
        let cx = x + lean * (rise / 13) + a * span;
        let cz = z + b * span;
        let radius = (r * 3 / 5).max(2);
        let tall = if i == 4 {
            radius
        } else {
            ((h - base) / 3).max(2)
        };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let u = cx + dx;
                let v = cz + dz;
                if elevation(u, v) == 0 {
                    continue;
                }
                for dy in -tall..=tall {
                    let y = floor + rise + dy;
                    let hash = grain(u / 2, y / 2, v / 2);
                    let d = (dx * dx + dz * dz) * 100 / (radius * radius)
                        + dy * dy * 100 / (tall * tall);
                    if d < 72 + hash / 5 && y >= floor {
                        let shade = ((y - floor) * 4 / h + hash % 3).min(7);
                        grow(cells, u, y, v, 24 + shade as u8);
                    }
                }
            }
        }
    }
}

/// Shared atlas, baked once and used by camera and shadow rays.
pub(super) fn soldier(d: &Device, q: &Queue) -> Grid {
    Grid::new(d, q, super::infantry::SIZE, &super::infantry::atlas())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_bounds_are_checked_before_upload() {
        assert!(valid_chunk([240, 64, 240], 4096));
        for origin in [[1, 0, 0], [0, 80, 0], [0, 0, u32::MAX], [256, 0, 0]] {
            assert!(!valid_chunk(origin, 4096));
        }
        assert!(!valid_chunk([0; 3], 4095));
    }

    #[test]
    fn sparse_mask_includes_partial_edge_blocks() {
        let mut cells = vec![0; 28 * 24 * 80];
        cells[27 + 28 * (23 + 24 * 79)] = 76;
        let mut occ = [0; 4 * 3 * 10];
        mark_blocks([28, 24, 80], &cells, &mut occ);
        assert_eq!(occ[119], 1);
        assert_eq!(occ.iter().sum::<u8>(), 1);
    }

    #[test]
    fn sculpted_scene_has_rocks_and_clear_approaches() {
        let scene = display_city(&vec![0; CITY.iter().product::<u32>() as usize]);
        let slice = 256 * 80;
        assert!(scene[105 * slice..152 * slice].iter().all(|m| *m == 0));
        for mat in [5, 19, 25, 62] {
            assert!(scene.contains(&mat));
        }
        assert!(
            scene
                .chunks_exact(slice)
                .any(|plane| plane[30 * 256..].iter().any(|m| *m != 0))
        );
    }

    #[test]
    fn landscaping_keeps_the_ring_clear() {
        let mut city = vec![0; 256 * 80 * 256];
        city[13 + 256 * 80 * 18] = 87;
        let scene = display_city(&city);
        assert_eq!(scene[13 + 256 * 80 * 18], 87);
        for (i, &m) in scene.iter().enumerate().filter(|(_, m)| **m != 0) {
            let x = (i % 256) as i32 - 128;
            let z = (i / 256 / 80) as i32 - 128;
            assert!(x * x + z * z > 116 * 116, "unexpected {m} at {x},{z}");
        }
    }
}
