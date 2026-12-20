//! Standalone editing state inside the same viewport. Editing operates on a
//! local document only; nothing writes into the running simulation.
mod canvas;
mod panel;
use crate::{Options, locale::Labels};
use egui::{Pos2, Rect, Vec2, pos2, vec2};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use voxel_sim::{
    map::{self, Brush, Map, SIDE, Tool},
    vox_loader::AssetSet,
};
use winit::{
    event::{MouseButton, MouseScrollDelta, WindowEvent},
    keyboard::{KeyCode as Key, PhysicalKey},
};

const LEFT: f32 = 254.;
const TOP: f32 = 62.;
const FOOT: f32 = 36.;
const LIMIT: u64 = 384 * 1024 * 1024;
const SWATCHES: [(u8, &str); 7] = [
    (map::GRASS, "grass"),
    (map::DIRT, "dirt"),
    (map::SAND, "sand"),
    (map::ASPHALT, "asphalt"),
    (map::GRAVEL, "gravel"),
    (map::ROCK, "rock"),
    (map::SNOW, "snow"),
];
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Mode(usize),
    Material(usize),
    Rotate,
    Style,
    Radius(i32),
    Strength(i32),
    Undo,
    Redo,
    Save,
    Load,
    New,
    Home,
    All,
    Zoom(i32),
    Exit,
    Discard,
}
struct Layout {
    scale: f32,
    area: Rect,
}
impl Layout {
    fn fit(&self) -> f32 {
        8200. * (self.area.height() / self.area.width()).max(1.)
    }
    fn editable(&self, p: Pos2) -> bool {
        let a = self.area;
        let north = Rect::from_min_size(pos2(a.right() - 48., a.top() + 15.), vec2(32., 48.));
        let bar = Rect::from_min_size(pos2(a.left() + 15., a.bottom() - 47.), vec2(159., 32.));
        let zoom = Rect::from_min_size(pos2(a.right() - 240., a.bottom() - 47.), vec2(224., 32.));
        a.contains(p) && ![north, bar, zoom].iter().any(|r| r.expand(2.).contains(p))
    }
    fn new(width: u32, height: u32) -> Self {
        let w = width.max(1) as f32;
        let h = height.max(1) as f32;
        let scale = (w / 1100.).min(h / 720.).min(1.4);
        let area = Rect::from_min_max(pos2(LEFT, TOP), pos2(w / scale, h / scale - FOOT));
        Self { scale, area }
    }
}
pub struct Editor {
    map: Map,
    assets: Arc<AssetSet>,
    workers: usize,
    language: Labels,
    folder: PathBuf,
    source: Option<PathBuf>,
    layout: Layout,
    centre: Pos2,
    span: f32,
    tower_w: u32,
    levels: u32,
    style: u8,
    brush: usize,
    material: usize,
    radius: u32,
    strength: u16,
    rotation: u8,
    cursor: Option<Pos2>,
    last: Option<[u32; 2]>,
    pan: bool,
    draw: bool,
    ctrl: bool,
    selected: Option<usize>,
    buttons: Vec<(Rect, Action)>,
    canvas: Option<egui::TextureHandle>,
    refresh: bool,
    changed: bool,
    confirm: Option<Action>,
    status: &'static str,
    file_label: String,
    detail: &'static str,
    pub leave: bool,
}
fn load_file(file: &Path, assets: &AssetSet, workers: usize) -> Result<Map, String> {
    let f = fs::File::open(file).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() > LIMIT {
        return Err("map file exceeds editor budget".into());
    }
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(f, LIMIT + 1), &mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > LIMIT {
        return Err("map file too large".into());
    }
    Map::decode(&data, assets, workers)
}
fn revision(p: &Path) -> Option<u128> {
    p.file_name()?
        .to_str()?
        .strip_prefix("Map-")?
        .strip_suffix(".vmap")?
        .parse()
        .ok()
}
fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
impl Editor {
    /// Use the same validated models, dictionary and training map as the active session.
    pub fn open(
        o: &Options,
        size: [u32; 2],
        labels: &Labels,
        training: Option<&Path>,
        assets: Arc<AssetSet>,
    ) -> Result<Self, String> {
        let source = o.map.clone().or_else(|| training.map(Path::to_path_buf));
        let map = if let Some(file) = &source {
            load_file(file, &assets, o.workers).map_err(|e| format!("{}: {e}", file.display()))?
        } else {
            Map::fixture(&assets, o.workers)?
        };
        let folder = if let Some(dir) = &o.smoke {
            dir.join("maps")
        } else if let Some(path) = &o.saves {
            path.clone()
        } else {
            std::env::current_exe()
                .map_err(|e| e.to_string())?
                .with_file_name("user_maps")
        };
        let file_label = source.as_deref().map(file_label).unwrap_or_default();
        Ok(Self {
            map,
            assets,
            workers: o.workers,
            source,
            folder,
            language: labels.clone(),
            layout: Layout::new(size[0], size[1]),
            centre: pos2(4000., 4000.),
            span: 1250.,
            tower_w: 12,
            levels: 6,
            style: 0,
            brush: 0,
            material: 0,
            radius: 48,
            strength: 8,
            rotation: 0,
            cursor: None,
            last: None,
            pan: false,
            draw: false,
            ctrl: false,
            selected: None,
            buttons: Vec::with_capacity(40),
            canvas: None,
            refresh: true,
            changed: false,
            confirm: None,
            status: "ready",
            file_label,
            detail: "edit_error",
            leave: false,
        })
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        self.finish_stroke();
        let fit = self.span >= self.layout.fit();
        self.layout = Layout::new(w, h);
        if fit {
            self.span = self.layout.fit();
        }
        self.buttons.clear();
        self.refresh = true;
    }
    pub fn map(&self) -> &Map {
        &self.map
    }
    pub fn training_source(&self, training: Option<&Path>) -> bool {
        !self.changed && self.source.as_deref() == training
    }
    pub fn preview_error(&mut self) {
        self.suspend();
        self.status = "preview_error";
    }
    pub fn close_allowed(&mut self) -> bool {
        if !self.changed || self.confirm == Some(Action::Discard) {
            return true;
        }
        self.confirm = Some(Action::Discard);
        self.status = "discard";
        false
    }
    pub fn suspend(&mut self) {
        self.pan = false;
        self.draw = false;
        self.ctrl = false;
        self.cursor = None;
        self.last = None;
        self.leave = false;
        self.confirm = None;
    }
    fn units(&self) -> f32 {
        self.span / self.layout.area.height()
    }
    fn world(&self, p: Pos2) -> Pos2 {
        self.centre + (p - self.layout.area.center()) * self.units()
    }
    fn pos(&self, p: Pos2) -> Option<[u32; 2]> {
        if !self.layout.editable(p) {
            return None;
        }
        let v = self.world(p);
        let valid = 0.0..SIDE as f32;
        (valid.contains(&v.x) && valid.contains(&v.y)).then_some([v.x as u32, v.y as u32])
    }
    fn finish_stroke(&mut self) {
        self.draw = false;
        self.last = None;
    }
    fn pan_by(&mut self, delta: Vec2) {
        self.finish_stroke();
        self.centre = (self.centre + delta).clamp(Pos2::ZERO, pos2(SIDE as f32, SIDE as f32));
        self.refresh = true;
    }
    fn zoom(&mut self, p: Pos2, lines: f32) {
        let old = self.world(p);
        self.span = (self.span * 0.80_f32.powf(lines)).clamp(120., self.layout.fit() * 1.08);
        self.pan_by(old - self.world(p));
    }
    fn mark(&mut self) {
        self.changed = true;
        self.refresh = true;
        self.status = "edited";
        self.confirm = None;
    }
    fn error(&mut self, msg: String) {
        eprintln!("Map editor: {msg}");
        self.status = "error";
        self.finish_stroke();
    }
    fn stroke(&mut self, [x, z]: [u32; 2]) -> Result<(), String> {
        self.confirm = None;
        if self.brush >= 5 {
            self.detail = "site_error";
            if self.brush == 5 {
                let w = self.tower_w * 8;
                self.map.place_secured(
                    x.checked_sub(w / 2).ok_or("edge")?,
                    z.checked_sub(w / 2).ok_or("edge")?,
                    w,
                    self.levels,
                    self.style,
                )?;
            } else {
                self.detail = "model_error";
                let path = std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .with_file_name("tower.vxh");
                let f = fs::File::open(path).map_err(|e| e.to_string())?;
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut std::io::Read::take(f, 28000025), &mut bytes)
                    .map_err(|e| e.to_string())?;
                self.map.place_import(x, z, bytes)?;
            }
            self.mark();
            return Ok(());
        }
        if self.brush == 4 {
            if let Some(i) = self.map.building_at(x, z) {
                self.selected = Some(i);
                self.rotation = self.map.buildings()[i].rotation;
                self.status = "selected";
                return Ok(());
            }
            self.detail = "site_error";
            self.selected = Some(self.map.place(x, z, self.rotation)?);
            self.mark();
            return Ok(());
        }
        let tool = match self.brush {
            0 => Tool::Raise,
            1 => Tool::Lower,
            2 => Tool::Smooth,
            _ => Tool::Paint(SWATCHES[self.material].0),
        };
        self.detail = "edit_error";
        let n = self.map.apply(Brush {
            x,
            z,
            tool,
            radius: self.radius,
            strength: self.strength,
        })?;
        if n > 0 {
            self.mark();
        } else {
            self.status = "unchanged";
        }
        Ok(())
    }
    fn drag(&mut self, point: [u32; 2]) -> Result<(), String> {
        if let Some([x, z]) = self.last {
            let start = vec2(x as f32, z as f32);
            let d = vec2(point[0] as f32, point[1] as f32) - start;
            let spacing = (self.radius as f32 * 0.45).max(1.);
            if d.length() < spacing {
                return Ok(());
            }
            let n = (d.length() / spacing).ceil().min(128.) as u32;
            for i in 1..=n {
                let v = start + d * (i as f32 / n as f32);
                self.stroke([v.x.round() as u32, v.y.round() as u32])?;
            }
        } else {
            self.stroke(point)?;
        }
        self.last = Some(point);
        Ok(())
    }
    // Every save is a fresh version. An unfinished write cannot become the latest map.
    fn save(&mut self) -> Result<(), String> {
        let bytes = self.map.encode()?;
        if bytes.len() as u64 > LIMIT {
            return Err("encoded map exceeds editor budget".into());
        }
        fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let dest = self.folder.join(format!("Map-{stamp}.vmap"));
        let temp = dest.with_extension("part");
        let mut file = fs::File::create_new(&temp).map_err(|e| e.to_string())?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())?;
        drop(file);
        if dest.exists() {
            return Err("map file already exists".into());
        }
        fs::rename(&temp, &dest).map_err(|e| e.to_string())?;
        self.file_label = file_label(&dest);
        self.source = Some(dest);
        self.changed = false;
        self.status = "saved";
        Ok(())
    }
    fn latest(&self) -> Result<PathBuf, String> {
        if self.folder.is_dir() {
            let mut last = None;
            for entry in fs::read_dir(&self.folder).map_err(|e| e.to_string())? {
                let e = entry.map_err(|e| e.to_string())?;
                let f = e.path();
                if let Some(stamp) = revision(&f)
                    && e.file_type().is_ok_and(|kind| kind.is_file())
                {
                    last = last.max(Some((stamp, f)));
                }
            }
            if let Some((_, p)) = last {
                return Ok(p);
            }
        }
        self.source.clone().ok_or_else(|| "no saved map".to_owned())
    }
    fn act(&mut self, action: Action) -> Result<(), String> {
        self.finish_stroke();
        if matches!(action, Action::New | Action::Load)
            && self.changed
            && self.confirm != Some(action)
        {
            self.confirm = Some(action);
            self.status = "confirm";
            return Ok(());
        }
        self.confirm = None;
        match action {
            Action::Mode(m) => {
                self.brush = m;
                self.selected = None;
                self.status = "ready";
            }
            Action::Material(i) => {
                self.material = i;
                self.brush = 3;
                self.selected = None;
            }
            Action::Style => {
                self.brush = 5;
                self.selected = None;
                self.style = (self.style + 1) % 5;
                (self.tower_w, self.levels) =
                    [(12, 6), (12, 1), (14, 2), (16, 1), (18, 2)][usize::from(self.style)];
            }
            Action::Rotate => {
                if self.brush == 4
                    && let Some(i) = self.selected
                {
                    self.detail = "site_error";
                    self.map.rotate(i)?;
                    self.mark();
                }
                self.rotation = (self.rotation + 1) % 4;
            }
            Action::Radius(d) if self.brush >= 5 => {
                self.tower_w = (self.tower_w as i32 + d.signum())
                    .clamp(if self.style == 0 { 8 } else { 12 }, 20)
                    as u32
            }
            Action::Strength(d) if self.brush >= 5 => {
                self.levels = (self.levels as i32 + d).clamp(1, 128) as u32
            }
            Action::Radius(d) => self.radius = (self.radius as i32 + d).clamp(1, 512) as u32,
            Action::Strength(d) => {
                self.strength = (i32::from(self.strength) + d).clamp(1, 512) as u16
            }
            Action::Undo | Action::Redo => {
                let done = if action == Action::Undo {
                    self.map.undo()
                } else {
                    self.map.redo()
                };
                if done {
                    self.mark();
                    self.selected = None;
                } else {
                    self.status = "unchanged";
                }
            }
            Action::Save => {
                self.detail = "save_error";
                self.save()?;
            }
            Action::Load | Action::New => {
                if action == Action::Load {
                    self.detail = "load_error";
                    let path = self.latest()?;
                    let next = load_file(&path, &self.assets, self.workers)?;
                    self.map = next;
                    self.file_label = file_label(&path);
                    self.source = Some(path);
                    self.status = "loaded";
                } else {
                    self.detail = "new_error";
                    self.map = Map::new(&self.assets, self.workers)?;
                    self.file_label.clear();
                    self.status = "ready";
                }
                self.changed = false;
                self.selected = None;
                self.refresh = true;
            }
            Action::Home | Action::All => {
                self.centre = pos2(4000., 4000.);
                self.span = if action == Action::All {
                    self.layout.fit()
                } else {
                    1250.
                };
                self.refresh = true;
            }
            Action::Zoom(n) => self.zoom(self.layout.area.center(), n as f32),
            Action::Exit => self.leave = true,
            Action::Discard => {}
        }
        Ok(())
    }
    pub fn input(&mut self, e: &WindowEvent) {
        if let Err(err) = self.event(e) {
            self.error(err);
        }
    }
    fn event(&mut self, e: &WindowEvent) -> Result<(), String> {
        use Action::*;
        match e {
            WindowEvent::ModifiersChanged(m) => self.ctrl = m.state().control_key(),
            WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => self.suspend(),
            WindowEvent::CursorMoved { position, .. } => {
                let p = pos2(
                    position.x as f32 / self.layout.scale,
                    position.y as f32 / self.layout.scale,
                );
                let last = self.cursor.replace(p);
                if self.pan
                    && let Some(q) = last
                {
                    self.pan_by((q - p) * self.units());
                } else if self.draw && self.brush < 4 {
                    if let Some(point) = self.pos(p) {
                        self.drag(point)?;
                    } else {
                        self.last = None;
                    }
                }
            }
            WindowEvent::MouseInput { button, state, .. } => {
                let down = state.is_pressed();
                if *button == MouseButton::Middle {
                    self.finish_stroke();
                    self.pan = down && self.cursor.is_some_and(|p| self.layout.editable(p));
                } else if *button == MouseButton::Left {
                    self.last = None;
                    self.draw = false;
                    if down && let Some(p) = self.cursor {
                        if let Some((_, a)) = self.buttons.iter().rev().find(|(r, _)| r.contains(p))
                        {
                            self.act(*a)?;
                        } else if let Some(point) = self.pos(p) {
                            self.draw = true;
                            self.drag(point)?;
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(p) = self.cursor
                    && self.layout.editable(p)
                {
                    self.zoom(
                        p,
                        match delta {
                            MouseScrollDelta::LineDelta(_, dy) => *dy,
                            MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.,
                        },
                    );
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(k) = event.physical_key {
                    let action = match k {
                        Key::KeyS if self.ctrl && !event.repeat => Save,
                        Key::KeyL if self.ctrl && !event.repeat => Load,
                        Key::KeyZ if self.ctrl => Undo,
                        Key::KeyY if self.ctrl => Redo,
                        _ if self.ctrl => return Ok(()),
                        Key::Digit1 => Mode(0),
                        Key::Digit2 => Mode(1),
                        Key::Digit3 => Mode(2),
                        Key::Digit4 => Mode(3),
                        Key::Digit5 => Mode(4),
                        Key::Digit6 => Mode(5),
                        Key::Digit7 => Mode(6),
                        Key::Digit8 if !event.repeat => Style,
                        Key::KeyR if !event.repeat => Rotate,
                        Key::BracketLeft => Radius(-4),
                        Key::BracketRight => Radius(4),
                        Key::Minus => Strength(-1),
                        Key::Equal => Strength(1),
                        Key::Home => Home,
                        Key::End => All,
                        _ => {
                            let dir = match k {
                                Key::KeyA | Key::ArrowLeft => vec2(-1., 0.),
                                Key::KeyD | Key::ArrowRight => vec2(1., 0.),
                                Key::KeyW | Key::ArrowUp => vec2(0., -1.),
                                Key::KeyS | Key::ArrowDown => vec2(0., 1.),
                                _ => return Ok(()),
                            };
                            self.pan_by(dir * self.span * 0.045);
                            return Ok(());
                        }
                    };
                    self.act(action)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub fn overview(&mut self) -> Result<(), String> {
        self.cursor = None;
        self.act(Action::All)
    }
    /// Run the same actions that the editor buttons dispatch. Write only into
    /// a brand new smoke directory. Compare the document after reloading.
    pub fn smoke(&mut self) -> Result<String, String> {
        let p = [4300, 4300];
        let original = self.map.column(p[0], p[1]);
        for i in [0, 1, 2, 3] {
            self.act(Action::Mode(i))?;
            if i == 3 {
                self.act(Action::Material(2))?;
            }
            self.stroke(p)?;
            if i == 0 && self.map.column(p[0], p[1]).height <= original.height {
                return Err("raise".into());
            }
        }
        if self.map.column(p[0], p[1]).material != map::SAND {
            return Err("paint".into());
        }
        self.act(Action::Mode(5))?;
        self.stroke([4350, 4350])?;
        self.act(Action::Undo)?;
        self.act(Action::Redo)?;
        if self.map.floor_towers().count() != 1 {
            return Err("tower undo/redo".into());
        }
        self.act(Action::Undo)?;
        for style in 1..=4 {
            self.act(Action::Style)?;
            self.stroke([4320, 4320])?;
            if self.style != style || self.map.floor_towers().count() != 1 {
                return Err("estate brush".into());
            }
            self.act(Action::Undo)?;
        }
        self.act(Action::Style)?;
        self.act(Action::Mode(4))?;
        self.stroke(p)?;
        let n = self.selected.ok_or("no placed building")?;
        self.act(Action::Rotate)?;
        self.act(Action::Undo)?;
        self.act(Action::Redo)?;
        self.act(Action::Save)?;
        let expected = self.map.encode()?;
        self.act(Action::Load)?;
        if self.map.encode()? != expected
            || self.map.buildings().get(n).is_none_or(|b| b.rotation != 1)
            || self.map.voxel(0, 0, 0) != map::BEDROCK
        {
            return Err("map roundtrip mismatch".into());
        }
        self.act(Action::Mode(0))?;
        self.cursor = Some(self.layout.area.center() + vec2(124., 80.));
        Ok(format!(
            "side={SIDE}\nchunks={}\nbuildings={}\nbytes={}\nrotation=1\nroundtrip=true\n",
            self.map.chunk_count(),
            self.map.buildings().len(),
            expected.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_fits_small_and_large_windows() {
        for [x, y] in [[640, 360], [1024, 768], [1280, 720], [1920, 1080]] {
            let l = Layout::new(x, y);
            assert!(l.area.width() >= 845. && l.area.height() >= 621.);
            assert!((l.area.right() * l.scale - x as f32).abs() < 0.1);
        }
    }
    #[test]
    fn overlay_controls_cannot_paint_and_portrait_can_fit_world() {
        for [w, h] in [[1280, 720], [900, 1200]] {
            let l = Layout::new(w, h);
            let a = l.area;
            assert!(l.editable(a.center()));
            assert!(!l.editable(a.right_bottom() - vec2(30., 22.)));
            assert!(!l.editable(a.left_bottom() + vec2(50., -34.)));
            assert!(!l.editable(a.right_top() + vec2(-36., 27.)));
            assert!(l.fit().min(l.fit() * a.width() / a.height()) >= SIDE as f32);
        }
    }
    #[test]
    fn save_order_uses_numeric_time_and_ignores_foreign_files() {
        let latest = [
            "Map-9.vmap",
            "Map-117.vmap",
            "Map-123.part",
            "Map-training.vmap",
        ]
        .into_iter()
        .filter_map(|p| revision(Path::new(p)))
        .max();
        assert_eq!(latest, Some(117));
    }
    #[test]
    fn both_languages_cover_editor_materials() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let layers = voxel_shared::assets::Layers::new(&root, &[]).unwrap();
        for zh in [true, false] {
            let language = Labels::load(&layers, zh).unwrap();
            for (_, key) in SWATCHES {
                assert_ne!(language.editor(key), key);
            }
        }
    }
}
