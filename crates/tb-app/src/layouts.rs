//! Layout templates (FEATURES §10): `[layouts.<name>]` in config.toml is a split tree (the
//! same shape as the session file) plus `desc`, `cwd`, `open_in` and `key`. Opening one
//! builds its panes in a new tab or in place of the current tab.

use std::path::{Path, PathBuf};

use tb_layout::{LeafSpec, PaneId, Removed, Spec, Tree};

use crate::actions::{Action, Chord, Keymap};
use crate::session;
use crate::widgets::Source;
use crate::{App, Overlay, Tab};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenIn {
    NewTab,
    ReplaceTab,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutDef {
    pub name: String,
    pub desc: String,
    /// `inherit` / unset: the directory of the terminal you open it from.
    pub cwd: Option<String>,
    pub open_in: OpenIn,
    /// A chord such as `cmd+alt+1`.
    pub key: Option<String>,
    pub root: Spec,
    /// The layout as TOML, for the drawer's preview.
    pub toml: String,
}

/// The layouts drawer's state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutsUi {
    pub sel: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutsHit {
    Close,
    Card(usize),
    OpenNew(usize),
    Replace(usize),
    Delete(usize),
    Star(usize),
    Save,
}

/// Parse every `[layouts.*]`. Broken ones are left out and reported.
pub fn parse_all(layouts: &std::collections::BTreeMap<String, toml::Value>) -> (Vec<LayoutDef>, Vec<String>) {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    for (name, v) in layouts {
        let Some(table) = v.as_table() else {
            warnings.push(format!("layouts.{name}: must be a table with `split` / `panes` or `type`"));
            continue;
        };
        if table.contains_key("split")
            && !table.get("panes").is_some_and(|p| p.as_array().is_some_and(|a| !a.is_empty()))
        {
            warnings.push(format!("layouts.{name}: `split` needs `panes = [ … ]` (and optionally `sizes = [ … ]`)"));
            continue;
        }
        let mut rest = table.clone();
        let mut meta = |k: &str| rest.remove(k).and_then(|v| v.as_str().map(str::to_string));
        let (desc, cwd, open_in, key) = (meta("desc"), meta("cwd"), meta("open_in"), meta("key"));
        let open_in = match open_in.as_deref() {
            None | Some("new-tab") => OpenIn::NewTab,
            Some("replace-tab") => OpenIn::ReplaceTab,
            Some(o) => {
                warnings.push(format!("layouts.{name}.open_in: \"{o}\" is not new-tab or replace-tab (using new-tab)"));
                OpenIn::NewTab
            }
        };
        let root: Spec = match toml::Value::Table(rest).try_into() {
            Ok(s) => s,
            Err(e) => {
                warnings.push(format!("layouts.{name}: {}", e.message().lines().next().unwrap_or("invalid")));
                continue;
            }
        };
        if let Some(k) = &key
            && let Err(e) = Chord::parse(k)
        {
            warnings.push(format!("layouts.{name}.key: {e}"));
        }
        out.push(LayoutDef {
            name: name.clone(),
            desc: desc.unwrap_or_default(),
            cwd,
            open_in,
            key,
            root,
            toml: toml::to_string(table).unwrap_or_default(),
        });
    }
    (out, warnings)
}

/// The keymap: defaults, `[keys]`, then each layout's own `key` (⌘⌥1 …).
pub fn build_keymap(keys: &std::collections::BTreeMap<String, String>, layouts: &[LayoutDef]) -> (Keymap, Vec<String>) {
    let mut keys = keys.clone();
    for (i, l) in layouts.iter().enumerate() {
        if let Some(k) = &l.key {
            keys.entry(k.clone()).or_insert_with(|| Action::Layout(i as u16).name());
        }
    }
    Keymap::new(&keys)
}

/// A tab's tree as a layout table (what "save current tab as layout" writes).
pub fn table_of(spec: &Spec, desc: &str, open_in: OpenIn) -> toml::Table {
    let mut t = match toml::Value::try_from(spec) {
        Ok(toml::Value::Table(t)) => t,
        _ => toml::Table::new(),
    };
    if !desc.is_empty() {
        t.insert("desc".into(), desc.into());
    }
    if open_in == OpenIn::ReplaceTab {
        t.insert("open_in".into(), "replace-tab".into());
    }
    t
}

/// A one-line summary of a tree for cards and the palette: `3 panes: shell, cpu, git`.
pub fn summary(spec: &Spec) -> String {
    fn leaves<'a>(s: &'a Spec, out: &mut Vec<&'a LeafSpec>) {
        match s {
            Spec::Leaf(l) => out.push(l),
            Spec::Split { panes, .. } => panes.iter().for_each(|p| leaves(p, out)),
        }
    }
    let mut v = Vec::new();
    leaves(spec, &mut v);
    let names: Vec<String> = v
        .iter()
        .map(|l| match l.kind.as_str() {
            "widget" => l.widget.clone().unwrap_or_else(|| "widget".into()),
            "plugin" => l.plugin.clone().unwrap_or_else(|| "plugin".into()),
            "manager" => "manager".into(),
            _ => l.title.clone().unwrap_or_else(|| "shell".into()),
        })
        .collect();
    format!("{} pane{}: {}", v.len(), if v.len() == 1 { "" } else { "s" }, names.join(", "))
}

