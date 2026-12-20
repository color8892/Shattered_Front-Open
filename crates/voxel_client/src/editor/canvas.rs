//! Sample only the visible rectangle. Reuse the document pool and texture.
//! Hover and status changes do not rebuild the terrain.
use super::*;
use egui::{Color32 as C, ColorImage, TextureOptions};
use rayon::prelude::*;

pub(super) fn tint(id: u8) -> [u8; 3] {
    match id {
        2..=9 => [163, 129, 90],
        10..=13 => [221, 193, 135],
        14..=17 => [158, 156, 138],
        18..=23 => [110, 120, 116],
        24..=31 => [126, 157, 93],
        32..=33 => [221, 231, 221],
        34..=37 => [67, 76, 78],
        _ => [149, 139, 118],
    }
}

fn image(
    map: &Map,
    palette: &[[u8; 4]; 256],
    centre: Pos2,
    span: f32,
    shape: [usize; 2],
    aspect: f32,
) -> ColorImage {
    let [w, h] = shape;
    let origin = centre - vec2(span * aspect, span) * 0.5;
    let px = span * aspect / w as f32;
    let pz = span / h as f32;
    let d = pz.round().max(1.) as u32;
    let mut pixels = vec![C::TRANSPARENT; w * h];
    map.pool().install(|| {
        pixels
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(row, line)| {
                let zf = origin.y + (row as f32 + 0.5) * pz;
                for (col, pixel) in line.iter_mut().enumerate() {
                    let xf = origin.x + (col as f32 + 0.5) * px;
                    if !(0.0..SIDE as f32).contains(&xf) || !(0.0..SIDE as f32).contains(&zf) {
                        let g = if (row + col) % 13 == 0 { 37 } else { 31 };
                        *pixel = C::from_rgb(g, g + 10, g + 13);
                        continue;
                    }
                    let (x, z) = (xf as u32, zf as u32);
                    let top = map.surface(x, z);
                    let y = top.height as f32;
                    let north = map.surface(x, z.saturating_sub(d)).height as f32;
                    let west = map.surface(x.saturating_sub(d), z).height as f32;
                    let slope = (2. * y - west - north) / d as f32;
                    let relief = (slope * 0.21).clamp(-0.40, 0.22);
                    let n = (x / 3).wrapping_mul(73856093) ^ (z / 3).wrapping_mul(19349663);
                    let grain = (n % 73) as f32 / 1300. - 0.028;
                    let building = top.material > 37;
                    let color = if building {
                        let [r, g, b, _] = palette[top.material as usize];
                        [r, g, b]
                    } else {
                        tint(top.material)
                    };
                    let lift = if building {
                        0.12
                    } else {
                        ((y - 64.) * 0.006).clamp(-0.25, 0.21)
                    };
                    let contour = if !building
                        && top.material != map::ASPHALT
                        && (y / 8.).floor() != (north.min(west) / 8.).floor()
                    {
                        0.12
                    } else {
                        0.
                    };
                    let light = 1. + relief + grain + lift - contour;
                    let [r, g, b] = color.map(|c| (c as f32 * light).round().clamp(0., 255.) as u8);
                    *pixel = C::from_rgb(r, g, b);
                }
            })
    });
    ColorImage::new(shape, pixels)
}

impl Editor {
    pub(super) fn refresh_canvas(&mut self, ctx: &egui::Context) {
        if !self.refresh {
            return;
        }
        let size = self.layout.area.size();
        let scale = self.layout.scale.min(1450. / size.x);
        let shape = [
            (size.x * scale).round().max(1.) as usize,
            (size.y * scale).round().max(1.) as usize,
        ];
        let output = image(
            &self.map,
            &self.assets.material_palette.rgb_roughness(),
            self.centre,
            self.span,
            shape,
            size.x / size.y,
        );
        if let Some(tex) = &mut self.canvas {
            tex.set(output, TextureOptions::NEAREST);
        } else {
            self.canvas = Some(ctx.load_texture("terrain", output, TextureOptions::NEAREST));
        }
        self.refresh = false;
    }
}
