//! The command palette (FEATURES §9, ⌘⇧P): ranked fuzzy matching over every command, and
//! two-step entries (label ends in "…") that open a second list of choices. Esc or ⌫ on an
//! empty filter goes back a step.
//!
//! Plugin-supplied entries and layout commands come with their own slices.

use tb_layout::PaneId;

use crate::actions::{Action, Chord};
use crate::field::{Edit, Field};
use crate::input::{Key, Mods};
use crate::keyhelp;
use crate::widgets::Source;
use crate::{App, Overlay};

/// What picking an entry does.
#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    Run(Action),
    /// Open layout `i` (`None`: the way its `open_in` says).
    Layout {
        i: usize,
        how: Option<crate::layouts::OpenIn>,
    },
    DeleteLayout(String),
    SetStartup(Option<String>),
    UndoDelete,
    SaveLayout(String),
    Tab(usize),
    Pane(PaneId),
    Preset(usize),
    Widget(Source),
    /// Open the second step.
    Next(StageKind),
    /// A plugin's palette entry: `pick` = its label ends in "…" (ask for choices first).
    Plugin {
        plugin: String,
        entry: String,
        pick: bool,
    },
    /// A choice a plugin offered, for invocation `inv`.
    PluginArg {
        inv: u64,
        value: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageKind {
    LayoutReplace,
    LayoutDelete,
    LayoutStartup,
    LayoutSave,
    Tabs,
    Panes,
    Widgets,
    Presets,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Group shown with an empty filter.
    pub grp: String,
    /// Where the entry comes from (shown beside results when filtering).
    pub src: String,
    pub label: String,
    pub hint: String,
    /// The entry's shortcut, if it has one.
    pub key: String,
    pub then: Then,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    pub title: String,
    pub items: Vec<Item>,
    /// Invocation asked for these items (a plugin's choices), if any.
    pub inv: Option<u64>,
    /// Shown instead of the list while it is empty ("asking docker…", "no matches").
    pub note: Option<String>,
    /// The filter field is a text input (a name to type), not a filter.
    pub input: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Palette {
    pub field: Field,
    pub sel: usize,
    pub stage: Option<Stage>,
}

/// Exact substring first, then letters at word starts, then consecutive letters, then
/// scattered ones (so `ldel` finds "Layout: delete…"). `None`: no match.
pub fn score(query: &str, label: &str) -> Option<i32> {
    let (q, s) = (query.to_lowercase(), label.to_lowercase());
    if q.is_empty() {
        return Some(0);
    }
    if let Some(i) = s.find(&q) {
        return Some(1000 - s[..i].chars().count() as i32);
    }
    let (qc, sc): (Vec<char>, Vec<char>) = (q.chars().collect(), s.chars().collect());
    let (mut i, mut total, mut prev) = (0, 0, usize::MAX - 1);
    for (j, c) in sc.iter().enumerate() {
        if i < qc.len() && *c == qc[i] {
            let word_start = j == 0 || sc[j - 1] == ' ' || sc[j - 1] == ':' || sc[j - 1] == '-';
            total += if word_start {
                10
            } else if j == prev.wrapping_add(1) {
                5
            } else {
                1
            };
            prev = j;
            i += 1;
        }
    }
    (i == qc.len()).then_some(total)
}

impl App {
    fn key_of(&self, name: &str) -> String {
        let Some(a) = Action::parse(name) else { return String::new() };
        let mut ls: Vec<String> = self.keymap.bindings(&a).iter().map(keyhelp::label).collect();
        ls.sort_by_key(|l| l.chars().count());
        ls.into_iter().next().unwrap_or_default()
    }

    fn item(&self, grp: &'static str, label: &str, action: &str) -> Item {
        let then = Then::Run(Action::parse(action).expect("a known action"));
        Item {
            grp: grp.into(),
            src: "tblocked".into(),
            label: label.into(),
            hint: String::new(),
            key: self.key_of(action),
            then,
        }
    }

    fn next(&self, label: &str, kind: StageKind) -> Item {
        Item {
            grp: "tabs & panes".into(),
            src: "tblocked".into(),
            label: label.into(),
            hint: String::new(),
            key: String::new(),
            then: Then::Next(kind),
        }
    }

    /// Every command, in the order shown with an empty filter.
    fn palette_root(&self) -> Vec<Item> {
        let term = self.panes.contains_key(&self.focused_id());
        let mut v = vec![
            self.item("tabs & panes", "New tab", "new_tab"),
            self.next("Go to tab…", StageKind::Tabs),
            self.next("Focus pane…", StageKind::Panes),
            self.item("tabs & panes", "Rename tab", "rename_tab"),
            self.item("tabs & panes", "Split right", "split_right"),
            self.item("tabs & panes", "Split down", "split_down"),
            self.item("tabs & panes", "New terminal pane", "new_pane"),
            self.item(
                "tabs & panes",
                if self.magnified().is_some() { "Restore magnified pane" } else { "Magnify pane" },
                "magnify",
            ),
            self.item("tabs & panes", "Close pane", "close_pane"),
            self.item("tabs & panes", "Swap pane left", "swap_pane_left"),
            self.item("tabs & panes", "Swap pane right", "swap_pane_right"),
            self.item("tabs & panes", "Swap pane up", "swap_pane_up"),
            self.item("tabs & panes", "Swap pane down", "swap_pane_down"),
            self.next("Open widget…", StageKind::Widgets),
            self.item("tabs & panes", "Plugin manager", "plugin_manager"),
            self.item("blocks & search", "Search this pane", "search"),
            self.item("blocks & search", "Search all terminal panes", "search_all"),
        ];
        if term {
            v.push(self.item("blocks & search", "Filter lines in current block", "filter_lines"));
            v.push(self.item("blocks & search", "Fold / unfold current block", "fold_block"));
            v.push(self.item("blocks & search", "Copy current block: command and output", "copy_block"));
            v.push(self.item("blocks & search", "Copy current block's output", "copy_output"));
            v.push(self.item("blocks & search", "Copy current block's command", "copy_command"));
            v.push(self.item("blocks & search", "Auto-fold: toggle", "auto_fold"));
            v.push(self.item("blocks & search", "Clear blocks", "clear_blocks"));
            v.push(self.item("blocks & search", "Keys: running program ⇄ next command", "toggle_input"));
            for (i, pl) in self.block_plugins.iter().enumerate() {
                if let Some(b) = &pl.manifest.block_action {
                    v.push(Item {
                        grp: "blocks & search".into(),
                        src: pl.manifest.name.clone(),
                        label: format!("Block: {}", b.label),
                        hint: format!("{} · on the current block", pl.manifest.display_title()),
                        key: String::new(),
                        then: Then::Run(Action::BlockPlugin(i as u16)),
                    });
                }
            }
        }
        v.push(self.item("look", "Theme drawer", "theme_drawer"));
        v.push(Item {
            grp: "look".into(),
            src: "tblocked".into(),
            label: "Theme: switch preset…".into(),
            hint: String::new(),
            key: String::new(),
            then: Then::Next(StageKind::Presets),
        });
        v.push(self.item("look", "Text size: bigger", "font_bigger"));
        v.push(self.item("look", "Text size: smaller", "font_smaller"));
        v.push(self.item("look", "Text size: reset", "font_reset"));
        v.push(self.item("help", "Keybindings", "keys"));
        v.push(self.item("help", "Quit", "quit"));
        // Layouts.
        for (i, l) in self.layouts.iter().enumerate() {
            let key =
                l.key.as_deref().and_then(|k| Chord::parse(k).ok()).map(|c| keyhelp::label(&c)).unwrap_or_default();
            v.push(Item {
                grp: "layouts".into(),
                src: "layouts".into(),
                label: format!("Layout: open {}", l.name),
                hint: l.desc.clone(),
                key,
                then: Then::Layout { i, how: None },
            });
        }
        let lay = |label: &str, then: Then| Item {
            grp: "layouts".into(),
            src: "layouts".into(),
            label: label.into(),
            hint: String::new(),
            key: String::new(),
            then,
        };
        if !self.layouts.is_empty() {
            v.push(lay("Layout: open in this tab…", Then::Next(StageKind::LayoutReplace)));
        }
        v.push(lay("Layout: save current tab as layout…", Then::Next(StageKind::LayoutSave)));
        if !self.layouts.is_empty() {
            v.push(lay("Layout: delete…", Then::Next(StageKind::LayoutDelete)));
            v.push(lay("Layout: set startup layout…", Then::Next(StageKind::LayoutStartup)));
        }
        if let Some(u) = &self.layout_undo {
            v.push(lay(&format!("Layout: undo delete ({})", u.name), Then::UndoDelete));
        }
        v.push(Item {
            grp: "layouts".into(),
            src: "layouts".into(),
            label: "Layouts: show/hide drawer".into(),
            hint: String::new(),
            key: self.key_of("layouts_drawer"),
            then: Then::Run(Action::LayoutsDrawer),
        });
        // Plugins' own entries, one group per plugin (they start only when used).
        for pl in &self.palette_plugins {
            for e in &pl.manifest.palette {
                v.push(Item {
                    grp: pl.manifest.display_title().to_string(),
                    src: pl.manifest.name.clone(),
                    label: e.label.clone(),
                    hint: String::new(),
                    key: String::new(),
                    then: Then::Plugin {
                        plugin: pl.manifest.name.clone(),
                        entry: e.id.clone(),
                        pick: e.label.trim_end().ends_with('…'),
                    },
                });
            }
        }
        v
    }

    pub(crate) fn palette_stage(&self, kind: StageKind) -> Stage {
        let plain = |label: String, hint: String, then: Then| Item {
            grp: String::new(),
            src: "tblocked".into(),
            label,
            hint,
            key: String::new(),
            then,
        };
        let layout_items =
            |then: &dyn Fn(usize, &crate::layouts::LayoutDef) -> Then, current_startup: bool| -> Vec<Item> {
                self.layouts
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let mut hint = l.desc.clone();
                        if current_startup && self.config.general.startup_layout == l.name {
                            hint = format!("{hint}{}★ startup", if hint.is_empty() { "" } else { " · " });
                        }
                        plain(l.name.clone(), hint, then(i, l))
                    })
                    .collect()
            };
        match kind {
            StageKind::LayoutReplace => Stage {
                title: "Replace this tab with which layout?".into(),
                items: layout_items(&|i, _| Then::Layout { i, how: Some(crate::layouts::OpenIn::ReplaceTab) }, false),
                ..Default::default()
            },
            StageKind::LayoutDelete => Stage {
                title: "Delete which layout? (the palette can undo it)".into(),
                items: layout_items(&|_, l| Then::DeleteLayout(l.name.clone()), false),
                ..Default::default()
            },
            StageKind::LayoutStartup => {
                let mut items = vec![plain("nothing".into(), "a single terminal".into(), Then::SetStartup(None))];
                items.extend(layout_items(&|_, l| Then::SetStartup(Some(l.name.clone())), true));
                Stage {
                    title: "Open which layout on launch (when there is no saved session)?".into(),
                    items,
                    ..Default::default()
                }
            }
            StageKind::LayoutSave => Stage {
                title: "Save this tab as a layout: type a name".into(),
                input: true,
                note: Some("type a name, then ↩ (an existing name is replaced)".into()),
                ..Default::default()
            },
            StageKind::Tabs => Stage {
                inv: None,
                note: None,
                input: false,
                title: "Which tab?".into(),
                items: (0..self.tabs.len())
                    .map(|i| {
                        plain(
                            format!("{}  {}", i + 1, self.tab_title(i)),
                            format!("{} panes", self.tabs[i].tree.leaves().len()),
                            Then::Tab(i),
                        )
                    })
                    .collect(),
            },
            StageKind::Panes => Stage {
                inv: None,
                note: None,
                input: false,
                title: "Which pane in this tab?".into(),
                items: self
                    .tab()
                    .tree
                    .leaves()
                    .into_iter()
                    .enumerate()
                    .map(|(n, id)| {
                        let (name, hint) = match (self.panes.get(&id), self.widget_title(id)) {
                            (Some(p), _) => (
                                p.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "zsh".into()),
                                p.cwd.as_deref().map(|c| c.display().to_string()).unwrap_or_default(),
                            ),
                            (None, Some(t)) => (t, "widget".into()),
                            _ => ("pane".into(), String::new()),
                        };
                        plain(format!("{}  {name}", n + 1), hint, Then::Pane(id))
                    })
                    .collect(),
            },
            StageKind::Widgets => {
                let mut items: Vec<Item> = tb_widgets::ALL
                    .iter()
                    .map(|k| {
                        plain(
                            format!("{} {}", k.icon(), k.title()),
                            "built-in".into(),
                            Then::Widget(Source::Builtin(*k)),
                        )
                    })
                    .collect();
                items.extend(self.plugin_widgets.iter().map(|p| {
                    plain(
                        format!("{} {}", p.manifest.icon_glyph(), p.manifest.display_title()),
                        "plugin".into(),
                        Then::Widget(Source::Plugin(p.manifest.name.clone())),
                    )
                }));
                Stage { title: "Open which widget as a pane?".into(), items, inv: None, note: None, input: false }
            }
            StageKind::Presets => Stage {
                inv: None,
                note: None,
                input: false,
                title: "Theme preset".into(),
                items: tb_config::PRESETS
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        plain(
                            n.to_string(),
                            if *n == self.config.theme.name { "current".into() } else { String::new() },
                            Then::Preset(i),
                        )
                    })
                    .collect(),
            },
        }
    }

    /// The entries shown now: the current step's, ranked by the filter.
    pub fn palette_list(&self) -> Vec<Item> {
        let Some(Overlay::Palette(p)) = &self.overlay else { return Vec::new() };
        if p.stage.as_ref().is_some_and(|s| s.input) {
            let name = p.field.text().trim();
            return if name.is_empty() {
                Vec::new()
            } else {
                let exists = self.layouts.iter().any(|l| l.name == name);
                vec![Item {
                    grp: String::new(),
                    src: "layouts".into(),
                    label: format!("{} “{name}”", if exists { "Replace layout" } else { "Save as" }),
                    hint: String::new(),
                    key: String::new(),
                    then: Then::SaveLayout(name.to_string()),
                }]
            };
        }
        let src = match &p.stage {
            Some(s) => s.items.clone(),
            None => self.palette_root(),
        };
        let q = p.field.text();
        if q.is_empty() {
            return src;
        }
        let mut scored: Vec<(i32, Item)> = src.into_iter().filter_map(|i| score(q, &i.label).map(|s| (s, i))).collect();
        scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        scored.into_iter().map(|(_, i)| i).collect()
    }

    pub fn toggle_palette(&mut self) -> bool {
        self.overlay = match &self.overlay {
            Some(Overlay::Palette(_)) => None,
            _ => Some(Overlay::Palette(Palette::default())),
        };
        true
    }

    /// Run entry `i` of the current list.
    pub fn palette_run(&mut self, i: usize) -> bool {
        let Some(item) = self.palette_list().get(i).cloned() else { return false };
        if let Then::Next(kind) = item.then {
            let stage = self.palette_stage(kind);
            if let Some(Overlay::Palette(p)) = &mut self.overlay {
                p.stage = Some(stage);
                p.field.set("");
                p.sel = 0;
            }
            return true;
        }
        if let Then::Plugin { plugin, entry, pick: true } = &item.then {
            // Two-step plugin entry: start its process and ask for the choices.
            if let Some(inv) = self.start_invocation(plugin, entry, true) {
                let title = item.label.trim_end_matches('…').trim_end().to_string();
                if let Some(Overlay::Palette(p)) = &mut self.overlay {
                    p.stage = Some(Stage {
                        title,
                        items: Vec::new(),
                        inv: Some(inv),
                        note: Some(format!("asking {plugin}…")),
                        input: false,
                    });
                    p.field.set("");
                    p.sel = 0;
                }
            } else {
                self.overlay = None;
            }
            return true;
        }
        self.overlay = None;
        match item.then {
            Then::Run(a) => {
                self.dispatch(a);
            }
            Then::Layout { i, how } => {
                self.open_layout(i, how);
            }
            Then::DeleteLayout(n) => {
                self.delete_layout(&n);
            }
            Then::SetStartup(n) => {
                self.set_startup_layout(n.as_deref());
            }
            Then::UndoDelete => {
                self.undo_delete_layout();
            }
            Then::SaveLayout(n) => {
                self.save_tab_as_layout(&n);
            }
            Then::Tab(t) => self.active = t.min(self.tabs.len() - 1),
            Then::Pane(id) => self.focus(id),
            Then::Preset(n) => {
                self.theme_hit(crate::ThemeHit::Preset(n), tb_scene::Rect::default());
            }
            Then::Widget(s) => self.open_widget(s),
            Then::Plugin { plugin, entry, .. } => {
                self.start_invocation(&plugin, &entry, false);
            }
            Then::PluginArg { inv, value } => self.invoke_with(inv, value),
            Then::Next(_) => {}
        }
        true
    }

    /// Keys while the palette is open (§7.3 step 1). `None`: not consumed.
    pub(crate) fn palette_key(&mut self, key: &Key, text: Option<&str>, mods: &Mods) -> Option<bool> {
        let n = self.palette_list().len();
        let Some(Overlay::Palette(p)) = &mut self.overlay else { return None };
        let mut stop = None;
        let back = |p: &mut Palette, stop: &mut Option<u64>| {
            *stop = p.stage.as_ref().and_then(|s| s.inv);
            p.stage = None;
            p.field.set("");
            p.sel = 0;
        };
        match key {
            Key::Escape if !mods.cmd => {
                if p.stage.is_some() {
                    back(p, &mut stop);
                    if let Some(i) = stop {
                        self.stop_invocation(i);
                    }
                } else {
                    self.overlay = None;
                }
                return Some(true);
            }
            Key::Backspace if p.stage.is_some() && p.field.text().is_empty() && !mods.cmd => {
                back(p, &mut stop);
                if let Some(i) = stop {
                    self.stop_invocation(i);
                }
                return Some(true);
            }
            Key::Down | Key::Up if !mods.cmd => {
                if n > 0 {
                    p.sel = if *key == Key::Down { (p.sel + 1).min(n - 1) } else { p.sel.saturating_sub(1) };
                }
                return Some(true);
            }
            Key::Enter => {
                let i = p.sel;
                return Some(self.palette_run(i));
            }
            _ => {}
        }
        match p.field.key(key, text, mods) {
            Edit::Changed => {
                p.sel = 0;
                Some(true)
            }
            Edit::Moved => Some(true),
            Edit::Ignored if mods.cmd => None,
            Edit::Ignored => Some(false),
        }
    }

    /// Hovering an entry selects it. True if the selection changed.
    pub(crate) fn palette_hover(&mut self, i: usize) -> bool {
        match &mut self.overlay {
            Some(Overlay::Palette(p)) if p.sel != i => {
                p.sel = i;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn ranking_prefers_substrings_then_word_starts() {
        assert!(score("split", "Split right") > score("sr", "Split right"));
        assert!(score("sr", "Split right").is_some());
        assert!(score("ldel", "Layout: delete…").is_some());
        assert!(score("zzz", "New tab").is_none());
        // Word starts beat scattered letters.
        assert!(score("nt", "New tab") > score("nt", "Open the network"));
        assert_eq!(score("", "anything"), Some(0));
    }
}