impl App {
    /// Re-read the layouts from the config; report broken ones.
    pub(crate) fn apply_layouts(&mut self, report: bool) {
        let (defs, warnings) = parse_all(&self.config.layouts);
        self.layouts = defs;
        if report {
            for w in warnings {
                self.toast(format!("config.toml: {w}"), true);
            }
        }
        let (keymap, kw) = build_keymap(&self.config.keys, &self.layouts);
        if report {
            for w in kw {
                self.toast(format!("config.toml: {w}"), false);
            }
        }
        self.keymap = keymap;
    }

    fn layout_base_cwd(&self) -> PathBuf {
        self.panes.get(&self.last_terminal).and_then(|p| p.cwd.clone()).unwrap_or_else(|| self.home.clone())
    }

    /// Create one pane of a layout.
    fn layout_leaf(&mut self, leaf: &LeafSpec, base: &Path, warnings: &mut Vec<String>) -> PaneId {
        match leaf.kind.as_str() {
            "widget" => match leaf.widget.as_deref().and_then(tb_widgets::Kind::from_name) {
                Some(k) => {
                    // A files widget starts in its `cwd` (relative to the layout's), if given.
                    let dir = leaf.cwd.as_deref().map(|c| base.join(session::expand(c, &self.home)));
                    return self.make_widget_in(Source::Builtin(k), dir);
                }
                None => warnings.push(format!(
                    "unknown widget \"{}\" (a terminal opens instead)",
                    leaf.widget.as_deref().unwrap_or("")
                )),
            },
            "plugin" => {
                if let Some(n) = &leaf.plugin {
                    return self.make_widget(Source::Plugin(n.clone()));
                }
                warnings.push("a plugin pane without `plugin = \"…\"` (a terminal opens instead)".into());
            }
            "manager" => return self.make_widget(Source::Manager),
            "terminal" => {}
            other => warnings.push(format!("unknown pane type \"{other}\" (a terminal opens instead)")),
        }
        let cwd = match leaf.cwd.as_deref() {
            None | Some("inherit") => base.to_path_buf(),
            Some(c) => {
                let p = session::expand(c, &self.home);
                if p.is_dir() {
                    p
                } else {
                    warnings.push(format!("cwd {c} is not a directory (using {})", base.display()));
                    base.to_path_buf()
                }
            }
        };
        match self.spawn(&cwd) {
            Ok(id) => {
                let mut history = std::mem::take(&mut self.history);
                if let Some(p) = self.panes.get_mut(&id) {
                    if let Some(t) = &leaf.title {
                        p.title = Some(t.clone());
                        p.pinned_title = true;
                    }
                    if let Some(cmd) = &leaf.run {
                        p.run_command(cmd, &mut history);
                    }
                }
                self.history = history;
                id
            }
            Err(e) => {
                warnings.push(format!("cannot start a shell: {e}"));
                0
            }
        }
    }

    /// Open layout `i` (an index into `self.layouts`). `how`: override its `open_in`.
    pub fn open_layout(&mut self, i: usize, how: Option<OpenIn>) -> bool {
        let Some(def) = self.layouts.get(i).cloned() else { return false };
        let how = how.unwrap_or(def.open_in);
        let base = match def.cwd.as_deref() {
            None | Some("inherit") => self.layout_base_cwd(),
            Some(c) => {
                let p = session::expand(c, &self.home);
                if p.is_dir() { p } else { self.layout_base_cwd() }
            }
        };
        let mut warnings = Vec::new();
        let mut tree = Tree::from_spec(&def.root, &mut |leaf: &LeafSpec| self.layout_leaf(leaf, &base, &mut warnings));
        for w in warnings {
            self.toast(format!("layout {}: {w}", def.name), true);
        }
        if let Some(t) = tree.as_mut() {
            while t.contains(0) && t.remove(0) == Removed::Done {}
        }
        let Some(tree) = tree.filter(|t| !t.leaves().iter().all(|&p| p == 0)) else {
            self.toast(format!("layout {}: nothing to open", def.name), true);
            return true;
        };
        let leaves = tree.leaves();
        let tab = Tab { tree, focused: leaves[0], magnify: None, name: None };
        match how {
            OpenIn::NewTab => {
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
            }
            OpenIn::ReplaceTab => {
                let old = std::mem::replace(&mut self.tabs[self.active], tab).tree.leaves();
                self.renaming = None;
                for id in old {
                    self.panes.remove(&id);
                    self.widgets.remove(&id);
                }
            }
        }
        self.fix_last_terminal();
        self.layout_changed();
        true
    }

