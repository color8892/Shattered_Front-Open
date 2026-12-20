//! Map and order strip share hit geometry. Only confirmed contacts enter this layer.
use super::*;
use voxel_sim::battle::{Order, fog::View as Intel};
use voxel_sim::{
    battle::{
        objectives::CENTRES,
        reserve::{self, Kind, Status},
    },
    map::SIDE,
};

pub(in crate::tactics) fn chart(size: Vec2) -> Rect {
    if size.x < 990. || size.y < 560. {
        return Rect::NOTHING;
    }
    let edge = (size.y * 0.235).clamp(150., 214.);
    Rect::from_min_size(pos2(size.x - 16. - edge, 88.), vec2(edge, edge))
}

fn supply(size: Vec2) -> Rect {
    if !chart(size).is_positive() {
        return Rect::NOTHING;
    }
    Rect::from_min_size(pos2(16., 88.), vec2(236., 270.))
}
fn button(r: Rect, i: usize) -> Rect {
    Rect::from_min_size(
        r.min + vec2(10. + 110. * (i % 2) as f32, 94. + 35. * (i / 2) as f32),
        vec2(106., 31.),
    )
}
pub(super) fn blocked(size: Vec2, p: Pos2) -> bool {
    supply(size).contains(p) || chart(size).contains(p)
}
pub(in crate::tactics) fn enlist(size: Vec2, p: Pos2) -> Option<Kind> {
    let r = supply(size);
    if !r.contains(p) {
        return None;
    }
    [Kind::Rifle, Kind::Tank]
        .into_iter()
        .enumerate()
        .find_map(|(i, k)| button(r, i).contains(p).then_some(k))
}

pub(in crate::tactics) fn action(size: Vec2, p: Pos2, mask: u128) -> Option<Order> {
    if let Some(kind) = enlist(size, p) {
        return Some(Order::Reinforce { kind });
    }
    let r = supply(size);
    if !r.contains(p) {
        return None;
    }
    for (i, role) in [Role::Rifle, Role::AntiTank, Role::Scout]
        .into_iter()
        .enumerate()
    {
        if button(r, 2 + i).contains(p) {
            return Some(Order::Recruit { role });
        }
    }
    if mask == 0 {
        return None;
    }
    if button(r, 6).contains(p) {
        return Some(Order::Refill { mask });
    }
    if button(r, 7).contains(p) {
        return Some(Order::Merge { mask });
    }
    None
}

fn inner(r: Rect) -> Rect {
    r.shrink2(vec2(8., 19.))
}
// Keep equal scales for both axes, with north up.
pub(super) fn world_rect(r: Rect) -> Rect {
    Rect::from_center_size(
        inner(r).center(),
        vec2(inner(r).height(), inner(r).height()),
    )
}

pub(in crate::tactics) fn location(size: Vec2, point: Pos2) -> Option<[f32; 2]> {
    let r = chart(size);
    if !r.contains(point) {
        return None;
    }
    let canvas = world_rect(r);
    if !canvas.contains(point) {
        return None;
    }
    let p = (point - canvas.min) * (SIDE as f32 / canvas.width());
    Some([p.x, p.y].map(|v| v.clamp(0., (SIDE - 1) as f32)))
}

