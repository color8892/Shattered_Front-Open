//! Startup binding for M2-01. Keep the 16-byte palette together and the larger
//! simulation metadata once per range. No material file reads during a tick.
use crate::map::{AIR, BEDROCK};
use std::ops::Index;
use voxel_shared::{
    assets::Layers,
    config::load_ron,
    material::{
        MaterialConfig, MaterialEntry, MaterialPalette, MaterialProperties, MaterialRange, Rha,
    },
};

/// The original M2-01 rules. Identical rules can reuse M1 maps and replay headers.
pub const BASE_RULES_DIGEST: u64 = 0x64d1_b44c_a65c_ac36;

/// Immutable shared palette and per-material simulation properties.
#[derive(Debug, PartialEq)]
pub struct MaterialTable {
    entries: MaterialPalette,
    slots: [Option<u8>; 256],
    properties: Vec<MaterialProperties>,
}

impl Index<u8> for MaterialTable {
    type Output = MaterialEntry;
    fn index(&self, id: u8) -> &Self::Output {
        &self.entries[usize::from(id)]
    }
}

#[cfg(test)]
impl std::ops::IndexMut<u8> for MaterialTable {
    fn index_mut(&mut self, id: u8) -> &mut Self::Output {
        &mut self.entries[usize::from(id)]
    }
}

impl MaterialTable {
    /// Return the physical properties of a shade. Only unused expansion slots lack a record.
    pub fn properties(&self, id: u8) -> Option<&MaterialProperties> {
        self.slots[usize::from(id)].map(|i| &self.properties[usize::from(i)])
    }

    /// Unassigned slots must never occur in models or as replacement targets.
    pub fn is_reserved(&self, id: u8) -> bool {
        self.slots[usize::from(id)].is_none()
    }

    /// Air, bedrock and unassigned expansion slots cannot be carved or rewritten.
    pub fn is_destructible(&self, id: u8) -> bool {
        !matches!(id, AIR | BEDROCK) && !self.is_reserved(id)
    }

    /// Project the existing four-byte GPU view directly from the authoritative palette.
    pub fn rgb_roughness(&self) -> [[u8; 4]; 256] {
        self.entries.each_ref().map(|e| e.rgb_roughness)
    }

    pub(super) fn load(layers: &Layers, colors: [[u8; 4]; 256]) -> Result<Self, String> {
        let (path, config) = load_ron::<MaterialConfig>(layers, "config/materials.ron")?;
        Self::bind(config, colors).map_err(|reason| format!("{}: {reason}", path.display()))
    }

    fn bind(mut config: MaterialConfig, colors: [[u8; 4]; 256]) -> Result<Self, String> {
        if config.format_version != 1 {
            return Err(format!(
                "unsupported format_version {}",
                config.format_version
            ));
        }
        let mut covered = [false; 256];
        for &(first, last) in config
            .reserved
            .iter()
            .chain(config.materials.iter().map(|r| &r.indices))
        {
            if first > last {
                return Err(format!("reversed range {first}..={last}"));
            }
            for id in first..=last {
                if std::mem::replace(&mut covered[usize::from(id)], true) {
                    return Err(format!("overlap at material index {id}"));
                }
            }
        }
        if let Some(hole) = covered.iter().position(|&set| !set) {
            return Err(format!("undefined material index {hole}"));
        }

        config.validate_layout()?;
        config.materials.sort_unstable_by_key(|r| r.indices);
        let mut table = Self {
            entries: colors.map(MaterialEntry::reserved),
            slots: [None; 256],
            properties: Vec::with_capacity(config.materials.len()),
        };
        for range in config.materials {
            let (first, last) = range.indices;
            validate_range(&range).map_err(|err| {
                format!(
                    "{} at indices {first}..={last}: {err}",
                    range.properties.code
                )
            })?;
            // Coverage was checked above, so even the last slot fits into a byte.
            let slot = table.properties.len() as u8;
            for id in first..=last {
                let i = usize::from(id);
                table.entries[i] = range.entry(colors[i]);
                table.slots[i] = Some(slot);
            }
            table.properties.push(range.properties);
        }
        table.validate_references()?;
        Ok(table)
    }

