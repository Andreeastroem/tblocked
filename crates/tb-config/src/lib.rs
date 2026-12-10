//! `~/.config/tblocked/config.toml` (ARCHITECTURE §12, FEATURES §7): schema with defaults
//! for everything, theme presets and derivation, a writer that keeps the user's comments
//! (`toml_edit`), and a file watcher for hot reload.
//!
//! Reading never fails on unknown keys (they are reported as warnings); a value of the
//! wrong type is an error with its TOML path, and the caller keeps the previous config.

pub mod theme;
mod watch;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use theme::{Color, PRESETS, ThemeConfig, Tokens, preset};
pub use watch::Watcher;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub limits: LimitsConfig,
    pub theme: ThemeConfig,
    /// Key → action overrides, e.g. `"cmd+shift+t" = "new_tab"`, or `"none"` to unbind.
    pub keys: BTreeMap<String, String>,
    /// Layout templates (Phase 4); kept so a round trip doesn't lose them.
    pub layouts: BTreeMap<String, toml::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            general: General::default(),
            limits: LimitsConfig::default(),
            theme: preset("glass night").unwrap(),
            keys: BTreeMap::new(),
            layouts: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    /// "Open in editor" (FEATURES §3).
    pub editor: String,
    /// Monospace font size in points.
    pub font_size: f32,
    /// `left | right | both | none` (FEATURES §5).
    pub option_as_meta: String,
    /// Frame cap while output streams (ARCHITECTURE §9.4).
    pub max_fps: u32,
    /// Bring back tabs, splits and cwds at launch (FEATURES §13 Q4).
    pub restore_session: bool,
    /// Layout to open when there is no session (Phase 4).
    pub startup_layout: String,
    /// Show the rail on the right edge (FEATURES §13 Q6).
    pub rail: bool,
}

impl Default for General {
    fn default() -> Self {
        General {
            editor: "vim".into(),
            font_size: 13.0,
            option_as_meta: "left".into(),
            max_fps: 60,
            restore_session: true,
            startup_layout: String::new(),
            rail: true,
        }
    }
}

/// FEATURES §13 Q5.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitsConfig {
    /// Frozen output kept per pane, in MB.
    pub scrollback_pane_mb: f64,
    /// Across all panes, in MB.
    pub scrollback_total_mb: f64,
    /// Auto-fold outputs longer than this (Phase 3).
    pub fold_threshold: u32,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        LimitsConfig { scrollback_pane_mb: 16.0, scrollback_total_mb: 64.0, fold_threshold: 300 }
    }
}

/// A config file that failed to parse.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfigError {
    pub message: String,
}

impl ConfigError {
    /// TOML errors span several lines (location, source excerpt, caret, reason): keep
    /// the location and the reason, for a one-line toast.
    fn from_toml(e: impl std::fmt::Display) -> ConfigError {
        let full = e.to_string();
        let lines: Vec<&str> = full.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let message = match (lines.first(), lines.last()) {
            (Some(a), Some(b)) if lines.len() > 1 => format!("{a}: {b}"),
            _ => full.trim().to_string(),
        };
        ConfigError { message }
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Where the config lives: `$XDG_CONFIG_HOME/tblocked/config.toml`, else
/// `~/.config/tblocked/config.toml` (FEATURES §7).
pub fn default_path() -> Option<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
        return Some(PathBuf::from(x).join("tblocked/config.toml"));
    }
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(".config/tblocked/config.toml"))
}

/// Known keys, for unknown-key warnings. `*` = any key below (maps).
const KNOWN: &[&str] = &[
    "general.editor",
    "general.font_size",
    "general.option_as_meta",
    "general.max_fps",
    "general.restore_session",
    "general.startup_layout",
    "general.rail",
    "limits.scrollback_pane_mb",
    "limits.scrollback_total_mb",
    "limits.fold_threshold",
    "theme.name",
    "theme.foreground",
    "theme.accent",
    "theme.accent_secondary",
    "theme.suggestion_opacity",
    "theme.chrome_text",
    "theme.dim_text",
    "theme.drawer_opacity",
    "theme.background.kind",
    "theme.background.colors",
    "theme.background.angle",
    "theme.background.opacity",
    "theme.pane.tint",
    "theme.pane.opacity",
    "theme.pane.blur",
    "theme.pane.border",
    "theme.pane.radius",
    "theme.pane.border_color",
    "theme.pane.active_border_color",
    "theme.pane.active_border_opacity",
    "theme.pane.active_radius",
    "keys.*",
    "layouts.*",
];

