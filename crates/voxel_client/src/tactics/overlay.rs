//! Flat, native-resolution HUD. The projection and selection rectangle share a camera.
pub(super) mod board;
mod logistics;
mod objectives;
pub(super) mod strategic;
use super::{CameraPlane, DRAG, Role, Roster, Tactics, centre, tank};
use crate::{
    locale::{Labels, fit_text},
    viewport::View,
};
use egui::{
    Align2, Color32 as C, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2,
};
use glam::Vec2;
use voxel_shared::TICK_HZ;
use voxel_sim::{battle::engagement::Stance, detection::Detection};
use voxel_sim::{
    battle::{FOOT, Snapshot, TANK, Unit},
    movement::Motion,
};

const INK: C = C::from_rgb(13, 24, 29);
const PANEL: C = C::from_rgba_unmultiplied_const(14, 25, 30, 236);
const PAPER: C = C::from_rgb(241, 245, 233);
const GREY: C = C::from_rgb(184, 204, 206);
const GOLD: C = C::from_rgb(255, 200, 103);
const MINT: C = C::from_rgb(121, 244, 201);
const RED: C = C::from_rgb(255, 131, 110);
const SELECT: C = C::from_rgb(195, 255, 217);

fn panel_bounds(size: Vec2) -> [Rect; 5] {
    let [w, h] = size.to_array();
    let box_at = |x, y, bw, bh| Rect::from_min_size(pos2(x, y), vec2(bw, bh));
    let mut boxes = [Rect::NOTHING; 5];
    if w >= 500. && h >= 260. {
        boxes[0] = box_at(16., 16., 203., 60.);
        boxes[1] = box_at(w - 253., 16., 237., 60.);
        boxes[2] = box_at(16., h - 158., 279., 142.);
        if w >= 825. {
            boxes[3] = box_at(w / 2. - 136., 16., 272., 48.);
        }
        if w >= 890. {
            boxes[4] = box_at(w - 586., h - 125., 570., 109.);
        }
    }
    boxes
}

fn warning_rect(size: Vec2) -> Rect {
    Rect::from_center_size(
        pos2(size.x * 0.5, 120.),
        vec2(462f32.min(size.x - 20.), 32.),
    )
}
pub(super) fn over_panel(size: Vec2, p: Pos2, alert: bool) -> bool {
    if size.x >= 500.
        && size.y >= 260.
        && (70.0..=98.).contains(&p.y)
        && (p.x - size.x * 0.5).abs() <= 110.
    {
        return true;
    }
    if alert && size.x >= 500. && size.y >= 260. && warning_rect(size).contains(p) {
        return true;
    }
    logistics::bounds(size).contains(p)
        || board::blocked(size, p)
        || panel_bounds(size).iter().any(|r| r.contains(p))
}

fn glyph(p: &Painter, at: Pos2, armor: bool, ink: C) {
    let rect = Rect::from_center_size(at, vec2(26., 16.));
    p.rect_stroke(rect, 1, Stroke::new(1.7, ink), StrokeKind::Inside);
    if armor {
        p.add(Shape::ellipse_stroke(
            at,
            vec2(8., 4.),
            Stroke::new(1.6, ink),
        ));
    } else {
        p.line_segment([rect.left_top(), rect.right_bottom()], (1.3, ink));
        p.line_segment([rect.left_bottom(), rect.right_top()], (1.3, ink));
    }
}

