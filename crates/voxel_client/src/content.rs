//! Resolve once at startup. Rendering, the 30 Hz runner and editor transitions share the same VOX data.
use super::{AssetSet, Labels, Options, editor::Editor};
use std::{path::PathBuf, sync::Arc};
use voxel_shared::{assets::Layers, config::Preview};

pub(super) struct Content {
    pub layers: Layers,
    pub assets: Arc<AssetSet>,
    pub training: Option<PathBuf>,
    pub labels: Labels,
}
impl Content {
    pub fn load(o: &mut Options) -> Result<Self, String> {
        let layers = Layers::new(&o.assets, &o.mods)?;
        let settings = Preview::load(&layers)?;
        // Explicit CLI switches win. Packs cannot change the simulation clock or worker count.
        let chinese = o.zh.unwrap_or_else(|| settings.chinese());
        o.edge |= settings.edge_scroll;
        o.follow |= settings.follow;
        let training = if let Some(path) = &o.map {
            Some(path.clone())
        } else {
            settings.map(&layers)?
        };
        let labels = Labels::load(&layers, chinese)?;
        let assets = Arc::new(voxel_sim::vox_loader::load_layers(&layers)?);
        Ok(Self {
            layers,
            assets,
            training,
            labels,
        })
    }

    /// Inspect actual content without creating a window, starting the runner or changing the save directory.
    pub fn check(&self, o: &Options) -> Result<(), String> {
        let labels = &self.labels;
        let editor = Editor::open(
            o,
            [1280, 720],
            labels,
            self.training.as_deref(),
            Arc::clone(&self.assets),
        )?;
        let manifest = serde_json::json!({
            "language": labels.locale_id(),
            "scene": labels.text("scene"),
            "editor_title": labels.editor("title"),
            "workers":o.workers,
            "fps":o.fps,
            "edge_scroll":o.edge,
            "follow":o.follow,
            "config":self.layers.resolve("config/preview.ron")?,
            "training_map":self.training,
            "buildings":editor.map().buildings().len(),
            "articulated":self.assets.tank_scene.is_some(),
            "material_digest":format!("{:016x}", self.assets.material_palette.digest()),
            "material_rules":format!("{:016x}", self.assets.material_palette.rules_digest()),
            "material_count":256,
            "palette_rules_hash":format!("{:016x}",editor.map().palette_rules_hash()),
        });
        println!("{manifest}");
        Ok(())
    }
}