fn unknown_keys(table: &toml::Table, prefix: &str, out: &mut Vec<String>) {
    for (k, v) in table {
        let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        if KNOWN.contains(&path.as_str())
            || KNOWN.iter().any(|kn| kn.strip_suffix('*').is_some_and(|p| path.starts_with(p)))
        {
            continue;
        }
        match v {
            toml::Value::Table(t) if KNOWN.iter().any(|kn| kn.starts_with(&format!("{path}."))) => {
                unknown_keys(t, &path, out)
            }
            _ => out.push(path),
        }
    }
}

impl Config {
    /// Parse config text. Returns the config and warnings (unknown keys).
    pub fn parse(text: &str) -> Result<(Config, Vec<String>), ConfigError> {
        let table: toml::Table = toml::from_str(text).map_err(ConfigError::from_toml)?;
        let mut unknown = Vec::new();
        unknown_keys(&table, "", &mut unknown);
        let config: Config = toml::from_str(text).map_err(ConfigError::from_toml)?;
        let mut warnings: Vec<String> = unknown.into_iter().map(|k| format!("unknown key `{k}` (ignored)")).collect();
        warnings.extend(config.validate());
        Ok((config.clamped(), warnings))
    }

    /// Load from `path`; a missing file is the default config.
    pub fn load(path: &Path) -> Result<(Config, Vec<String>), ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((Config::default(), Vec::new())),
            Err(e) => Err(ConfigError { message: format!("{}: {e}", path.display()) }),
        }
    }

    fn validate(&self) -> Vec<String> {
        let mut w = Vec::new();
        if !matches!(self.general.option_as_meta.as_str(), "left" | "right" | "both" | "none") {
            w.push(format!(
                "general.option_as_meta = \"{}\": expected left | right | both | none",
                self.general.option_as_meta
            ));
        }
        w
    }

    /// Keep numbers in sane ranges instead of failing.
    fn clamped(mut self) -> Config {
        let g = &mut self.general;
        g.font_size = g.font_size.clamp(6.0, 48.0);
        g.max_fps = g.max_fps.clamp(10, 240);
        let l = &mut self.limits;
        l.scrollback_pane_mb = l.scrollback_pane_mb.clamp(0.5, 4096.0);
        l.scrollback_total_mb = l.scrollback_total_mb.clamp(l.scrollback_pane_mb, 65536.0);
        self.theme = self.theme.clamped();
        self
    }

    pub fn pane_scrollback_bytes(&self) -> usize {
        (self.limits.scrollback_pane_mb * 1024.0 * 1024.0) as usize
    }

    pub fn total_scrollback_bytes(&self) -> usize {
        (self.limits.scrollback_total_mb * 1024.0 * 1024.0) as usize
    }
}

/// Replace the `[theme]` section of the file at `path` with `theme`, keeping everything
/// else (comments, order, other sections) as the user wrote it. Atomic (temp + rename).
pub fn write_theme(path: &Path, theme: &ThemeConfig) -> io::Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let out = with_theme(&text, theme).map_err(io::Error::other)?;
    write_atomic(path, out.as_bytes())
}

/// `text` with `[layouts.<name>]` set to `table` (a TOML table: split tree plus desc, cwd,
/// open_in, key). The rest of the file, comments included, is untouched.
pub fn with_layout(text: &str, name: &str, table: &toml::Table) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Table};
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    let body = toml::to_string(table).map_err(|e| e.to_string())?;
    let parsed: DocumentMut = body.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    let root = doc.as_table_mut();
    if !root.get("layouts").is_some_and(|i| i.is_table()) {
        let mut t = Table::new();
        t.set_implicit(true);
        root.insert("layouts", Item::Table(t));
    }
    let layouts = root["layouts"].as_table_mut().unwrap();
    layouts.insert(name, Item::Table(parsed.as_table().clone()));
    Ok(doc.to_string())
}

