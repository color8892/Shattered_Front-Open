//! Typed RON configuration. Only the selected layer is decoded; bad overrides never fall back.
use crate::assets::Layers;
use serde::{Deserialize, de::DeserializeOwned};
use std::path::PathBuf;

/// Load one complete, versioned config file at startup. The file path is retained for diagnostics.
pub fn load_ron<T: DeserializeOwned>(
    layers: &Layers,
    relative: &str,
) -> Result<(PathBuf, T), String> {
    let (path, text) = layers
        .read_ron(relative)?
        .ok_or_else(|| format!("missing configuration: {relative}"))?;
    let data = ron::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((path, data))
}

/// Preview defaults are presentation only. No FPS or worker overrides can be supplied by a content pack.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    format_version: u32,
    language: String,
    pub edge_scroll: bool,
    pub follow: bool,
    pub training_map: String,
}

impl Preview {
    /// Read the winning settings and reject invalid input before opening any window.
    pub fn load(layers: &Layers) -> Result<Self, String> {
        let (path, preview) = load_ron::<Self>(layers, "config/preview.ron")?;
        preview
            .validate()
            .map_err(|reason| format!("{}: {reason}", path.display()))?;
        Ok(preview)
    }
    fn validate(&self) -> Result<(), String> {
        if self.format_version != 1 {
            return Err(format!(
                "unsupported format_version {}",
                self.format_version
            ));
        }
        if !matches!(self.language.as_str(), "zh-TW" | "en-US") {
            return Err(format!("unsupported language {:?}", self.language));
        }
        if !self.training_map.starts_with("maps/")
            || !self.training_map.ends_with(".vmap")
            || self.training_map.split('/').any(|name| {
                name.is_empty() || matches!(name, "." | "..") || name.contains(['\\', ':'])
            })
        {
            return Err(format!(
                "expected maps/<name>.vmap, got {:?}",
                self.training_map
            ));
        }
        Ok(())
    }
    /// Locale ID has already been validated.
    pub fn chinese(&self) -> bool {
        self.language == "zh-TW"
    }
    /// A source checkout can generate the original map when no packaged fixture exists.
    pub fn map(&self, layers: &Layers) -> Result<Option<PathBuf>, String> {
        let selected = layers.resolve(&self.training_map)?;
        if selected.is_none() && self.training_map != "maps/training.vmap" {
            return Err(format!("missing configured map: {}", self.training_map));
        }
        Ok(selected)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const DEFAULTS: &str = include_str!("../../../assets/base/config/preview.ron");
    #[test]
    fn defaults_match_the_viewer() {
        let v: Preview = ron::from_str(DEFAULTS).unwrap();
        v.validate().unwrap();
        assert!(v.chinese() && !v.follow && !v.edge_scroll);
    }
    #[test]
    fn malformed_or_incompatible_preview_is_not_accepted() {
        for (a, b) in [
            ("zh-TW", "other"),
            ("version: 1", "version: 2"),
            ("maps/training.vmap", "maps/../secret.vmap"),
            ("maps/training.vmap", "../maps/foo.vmap"),
            ("maps/training.vmap", "maps/file.vox"),
        ] {
            let v: Preview = ron::from_str(&DEFAULTS.replace(a, b)).unwrap();
            assert!(v.validate().is_err());
        }
        assert!(
            ron::from_str::<Preview>(&DEFAULTS.replace("follow:", "workers: 1, follow:")).is_err()
        );
    }
}
