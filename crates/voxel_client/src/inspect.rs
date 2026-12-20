//! Optional read-only CPU probe of the rendered 3D map. No GPU readback or simulation command.
use crate::{
    locale::{Labels, fit_text},
    viewport::View,
};
use egui::{Align2, Color32 as Color, FontId, Rect, Stroke, pos2, vec2};
use glam::Vec2;
use voxel_sim::{
    battlefield::{HULL, TERRAIN, TURRET, WORKSHOP, identify_hit, tank_parts},
    map::{HEIGHT, Map, SIDE, TILE},
    raycast::{Grid, Hit, Ray, Scene, Trace},
    vox_loader::AssetSet,
};

// Keep the GPU's inclusive end tile in the reduced-memory preview.
// The simulation always traces the complete map.
pub(crate) struct Visible<'a> {
    pub(crate) map: &'a Map,
    pub(crate) near: bool,
    pub(crate) changes: Option<&'a crate::demolition::Display>,
}
fn visible(x: u32, z: u32) -> bool {
    let half = SIDE / 2;
    let radius = crate::viewport::DISTRICT_RADIUS;
    let tiles = (half - radius) / TILE..=(half + radius) / TILE;
    tiles.contains(&(x / TILE)) && tiles.contains(&(z / TILE))
}
impl Grid for Visible<'_> {
    fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
        if self.near && !visible(x, z) {
            0
        } else {
            self.changes
                .and_then(|d| d.voxel([x, y, z]))
                .unwrap_or_else(|| self.map.voxel(x, y, z))
        }
    }
}

/// Screen fractions stay valid at different Windows display scales.
pub struct Probe {
    at: Vec2,
    pub hit: Option<Hit>,
    pub ray: Ray,
}
pub(crate) fn height(map: &Map, [x, z]: [f32; 2]) -> f64 {
    f64::from(
        map.column((x as u32).min(SIDE - 1), (z as u32).min(SIDE - 1))
            .height,
    ) + 1.
}

/// Mirror the orthographic projection of voxel_raymarch.wgsl without temporal jitter.
pub(crate) fn sight(view: &View, screen: Vec2, pixel: Vec2, floor: f64, top: f64) -> Ray {
    let [x, z] = view.focus.map(f64::from);
    let (sy, cy) = f64::from(view.yaw).sin_cos();
    let (sp, cp) = f64::from(view.pitch).sin_cos();
    let [u, v] = ((pixel - screen * 0.5) * (view.width / screen.x))
        .to_array()
        .map(f64::from);
    let forward = v / sp + (top - floor) * cp / sp;
    Ray {
        origin: [x + cy * u + sy * forward, top, z - sy * u + cy * forward],
        direction: [-sy * cp, -sp, -cy * cp],
        max_distance: top / sp,
    }
}
impl Probe {
    /// The screen pointer is in physical pixels, or the viewport centre when absent.
    pub fn sample(
        view: &View,
        screen: Vec2,
        point: Option<Vec2>,
        map: &Map,
        assets: &AssetSet,
        near: bool,
        changes: Option<&crate::demolition::Display>,
    ) -> Result<Self, String> {
        let pixel = point.unwrap_or(screen * 0.5);
        let [x, z] = view.tank.map(f64::from);
        let y = height(map, view.tank);
        let parts = tank_parts(
            assets,
            [x, y, z],
            f64::from(view.tank_yaw),
            f64::from(view.turret_yaw),
        )?;
        let grid = Visible { map, near, changes };
        let scene = Scene::new(&grid, &parts)?;
        let ray = sight(
            view,
            screen,
            pixel,
            height(map, view.focus),
            f64::from(HEIGHT) + y + 1.,
        );
        Ok(Self {
            at: pixel / screen,
            ray,
            hit: scene.trace(ray).map(|hit| identify_hit(map, hit)),
        })
    }

