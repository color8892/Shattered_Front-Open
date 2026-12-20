//! Transport and supply markers use observed positions, never remembered enemy state.
use super::*;
use voxel_sim::battle::logistics::capacity;

pub(super) fn bounds(size: Vec2) -> Rect {
    let chart = board::chart(size);
    if !chart.is_positive() || size.y < 575. {
        return Rect::NOTHING;
    }
    Rect::from_min_size(pos2(size.x - 252., chart.bottom() + 10.), vec2(236., 211.))
}
pub(super) fn draw(
    p: &Painter,
    l: &Labels,
    s: &Snapshot,
    plane: &CameraPlane,
    mask: u128,
    size: Vec2,
    fog: Option<&voxel_sim::battle::fog::View>,
) {
    let r = bounds(size);
    let map = board::chart(size);
    let names = [
        "post_ammo",
        "post_aid",
        "post_fix",
        "truck",
        "transport",
        "apc",
    ];
    for (side, net) in s.logistics.sides.iter().enumerate() {
        let color = if side == 0 { MINT } else { RED };
        for (k, site) in net
            .sites
            .iter()
            .chain([&net.truck, &net.carrier, &net.apc])
            .enumerate()
        {
            if !site.active || (side != 0 && !fog.is_some_and(|v| v.visible(site.point))) {
                continue;
            }
            let at = plane.at(site.point.map(f64::from)) - vec2(0., 14.);
            let label = l.text(names[k]);
            let occupancy;
            let label = if side == 0 && k == 5 {
                occupancy = format!(
                    "{} {} {}/4 · {}",
                    label,
                    if net.ride.active() { "→" } else { "" },
                    net.passengers
                        .iter()
                        .chain(net.ride.seats.iter())
                        .flatten()
                        .count(),
                    net.gun.rounds
                );
                occupancy.as_str()
            } else {
                label
            };
            let width = if side == 0 && k == 5 { 136. } else { 65. };
            let box_rect = Rect::from_center_size(at, vec2(width, 19.));
            if p.clip_rect().intersects(box_rect) {
                p.rect_filled(box_rect, 3, PANEL);
                p.rect_stroke(box_rect, 3, (1., color), StrokeKind::Inside);
                fit_text(
                    p,
                    at,
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(12.),
                    color,
                    width - 4.,
                );
            }
            if map.is_positive() {
                let plot = board::world_rect(map);
                let dot = plot.min
                    + vec2(site.point[0] as f32, site.point[2] as f32) * (plot.width() / 8000.);
                p.rect_stroke(
                    Rect::from_center_size(dot, vec2(5., 5.)),
                    0,
                    (1., color),
                    StrokeKind::Inside,
                );
            }
        }
    }
    if !r.is_positive() {
        return;
    }
    let n = &s.logistics.sides[0];
    let mut left = 0u32;
    let mut max = 0u32;
    for (i, u) in s.units[..TANK].iter().enumerate() {
        if !u.destroyed && (mask & FOOT == 0 || mask & (1 << i) != 0) {
            left += u32::from(s.logistics.rounds[i]);
            max += u32::from(capacity(u.role));
        }
    }
    p.rect_filled(r, 5, PANEL);
    let line = |y: f32, msg: &str, c| {
        fit_text(
            p,
            r.min + vec2(12., y),
            Align2::LEFT_CENTER,
            msg,
            FontId::proportional(13.),
            c,
            212.,
        )
    };
    let txt = |k| l.text(k);
    let cargo = |v: [u16; 3]| format!("{} / {} / {}", v[0], v[1], v[2]);
    line(
        16.,
        &format!(
            "{}  {left}/{max}    {}",
            txt("foot_ammo"),
            txt(if n.auto { "route_auto" } else { "route_manual" })
        ),
        if left * 3 <= max { GOLD } else { MINT },
    );
    line(
        39.,
        &format!("{}   {}", txt("stock"), cargo(n.supply)),
        PAPER,
    );
    line(
        61.,
        &format!("{}   {}", txt("loaded"), cargo(n.cargo)),
        if n.truck.active { PAPER } else { RED },
    );
    let state = if n.passengers.iter().any(Option::is_some) {
        "evacuating"
    } else if !n.carrier.active && !n.apc.active {
        "lost_transport"
    } else if n.patient.is_some() {
        "evacuating"
    } else if n.responding.is_some() {
        "treating"
    } else {
        "available_car"
    };
    if n.ride.active() {
        line(83., txt("apc_stop"), GOLD);
    } else if n.apc.active && state == "available_car" {
        line(83., txt("apc_ride"), GOLD);
    } else {
        line(83., &format!("{}    {}", txt("send"), txt(state)), GOLD);
    }
    p.line_segment(
        [r.min + vec2(10., 99.), r.min + vec2(226., 99.)],
        (1., C::from_rgb(57, 80, 78)),
    );
    line(114., txt("construct"), PAPER);
    line(134., txt("materials_hint"), GREY);
    use voxel_sim::battle::AmmoStage;
    let mut worst = 0;
    let mut blades = 0;
    for (id, u) in s.units[..TANK].iter().enumerate() {
        if u.destroyed || u.aid.down() || (mask & FOOT != 0 && mask & (1 << id) == 0) {
            continue;
        }
        let stage = match s.ammo_stage(id) {
            AmmoStage::Normal => 0,
            AmmoStage::Conserve => 1,
            AmmoStage::Scavenge => 2,
            AmmoStage::Exhausted => 3,
        };
        worst = worst.max(stage);
        blades += (s.bayonets >> id) & 1;
    }
    let phase = ["ammo_ok", "ammo_save", "ammo_find", "ammo_out"][worst];
    line(
        155.,
        &format!("{}   {} ×{blades}", txt(phase), txt("blade_key")),
        [MINT, GOLD, GOLD, RED][worst],
    );
    if s.rescue[0] > 0 {
        line(
            197.,
            &format!(
                "{}  {}%",
                txt("digging"),
                u32::from(s.rescue[0]) * 100 / 150
            ),
            GOLD,
        );
    } else if s.squad.trapped & (1 << TANK) != 0 {
        line(197., txt("bring_engineer"), GOLD);
    } else if n.sites[0].active {
        line(
            197.,
            txt("forward_refill"),
            if n.supply[0] >= 48 { MINT } else { GOLD },
        );
    } else {
        line(197., txt("rear_refill"), GREY);
    }
    let slot = |v: Option<usize>| v.map_or_else(|| "—".to_owned(), |i| format!("#{}", i + 1));
    let target = n
        .responding
        .map_or_else(String::new, |i| format!(" → #{}", i + 1));
    line(
        176.,
        &format!(
            "{} {}   {} {}{target}",
            txt("engineer"),
            slot(n.engineer),
            txt("medic"),
            slot(n.medic)
        ),
        PAPER,
    );
}
