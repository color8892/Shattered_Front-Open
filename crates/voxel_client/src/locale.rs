//! External UI catalogs. Parse once at startup, share immutable values across both views.
use std::{collections::BTreeMap, fs::File, io::Read, path::Path, sync::Arc};
use voxel_shared::assets::Layers;

// Schema only. Display text must always come from the selected locale, including in release builds.
const HUD: &str = "title eyebrow scene moving stopped pan rotate zoom wheel follow unfollow drive
building reset stats cpu chunks uploaded tick fps_unit ms_unit key_move key_orbit
key_track key_space key_house key_restore key_panel work render acquire record
prepare gpu march compose copy pending missing idle profile resources present mode
textures mib brick brick_vram disabled samples future overlays delayed key_edit edit
key_turret turret key_center center compact key_world world range world_id world_name
limited failed key_end overview fps_pending
M00 M01 M02 M03 M04 M05 M06 M07 M08 M09 M10 M11 M12 M13 M14 M15
M16 M17 M18 M19 M20 M21 M22 M23 M24 M25 M26 M27 M28 M29 M50 M51
M52 M53 M54 M55 M56 M57a M57b M57c M57d M57e M57f M58 M59 M60a M60b
M60c probe probe_off probe_key probe_miss probe_ground probe_workshop
probe_hull probe_turret probe_hardness probe_cell probe_reserved
probe_index probe_fuel
blast_key blast blast_off blast_mode blast_switch blast_aim blast_full
blast_hits blast_removed blast_rim blast_light blast_mid blast_heavy
blast_busy mark_aim mark_rifle mark_mg mark_live
battle_mode battle_ours battle_theirs battle_select battle_again battle_squad
battle_soldier battle_armor battle_group battle_ready battle_engaged
battle_reloading battle_move battle_arrived battle_blocked battle_engine
battle_crew battle_both battle_ammo battle_right battle_orders battle_ground_key
battle_ground battle_stop_key battle_stop battle_shots battle_hits
battle_cuts
squad_drag squad_watch squad_retreat_key squad_retreat squad_warning squad_none squad_withdrawing squad_cover squad_facing squad_scan
fire_free fire_reply fire_hold fire_pinned sight_hint sight_exposed sight_shadow sight_camouflage sight_motion sight_fire sight_cover sight_dust objective_won objective_lost objective_draw objective_restart objective_contested objective_rate battle_begin
map_title map_actions add_rifle add_at add_scout refill merge merged grenade edge post_ammo post_aid post_fix truck transport apc apc_stop apc_ride foot_ammo ammo_ok ammo_save ammo_find ammo_out blade_key digging bring_engineer forward_refill rear_refill engineer medic route_auto route_manual stock loaded lost_transport evacuating treating available_car send construct materials_hint reserve_now reserve_later reserve_people reserve_rifle reserve_tank reserve_help reserve_sent reserve_full reserve_cash reserve_blocked reserve_ended track_left track_right track_both identified resume pause deploy inspect_contact paused visibility role_rifle role_at role_scout role_keys med_key med_walking med_stable med_treatment med_bleed med_helping med_hand med_leg med_seconds med_request role_held tank_gun tank_loader tank_fuel tank_still tank_turn tank_move tank_no_fire tank_fire tank_slow tank_rounds tank_oil tank_dry tank_empty tank_burn tank_escaped tank_wreck jump abandon floor_order floor_limit evac_auto evac_manual limit_on limit_off mode_limit mode_free limit_rule ai_easy ai_normal ai_hard volume";
const EDITOR: &str =
    "title region new load save exit tools raise lower smooth paint building radius
strength materials grass dirt sand gravel rock asphalt snow rotation rotate saved
loaded ready edited confirm discard error selected unchanged undo redo centre all
height sites tiles help helpb north level units length angle map preview_error plus
minus axis_x axis_z edit_error site_error load_error save_error new_error";
const MAX_BYTES: u64 = 512 * 1024;
const MAX_CHARS: usize = 1024;

#[derive(Default)]
struct Catalog {
    hud: BTreeMap<String, String>,
    editor: BTreeMap<String, String>,
}

impl Catalog {
    fn parse(src: &str, base: bool) -> Result<Self, String> {
        let mut parsed = Self::default();
        for (index, raw) in src.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let n = index + 1;
            let (name, value) = line
                .split_once('=')
                .ok_or_else(|| format!("line {n}: expected key=value"))?;
            let (name, value) = (name.trim(), value.trim());
            let (group, key) = name
                .split_once('.')
                .ok_or_else(|| format!("line {n}: missing section for {name:?}"))?;
            let (schema, table) = match group {
                "hud" => (HUD, &mut parsed.hud),
                "editor" => (EDITOR, &mut parsed.editor),
                _ => return Err(format!("line {n}: unknown section {group:?}")),
            };
            if !schema.split_ascii_whitespace().any(|k| k == key) {
                return Err(format!("line {n}: unknown key {name:?}"));
            }
            if value.chars().nth(MAX_CHARS).is_some() {
                return Err(format!("line {n}: {name} exceeds {MAX_CHARS} characters"));
            }
            if value.is_empty() || value.chars().any(char::is_control) {
                return Err(format!("line {n}: invalid text for {name}"));
            }
            if table.insert(key.to_owned(), value.to_owned()).is_some() {
                return Err(format!("line {n}: duplicate key {name}"));
            }
        }
        if base {
            for (section, schema, table) in [
                ("hud", HUD, &parsed.hud),
                ("editor", EDITOR, &parsed.editor),
            ] {
                if let Some(key) = schema
                    .split_ascii_whitespace()
                    .find(|&k| !table.contains_key(k))
                {
                    return Err(format!("missing required key {section}.{key}"));
                }
            }
        }
        Ok(parsed)
    }
    fn read(path: &Path, base: bool) -> Result<Self, String> {
        let mut src = String::new();
        File::open(path)
            .and_then(|file| file.take(MAX_BYTES + 1).read_to_string(&mut src))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if src.len() as u64 > MAX_BYTES {
            return Err(format!(
                "{}: catalog exceeds {MAX_BYTES} bytes",
                path.display()
            ));
        }
        Self::parse(&src, base).map_err(|e| format!("{}: {e}", path.display()))
    }
    fn apply(&mut self, patch: Self) {
        self.hud.extend(patch.hud);
        self.editor.extend(patch.editor);
    }
}

