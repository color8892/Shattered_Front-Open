//! A three-node BVH for the two rigid grids. Refit from the interpolated pose, never from wall time.
use super::Parameters;
use glam::Vec3;

#[repr(C, align(16))]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct Bounds {
    lo: [f32; 4],
    hi: [f32; 4],
}
impl Bounds {
    pub(super) fn new(lo: Vec3, hi: Vec3) -> Self {
        Self {
            lo: lo.extend(0.).to_array(),
            hi: hi.extend(0.).to_array(),
        }
    }
    fn min(self) -> Vec3 {
        Vec3::from_slice(&self.lo)
    }
    fn max(self) -> Vec3 {
        Vec3::from_slice(&self.hi)
    }

    pub(super) fn occupied(cells: &[u8], [sx, sy, _]: [u32; 3]) -> Self {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::ZERO;
        for (i, &m) in cells.iter().enumerate() {
            if m != 0 {
                let i = i as u32;
                let p = Vec3::new((i % sx) as f32, (i / sx % sy) as f32, (i / sx / sy) as f32);
                lo = lo.min(p);
                hi = hi.max(p + Vec3::ONE);
            }
        }
        if hi == Vec3::ZERO {
            return Self::default();
        }
        Self::new(lo, hi)
    }

    fn refit(self, p: &Parameters, gun: bool) -> Self {
        let [x, z, s, c] = p.pose;
        let [rs, rc, rx, rz] = p.turret;
        let ring = Vec3::new(rx, 0., rz);
        let yaw = |v: Vec3, s: f32, c: f32| Vec3::new(c * v.x + s * v.z, v.y, c * v.z - s * v.x);
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = -lo;
        let a = self.min();
        let b = self.max();
        for i in 0..8 {
            let mut q = Vec3::new(
                if i & 1 == 0 { a.x } else { b.x },
                if i & 2 == 0 { a.y } else { b.y },
                if i & 4 == 0 { a.z } else { b.z },
            );
            if gun {
                q = yaw(q - ring, rs, rc) + ring;
            }
            q = yaw(q - Vec3::from_slice(&p.pivot), s, c) + Vec3::new(x, p.pivot[3], z);
            lo = lo.min(q);
            hi = hi.max(q);
        }
        // Include exact faces even when a ray is parallel to a slab at large map coordinates.
        Self::new(lo - 0.01, hi + 0.01)
    }
}
pub(super) fn tree(local: [Bounds; 2], p: &Parameters) -> [Bounds; 3] {
    let a = local[0].refit(p, false);
    let b = local[1].refit(p, true);
    [
        Bounds::new(a.min().min(b.min()), a.max().max(b.max())),
        a,
        b,
    ]
}

#[test]
fn rotating_a_barrel_about_the_ring_preserves_the_ground_offset() {
    use bytemuck::Zeroable;
    let mut p = Parameters::zeroed();
    p.pose = [4000., 4000., 0., 1.];
    p.pivot = [14., 0., 28., 65.];
    p.turret = [1., 0., 14., 30.];
    let [root, hull, barrel] = tree(
        [
            Bounds::new(Vec3::ZERO, Vec3::new(28., 12., 56.)),
            Bounds::new(Vec3::new(13., 14., 30.), Vec3::new(15., 16., 60.)),
        ],
        &p,
    );
    assert!(hull.min().y < 65. && hull.max().y > 77.);
    assert!(barrel.min().x < 4000. && (barrel.max().x - 4030.).abs() < 0.02);
    assert!(barrel.min().z < 4001. && barrel.max().z > 4003.);
    assert!(root.max().cmpge(barrel.max()).all() && root.min().cmple(hull.min()).all());
}