fn disabled_vehicle(u: &Unit) -> bool {
    let st = u.systems.stores;
    u.engine
        || (tank(u) && (st.escaped || st.ammo == 0 || st.fuel == 0 || st.burning > 0))
        || u.crew
        || u.tracks != 0
        || u.systems.weapon_disabled()
        || u.systems.loader_lost()
        || u.systems.fuel_leak()
}
fn condition(u: &Unit) -> (&'static str, C) {
    if u.aid.evacuating() {
        return ("med_walking", MINT);
    }
    if u.aid.down() {
        if u.aid.stable() {
            return ("med_stable", GOLD);
        }
        if u.aid.treatment > 0 {
            return ("med_treatment", GOLD);
        }
        return ("med_bleed", RED);
    }
    if u.aid.helping {
        return ("med_helping", GOLD);
    }
    if u.aid.leg {
        return ("med_leg", GOLD);
    }
    if u.aid.hand {
        return ("med_hand", GOLD);
    }
    if u.reaction.prone() {
        return ("fire_pinned", RED);
    }
    if u.destroyed {
        return (
            if u.systems.stores.yield_g > 0 {
                "battle_ammo"
            } else {
                "tank_wreck"
            },
            RED,
        );
    }
    if tank(u) {
        let st = u.systems.stores;
        if st.escaped {
            return ("tank_escaped", RED);
        }
        if st.burning > 0 {
            return ("tank_burn", RED);
        }
        if st.ammo == 0 {
            return ("tank_empty", GOLD);
        }
        if st.fuel == 0 {
            return ("tank_dry", GOLD);
        }
    }
    if (u.engine || u.tracks == 3) && (u.crew || u.systems.weapon_disabled()) {
        return ("battle_both", RED);
    }
    if u.engine {
        return ("battle_engine", RED);
    }
    if u.crew {
        return ("battle_crew", RED);
    }
    if u.systems.weapon_disabled() {
        return ("tank_gun", RED);
    }
    match u.tracks {
        1 => return ("track_left", GOLD),
        2 => return ("track_right", GOLD),
        3 => return ("track_both", RED),
        _ => {}
    }
    if u.systems.loader_lost() {
        return ("tank_loader", GOLD);
    }
    if u.systems.fuel_leak() {
        return ("tank_fuel", GOLD);
    }
    if matches!(u.body.motion, Motion::Blocked) {
        return ("battle_blocked", GOLD);
    }
    if u.target.is_some() || u.aim.is_some() {
        return ("battle_engaged", GOLD);
    }
    if u.cooldown > 0 {
        return ("battle_reloading", GOLD);
    }
    match u.body.motion {
        Motion::Moving => ("battle_move", MINT),
        Motion::Arrived => ("battle_arrived", MINT),
        _ => ("battle_ready", MINT),
    }
}

