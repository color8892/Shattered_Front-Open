use egui::{Align2, Color32 as C, FontFamily, FontId, Rect, pos2, vec2};
pub fn fonts(ctx: &egui::Context) -> bool {
    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/msjh.ttc") {
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("jh".to_owned(), egui::FontData::from_owned(bytes).into());
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("jh".to_owned());
        ctx.set_fonts(defs);
        return true;
    }
    false
}
pub struct Info<'a> {
    pub urban: bool,
    pub actors: &'a [super::bridge::Actor],
    pub camera: [f32; 4],
    pub chinese: bool,
    pub fps: f32,
    pub cpu: f32,
    pub gpu: [f32; 3],
    pub tick: u64,
    pub removed: u64,
    pub last: u32,
    pub auto: bool,
    pub pending: usize,
    pub hud: bool,
    pub pulse: Option<(f32, f32, f32)>,
}
pub fn strings(zh: bool) -> &'static str {
    if zh {
        include_str!("zh-TW.txt")
    } else {
        include_str!("en-US.txt")
    }
}
pub fn draw(ctx: &egui::Context, screen: Rect, image: egui::TextureId, info: &Info<'_>) {
    let p = ctx.layer_painter(egui::LayerId::background());
    let width = screen.width().min(screen.height() * 16. / 9.);
    let scene = Rect::from_center_size(screen.center(), vec2(width, width * 9. / 16.));
    p.image(
        image,
        scene,
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        C::WHITE,
    );
    let ink = C::from_rgba_unmultiplied(11, 23, 29, 236);
    let white = C::from_rgb(240, 242, 233);
    let dim = C::from_rgb(182, 199, 201);
    let mint = C::from_rgb(113, 236, 192);
    let gold = C::from_rgb(255, 189, 91);
    if info.urban {
        // 除錯層按腳底的地面投影顯示雙方標記。機制不使用螢幕座標。
        let overlay = p.with_clip_rect(scene);
        let [x, z, angle, span] = info.camera;
        let dir = glam::Vec2::from_angle(angle);
        let scale = width / span.abs();
        let radius = (scale * 1.7).clamp(1.7, 7.);
        for actor in info.actors {
            let d = actor.pos - glam::Vec2::new(x, z);
            let center = scene.center()
                + vec2(d.dot(dir.perp()), -d.dot(dir) * 0.93 / 1.0_f32.hypot(0.93)) * scale;
            if !scene.expand(radius * 3.).contains(center) {
                continue;
            }
            let tint = if actor.flow < 2 { mint } else { gold };
            if actor.flow.is_multiple_of(2) {
                overlay.circle_filled(center, radius + 1., ink);
                overlay.circle_filled(center, radius, tint);
            } else {
                let r = Rect::from_center_size(center, vec2(4., 3.) * radius);
                overlay.rect_filled(r.expand(1.), 2, ink);
                overlay.rect_filled(r, 1, tint);
                overlay.circle_filled(center, radius * 0.65, ink);
            }
        }
    }
    if let Some((x, y, t)) = info.pulse {
        let at = scene.center() + vec2(x, y) * width;
        let radius = 16. * width / info.camera[3].abs();
        p.circle_stroke(
            at,
            radius * (0.4 + 0.6 * t),
            egui::Stroke::new(2., gold.gamma_multiply(1. - t)),
        );
    }
    if !info.hud {
        return;
    }
    let labels = strings(info.chinese);
    let l = |i| labels.lines().nth(i).unwrap_or_default();
    let text = |x, y, s: &str, size, color| {
        p.text(
            pos2(x, y),
            Align2::LEFT_CENTER,
            s,
            FontId::proportional(size),
            color,
        );
    };
    let panel = |x, y, w, h| {
        p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(w, h)), 6, ink);
    };
    let right = screen.right() - 18.;
    panel(18., 18., 238., 88.);
    p.rect_filled(Rect::from_min_size(pos2(18., 25.), vec2(3., 74.)), 1, mint);
    text(34., 39., if info.urban { l(13) } else { l(0) }, 13., mint);
    text(
        34.,
        64.,
        if info.urban {
            l(14)
        } else if info.camera[3] > 0. {
            l(1)
        } else {
            l(2)
        },
        21.,
        white,
    );
    text(
        34.,
        90.,
        &format!("{}   {}    /   +{}", l(3), info.removed, info.last),
        13.,
        dim,
    );
    if screen.width() > 660. {
        let x = right - 290.;
        panel(x, 18., 290., 114.);
        text(x + 14., 39., &format!("{:.0} FPS", info.fps), 21., white);
        text(
            x + 126.,
            39.,
            &format!("{}  {}", l(4), info.tick),
            14.,
            mint,
        );
        let total = info.gpu.iter().sum::<f32>();
        for (i, (k, v, budget)) in [(5, info.cpu, 16.), (6, total, 26.5)]
            .into_iter()
            .enumerate()
        {
            let y = 67. + i as f32 * 20.;
            text(x + 14., y, l(k), 13., dim);
            let label = if i == 1 && v == 0. {
                String::from("—")
            } else {
                format!("{v:.2} ms")
            };
            text(x + 95., y, &label, 13., white);
            let rect = Rect::from_min_size(pos2(x + 172., y - 2.), vec2(102., 4.));
            p.rect_filled(rect, 2, C::from_rgb(57, 77, 84));
            p.rect_filled(
                Rect::from_min_size(rect.min, vec2((v / budget).clamp(0., 1.) * 102., 4.)),
                2,
                if v > budget { gold } else { mint },
            );
        }
        text(
            x + 14.,
            113.,
            &format!(
                "{}  {}     /     {}  {:.0} m",
                l(7),
                info.pending,
                l(8),
                info.camera[3].abs() * 0.125
            ),
            13.,
            dim,
        );
    }
    let bottom = screen.height() - 18.;
    let bar = if info.urban {
        l(15)
    } else if screen.width() > 1040. {
        l(11)
    } else {
        l(12)
    };
    let width = (screen.width() - 36.).min(if info.chinese { 965. } else { 1020. });
    let x = (screen.width() - width) * 0.5;
    panel(x, bottom - 46., width, 46.);
    p.circle_filled(
        pos2(x + 18., bottom - 23.),
        4.,
        if info.auto { gold } else { mint },
    );
    text(
        x + 30.,
        bottom - 23.,
        if info.auto { l(10) } else { l(9) },
        14.,
        if info.auto { gold } else { mint },
    );
    text(x + 126., bottom - 23., bar, 14., white);
}