/// Localized labels shared between the main viewport and the editor.
#[derive(Clone)]
pub struct Labels {
    id: &'static str,
    words: Arc<Catalog>,
}
impl Labels {
    /// Require a complete core catalog, then merge enabled mods in their declared order.
    pub fn load(layers: &Layers, zh: bool) -> Result<Self, String> {
        let id = if zh { "zh-TW" } else { "en-US" };
        let filename = format!("locale/{id}.txt");
        let base = layers
            .base_file(&filename)?
            .ok_or_else(|| format!("missing base/{filename}"))?;
        let files = layers.files(&filename)?;
        let mut paths = files.iter();
        if paths.next() != Some(&base) {
            return Err(format!("inconsistent base/{filename}"));
        }
        let mut words = Catalog::read(&base, true)?;
        for path in paths {
            words.apply(Catalog::read(path, false)?);
        }
        Ok(Self {
            id,
            words: Arc::new(words),
        })
    }
    /// Identifier of the selected external catalog after font selection.
    pub fn locale_id(&self) -> &'static str {
        self.id
    }
    /// Resolve an unprefixed HUD key without allocations.
    pub fn text(&self, key: &'static str) -> &str {
        self.words.hud.get(key).map_or(key, String::as_str)
    }
    /// Material identifiers in the table are also keys in the selected locale.
    pub fn material<'a>(&'a self, code: &'a str) -> &'a str {
        self.words.hud.get(code).map_or(code, String::as_str)
    }
    /// Resolve an unprefixed map editor key without allocations.
    pub fn editor(&self, key: &'static str) -> &str {
        self.words.editor.get(key).map_or(key, String::as_str)
    }
}

/// Preserve single-line control bounds even for translated labels and user file names.
/// Accommodate at least 30% growth before applying ellipsis to unusually long labels.
pub fn fit_text(
    p: &egui::Painter,
    pos: egui::Pos2,
    anchor: egui::Align2,
    text: &str,
    mut font: egui::FontId,
    ink: egui::Color32,
    width: f32,
) -> f32 {
    let width = width.max(1.);
    let mut galley = p.layout_no_wrap(text.to_owned(), font.clone(), ink);
    if galley.size().x > width {
        font.size *= (0.98 * width / galley.size().x).max(0.72);
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        galley = p.layout_job(job);
    }
    let rect = anchor.anchor_size(pos, galley.size());
    p.galley(rect.min, galley, ink);
    rect.width()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_catalogs_have_all_declared_keys_and_identical_sets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let layers = Layers::new(&root, &[]).unwrap();
        let zh = Labels::load(&layers, true).unwrap();
        let en = Labels::load(&layers, false).unwrap();
        assert_eq!((zh.locale_id(), en.locale_id()), ("zh-TW", "en-US"));
        assert!(zh.words.hud.keys().eq(en.words.hud.keys()));
        assert!(zh.words.editor.keys().eq(en.words.editor.keys()));
        assert_ne!(zh.text("title"), en.text("title"));
        assert_ne!(zh.text("title"), zh.editor("title"));
        assert!(Arc::ptr_eq(&en.words, &en.clone().words));
    }
    #[test]
    fn partial_patches_override_only_their_own_keys_in_order() {
        let mut table = Catalog::parse(
            "\u{feff}# demo\r\nhud.title=A\r\neditor.title=Map A\r\n",
            false,
        )
        .unwrap();
        for src in ["hud.title = B\neditor.new = a=b", "hud.title=C # 3"] {
            table.apply(Catalog::parse(src, false).unwrap());
        }
        assert_eq!(table.hud["title"], "C # 3");
        assert_eq!(table.editor["title"], "Map A");
        assert_eq!(table.editor["new"], "a=b");
    }
    #[test]
    fn reject_missing_core_and_invalid_override_lines() {
        assert!(Catalog::parse("hud.scene=ok", true).is_err_and(|e| e.contains("hud.title")));
        let long = format!("hud.title={}", "x".repeat(MAX_CHARS));
        assert!(Catalog::parse(&long, false).is_ok());
        assert!(Catalog::parse(&(long + "x"), false).is_err());
        for bad in [
            "hud.title=  ",
            "hud.title=first\nhud.title=second",
            "hud.bad=typo",
            "scene=test",
            "editor.save",
            "other.title=x",
            "editor.title=x\0y",
        ] {
            assert!(Catalog::parse(bad, false).is_err(), "{bad:?}");
        }
    }
}
