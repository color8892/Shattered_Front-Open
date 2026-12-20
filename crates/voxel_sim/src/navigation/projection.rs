//! Project only a sector and its 34-voxel dependency border. The first air
//! gap above solid support is the walkable layer, never the top of a bridge.
use super::*;
use crate::map::{
    AIR, TERRAIN_HEIGHT,
    bricks::{BrickMap, DENSE, MASK, UNIFORM},
};

const STRIDE: usize = (CLUSTER_SIZE + 2 * HALO) as usize;
const ROW: usize = (SIDE / TILE) as usize;
const PLANE: usize = ROW * ROW;
const DEPTH: usize = (TERRAIN_HEIGHT / TILE) as usize;
const EXTENT: usize = N + 16;

#[derive(Clone, Copy, Default)]
pub(super) struct Column {
    pub(super) height: u16,
    pub(super) air: u8,
    pub(super) material: u8,
}

// Read one 16x16 stack's common runs once. Most ground stacks have just one
// mixed surface page above the solid prefix and no potential ceiling.
fn column(pages: &[u32], dense: &[[u8; 4096]], base: usize, previous: u8, offset: usize) -> Column {
    let mut y = base * 16;
    let mut material = previous;
    let mut gap = 0;
    for &word in pages {
        if word == 0 {
            gap += 16;
            if gap >= 20 {
                break;
            }
            continue;
        }
        if word & UNIFORM != 0 {
            if gap > 0 {
                return Column {
                    height: y as u16,
                    air: gap,
                    material,
                };
            }
            y += 16;
            material = word as u8;
            continue;
        }
        let page = &dense[(word & MASK) as usize];
        for plane in 0..16 {
            let id = page[offset + plane * 256];
            if id == AIR {
                gap += 1;
                if gap >= 20 {
                    return Column {
                        height: y as u16,
                        air: 20,
                        material,
                    };
                }
            } else if gap != 0 {
                return Column {
                    height: y as u16,
                    air: gap,
                    material,
                };
            } else {
                y += 1;
                material = id;
            }
        }
    }
    Column {
        height: y as u16,
        air: 20,
        material,
    }
}

pub(super) fn sector(image: &BrickMap, s: usize) -> Sector {
    let x0 = (s % WIDTH) as i32 * CLUSTER_SIZE as i32 - HALO as i32;
    let z0 = (s / WIDTH) as i32 * CLUSTER_SIZE as i32 - HALO as i32;
    let mut patch = vec![Column::default(); STRIDE * STRIDE];
    let blocks = |start: i32| {
        start.max(0) as usize / 16..((start + STRIDE as i32).min(SIDE as i32) as usize).div_ceil(16)
    };
    let mut masks = occupancy::Builder::new();
    for bz in blocks(z0) {
        for bx in blocks(x0) {
            let mut pages = [0; DEPTH];
            for (y, word) in pages.iter_mut().enumerate() {
                *word = image.entries[y * PLANE + bz * ROW + bx];
            }
            let bottom = pages.iter().take_while(|&&w| w & UNIFORM != 0).count();
            let top = pages.iter().rposition(|&w| w != 0).map_or(0, |i| i + 1);
            let previous = if bottom == 0 {
                0
            } else {
                pages[bottom - 1] as u8
            };
            let start_x = (bx * 16) as i32 - x0;
            let start_z = (bz * 16) as i32 - z0;
            let span = |a: i32| a.max(0) as usize..(a + 16).min(STRIDE as i32) as usize;
            masks.stack([start_x, start_z], &pages[..top], &image.dense);
            let layers = &pages[bottom..top];
            let solid_surface = layers.len() == 1
                && layers[0] & DENSE != 0
                && image.dense[(layers[0] & MASK) as usize][256..]
                    .iter()
                    .all(|&m| m == 0);
            for z in span(start_z) {
                for x in span(start_x) {
                    let offset = (z as i32 - start_z) as usize * 16 + (x as i32 - start_x) as usize;
                    patch[z * STRIDE + x] = if solid_surface {
                        let id = image.dense[(layers[0] & MASK) as usize][offset];
                        Column {
                            height: (bottom * 16 + usize::from(id != 0)) as u16,
                            air: 20,
                            material: if id == 0 { previous } else { id },
                        }
                    } else {
                        column(layers, &image.dense, bottom, previous, offset)
                    };
                }
            }
        }
    }
    let mut sector = from_patch(&patch);
    sector.occupancy = masks.finish();
    sector
}

#[derive(Clone, Copy)]
struct Range {
    low: u16,
    high: u16,
    air: u8,
}
impl Range {
    const EMPTY: Self = Self {
        low: u16::MAX,
        high: 0,
        air: 255,
    };
    fn merge(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
            air: self.air.min(other.air),
        }
    }
    fn add(self, c: Column) -> Self {
        self.merge(Self {
            low: c.height,
            high: c.height,
            air: c.air,
        })
    }
    fn passes(self, foot: u16, climb: u16, height: u8) -> bool {
        self.low > 0 && self.air >= height && self.low + climb >= foot && self.high <= foot + climb
    }
}