/// `text` without `[layouts.<name>]`; `general.startup_layout` is cleared if it named it.
pub fn without_layout(text: &str, name: &str) -> Result<String, String> {
    use toml_edit::DocumentMut;
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    if let Some(l) = doc.get_mut("layouts").and_then(|i| i.as_table_mut()) {
        l.remove(name);
    }
    let startup_is_it = doc.get("general").and_then(|g| g.get("startup_layout")).and_then(|v| v.as_str()) == Some(name);
    if startup_is_it {
        doc["general"]["startup_layout"] = toml_edit::value("");
    }
    Ok(doc.to_string())
}

/// `text` with `general.startup_layout` set (`""` = a single terminal).
pub fn with_startup_layout(text: &str, name: &str) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Table};
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    let root = doc.as_table_mut();
    if !root.get("general").is_some_and(|i| i.is_table()) {
        root.insert("general", Item::Table(Table::new()));
    }
    root["general"]["startup_layout"] = toml_edit::value(name);
    Ok(doc.to_string())
}

/// `text` with `general.font_size` set (the rest, comments included, untouched).
pub fn with_font_size(text: &str, pt: f32) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Table};
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    let root = doc.as_table_mut();
    if !root.get("general").is_some_and(|i| i.is_table()) {
        root.insert("general", Item::Table(Table::new()));
    }
    let g = root["general"].as_table_mut().unwrap();
    let v: toml_edit::Value = (((pt as f64) * 10.0).round() / 10.0).into();
    match g.get_mut("font_size").and_then(|i| i.as_value_mut()) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = v;
            *old.decor_mut() = decor;
        }
        None => {
            g.insert("font_size", Item::Value(v));
        }
    }
    Ok(doc.to_string())
}

