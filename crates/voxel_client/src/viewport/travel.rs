//! Presentation only. Keep per-side distances through turns; discard jumps on reacquisition.
#[derive(Default, Clone, Copy)]
pub(super) struct Travel {
    last: Option<[f32; 4]>,
    distance: [f32; 2],
}

impl Travel {
    pub(super) fn update(&mut self, pose: [f32; 8], half_width: f32) -> [f32; 2] {
        let [x, _, z, kind, s, c, _, _] = pose;
        if kind == 0. {
            *self = Self::default();
        } else if let Some([px, pz, ps, pc]) = self.last.replace([x, z, s, c]) {
            let (dx, dz) = (x - px, z - pz);
            if dx * dx + dz * dz < 64. * 64. {
                let d = 0.5 * (dx * (s + ps) + dz * (c + pc));
                let turn = (s * pc - c * ps).atan2(s * ps + c * pc) * half_width;
                self.distance[0] += d + turn;
                self.distance[1] += d - turn;
            }
        }
        self.distance
    }
}

#[test]
fn travel_follows_motion_and_visibility() {
    let mut t = Travel::default();
    let mut p = [0., 0., 0., 2., 0., 1., 0., 1.];
    assert_eq!(t.update(p, 11.), [0.; 2]);
    p[2] = 8.;
    assert_eq!(t.update(p, 11.), [8.; 2]);
    assert_eq!(t.update(p, 11.), [8.; 2]);
    p[2] = 0.;
    assert_eq!(t.update(p, 11.), [0.; 2]);
    p[4] = 1.;
    p[5] = 0.;
    let [l, r] = t.update(p, 11.);
    assert!(l > 17. && l == -r);
    assert_eq!(t.update([0.; 8], 11.), [0.; 2]);
    p[0] = 500.;
    assert_eq!(t.update(p, 11.), [0.; 2]);
}
