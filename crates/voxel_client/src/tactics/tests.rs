use super::*;

#[test]
fn bayonet_only_for_ready_friendly_infantry() {
    let roster = Roster {
        friendly: 511,
        rifles: 255,
        wounded: 1,
        busy: 2,
        ..Default::default()
    };
    assert_eq!(roster.bayonet(0x3ff), Some(Order::Bayonet { mask: 252 }));
    assert_eq!(roster.bayonet(0x303), None);
}

#[test]
fn rescue_filters_mixed_selection_and_busy_units() {
    let roster = Roster {
        friendly: 0x1ff,
        rifles: 255,
        busy: 2,
        groups: [0, 0, 0, 256],
        ..Default::default()
    };
    assert_eq!(
        roster.escape(0x3ff, 0x303, false),
        Some(Order::Escape { mask: 1 })
    );
    assert_eq!(
        roster.escape(0x3ff, 0x303, true),
        Some(Order::Escape { mask: 256 })
    );
    assert_eq!(roster.escape(255, 256, true), None);
    assert_eq!(roster.escape(511, 0, false), None);
}

#[test]
fn click_group_then_one_and_ignore_enemy() {
    let r = Roster {
        friendly: 0b1_1110_1111,
        rifles: 0b1110_1111,
        ..Default::default()
    };
    assert_eq!(r.click(0, 1), r.rifles);
    assert_eq!(r.click(r.rifles, 4), 4);
    assert_eq!(r.click(4, 4), r.rifles);
    assert_eq!(r.click(r.rifles, 1 << 8), 1 << 8);
    assert_eq!(r.click(1 << 8, 0), 0);
    assert_eq!(r.group((1 << 17) | (1 << 8) | 1), r.friendly);
    assert_eq!(r.group((1 << 17) | (1 << 4)), 0);
}

#[test]
fn nearer_wall_blocks_picking_and_unit_wins_ties() {
    assert_eq!(visible_unit(Some((4, 5.)), Some(4.99)), None);
    assert_eq!(visible_unit(Some((4, 5.)), Some(5.)), Some(4));
    assert_eq!(visible_unit(Some((4, 5.)), None), Some(4));
    assert_eq!(visible_unit(Some((COUNT, 5.)), None), None);
    assert_eq!(visible_unit(Some((7, f64::NAN)), None), None);
}

#[test]
fn hud_projection_reverses_camera_ray() {
    let size = Vec2::new(1920., 1080.);
    for (pitch, yaw, width) in [(0.42, -0.61, 127.), (0.85, 2.43, 590.), (1.42, 0.27, 8800.)] {
        let view = View {
            focus: [4036., 3972.],
            width,
            yaw,
            pitch,
            tank: [0.; 2],
            tank_yaw: 0.,
            turret_yaw: 0.,
        };
        let plane = CameraPlane::new(&view, size, 65.);
        for p in [Vec2::new(148., 212.), size * 0.5, Vec2::new(1346., 989.)] {
            let ray = inspect::sight(&view, size, p, 65., 513.);
            let t = (91.2 - ray.origin[1]) / ray.direction[1];
            let projected = plane.at(std::array::from_fn(|i| {
                ray.origin[i] + t * ray.direction[i]
            }));
            assert!(projected.distance(pos2(p.x, p.y)) < 0.05);
        }
    }
}

#[test]
fn command_shortcuts_switch_after_deployment() {
    assert!(matches!(
        shortcut(KeyCode::Space, false),
        Some(Order::Begin)
    ));
    assert!(matches!(shortcut(KeyCode::Space, true), Some(Order::Pause)));
    assert!(matches!(
        shortcut(KeyCode::KeyZ, true),
        Some(Order::Reinforce { kind: Kind::Rifle })
    ));
    assert!(matches!(
        shortcut(KeyCode::KeyB, true),
        Some(Order::Reinforce { kind: Kind::Tank })
    ));
}

#[test]
fn group_hotkeys_and_wounded_orders() {
    let r = Roster {
        friendly: 511,
        rifles: 255,
        groups: [7, 56, 192, 256],
        wounded: 17,
        busy: 19,
    };
    for (key, expected) in [
        (KeyCode::Digit1, 7),
        (KeyCode::Digit2, 56),
        (KeyCode::Digit3, 192),
        (KeyCode::Digit4, 256),
        (KeyCode::Digit5, 255),
        (KeyCode::Digit6, 17),
    ] {
        assert_eq!(r.select_key(key), Some(expected));
    }
    assert_eq!(r.ready(7), 4);
    assert_eq!(r.ready(17), 0);
    assert!(r.evacuate(256).is_none());
    assert_eq!(r.evacuate(7), Some(Order::Evacuate { mask: 1 }));
    assert_eq!(r.evacuate(u128::MAX), Some(Order::Evacuate { mask: 17 }));
}

#[test]
fn last_infantryman_selects_only_his_section_and_can_receive_orders() {
    use voxel_sim::battle::TANK;
    let last = 1u128 << (TANK - 1);
    let tank = 1u128 << TANK;
    let hostile = 1u128 << (COUNT - 1);
    let roster = Roster {
        friendly: FOOT | tank,
        rifles: FOOT,
        ..Default::default()
    };
    let mut groups = [0; COUNT];
    groups[1] = 1;
    groups[TANK - 1] = 1;
    groups[COUNT - 1] = 1;
    let section = roster.sections(last | hostile, &groups);
    assert_eq!(section, last | 2);
    assert_eq!(roster.click(section, last), last);
    assert_eq!(roster.select_key(KeyCode::Digit5), Some(FOOT));
    assert_eq!(
        roster.bayonet(last | tank | hostile),
        Some(Order::Bayonet { mask: last })
    );
}
