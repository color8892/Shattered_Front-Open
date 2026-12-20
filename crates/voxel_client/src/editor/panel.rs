use super::*;
use egui::{Align2, Color32 as C, FontId, Painter, Stroke};
const BG: C = C::from_rgb(16, 27, 32);
const SIDE_BG: C = C::from_rgb(23, 37, 43);
const GREY: C = C::from_rgb(176, 199, 200);
const LIGHT: C = C::from_rgb(238, 242, 230);
const FILL: C = C::from_rgb(44, 63, 71);
const GOLD: C = C::from_rgb(249, 194, 94);
const MINT: C = C::from_rgb(129, 225, 191);
const INK: C = C::from_rgb(20, 33, 39);

struct Pen {
    p: Painter,
    s: f32,
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
impl Pen {
    fn point(&self, p: Pos2) -> Pos2 {
        pos2(p.x * self.s, p.y * self.s)
    }
    fn rect(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.point(r.min), self.point(r.max))
    }
    fn box_at(&self, r: Rect, round: u8, color: C) {
        self.p.rect_filled(self.rect(r), round, color);
    }
    fn text(&self, at: Pos2, align: Align2, label: &str, sz: f32, color: C, width: f32) {
        crate::locale::fit_text(
            &self.p,
            self.point(at),
            align,
            label,
            FontId::proportional(sz * self.s),
            color,
            width * self.s,
        );
    }
    fn left(&self, x: f32, y: f32, text: &str, size: f32, c: C, width: f32) {
        self.text(pos2(x, y), Align2::LEFT_CENTER, text, size, c, width);
    }
    fn line(&self, a: Pos2, b: Pos2, c: C) {
        self.p.line_segment(
            [self.point(a), self.point(b)],
            Stroke::new(self.s.max(1.), c),
        );
    }
}
impl Editor {
    fn t(&self, k: &'static str) -> &str {
        let zh = self.language.locale_id() == "zh-TW";
        match k {
            "style" => {
                if zh {
                    [
                        "8 切換款式 · 樓房",
                        "8 切換款式 · 農舍",
                        "8 切換款式 · 住宅",
                        "8 切換款式 · 倉庫",
                        "8 切換款式 · 工廠",
                    ][usize::from(self.style)]
                } else {
                    [
                        "8 Style · Tower",
                        "8 Style · Farmhouse",
                        "8 Style · House",
                        "8 Style · Warehouse",
                        "8 Style · Factory",
                    ][usize::from(self.style)]
                }
            }
            "tower" => {
                if zh {
                    "6 樓房"
                } else {
                    "6 Tower"
                }
            }
            "width_m" => {
                if zh {
                    "樓寬"
                } else {
                    "Width"
                }
            }
            "storeys" => {
                if zh {
                    "樓層"
                } else {
                    "Floors"
                }
            }
            "import6" => {
                if zh {
                    "7 匯入 tower.vxh"
                } else {
                    "7 Import tower.vxh"
                }
            }
            "model_error" => {
                if zh {
                    "請檢查遊戲旁的 tower.vxh 及空地"
                } else {
                    "Check tower.vxh beside the game and the site"
                }
            }
            "helpt" => {
                if zh {
                    "點擊平地放置　[ ] 樓寬　− + 層數"
                } else {
                    "Click level ground   [ ] width   - + floors"
                }
            }
            "helpi" => {
                if zh {
                    "點擊平地，以左上角放置外部模型"
                } else {
                    "Click level ground to set the model corner"
                }
            }
            _ => self.language.editor(k),
        }
    }
    fn button(&mut self, pen: &Pen, r: Rect, key: &'static str, a: Action, active: bool) {
        let over = self.cursor.is_some_and(|x| r.contains(x));
        let bg = if active {
            GOLD
        } else if over {
            C::from_rgb(65, 87, 95)
        } else {
            FILL
        };
        pen.box_at(r, 5, bg);
        pen.text(
            r.center(),
            Align2::CENTER_CENTER,
            self.t(key),
            14.,
            if active { INK } else { LIGHT },
            r.width() - 10.,
        );
        self.buttons.push((r, a));
    }
    pub fn paint(&mut self, ctx: &egui::Context) {
        self.refresh_canvas(ctx);
        let pen = Pen {
            p: ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("map-editor"),
            )),
            s: self.layout.scale,
        };
        self.buttons.clear();
        let a = self.layout.area;
        let w = a.right();
        let h = a.bottom() + FOOT;
        pen.box_at(rect(0., 0., w, h), 0, BG);
        if let Some(tex) = &self.canvas {
            pen.p.image(
                tex.id(),
                pen.rect(a),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                C::WHITE,
            );
        }
        self.draw_map(&pen);
        pen.box_at(rect(0., TOP, LEFT, h - TOP), 0, SIDE_BG);
        pen.box_at(rect(0., 0., w, TOP), 0, BG);
        pen.box_at(rect(17., 17., 4., 28.), 2, GOLD);
        pen.left(34., 31., self.t("title"), 21., LIGHT, LEFT - 54.);
        pen.left(
            LEFT + 18.,
            31.,
            if self.file_label.is_empty() {
                self.t("region")
            } else {
                &self.file_label
            },
            14.,
            GREY,
            w - LEFT - 574.,
        );
        if self.changed {
            pen.box_at(rect(LEFT + 5., 28., 6., 6.), 3, GOLD);
        }
        for (x, bw, key, action) in [
            (544., 65., "undo", Action::Undo),
            (472., 65., "redo", Action::Redo),
            (390., 64., "new", Action::New),
            (319., 98., "load", Action::Load),
            (214., 92., "save", Action::Save),
            (115., 102., "exit", Action::Exit),
        ] {
            self.button(
                &pen,
                rect(w - x, 14., bw, 34.),
                key,
                action,
                action == Action::Save || self.confirm == Some(action),
            );
        }
        pen.left(18., 90., self.t("tools"), 15., MINT, 215.);
        for (i, key) in ["raise", "lower", "smooth", "paint", "building", "tower"]
            .into_iter()
            .enumerate()
        {
            let r = rect(
                17. + 114. * (i % 2) as f32,
                110. + 45. * (i / 2) as f32,
                106.,
                37.,
            );
            self.button(&pen, r, key, Action::Mode(i), self.brush == i);
        }
        for (y, k, n, a, b) in [
            (
                270.,
                if self.brush >= 5 { "width_m" } else { "radius" },
                if self.brush >= 5 {
                    self.tower_w
                } else {
                    self.radius
                },
                Action::Radius(-4),
                Action::Radius(4),
            ),
            (
                314.,
                if self.brush >= 5 {
                    "storeys"
                } else {
                    "strength"
                },
                if self.brush >= 5 {
                    self.levels
                } else {
                    self.strength as u32
                },
                Action::Strength(-1),
                Action::Strength(1),
            ),
        ] {
            pen.left(18., y, self.t(k), 14., LIGHT, 69.);
            self.button(&pen, rect(94., y - 15., 30., 30.), "minus", a, false);
            pen.text(
                pos2(165., y),
                Align2::CENTER_CENTER,
                &format!(
                    "{} {}",
                    n,
                    if self.brush >= 5 {
                        if y == 270. { "m" } else { "" }
                    } else {
                        self.t("level")
                    }
                ),
                15.,
                LIGHT,
                72.,
            );
            self.button(&pen, rect(207., y - 15., 30., 30.), "plus", b, false);
        }
        pen.line(pos2(17., 345.), pos2(237., 345.), FILL);
        if self.brush >= 5 {
            pen.left(
                18.,
                372.,
                &format!(
                    "{} × {} m    ↑ {} m",
                    self.tower_w,
                    self.tower_w,
                    self.levels * 4
                ),
                16.,
                MINT,
                218.,
            );
            self.button(
                &pen,
                rect(17., 406., 220., 38.),
                "import6",
                Action::Mode(6),
                self.brush == 6,
            );
            self.button(
                &pen,
                rect(17., 454., 220., 38.),
                "style",
                Action::Style,
                self.brush == 5,
            );
        } else {
            pen.left(18., 368., self.t("materials"), 15., MINT, 215.);
            for (i, (m, name)) in SWATCHES.into_iter().enumerate() {
                let x = 17. + 56. * (i % 4) as f32;
                let y = 388. + 61. * (i / 4) as f32;
                let r = rect(x, y, 50., 54.);
                let selected = i == self.material && self.brush == 3;
                let over = self.cursor.is_some_and(|p| r.contains(p));
                if over || selected {
                    pen.box_at(r, 4, if selected { GOLD } else { FILL });
                }
                let [red, g, b] = canvas::tint(m);
                pen.box_at(rect(x + 4., y + 4., 42., 26.), 3, C::from_rgb(red, g, b));
                pen.text(
                    pos2(x + 25., y + 41.),
                    Align2::CENTER_CENTER,
                    self.t(name),
                    12.,
                    if selected { INK } else { LIGHT },
                    49.,
                );
                self.buttons.push((r, Action::Material(i)));
            }
        }
        pen.line(pos2(17., 519.), pos2(237., 519.), FILL);
        pen.left(18., 546., self.t("rotation"), 14., GREY, 81.);
        pen.left(
            105.,
            546.,
            &format!("{}{}", self.rotation as u16 * 90, self.t("angle")),
            16.,
            LIGHT,
            49.,
        );
        self.button(
            &pen,
            rect(162., 531., 75., 31.),
            "rotate",
            Action::Rotate,
            false,
        );
        for (i, (k, v)) in [
            ("map", self.t("length").to_owned()),
            (
                "sites",
                (self.map.buildings().len() + self.map.sites().count()).to_string(),
            ),
            ("tiles", self.map.chunk_count().to_string()),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 596. + i as f32 * 26.;
            pen.left(18., y, self.t(k), 14., GREY, 100.);
            pen.text(pos2(234., y), Align2::RIGHT_CENTER, &v, 14., LIGHT, 109.);
        }
        pen.box_at(rect(0., h - FOOT, w, FOOT), 0, BG);
        let ink = if self.confirm.is_some() || self.status == "error" {
            GOLD
        } else {
            MINT
        };
        pen.left(17., h - 18., self.t(self.status), 14., ink, LEFT - 30.);
        if self.status == "error" {
            pen.left(
                LEFT + 14.,
                h - 18.,
                self.t(self.detail),
                14.,
                GOLD,
                w - LEFT - 339.,
            );
        } else {
            pen.left(
                LEFT + 14.,
                h - 18.,
                self.t(match self.brush {
                    4 => "helpb",
                    5 => "helpt",
                    6 => "helpi",
                    _ => "help",
                }),
                14.,
                GREY,
                w - LEFT - 339.,
            );
        }
        if let Some([x, z]) = self.cursor.and_then(|p| self.pos(p)) {
            let ht = self.map.column(x, z).height;
            let label = format!(
                "{} {:.1}    {} {:.1}      {} {:.2} {}",
                self.t("axis_x"),
                x as f32 / 8.,
                self.t("axis_z"),
                z as f32 / 8.,
                self.t("height"),
                ht as f32 / 8.,
                self.t("units")
            );
            pen.text(
                pos2(w - 16., h - 18.),
                Align2::RIGHT_CENTER,
                &label,
                14.,
                LIGHT,
                292.,
            );
        }
    }
    fn draw_map(&mut self, base: &Pen) {
        let a = self.layout.area;
        let p = Pen {
            p: base.p.with_clip_rect(base.rect(a)),
            s: base.s,
        };
        let u = self.units();
        let project = |pos: Pos2| a.center() + (pos - self.centre) / u;
        let interval = if self.span > 2200. {
            800.
        } else if self.span > 550. {
            200.
        } else {
            40.
        };
        let mut value = 0.;
        let grid = C::from_white_alpha(28);
        while value <= SIDE as f32 {
            let start = project(pos2(0., value));
            let end = project(pos2(SIDE as f32, value));
            if (a.top()..a.bottom()).contains(&start.y) {
                p.line(start, end, grid);
            }
            let start = project(pos2(value, 0.));
            let end = project(pos2(value, SIDE as f32));
            if (a.left()..a.right()).contains(&start.x) {
                p.line(start, end, grid);
            }
            value += interval;
        }
        if let Some([x, z]) = self.cursor.and_then(|v| self.pos(v)) {
            let centre = project(pos2(x as f32, z as f32));
            if self.brush == 5 {
                p.box_at(
                    Rect::from_center_size(centre, Vec2::splat(self.tower_w as f32 * 8. / u)),
                    1,
                    C::from_rgba_unmultiplied(245, 182, 70, 155),
                );
            } else if self.brush == 6 {
                p.box_at(Rect::from_center_size(centre, Vec2::splat(6.)), 1, GOLD);
            } else if self.brush == 4 {
                let [w, _, d] = self.assets.building.size;
                let mut size = vec2(w as f32, d as f32) / u;
                if self.rotation % 2 == 1 {
                    size = vec2(size.y, size.x);
                }
                let r = Rect::from_center_size(centre, size);
                let direction = [vec2(0., 1.), vec2(-1., 0.), vec2(0., -1.), vec2(1., 0.)]
                    [self.rotation as usize];
                p.box_at(
                    r.expand(1.),
                    1,
                    C::from_rgba_unmultiplied(255, 187, 60, 182),
                );
                p.line(
                    centre,
                    centre + direction * (size.x.max(size.y) * 0.7),
                    LIGHT,
                );
            } else {
                let r = self.radius as f32 / u * p.s;
                p.p.circle_filled(
                    p.point(centre),
                    r,
                    C::from_rgba_unmultiplied(255, 214, 126, 45),
                );
                p.p.circle_stroke(
                    p.point(centre),
                    r + 1.,
                    Stroke::new(3., C::from_black_alpha(120)),
                );
                p.p.circle_stroke(p.point(centre), r, Stroke::new(1.7, GOLD));
                p.p.circle_filled(p.point(centre), 2.5, LIGHT);
            }
        }
        if let Some(b) = self.selected.and_then(|i| self.map.buildings().get(i)) {
            let r = Rect::from_center_size(
                project(pos2(b.x as f32, b.z as f32)),
                vec2(b.width as f32, b.depth as f32) / u,
            )
            .expand(2.);
            let pts = [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ];
            for i in 0..4 {
                p.line(pts[i], pts[(i + 1) % 4], GOLD);
            }
        }
        let edge = a.right() - 16.;
        let floor = a.bottom() - 15.;
        p.box_at(rect(a.left() + 15., floor - 32., 159., 32.), 4, BG);
        let x = a.left() + 26.;
        let y = floor - 14.;
        let meters = [1., 2., 5., 10., 20., 50., 100.]
            .into_iter()
            .rev()
            .find(|v| v * 8. / u <= 86.)
            .unwrap_or(1.);
        let len = meters * 8. / u;
        for off in [0., len] {
            p.line(pos2(x + off, y - 5.), pos2(x + off, y + 1.), LIGHT);
        }
        p.line(pos2(x, y), pos2(x + len, y), LIGHT);
        p.left(
            x + len + 10.,
            y - 2.,
            &format!("{meters} {}", self.t("units")),
            13.,
            LIGHT,
            125. - len,
        );
        p.box_at(rect(edge - 32., a.top() + 15., 32., 48.), 5, BG);
        p.text(
            pos2(edge - 16., a.top() + 48.),
            Align2::CENTER_CENTER,
            self.t("north"),
            12.,
            LIGHT,
            27.,
        );
        for dx in [-6., 6.] {
            p.line(
                pos2(edge - 16., a.top() + 23.),
                pos2(edge - 16. + dx, a.top() + 35.),
                GOLD,
            );
        }
        for (x, w, k, act) in [
            (0., 33., "plus", Action::Zoom(1)),
            (39., 33., "minus", Action::Zoom(-1)),
            (78., 66., "centre", Action::Home),
            (150., 74., "all", Action::All),
        ] {
            self.button(
                &p,
                rect(edge - 224. + x, floor - 32., w, 32.),
                k,
                act,
                false,
            );
        }
    }
}
