use super::{DVec3, Grid, Hit, Ray};

/// The line parameter is shared by all rigid frames. Multiplying by length
/// recovers the world distance without renormalizing after each transform.
#[derive(Clone, Copy)]
pub(super) struct Line {
    pub origin: DVec3,
    pub direction: DVec3,
    pub length: f64,
    pub limit: f64,
}

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub lo: DVec3,
    pub hi: DVec3,
}

impl Bounds {
    // Slab clipping. Parallel rays use [lo, hi) so a ray on a shared plane
    // belongs to only one grid. A single grazing point never enters a cell.
    pub fn entry(self, line: Line) -> Option<f64> {
        let (mut start, mut end) = (0.0_f64, f64::INFINITY);
        for i in 0..3 {
            let (o, d) = (line.origin[i], line.direction[i]);
            if d == 0. {
                if o < self.lo[i] || o >= self.hi[i] {
                    return None;
                }
            } else {
                let a = (self.lo[i] - o) / d;
                let b = (self.hi[i] - o) / d;
                start = start.max(a.min(b));
                end = end.min(a.max(b));
            }
        }
        (start < end && start * line.length <= line.limit).then_some(start)
    }
}

impl Line {
    pub fn new(ray: Ray) -> Option<Self> {
        let origin = DVec3::from_array(ray.origin);
        let d = DVec3::from_array(ray.direction);
        let peak = d.abs().max_element();
        if !origin.is_finite()
            || !d.is_finite()
            || peak == 0.
            || !ray.max_distance.is_finite()
            || ray.max_distance < 0.
        {
            return None;
        }
        // Divide by a power of two (the exponent bits only). This avoids
        // length overflow/underflow and preserves exact ties such as 3:5.
        let scale = f64::from_bits(peak.to_bits() & f64::INFINITY.to_bits()).max(f64::MIN_POSITIVE);
        let direction = d / scale;
        Some(Self {
            origin,
            direction,
            length: direction.length(),
            limit: ray.max_distance,
        })
    }

    pub fn cast(&self, grid: &impl Grid, size: [u32; 3], shape_id: u32) -> Option<Hit> {
        let bounds = Bounds {
            lo: DVec3::ZERO,
            hi: DVec3::from_array(size.map(f64::from)),
        };
        let mut t = bounds.entry(*self)?;
        let d = self.direction;
        let point = self.origin + d * t;
        let step = d.to_array().map(|v| if v < 0. { -1_i32 } else { 1 });
        let mut voxel = [0; 3];
        let mut next = [f64::INFINITY; 3];
        let mut face = 0;
        let mut last = f64::NEG_INFINITY;

        // Compute from the original line, never by accumulating rounded deltas.
        let crossing = |i: usize, cell: u32, upper: bool| {
            (f64::from(cell) + f64::from(u8::from(upper)) - self.origin[i]) / d[i]
        };
        for i in 0..3 {
            let positive = step[i] > 0;
            let p = if positive {
                point[i].floor()
            } else {
                point[i].ceil() - 1.
            };
            let mut cell = (p as u32).min(size[i] - 1);
            if d[i] != 0. {
                // Reprojection at a clipped entry can round across a grid
                // plane. Use the actual crossing times to choose its side.
                if crossing(i, cell, positive) <= t {
                    cell = cell.wrapping_add_signed(step[i]);
                } else if crossing(i, cell, !positive) > t {
                    cell = cell.wrapping_add_signed(-step[i]);
                }
                if cell >= size[i] {
                    return None;
                }
                next[i] = crossing(i, cell, positive);
                // A start inside solid uses the face behind the origin.
                let entered = crossing(i, cell, !positive);
                if entered > last {
                    last = entered;
                    face = i;
                }
            }
            voxel[i] = cell;
        }

        loop {
            let material = grid.material(voxel);
            if material != 0 {
                let mut normal = [0.; 3];
                normal[face] = -f64::from(step[face]);
                return Some(Hit {
                    distance: t * self.length,
                    position: (self.origin + d * t).to_array(),
                    normal,
                    voxel,
                    material,
                    shape_id,
                });
            }
            t = next[0].min(next[1]).min(next[2]);
            if t * self.length > self.limit {
                return None;
            }
            // Advance every tied axis. Reverse traversal leaves the X, Y, Z
            // priority used by the renderer for edge and corner normals.
            for i in (0..3).rev() {
                if next[i] == t {
                    face = i;
                    voxel[i] = voxel[i].wrapping_add_signed(step[i]);
                    if voxel[i] >= size[i] {
                        return None;
                    }
                    next[i] = crossing(i, voxel[i], step[i] > 0);
                }
            }
        }
    }
}