    pub fn paint(&self, ctx: &egui::Context, labels: &Labels, assets: &AssetSet, blasting: bool) {
        let rect = ctx.content_rect();
        if rect.width() < 500. || rect.height() < 300. {
            return;
        }
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("m2-probe"),
        ));
        let center = rect.min + vec2(self.at.x * rect.width(), self.at.y * rect.height());
        let bg = Color::from_rgba_unmultiplied(13, 26, 31, 240);
        let gold = Color::from_rgb(255, 199, 101);
        let mint = Color::from_rgb(133, 230, 195);
        let white = Color::from_rgb(246, 245, 234);
        let soft = Color::from_rgb(188, 210, 214);
        let ink = if self.hit.is_some() { gold } else { soft };
        p.circle_stroke(center, 9., Stroke::new(3., bg));
        p.circle_stroke(center, 9., Stroke::new(1.4, ink));
        p.circle_filled(center, 1.6, ink);
        for d in [vec2(0., 1.), vec2(0., -1.), vec2(1., 0.), vec2(-1., 0.)] {
            p.line_segment([center + d * 12., center + d * 17.], Stroke::new(1.5, ink));
        }
        // Put the readout on the opposite side when it would cover the cursor.
        let x = if !blasting && center.x < 312. && center.y < 284. {
            rect.right() - 302.
        } else {
            18.
        };
        let width = 284.;
        let y = 106.;
        let txt = |s| labels.text(s);
        let label = |pos, word: &str, size, color, limit| {
            fit_text(
                &p,
                pos,
                Align2::LEFT_CENTER,
                word,
                FontId::proportional(size),
                color,
                limit,
            );
        };
        let right = |dy, word: &str, color| {
            fit_text(
                &p,
                pos2(x + width - 16., y + dy),
                Align2::RIGHT_CENTER,
                word,
                FontId::proportional(14.),
                color,
                151.,
            );
        };
        p.rect_filled(
            Rect::from_min_size(
                pos2(x, y),
                vec2(width, if self.hit.is_some() { 154. } else { 50. }),
            ),
            6,
            bg,
        );
        label(pos2(x + 16., y + 23.), txt("probe"), 14., gold, 120.);
        let Some(hit) = self.hit else {
            right(23., txt("probe_miss"), soft);
            return;
        };
        let shape = match hit.shape_id {
            HULL => txt("probe_hull").to_owned(),
            TURRET => txt("probe_turret").to_owned(),
            TERRAIN => txt("probe_ground").to_owned(),
            id => format!("{}  #{:03}", txt("probe_workshop"), id - WORKSHOP + 1),
        };
        right(23., &shape, mint);
        let table = &assets.material_palette;
        let id = hit.material;
        let m = table[id];
        let [r, g, b, _] = voxel_sim::destruction::rim::display_palette(table)[usize::from(id)];
        let chip = Rect::from_min_size(pos2(x + 16., y + 44.), vec2(22., 22.));
        p.rect_filled(chip.expand(1.), 3, soft);
        p.rect_filled(chip, 3, Color::from_rgb(r, g, b));
        let material = table
            .properties(id)
            .map_or(txt("probe_reserved"), |v| labels.material(&v.code));
        label(pos2(x + 49., y + 55.), material, 19., white, 218.);
        let code = table.properties(id).map_or("—", |v| v.code.as_str());
        label(
            pos2(x + 16., y + 86.),
            &format!("{}  #{id:03}  ·  {code}", txt("probe_index")),
            14.,
            soft,
            248.,
        );
        label(
            pos2(x + 16., y + 110.),
            &format!("{}   {}", txt("probe_hardness"), m.hardness),
            14.,
            white,
            110.,
        );
        right(110., &format!("{}   {}", txt("probe_fuel"), m.fuel), white);
        let [a, b, c] = hit.voxel;
        label(pos2(x + 16., y + 134.), txt("probe_cell"), 14., soft, 105.);
        right(134., &format!("{a}  /  {b}  /  {c}"), mint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn near_probe_stops_at_last_uploaded_tile() {
        assert!(visible(2976, 5039));
        assert!(!visible(2975, 4000));
        assert!(!visible(4000, 5040));
    }
    #[test]
    fn off_axis_pointer_tracks_pan_zoom_and_orbit() {
        let screen = Vec2::new(1920., 1080.);
        for (yaw, expected_z) in [(0., 3800.), (std::f32::consts::FRAC_PI_2, 3600.)] {
            let view = View {
                focus: [4000., 3700.],
                width: 1920.,
                pitch: std::f32::consts::FRAC_PI_6,
                yaw,
                tank: [0.; 2],
                tank_yaw: 0.,
                turret_yaw: 0.,
            };
            let ray = sight(
                &view,
                screen,
                screen * 0.5 + Vec2::new(100., 50.),
                67.,
                513.,
            );
            let t = (67. - ray.origin[1]) / ray.direction[1];
            assert!((ray.origin[0] + t * ray.direction[0] - 4100.).abs() < 1e-4);
            assert!((ray.origin[2] + t * ray.direction[2] - expected_z).abs() < 1e-4);
        }
    }
    #[test]
    fn center_ray_at_any_zoom_and_yaw_crosses_focus_on_terrain_plane() {
        let screen = Vec2::new(1920., 1080.);
        for yaw in [0., 0.52, 3.2] {
            let view = View {
                focus: [4000., 3700.],
                width: 700.,
                pitch: 0.63,
                yaw,
                tank: [0.; 2],
                tank_yaw: 0.,
                turret_yaw: 0.,
            };
            let ray = sight(&view, screen, screen * 0.5, 67., 513.);
            let t = (67. - ray.origin[1]) / ray.direction[1];
            for (i, v) in [4000., 67., 3700.].into_iter().enumerate() {
                assert!((ray.origin[i] + t * ray.direction[i] - v).abs() < 1e-8);
            }
        }
    }
}