    /// A click in the `＋ ▾` menu.
    pub(crate) fn menu_hit(&mut self, h: crate::geom::MenuHit) -> bool {
        use crate::geom::MenuHit;
        match h {
            MenuHit::Layout(i) => {
                self.overlay = None;
                self.open_layout(i, Some(OpenIn::NewTab));
            }
            MenuHit::Delete(i) => {
                if let Some(name) = self.layouts.get(i).map(|l| l.name.clone()) {
                    self.delete_layout(&name);
                }
            }
            MenuHit::Save => return self.layouts_hit(LayoutsHit::Save),
            MenuHit::Drawer => self.overlay = Some(Overlay::Layouts(LayoutsUi::default())),
        }
        true
    }

    /// A click in the layouts drawer.
    pub(crate) fn layouts_hit(&mut self, h: LayoutsHit) -> bool {
        match h {
            LayoutsHit::Close => self.overlay = None,
            LayoutsHit::Card(i) => {
                if let Some(Overlay::Layouts(ui)) = &mut self.overlay {
                    ui.sel = i;
                }
            }
            LayoutsHit::OpenNew(i) => {
                self.overlay = None;
                self.open_layout(i, Some(OpenIn::NewTab));
            }
            LayoutsHit::Replace(i) => {
                self.overlay = None;
                self.open_layout(i, Some(OpenIn::ReplaceTab));
            }
            LayoutsHit::Delete(i) => {
                if let Some(name) = self.layouts.get(i).map(|l| l.name.clone()) {
                    self.delete_layout(&name);
                    let n = self.layouts.len();
                    if let Some(Overlay::Layouts(ui)) = &mut self.overlay {
                        ui.sel = ui.sel.min(n.saturating_sub(1));
                    }
                }
            }
            LayoutsHit::Star(i) => {
                if let Some(name) = self.layouts.get(i).map(|l| l.name.clone()) {
                    let off = self.config.general.startup_layout == name;
                    self.set_startup_layout(if off { None } else { Some(&name) });
                }
            }
            LayoutsHit::Save => {
                // Ask for a name in the palette's input step.
                let stage = self.palette_stage(crate::palette::StageKind::LayoutSave);
                self.overlay =
                    Some(Overlay::Palette(crate::palette::Palette { stage: Some(stage), ..Default::default() }));
            }
        }
        true
    }

    /// Keys in the layouts drawer: ↑↓ pick a card, ↩ opens it in a new tab.
    pub(crate) fn layouts_key(&mut self, key: &crate::Key, mods: &crate::Mods) -> Option<bool> {
        let n = self.layouts.len();
        let Some(Overlay::Layouts(ui)) = &mut self.overlay else { return None };
        if mods.cmd || n == 0 {
            return None;
        }
        match key {
            crate::Key::Down => ui.sel = (ui.sel + 1).min(n - 1),
            crate::Key::Up => ui.sel = ui.sel.saturating_sub(1),
            crate::Key::Enter => {
                let i = ui.sel;
                self.overlay = None;
                self.open_layout(i, None);
            }
            _ => return None,
        }
        Some(true)
    }

    /// Open the layout named `name` if there is one.
    pub fn open_layout_named(&mut self, name: &str, how: Option<OpenIn>) -> bool {
        match self.layouts.iter().position(|l| l.name == name) {
            Some(i) => self.open_layout(i, how),
            None => false,
        }
    }

    /// Change config.toml with `f` (text in, text out), write it, and apply the result.
    fn edit_config(&mut self, f: impl FnOnce(&str) -> Result<String, String>) -> bool {
        let Some(path) = self.config_path.clone() else {
            self.toast("no config file in use: layouts can't be saved".into(), true);
            return false;
        };
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let text = match f(&old) {
            Ok(t) => t,
            Err(e) => {
                self.toast(format!("config.toml has a syntax error; not changed: {e}"), true);
                return false;
            }
        };
        if let Err(e) = tb_config::write_atomic(&path, text.as_bytes()) {
            self.toast(format!("cannot write {}: {e}", path.display()), true);
            return false;
        }
        self.last_written = Some(text.clone());
        if let Ok((c, _)) = tb_config::Config::parse(&text) {
            self.config.layouts = c.layouts;
            self.config.general.startup_layout = c.general.startup_layout;
            self.apply_layouts(false);
        }
        true
    }