    fn validate_references(&self) -> Result<(), String> {
        for id in 0..=u8::MAX {
            if self.is_reserved(id) != matches!(id, 136..=143 | 164..=175 | 224..=255) {
                return Err(format!("incorrect reservation at material index {id}"));
            }
            let target = self[id].scorched_variant;
            if target == 0 {
                continue;
            }
            // Snow exposes soil. Blood marks (218..=223) aren't scorch targets.
            let valid = match id {
                32..=33 => (2..=9).contains(&target),
                88..=119 | 124..=131 => (200..=211).contains(&target),
                2..=31 | 34..=87 | 120..=123 | 132..=135 | 144..=163 => {
                    matches!(target, 176..=199 | 212..=217)
                }
                _ => false,
            };
            if !valid || self.is_reserved(target) {
                return Err(format!("invalid scorched_variant {target} at index {id}"));
            }
        }
        // D03: M57a..f must preserve the original plate, track or engine protection.
        for (source, variant) in [
            (88, 200),
            (96, 202),
            (104, 204),
            (112, 206),
            (124, 208),
            (128, 210),
        ] {
            let target = self[source].scorched_variant;
            if target != 0 && !(variant..=variant + 1).contains(&target) {
                return Err(format!(
                    "unexpected scorched_variant {target} at index {source}"
                ));
            }
            if self.properties(source).map(|p| p.rha_mm)
                != self.properties(variant).map(|p| p.rha_mm)
            {
                return Err(format!("RHA mismatch at indices {source} and {variant}"));
            }
        }
        Ok(())
    }

    /// FNV-1a over resolved values, independent of RON order, formatting and machine layout.
    pub fn rules_digest(&self) -> u64 {
        let mut hash = fnv(0xcbf29ce484222325, b"materials-v1");
        let mut add = |bytes: &[u8]| hash = fnv(hash, bytes);
        for id in 0..=u8::MAX {
            let props = self.properties(id);
            add(&[id, u8::from(props.is_some())]);
            let Some(p) = props else { continue };
            for text in [&p.code, &p.name, &p.category] {
                add(&(text.len() as u32).to_le_bytes());
                add(text.as_bytes());
            }
            add(&p.density_kg_m3.to_le_bytes());
            match p.rha_mm {
                Rha::Unbreakable => add(&[0]),
                Rha::Mm(mm) => {
                    add(&[1]);
                    add(&mm.to_le_bytes());
                }
                Rha::Composite { kinetic, chemical } => {
                    add(&[2]);
                    add(&kinetic.to_le_bytes());
                    add(&chemical.to_le_bytes());
                }
            }
            add(&[u8::from(p.max_span_voxels.is_some())]);
            if let Some(span) = p.max_span_voxels {
                add(&span.to_le_bytes());
            }
            let e = self[id];
            add(&[e.hardness, e.scorched_variant, u8::from(e.can_ignite())]);
            for n in [e.ignition_temp, e.fuel, e.heat_output] {
                add(&n.to_le_bytes());
            }
        }
        hash
    }

    /// Rules plus the exact 256 colours and roughness bytes supplied to the renderer.
    pub fn digest(&self) -> u64 {
        fnv(self.rules_digest(), self.rgb_roughness().as_flattened())
    }
}

fn fnv(seed: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(seed, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
}

fn validate_range(range: &MaterialRange) -> Result<(), &'static str> {
    let p = &range.properties;
    if p.name.trim().is_empty() || p.category.trim().is_empty() {
        return Err("missing material name or category");
    }
    if range.ignition_temp.is_none() && (range.fuel != 0 || range.heat_output != 0) {
        return Err("fuel or heat without ignition_temp");
    }
    let cold = range.ignition_temp.is_none() && range.scorched_variant == 0;
    if range.indices == (AIR, AIR) {
        return if p.code == "M00"
            && cold
            && range.hardness == 0
            && p.density_kg_m3 == 0
            && p.rha_mm == Rha::Mm(0.0)
            && p.max_span_voxels.is_none()
        {
            Ok(())
        } else {
            Err("invalid M00 air")
        };
    }
    if p.density_kg_m3 == 0 || p.max_span_voxels.is_none() {
        return Err("solid requires density and max_span_voxels");
    }
    if range.indices == (BEDROCK, BEDROCK) {
        return if p.code == "M01"
            && cold
            && range.hardness == 255
            && p.rha_mm == Rha::Unbreakable
            && p.max_span_voxels == Some(0)
        {
            Ok(())
        } else {
            Err("invalid M01 bedrock")
        };
    }
    let valid = |mm: f32| mm.is_finite() && mm > 0.0;
    let composite = matches!(p.code.as_str(), "M20" | "M57d");
    match p.rha_mm {
        Rha::Mm(mm) if !composite && valid(mm) => Ok(()),
        Rha::Composite { kinetic, chemical } if composite && valid(kinetic) && valid(chemical) => {
            Ok(())
        }
        _ => Err("invalid RHA per solid voxel"),
    }
}
