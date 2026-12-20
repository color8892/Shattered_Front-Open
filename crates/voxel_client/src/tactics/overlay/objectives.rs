//! Public point control. No enemy counts, reserves or positions appear here.
use super::{
    Align2, C, CameraPlane, FontId, GOLD, GREY, INK, Labels, MINT, PANEL, PAPER, Painter, RED,
    Rect, Vec2, fit_text, pos2, vec2,
};
use voxel_sim::battle::objectives::{CAPTURE, CENTRES, Objectives, Outcome, Point, RADIUS};

fn tint(team: Option<u8>) -> C {
    match team {
        Some(0) => MINT,
        Some(1) => RED,
        _ => GREY,
    }
}
fn badge(p: &Painter, r: Rect, i: usize, s: Point) {
    let ink = if s.contested { GOLD } else { tint(s.owner) };
    p.rect_filled(r, 4, INK);
    p.rect_stroke(r, 4, (1., ink), egui::StrokeKind::Inside);
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        char::from(b'A' + i as u8).to_string(),
        FontId::proportional(13.),
        ink,
    );
    if let Some(team) = s.challenger {
        let a = r.left_bottom() - vec2(0., 1.);
        p.line_segment(
            [
                a,
                a + vec2(r.width() * s.progress as f32 / CAPTURE as f32, 0.),
            ],
            (2., tint(Some(team))),
        );
    }
}

pub(super) fn rect(plane: &CameraPlane, i: usize) -> Rect {
    let [x, z] = CENTRES[i];
    let y = plane.ground as f64;
    let c = plane.at([x as f64, y, z as f64]);
    let step = plane.at([4000., y, 4096.]) - plane.at([4000., y, 4000.]);
    let extra = step.normalized() * (36. - step.length()).max(0.) * (i as f32 - 1.);
    let ry = RADIUS as f32 * plane.scale * plane.forward.length();
    Rect::from_center_size(c + extra - vec2(0., ry.min(72.) * 0.62), vec2(24., 22.))
}

/// Draw the capture footprint in the camera's ground plane.
pub(super) fn markers(p: &Painter, plane: &CameraPlane, o: &Objectives) {
    let rx = RADIUS as f32 * plane.scale;
    let ry = rx * plane.forward.length();
    for (i, [x, z]) in CENTRES.into_iter().enumerate() {
        let point = o.points[i];
        let c = plane.at([f64::from(x), f64::from(plane.ground), f64::from(z)]);
        let ink = if point.contested {
            GOLD
        } else {
            tint(point.owner)
        };
        if rx > 14. {
            p.add(egui::Shape::ellipse_stroke(
                c,
                vec2(rx, ry),
                (1.5, ink.gamma_multiply(0.76)),
            ));
        }
        badge(p, rect(plane, i), i, point);
    }
}

/// Show the nominal release rate in the drill and the latched final result.
pub(super) fn summary(p: &Painter, l: &Labels, size: Vec2, snapshot: &voxel_sim::battle::Snapshot) {
    let o = &snapshot.objectives;
    let center = pos2(size.x * 0.5, size.y * 0.5);
    if size.x >= 500. && size.y >= 260. {
        let r = Rect::from_center_size(pos2(center.x, 84.), vec2(220., 28.));
        p.rect_filled(r, 4, PANEL);
        for (i, point) in o.points.iter().enumerate() {
            badge(
                p,
                Rect::from_center_size(
                    r.left_center() + vec2(19. + i as f32 * 31., 0.),
                    vec2(27., 21.),
                ),
                i,
                *point,
            );
        }
        let disputed = o.points.iter().any(|x| x.contested);
        let (msg, color) = if disputed {
            (l.text("objective_contested").to_owned(), GOLD)
        } else {
            (format!("{} {}", l.text("objective_rate"), o.rate(0)), PAPER)
        };
        fit_text(
            p,
            r.right_center() - vec2(9., 0.),
            Align2::RIGHT_CENTER,
            &msg,
            FontId::proportional(12.),
            color,
            112.,
        );
    }
    if let Some(result) = o.outcome {
        let (key, ink) = match result {
            Outcome::Winner(0) => ("objective_won", MINT),
            Outcome::Winner(_) => ("objective_lost", RED),
            Outcome::Draw => ("objective_draw", GOLD),
        };
        let width = (size.x - 30.).clamp(80., 332.);
        let outer = Rect::from_center_size(center, vec2(width, 158.));
        p.rect_filled(outer, 6, PANEL);
        p.line_segment(
            [
                outer.left_top() + vec2(8., 2.),
                outer.right_top() + vec2(-8., 2.),
            ],
            (3., ink),
        );
        fit_text(
            p,
            center - vec2(0., 36.),
            Align2::CENTER_CENTER,
            l.text(key),
            FontId::proportional(32.),
            ink,
            width - 20.,
        );
        let held = o
            .points
            .iter()
            .filter(|point| point.owner == Some(0))
            .count();
        let secs = snapshot.elapsed_ticks / u64::from(voxel_shared::TICK_HZ);
        let recap = format!(
            "{:02}:{:02}    {}  {held}/3",
            secs / 60,
            secs % 60,
            l.text("role_held")
        );
        fit_text(
            p,
            center + vec2(0., 6.),
            Align2::CENTER_CENTER,
            &recap,
            FontId::proportional(16.),
            PAPER,
            width - 20.,
        );
        fit_text(
            p,
            center + vec2(0., 47.),
            Align2::CENTER_CENTER,
            l.text("objective_restart"),
            FontId::proportional(15.),
            PAPER,
            width - 20.,
        );
    }
}