    /// Save the active tab as layout `name`: the split tree, its sizes, pane types and
    /// pinned titles.
    pub fn save_tab_as_layout(&mut self, name: &str) -> bool {
        let name = name.trim().to_string();
        if name.is_empty() || name.chars().any(|c| c == '"' || c == '.' || c == '[' || c == ']' || c.is_control()) {
            self.toast("a layout name can't be empty or contain . \" [ ]".into(), true);
            return true;
        }
        let spec = self.tab().tree.to_spec(&mut |id| {
            if let Some(w) = self.widgets.get(&id) {
                return match &w.source {
                    Source::Builtin(k) => {
                        LeafSpec { kind: "widget".into(), widget: Some(k.name().into()), ..Default::default() }
                    }
                    Source::Plugin(n) => {
                        LeafSpec { kind: "plugin".into(), plugin: Some(n.clone()), ..Default::default() }
                    }
                    Source::Manager => LeafSpec { kind: "manager".into(), ..Default::default() },
                };
            }
            let p = self.panes.get(&id);
            LeafSpec {
                kind: "terminal".into(),
                title: p.filter(|p| p.pinned_title).and_then(|p| p.title.clone()),
                ..Default::default()
            }
        });
        let table = table_of(&spec, "", OpenIn::NewTab);
        let existed = self.layouts.iter().any(|l| l.name == name);
        if self.edit_config(|t| tb_config::with_layout(t, &name, &table)) {
            self.toast(format!("{} layout \"{name}\"", if existed { "replaced" } else { "saved" }), false);
        }
        true
    }

    /// Delete a layout; the palette can undo it.
    pub fn delete_layout(&mut self, name: &str) -> bool {
        let Some(def) = self.layouts.iter().find(|l| l.name == name).cloned() else { return false };
        if self.edit_config(|t| tb_config::without_layout(t, name)) {
            self.layout_undo = Some(def.clone());
            self.toast(format!("deleted layout \"{name}\" · palette: Layout: undo delete"), false);
        }
        true
    }

    pub fn undo_delete_layout(&mut self) -> bool {
        let Some(def) = self.layout_undo.take() else { return false };
        let table: toml::Table = toml::from_str(&def.toml).unwrap_or_default();
        let name = def.name.clone();
        if self.edit_config(|t| tb_config::with_layout(t, &name, &table)) {
            self.toast(format!("restored layout \"{name}\""), false);
        }
        true
    }

    /// `general.startup_layout` (`None`: a single terminal).
    pub fn set_startup_layout(&mut self, name: Option<&str>) -> bool {
        let n = name.unwrap_or("").to_string();
        if self.edit_config(|t| tb_config::with_startup_layout(t, &n)) {
            self.toast(
                match name {
                    Some(n) => format!("startup layout: {n} (used when there is no saved session)"),
                    None => "startup: a single terminal".into(),
                },
                false,
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layouts(text: &str) -> (Vec<LayoutDef>, Vec<String>) {
        let c: tb_config::Config = toml::from_str(text).unwrap();
        parse_all(&c.layouts)
    }

    #[test]
    fn parses_a_split_tree_with_metadata() {
        let (l, w) = layouts(
            r#"
[layouts.dev]
desc = "shell + cpu"
cwd = "~/code"
key = "cmd+alt+1"
split = "row"
sizes = [2, 1]
panes = [{ type = "terminal", title = "shell", run = "ls" }, { type = "widget", widget = "cpu" }]
"#,
        );
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(l[0].name, "dev");
        assert_eq!(l[0].desc, "shell + cpu");
        assert_eq!(l[0].open_in, OpenIn::NewTab);
        assert_eq!(summary(&l[0].root), "2 panes: shell, cpu");
    }

    #[test]
    fn broken_layouts_are_reported_not_fatal() {
        let (l, w) =
            layouts("[layouts.bad]\nsplit = \"row\"\n\n[layouts.ok]\ntype = \"terminal\"\nopen_in = \"sideways\"\n");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].name, "ok");
        assert_eq!(w.len(), 2, "{w:?}");
    }

    #[test]
    fn a_tree_round_trips_through_toml() {
        let (l, _) = layouts(
            "[layouts.a]\nsplit = \"col\"\nsizes = [1, 1]\npanes = [{ type = \"terminal\" }, { type = \"widget\", widget = \"git\" }]\n",
        );
        let t = table_of(&l[0].root, "", OpenIn::NewTab);
        let text = tb_config::with_layout("[general]\nfont_size = 14\n", "a", &t).unwrap();
        assert!(text.contains("font_size = 14"));
        let c: tb_config::Config = toml::from_str(&text).unwrap();
        let (again, w) = parse_all(&c.layouts);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(again[0].root, l[0].root);
    }
}
