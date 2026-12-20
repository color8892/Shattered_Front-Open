//! Asset paths are resolved only at load time. Simulated ticks consume decoded data.
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

const RON_LIMIT: u64 = 4 * 1024 * 1024;

// Treat Windows device aliases as invalid on every platform, even with extensions.
fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    let stem = name
        .split_once('.')
        .map_or(name, |(head, _)| head)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "NUL" | "PRN" | "CON" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return false;
    }
    !matches!(
        stem.strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT")),
        Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    )
}

fn validate(relative: &str) -> Result<(), String> {
    if !relative.split('/').all(valid_name) {
        return Err(format!("invalid asset path: {relative:?}"));
    }
    Ok(())
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and directory mount points are redirects too.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
        Ok(meta) if linked(&meta) => Err(format!("redirected asset path: {}", path.display())),
        Ok(meta) => Ok(Some(meta)),
    }
}

fn directory(path: &Path) -> Result<(), String> {
    if metadata(path)?.is_some_and(|m| m.is_dir()) {
        Ok(())
    } else {
        Err(format!("expected asset directory: {}", path.display()))
    }
}

fn find(layer: &Path, relative: &str) -> Result<Option<PathBuf>, String> {
    let mut path = layer.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let Some(meta) = metadata(&path)? else {
            return Ok(None);
        };
        if parts.peek().is_none() {
            if !meta.is_file() {
                return Err(format!("expected file: {}", path.display()));
            }
        } else if !meta.is_dir() {
            return Err(format!("expected asset directory: {}", path.display()));
        }
    }
    Ok(Some(path))
}

/// A caller-selected asset root and explicit mod order. No directory enumeration or writes.
#[derive(Debug, Clone)]
pub struct Layers {
    root: PathBuf,
    mods: Vec<String>,
}

impl Layers {
    /// Validate base and every named mod. An absent file is inherited, an absent mod is an error.
    pub fn new(root: &Path, mods: &[String]) -> Result<Self, String> {
        if let Some(name) = mods.iter().find(|s| !valid_name(s)) {
            return Err(format!("invalid mod name: {name:?}"));
        }
        let root = std::path::absolute(root).map_err(|e| format!("{}: {e}", root.display()))?;
        let layers = Self {
            root,
            mods: mods.to_vec(),
        };
        for name in layers.order() {
            layers.directory(name)?;
        }
        Ok(layers)
    }

    fn order(&self) -> impl Iterator<Item = Option<&str>> {
        std::iter::once(None).chain(self.mods.iter().map(|m| Some(m.as_str())))
    }

    fn directory(&self, module: Option<&str>) -> Result<PathBuf, String> {
        directory(&self.root)?;
        let path = if let Some(name) = module {
            let mods = self.root.join("mods");
            directory(&mods).map_err(|e| format!("mod {name:?}: {e}"))?;
            mods.join(name)
        } else {
            self.root.join("base")
        };
        directory(&path)?;
        Ok(path)
    }

    /// Resolve in the base layer alone, useful for validating a required key set.
    pub fn base_file(&self, relative: &str) -> Result<Option<PathBuf>, String> {
        validate(relative)?;
        find(&self.directory(None)?, relative)
    }

    fn matches(&self, names: &[&str]) -> Result<Vec<PathBuf>, String> {
        for name in names {
            validate(name)?;
        }
        let mut files = Vec::new();
        for name in self.order() {
            let layer = self.directory(name)?;
            for relative in names {
                if let Some(file) = find(&layer, relative)? {
                    files.push(file);
                    break;
                }
            }
        }
        Ok(files)
    }

    /// Return all existing versions of a slash-separated relative path, base first.
    pub fn files(&self, relative: &str) -> Result<Vec<PathBuf>, String> {
        self.matches(&[relative])
    }

    /// Return the highest-priority matching file, or None if absent in every layer.
    pub fn resolve(&self, relative: &str) -> Result<Option<PathBuf>, String> {
        Ok(self.files(relative)?.pop())
    }

    /// Prefer the first available variant within each layer. A later layer always takes priority.
    pub fn resolve_preferred(&self, names: &[&str]) -> Result<Option<PathBuf>, String> {
        Ok(self.matches(names)?.pop())
    }

    /// Read the winning .ron file as UTF-8, stripping an optional BOM. The caller validates its schema.
    pub fn read_ron(&self, relative: &str) -> Result<Option<(PathBuf, String)>, String> {
        if Path::new(relative).extension().and_then(|ext| ext.to_str()) != Some("ron") {
            return Err(format!("expected .ron asset: {relative:?}"));
        }
        let Some(file) = self.resolve(relative)? else {
            return Ok(None);
        };
        let mut content = String::new();
        fs::File::open(&file)
            .and_then(|f| f.take(RON_LIMIT + 1).read_to_string(&mut content))
            .map_err(|e| format!("{}: {e}", file.display()))?;
        if content.len() as u64 > RON_LIMIT {
            return Err(format!(
                "{}: RON file exceeds {RON_LIMIT} bytes",
                file.display()
            ));
        }
        if content.starts_with('\u{feff}') {
            content.remove(0);
        }
        Ok(Some((file, content)))
    }
}

#[cfg(test)]
mod tests;
