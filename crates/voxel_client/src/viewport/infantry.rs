//! Bake ten articulated parts at three samples per world cell. Voxel high nibble
//! is the parent segment, low nibble is the local surface or tissue material.
use glam::{Vec3, vec3};
use voxel_sim::{
    battle::{Unit, roster::Role},
    movement::Motion,
};

pub(super) const SIZE: [u32; 3] = [120, ROWS as u32 * 48, 160];
const TILE: [usize; 3] = [24, 48, 80];
const CENTRE: Vec3 = Vec3::new(12., 0., 32.);
const BOOT: u8 = 1;
const CLOTH: u8 = 2;
const CANVAS: u8 = 3;
const SKIN: u8 = 4;
const PATCH: u8 = 5;
const WEB: u8 = 6;
const STEEL: u8 = 7;
const WOOD: u8 = 8;
const MUSCLE: u8 = 9;
const BONE: u8 = 10;

#[derive(Clone, Copy)]
#[repr(usize)]
enum Kit {
    Rifle,
    Launcher,
    Scout,
}

// The shader packs Z layer in column / 5. Keep the original display slots
// stable and add four walk phases plus two intermediate recoil poses.
const FRAMES: usize = 26;
const ROWS: usize = (3 * FRAMES).div_ceil(10);
const GAIT: [usize; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 20, 21, 22, 23];

fn shot_frame(flash: u8, prone: bool) -> usize {
    if prone {
        return match flash {
            8.. => 18,
            5..=7 => 25,
            _ => 11,
        };
    }
    match flash {
        9.. => 10, // peak
        8 => 24,
        6..=7 => 16,
        3..=5 => 19,
        _ => 9,
    }
}

// At 12 km/h the root advances 8/3 samples per tick. Hold one sole
// against that displacement for six ticks and roll the opposite foot
// through toe-off and heel strike. All vectors are baked at startup.
fn step(phase: usize) -> (f32, f32, f32) {
    match phase % GAIT.len() {
        i @ 0..=6 => (
            8. - i as f32 * (8. / 3.),
            0.,
            if i == 0 { 0.65 } else { 0. },
        ),
        7 => (-7.3, 2.4, -1.7),
        8 => (-4.6, 4., -1.4),
        9 => (0., 4.25, -0.9),
        10 => (4.6, 2.7, 0.1),
        _ => (7.3, 1.1, 0.7),
    }
}

fn walk_frame(tick: u64, id: usize, slow: bool) -> usize {
    let cycle = if slow { 18 } else { 12 };
    let phase = (tick % cycle) * GAIT.len() as u64 / cycle;
    GAIT[(phase as usize + id * 5) % GAIT.len()]
}

fn slot(kit: Kit, frame: usize) -> [usize; 3] {
    let index = kit as usize * FRAMES + frame;
    [index % 5, index / 5 % ROWS, index / (5 * ROWS)]
}

pub(super) fn pose(u: &Unit, tick: u64, id: usize) -> [f32; 2] {
    let kit = match u.role {
        Role::AntiTank => Kit::Launcher,
        Role::Scout => Kit::Scout,
        _ => Kit::Rifle,
    };
    let moving = u.body.motion == Motion::Moving;
    let frame = if u.aid.down() {
        12
    } else if u.aid.helping {
        if (tick / 9 + id as u64).is_multiple_of(2) {
            13
        } else {
            15
        }
    } else if u.reaction.prone() || u.flash >= 3 {
        shot_frame(u.flash, u.reaction.prone())
    } else if moving {
        // A longer contact interval on soft ground. Use the simulation clock
        // so pausing and replaying leave stride timing unchanged.
        walk_frame(tick, id, u.body.speed < 0.7 || u.aid.leg)
    } else if u.aim.is_some() || u.flash > 0 {
        9
    } else if u.target.is_some() {
        17
    } else if u.aid.hand || u.aid.leg {
        14
    } else {
        0
    };
    pose_tile(kit, frame)
}

pub(super) fn display_pose(kit: usize, frame: usize) -> [f32; 2] {
    let kit = match kit {
        1 => Kit::Scout,
        2 => Kit::Launcher,
        _ => Kit::Rifle,
    };
    pose_tile(kit, frame % 20)
}

