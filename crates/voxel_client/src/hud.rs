use crate::locale::{Labels, fit_text};
use crate::viewport::Profile;
use egui::{Align2, Color32 as Color, FontFamily, FontId, Rect, pos2, vec2};
pub fn font(ctx: &egui::Context, bytes: Vec<u8>) {
    let mut defs = egui::FontDefinitions::default();
    defs.font_data
        .insert("ui".into(), egui::FontData::from_owned(bytes).into());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        defs.families
            .entry(family)
            .or_default()
            .insert(0, "ui".to_owned());
    }
    if let Ok(mono) = std::fs::read("C:/Windows/Fonts/consola.ttf") {
        defs.font_data
            .insert("console".into(), egui::FontData::from_owned(mono).into());
        defs.families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "console".to_owned());
    }
    ctx.set_fonts(defs);
}

pub struct Panel<'a> {
    pub labels: &'a Labels,
    pub pool: Option<crate::viewport::PoolInfo>,
    pub failed: bool,
    pub inspecting: bool,
    pub blasting: bool,
    pub damage: Option<crate::demolition::Counts>,
    pub charge: u16,
    pub busy: bool,
    pub fps: f32,
    pub stats: bool,
    pub following: bool,
    pub driving: bool,
    pub tick: u64,
    pub cpu_ms: f32,
    pub sim_total_ms: f32,
    pub profile: Profile,
    pub chunks: usize,
    pub updated: usize,
}
impl Panel<'_> {
    pub fn paint(&self, ctx: &egui::Context) {
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("range-overlay"),
        ));
        let r = ctx.content_rect();
        let w = r.width();
        let h = r.height();
        let bg = Color::from_rgba_unmultiplied(15, 26, 31, 232);
        let soft = Color::from_rgb(199, 211, 211);
        let paper = Color::from_rgb(246, 245, 234);
        let accent = Color::from_rgb(255, 199, 101);
        let teal = Color::from_rgb(133, 230, 195);
        let txt = |key| self.labels.text(key);
        let label = |x: f32, y: f32, text: &str, size: f32, ink: Color, width: f32| {
            fit_text(
                &p,
                pos2(x, y),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(size),
                ink,
                width,
            );
        };
        let block = |x, y, bw, bh| {
            p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(bw, bh)), 6, bg);
        };
        if w < 500. || h < 230. {
            return;
        }
        let compact = self.stats && h < 650.;
        let inset = if compact { 10. } else { 18. };
        let title_height = if compact { 42. } else { 78. };
        block(inset, inset, 235., title_height);
        p.rect_filled(
            Rect::from_min_size(pos2(inset, inset + 9.), vec2(3., title_height - 18.)),
            1,
            accent,
        );
        if !compact {
            let id = match self.pool {
                Some(info) if info.near => "limited",
                Some(_) => "world_id",
                None => "eyebrow",
            };
            label(37., 40., txt(id), 13., accent, 201.);
        }
        label(
            inset + 18.,
            if compact { inset + 21. } else { 69. },
            txt(if self.failed {
                "failed"
            } else if self.pool.is_some() {
                "world_name"
            } else {
                "scene"
            }),
            if compact { 18. } else { 23. },
            paper,
            201.,
        );
        let panel_w = if self.stats && !compact { 291. } else { 196. };
        let x = w - inset - panel_w;
        block(x, inset, panel_w, 42.);
        let color = if self.driving { teal } else { accent };
        let y = inset + 21.;
        p.circle_filled(pos2(x + 17., y), 4., color);
        label(
            x + 29.,
            y,
            txt(if self.driving { "moving" } else { "stopped" }),
            16.,
            paper,
            panel_w - 126.,
        );
        let fps = if self.fps > 0. {
            format!("{:.0} {}", self.fps, txt("fps_unit"))
        } else {
            format!("{} {}", txt("fps_pending"), txt("fps_unit"))
        };
        fit_text(
            &p,
            pos2(w - inset - 15., y),
            Align2::RIGHT_CENTER,
            &fps,
            FontId::monospace(16.),
            teal,
            74.,
        );

        if self.stats {
            let profile = self.profile;
            let ms = |n: f32| format!("{n:.3} {}", txt("ms_unit"));
            let gpu = |v: Option<f32>| {
                v.map(ms).unwrap_or_else(|| {
                    txt(if profile.gpu_supported {
                        "pending"
                    } else {
                        "missing"
                    })
                    .into()
                })
            };
            let copy = profile
                .upload_ms
                .or(profile.last_upload_ms)
                .map(ms)
                .unwrap_or_else(|| {
                    txt(if profile.upload_supported {
                        "idle"
                    } else {
                        "missing"
                    })
                    .into()
                });
            let alert = |n: f32, threshold: f32| {
                if n > threshold {
                    Color::LIGHT_RED
                } else {
                    paper
                }
            };
            let timing = [
                ("work", ms(self.sim_total_ms), alert(self.sim_total_ms, 16.)),
                ("cpu", ms(self.cpu_ms), alert(self.cpu_ms, 16.)),
                (
                    "render",
                    ms(profile.render_ms),
                    alert(profile.render_ms, 33.33),
                ),
                ("acquire", ms(profile.acquire_ms), soft),
                ("record", ms(profile.record_ms), paper),
                ("prepare", ms(profile.upload_cpu_ms), paper),
                (
                    "gpu",
                    gpu(profile.gpu_ms),
                    alert(profile.gpu_ms.unwrap_or_default(), 33.33),
                ),
                ("march", gpu(profile.voxel_ms), soft),
                ("compose", gpu(profile.overlay_ms), soft),
                ("copy", copy, soft),
            ];
            let resource = [
                ("tick", self.tick.to_string(), paper),
                ("present", txt("mode").into(), paper),
                ("chunks", self.chunks.to_string(), paper),
                (
                    "uploaded",
                    self.updated.to_string(),
                    if self.updated > 0 { accent } else { paper },
                ),
                (
                    "samples",
                    format!("{} / {}", profile.gpu_samples, profile.upload_samples),
                    paper,
                ),
                (
                    "textures",
                    format!(
                        "{:.2} {}",
                        profile.texture_bytes as f64 / 1048576.,
                        txt("mib")
                    ),
                    paper,
                ),
                (
                    "brick",
                    self.pool
                        .map(|v| format!("{} / {}", v.allocated, v.used))
                        .unwrap_or_else(|| txt("disabled").into()),
                    soft,
                ),
                (
                    "brick_vram",
                    self.pool
                        .map(|v| format!("{:.1} {}", v.allocated as f32 / 256., txt("mib")))
                        .unwrap_or_else(|| txt("disabled").into()),
                    soft,
                ),
            ];
            let step = if compact {
                ((h - 107.) / 12.).clamp(12., 22.)
            } else {
                21.
            };
            let col = if compact {
                ((w - 30.) * 0.5).min(328.)
            } else {
                panel_w
            };
            let size = if step < 17. || col < 275. { 12. } else { 14. };
            let section = |left: f32,
                           top: f32,
                           name: &str,
                           rows: &[(&'static str, String, Color)],
                           extra: usize| {
                let height = (rows.len() + 1 + extra) as f32 * step + 12.;
                block(left, top, col, height);
                label(
                    left + 14.,
                    top + 6. + step * 0.5,
                    name,
                    size,
                    teal,
                    col - 28.,
                );
                let mut row_y = top + 6. + step * 1.5;
                for (key, value, ink) in rows {
                    let right_width = fit_text(
                        &p,
                        pos2(left + col - 14., row_y),
                        Align2::RIGHT_CENTER,
                        value,
                        FontId::monospace(size),
                        *ink,
                        col * 0.53,
                    );
                    label(
                        left + 14.,
                        row_y,
                        txt(key),
                        size,
                        soft,
                        col - 36. - right_width,
                    );
                    row_y += step;
                }
                (row_y, top + height)
            };
            let top = inset + 49.;
            let left = if compact { w * 0.5 - col - 5. } else { x };
            let (note, next) = section(left, top, txt("profile"), &timing, 1);
            label(left + 14., note, txt("delayed"), size - 1., soft, col - 28.);
            let (left, top) = if compact {
                (w * 0.5 + 5., top)
            } else {
                (x, next + 6.)
            };
            let (note, _) = section(left, top, txt("resources"), &resource, 3);
            label(
                left + 14.,
                note + step * 0.55,
                txt("future"),
                size - 1.,
                accent,
                col - 28.,
            );
            label(
                left + 14.,
                note + step * 1.6,
                txt("overlays"),
                size - 1.,
                soft,
                col - 28.,
            );
            if compact {
                if h >= 320. {
                    label(inset, h - 17., txt("compact"), 13., paper, w - 2. * inset);
                }
                return;
            }
        }

        if self.blasting
            && !self.stats
            && h > 390.
            && let Some(d) = self.damage
        {
            let x = w - inset - 264.;
            let y = inset + 52.;
            block(x, y, 264., 226.);
            p.rect_filled(
                Rect::from_min_size(pos2(x, y + 10.), vec2(3., 20.)),
                1,
                accent,
            );
            label(x + 15., y + 21., txt("blast_mode"), 15., accent, 236.);
            let detail = if d.exhausted {
                "blast_full"
            } else if self.busy {
                "blast_busy"
            } else if self.charge <= 5 {
                "mark_aim"
            } else {
                "blast_aim"
            };
            label(
                x + 15.,
                y + 45.,
                txt(detail),
                13.,
                if d.exhausted || self.busy {
                    accent
                } else {
                    soft
                },
                236.,
            );
            let charge = txt(match self.charge {
                1 => "mark_rifle",
                4 => "mark_mg",
                10 => "blast_light",
                11 => "blast_mid",
                _ => "blast_heavy",
            });
            label(x + 15., y + 73., txt("blast_switch"), 14., paper, 179.);
            label(x + 204., y + 73., charge, 14., teal, 53.);
            p.line_segment(
                [pos2(x + 15., y + 93.), pos2(x + 249., y + 93.)],
                egui::Stroke::new(1., Color::from_rgb(67, 83, 89)),
            );
            for (i, (name, n)) in [
                ("blast_hits", d.shots),
                ("blast_removed", d.cuts),
                ("blast_rim", d.stains),
                ("mark_live", d.visible),
            ]
            .into_iter()
            .enumerate()
            {
                let line = y + 113. + i as f32 * 30.;
                label(x + 15., line, txt(name), 15., soft, 144.);
                fit_text(
                    &p,
                    pos2(x + 248., line),
                    Align2::RIGHT_CENTER,
                    &n.to_string(),
                    FontId::monospace(17.),
                    teal,
                    92.,
                );
            }
        }
        // 按實際字型寬度排鍵帽，避免中英切換後提示互相重疊。
        let font = FontId::proportional(13.);
        let measure = |word: &str| p.layout_no_wrap(word.into(), font.clone(), paper).size().x;
        let keys = [
            ("key_move", "pan"),
            ("key_orbit", "rotate"),
            ("wheel", "zoom"),
            (
                "key_track",
                if self.following { "unfollow" } else { "follow" },
            ),
            ("key_space", "drive"),
            if self.pool.is_some() {
                ("key_end", "overview")
            } else {
                ("key_house", "building")
            },
            ("key_turret", "turret"),
            ("key_center", "center"),
            ("key_restore", "reset"),
            ("key_edit", "edit"),
            (
                "key_world",
                if self.pool.is_some() {
                    "range"
                } else {
                    "world"
                },
            ),
            ("key_panel", "stats"),
            (
                "probe_key",
                if self.inspecting {
                    "probe_off"
                } else {
                    "probe"
                },
            ),
            (
                "blast_key",
                if self.blasting { "blast_off" } else { "blast" },
            ),
        ]
        .map(|(key, action)| {
            let (key, action) = (txt(key), txt(action));
            let cap = (measure(key) + 12.).clamp(22., w * 0.25);
            (key, action, cap, cap + measure(action).min(w * 0.42) + 23.)
        });
        let mut end = keys.len() - 2 * usize::from(self.pool.is_none());
        let mut y = h - 36.;
        while end > 0 {
            let mut start = end;
            let mut row_width = 0.;
            while start > 0 && row_width + keys[start - 1].3 <= w - 48. {
                start -= 1;
                row_width += keys[start].3;
            }
            if start == end || (self.stats && y < 605.) {
                break;
            }
            let mut left = (w - row_width) * 0.5;
            block(left - 6., y - 20., row_width + 12., 40.);
            for &(key, action, cap, width) in &keys[start..end] {
                let x = left + 8.;
                p.rect_filled(
                    Rect::from_min_size(pos2(x, y - 11.), vec2(cap, 22.)),
                    4,
                    Color::from_rgb(47, 65, 71),
                );
                fit_text(
                    &p,
                    pos2(x + cap * 0.5, y),
                    Align2::CENTER_CENTER,
                    key,
                    font.clone(),
                    paper,
                    cap - 9.,
                );
                label(x + cap + 7., y, action, 13., soft, width - cap - 23.);
                left += width;
            }
            end = start;
            y -= 45.;
        }
    }
}