fn panels(
    p: &Painter,
    labels: &Labels,
    s: &Snapshot,
    mask: u128,
    size: Vec2,
    hover: Option<usize>,
) {
    let [title, stats, info, score, keys] = panel_bounds(size);
    if !title.is_positive() {
        return;
    }
    let text = |pt, align, t: &str, sz, color, w| {
        fit_text(p, pt, align, t, FontId::proportional(sz), color, w);
    };
    let left = |pt, t: &str, sz, c, w| text(pt, Align2::LEFT_CENTER, t, sz, c, w);
    let mid = |pt, t: &str, sz, c, w| text(pt, Align2::CENTER_CENTER, t, sz, c, w);
    let txt = |k| labels.text(k);
    for area in [title, info, stats, score, keys] {
        if area.is_positive() {
            p.rect_filled(area, 5, PANEL);
        }
    }
    let a = title.min;
    p.rect_filled(
        Rect::from_min_size(a + vec2(0., 10.), vec2(3., 40.)),
        1,
        GOLD,
    );
    let evac = txt(if s.auto_evac {
        "evac_auto"
    } else {
        "evac_manual"
    });
    let limit = txt(match (s.started.is_none(), s.timed) {
        (true, true) => "limit_on",
        (true, false) => "limit_off",
        (false, true) => "mode_limit",
        (false, false) => "mode_free",
    });
    use voxel_sim::battle::Difficulty;
    let level = txt(match s.difficulty {
        Difficulty::Easy => "ai_easy",
        Difficulty::Normal => "ai_normal",
        Difficulty::Hard => "ai_hard",
    });
    let key = if s.started.is_none() { "F7 " } else { "" };
    left(a + vec2(16., 17.), txt("world_name"), 14., PAPER, 84.);
    text(
        a + vec2(191., 17.),
        Align2::RIGHT_CENTER,
        &format!("{key}AI {level}"),
        13.,
        MINT,
        89.,
    );
    left(
        a + vec2(16., 41.),
        &format!("{evac}   {limit}"),
        12.,
        GOLD,
        180.,
    );
    let at = stats.center();
    if let Some(i) = hover {
        mid(at - vec2(0., 12.), txt("identified"), 13., GREY, 218.);
        mid(
            at + vec2(0., 11.),
            txt(s.intel[i].reason.key()),
            16.,
            RED,
            218.,
        );
    } else {
        let action = if s.paused {
            "resume"
        } else if s.started.is_some() {
            "pause"
        } else {
            "deploy"
        };
        mid(at - vec2(0., 12.), txt(action), 15., GOLD, 218.);
        mid(
            at + vec2(0., 11.),
            txt(if s.timed && (s.started.is_none() || s.paused) {
                "limit_rule"
            } else {
                "inspect_contact"
            }),
            12.,
            PAPER,
            218.,
        );
    }
    if score.is_positive() {
        let time = if s.timed {
            (900 * u64::from(TICK_HZ))
                .saturating_sub(s.elapsed_ticks)
                .div_ceil(u64::from(TICK_HZ))
        } else {
            s.elapsed_ticks / u64::from(TICK_HZ)
        };
        mid(
            score.center(),
            &format!("{:02}  :  {:02}", time / 60, time % 60),
            16.,
            PAPER,
            85.,
        );
        for (team, side, key, c) in [(0, -1., "battle_ours", MINT), (1, 1., "battle_theirs", RED)] {
            let n = s
                .units
                .iter()
                .enumerate()
                .filter(|(i, u)| u.team == team && !u.destroyed && !u.embarked && s.visible(*i))
                .count();
            let at = score.center() + vec2(side * 94., 0.);
            mid(at + vec2(0., -9.), txt(key), 11., c, 72.);
            mid(at + vec2(0., 9.), &format!("{n:02}"), 17., PAPER, 56.);
            p.rect_filled(
                Rect::from_min_size(at + vec2(-32., 22.), vec2(64., 2.)),
                1,
                c,
            );
        }
    }
    if s.started.is_none() || s.paused {
        let r = warning_rect(size);
        p.rect_filled(r, 4, PANEL);
        mid(
            r.center(),
            txt(if s.paused { "paused" } else { "battle_begin" }),
            15.,
            GOLD,
            r.width() - 10.,
        );
    } else if s.squad.heavy_losses {
        let warning = warning_rect(size);
        p.rect_filled(warning, 4, C::from_rgb(113, 38, 29));
        mid(
            warning.center(),
            txt("squad_warning"),
            15.,
            PAPER,
            warning.width() - 12.,
        );
    }
    let a = info.min;
    if mask == 0 {
        left(a + vec2(16., 22.), txt("battle_select"), 18., PAPER, 247.);
        left(a + vec2(16., 49.), txt("battle_again"), 13., GREY, 247.);
    } else {
        let roster = Roster::from_units(&s.units);
        let armor = mask & !roster.rifles != 0;
        let count = mask.count_ones();
        let key = if roster.groups.contains(&mask) || count == 1 {
            match s.units[mask.trailing_zeros() as usize].role {
                Role::Rifle => "role_rifle",
                Role::AntiTank => "role_at",
                Role::Scout => "role_scout",
                Role::Tank => "battle_armor",
            }
        } else if armor {
            "battle_group"
        } else {
            "battle_squad"
        };
        glyph(p, a + vec2(32., 35.), armor, MINT);
        left(a + vec2(61., 22.), txt(key), 18., PAPER, 154.);
        text(
            a + vec2(262., 22.),
            Align2::RIGHT_CENTER,
            &format!("{count:02}"),
            18.,
            MINT,
            39.,
        );
        let first = &s.units[mask.trailing_zeros() as usize];
        let unit = s
            .units
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << *i) != 0)
            .map(|(_, u)| u)
            .min_by_key(|u| {
                if u.aid.down() {
                    (
                        0,
                        if u.aid.stable() {
                            u32::MAX
                        } else {
                            u.aid.bleed
                        },
                    )
                } else if u.aid.busy() || disabled_vehicle(u) {
                    (1, 0)
                } else if u.aid.leg || u.aid.hand || matches!(u.body.motion, Motion::Blocked) {
                    (2, 0)
                } else {
                    (3, 0)
                }
            })
            .unwrap_or(first);
        let ready = roster.ready(mask);
        let leader = if ready == 0 {
            first
        } else {
            &s.units[ready.trailing_zeros() as usize]
        };
        let stance = match leader.reaction.stance {
            Stance::Free => "fire_free",
            Stance::ReturnFire => "fire_reply",
            Stance::Hold => "fire_hold",
        };
        let pinned = s
            .units
            .iter()
            .enumerate()
            .any(|(i, u)| mask & (1 << i) != 0 && u.reaction.prone());
        if ready != 0 {
            left(a + vec2(16., 101.), txt(stance), 14., GOLD, 119.);
        }
        let reason = s.intel[mask.trailing_zeros() as usize].reason;
        text(
            a + vec2(262., 101.),
            Align2::RIGHT_CENTER,
            &format!("{} {}", txt("visibility"), txt(reason.key())),
            13.,
            GREY,
            122.,
        );
        let (status, color) = if pinned && !unit.aid.busy() {
            ("fire_pinned", RED)
        } else {
            condition(unit)
        };
        let message;
        let label = if unit.aid.down() && !unit.aid.stable() {
            let seconds = unit.aid.bleed.div_ceil(TICK_HZ);
            message = format!("{} {} {}", txt(status), seconds, txt("med_seconds"));
            &message
        } else {
            txt(status)
        };
        left(a + vec2(61., 49.), label, 14., color, 204.);
    }
    let men = mask & FOOT;
    let trapped = s.squad.trapped & mask;
    if mask & (1 << TANK) != 0 {
        let stock = s.units[TANK].systems.stores;
        let fuel =
            (100 * u32::from(stock.fuel)).div_ceil(u32::from(voxel_sim::battle::damage::FULL_FUEL));
        let stock_text = format!(
            "{} {}/{}    {} {}%",
            txt("tank_rounds"),
            stock.ammo,
            stock.capacity,
            txt("tank_oil"),
            fuel
        );
        let color = if stock.ammo == 0 || fuel == 0 {
            RED
        } else if stock.ammo <= 5 || fuel <= 10 {
            GOLD
        } else {
            PAPER
        };
        left(a + vec2(16., 125.), &stock_text, 13., color, 246.);
    } else {
        left(a + vec2(16., 125.), txt("floor_order"), 13., GREY, 246.);
    }
    let casualties = Roster::from_units(&s.units).wounded & mask;
    if casualties != 0 {
        let assigned = s
            .units
            .iter()
            .enumerate()
            .filter(|(i, u)| casualties & (1 << i) != 0 && u.aid.requested)
            .count();
        let msg = format!(
            "{} {}/{}",
            txt("med_request"),
            assigned,
            casualties.count_ones()
        );
        left(a + vec2(16., 77.), &msg, 13., GOLD, 246.);
    } else if trapped != 0 {
        left(
            a + vec2(16., 77.),
            txt(if trapped & FOOT != 0 {
                "jump"
            } else {
                "abandon"
            }),
            13.,
            RED,
            246.,
        );
    } else if (mask & s.squad.limited) != 0 {
        left(a + vec2(16., 77.), txt("floor_limit"), 13., GOLD, 246.);
    } else if men != 0 {
        let (label, color) = if s.squad.no_cover & men != 0 {
            ("squad_none", RED)
        } else if s.squad.retreating & men != 0 {
            ("squad_withdrawing", GOLD)
        } else if s.squad.guarded & men != 0 {
            ("squad_facing", MINT)
        } else {
            ("squad_scan", MINT)
        };
        left(a + vec2(16., 77.), txt(label), 13., color, 153.);
        let num = (men & s.squad.covered).count_ones();
        text(
            a + vec2(262., 77.),
            Align2::RIGHT_CENTER,
            &format!("{} {}/{}", txt("squad_cover"), num, men.count_ones()),
            13.,
            PAPER,
            92.,
        );
    } else if mask != 0 && disabled_vehicle(&s.units[TANK]) {
        let u = &s.units[TANK];
        let movement = txt(
            if u.engine || u.tracks == 3 || u.systems.stores.fuel == 0 || u.systems.stores.escaped {
                "tank_still"
            } else if u.tracks != 0 {
                "tank_turn"
            } else {
                "tank_move"
            },
        );
        let weapon = txt(
            if u.crew
                || u.systems.weapon_disabled()
                || u.systems.stores.ammo == 0
                || u.systems.stores.escaped
            {
                "tank_no_fire"
            } else if u.systems.loader_lost() {
                "tank_slow"
            } else {
                "tank_fire"
            },
        );
        left(
            a + vec2(16., 77.),
            &format!("{movement} · {weapon}"),
            13.,
            GOLD,
            240.,
        );
    } else {
        left(a + vec2(16., 77.), txt("battle_orders"), 13., GREY, 240.);
    }
    if keys.is_positive() {
        left(keys.min + vec2(14., 88.), txt("role_keys"), 13., MINT, 397.);
        left(keys.min + vec2(420., 88.), txt("med_key"), 13., GOLD, 141.);
        for (dx, dy, key, action, width, key_width) in [
            (14., 22., "battle_right", "battle_orders", 138., 42.),
            (201., 22., "battle_ground_key", "battle_ground", 120., 69.),
            (407., 22., "battle_stop_key", "battle_stop", 93., 42.),
            (14., 55., "squad_drag", "squad_watch", 205., 82.),
            (315., 55., "squad_retreat_key", "squad_retreat", 180., 42.),
        ] {
            let at = keys.min + vec2(dx, dy);
            let r = Rect::from_min_size(at - vec2(0., 12.), vec2(key_width, 24.));
            p.rect_filled(r, 4, C::from_rgb(47, 67, 72));
            mid(r.center(), txt(key), 13., PAPER, key_width - 6.);
            left(
                at + vec2(key_width + 9., 0.),
                txt(action),
                14.,
                PAPER,
                width - 8.,
            );
        }
    }
}