fn minimap(
    p: &Painter,
    l: &Labels,
    s: &Snapshot,
    plane: &CameraPlane,
    mask: u128,
    r: Rect,
    fog: Option<&Intel>,
) {
    p.rect_filled(r, 5, PANEL);
    let plot = world_rect(r);
    let at = |pos: Vec2| plot.min + vec2(pos.x, pos.y) * (plot.width() / SIDE as f32);
    let clip = p.with_clip_rect(plot);
    clip.rect_filled(plot, 0, C::from_rgb(31, 49, 50));
    if let Some(f) = fog {
        let scale = plot.width() / 250.;
        // One strip per run of explored or visible cells, no per-voxel draw calls.
        for (z, row) in f.cells().chunks(250).enumerate() {
            let mut x = 0;
            for run in row.chunk_by(|a, b| a == b) {
                if run[0] > 0 {
                    let origin = plot.min + vec2(x as f32, z as f32) * scale;
                    clip.rect_filled(
                        Rect::from_min_size(origin, vec2(run.len() as f32 * scale, scale.max(1.))),
                        0,
                        if run[0] == 2 {
                            C::from_rgb(68, 107, 98)
                        } else {
                            C::from_rgb(49, 69, 69)
                        },
                    );
                }
                x += run.len();
            }
        }
        for &[x, z] in f.flashes() {
            clip.circle_stroke(at(Vec2::new(x as f32, z as f32)), 4., (1.2, GOLD));
        }
    }
    for i in 0..5 {
        let grid = (i as f32 + 0.5) * SIDE as f32 / 5.;
        let a = at(Vec2::splat(grid));
        let pen = (1., C::from_rgb(63, 83, 81));
        clip.line_segment([pos2(a.x, plot.top()), pos2(a.x, plot.bottom())], pen);
        clip.line_segment([pos2(plot.left(), a.y), pos2(plot.right(), a.y)], pen);
    }
    for ([x, z], site) in CENTRES.into_iter().zip(s.objectives.points) {
        let colour = if site.contested {
            GOLD
        } else {
            match site.owner {
                Some(0) => MINT,
                Some(_) => RED,
                None => GREY,
            }
        };
        clip.circle_filled(at(Vec2::new(x as f32, z as f32)), 1.8, colour);
    }
    let half_w = plane.right * plane.centre.x / plane.scale;
    let half_h =
        plane.forward * plane.centre.y / (plane.scale * plane.forward.length_squared().max(0.0001));
    let corners = [
        -half_w - half_h,
        half_w - half_h,
        half_w + half_h,
        -half_w + half_h,
    ]
    .map(|offset| at(plane.origin + offset));
    for j in 0..4 {
        clip.line_segment([corners[j], corners[(j + 1) % 4]], (1., PAPER));
    }
    for (i, u) in s.units.iter().enumerate() {
        if !s.visible(i) || u.embarked || u.destroyed {
            continue;
        }
        let [x, _, z] = u.body.position;
        let c = at(Vec2::new(x as f32, z as f32));
        let ink = if u.team != 0 {
            RED
        } else if u.aid.down() {
            GOLD
        } else {
            MINT
        };
        let radius = if tank(u) { 2.8 } else { 1.9 };
        if mask & (1 << i) != 0 {
            clip.circle_stroke(c, radius + 1.3, (1., SELECT));
        }
        clip.circle_filled(c, radius, ink);
    }
    for (offset, key, ink) in [
        (9., "map_title", PAPER),
        (r.height() - 9., "map_actions", GREY),
    ] {
        fit_text(
            p,
            pos2(r.center().x, r.top() + offset),
            Align2::CENTER_CENTER,
            l.text(key),
            FontId::proportional(11.),
            ink,
            r.width() - 6.,
        );
    }
}