fn pose_tile(kit: Kit, frame: usize) -> [f32; 2] {
    let [x, y, z] = slot(kit, frame);
    // Z tile bit shares the first offset. Turret channels are free on foot.
    [(x + 5 * z) as f32, y as f32]
}

struct Model<'a> {
    cells: &'a mut [u8],
    offset: [usize; 3],
}
impl Model<'_> {
    // Elliptic capsules with a uniform outer layer. A bound per part avoids
    // scanning the entire tile for each pouch, limb or boot.
    fn part(&mut self, id: u8, material: u8, a: Vec3, b: Vec3, r: Vec3) {
        let a = a + CENTRE;
        let b = b + CENTRE;
        let axis = (b - a) / r;
        let inv = 1. / axis.length_squared().max(0.001);
        let lo = (a.min(b) - r).floor().max(Vec3::ZERO).as_uvec3();
        let hi = (a.max(b) + r).ceil().min(vec3(24., 48., 80.)).as_uvec3();
        let [dx, dy, dz] = self.offset;
        for z in lo.z..hi.z {
            for y in lo.y..hi.y {
                for x in lo.x..hi.x {
                    let v = (vec3(x as f32, y as f32, z as f32) + 0.5 - a) / r;
                    let d = (v - axis * (v.dot(axis) * inv).clamp(0., 1.)).length_squared();
                    if d > 1. {
                        continue;
                    }
                    let shade = if material == CLOTH || (material == SKIN && r.max_element() > 1.5)
                    {
                        if d < 0.12 {
                            BONE
                        } else if d < 0.48 {
                            MUSCLE
                        } else {
                            material
                        }
                    } else {
                        material
                    };
                    let index = x as usize
                        + dx
                        + SIZE[0] as usize
                            * (y as usize + dy + SIZE[1] as usize * (z as usize + dz));
                    // Group fabric patches along the segment, independent of atlas tile.
                    // Use only the outer cloth layer so the tissue IDs stay intact.
                    let shade = if shade == CLOTH {
                        let along = (v.dot(axis) * inv).clamp(0., 1.);
                        let section = (along * (b - a).length() / 2.8) as u32;
                        let radial = v - axis * along;
                        let sector = u32::from(radial.x > 0.2) + 2 * u32::from(radial.z > -0.25);
                        match (section * 11 + sector * 3 + u32::from(id) * 5) % 7 {
                            0 => WEB,
                            2 | 4 => CANVAS,
                            _ => CLOTH,
                        }
                    } else {
                        shade
                    };
                    self.cells[index] = (id << 4) | shade;
                }
            }
        }
    }

    fn bake(&mut self, kit: Kit, frame: usize) {
        let prone = matches!(frame, 11 | 12 | 18 | 25);
        let casualty = frame == 12;
        let aid = matches!(frame, 13 | 15);
        let reach = if frame == 15 { 1. } else { 0. };
        let phase = GAIT.iter().position(|&pose| pose == frame);
        let walk = phase.is_some();
        let phase = phase.unwrap_or(0);
        let aim = matches!(frame, 9..=11 | 16..=19 | 24 | 25);
        let recoil = match frame {
            10 => 1.45,
            24 => 1.05,
            25 => 0.38,
            16 => 0.62,
            18 => 0.85,
            19 => 0.18,
            _ => 0.,
        };
        let (swing, lift) = (phase as f32 * std::f32::consts::FRAC_PI_6).sin_cos();
        let hip = if prone {
            vec3(0., 4., -6.)
        } else if aid {
            vec3(0., 12. - reach, reach)
        } else {
            vec3(
                if walk { -swing * 0.8 } else { 0. },
                if walk { 18.6 - swing.abs() * 1.2 } else { 20. },
                0.,
            )
        };
        let neck = if prone {
            vec3(0., 5., 7. - recoil)
        } else {
            hip + vec3(
                0.,
                if aid {
                    10. - reach
                } else if aim || frame == 14 {
                    11.
                } else {
                    12.
                },
                if frame == 14 {
                    4.
                } else if aim {
                    2.75
                } else if aid {
                    6. + reach * 1.5
                } else if walk {
                    3.5
                } else {
                    1.
                } - recoil,
            )
        };
        let head = neck
            + if prone {
                vec3(0., if casualty { 0. } else { 2. }, 4.)
            } else {
                if aid {
                    vec3(0., 3.5, 3.5)
                } else if aim {
                    vec3(1., 4.3, 2.)
                } else {
                    vec3(0., 5., 1.)
                }
            };
        let up = if prone { Vec3::Z } else { Vec3::Y };
        let front = if prone { -Vec3::Y } else { Vec3::Z };
        self.part(
            1,
            CLOTH,
            hip,
            neck,
            if prone {
                vec3(5., 3.6, 4.)
            } else {
                vec3(5., 4., 3.5)
            },
        );
        self.part(
            1,
            BOOT,
            hip,
            hip,
            if prone {
                vec3(5.4, 4., 1.6)
            } else {
                vec3(5.4, 1.6, 4.)
            },
        );
        // A fitted yoke and belt kit in the trunk frame leave the waist and
        // elbows clear, even when the soldier rotates into the prone pose.
        let chest = hip.lerp(neck, 0.72);
        let collar = neck + up * 1.4;
        self.part(
            1,
            CANVAS,
            collar - Vec3::X * 2.,
            collar + Vec3::X * 2.,
            Vec3::splat(2.1),
        );
        let placket = chest + front * 3.35;
        self.part(
            1,
            WEB,
            placket - up * 3.,
            placket + up * 2.,
            Vec3::splat(0.85),
        );
        if !prone {
            let buckle = hip + front * 4.;
            self.part(1, STEEL, buckle, buckle, vec3(1.4, 0.9, 0.85));
            let flask = hip - Vec3::X * 4.6 - front * 1.6;
            self.part(1, WEB, flask, flask + up * 2., vec3(1.65, 1.2, 1.6));
            let cap = flask + up * 3.2;
            self.part(1, STEEL, cap, cap, Vec3::splat(0.93));
            for side in [-1., 1.] {
                let pouch = placket + Vec3::X * side * 2.65;
                self.part(1, CANVAS, pouch - up * 1.1, pouch + up, vec3(1.7, 1.1, 1.1));
                let lip = pouch + up + front * 0.85;
                self.part(1, WEB, lip, lip, vec3(1.65, 0.9, 0.88));
            }
        }
        let back = hip.lerp(neck, 0.65) - front * 4.;
        self.part(1, WEB, back - up * 2., back + up * 2., vec3(4.2, 2.7, 2.7));
        // One sample is 4.17 cm. Keep helmet width near 30 cm and leave
        // the lower face distinct from the collar, even when shouldered.
        self.part(2, SKIN, head, head, vec3(2.35, 3.15, 2.6));
        let jaw = head + vec3(0., -1.75, 1.1);
        self.part(
            2,
            SKIN,
            jaw - Vec3::X,
            jaw + Vec3::X,
            vec3(1.14, 1.26, 1.37),
        );
        let brow = head + vec3(0., 0., 2.25);
        self.part(
            2,
            BOOT,
            brow - Vec3::X * 1.6,
            brow + Vec3::X * 1.6,
            vec3(0.85, 1., 0.8),
        );
        let cap = head + Vec3::Y * 1.9;
        self.part(2, CANVAS, cap, cap, vec3(3.4, 2.7, 3.4));
        self.part(2, WEB, cap - Vec3::Y, cap - Vec3::Y, vec3(3.6, 0.8, 3.8));
        // Helmet webbing, two ear cups, chin straps and a raised nose bridge.
        let peak = cap + vec3(0., -1., 3.);
        self.part(
            2,
            WEB,
            peak - Vec3::X * 1.5,
            peak + Vec3::X * 1.5,
            vec3(1., 0.75, 1.15),
        );
        let nose = head + vec3(0., -1., 2.55);
        self.part(2, SKIN, nose, nose, Vec3::splat(1.));
        for side in [-1., 1.] {
            let ear = head + vec3(side * 2.55, -0.4, 0.);
            self.part(2, WEB, ear, ear + Vec3::Y, vec3(0.95, 1.5, 1.4));
            self.part(
                2,
                BOOT,
                ear,
                head + vec3(side * 1.2, -2.5, 1.6),
                Vec3::splat(0.74),
            );
            let seam = cap + Vec3::X * side * 1.5;
            self.part(
                2,
                WEB,
                seam + Vec3::Y * 2.,
                seam + vec3(0., 1.4, 2.),
                Vec3::splat(0.86),
            );
        }
        let stock = if prone {
            vec3(2., 3., 8. - recoil)
        } else {
            neck + vec3(
                3. + if walk { lift * 0.7 } else { 0. },
                if frame == 17 {
                    -0.65
                } else if aim {
                    0.75
                } else if walk {
                    -3. + swing.abs() * 0.55
                } else {
                    -3.
                },
                2.,
            )
        };
        let muzzle = stock
            + vec3(
                -1.,
                if casualty {
                    -1.
                } else if frame == 19 {
                    -0.45
                } else if frame == 17 {
                    -2.75
                } else if aim {
                    recoil * 1.5
                } else if walk {
                    -5.5 + 0.9 * swing
                } else {
                    -6.
                },
                if matches!(kit, Kit::Scout) { 17. } else { 22. },
            );
        for (i, side) in [-1., 1.].into_iter().enumerate() {
            let arm = 3 + 2 * i as u8;
            let leg = arm + 4;
            let thigh = hip + Vec3::X * side * 2.45;
            let (stride, clearance, toe) = step(phase + 6 * i);
            let ankle = if prone {
                vec3(side * if casualty { 7. } else { 4. }, 2., -23.)
            } else if aid && i == 1 {
                vec3(3., 2., -9.)
            } else {
                vec3(
                    side * 3.,
                    2. + if walk { clearance } else { 0. },
                    if walk {
                        stride
                    } else if aid {
                        8.
                    } else {
                        -2. * side
                    },
                )
            };
            let knee = if aid && i == 1 {
                vec3(3., 2., 0.)
            } else {
                thigh.lerp(ankle, 0.5)
                    + if prone {
                        vec3(side * 1.5, 0., 0.)
                    } else {
                        let bend = (88. - thigh.distance_squared(ankle) * 0.25).max(0.).sqrt();
                        // Bend perpendicular to the thigh-ankle axis so the
                        // knee maintains equal segment lengths through swing.
                        let leg_dir = ankle - thigh;
                        vec3(0., leg_dir.z, -leg_dir.y).normalize_or_zero() * bend
                    }
            };
            self.part(leg, CLOTH, thigh, knee, Vec3::splat(2.35));
            self.part(leg + 1, CLOTH, knee, ankle, Vec3::splat(1.95));
            self.part(
                leg + 1,
                BOOT,
                ankle,
                ankle
                    + if prone {
                        -Vec3::Z * 2.6
                    } else {
                        vec3(0., if walk { toe } else { 0. }, 2.6)
                    },
                vec3(2., 2., 2.),
            );
            let cargo = thigh.lerp(knee, 0.38) + Vec3::X * side * 1.95;
            self.part(leg, CANVAS, cargo, cargo + up * 1.5, vec3(1., 1.3, 1.75));
            self.part(
                leg,
                WEB,
                cargo + up * 1.7,
                cargo + up * 1.7,
                vec3(1.2, 0.75, 1.8),
            );
            let pad = knee + front * 1.7;
            self.part(leg, WEB, pad, pad + up, vec3(1.7, 1.3, 1.3));
            let shoulder =
                neck + Vec3::X * side * 4.6 - Vec3::Z * if walk { stride * 0.16 } else { 0. };
            let strap = neck + Vec3::X * (side * 2.7) + front * 2.6;
            let belt = hip + Vec3::X * (side * 2.) + front * 3.;
            self.part(1, WEB, strap, belt, Vec3::splat(0.95));
            self.part(
                1,
                WEB,
                strap,
                back + Vec3::X * (side * 2.7) + up * 3.,
                Vec3::splat(1.),
            );
            let pocket = back + Vec3::X * (side * 2.) - front * 2.;
            self.part(
                1,
                CANVAS,
                pocket - up * 1.5,
                pocket + up * 0.8,
                Vec3::splat(1.6),
            );
            let hand = if casualty {
                vec3(8. * side, 1.8, if i == 1 { 4. } else { 12. })
            } else if aid {
                vec3(side * (3. - reach), 9. - reach * 3., 13. + reach * 2.)
            } else if frame == 14 && i == 0 {
                vec3(-6., 18., 0.)
            } else {
                stock.lerp(muzzle, if i == 0 { 0.51 } else { 0.20 }) - Vec3::Y * 1.2
            };
            let elbow = if prone {
                vec3(7. * side, 2., 10.)
            } else if aid {
                vec3((7. - reach) * side, 16. - reach * 3., 8. + reach * 2.)
            } else if frame == 14 && i == 0 {
                vec3(-7., 25., 0.)
            } else {
                shoulder.lerp(hand, 0.48) + vec3(2. * side, -5., -2.)
            };
            self.part(arm, CLOTH, shoulder, elbow, Vec3::splat(2.));
            self.part(
                arm,
                PATCH,
                shoulder.lerp(elbow, 0.37),
                shoulder.lerp(elbow, 0.37),
                vec3(2.2, 1.2, 2.2),
            );
            self.part(arm + 1, CLOTH, elbow, hand, Vec3::splat(1.7));
            self.part(arm + 1, BOOT, hand, hand, Vec3::splat(1.85));
            self.part(1, CANVAS, belt, belt + up * 3., vec3(1.9, 1.3, 1.3));
            let flap = belt + up * 2.5 + front;
            self.part(1, WEB, flap, flap, vec3(1.8, 0.95, 0.95));
        }
        if !aid && !casualty {
            self.part(6, WOOD, stock, stock.lerp(muzzle, 0.58), vec3(1.1, 1.6, 1.));
            self.part(
                6,
                STEEL,
                stock.lerp(muzzle, 0.38),
                muzzle,
                Vec3::splat(0.88),
            );
            let receiver = stock.lerp(muzzle, 0.24);
            self.part(
                6,
                STEEL,
                receiver,
                stock.lerp(muzzle, 0.42),
                vec3(1.1, 1.35, 1.),
            );
            // Construct fittings along the barrel so firing, walking and
            // lowered carry poses share a consistent sight line.
            let axis = (muzzle - stock).normalize_or(Vec3::Z);
            let sight_up = axis.cross(Vec3::X).normalize_or(Vec3::Y);
            let guard = stock.lerp(muzzle, 0.55);
            self.part(
                6,
                WOOD,
                guard - axis * 1.6,
                guard + axis * 1.6,
                vec3(1.2, 1.18, 1.),
            );
            let ferrule = guard + axis * 1.55;
            self.part(6, STEEL, ferrule, ferrule, vec3(1.35, 1.33, 0.83));
            self.part(6, BOOT, stock, stock - axis, vec3(1.17, 1.68, 0.91));
            self.part(6, STEEL, muzzle - axis, muzzle, Vec3::splat(1.07));
            // The scout's compact sight and the sling follow the rifle during recoil.
            if matches!(kit, Kit::Scout) {
                let base = stock.lerp(muzzle, 0.29);
                self.part(6, STEEL, base, base + sight_up * 2., Vec3::splat(0.9));
                self.part(
                    6,
                    BOOT,
                    receiver + sight_up * 2.2,
                    stock.lerp(muzzle, 0.48) + sight_up * 2.2,
                    Vec3::splat(1.1),
                );
            }
            if !prone {
                let loop_point = stock.lerp(muzzle, 0.31) - Vec3::Y * 4.7;
                self.part(6, WEB, stock, loop_point, Vec3::splat(0.8));
                self.part(
                    6,
                    WEB,
                    loop_point,
                    stock.lerp(muzzle, 0.62),
                    Vec3::splat(0.8),
                );
            }
            let sight = muzzle.lerp(stock, 0.14);
            self.part(6, STEEL, sight, sight + sight_up * 1.6, Vec3::splat(0.9));
            let mag = stock.lerp(muzzle, 0.32);
            let heel = mag - sight_up * if prone { 2. } else { 3. } + axis * 0.6;
            self.part(6, STEEL, mag, heel, vec3(0.95, 0.85, 1.45));
            self.part(6, BOOT, heel, heel + axis * 0.6, vec3(1.03, 0.8, 1.32));
        }
        match kit {
            Kit::Launcher => {
                let tube = back + Vec3::X * 4. - front * 2.;
                self.part(1, STEEL, tube - up * 10., tube + up * 11., Vec3::splat(1.7));
                self.part(1, WEB, tube - up * 3., tube + up * 5., Vec3::splat(2.));
                for h in [-3., 5.] {
                    let clamp = tube + up * h;
                    let radii = if prone {
                        vec3(2.3, 2.3, 0.8)
                    } else {
                        vec3(2.3, 0.8, 2.3)
                    };
                    self.part(1, BOOT, clamp, clamp, radii);
                }
                self.part(1, CANVAS, tube + up * 9., tube + up * 10., Vec3::splat(2.2));
                self.part(
                    1,
                    CANVAS,
                    tube - up * 10.,
                    tube - up * 8.,
                    Vec3::splat(2.25),
                );
            }
            Kit::Scout => {
                // Field radio, battery and shoulder-mounted handset.
                let radio = back - front * 2.9;
                self.part(1, WEB, radio - up * 2., radio + up * 2., Vec3::splat(2.3));
                let battery = radio - up * 1.6 - front * 1.7;
                self.part(
                    1,
                    BOOT,
                    battery - Vec3::X * 1.5,
                    battery + Vec3::X * 1.5,
                    Vec3::splat(1.15),
                );
                let handset = neck - Vec3::X * 3.2 + front * 3.;
                self.part(1, STEEL, handset - up * 2., handset, Vec3::splat(1.14));
                let aerial = back - Vec3::X * 3. - front * 2.;
                self.part(1, STEEL, aerial, aerial + up * 13., Vec3::splat(0.95));
                self.part(
                    1,
                    BOOT,
                    aerial - up * 2.,
                    aerial + up * 2.,
                    vec3(1.65, 1.4, 1.6),
                );
            }
            Kit::Rifle => {
                // Bedroll and two compression straps on the top of the pack.
                let roll = back + up * 3.5 - front * 1.8;
                self.part(
                    1,
                    CANVAS,
                    roll - Vec3::X * 3.5,
                    roll + Vec3::X * 3.5,
                    Vec3::splat(1.8),
                );
                for side in [-1., 1.] {
                    let tie = roll + Vec3::X * (side * 2.5);
                    self.part(1, WEB, tie, tie, vec3(0.95, 2.1, 2.1));
                }
            }
        }
    }
}

