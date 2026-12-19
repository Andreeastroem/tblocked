//! The files widget (FEATURES §21, issue #16): a directory listing in a widget pane. Click a
//! folder (or ↩ / →) to go in, `..` (or ← / ⌫) to go up; double-click a file (or ↩) to open
//! it in vim in the widget's *connected* terminal pane. Opening another file while that vim
//! runs saves the current one first (`:update`) and then edits the new one in the same vim.
//!
//! Cost: one `read_dir` (≤ `MAX_ENTRIES` entries) when the pane opens, navigates, is refreshed
//! or regains focus. No timer, no watcher, nothing while idle.

use std::path::{Path, PathBuf};

use tb_layout::{Dir, PaneId};
use tb_widgets::files::{self, Listing};

use crate::terminal::InputMode;
use crate::widgets::Source;
use crate::{App, Key, Mods};

/// Per-pane state of a files widget.
#[derive(Clone, Debug, Default)]
pub struct FilesState {
    pub listing: Listing,
    pub selected: usize,
    pub show_hidden: bool,
    /// Bumped with every new listing; part of the item ids (see `files::view`).
    pub generation: u64,
    /// Keep the selection in view at the next layout (set by keys, not by the wheel).
    pub reveal: bool,
    /// When a click last changed the folder: a second click right after it is the rest of
    /// a double-click on a folder, not a click in the new listing.
    pub nav_at: Option<std::time::Instant>,
    /// The terminal pane this widget opens files in, and the command that started the
    /// editor there (to tell whether that editor is still the one running).
    pub conn: Option<(PaneId, String)>,
}

impl FilesState {
    pub fn new(dir: &Path) -> FilesState {
        let mut s = FilesState::default();
        s.load(dir, None);
        s
    }

    /// Read `dir`; select `select` (a name) if it is there, else the first real entry.
    pub fn load(&mut self, dir: &Path, select: Option<&str>) {
        let l = files::read_dir(dir, self.show_hidden, files::MAX_ENTRIES);
        // The ids stay the same while the listing does (a refresh that found no change),
        // so a click that also focused the pane still lands.
        if l != self.listing || self.generation == 0 {
            self.generation += 1;
        }
        self.listing = l;
        let first = self.listing.entries.iter().position(|e| !e.up).unwrap_or(0);
        self.selected = select.and_then(|n| self.listing.index_of(n)).unwrap_or(first);
        self.reveal = true;
    }

    /// Read the same directory again, keeping the selection by name.
    pub fn reload(&mut self) {
        let name = self.listing.entries.get(self.selected).filter(|e| !e.up).map(|e| e.name.clone());
        let dir = self.listing.dir.clone();
        let sel = self.selected;
        self.load(&dir, name.as_deref());
        if name.is_none() {
            self.selected = sel.min(self.listing.entries.len().saturating_sub(1));
        }
    }

    /// The hit id of the selected item (highlighted by the renderer).
    pub fn selected_id(&self) -> String {
        files::item_id(self.generation, self.selected)
    }

    pub fn view(&self) -> tb_plugin::ViewNode {
        files::view(&self.listing, self.generation, self.show_hidden, &crate::short_path(&self.listing.dir))
    }

    fn select(&mut self, i: isize) {
        let n = self.listing.entries.len();
        if n == 0 {
            return;
        }
        self.selected = i.clamp(0, n as isize - 1) as usize;
        self.reveal = true;
    }
}

/// Is `editor` (the first word of `general.editor`) vim or a relative of it?
pub fn vim_like(editor: &str) -> bool {
    let first = editor.split_whitespace().next().unwrap_or("");
    matches!(Path::new(first).file_name().and_then(|n| n.to_str()), Some("vim" | "nvim" | "vi" | "mvim" | "gvim"))
}