pub(super) fn draw(
    p: &Painter,
    l: &Labels,
    s: &Snapshot,
    plane: &CameraPlane,
    mask: u128,
    size: Vec2,
    fog: Option<&Intel>,
) {
    let r = supply(size);
    if !r.is_positive() {
        return;
    }
    minimap(p, l, s, plane, mask, chart(size), fog);
    p.rect_filled(r, 5, PANEL);
    let (pending, ready) = s.objectives.balance(0).unwrap_or_default();
    let count = reserve::population(&s.units, 0);
    let population = if voxel_sim::battle::TANK == 50 {
        let foot = s.units[..voxel_sim::battle::TANK]
            .iter()
            .filter(|u| !u.destroyed)
            .count();
        format!("{foot}/50")
    } else {
        format!("{count}/{}", reserve::POPULATION_CAP)
    };
    for (j, (key, value)) in [
        ("reserve_now", ready.to_string()),
        ("reserve_later", pending.to_string()),
        ("reserve_people", population),
    ]
    .into_iter()
    .enumerate()
    {
        let a = r.min + vec2(12., 18. + 27. * j as f32);
        fit_text(
            p,
            a,
            Align2::LEFT_CENTER,
            l.text(key),
            FontId::proportional(13.),
            GREY,
            137.,
        );
        fit_text(
            p,
            a + vec2(212., 0.),
            Align2::RIGHT_CENTER,
            &value,
            FontId::proportional(16.),
            if j == 0 { MINT } else { PAPER },
            71.,
        );
    }
    p.line_segment(
        [r.min + vec2(11., 86.), r.min + vec2(224., 86.)],
        (1., C::from_rgb(55, 77, 77)),
    );
    for (i, (name, kind)) in [("reserve_rifle", Kind::Rifle), ("reserve_tank", Kind::Tank)]
        .into_iter()
        .enumerate()
    {
        let slot = button(r, i);
        let quote = reserve::order_quote(&s.units, 0, kind, ready);
        let can_buy = quote.is_ok();
        let label = match quote {
            Ok((_, cost)) => format!("{}  {cost}", l.text(name)),
            Err(_) => l.text(name).to_owned(),
        };
        p.rect_filled(slot, 4, C::from_rgb(39, 69, 68));
        fit_text(
            p,
            slot.center(),
            Align2::CENTER_CENTER,
            &label,
            FontId::proportional(13.),
            if can_buy { MINT } else { GREY },
            slot.width() - 4.,
        );
    }
    let selected = mask & FOOT;
    for (i, name) in [
        "add_rifle",
        "add_at",
        "add_scout",
        "grenade",
        "refill",
        "merge",
    ]
    .into_iter()
    .enumerate()
    {
        let slot = button(r, i + 2);
        let (text, enabled) = match i {
            0..=2 => {
                let role = [Role::Rifle, Role::AntiTank, Role::Scout][i];
                let quote = reserve::recruit_quote(&s.units, 0, role, ready);
                (
                    format!(
                        "{}  {}",
                        l.text(name),
                        quote.map_or_else(|_| role.price(0), |(_, v)| v)
                    ),
                    quote.is_ok(),
                )
            }
            3 => {
                let n = fog.map_or(0, |v| (v.grenades() & selected).count_ones());
                (format!("{}  {n}", l.text(name)), n > 0)
            }
            _ => (l.text(name).to_owned(), selected != 0),
        };
        if i != 3 {
            p.rect_filled(slot, 4, C::from_rgb(39, 69, 68));
        }
        fit_text(
            p,
            slot.center(),
            Align2::CENTER_CENTER,
            &text,
            FontId::proportional(12.),
            if enabled { MINT } else { GREY },
            slot.width() - 4.,
        );
    }
    let (key, color) = match s.receipt.status {
        Status::Deployed if s.receipt.cost == 0 => ("merged", MINT),
        Status::Ready if selected != 0 => ("edge", GREY),
        Status::Ready => ("reserve_help", GREY),
        Status::Deployed => ("reserve_sent", MINT),
        Status::Full => ("reserve_full", GOLD),
        Status::Insufficient => ("reserve_cash", GOLD),
        Status::Blocked => ("reserve_blocked", GOLD),
        Status::Ended => ("reserve_ended", GOLD),
    };
    let receipt;
    let message = if s.receipt.status == Status::Deployed && s.receipt.cost != 0 {
        receipt = format!(
            "{}  ×{}  −{}",
            l.text(key),
            s.receipt.mask.count_ones(),
            s.receipt.cost
        );
        &receipt
    } else {
        l.text(key)
    };
    fit_text(
        p,
        r.center_bottom() - vec2(0., 17.),
        Align2::CENTER_CENTER,
        message,
        FontId::proportional(12.),
        color,
        218.,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tank_button_tracks_crew_loss_but_not_immobilisation() {
        use voxel_sim::movement::{Body, Mobility};
        let mut hull = Unit {
            team: 0,
            aid: Default::default(),
            role: Role::Tank,
            flash: 0,
            systems: Default::default(),
            reaction: Default::default(),
            body: Body::new(Mobility::Tank, [0.; 3]),
            yaw: 0.,
            turret_yaw: 0.,
            cooldown: 0,
            embarked: false,
            destroyed: false,
            engine: true,
            tracks: 3,
            crew: false,
            target: None,
            aim: None,
        };
        let button =
            |unit: Unit, points| reserve::order_quote(&[unit], 0, Kind::Tank, points).is_ok();
        let cost = reserve::TANK_COST;
        assert!(!button(hull, cost));
        let mut gun = hull;
        gun.systems
            .strike(voxel_sim::battle::damage::Vehicle::Tank, [13, 15, 78], 32);
        assert!(button(gun, cost));
        assert_eq!(reserve::population(&[gun], 0), 4);
        hull.crew = true;
        assert!(button(hull, cost));
        assert!(!button(hull, cost - 1));
        hull.team = 1;
        assert!(!button(hull, cost));
    }

    #[test]
    fn map_and_reinforcement_controls_share_their_hit_bounds() {
        for size in [Vec2::new(1280., 720.), Vec2::new(1920., 1080.)] {
            for (i, expected) in [
                (2, Order::Recruit { role: Role::Rifle }),
                (
                    3,
                    Order::Recruit {
                        role: Role::AntiTank,
                    },
                ),
                (4, Order::Recruit { role: Role::Scout }),
                (6, Order::Refill { mask: 5 }),
                (7, Order::Merge { mask: 5 }),
            ] {
                assert_eq!(
                    action(size, button(supply(size), i).center(), 5),
                    Some(expected)
                );
            }
            assert_eq!(action(size, button(supply(size), 6).center(), 0), None);
            let area = chart(size);
            let map = world_rect(area);
            assert!(!area.intersects(supply(size)));
            for panel in panel_bounds(size) {
                assert!(!area.intersects(panel) && !supply(size).intersects(panel));
            }
            assert_eq!(location(size, map.left_top()), Some([0.; 2]));
            assert_eq!(location(size, map.right_bottom()), Some([7999.; 2]));
            assert!(
                location(size, map.center())
                    .is_some_and(|at| at.iter().all(|v| (*v - 4000.).abs() < 0.02))
            );
            assert_eq!(
                enlist(size, button(supply(size), 0).center()),
                Some(Kind::Rifle)
            );
            assert_eq!(
                enlist(size, button(supply(size), 1).center()),
                Some(Kind::Tank)
            );
        }
        assert!(!chart(Vec2::new(640., 400.)).is_positive());
    }
}
