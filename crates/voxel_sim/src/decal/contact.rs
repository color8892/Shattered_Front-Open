//! Visual response for kinetic shots. The preview does not damage a vehicle
//! or spawn another projectile behind it.
use super::{Decal, DecalKind};
use crate::{ballistics::ImpactEvent, map::AIR, raycast::Grid, vox_loader::MaterialTable};
use glam::DVec3;
use rustc_hash::FxBuildHasher;
use std::hash::BuildHasher;
use voxel_shared::material::Rha;

struct Ammo {
    reference_j: f64,
    rha_mm: f64,
    radius: f64,
}

// A-series kinetic rounds. Only the 0 m RHA column comes from the sheet.
// The sheet does not specify mass. Energy and visual radii are preview settings.
fn ammo(id: u16) -> Option<Ammo> {
    let (reference_j, rha_mm, radius) = match id {
        1 => (2_000., 7., 0.17),
        2 => (1_700., 6., 0.14),
        3 => (3_500., 9., 0.19),
        4 => (18_000., 25., 0.24),
        5 => (10_000_000., 500., 0.34),
        16 => (500., 2., 0.12),
        _ => return None,
    };
    Some(Ammo {
        reference_j,
        rha_mm,
        radius,
    })
}

/// Full-energy M2-05 preview value in joules. Unsupported rounds return None.
pub fn preview_energy_j(ammo_id: u16) -> Option<f64> {
    Some(ammo(ammo_id)?.reference_j)
}

fn surface(id: u8, cosine: f64, hardness: u8) -> DecalKind {
    match id {
        80..=119 | 124..=131 | 158..=163 | 196..=211 if cosine < 0.5 && hardness >= 160 => {
            DecalKind::Scratch
        }
        38..=51 | 184..=187 | 220..=221 => DecalKind::Concrete,
        52..=59 | 188..=191 => DecalKind::Brick,
        60..=73 | 192..=195 => DecalKind::Wood,
        _ => DecalKind::Hole,
    }
}

struct Face {
    voxel: [u32; 3],
    position: DVec3,
    normal: DVec3,
}

impl Face {
    fn mark(&self, event: &ImpactEvent, kind: DecalKind, radius: f64) -> Decal {
        let dir = DVec3::from_array(event.incoming);
        let axis = self.normal;
        let dot = dir.dot(axis);
        let planar = dir - axis * dot;
        let tangent = if planar.length_squared() > 1e-16 {
            planar.normalize()
        } else if axis.x == 0. {
            DVec3::X
        } else {
            DVec3::Y
        };
        let stretch = 1. + (1. - dot.abs().min(1.)) * 0.65;
        let (a, b) = match kind {
            DecalKind::Hole => (stretch, 1.),
            DecalKind::Scratch => (2. * stretch, 0.35),
            DecalKind::Concrete => (1.5 * stretch, 1.5),
            DecalKind::Brick => (1.35 * stretch, 1.2),
            DecalKind::Wood => (1.65 * stretch, 0.85),
            DecalKind::Exit => (1.75 * stretch, 1.55),
        };
        let key = (
            event.shooter_id,
            event.projectile_id,
            event.ammo_id,
            event.hit.shape_id,
            self.voxel,
            kind as u32,
        );
        Decal {
            shape_id: event.hit.shape_id,
            voxel: self.voxel,
            position: self.position.as_vec3().to_array(),
            normal: axis.as_vec3().to_array(),
            tangent: tangent.as_vec3().to_array(),
            radii: [(a * radius) as f32, (b * radius) as f32],
            kind,
            seed: FxBuildHasher.hash_one(key) as u32,
        }
    }
}

fn in_bounds(cell: [u32; 3], size: [u32; 3]) -> bool {
    (0..3).all(|i| cell[i] < size[i])
}

pub(super) fn marks(
    event: &ImpactEvent,
    grid: &impl Grid,
    table: &MaterialTable,
) -> Option<(Decal, Option<Decal>)> {
    let round = ammo(event.ammo_id)?;
    let size = grid.dimensions().ok()?;
    let voxel = event.hit.voxel;
    if !in_bounds(voxel, size) || !event.energy_j.is_finite() || event.energy_j <= 0. {
        return None;
    }
    // Earlier contacts on this tick may already have removed or scorched this cell.
    let id = grid.material(voxel);
    let dir = DVec3::from_array(event.incoming);
    let normal = DVec3::from_array(event.hit.normal);
    let position = DVec3::from_array(event.hit.position);
    let axis = normal.round();
    let offset = position - DVec3::from_array(voxel.map(f64::from)) - DVec3::splat(0.5);
    let cosine = -dir.dot(axis);
    if !table.is_destructible(id)
        || !dir.is_normalized()
        || !axis.is_normalized()
        || !axis.abs_diff_eq(normal, 1e-8)
        || !position.is_finite()
        || offset.abs().max_element() > 0.500_000_01
        || (offset.dot(axis) - 0.5).abs() > 1e-8
        || cosine <= 0.
    {
        return None;
    }
    let fraction = (event.energy_j / round.reference_j).min(1.);
    let radius = |strength: f64| round.radius * (0.55 + strength.sqrt() * 0.45);
    let kind = surface(id, cosine, table[id].hardness);
    let first = Face {
        voxel,
        position,
        normal: axis,
    };
    let mark = first.mark(event, kind, radius(fraction));
    let exit = if kind == DecalKind::Scratch {
        None
    } else {
        exit_face(grid, table, size, first, dir, fraction * round.rha_mm)
            .map(|(face, left)| face.mark(event, DecalKind::Exit, radius(left / round.rha_mm)))
    };
    Some((mark, exit))
}

// Traverse only the first contiguous solid. Charge the actual chord in each
// cell, so oblique hits travel farther. An exit belongs to the last solid,
// never the first empty cell or the next object across a gap.
fn exit_face(
    grid: &impl Grid,
    table: &MaterialTable,
    size: [u32; 3],
    first: Face,
    dir: DVec3,
    mut left: f64,
) -> Option<(Face, f64)> {
    let mut voxel = first.voxel;
    let mut t = 0.;
    // A mod can define a very low equivalent thickness. Limit preview work
    // even if such a material covers the entire map. No exit is guessed on timeout.
    for _ in 0..1_024 {
        let cost = match table.properties(grid.material(voxel))?.rha_mm {
            Rha::Mm(mm) => mm,
            Rha::Composite { kinetic, .. } => kinetic,
            Rha::Unbreakable => return None,
        };
        let mut next = [f64::INFINITY; 3];
        for i in 0..3 {
            if dir[i] != 0. {
                let plane = f64::from(voxel[i]) + f64::from(u8::from(dir[i] > 0.));
                next[i] = (plane - first.position[i]) / dir[i];
            }
        }
        let end = next[0].min(next[1]).min(next[2]);
        left -= (end - t) * f64::from(cost);
        if left <= 0. || end <= t {
            return None;
        }
        let last = voxel;
        let mut normal = DVec3::ZERO;
        // Advance ties simultaneously with the same face priority as raycast.
        for i in (0..3).rev() {
            if next[i] == end {
                normal = DVec3::ZERO;
                normal[i] = dir[i].signum();
                voxel[i] = voxel[i].wrapping_add_signed(normal[i] as i32);
            }
        }
        if !in_bounds(voxel, size) || grid.material(voxel) == AIR {
            return Some((
                Face {
                    voxel: last,
                    position: first.position + dir * end,
                    normal,
                },
                left,
            ));
        }
        t = end;
    }
    None
}
