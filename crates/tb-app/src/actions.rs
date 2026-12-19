//! Actions and the keymap (ARCHITECTURE §7.3). Everything a key, a rail button or a
//! header button does is an [`Action`] dispatched through one function, so keys are
//! configurable for free: `[keys]` in config.toml maps key specs to action names.

use std::collections::HashMap;

use tb_layout::Direction;

use crate::{Key, Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    NewTab,
    /// Rename the active tab (also: double-click it).
    RenameTab,
    /// The keybindings list.
    Keys,
    /// The command palette.
    Palette,
    /// The plugin manager pane.
    PluginManager,
    /// Open layout `n` (an index into the sorted `[layouts]`), from its own hotkey.
    Layout(u16),
    /// The layouts drawer.
    LayoutsDrawer,
    /// The `＋ ▾` menu.
    TabMenu,
    /// A plugin's block action on the current block (the selected one, else the last).
    BlockPlugin(u16),
    /// ⌘= / ⌘− / ⌘0: text size.
    FontBigger,
    FontSmaller,
    FontReset,
    ClosePane,
    PrevTab,
    NextTab,
    /// 1-based.
    GotoTab(u8),
    SplitRight,
    SplitDown,
    /// A terminal split along the focused pane's longer side (⌘N, the rail).
    NewPane,
    /// A built-in widget in a new pane (the rail, `widget_cpu` …).
    Widget(tb_widgets::Kind),
    /// A new tab holding only that widget (no shell): `widget_tab_cpu` …
    WidgetTab(tb_widgets::Kind),
    /// An installed widget plugin in a new pane: index into `App::plugin_widgets`.
    PluginWidget(u16),
    Focus(Direction),
    /// Swap the focused pane with its neighbour in that direction (issue #17).
    SwapPane(Direction),
    /// 1-based pane number in the active tab.
    FocusPane(u8),
    Magnify,
    ThemeDrawer,
    ClearBlocks,
    Search,
    SearchAll,
    FindNext,
    FindPrev,
    FoldBlock,
    AutoFold,
    FilterLines,
    SelectPrevBlock,
    SelectNextBlock,
    /// Copy the current block (the selected one, else the last): command line and output
    /// (issue #24). ⌘C does this while a block is selected.
    CopyBlock,
    /// Copy only the current block's output, or only its command.
    CopyOutput,
    CopyCommand,
    /// While a command runs: keys to the program, or to the next command (issue #15).
    ToggleInput,
    Quit,
}

impl Action {
    /// The name used in config.toml.
    pub fn name(&self) -> String {
        match self {
            Action::NewTab => "new_tab".into(),
            Action::RenameTab => "rename_tab".into(),
            Action::Keys => "keys".into(),
            Action::Palette => "palette".into(),
            Action::PluginManager => "plugin_manager".into(),
            Action::Layout(n) => format!("layout_{n}"),
            Action::LayoutsDrawer => "layouts_drawer".into(),
            Action::TabMenu => "tab_menu".into(),
            Action::BlockPlugin(n) => format!("block_action_{n}"),
            Action::FontBigger => "font_bigger".into(),
            Action::FontSmaller => "font_smaller".into(),
            Action::FontReset => "font_reset".into(),
            Action::ClosePane => "close_pane".into(),
            Action::PrevTab => "prev_tab".into(),
            Action::NextTab => "next_tab".into(),
            Action::GotoTab(n) => format!("tab_{n}"),
            Action::SplitRight => "split_right".into(),
            Action::SplitDown => "split_down".into(),
            Action::NewPane => "new_pane".into(),
            Action::Widget(k) => format!("widget_{}", k.name()),
            Action::WidgetTab(k) => format!("widget_tab_{}", k.name()),
            Action::PluginWidget(i) => format!("plugin_widget_{i}"),
            Action::Focus(Direction::Left) => "focus_left".into(),
            Action::Focus(Direction::Right) => "focus_right".into(),
            Action::Focus(Direction::Up) => "focus_up".into(),
            Action::Focus(Direction::Down) => "focus_down".into(),
            Action::SwapPane(Direction::Left) => "swap_pane_left".into(),
            Action::SwapPane(Direction::Right) => "swap_pane_right".into(),
            Action::SwapPane(Direction::Up) => "swap_pane_up".into(),
            Action::SwapPane(Direction::Down) => "swap_pane_down".into(),
            Action::FocusPane(n) => format!("focus_pane_{n}"),
            Action::Magnify => "magnify".into(),
            Action::ThemeDrawer => "theme_drawer".into(),
            Action::ClearBlocks => "clear_blocks".into(),
            Action::Search => "search".into(),
            Action::SearchAll => "search_all".into(),
            Action::FindNext => "find_next".into(),
            Action::FindPrev => "find_prev".into(),
            Action::FoldBlock => "fold_block".into(),
            Action::AutoFold => "auto_fold".into(),
            Action::FilterLines => "filter_lines".into(),
            Action::SelectPrevBlock => "select_prev_block".into(),
            Action::SelectNextBlock => "select_next_block".into(),
            Action::CopyBlock => "copy_block".into(),
            Action::CopyOutput => "copy_output".into(),
            Action::CopyCommand => "copy_command".into(),
            Action::ToggleInput => "toggle_input".into(),
            Action::Quit => "quit".into(),
        }
    }

