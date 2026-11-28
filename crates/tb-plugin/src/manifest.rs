//! `plugin.toml`.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::view::Problem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Widget,
    BlockAction,
    /// No pane: contributes palette entries (and chips, decorations).
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Restart {
    Never,
    #[default]
    OnFailure,
    Always,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Permissions {
    /// Binaries the plugin may start (audited by `plugin check`, not a sandbox).
    pub exec: Vec<String>,
    /// Hosts the plugin may talk to (audited by `plugin check`, not a sandbox).
    pub net: Vec<String>,
    /// Receive the cwd and git branch of the active terminal (enforced).
    pub context: bool,
    /// `["run"]` lets the plugin run commands in a pane (enforced).
    pub terminal: Vec<String>,
    /// May open URLs (enforced).
    pub open_url: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum When {
    Always,
    OutputIsJson,
    ExitNonzero,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BlockAction {
    pub label: String,
    pub when: When,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaletteEntry {
    pub id: String,
    /// A label ending in "…" opens a second step with choices from the plugin.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Chip {
    pub label: String,
    /// A short command run on `cd` / prompt; its first output line is the chip text. Cached.
    pub command: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecoAction {
    Open,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Decoration {
    pub regex: String,
    /// Makes matches links (`open` → vim).
    #[serde(default)]
    pub action: Option<DecoAction>,
    /// Counts matching lines in the block header, e.g. "error".
    #[serde(default)]
    pub count: Option<String>,
    #[serde(default)]
    pub tone: Option<crate::view::Tone>,
}

fn default_protocol() -> u32 {
    crate::protocol::PROTOCOL
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// argv, run with the plugin directory as cwd. No shell.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default = "default_protocol")]
    pub protocol: u32,
    #[serde(default)]
    pub restart: Restart,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub block_action: Option<BlockAction>,
    #[serde(default)]
    pub palette: Vec<PaletteEntry>,
    #[serde(default)]
    pub chip: Vec<Chip>,
    #[serde(default)]
    pub decoration: Vec<Decoration>,
    /// The plugin's own settings, handed to it in `init.config`.
    #[serde(default)]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub config: toml::Table,
}

#[derive(Debug, Clone)]
pub struct Plugin {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

/// Icon names an agent is likely to write in `plugin.toml`, and the glyph each stands for.
const ICONS: &[(&str, &str)] = &[
    ("puzzle", "✦"),
    ("star", "★"),
    ("heart", "♥"),
    ("sun", "☀"),
    ("weather", "☁"),
    ("cloud", "☁"),
    ("mail", "✉"),
    ("edit", "✎"),
    ("check", "✓"),
    ("todo", "✓"),
    ("gear", "⚙"),
    ("settings", "⚙"),
    ("flag", "⚑"),
    ("bolt", "⚡"),
    ("music", "♪"),
    ("bell", "♫"),
    ("chart", "▂▅"),
    ("graph", "▂▅"),
    ("terminal", "›_"),
    ("git", "⌥"),
    ("clock", "◷"),
    ("timer", "◷"),
];

impl Manifest {
    /// What the rail and the pane header show for this plugin: `icon` if it is a glyph of
    /// at most two characters, the glyph of a known icon name (`puzzle`, `chart`, …), or `◇`.
    pub fn icon_glyph(&self) -> String {
        let Some(i) = self.icon.as_deref().map(str::trim).filter(|i| !i.is_empty()) else { return "◇".into() };
        if i.chars().count() <= 2 && !i.chars().all(|c| c.is_ascii_alphabetic()) {
            return i.to_string();
        }
        let lower = i.to_ascii_lowercase();
        ICONS.iter().find(|(n, _)| *n == lower).map_or("◇", |(_, g)| g).to_string()
    }

    pub fn parse(text: &str) -> Result<Manifest, Vec<Problem>> {
        let de = toml::de::Deserializer::parse(text).map_err(|e| {
            vec![Problem { path: "plugin.toml".into(), error: e.to_string(), hint: "fix the TOML syntax".into() }]
        })?;
        let m: Manifest = serde_path_to_error::deserialize(de).map_err(|e| {
            vec![Problem {
                path: e.path().to_string(),
                error: e.inner().to_string(),
                hint: "see `tb plugin schema --manifest` for every key".into(),
            }]
        })?;
        let problems = m.validate();
        if problems.is_empty() { Ok(m) } else { Err(problems) }
    }

    pub fn validate(&self) -> Vec<Problem> {
        let mut p = vec![];
        let mut bad =
            |path: &str, error: String, hint: &str| p.push(Problem { path: path.into(), error, hint: hint.into() });
        let name_ok = !self.name.is_empty()
            && self.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !name_ok {
            bad("name", format!("invalid name \"{}\"", self.name), "use lowercase letters, digits and '-'");
        }
        if self.protocol != crate::protocol::PROTOCOL {
            bad("protocol", format!("unsupported protocol {}", self.protocol), "set protocol = 1");
        }
        let needs_process = self.kind == Kind::Widget || self.block_action.is_some() || !self.palette.is_empty();
        if self.command.is_empty() && needs_process {
            bad("command", "no command".into(), r#"set command = ["python3", "main.py"]"#);
        }
        for (i, t) in self.permissions.terminal.iter().enumerate() {
            if t != "run" {
                bad(
                    &format!("permissions.terminal[{i}]"),
                    format!("unknown terminal permission \"{t}\""),
                    r#"the only value is "run""#,
                );
            }
        }
        if self.kind == Kind::BlockAction && self.block_action.is_none() {
            bad(
                "block_action",
                "kind is block-action but [block_action] is missing".into(),
                r#"add [block_action] with label = "…" and when = "always""#,
            );
        }
        for (i, d) in self.decoration.iter().enumerate() {
            let built = regex_automata::meta::Regex::new(&d.regex);
            if let Err(e) = built {
                bad(
                    &format!("decoration[{i}].regex"),
                    format!("invalid regex: {e}"),
                    "fix the pattern (Rust regex syntax)",
                );
            }
            if d.action.is_none() && d.count.is_none() {
                bad(
                    &format!("decoration[{i}]"),
                    "a decoration needs `action` or `count`".into(),
                    r#"add action = "open" or count = "error""#,
                );
            }
        }
        for (i, c) in self.chip.iter().enumerate() {
            if c.command.is_empty() {
                bad(
                    &format!("chip[{i}].command"),
                    "no command".into(),
                    r#"set command = ["git", "describe", "--tags"] (run in the pane's directory, no shell)"#,
                );
            }
            if c.label.trim().is_empty() {
                bad(
                    &format!("chip[{i}].label"),
                    "empty label".into(),
                    "a short name, shown as the chip's tooltip and in the manager",
                );
            }
        }
        for (i, d) in self.decoration.iter().enumerate() {
            if d.action.is_none() && d.count.is_none() {
                bad(
                    &format!("decoration[{i}]"),
                    "does nothing".into(),
                    r#"add action = "open" (matches become links) and/or count = "error" (a count in the block header)"#,
                );
            }
            if d.count.as_deref().is_some_and(|c| c.trim().is_empty()) {
                bad(
                    &format!("decoration[{i}].count"),
                    "empty label".into(),
                    r#"a word for the header badge, e.g. count = "error" shows "2 errors""#,
                );
            }
        }
        let mut ids = std::collections::HashSet::new();
        for (i, e) in self.palette.iter().enumerate() {
            if !ids.insert(&e.id) {
                bad(&format!("palette[{i}].id"), format!("duplicate id \"{}\"", e.id), "ids must be unique");
            }
        }
        p
    }

    pub fn display_title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }
}

/// Scan `dir/*/plugin.toml`. Broken manifests are returned too, so the manager can show them.
pub fn scan(dir: &Path) -> Vec<(PathBuf, Result<Manifest, Vec<Problem>>)> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let d = e.path();
        let f = d.join("plugin.toml");
        if let Ok(text) = std::fs::read_to_string(&f) {
            out.push((d, Manifest::parse(&text)));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn load(dir: &Path, name: &str) -> Result<Plugin, String> {
    let d = dir.join(name);
    let text = std::fs::read_to_string(d.join("plugin.toml"))
        .map_err(|e| format!("{}: {e}", d.join("plugin.toml").display()))?;
    let manifest = Manifest::parse(&text).map_err(|ps| {
        ps.iter().map(|p| format!("{}: {} ({})", p.path, p.error, p.hint)).collect::<Vec<_>>().join("\n")
    })?;
    Ok(Plugin { dir: d, manifest })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_and_full() {
        let m = Manifest::parse("name = \"a\"\ncommand = [\"x\"]\n").unwrap();
        assert_eq!(m.restart, Restart::OnFailure);
        assert!(!m.permissions.context);
        let m = Manifest::parse(
            r#"
name = "json-table"
kind = "block-action"
command = ["python3", "main.py"]
[block_action]
label = "as table"
when = "output_is_json"
[permissions]
exec = ["jq"]
[[decoration]]
regex = "error"
count = "error"
[config]
interval = 2
"#,
        )
        .unwrap();
        assert_eq!(m.permissions.exec, ["jq"]);
        assert_eq!(m.config["interval"].as_integer(), Some(2));
    }

    #[test]
    fn errors_name_the_key() {
        let e = Manifest::parse("name = \"a\"\ncommand = [\"x\"]\n[permissions]\nnet = 3\n").unwrap_err();
        assert_eq!(e[0].path, "permissions.net");
        let e = Manifest::parse("name = \"A b\"\n").unwrap_err();
        assert!(e.iter().any(|p| p.path == "name"));
        assert!(e.iter().any(|p| p.path == "command"));
        let e = Manifest::parse("name=\"a\"\ncommand=[\"x\"]\nbogus = 1\n").unwrap_err();
        assert!(e[0].error.contains("bogus"));
        let e = Manifest::parse("name=\"a\"\ncommand=[\"x\"]\n[[decoration]]\nregex=\"(\"\ncount=\"e\"\n").unwrap_err();
        assert_eq!(e[0].path, "decoration[0].regex");
    }
}
