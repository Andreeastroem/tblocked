//! The keybinding list of the `keys` modal (FEATURES §12, demo 07's `?` button). The keys
//! shown are the ones in force: defaults plus the user's `[keys]` overrides.

use crate::actions::{Action, Chord, Keymap};
use crate::input::Key;

/// What a row's keys come from.
enum Src {
    /// Actions whose bindings are looked up in the keymap.
    Actions(&'static [&'static str]),
    /// Fixed keys that are not rebindable.
    Fixed(&'static str),
}

const ROWS: &[(Src, &str)] = &[
    (Src::Actions(&["palette"]), "Command palette"),
    (Src::Actions(&["new_tab", "close_pane", "new_pane"]), "New tab · close pane · new terminal pane"),
    (Src::Actions(&["rename_tab"]), "Rename the tab (or double-click it)"),
    (Src::Actions(&["prev_tab", "next_tab"]), "Previous / next tab"),
    (Src::Actions(&["tab_1"]), "Tab 1 … 9 (⌘1 … ⌘9)"),
    (Src::Actions(&["split_right", "split_down"]), "Split right / down"),
    (Src::Actions(&["focus_left", "focus_right", "focus_up", "focus_down"]), "Focus the pane in that direction"),
    (
        Src::Actions(&["swap_pane_left", "swap_pane_right", "swap_pane_up", "swap_pane_down"]),
        "Swap the pane with its neighbour in that direction",
    ),
    (Src::Actions(&["focus_pane_1"]), "Focus pane 1 … 9 (⌃⇧1 … ⌃⇧9)"),
    (Src::Actions(&["magnify"]), "Magnify / restore the pane"),
    (Src::Actions(&["theme_drawer", "keys"]), "Theme drawer · this list"),
    (Src::Actions(&["font_bigger", "font_smaller", "font_reset"]), "Text size: bigger · smaller · reset"),
    (Src::Actions(&["widget_cpu", "widget_memory", "widget_network"]), "Open the cpu · memory · network widget"),
    (Src::Actions(&["widget_processes", "widget_git", "widget_clock"]), "Open the processes · git · clock widget"),
    (Src::Actions(&["widget_files"]), "Open the files widget"),
    (Src::Fixed("↑↓ jk  ↩ →  ← ⌫  r  .  (files)"), "Files: move · open folder or file (vim) · up · refresh · dotfiles"),
    (Src::Actions(&["search"]), "Search this pane"),
    (Src::Actions(&["find_next", "find_prev"]), "Next / previous match"),
    (Src::Fixed("⌥C ⌥R ⌥L"), "In search: case · regex · only matching"),
    (Src::Actions(&["search_all", "filter_lines"]), "Search all panes · filter lines in a block"),
    (Src::Actions(&["fold_block", "auto_fold"]), "Fold the current block · auto-fold on/off"),
    (
        Src::Actions(&["select_prev_block", "select_next_block", "clear_blocks"]),
        "Select previous / next block · clear blocks",
    ),
    (Src::Fixed("↑↓  ↩  Space  ⌘C  Esc"), "Selected block: move · re-run · fold · copy command and output · back"),
    (Src::Actions(&["toggle_input"]), "While a command runs: keys to it ⇄ type the next command"),
    (Src::Fixed("Esc"), "Close the topmost layer; goes to the program while one runs"),
    (Src::Fixed("⌥⌫  ⌘⌫  ⌥←→  ⌘←→  ⇧↩"), "Editor: word / line delete and motion · newline"),
    (Src::Fixed("→  Tab  ↑↓  ⌃C"), "Accept ghost text · complete · history · clear or interrupt"),
    (Src::Fixed("s  (in a widget)"), "Cycle the table's sort column; click a header to sort"),
    (Src::Fixed("Tab  ⇧Tab  ←→  ↩  (theme drawer)"), "Move between controls · nudge a slider (⇧ ×10) · press"),
    (Src::Actions(&["quit"]), "Quit"),
];

fn symbol(k: &Key) -> String {
    match k {
        Key::Char(c) => c.to_uppercase(),
        Key::Enter => "↩".into(),
        Key::Tab => "⇥".into(),
        Key::Backspace => "⌫".into(),
        Key::Escape => "Esc".into(),
        Key::Space => "Space".into(),
        Key::Up => "↑".into(),
        Key::Down => "↓".into(),
        Key::Left => "←".into(),
        Key::Right => "→".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "PgUp".into(),
        Key::PageDown => "PgDn".into(),
        Key::Insert => "Ins".into(),
        Key::Delete => "⌦".into(),
        Key::F(n) => format!("F{n}"),
        Key::Other => "?".into(),
    }
}

/// `⌘⇧D`, `⌃⇧←`: modifiers in the macOS order (⌃⌥⇧⌘), then the key.
pub fn label(c: &Chord) -> String {
    format!(
        "{}{}{}{}{}",
        if c.ctrl { "⌃" } else { "" },
        if c.alt { "⌥" } else { "" },
        if c.shift { "⇧" } else { "" },
        if c.cmd { "⌘" } else { "" },
        symbol(&c.key)
    )
}

/// (keys, what they do), one row each. A row's keys are joined with ` · ` in the order of
/// its actions; an action nobody bound shows `–`.
pub fn rows(keymap: &Keymap) -> Vec<(String, String)> {
    ROWS.iter()
        .map(|(src, what)| {
            let keys = match src {
                Src::Fixed(k) => k.to_string(),
                Src::Actions(names) => names
                    .iter()
                    .map(|n| {
                        let Some(a) = Action::parse(n) else { return "–".to_string() };
                        let mut ls: Vec<String> = keymap.bindings(&a).iter().map(label).collect();
                        ls.sort();
                        // Two chords for one action (⌘⇧↩ and ⌘M): show the shortest.
                        ls.sort_by_key(|l| l.chars().count());
                        ls.first().cloned().unwrap_or_else(|| "–".into())
                    })
                    .collect::<Vec<_>>()
                    .join(" · "),
            };
            (keys, what.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_show_the_keys_in_force() {
        let (k, _) = Keymap::new(std::iter::empty());
        let r = rows(&k);
        assert_eq!(r[0].0, "⇧⌘P");
        assert_eq!(r[1].0, "⌘T · ⌘W · ⌘N");
        let ov = ("cmd+shift+t".to_string(), "new_tab".to_string());
        let (k, _) = Keymap::new([(&ov.0, &ov.1)]);
        assert!(rows(&k)[1].0.contains("⌘T"), "{:?}", rows(&k)[1]);
    }
}