    pub fn parse(name: &str) -> Option<Action> {
        let num = |prefix: &str| name.strip_prefix(prefix)?.parse::<u8>().ok().filter(|n| (1..=9).contains(n));
        if let Some(n) = num("tab_") {
            return Some(Action::GotoTab(n));
        }
        if let Some(k) = name.strip_prefix("widget_tab_").and_then(tb_widgets::Kind::from_name) {
            return Some(Action::WidgetTab(k));
        }
        if let Some(k) = name.strip_prefix("widget_").and_then(tb_widgets::Kind::from_name) {
            return Some(Action::Widget(k));
        }
        if let Some(n) = name.strip_prefix("block_action_").and_then(|n| n.parse().ok()) {
            return Some(Action::BlockPlugin(n));
        }
        if let Some(n) = name.strip_prefix("layout_").and_then(|n| n.parse().ok()) {
            return Some(Action::Layout(n));
        }
        if let Some(n) = name.strip_prefix("plugin_widget_").and_then(|n| n.parse().ok()) {
            return Some(Action::PluginWidget(n));
        }
        if let Some(n) = num("focus_pane_") {
            return Some(Action::FocusPane(n));
        }
        Some(match name {
            "new_tab" => Action::NewTab,
            "rename_tab" => Action::RenameTab,
            "keys" => Action::Keys,
            "palette" => Action::Palette,
            "plugin_manager" => Action::PluginManager,
            "layouts_drawer" => Action::LayoutsDrawer,
            "tab_menu" => Action::TabMenu,
            "font_bigger" => Action::FontBigger,
            "font_smaller" => Action::FontSmaller,
            "font_reset" => Action::FontReset,
            "close_pane" => Action::ClosePane,
            "prev_tab" => Action::PrevTab,
            "next_tab" => Action::NextTab,
            "split_right" => Action::SplitRight,
            "split_down" => Action::SplitDown,
            "new_pane" => Action::NewPane,
            "focus_left" => Action::Focus(Direction::Left),
            "focus_right" => Action::Focus(Direction::Right),
            "focus_up" => Action::Focus(Direction::Up),
            "focus_down" => Action::Focus(Direction::Down),
            "swap_pane_left" => Action::SwapPane(Direction::Left),
            "swap_pane_right" => Action::SwapPane(Direction::Right),
            "swap_pane_up" => Action::SwapPane(Direction::Up),
            "swap_pane_down" => Action::SwapPane(Direction::Down),
            "magnify" => Action::Magnify,
            "theme_drawer" => Action::ThemeDrawer,
            "clear_blocks" => Action::ClearBlocks,
            "search" => Action::Search,
            "search_all" => Action::SearchAll,
            "find_next" => Action::FindNext,
            "find_prev" => Action::FindPrev,
            "fold_block" => Action::FoldBlock,
            "auto_fold" => Action::AutoFold,
            "filter_lines" => Action::FilterLines,
            "select_prev_block" => Action::SelectPrevBlock,
            "select_next_block" => Action::SelectNextBlock,
            "copy_block" => Action::CopyBlock,
            "copy_output" => Action::CopyOutput,
            "copy_command" => Action::CopyCommand,
            "toggle_input" => Action::ToggleInput,
            "quit" => Action::Quit,
            _ => return None,
        })
    }
}