fn square<const W: usize>(p: &[Column], i: usize) -> Range {
    let mut r = Range::EMPTY;
    for z in 0..W {
        for x in 0..W {
            r = r.add(p[i + z * STRIDE + x]);
        }
    }
    r
}

// Separable support, clearance and slope reductions. Axis-aligned hulls
// can use narrow roads; diagonal shortcuts require full turning clearance.
fn tank_ranges(p: &[Column]) -> Vec<[Range; 3]> {
    let mut rows = vec![[Range::EMPTY; 3]; N * EXTENT];
    let mut out = vec![[Range::EMPTY; 3]; AREA];
    for z in 0..EXTENT {
        let line: [Range; EXTENT] =
            std::array::from_fn(|x| square::<4>(p, (4 * z + 2) * STRIDE + 4 * x + 2));
        for x in 0..N {
            for dx in 0usize..17 {
                let step = dx.abs_diff(8);
                for (k, &rad) in [7, 3, 8].iter().enumerate() {
                    if step <= rad {
                        let r = &mut rows[z * N + x][k];
                        *r = r.merge(line[x + dx]);
                    }
                }
            }
        }
    }
    for i in 0..AREA {
        for dz in 0usize..17 {
            let step = dz.abs_diff(8);
            for (k, &rad) in [3, 7, 8].iter().enumerate() {
                if step <= rad {
                    out[i][k] = out[i][k].merge(rows[i + dz * N][k]);
                }
            }
        }
    }
    out
}

fn from_patch(p: &[Column]) -> Sector {
    let tracks = tank_ranges(p);
    let mut sites = Vec::with_capacity(AREA);
    for (i, ranges) in tracks.into_iter().enumerate() {
        let x = HALO as usize + 2 + 4 * (i % N);
        let z = HALO as usize + 2 + 4 * (i / N);
        let offset = z * STRIDE + x;
        let c = p[offset];
        let mut site = Site {
            height: c.height,
            ..Site::default()
        };
        let foot = square::<6>(p, offset - 3 * STRIDE - 3);
        let road = matches!(c.material,34..=37|182..=183);
        let loose = matches!(c.material,10..=13|32..=33);
        if foot.passes(c.height, 3, 14) {
            site.cost[FOOT] = if loose {
                15
            } else if road {
                10
            } else {
                11
            };
            for (j, d) in [1, STRIDE as isize, -1, -(STRIDE as isize)]
                .into_iter()
                .enumerate()
            {
                for distance in 4..=8 {
                    let next = p[offset.wrapping_add_signed(distance * d)];
                    let rise = next.height.saturating_sub(c.height).min(255) as u8;
                    site.cover[j] = site.cover[j].max(rise);
                }
            }
            // A short rise is traversable but slower than level ground.
            site.cost[FOOT] += (foot.high - foot.low) as u8;
        }
        for (j, range) in ranges.into_iter().enumerate() {
            if range.passes(c.height, 5, 20) {
                site.axes |= 1 << j
            }
        }
        if site.axes != 0 {
            site.cost[TRACK] = if loose {
                22
            } else if road {
                10
            } else {
                15
            };
            let relief = ranges[0]
                .high
                .saturating_sub(ranges[0].low)
                .min(ranges[1].high.saturating_sub(ranges[1].low));
            site.cost[TRACK] += relief.min(10) as u8;
        }
        sites.push(site);
    }
    Sector::new(sites)
}

#[cfg(test)]
pub(super) fn synthetic(s: usize, width: usize, f: impl Fn(usize, usize) -> Column) -> Sector {
    let x0 = (s % width) * CLUSTER_SIZE as usize;
    let z0 = (s / width) * CLUSTER_SIZE as usize;
    let mut patch = vec![Column::default(); STRIDE * STRIDE];
    let side = width * CLUSTER_SIZE as usize;
    for (i, v) in patch.iter_mut().enumerate() {
        let x = (x0 + i % STRIDE).wrapping_sub(HALO as usize);
        let z = (z0 + i / STRIDE).wrapping_sub(HALO as usize);
        if x < side && z < side {
            *v = f(x, z)
        }
    }
    from_patch(&patch)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn committed_page_opening_uses_first_air_and_local_clearance() {
        let mut surface = [0; 4096];
        surface[37] = 34;
        let mut roof = [0; 4096];
        roof[37 + 256] = 42;
        let mut dense = [surface, roof];
        let pages = [DENSE, DENSE | 1];
        let c = column(&pages, &dense, 4, 2, 37);
        assert_eq!((c.height, c.material, c.air), (65, 34, 16));
        dense[1][37 + 256] = 0;
        let d = column(&pages, &dense, 4, 2, 37);
        assert_eq!((d.height, d.material, d.air), (65, 34, 20));
        let h = column(&[0, UNIFORM | 42], &dense, 4, 2, 37);
        assert_eq!((h.height, h.air), (64, 16));
    }
}