fn reticle(p: &Painter, at: Pos2, r: f32, ink: C) {
    p.circle_stroke(at, r, (1.5, ink));
    for dir in [vec2(1., 0.), vec2(-1., 0.), vec2(0., 1.), vec2(0., -1.)] {
        p.line_segment([at + dir * (r - 3.), at + dir * (r + 4.)], (2., ink));
    }
}

fn symbols(
    p: &Painter,
    l: &Labels,
    s: &Snapshot,
    plane: &CameraPlane,
    mask: u128,
    fog: Option<&voxel_sim::battle::fog::View>,
) {
    let mut targets = 0u128;
    let mut bearings = 0u8;
    for (i, u) in s.units.iter().enumerate() {
        if !s.visible(i) {
            let report = s.intel[i];
            if report.state == Detection::Suspicious
                && report.bearing < 8
                && bearings & (1 << report.bearing) == 0
            {
                bearings |= 1 << report.bearing;
                let theta = f32::from(report.bearing) * std::f32::consts::FRAC_PI_4;
                let d = Vec2::new(theta.sin(), theta.cos());
                let dir = vec2(d.dot(plane.right), d.dot(plane.forward)).normalized();
                let at = plane.centre + dir * (plane.centre.y * 0.65);
                p.circle_filled(at, 13., PANEL);
                p.text(
                    at,
                    Align2::CENTER_CENTER,
                    l.text("sight_hint"),
                    FontId::proportional(18.),
                    GOLD,
                );
            }
            continue;
        }
        let selected = mask & (1 << i) != 0;
        let foot = plane.at(u.body.position);
        let c = plane.at(centre(u));
        let armor = tank(u);
        let friend = u.team == 0;
        let ink = if friend { MINT } else { RED };
        let top = c - vec2(0., (foot.y - c.y).abs() + if armor { 20. } else { 8. });
        if selected {
            let radius = (plane.scale * if armor { 30. } else { 3.8 }).max(5.);
            let radii = vec2(radius, (radius * plane.forward.length()).max(3.));
            p.add(Shape::ellipse_stroke(foot, radii, (3.3, INK)));
            p.add(Shape::ellipse_stroke(foot, radii, (1.65, SELECT)));
            if !armor {
                // Projection of world yaw, including foreshortening at low pitch.
                let dir = Vec2::new(u.yaw.sin() as f32, u.yaw.cos() as f32);
                let arrow = vec2(dir.dot(plane.right), dir.dot(plane.forward)).normalized();
                let at = foot + arrow * (radius + 6.);
                let wing = vec2(-arrow.y, arrow.x) * 3.5;
                let fill = if s.squad.covered & (1 << i) != 0 {
                    GOLD
                } else {
                    MINT
                };
                p.add(Shape::convex_polygon(
                    vec![
                        at + arrow * 4.,
                        at - arrow * 3. + wing,
                        at - arrow * 3. - wing,
                    ],
                    fill,
                    (1., INK),
                ));
            }
            if let Some([x, z]) = s.squad.destinations.get(i).copied().flatten() {
                let at = plane.at([x, u.body.position[1], z]);
                p.circle_stroke(
                    at,
                    5.,
                    (
                        1.35,
                        if s.squad.retreating & (1 << i) != 0 {
                            GOLD
                        } else {
                            MINT
                        },
                    ),
                );
            }
            if let Some(id) = u.target
                && id < s.units.len()
            {
                targets |= 1 << id;
            }
            if let Some([x, z]) = u.body.goal
                && matches!(u.body.motion, Motion::Moving | Motion::Blocked)
            {
                let to = plane.at([x, u.body.position[1], z]);
                let path = if matches!(u.body.motion, Motion::Blocked) {
                    GOLD
                } else {
                    MINT
                };
                p.line_segment([foot, to], (1., path.gamma_multiply(0.63)));
                p.circle_stroke(to, 4., (1.5, path));
            }
        }
        let trapped = friend && s.squad.trapped & (1 << i) != 0;
        if trapped || (armor && (disabled_vehicle(u) || u.destroyed)) {
            let warning = Rect::from_center_size(top - vec2(0., 24.), vec2(174., 22.));
            p.rect_filled(warning, 4, PANEL);
            fit_text(
                p,
                warning.center(),
                Align2::CENTER_CENTER,
                l.text(if trapped {
                    if armor { "abandon" } else { "jump" }
                } else {
                    condition(u).0
                }),
                FontId::proportional(13.),
                GOLD,
                166.,
            );
        }
        if u.destroyed {
            continue;
        }
        if armor {
            let badge = Rect::from_center_size(top, vec2(36., 24.));
            p.rect_filled(badge, 3, PANEL);
            glyph(p, top, true, ink);
            if selected {
                p.rect_stroke(badge, 3, (1.5, SELECT), StrokeKind::Inside);
            }
        } else if friend && u.aid.down() {
            p.circle_filled(top, 7., INK);
            let hue = if u.aid.stable() { MINT } else { GOLD };
            for d in [vec2(4., 0.), vec2(0., 4.)] {
                p.line_segment([top - d, top + d], (2., hue));
            }
        } else if friend {
            p.circle(
                top,
                if selected { 4.5 } else { 3.5 },
                if selected { SELECT } else { MINT },
                Stroke::new(1.5, INK),
            );
        } else {
            let d = vec2(5., -3.5);
            p.add(Shape::convex_polygon(
                vec![top + d, top + vec2(0., 5.), top + vec2(-d.x, d.y)],
                RED,
                (1.5, INK),
            ));
        }
    }
    for (i, u) in s.units.iter().enumerate() {
        if targets & (1 << i) != 0 && !u.destroyed && !u.embarked && s.visible(i) {
            reticle(p, plane.at(centre(u)), 14., GOLD);
        }
    }
    // Cosmetic only. At most one ejection per visible infantry slot, derived
    // from the nine-tick flash, no persistent object or physics allocation.
    if plane.scale >= 3. {
        for (i, u) in s.units.iter().enumerate() {
            if u.flash == 0 || u.embarked || u.destroyed || tank(u) || !s.visible(i) {
                continue;
            }
            let age = f64::from(9 - u.flash.min(9));
            let (sy, cy) = u.yaw.sin_cos();
            let [x, y, z] = centre(u);
            let d = 1. + age * 0.48;
            let pt = plane.at([x + d * cy, y + 0.44 * age - 0.055 * age * age, z - d * sy]);
            let brass = 0.16 * plane.scale;
            p.line_segment([pt, pt + vec2(brass * 0.7, brass * 0.4)], (1.15, GOLD));
            let size = match u.role {
                Role::AntiTank => 6,
                Role::Scout => 8,
                _ => 10,
            };
            if s.logistics.rounds[i].is_multiple_of(size) {
                let mag = plane.at([x + cy, y - 0.06 * age * age, z - sy]);
                p.line_segment(
                    [mag, mag + vec2(0.13, 0.48) * plane.scale],
                    ((plane.scale * 0.17).clamp(1., 5.), INK),
                );
            }
        }
    }
    for t in s.traces.iter().flatten() {
        if t.team != 0
            && fog.is_some_and(|v| {
                !v.visible(t.from.map(|x| x as u32)) || !v.visible(t.to.map(|x| x as u32))
            })
        {
            continue;
        }
        let to = plane.at(t.to);
        let delta = plane.at(t.from) - to;
        let start = to + delta * (57. / delta.length().max(57.));
        p.line_segment([start, to], (3., if t.team == 0 { GOLD } else { RED }));
        p.line_segment([start, to], (1.3, PAPER));
    }
}