/// A key with the modifiers that matter for bindings. Left and right ⌥ count the same.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: Key,
    pub cmd: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Chord {
    pub fn of(key: &Key, mods: &Mods) -> Chord {
        let key = match key {
            Key::Char(c) => Key::Char(c.to_lowercase()),
            k => k.clone(),
        };
        Chord { key, cmd: mods.cmd, shift: mods.shift, ctrl: mods.ctrl, alt: mods.alt() }
    }

    /// `cmd+shift+enter`, `ctrl+shift+left`, `cmd+,` …
    pub fn parse(spec: &str) -> Result<Chord, String> {
        let mut c = Chord { key: Key::Other, cmd: false, shift: false, ctrl: false, alt: false };
        let parts: Vec<&str> = spec.split('+').collect();
        // `cmd++` would split into ["cmd", "", ""]: treat a trailing empty part as "+".
        let (mods, key) = match parts.as_slice() {
            [rest @ .., "", ""] => (rest, "+"),
            [rest @ .., k] => (rest, *k),
            [] => return Err("empty key".into()),
        };
        for m in mods {
            match m.trim().to_lowercase().as_str() {
                "cmd" | "super" | "command" | "⌘" => c.cmd = true,
                "shift" | "⇧" => c.shift = true,
                "ctrl" | "control" | "⌃" => c.ctrl = true,
                "alt" | "opt" | "option" | "⌥" => c.alt = true,
                other => return Err(format!("unknown modifier `{other}` in `{spec}`")),
            }
        }
        let k = key.trim().to_lowercase();
        c.key = match k.as_str() {
            "enter" | "return" | "↩" => Key::Enter,
            "tab" => Key::Tab,
            "esc" | "escape" => Key::Escape,
            "space" => Key::Space,
            "backspace" => Key::Backspace,
            "delete" => Key::Delete,
            "left" | "←" => Key::Left,
            "right" | "→" => Key::Right,
            "up" | "↑" => Key::Up,
            "down" | "↓" => Key::Down,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            f if f.len() > 1 && f.starts_with('f') && f[1..].parse::<u8>().is_ok() => Key::F(f[1..].parse().unwrap()),
            s if s.chars().count() == 1 => Key::Char(s.to_string()),
            _ => return Err(format!("unknown key `{key}` in `{spec}`")),
        };
        Ok(c)
    }

    /// Display form for hints: `⌘⇧D`.
    pub fn label(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push('⌃');
        }
        if self.alt {
            s.push('⌥');
        }
        if self.shift {
            s.push('⇧');
        }
        if self.cmd {
            s.push('⌘');
        }
        s.push_str(&match &self.key {
            Key::Char(c) => c.to_uppercase(),
            Key::Enter => "↩".into(),
            Key::Left => "←".into(),
            Key::Right => "→".into(),
            Key::Up => "↑".into(),
            Key::Down => "↓".into(),
            Key::Escape => "Esc".into(),
            k => format!("{k:?}"),
        });
        s
    }
}

/// FEATURES §12.
const DEFAULTS: &[(&str, &str)] = &[
    ("cmd+t", "new_tab"),
    ("cmd+w", "close_pane"),
    ("cmd+[", "prev_tab"),
    ("cmd+]", "next_tab"),
    ("cmd+d", "split_right"),
    ("cmd+shift+d", "split_down"),
    ("cmd+n", "new_pane"),
    ("ctrl+shift+left", "focus_left"),
    ("ctrl+shift+right", "focus_right"),
    ("ctrl+shift+up", "focus_up"),
    ("ctrl+shift+down", "focus_down"),
    ("ctrl+shift+cmd+left", "swap_pane_left"),
    ("ctrl+shift+cmd+right", "swap_pane_right"),
    ("ctrl+shift+cmd+up", "swap_pane_up"),
    ("ctrl+shift+cmd+down", "swap_pane_down"),
    ("cmd+shift+enter", "magnify"),
    ("cmd+m", "magnify"),
    ("cmd+,", "theme_drawer"),
    ("cmd+k", "clear_blocks"),
    ("cmd+f", "search"),
    ("cmd+shift+f", "search_all"),
    ("cmd+g", "find_next"),
    ("cmd+shift+g", "find_prev"),
    ("cmd+.", "fold_block"),
    ("cmd+shift+.", "auto_fold"),
    ("cmd+alt+f", "filter_lines"),
    ("cmd+up", "select_prev_block"),
    ("cmd+down", "select_next_block"),
    ("cmd+j", "toggle_input"),
    ("cmd+=", "font_bigger"),
    ("cmd+shift+=", "font_bigger"),
    ("cmd+-", "font_smaller"),
    ("cmd+0", "font_reset"),
    // Rail buttons without the mouse (the palette will list them all).
    ("cmd+alt+c", "widget_cpu"),
    ("cmd+alt+m", "widget_memory"),
    ("cmd+alt+n", "widget_network"),
    ("cmd+alt+p", "widget_processes"),
    ("cmd+alt+g", "widget_git"),
    ("cmd+alt+o", "widget_clock"),
    ("cmd+alt+e", "widget_files"),
    ("cmd+alt+r", "rename_tab"),
    ("cmd+shift+p", "palette"),
    ("cmd+/", "keys"),
    ("cmd+q", "quit"),
];

#[derive(Clone, Debug)]
pub struct Keymap {
    map: HashMap<Chord, Action>,
}