/// `text` with its `[theme]` values set to `theme` (comments on existing keys survive).
pub fn with_theme(text: &str, theme: &ThemeConfig) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Table};
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    let t = theme;
    let root = doc.as_table_mut();
    if !root.get("theme").is_some_and(|i| i.is_table()) {
        root.insert("theme", Item::Table(Table::new()));
    }
    let th = root["theme"].as_table_mut().unwrap();
    let set = |tab: &mut Table, k: &str, v: toml_edit::Value| match tab.get_mut(k).and_then(|i| i.as_value_mut()) {
        Some(old) => {
            // Keep the comment that follows the value.
            let decor = old.decor().clone();
            *old = v;
            *old.decor_mut() = decor;
        }
        None => {
            tab.insert(k, Item::Value(v));
        }
    };
    let round = |x: f32| ((x as f64) * 100.0).round() / 100.0;
    set(th, "name", t.name.clone().into());
    set(th, "foreground", t.foreground.to_string().into());
    set(th, "accent", t.accent.to_string().into());
    set(th, "accent_secondary", t.accent_secondary.to_string().into());
    set(th, "suggestion_opacity", round(t.suggestion_opacity).into());
    set(th, "chrome_text", round(t.chrome_text).into());
    set(th, "dim_text", round(t.dim_text).into());
    set(th, "drawer_opacity", round(t.drawer_opacity).into());
    for sub in ["background", "pane"] {
        if !th.get(sub).is_some_and(|i| i.is_table()) {
            let mut tab = Table::new();
            tab.set_implicit(false);
            th.insert(sub, Item::Table(tab));
        }
    }
    let bg = th["background"].as_table_mut().unwrap();
    set(bg, "kind", t.background.kind.as_str().into());
    let mut colors = toml_edit::Array::new();
    for c in &t.background.colors {
        colors.push(c.to_string());
    }
    set(bg, "colors", colors.into());
    set(bg, "angle", (t.background.angle.round() as i64).into());
    set(bg, "opacity", round(t.background.opacity).into());
    let pane = th["pane"].as_table_mut().unwrap();
    set(pane, "tint", t.pane.tint.to_string().into());
    set(pane, "opacity", round(t.pane.opacity).into());
    set(pane, "blur", (t.pane.blur.round() as i64).into());
    set(pane, "border", round(t.pane.border).into());
    set(pane, "radius", (t.pane.radius.round() as i64).into());
    // Unset colours and radius follow the ink, accent and `radius`: leave them out then.
    match t.pane.border_color {
        Some(c) => set(pane, "border_color", c.to_string().into()),
        None => drop(pane.remove("border_color")),
    }
    match t.pane.active_border_color {
        Some(c) => set(pane, "active_border_color", c.to_string().into()),
        None => drop(pane.remove("active_border_color")),
    }
    set(pane, "active_border_opacity", round(t.pane.active_border_opacity).into());
    match t.pane.active_radius {
        Some(r) => set(pane, "active_radius", (r.round() as i64).into()),
        None => drop(pane.remove("active_radius")),
    }
    Ok(doc.to_string())
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("toml.tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_is_the_default() {
        let (c, w) = Config::parse("").unwrap();
        assert_eq!(c, Config::default());
        assert!(w.is_empty());
        assert_eq!(c.theme.name, "glass night");
        assert_eq!(c.pane_scrollback_bytes(), 16 << 20);
    }

    #[test]
    fn spec_example_parses_and_unknown_keys_warn() {
        let text = r##"
[general]
editor = "nvim"
colour = "x"

[theme]
name = "glass night"
foreground = "#d7dae0"
accent = "#7aa2f7"
accent_secondary = "#bb9af7"
suggestion_opacity = 0.45
dim_text = 0.7           # secondary text: labels, metadata, table headers (0.3–1)
chrome_text = 0.8        # rail labels and pane-header buttons (0.3–1)
drawer_opacity = 0.72    # theme drawer: lower lets the panes show through (0.4–1)

[theme.background]
kind = "mesh"            # solid | linear | mesh
colors = ["#0b0d14", "#1e2a4a", "#3b1f4a"]
angle = 135

[theme.pane]
tint = "#141824"
opacity = 0.55
blur = 18
border = 0.10
radius = 10

[keys]
"cmd+shift+t" = "new_tab"
"##;
        let (c, w) = Config::parse(text).unwrap();
        assert_eq!(c.general.editor, "nvim");
        assert_eq!(c.theme, preset("glass night").unwrap());
        assert_eq!(c.keys.get("cmd+shift+t").map(String::as_str), Some("new_tab"));
        assert_eq!(w, ["unknown key `general.colour` (ignored)"]);
    }

    #[test]
    fn wrong_type_is_an_error_with_its_path() {
        let e = Config::parse("[theme.pane]\nopacity = \"high\"\n").unwrap_err();
        assert!(e.message.starts_with("TOML parse error at line 2"), "{}", e.message);
        assert!(e.message.contains("expected f32") && !e.message.contains('\n'), "{}", e.message);
        let e = Config::parse("[theme]\naccent = \"blue\"\n").unwrap_err();
        assert!(e.message.contains("#rrggbb"), "{}", e.message);
    }

    #[test]
    fn theme_writer_keeps_comments_and_other_sections() {
        let text = "# my config\n[general]\neditor = \"vim\" # keep me\n\n[theme]\nname = \"x\" # theme comment\n";
        let aurora = preset("aurora").unwrap();
        let out = with_theme(text, &aurora).unwrap();
        assert!(out.starts_with("# my config\n[general]\neditor = \"vim\" # keep me"), "{out}");
        assert!(out.contains("name = \"aurora\" # theme comment"), "{out}");
        let (c, w) = Config::parse(&out).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.theme, aurora);
        // Writing into an empty file works too.
        let (c, _) = Config::parse(&with_theme("", &aurora).unwrap()).unwrap();
        assert_eq!(c.theme, aurora);
    }

    #[test]
    fn pane_border_keys_parse_and_round_trip() {
        let text = r##"
[theme.pane]
tint = "#141824"
opacity = 0.55
blur = 18
border = 0.10
radius = 10
border_color = "#336699"
active_border_color = "#ff8800"
active_border_opacity = 0.9
active_radius = 4
"##;
        let (c, w) = Config::parse(text).unwrap();
        assert!(w.is_empty(), "{w:?}");
        let p = &c.theme.pane;
        assert_eq!(p.border_color, Color::parse("#336699"));
        assert_eq!(p.active_border_color, Color::parse("#ff8800"));
        assert_eq!(p.active_border_opacity, 0.9);
        assert_eq!(p.active_radius, Some(4.0));
        let out = with_theme("", &c.theme).unwrap();
        assert_eq!(Config::parse(&out).unwrap().0.theme, c.theme);
        // Going back to a preset removes the keys that would override it.
        let (back, _) = Config::parse(&with_theme(&out, &preset("aurora").unwrap()).unwrap()).unwrap();
        assert_eq!(back.theme, preset("aurora").unwrap());
        assert!(!with_theme(&out, &preset("aurora").unwrap()).unwrap().contains("active_border_color"));
    }
}
