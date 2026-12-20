//! M2-01 material palette and the schema of the versioned, range-based RON file.
use bytemuck::{Pod, Zeroable};
use serde::Deserialize;

/// One 16-byte M1 material record. The current viewer uploads only the first four bytes.
/// The raw MagicaVoxel alpha channel does not represent roughness.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct MaterialEntry {
    /// sRGB and quantized roughness from the common VOX palette.
    pub rgb_roughness: [u8; 4],
    pub hardness: u8,
    /// Zero means no substitution, including for already scorched surfaces.
    pub scorched_variant: u8,
    thermal_flags: u8,
    _pad0: u8,
    /// Degrees Celsius, meaningful only when `can_ignite()` is true.
    pub ignition_temp: u16,
    /// Fuel and heat each use the sheet's 0..=255 range.
    pub fuel: u16,
    pub heat_output: u16,
    _pad1: u16,
}

/// Direct lookup by the one-byte voxel value. Physical properties stay in the sim table.
pub type MaterialPalette = [MaterialEntry; 256];

impl MaterialEntry {
    /// Keep unused expansion slots visible to palette tools without assigning them physics.
    pub fn reserved(rgb_roughness: [u8; 4]) -> Self {
        Self {
            rgb_roughness,
            ..Self::default()
        }
    }

    /// Whether an ignition temperature was supplied. Zero degrees is distinct from absence.
    pub fn can_ignite(self) -> bool {
        self.thermal_flags & 1 != 0
    }
}

/// Equivalent rolled homogeneous armour per voxel, in millimetres.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub enum Rha {
    Unbreakable,
    Mm(f32),
    Composite { kinetic: f32, chemical: f32 },
}

/// Simulation properties shared by all shades in a material range.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MaterialProperties {
    /// Stable sheet identifier, including suffixes such as M57d.
    pub code: String,
    /// Authoring labels from the sheet. UI labels use the locale files.
    pub name: String,
    pub category: String,
    pub density_kg_m3: u16,
    pub rha_mm: Rha,
    /// None for air. A zero-length cantilever is a distinct value.
    #[serde(deserialize_with = "Option::deserialize")]
    pub max_span_voxels: Option<u16>,
}

/// A single inclusive interval. All fields are required, including explicit `None` values.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialRange {
    pub indices: (u8, u8),
    pub properties: MaterialProperties,
    pub hardness: u8,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ignition_temp: Option<u16>,
    pub fuel: u8,
    pub heat_output: u8,
    pub scorched_variant: u8,
}

impl MaterialRange {
    /// Bind a shade to the range's physical and thermal settings.
    pub fn entry(&self, rgb_roughness: [u8; 4]) -> MaterialEntry {
        MaterialEntry {
            rgb_roughness,
            hardness: self.hardness,
            scorched_variant: self.scorched_variant,
            thermal_flags: u8::from(self.ignition_temp.is_some()),
            ignition_temp: self.ignition_temp.unwrap_or_default(),
            fuel: self.fuel.into(),
            heat_output: self.heat_output.into(),
            ..MaterialEntry::default()
        }
    }
}

/// Parsed material file. The simulation validates all ranges and references before use.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialConfig {
    pub format_version: u32,
    pub reserved: Vec<(u8, u8)>,
    pub materials: Vec<MaterialRange>,
}

impl MaterialConfig {
    /// D02 fixes the index-to-code layout for all models. Derive that contract from
    /// the shipping RON, so there is no second list of ranges or fallback file.
    pub fn validate_layout(&self) -> Result<(), String> {
        let original: Self =
            ron::from_str(include_str!("../../../assets/base/config/materials.ron"))
                .map_err(|e| format!("invalid built-in material layout: {e}"))?;
        for material in &self.materials {
            let (first, last) = material.indices;
            let code = &material.properties.code;
            if !original
                .materials
                .iter()
                .any(|base| base.indices == material.indices && base.properties.code == *code)
            {
                return Err(format!(
                    "unexpected material {code:?} at indices {first}..={last}"
                ));
            }
        }
        Ok(())
    }
}