/// A path as an argument on vim's command line (`:edit <path>`), like vim's `fnameescape()`:
/// a backslash before each character vim would treat specially. None for paths that can't
/// be typed safely (control characters such as a newline, or not UTF-8).
pub fn vim_escape(path: &Path) -> Option<String> {
    let s = path.to_str()?;
    if s.chars().any(char::is_control) {
        return None;
    }
    let mut out = String::with_capacity(s.len() + 8);
    for (i, c) in s.chars().enumerate() {
        let lead = i == 0 && (c == '+' || c == '>' || (c == '-' && s.len() == 1));
        if lead || " \t*?[{`$\\%#'\"|!<".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    Some(out)
}

/// The keys that make a running vim save its file (if changed) and edit `path` instead.
/// ⌃\ ⌃N reaches Normal mode from any mode (insert, visual, the command line); `:update`
/// writes only a modified buffer, and if it fails (read-only, no name) vim stops at the
/// error and `| edit` does not run, so nothing is lost.
pub fn vim_switch_keys(path: &Path) -> Option<String> {
    Some(format!("\x1c\x0e:update | edit {}\r", vim_escape(path)?))
}

/// The shell command that starts `editor` on `path` (quoted for zsh). A relative path that
/// starts with `-` gets `./` so the editor doesn't read it as an option.
pub fn editor_command(editor: &str, path: &Path) -> Option<String> {
    let s = path.to_str()?;
    if s.chars().any(char::is_control) {
        return None;
    }
    let editor = if editor.trim().is_empty() { "vim" } else { editor.trim() };
    let arg = if s.starts_with('-') { format!("./{s}") } else { s.to_string() };
    Some(format!("{editor} {}", crate::blocks::quote(&arg)))
}

impl App {
    /// The files widget's state for a new pane: the focused terminal's directory (the
    /// terminal focused last when a widget has focus), else home.
    pub(crate) fn new_files_state(&self, dir: Option<PathBuf>) -> FilesState {
        let dir = dir.filter(|d| d.is_dir()).unwrap_or_else(|| self.focused_cwd());
        let dir = if dir.is_dir() { dir } else { self.home.clone() };
        FilesState::new(&dir)
    }

    /// Rebuild a files pane's view after its state changed. True (redraw).
    pub(crate) fn files_changed(&mut self, id: PaneId) -> bool {
        let Some(w) = self.widgets.get_mut(&id) else { return false };
        let Some(f) = &w.files else { return false };
        let v = f.view();
        w.set_view(v, std::time::Instant::now());
        true
    }

    fn files_mut(&mut self, id: PaneId) -> Option<&mut FilesState> {
        self.widgets.get_mut(&id).and_then(|w| w.files.as_mut())
    }

    /// The pane got focus: read its directory again (cheap, and catches files created since).
    pub(crate) fn files_focused(&mut self, id: PaneId) {
        if let Some(f) = self.files_mut(id) {
            f.reload();
            f.reveal = false;
            self.files_changed(id);
        }
    }

    /// A click on the files view: `__files:item:<gen>:<i>`, or one of its buttons.
    pub(crate) fn files_click(&mut self, id: PaneId, target: &str, double: bool) -> bool {
        let Some(rest) = target.strip_prefix("__files:") else { return false };
        match rest {
            "refresh" => {
                if let Some(f) = self.files_mut(id) {
                    f.reload();
                }
            }
            "hidden" => {
                if let Some(f) = self.files_mut(id) {
                    f.show_hidden = !f.show_hidden;
                    f.reload();
                }
            }
            "cwd" => {
                let dir = self
                    .panes
                    .get(&self.last_terminal)
                    .and_then(|p| p.cwd.clone())
                    .unwrap_or_else(|| self.home.clone());
                if let Some(f) = self.files_mut(id) {
                    f.load(&dir, None);
                }
            }
            _ => {
                let Some(item) = rest.strip_prefix("item:") else { return false };
                let Some((generation, i)) = item.split_once(':') else { return false };
                let (Ok(generation), Ok(i)) = (generation.parse::<u64>(), i.parse::<usize>()) else { return false };
                let Some(f) = self.files_mut(id) else { return false };
                if generation != f.generation {
                    return false; // a stale view
                }
                let now = std::time::Instant::now();
                if f.nav_at.take().is_some_and(|t| now.duration_since(t) < crate::DOUBLE_CLICK) {
                    return false; // the second half of a double-click on a folder
                }
                f.selected = i;
                let is_dir = f.listing.entries.get(i).is_some_and(|e| e.dir);
                // A folder opens on a single click; a file on a double-click.
                if is_dir {
                    f.nav_at = Some(now);
                }
                if is_dir || double {
                    return self.files_activate(id);
                }
            }
        }
        self.files_changed(id)
    }

    /// ↩ or a click: go into the selected folder, or open the selected file.
    fn files_activate(&mut self, id: PaneId) -> bool {
        let Some(f) = self.files_mut(id) else { return false };
        let Some(e) = f.listing.entries.get(f.selected).cloned() else { return false };
        let Some(path) = f.listing.path(f.selected) else { return false };
        if e.up {
            return self.files_up(id);
        }
        if e.dir {
            f.load(&path, None);
            return self.files_changed(id);
        }
        self.files_changed(id);
        self.open_in_editor(id, &path)
    }

    fn files_up(&mut self, id: PaneId) -> bool {
        let Some(f) = self.files_mut(id) else { return false };
        let dir = f.listing.dir.clone();
        let Some(parent) = dir.parent() else { return false };
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
        f.load(parent, name.as_deref());
        self.files_changed(id)
    }

    /// Keys in a focused files pane. None: not one of its keys.
    pub(crate) fn files_key(&mut self, id: PaneId, key: &Key, mods: &Mods) -> Option<bool> {
        if mods.cmd || mods.ctrl || mods.alt() {
            return None;
        }
        let page = {
            let line = self.geometry.small.map_or(20.0, |s| (s.height * 1.3).round());
            let body = self.geometry.pane(id).map_or(400.0, |g| g.body.h);
            ((body / (line + 4.0)).floor() as isize - 1).max(1)
        };
        let f = self.files_mut(id)?;
        let sel = f.selected as isize;
        match key {
            Key::Up => f.select(sel - 1),
            Key::Down => f.select(sel + 1),
            Key::Char(c) if c == "k" => f.select(sel - 1),
            Key::Char(c) if c == "j" => f.select(sel + 1),
            Key::PageUp => f.select(sel - page),
            Key::PageDown => f.select(sel + page),
            Key::Home => f.select(0),
            Key::End => f.select(isize::MAX / 2),
            Key::Enter => return Some(self.files_activate(id)),
            Key::Right => {
                let into_dir = f.listing.entries.get(f.selected).is_some_and(|e| e.dir && !e.up);
                return Some(into_dir && self.files_activate(id));
            }
            Key::Left | Key::Backspace => return Some(self.files_up(id)),
            Key::Char(c) if c == "r" => f.reload(),
            Key::Char(c) if c == "." => {
                f.show_hidden = !f.show_hidden;
                f.reload();
            }
            _ => return None,
        }
        Some(self.files_changed(id))
    }

    /// Open `path` in the editor in the widget's connected terminal pane (FEATURES §21):
    /// - the editor it started there is still running: vim saves (`:update`) and edits `path`;
    /// - that pane sits at a prompt: start the editor there again;
    /// - no such pane (never opened, closed, or busy with another command): split a new
    ///   terminal next to the widget and start the editor in it.
    pub(crate) fn open_in_editor(&mut self, widget: PaneId, path: &Path) -> bool {
        let editor = self.config.general.editor.clone();
        let editor = if editor.trim().is_empty() { "vim".to_string() } else { editor };
        if path.to_str().is_none_or(|s| s.chars().any(char::is_control)) {
            self.toast(
                format!("can't open {} in {editor}: unusual characters in its name", crate::short_path(path)),
                true,
            );
            return true;
        }
        let conn = self.widgets.get(&widget).and_then(|w| w.files.as_ref()).and_then(|f| f.conn.clone());
        if let Some((pid, started)) = conn
            && let Some(p) = self.panes.get(&pid)
        {
            let running_ours =
                p.mode == InputMode::Running && p.term().session.live_block().is_some_and(|b| b.command == started);
            if running_ours {
                if !vim_like(&editor) {
                    self.toast(format!("quit {editor} in the connected pane to open another file"), false);
                    return true;
                }
                if let Some(keys) = vim_switch_keys(path) {
                    p.write_pty(keys.as_bytes());
                }
                self.show_pane(pid);
                return true;
            }
            if p.queued_len() > 0 {
                self.toast("the connected pane is still starting".into(), false);
                return true;
            }
            if p.mode == InputMode::Editing && p.integrated() {
                let shown = match p.cwd.as_deref().and_then(|c| path.strip_prefix(c).ok()) {
                    Some(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
                    _ => path.to_path_buf(),
                };
                let Some(cmd) = editor_command(&editor, &shown) else { return false };
                let mut history = std::mem::take(&mut self.history);
                if let Some(p) = self.panes.get_mut(&pid) {
                    p.run_command(&cmd, &mut history);
                }
                self.history = history;
                if let Some(f) = self.files_mut(widget) {
                    f.conn = Some((pid, cmd));
                }
                self.show_pane(pid);
                return true;
            }
            // Busy with something else: leave it alone and open a new pane.
        }
        // A new terminal next to the widget, started in the file's folder.
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.home.clone());
        let name = path.file_name().map(PathBuf::from).unwrap_or_else(|| path.to_path_buf());
        let Some(cmd) = editor_command(&editor, &name) else { return false };
        let Some(ti) = self.tabs.iter().position(|t| t.tree.contains(widget)) else { return false };
        let split_dir = match self.geometry.pane(widget) {
            Some(g) if g.rect.h > g.rect.w => Dir::Col,
            _ => Dir::Row,
        };
        match self.spawn(&dir) {
            Ok(pid) => {
                let mut history = std::mem::take(&mut self.history);
                if let Some(p) = self.panes.get_mut(&pid) {
                    p.run_command(&cmd, &mut history);
                }
                self.history = history;
                let t = &mut self.tabs[ti];
                t.magnify = None;
                t.tree.split(widget, pid, split_dir);
                t.focused = pid;
                self.active = ti;
                if let Some(f) = self.files_mut(widget) {
                    f.conn = Some((pid, cmd));
                }
                self.layout_changed();
            }
            Err(e) => self.toast(format!("cannot start a shell: {e}"), true),
        }
        true
    }

    /// Bring a terminal pane forward: its tab becomes active and it gets focus.
    fn show_pane(&mut self, pid: PaneId) {
        if let Some(ti) = self.tabs.iter().position(|t| t.tree.contains(pid)) {
            self.active = ti;
            let t = &mut self.tabs[ti];
            if t.magnify.is_some_and(|m| m.pane != pid) {
                t.magnify = None;
            }
            t.focused = pid;
            self.last_terminal = pid;
        }
    }

    /// Whether a pane is a files widget.
    pub fn is_files(&self, id: PaneId) -> bool {
        self.widgets.get(&id).is_some_and(|w| w.source == Source::Builtin(tb_widgets::Kind::Files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vim_escape_like_fnameescape() {
        assert_eq!(vim_escape(Path::new("/a/b.rs")).unwrap(), "/a/b.rs");
        assert_eq!(vim_escape(Path::new("/my dir/it's #1 %.txt")).unwrap(), r"/my\ dir/it\'s\ \#1\ \%.txt");
        assert_eq!(vim_escape(Path::new("/x|y!z<w")).unwrap(), r"/x\|y\!z\<w");
        assert_eq!(vim_escape(Path::new("/a$b`c\"d\\e")).unwrap(), r#"/a\$b\`c\"d\\e"#);
        assert_eq!(vim_escape(Path::new("/q?[*{")).unwrap(), r"/q\?\[\*\{");
        assert_eq!(vim_escape(Path::new("+cmd")).unwrap(), r"\+cmd");
        assert_eq!(vim_escape(Path::new("-")).unwrap(), r"\-");
        assert_eq!(vim_escape(Path::new("-x")).unwrap(), "-x");
        assert_eq!(vim_escape(Path::new("/new\nline")), None);
        assert_eq!(vim_escape(Path::new("/esc\x1b")), None);
    }

    #[test]
    fn switch_keys_reach_normal_mode_save_then_edit() {
        let k = vim_switch_keys(Path::new("/p/a b.txt")).unwrap();
        assert_eq!(k, "\x1c\x0e:update | edit /p/a\\ b.txt\r");
        assert!(vim_switch_keys(Path::new("/bad\rname")).is_none());
    }

    #[test]
    fn editor_commands_quote_for_zsh() {
        assert_eq!(editor_command("vim", Path::new("it's.rs")).unwrap(), r"vim 'it'\''s.rs'");
        assert_eq!(editor_command("", Path::new("a b")).unwrap(), "vim 'a b'");
        assert_eq!(editor_command("nvim", Path::new("-rf")).unwrap(), "nvim './-rf'");
        assert_eq!(editor_command("vim", Path::new("/x/$(id)")).unwrap(), "vim '/x/$(id)'");
        assert!(editor_command("vim", Path::new("a\nb")).is_none());
    }

    #[test]
    fn vim_family() {
        assert!(vim_like("vim") && vim_like("/opt/homebrew/bin/nvim -u NONE") && vim_like("vi"));
        assert!(!vim_like("hx") && !vim_like("code -w") && !vim_like(""));
    }

    #[test]
    fn selection_survives_a_reload_and_going_up_selects_the_folder() {
        let d = std::env::temp_dir().join(format!("tb-files-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("b.txt"), "").unwrap();
        let mut s = FilesState::new(&d);
        assert_eq!(s.listing.entries[s.selected].name, "sub", "first real entry, not ..");
        s.selected = s.listing.index_of("b.txt").unwrap();
        std::fs::write(d.join("a.txt"), "").unwrap();
        let g = s.generation;
        s.reload();
        assert_eq!(s.listing.entries[s.selected].name, "b.txt");
        assert!(s.generation > g, "a new file: new ids");
        let g = s.generation;
        s.reload();
        assert_eq!(s.generation, g, "nothing changed: same ids");
        assert!(s.selected_id().starts_with(&format!("__files:item:{}:", s.generation)));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