pub(super) fn atlas() -> Vec<u8> {
    let mut cells = vec![0; SIZE.iter().product::<u32>() as usize];
    for kit in [Kit::Rifle, Kit::Launcher, Kit::Scout] {
        for frame in 0..FRAMES {
            let offset = slot(kit, frame);
            Model {
                cells: &mut cells,
                offset: std::array::from_fn(|i| offset[i] * TILE[i]),
            }
            .bake(kit, frame);
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn planted_foot_and_recoil_cycle() {
        for phase in 0..12 {
            let a = step(phase);
            let b = step(phase + 6);
            assert_eq!(a.1.min(b.1), 0.);
            assert!(a.1 + a.2 >= 0.);
            if phase < 6 {
                assert!((a.0 - step(phase + 1).0 - 8. / 3.).abs() < 1e-5);
            }
        }
        assert_eq!(
            [9, 8, 6, 4, 1].map(|f| shot_frame(f, false)),
            [10, 24, 16, 19, 9]
        );
        assert_eq!([9, 6, 1].map(|f| shot_frame(f, true)), [18, 25, 11]);
    }
    #[test]
    fn full_stride_is_periodic_at_both_cadences() {
        for (cycle, slow) in [(12, false), (18, true)] {
            let mut seen = std::collections::HashSet::new();
            for tick in 0..cycle {
                let frame = walk_frame(tick, 7, slow);
                assert_eq!(frame, walk_frame(tick + cycle, 7, slow));
                seen.insert(frame);
            }
            assert_eq!(seen.len(), GAIT.len());
        }
    }
    #[test]
    fn tiles_are_unique_and_all_joints_survive_baking() {
        let atlas = atlas();
        let mut used = std::collections::HashSet::new();
        for kit in [Kit::Rifle, Kit::Launcher, Kit::Scout] {
            for frame in 0..FRAMES {
                let [x, y, z] = slot(kit, frame);
                assert!(used.insert([x, y, z]));
                let mut joints = 0u16;
                let mut material = 0u16;
                for k in z * 80..z * 80 + 80 {
                    for j in y * 48..y * 48 + 48 {
                        let start = x * 24 + 120 * (j + SIZE[1] as usize * k);
                        for &key in &atlas[start..start + 24] {
                            joints |= 1 << (key >> 4);
                            material |= 1 << (key & 15);
                        }
                    }
                }
                assert_eq!(joints, 0x7ff, "missing joint in frame {frame}");
                for layer in [CLOTH, MUSCLE, BONE] {
                    assert_ne!(material & (1 << layer), 0);
                }
            }
        }
    }
}