impl Keymap {
    /// Every chord bound to `action`.
    pub fn bindings(&self, action: &Action) -> Vec<Chord> {
        self.map.iter().filter(|(_, a)| *a == action).map(|(c, _)| c.clone()).collect()
    }

    /// Defaults plus `overrides` (spec → action name, or `"none"` to unbind). Returns
    /// warnings for entries that don't parse.
    pub fn new<'a>(overrides: impl IntoIterator<Item = (&'a String, &'a String)>) -> (Keymap, Vec<String>) {
        let mut map = HashMap::new();
        for (spec, name) in DEFAULTS {
            map.insert(Chord::parse(spec).unwrap(), Action::parse(name).unwrap());
        }
        for n in 1..=9u8 {
            map.insert(Chord::parse(&format!("cmd+{n}")).unwrap(), Action::GotoTab(n));
            map.insert(Chord::parse(&format!("ctrl+shift+{n}")).unwrap(), Action::FocusPane(n));
        }
        let mut warnings = Vec::new();
        for (spec, name) in overrides {
            match Chord::parse(spec) {
                Ok(chord) if name == "none" => {
                    map.remove(&chord);
                }
                Ok(chord) => match Action::parse(name) {
                    Some(a) => {
                        map.insert(chord, a);
                    }
                    None => warnings.push(format!("keys.\"{spec}\": unknown action `{name}`")),
                },
                Err(e) => warnings.push(format!("keys.\"{spec}\": {e}")),
            }
        }
        (Keymap { map }, warnings)
    }

    pub fn lookup(&self, key: &Key, mods: &Mods) -> Option<Action> {
        self.map.get(&Chord::of(key, mods)).copied()
    }

    /// The shortest binding of `action`, for hints in the UI.
    pub fn hint(&self, action: Action) -> Option<String> {
        self.map
            .iter()
            .filter(|(_, a)| **a == action)
            .map(|(c, _)| c.label())
            .min_by_key(|l| (l.chars().count(), l.clone()))
    }
}

impl Default for Keymap {
    fn default() -> Self {
        Keymap::new(std::iter::empty()).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd() -> Mods {
        Mods { cmd: true, ..Default::default() }
    }

    #[test]
    fn defaults_follow_the_spec() {
        let k = Keymap::default();
        assert_eq!(k.lookup(&Key::Char("t".into()), &cmd()), Some(Action::NewTab));
        assert_eq!(k.lookup(&Key::Char("=".into()), &cmd()), Some(Action::FontBigger));
        assert_eq!(k.lookup(&Key::Char("-".into()), &cmd()), Some(Action::FontSmaller));
        assert_eq!(k.lookup(&Key::Char("0".into()), &cmd()), Some(Action::FontReset));
        assert_eq!(k.lookup(&Key::Char("D".into()), &Mods { shift: true, ..cmd() }), Some(Action::SplitDown));
        assert_eq!(k.lookup(&Key::Enter, &Mods { shift: true, ..cmd() }), Some(Action::Magnify));
        assert_eq!(k.lookup(&Key::Char("3".into()), &cmd()), Some(Action::GotoTab(3)));
        let cs = Mods { ctrl: true, shift: true, ..Default::default() };
        assert_eq!(k.lookup(&Key::Left, &cs), Some(Action::Focus(Direction::Left)));
        assert_eq!(k.lookup(&Key::Char("2".into()), &cs), Some(Action::FocusPane(2)));
        assert_eq!(k.lookup(&Key::Char("t".into()), &Mods::default()), None);
        assert_eq!(k.hint(Action::Magnify).as_deref(), Some("⌘M"));
    }

    #[test]
    fn overrides_rebind_and_unbind() {
        let o: Vec<(String, String)> = vec![
            ("cmd+m".into(), "none".into()),
            ("cmd+shift+t".into(), "new_tab".into()),
            ("cmd+x+y".into(), "new_tab".into()),
            ("cmd+j".into(), "fly".into()),
        ];
        let (k, w) = Keymap::new(o.iter().map(|(a, b)| (a, b)));
        assert_eq!(k.lookup(&Key::Char("m".into()), &cmd()), None);
        assert_eq!(k.lookup(&Key::Char("t".into()), &Mods { shift: true, ..cmd() }), Some(Action::NewTab));
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(Chord::parse("cmd++").unwrap().key, Key::Char("+".into()));
        for a in [
            Action::GotoTab(4),
            Action::Focus(Direction::Up),
            Action::ThemeDrawer,
            Action::CopyBlock,
            Action::CopyOutput,
            Action::CopyCommand,
        ] {
            assert_eq!(Action::parse(&a.name()), Some(a));
        }
    }
}