impl Tactics {
    /// Draw only the most recent immutable pose. Panning or rescaling cannot change an order.
    pub fn paint(
        &self,
        ctx: &egui::Context,
        labels: &Labels,
        view: &View,
        ground: f64,
        s: &Snapshot,
    ) {
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("battle"),
        ));
        let size = ctx.content_rect().size();
        let size = Vec2::new(size.x, size.y);
        let plane = CameraPlane::new(view, size, ground);
        let roster = Roster::from_units(&s.units);
        let mask = self.selected & roster.friendly;
        objectives::markers(&p, &plane, &s.objectives);
        if view.width >= crate::viewport::STRATEGIC_WIDTH {
            strategic::draw(&p, s, &plane, mask);
        } else {
            symbols(&p, labels, s, &plane, mask, self.fog.as_ref());
        }
        if let Some(signal) = self.signal
            && s.tick.saturating_sub(signal.tick) < u64::from(TICK_HZ) * 2
        {
            let pt = plane.at(signal.position);
            if signal.attack {
                reticle(&p, pt, 18., GOLD);
            } else {
                p.circle_stroke(pt, 12., (1.8, MINT));
                p.circle_filled(pt, 2.5, MINT);
            }
        }
        if let Some(cursor) = self.cursor {
            let point = |pt: Pos2| pt / ctx.pixels_per_point();
            if let Some(start) = self.start
                && start.distance(cursor) >= DRAG
            {
                let rect = Rect::from_two_pos(point(start), point(cursor));
                p.rect_filled(rect, 0, C::from_rgba_unmultiplied(100, 245, 196, 35));
                p.rect_stroke(rect, 0, (1.5, MINT), StrokeKind::Inside);
            }
            if let Some(cmd) = self.pending
                && matches!(cmd.order,super::Order::Move{mask,..} if mask & FOOT !=0)
                && cmd.from.distance(cursor) >= DRAG
            {
                let a = point(cmd.from);
                let arrow = point(cursor) - a;
                p.arrow(a, arrow, (3.6, INK));
                p.arrow(a, arrow, (2., GOLD));
                p.circle_stroke(a, 7., (1.5, GOLD));
            }
            if (self.force || self.smoke)
                && !self.alt
                && roster.ready(mask) != 0
                && !over_panel(size, point(cursor), s.squad.heavy_losses)
            {
                reticle(&p, point(cursor), 12., GOLD);
            }
        }
        let hover = self
            .cursor
            .map(|pt| pt / ctx.pixels_per_point())
            .filter(|pt| {
                !over_panel(
                    size,
                    *pt,
                    s.squad.heavy_losses || s.started.is_none() || s.paused,
                )
            })
            .and_then(|pt| {
                s.units
                    .iter()
                    .enumerate()
                    .filter(|(i, u)| u.team != 0 && s.visible(*i) && !u.destroyed)
                    .filter_map(|(i, u)| {
                        let distance = pt.distance_sq(plane.at(centre(u)));
                        let radius = if tank(u) { 50.0 } else { 23.0 };
                        (distance <= radius * radius).then_some((i, distance))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            });
        panels(&p, labels, s, mask, size, hover);
        board::draw(&p, labels, s, &plane, mask, size, self.fog.as_ref());
        logistics::draw(&p, labels, s, &plane, mask, size, self.fog.as_ref());
        objectives::summary(&p, labels, size, s);
        let searching = (s.squad.searching & mask).count_ones();
        let posted = (s.squad.posted & mask).count_ones();
        let zh = labels.locale_id() == "zh-TW";
        let clearing = (s.squad.clearing & mask).count_ones();
        let cleared = (s.squad.cleared & mask).count_ones();
        let waiting = (s.squad.paris_waiting & mask).count_ones();
        let stationed = (s.squad.paris_posted & mask).count_ones();
        if waiting + stationed > 0 {
            let area = Rect::from_center_size(pos2(size.x * 0.5, size.y * 0.21), vec2(286., 26.));
            p.rect_filled(area, 4., PANEL);
            let status = if zh {
                format!("樓梯排隊 {waiting}   ·   到位警戒 {stationed}")
            } else {
                format!("Stair queue {waiting}   ·   Posted {stationed}")
            };
            p.text(
                area.center(),
                Align2::CENTER_CENTER,
                status,
                FontId::proportional(14.),
                MINT,
            );
        } else if searching + posted + clearing + cleared > 0 {
            let area = Rect::from_center_size(pos2(size.x * 0.5, size.y * 0.21), vec2(350., 26.));
            p.rect_filled(area, 4., PANEL);
            let status = if zh {
                format!(
                    "搜索 {searching}   ·   警戒 {posted}   ·   清查中 {clearing}   ·   已查 {cleared}"
                )
            } else {
                format!(
                    "Search {searching}   ·   Watch {posted}   ·   Sweep {clearing}   ·   Done {cleared}"
                )
            };
            p.text(
                area.center(),
                Align2::CENTER_CENTER,
                status,
                FontId::proportional(14.),
                MINT,
            );
        }
        if self.indoor
            && let Some(mouse) = self.cursor
        {
            let at = (mouse / ctx.pixels_per_point() + vec2(14., 20.))
                .min(pos2((size.x - 260.).max(0.), (size.y - 32.).max(0.)));
            let rect = Rect::from_min_size(at, vec2(254., 26.));
            p.rect_filled(rect, 4., PANEL);
            let floor = if self.indoor_level == 0 {
                "XYZ".to_owned()
            } else {
                format!("{}F", self.indoor_level)
            };
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                if self.paris {
                    let n = (roster.ready(mask) & roster.rifles).count_ones();
                    let limit = voxel_sim::battle::STAIR_GROUP_LIMIT;
                    if self.indoor_level == 0 {
                        if zh {
                            "右鍵指定樓面   PgUp 選樓層".to_string()
                        } else {
                            "Click floor   PgUp for level".to_string()
                        }
                    } else if n == 0 || n as usize > limit {
                        if zh {
                            format!("{floor}   請選取 1 至 {limit} 名可行動步兵")
                        } else {
                            format!("{floor}   Select 1–{limit} ready infantry")
                        }
                    } else if self
                        .floor_miss
                        .is_some_and(|t| s.tick.saturating_sub(t) < u64::from(TICK_HZ) * 2)
                    {
                        if zh {
                            format!("{floor}   此處無對應樓梯平台")
                        } else {
                            format!("{floor}   No landing here")
                        }
                    } else if zh {
                        format!("{floor}   {n} 人上樓警戒   PgUp / PgDn")
                    } else {
                        format!("{floor}   Post {n}   PgUp / PgDn")
                    }
                } else {
                    match (zh, self.sweep) {
                        (true, 1) => format!("{floor} 搜索   PgUp / PgDn   J 清查"),
                        (true, 2) => format!("{floor} 清查   PgUp / PgDn   J 集結"),
                        (true, _) => format!("{floor} 移動   PgUp / PgDn   J 搜索"),
                        (false, 1) => format!("{floor} Search   PgUp / PgDn   J Sweep"),
                        (false, 2) => format!("{floor} Sweep   PgUp / PgDn   J Rally"),
                        _ => format!("{floor} Move   PgUp / PgDn   J Search"),
                    }
                },
                FontId::proportional(14.),
                GOLD,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_fit_without_hiding_map_centre() {
        for size in [
            Vec2::new(1280., 720.),
            Vec2::new(1920., 1080.),
            Vec2::new(640., 400.),
        ] {
            let panels = panel_bounds(size);
            for (i, r) in panels.iter().enumerate() {
                if !r.is_positive() {
                    continue;
                }
                assert!(over_panel(size, r.center(), false));
                assert!(r.min.x >= 0. && r.min.y >= 0. && r.max.x <= size.x && r.max.y <= size.y);
                assert!(panels[..i].iter().all(|other| !other.intersects(*r)));
            }
            assert!(!over_panel(size, pos2(size.x * 0.5, size.y * 0.5), true));
            let centre = warning_rect(size).center();
            assert!(over_panel(size, centre, true));
            assert!(!over_panel(size, centre, false));
        }
    }
}
