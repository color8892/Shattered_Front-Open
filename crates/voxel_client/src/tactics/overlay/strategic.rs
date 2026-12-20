//! Strategic overlay. All placement and hit tests use only confirmed contacts.
use super::*;
use voxel_sim::battle::{COUNT, damage::FULL_FUEL, logistics};
const SIZE: egui::Vec2 = egui::Vec2::new(62., 32.);
#[derive(Clone, Copy)]
struct Badge {
    member: usize,
    bits: u128,
    anchor: Pos2,
    rect: Rect,
}

fn place(anchor: Pos2, side: f32, occupied: &[Rect]) -> Rect {
    let rect = |col: i32, row: i32| {
        Rect::from_center_size(
            anchor + vec2(side * (39. + 67. * col as f32), row as f32 * 37.),
            SIZE,
        )
    };
    for radius in 0..=24 {
        for col in 0..=radius {
            for row in [radius - col, col - radius] {
                let r = rect(col, row);
                if occupied.iter().all(|s| !r.expand(2.).intersects(*s)) {
                    return r;
                }
            }
        }
    }
    rect(0, 25)
}

fn layout(s: &Snapshot, plane: &CameraPlane) -> Vec<Badge> {
    let mut badges: Vec<Badge> = Vec::with_capacity(COUNT);
    let mut occupied = Vec::with_capacity(COUNT + 3);
    for i in 0..3 {
        occupied.push(objectives::rect(plane, i));
    }
    for (i, u) in s.units.iter().enumerate() {
        if !s.visible(i) || u.destroyed {
            continue;
        }
        let anchor = plane.at(centre(u));
        if let Some(b) = badges.iter_mut().find(|b| {
            let first = &s.units[b.member];
            first.team == u.team
                && first.role == u.role
                && b.anchor.distance(anchor) < 46.
                && (u.team != 0 || s.groups[b.member] == s.groups[i])
        }) {
            b.bits |= 1 << i;
            continue;
        }
        let rect = place(anchor, if u.team == 0 { -1. } else { 1. }, &occupied);
        occupied.push(rect);
        badges.push(Badge {
            member: i,
            bits: 1 << i,
            anchor,
            rect,
        });
    }
    badges
}

pub(in crate::tactics) fn pick(s: &Snapshot, plane: &CameraPlane, at: Pos2) -> Option<usize> {
    layout(s, plane)
        .iter()
        .find(|b| b.rect.contains(at))
        .map(|b| b.member)
}

fn warning(current: u16, max: u16) -> Option<C> {
    if max == 0 {
        None
    } else if current == 0 {
        Some(RED)
    } else if u32::from(current) * 10 <= u32::from(max) * 3 {
        Some(GOLD)
    } else {
        None
    }
}

fn role(p: &Painter, at: Pos2, r: Role, ink: C) {
    let line = |a: egui::Vec2, b: egui::Vec2| p.line_segment([at + a, at + b], (1.8, ink));
    match r {
        Role::Tank => {
            p.add(Shape::ellipse_stroke(at, vec2(9., 5.), (2., ink)));
        }
        Role::Rifle => {
            line(vec2(-8., -5.), vec2(8., 5.));
            line(vec2(-8., 5.), vec2(8., -5.));
        }
        Role::Scout => {
            line(vec2(-8., 5.), vec2(8., -5.));
            p.circle_filled(at, 3., ink);
        }
        Role::AntiTank => {
            line(vec2(-8., 5.), vec2(0., -6.));
            line(vec2(8., 5.), vec2(0., -6.));
            line(vec2(-8., 5.), vec2(8., 5.));
        }
    }
}

pub(super) fn draw(p: &Painter, s: &Snapshot, plane: &CameraPlane, mask: u128) {
    let badges = layout(s, plane);
    let mut targets = 0u128;
    for (i, u) in s.units.iter().enumerate() {
        if mask & (1 << i) != 0
            && u.team == 0
            && !u.destroyed
            && let Some(id) = u.target
            && id < COUNT
            && s.visible(id)
        {
            targets |= 1 << id;
        }
    }
    for b in &badges {
        let friend = s.units[b.member].team == 0;
        let ink = if friend { MINT } else { RED };
        p.line_segment([b.anchor, b.rect.center()], (2.8, INK));
        p.line_segment([b.anchor, b.rect.center()], (1., ink));
        p.circle_filled(b.anchor, 3.5, INK);
        p.circle_filled(b.anchor, 2., ink);
    }
    for b in badges {
        let u = &s.units[b.member];
        let c = b.rect.center();
        let friend = u.team == 0;
        let ink = if friend { MINT } else { RED };
        let chosen = mask & b.bits != 0;
        let targeted = targets & b.bits != 0;
        if chosen || targeted {
            p.rect_stroke(
                b.rect.expand(2.),
                4,
                (1.8, if targeted { GOLD } else { SELECT }),
                StrokeKind::Inside,
            );
        }
        let stroke = Stroke::new(1.7, ink);
        if friend {
            p.rect_filled(b.rect, 3, INK);
            p.rect_stroke(b.rect, 3, stroke, StrokeKind::Inside);
        } else {
            p.add(Shape::convex_polygon(
                vec![
                    c + vec2(-31., 0.),
                    c + vec2(-20., -15.),
                    c + vec2(20., -15.),
                    c + vec2(31., 0.),
                    c + vec2(20., 15.),
                    c + vec2(-20., 15.),
                ],
                INK,
                stroke,
            ));
        }
        role(p, c - vec2(10., 0.), u.role, ink);
        p.text(
            c + vec2(10., 0.),
            Align2::CENTER_CENTER,
            b.bits.count_ones().to_string(),
            FontId::proportional(15.),
            PAPER,
        );
        if !friend {
            continue;
        }
        let mut injured = None;
        let mut ammo = None;
        for (i, m) in s
            .units
            .iter()
            .enumerate()
            .filter(|(i, _)| b.bits & (1 << i) != 0)
        {
            if m.aid.down() {
                if !m.aid.stable() {
                    injured = Some(RED);
                } else {
                    injured = injured.or(Some(GOLD));
                }
            }
            let stock = m.systems.stores;
            let alert = if tank(m) {
                warning(stock.ammo, stock.capacity)
            } else {
                warning(s.logistics.rounds[i], logistics::capacity(m.role))
            };
            if alert == Some(RED) || ammo.is_none() {
                ammo = alert;
            }
        }
        let fuel = if tank(u) {
            warning(u.systems.stores.fuel, FULL_FUEL)
        } else {
            None
        };
        for (idx, (label, tint)) in [
            ("+", injured),
            ("A", ammo),
            ("F", fuel),
            ("!", (tank(u) && disabled_vehicle(u)).then_some(RED)),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(color) = tint {
                let a = c + vec2(idx as f32 * 14. - 21., -14.);
                p.circle_filled(a, 7., color);
                p.text(
                    a,
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(12.),
                    INK,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_contacts_clear_each_other_and_objective() {
        let c = pos2(450., 330.);
        let mut taken = vec![Rect::from_center_size(c, vec2(24., 22.))];
        for i in 0..COUNT {
            let r = place(c, if i < voxel_sim::battle::RED { -1. } else { 1. }, &taken);
            assert!(taken.iter().all(|b| !r.intersects(*b)));
            taken.push(r);
        }
    }
    #[test]
    fn ammo_and_fuel_boundaries() {
        assert_eq!(warning(0, 40), Some(RED));
        assert_eq!(warning(12, 40), Some(GOLD));
        assert_eq!(warning(13, 40), None);
        assert_eq!(warning(0, 0), None);
    }
}
