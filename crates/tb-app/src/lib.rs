//! App state, input routing and timers (ARCHITECTURE §4, §7). Draws nothing: `tb-ui`
//! reads this state to compute a [`Geometry`] and build a Scene.
//!
//! Phase 2: tabs, each a split tree of terminal panes ([`TerminalPane`], which is what
//! Phase 1 was); magnify; the theme drawer; config.toml with hot reload; session restore.

pub mod actions;
pub mod blocks;
pub mod chips;
pub mod field;
pub mod files;
pub mod geom;
pub mod input;
pub mod invoke;
pub mod keyhelp;
pub mod keys;
pub mod layouts;
pub mod manager;
pub mod palette;
pub mod panedrag;
pub mod session;
pub mod tablesort;
pub mod terminal;
pub mod theme_edit;
pub mod view;
pub mod widgets;
pub mod worker;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::field::{Edit, Field};
use tb_config::{Config, ThemeConfig, Tokens};
use tb_editor::History;
use tb_io::Io;
use tb_layout::{Dir, LeafSpec, PaneId, Removed, Tree};
use tb_scene::Rect;
use tb_term::{GridSize, Limits, Palette, Rgb};

pub use actions::{Action, Keymap};
pub use blocks::{AllItem, AllSearch};
pub use geom::{
    AllPart, BlockAction, BlockPart, Geometry, Hit, LinePart, ListGeom, MagnifyGeom, PaneButton, PaneGeom, SearchPart,
};
pub use input::{InputEvent, Key, Mods, MouseButton, MouseKind};
pub use panedrag::{DragView, PaneDrop};
pub use terminal::{Counters, InputMode, TerminalPane};
pub use theme_edit::{ColorField, SliderField, ThemeEditor, ThemeHit};
pub use widgets::{Source, Status as WidgetStatus, WidgetPane};

/// `~/…` for paths under home.
pub fn short_path(p: &Path) -> String {
    let s = p.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && s.starts_with(&home) => format!("~{}", &s[home.len()..]),
        _ => s,
    }
}

/// Wakes the UI thread. The binary wraps winit's `EventLoopProxy` with coalescing.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Cursor blink half-period, and how long after the last input it keeps blinking (§5).
pub const BLINK_INTERVAL: Duration = Duration::from_millis(530);
pub const BLINK_STOP_AFTER: Duration = Duration::from_secs(30);
/// Magnify animation (FEATURES §2: ~340 ms, ease-out).
pub const MAGNIFY_DURATION: Duration = Duration::from_millis(340);
pub(crate) const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const CONFIG_DEBOUNCE: Duration = Duration::from_millis(150);
/// Theme edits are written this long after the last change (a slider drag writes once).
const THEME_WRITE_DELAY: Duration = Duration::from_millis(400);
/// The session file is written this long after a layout change (ARCHITECTURE §12).
const SESSION_SAVE_DELAY: Duration = Duration::from_secs(2);
const TOAST_FOR: Duration = Duration::from_secs(6);
/// Panes don't shrink below this (logical pixels) when dragging a gap.
pub const MIN_PANE: f32 = 80.0;
/// Animation frames are requested this often; the binary's frame cap paces them.
const ANIMATION_TICK: Duration = Duration::from_millis(8);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Magnify {
    pub pane: PaneId,
    pub started: Instant,
    pub closing: bool,
}

impl Magnify {
    /// Eased progress, 0 (in its slot) to 1 (magnified).
    pub fn progress(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.started).as_secs_f32() / MAGNIFY_DURATION.as_secs_f32()).min(1.0);
        let t = if self.closing { 1.0 - t } else { t };
        // Ease-out cubic (close to the demo's cubic-bezier(.2,.9,.25,1)).
        1.0 - (1.0 - t).powi(3)
    }

    pub fn animating(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) < MAGNIFY_DURATION
    }
}

pub struct Tab {
    pub tree: Tree,
    pub focused: PaneId,
    pub magnify: Option<Magnify>,
    /// A name the user gave the tab (double-click it or `rename_tab`); beats the automatic label.
    pub name: Option<String>,
}

/// App-level layers (ARCHITECTURE §7.1): one slot, so "one overlay at a time" (§14.2)
/// holds by construction. The palette, menus and the layouts drawer join in Phase 4.
#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    Theme(ThemeEditor),
    SearchAll(AllSearch),
    /// The keybindings list.
    Keys,
    /// The command palette.
    Palette(palette::Palette),
    /// The layouts drawer.
    Layouts(layouts::LayoutsUi),
    /// The `＋ ▾` menu.
    TabMenu,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub text: String,
    pub error: bool,
    pub until: Instant,
}

enum Drag {
    Gap { index: usize, last: (f32, f32) },
    Slider { field: SliderField, track: Rect },
}

struct Blink {
    on: bool,
    last_input: Instant,
    next_toggle: Instant,
}

impl Blink {
    fn reset(&mut self, now: Instant) {
        self.on = true;
        self.last_input = now;
        self.next_toggle = now + BLINK_INTERVAL;
    }
}

pub struct AppOptions {
    /// Grid size for panes created before the first layout.
    pub grid: GridSize,
    /// config.toml; `None` = defaults, no watching (tests).
    pub config_path: Option<PathBuf>,
    /// Session file to restore from and save to; `None` = neither.
    pub session_path: Option<PathBuf>,
}

pub struct App {
    io: Io,
    wake: Waker,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub panes: HashMap<PaneId, TerminalPane>,
    /// Built-in and plugin widget panes (same split tree, no shell).
    pub widgets: HashMap<PaneId, WidgetPane>,
    /// Installed widget plugins (rail and palette).
    pub plugin_widgets: Vec<tb_plugin::manifest::Plugin>,
    /// Plugins with palette entries (any kind), for the palette.
    pub palette_plugins: Vec<tb_plugin::manifest::Plugin>,
    /// Enabled plugins with a `[block_action]` (the buttons on blocks).
    pub block_plugins: Vec<tb_plugin::manifest::Plugin>,
    deco_rules: std::sync::Arc<Vec<view::DecoRule>>,
    /// Layout templates (from `[layouts.*]`), in name order.
    pub layouts: Vec<layouts::LayoutDef>,
    layout_undo: Option<layouts::LayoutDef>,
    invocations: Vec<invoke::Invocation>,
    inv_seq: u64,
    collector: tb_widgets::Collector,
    kind_due: HashMap<tb_widgets::Kind, Instant>,
    chip_sources: Vec<chips::ChipSource>,
    chip_cache: HashMap<chips::ChipKey, (Option<String>, Instant)>,
    chip_busy: std::collections::HashSet<chips::ChipKey>,
    chip_tx: std::sync::mpsc::Sender<(chips::ChipKey, Option<String>)>,
    chip_rx: Receiver<(chips::ChipKey, Option<String>)>,
    check_tx: std::sync::mpsc::Sender<(String, Vec<(tb_plugin::Tone, String)>)>,
    check_rx: Receiver<(String, Vec<(tb_plugin::Tone, String)>)>,
    git_tx: std::sync::mpsc::Sender<tb_widgets::GitInfo>,
    git_rx: Receiver<tb_widgets::GitInfo>,
    git_busy: bool,
    /// The terminal pane focused last: what the git widget follows, and where plugins `run`.
    last_terminal: PaneId,
    next_id: PaneId,
    pub overlay: Option<Overlay>,
    pub config: Config,
    config_path: Option<PathBuf>,
    _watcher: Option<tb_config::Watcher>,
    config_changed_flag: Arc<AtomicBool>,
    /// The text we last wrote to config.toml (our own write is not a reload).
    last_written: Option<String>,
    /// The binary must re-apply window-level settings (font size, ⌥, fps).
    pub config_changed: bool,
    pub tokens: Tokens,
    pub palette: Arc<Palette>,
    pub keymap: Keymap,
    /// The window has key focus.
    pub focused: bool,
    blink: Blink,
    pub history: History,
    history_rx: Option<Receiver<Vec<String>>>,
    pub counters: Arc<Counters>,
    pub toasts: Vec<Toast>,
    /// The last layout (set by the binary from `tb-ui`).
    pub geometry: Geometry,
    grid: GridSize,
    drag: Option<Drag>,
    /// A pane header is held (and maybe dragged).
    pane_drag: Option<panedrag::PaneDrag>,
    last_click: Option<(Instant, Hit)>,
    renaming: Option<(usize, Field)>,
    pub pointer: (f32, f32),
    held: Option<MouseButton>,
    last_cell: Option<(PaneId, (u16, u16))>,
    home: PathBuf,
    session_path: Option<PathBuf>,
    pub quit: bool,
    session_save_at: Option<Instant>,
    config_reload_at: Option<Instant>,
    /// Plugin files changed (kqueue tree watcher); reload after a debounce.
    plugins_flag: Arc<AtomicBool>,
    plugins_reload_at: Option<Instant>,
    _plugin_watcher: Option<tb_platform::watch::TreeWatcher>,
    theme_write_at: Option<Instant>,
    /// The text size changed from the keyboard: write it to config.toml with the next save.
    font_dirty: bool,
    worker: worker::Worker,
    /// The block under the pointer (its header shows its buttons).
    pub hover: Option<(PaneId, u64)>,
}

/// The ANSI palette for a theme: the "glass night" colours on dark themes, a darker set
/// on light ones; foreground, background and cursor from the theme.
pub fn palette_for(tokens: &Tokens, theme: &ThemeConfig) -> Palette {
    let h = |s: &str| Rgb::hex(s).unwrap();
    let c = |c: tb_config::Color| Rgb::new(c.0[0], c.0[1], c.0[2]);
    let ansi = if tokens.light {
        [
            "#3b3f51", "#c0392b", "#3f8a3a", "#b7791f", "#3a6ea5", "#8a4fb0", "#1f7a8c", "#6b6f80", "#5a5f73",
            "#d0453a", "#4f9a4a", "#c98a2f", "#4a7eb5", "#9a5fc0", "#2f8a9c", "#2b2a27",
        ]
    } else {
        [
            "#1d202f", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6", "#414868",
            "#ff7a93", "#b9f27c", "#ff9e64", "#7da6ff", "#c0a8ff", "#0db9d7", "#d7dae0",
        ]
    };
    let mut a = [Rgb::new(0, 0, 0); 16];
    for (i, s) in ansi.iter().enumerate() {
        a[i] = h(s);
    }
    Palette::new(a, c(theme.foreground), c(theme.pane.tint), c(theme.accent))
}

fn limits_of(c: &Config) -> Limits {
    Limits { pane_bytes: c.pane_scrollback_bytes(), ..Limits::default() }
}

impl App {
    pub fn new(opts: AppOptions, io: Io, wake: Waker) -> io::Result<App> {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let mut toasts = Vec::new();
        let now = Instant::now();
        let mut toast = |text: String, error: bool| toasts.push(Toast { text, error, until: now + TOAST_FOR });

        let (config, last_written) = match &opts.config_path {
            Some(p) => {
                let text = std::fs::read_to_string(p).ok();
                match Config::load(p) {
                    Ok((c, warnings)) => {
                        for w in warnings {
                            log::warn!("config: {w}");
                            toast(format!("config.toml: {w}"), false);
                        }
                        (c, text)
                    }
                    Err(e) => {
                        log::error!("config: {e}");
                        toast(format!("config.toml not loaded (defaults in use): {e}"), true);
                        (Config::default(), text)
                    }
                }
            }
            None => (Config::default(), None),
        };
        let (keymap, warnings) = Keymap::new(&config.keys);
        for w in warnings {
            toast(format!("config.toml: {w}"), false);
        }
        let tokens = Tokens::derive(&config.theme);
        let palette = Arc::new(palette_for(&tokens, &config.theme));

        let flag = Arc::new(AtomicBool::new(false));
        let watcher = opts.config_path.as_ref().and_then(|p| {
            let flag = flag.clone();
            let wake = wake.clone();
            tb_config::Watcher::new(p, move || {
                flag.store(true, Ordering::Release);
                wake();
            })
            .map_err(|e| log::warn!("config hot reload unavailable: {e}"))
            .ok()
        });

        let wake_for_worker = wake.clone();
        let (git_tx, git_rx) = std::sync::mpsc::channel();
        let (check_tx, check_rx) = std::sync::mpsc::channel();
        let (chip_tx, chip_rx) = std::sync::mpsc::channel();
        let plugins_flag = Arc::new(AtomicBool::new(false));
        let plugin_watcher = {
            let (flag, wake) = (plugins_flag.clone(), wake.clone());
            tb_platform::watch::TreeWatcher::new(&tb_plugin::plugins_dir(), move || {
                flag.store(true, Ordering::Release);
                wake();
            })
            .map_err(|e| log::warn!("plugin hot reload unavailable: {e}"))
            .ok()
        };
        let mut app = App {
            io,
            wake,
            tabs: Vec::new(),
            active: 0,
            panes: HashMap::new(),
            widgets: HashMap::new(),
            plugin_widgets: Vec::new(),
            palette_plugins: Vec::new(),
            block_plugins: Vec::new(),
            deco_rules: Default::default(),
            invocations: Vec::new(),
            layouts: Vec::new(),
            layout_undo: None,
            inv_seq: 0,
            collector: tb_widgets::Collector::new(),
            kind_due: HashMap::new(),
            git_tx,
            check_tx,
            check_rx,
            chip_sources: Vec::new(),
            chip_cache: HashMap::new(),
            chip_busy: Default::default(),
            chip_tx,
            chip_rx,
            git_rx,
            git_busy: false,
            last_terminal: 0,
            next_id: 1,
            overlay: None,
            config,
            config_path: opts.config_path,
            _watcher: watcher,
            config_changed_flag: flag,
            last_written,
            config_changed: false,
            tokens,
            palette,
            keymap,
            focused: true,
            blink: Blink { on: true, last_input: now, next_toggle: now + BLINK_INTERVAL },
            history: History::default(),
            history_rx: None,
            counters: Arc::new(Counters::default()),
            toasts,
            geometry: Geometry::default(),
            grid: opts.grid,
            drag: None,
            pane_drag: None,
            last_click: None,
            renaming: None,
            pointer: (0.0, 0.0),
            held: None,
            last_cell: None,
            home,
            session_path: opts.session_path,
            quit: false,
            session_save_at: None,
            config_reload_at: None,
            plugins_flag,
            plugins_reload_at: None,
            _plugin_watcher: plugin_watcher,
            theme_write_at: None,
            font_dirty: false,
            worker: worker::Worker::new(wake_for_worker),
            hover: None,
        };

        app.rescan_plugins();
        app.apply_layouts(true);
        if app.config.general.restore_session
            && let Some(file) = app.session_path.as_deref().and_then(session::load)
        {
            app.restore(&file);
        }
        if app.tabs.is_empty() && !app.config.general.startup_layout.is_empty() {
            // No saved session (or restore is off): the startup layout, if there is one.
            let name = app.config.general.startup_layout.clone();
            if !app.open_layout_named(&name, Some(layouts::OpenIn::NewTab)) {
                app.toast(format!("startup_layout \"{name}\": no such layout"), true);
            }
        }
        if app.tabs.is_empty() {
            let home = app.home.clone();
            let id = app.spawn(&home)?;
            app.tabs.push(Tab { tree: Tree::new(id), focused: id, magnify: None, name: None });
        }
        Ok(app)
    }

    fn restore(&mut self, file: &session::SessionFile) {
        for t in &file.tabs {
            let mut failed = false;
            let tree = Tree::from_spec(&t.root, &mut |leaf: &LeafSpec| {
                match (
                    leaf.kind.as_str(),
                    leaf.widget.as_deref().and_then(tb_widgets::Kind::from_name),
                    leaf.plugin.as_deref(),
                ) {
                    ("widget", Some(k), _) => {
                        let dir = leaf.cwd.as_deref().map(|c| session::expand(c, &self.home));
                        return self.make_widget_in(Source::Builtin(k), dir);
                    }
                    ("plugin", _, Some(n)) => return self.make_widget(Source::Plugin(n.to_string())),
                    ("manager", ..) => return self.make_widget(Source::Manager),
                    _ => {}
                }
                let cwd = leaf.cwd.as_deref().map(|c| session::expand(c, &self.home)).filter(|p| p.is_dir());
                let cwd = cwd.unwrap_or_else(|| self.home.clone());
                match self.spawn(&cwd) {
                    Ok(id) => id,
                    Err(e) => {
                        log::error!("restoring a pane: {e}");
                        failed = true;
                        0
                    }
                }
            });
            let Some(mut tree) = tree else { continue };
            if failed {
                // Drop the panes that failed to spawn (id 0).
                while tree.contains(0) && tree.remove(0) == Removed::Done {}
                if tree.leaves().iter().all(|&p| p == 0) {
                    continue;
                }
            }
            let leaves = tree.leaves();
            let focused = leaves.get(t.focused).copied().unwrap_or(leaves[0]);
            self.tabs.push(Tab { tree, focused, magnify: None, name: t.name.clone().filter(|n| !n.is_empty()) });
        }
        self.active = file.active.min(self.tabs.len().saturating_sub(1));
    }

    fn spawn(&mut self, cwd: &Path) -> io::Result<PaneId> {
        let id = self.next_id;
        self.next_id += 1;
        let ctx = terminal::SpawnCtx {
            io: &self.io,
            wake: &self.wake,
            palette: &self.palette,
            limits: limits_of(&self.config),
            counters: &self.counters,
        };
        let pane = TerminalPane::spawn(id, self.grid, cwd, &ctx)?;
        log::info!("pane {id}: shell pid {}", pane.shell_pid());
        self.panes.insert(id, pane);
        self.sync_block_actions();
        self.last_terminal = id;
        Ok(id)
    }

    // ------------------------------------------------------------ accessors

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn focused_id(&self) -> PaneId {
        self.tab().focused
    }

    /// The focused terminal; when a widget has focus, the terminal focused last.
    /// Panics only if there is no terminal at all; use [`App::terminal_pane`] where that can
    /// happen (a tab can hold only widgets).
    pub fn focused_pane(&self) -> &TerminalPane {
        self.terminal_pane().expect("no terminal pane")
    }

    /// The focused terminal; with a widget focused, the terminal focused last, else any.
    pub fn terminal_pane(&self) -> Option<&TerminalPane> {
        self.panes
            .get(&self.focused_id())
            .or_else(|| self.panes.get(&self.last_terminal))
            .or_else(|| self.tab().tree.leaves().iter().find_map(|id| self.panes.get(id)))
            .or_else(|| self.panes.values().next())
    }

    pub fn focused_pane_mut(&mut self) -> &mut TerminalPane {
        let id = [self.focused_id(), self.last_terminal]
            .into_iter()
            .find(|id| self.panes.contains_key(id))
            .or_else(|| self.panes.keys().next().copied())
            .expect("no terminal pane");
        self.panes.get_mut(&id).unwrap()
    }

    /// `last_terminal` must name a live terminal (or 0 when there is none).
    fn fix_last_terminal(&mut self) {
        if self.panes.contains_key(&self.last_terminal) {
            return;
        }
        let in_tab = self.tab().tree.leaves().into_iter().find(|id| self.panes.contains_key(id));
        self.last_terminal = in_tab.or_else(|| self.panes.keys().next().copied()).unwrap_or(0);
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    /// A tab's label. Its given name if it has one (or what is being typed while it is
    /// renamed); otherwise the title of a terminal in it (the focused one first), then
    /// `+N` for the other panes, e.g. `zsh ~ +2` (FEATURES §17).
    pub fn tab_title(&self, i: usize) -> String {
        if let Some((ri, f)) = &self.renaming
            && *ri == i
        {
            return f.text().to_string();
        }
        let Some(tab) = self.tabs.get(i) else { return String::new() };
        if let Some(n) = tab.name.as_deref().filter(|n| !n.is_empty()) {
            return n.to_string();
        }
        let leaves = tab.tree.leaves();
        let base = if self.panes.contains_key(&tab.focused) {
            self.pane_label(tab.focused)
        } else if let Some(t) = leaves.iter().find(|id| self.panes.contains_key(id)) {
            self.pane_label(*t)
        } else {
            self.widget_tab_title(tab).unwrap_or_default()
        };
        match leaves.len() {
            0 | 1 => base,
            n => format!("{base} +{}", n - 1),
        }
    }

    /// The title of a terminal pane, or its folder.
    fn pane_label(&self, id: PaneId) -> String {
        let Some(p) = self.panes.get(&id) else { return String::new() };
        if let Some(t) = p.title.as_deref().filter(|t| !t.is_empty()) {
            return t.to_string();
        }
        match p.cwd.as_deref() {
            Some(c) if c == self.home => "~".into(),
            Some(c) => c.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()),
            None => "terminal".into(),
        }
    }

    /// The tab being renamed and its text field.
    pub fn renaming(&self) -> Option<(usize, &Field)> {
        self.renaming.as_ref().map(|(i, f)| (*i, f))
    }

    /// Start renaming tab `i`: the field begins with what the tab shows now.
    pub fn start_rename(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.renaming = None;
        let current = self.tabs[i].name.clone().unwrap_or_else(|| {
            let t = self.tab_title(i);
            // Without the `+N` suffix, which is not part of any name.
            match t.rsplit_once(" +") {
                Some((head, n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => head.to_string(),
                _ => t,
            }
        });
        let mut f = Field::new(&current);
        f.select_all();
        self.renaming = Some((i, f));
    }

    /// Finish renaming. `keep`: Enter (an empty name goes back to the automatic label);
    /// otherwise Esc, which drops the edit.
    pub fn end_rename(&mut self, keep: bool) {
        if let Some((i, f)) = self.renaming.take()
            && keep
            && let Some(tab) = self.tabs.get_mut(i)
        {
            let n = f.text().trim();
            tab.name = (!n.is_empty()).then(|| n.to_string());
            self.layout_changed();
        }
    }

    /// Whether the cursor (or the editor's `❯`) is in the visible half of its blink.
    pub fn cursor_on(&self) -> bool {
        !self.focused || self.blink.on
    }

    pub fn magnified(&self) -> Option<PaneId> {
        self.tab().magnify.filter(|m| !m.closing).map(|m| m.pane)
    }

    // ------------------------------------------------------------ layout

    /// Take a new layout from `tb-ui`: resize the visible panes' PTYs.
    pub fn set_geometry(&mut self, g: Geometry) {
        self.widgets_geometry(&g);
        for pg in &g.panes {
            if let Some(p) = self.panes.get_mut(&pg.id) {
                p.resize(pg.grid);
                // The layout resolved any scroll target into a scroll position.
                if let Some(l) = pg.list {
                    p.scroll = l.scroll;
                    p.max_scroll = l.max_scroll;
                    p.ui.sticky = l.sticky;
                    p.ui.scroll_to = None;
                }
            }
        }
        if let Some(pg) = g.panes.first() {
            self.grid = pg.grid;
        }
        self.geometry = g;
    }

    /// After drawing: per-pane scroll range and live-screen origin.
    pub fn after_frame(&mut self, pane: PaneId, max_scroll: f32, screen_origin: Option<(f32, f32)>) {
        if let Some(p) = self.panes.get_mut(&pane) {
            p.max_scroll = max_scroll;
            p.screen_origin = screen_origin;
        }
    }

    fn layout_changed(&mut self) {
        if self.session_path.is_some() {
            self.session_save_at = Some(Instant::now() + SESSION_SAVE_DELAY);
        }
    }

    // ------------------------------------------------------------ actions

    pub fn dispatch(&mut self, action: Action) -> bool {
        // Block and search actions belong to terminal panes (⌘F in widgets comes later).
        let terminal_only = matches!(
            action,
            Action::ClearBlocks
                | Action::Search
                | Action::FindNext
                | Action::FindPrev
                | Action::FoldBlock
                | Action::AutoFold
                | Action::FilterLines
                | Action::SelectPrevBlock
                | Action::SelectNextBlock
                | Action::CopyBlock
                | Action::CopyOutput
                | Action::CopyCommand
                | Action::ToggleInput
                | Action::BlockPlugin(_)
        );
        // ⌘F, ⌘G and ⇧⌘G also work in widget, plugin and manager panes (§14.3).
        let find_in_widget = matches!(action, Action::Search | Action::FindNext | Action::FindPrev)
            && self.widgets.contains_key(&self.focused_id());
        if find_in_widget {
            let id = self.focused_id();
            self.overlay = None;
            return match action {
                Action::Search => self.open_widget_find(id),
                Action::FindNext => self.widget_find_step(id, 1),
                _ => self.widget_find_step(id, -1),
            };
        }
        if terminal_only && !self.panes.contains_key(&self.focused_id()) {
            return false;
        }
        match action {
            Action::Widget(k) => self.open_widget(Source::Builtin(k)),
            Action::WidgetTab(k) => {
                let id = self.make_widget(Source::Builtin(k));
                self.tabs.push(Tab { tree: Tree::new(id), focused: id, magnify: None, name: None });
                self.active = self.tabs.len() - 1;
                self.layout_changed();
            }
            Action::PluginWidget(i) => match self.plugin_widgets.get(i as usize) {
                Some(p) => {
                    let name = p.manifest.name.clone();
                    self.open_widget(Source::Plugin(name));
                }
                None => return false,
            },
            Action::RenameTab => self.start_rename(self.active),
            Action::FontBigger | Action::FontSmaller | Action::FontReset => {
                let cur = self.config.general.font_size;
                let next = match action {
                    Action::FontBigger => cur + 1.0,
                    Action::FontSmaller => cur - 1.0,
                    _ => Config::default().general.font_size,
                }
                .round()
                .clamp(6.0, 48.0);
                // Say what size it is now, like a browser's zoom badge (one toast, replaced).
                let base = Config::default().general.font_size;
                self.toasts.retain(|t| !t.text.starts_with("text size"));
                self.toast(format!("text size {next:.0} pt · {:.0}%", next / base * 100.0), false);
                if next != cur {
                    self.config.general.font_size = next;
                    self.config_changed = true;
                    if self.config_path.is_some() {
                        self.font_dirty = true;
                        self.theme_write_at = Some(Instant::now() + THEME_WRITE_DELAY);
                    }
                }
            }
            Action::NewTab => {
                let cwd = self.focused_cwd();
                match self.spawn(&cwd) {
                    Ok(id) => {
                        self.tabs.push(Tab { tree: Tree::new(id), focused: id, magnify: None, name: None });
                        self.active = self.tabs.len() - 1;
                        self.layout_changed();
                    }
                    Err(e) => self.toast(format!("cannot start a shell: {e}"), true),
                }
            }
            Action::ClosePane => {
                let id = self.focused_id();
                self.close_pane(id);
            }
            Action::PrevTab => self.active = (self.active + self.tabs.len() - 1) % self.tabs.len(),
            Action::NextTab => self.active = (self.active + 1) % self.tabs.len(),
            Action::GotoTab(n) => {
                // ⌘9 is the last tab, as in browsers and Wave.
                let i = if n == 9 { self.tabs.len() - 1 } else { n as usize - 1 };
                if i >= self.tabs.len() {
                    return false;
                }
                self.active = i;
            }
            Action::SplitRight => self.split(Dir::Row),
            Action::SplitDown => self.split(Dir::Col),
            Action::NewPane => {
                let id = self.focused_id();
                let dir = match self.geometry.pane(id) {
                    Some(g) if g.rect.h > g.rect.w => Dir::Col,
                    _ => Dir::Row,
                };
                self.split(dir);
            }
            Action::Focus(d) => {
                if self.magnified().is_some() {
                    return false;
                }
                match tb_layout::neighbor(&self.geometry.placed(), self.focused_id(), d) {
                    Some(p) => self.focus(p),
                    None => return false,
                }
            }
            Action::SwapPane(d) => {
                if self.magnified().is_some() {
                    return false;
                }
                let me = self.focused_id();
                let Some(other) = tb_layout::neighbor(&self.geometry.placed(), me, d) else { return false };
                // The focused pane moves; focus goes with it.
                self.tabs[self.active].tree.swap(me, other);
                self.layout_changed();
            }
            Action::FocusPane(n) => {
                if self.magnified().is_some() {
                    return false;
                }
                match self.tab().tree.leaves().get(n as usize - 1) {
                    Some(&p) => self.focus(p),
                    None => return false,
                }
            }
            Action::Magnify => {
                let id = self.focused_id();
                self.toggle_magnify(id);
            }
            Action::Palette => return self.toggle_palette(),
            Action::PluginManager => self.open_manager(None),
            Action::LayoutsDrawer => {
                self.overlay = match &self.overlay {
                    Some(Overlay::Layouts(_)) => None,
                    _ => Some(Overlay::Layouts(layouts::LayoutsUi::default())),
                };
            }
            Action::BlockPlugin(n) => {
                let id = self.focused_id();
                let block = self.panes.get(&id).and_then(|p| p.ui.current_block(&p.term().session));
                match block {
                    Some(b) => {
                        self.run_block_plugin(id, b, n as usize);
                    }
                    None => self.toast("no block to run it on".into(), false),
                }
            }
            Action::TabMenu => {
                self.overlay = match &self.overlay {
                    Some(Overlay::TabMenu) => None,
                    _ => Some(Overlay::TabMenu),
                };
            }
            Action::Layout(n) => {
                self.open_layout(n as usize, None);
            }
            Action::Keys => {
                self.overlay = match &self.overlay {
                    Some(Overlay::Keys) => None,
                    _ => Some(Overlay::Keys),
                };
            }
            Action::ThemeDrawer => {
                self.overlay = match &self.overlay {
                    Some(Overlay::Theme(_)) => None,
                    _ => Some(Overlay::Theme(ThemeEditor::default())),
                };
            }
            Action::ClearBlocks => {
                self.focused_pane_mut().clear_blocks();
            }
            Action::ToggleInput => return self.focused_pane_mut().toggle_input(),
            Action::Search => {
                let id = self.focused_id();
                self.overlay = None;
                return self.open_search(id);
            }
            Action::SearchAll => return self.toggle_search_all(),
            Action::FindNext | Action::FindPrev => {
                let id = self.focused_id();
                let delta = if action == Action::FindNext { 1 } else { -1 };
                if !self.focused_pane().ui.search.open {
                    return self.open_search(id);
                }
                return self.goto_match(id, delta);
            }
            Action::FoldBlock => {
                let id = self.focused_id();
                return self.fold_current(id);
            }
            Action::AutoFold => {
                let id = self.focused_id();
                return self.toggle_auto_fold(id);
            }
            Action::FilterLines => {
                let id = self.focused_id();
                return self.open_line_filter(id, None);
            }
            Action::SelectPrevBlock | Action::SelectNextBlock => {
                let id = self.focused_id();
                let full = matches!(self.focused_pane().mode, InputMode::FullScreen | InputMode::Classic);
                if full {
                    return false;
                }
                return self.select_block(id, if action == Action::SelectPrevBlock { -1 } else { 1 });
            }
            Action::CopyBlock | Action::CopyOutput | Action::CopyCommand => {
                let id = self.focused_id();
                let block = self.panes.get(&id).and_then(|p| p.ui.current_block(&p.term().session));
                let what = match action {
                    Action::CopyBlock => BlockAction::CopyBlock,
                    Action::CopyOutput => BlockAction::CopyOutput,
                    _ => BlockAction::CopyCommand,
                };
                match block {
                    Some(b) => return self.block_action(id, b, what),
                    None => self.toast("no block to copy".into(), false),
                }
            }
            Action::Quit => self.quit = true,
        }
        true
    }

    fn focused_cwd(&self) -> PathBuf {
        let id = if self.panes.contains_key(&self.focused_id()) { self.focused_id() } else { self.last_terminal };
        self.panes.get(&id).and_then(|p| p.cwd.clone()).unwrap_or_else(|| self.home.clone())
    }

    fn focus(&mut self, pane: PaneId) {
        let t = &mut self.tabs[self.active];
        if t.tree.contains(pane) {
            let was = std::mem::replace(&mut t.focused, pane);
            if self.panes.contains_key(&pane) {
                self.last_terminal = pane;
            }
            // A files widget reads its folder again when it regains focus.
            if was != pane && self.is_files(pane) {
                self.files_focused(pane);
            }
        }
    }

    fn split(&mut self, dir: Dir) {
        let cwd = self.focused_cwd();
        let target = self.focused_id();
        // Splitting a magnified pane restores it first.
        self.tabs[self.active].magnify = None;
        match self.spawn(&cwd) {
            Ok(id) => {
                let t = &mut self.tabs[self.active];
                t.tree.split(target, id, dir);
                t.focused = id;
                self.layout_changed();
            }
            Err(e) => self.toast(format!("cannot start a shell: {e}"), true),
        }
    }

    pub fn toggle_magnify(&mut self, pane: PaneId) {
        let now = Instant::now();
        let t = &mut self.tabs[self.active];
        match t.magnify {
            Some(m) if !m.closing => {
                // Reverse from wherever the animation is.
                let p = m.progress(now);
                let started = now - MAGNIFY_DURATION.mul_f32(1.0 - inverse_ease(p));
                t.magnify = Some(Magnify { pane: m.pane, started, closing: true });
            }
            other => {
                let p = other.map_or(0.0, |m| m.progress(now));
                let started = now - MAGNIFY_DURATION.mul_f32(inverse_ease(p));
                t.focused = pane;
                t.magnify = Some(Magnify { pane, started, closing: false });
            }
        }
    }

    /// Close a pane (⌘W, its ✕, or its shell exited). Its space goes back per
    /// FEATURES §2; the last pane of a tab closes the tab; the last tab quits.
    pub fn close_pane(&mut self, pane: PaneId) {
        let Some(ti) = self.tabs.iter().position(|t| t.tree.contains(pane)) else { return };
        if self.tabs.len() == 1 && self.panes.len() + self.widgets.len() == 1 {
            // The last pane: quit. State stays valid until the window goes away.
            self.quit = true;
            return;
        }
        let t = &mut self.tabs[ti];
        let leaves = t.tree.leaves();
        let idx = leaves.iter().position(|&p| p == pane).unwrap_or(0);
        let heir = t
            .tree
            .split_from(pane)
            .filter(|p| t.tree.contains(*p))
            .or_else(|| if idx > 0 { leaves.get(idx - 1).copied() } else { leaves.get(1).copied() });
        if t.magnify.is_some_and(|m| m.pane == pane) {
            t.magnify = None;
        }
        match t.tree.remove(pane) {
            Removed::Last => {
                self.tabs.remove(ti);
                if self.active > ti || self.active >= self.tabs.len() {
                    self.active = self.active.saturating_sub(1);
                }
            }
            Removed::Done => {
                if t.focused == pane
                    && let Some(h) = heir
                {
                    t.focused = h;
                }
            }
            Removed::NotFound => {}
        }
        self.panes.remove(&pane);
        self.widgets.remove(&pane);
        self.fix_last_terminal();
        self.worker.cancel_pane(pane);
        self.last_cell = None;
        self.layout_changed();
    }

    pub fn close_tab(&mut self, i: usize) {
        self.renaming = None;
        if i >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            self.quit = true;
            return;
        }
        let tab = self.tabs.remove(i);
        for p in tab.tree.leaves() {
            self.panes.remove(&p);
            self.widgets.remove(&p);
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        self.fix_last_terminal();
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.layout_changed();
    }

    fn toast(&mut self, text: String, error: bool) {
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast { text, error, until: Instant::now() + TOAST_FOR });
    }

    // ------------------------------------------------------------ theme

    /// Apply a theme now; write it to config.toml shortly after (if `persist`).
    pub fn set_theme(&mut self, theme: ThemeConfig, persist: bool) {
        let theme = theme.clamped();
        if theme == self.config.theme {
            return;
        }
        self.tokens = Tokens::derive(&theme);
        self.palette = Arc::new(palette_for(&self.tokens, &theme));
        for p in self.panes.values() {
            p.set_palette(self.palette.clone());
        }
        self.config.theme = theme;
        if persist && self.config_path.is_some() {
            self.theme_write_at = Some(Instant::now() + THEME_WRITE_DELAY);
        }
    }

    fn write_theme(&mut self) {
        let Some(path) = self.config_path.clone() else { return };
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let themed = tb_config::with_theme(&old, &self.config.theme).and_then(|t| {
            if std::mem::take(&mut self.font_dirty) {
                tb_config::with_font_size(&t, self.config.general.font_size)
            } else {
                Ok(t)
            }
        });
        match themed {
            Ok(text) => match tb_config::write_atomic(&path, text.as_bytes()) {
                Ok(()) => self.last_written = Some(text),
                Err(e) => self.toast(format!("cannot write {}: {e}", path.display()), true),
            },
            Err(e) => self.toast(format!("config.toml has a syntax error; theme not saved: {e}"), true),
        }
    }

    /// Keyboard use of the theme drawer: Tab / ⇧Tab move between its controls, ←/→ nudge a
    /// slider (⇧ ×10), ↩ / Space press the focused control. None if not consumed.
    fn drawer_key(&mut self, key: &Key, mods: &Mods) -> Option<bool> {
        let Some(Overlay::Theme(ed)) = &self.overlay else { return None };
        if mods.cmd || mods.ctrl || ed.editing.is_some() {
            return None;
        }
        let focus = ed.focus;
        let controls: Vec<(Rect, ThemeHit)> = self
            .geometry
            .hits
            .iter()
            .filter_map(|(r, h)| if let Hit::Theme(t) = h { Some((*r, *t)) } else { None })
            .collect();
        let at = focus.and_then(|f| controls.iter().position(|(_, h)| *h == f));
        match key {
            Key::Tab => {
                if controls.is_empty() {
                    return None;
                }
                let n = controls.len();
                let next = match (at, mods.shift) {
                    (None, false) => 0,
                    (None, true) => n - 1,
                    (Some(i), false) => (i + 1) % n,
                    (Some(i), true) => (i + n - 1) % n,
                };
                if let Some(Overlay::Theme(ed)) = &mut self.overlay {
                    ed.focus = Some(controls[next].1);
                }
                Some(true)
            }
            Key::Left | Key::Right if focus.is_some() => {
                let ThemeHit::Slider(f) = focus? else { return Some(true) };
                let (.., step) = f.range();
                let d = if *key == Key::Right { step } else { -step } * if mods.shift { 10.0 } else { 1.0 };
                let mut theme = self.config.theme.clone();
                let v = f.get(&theme) + d;
                f.set(&mut theme, v);
                theme.mark_edited();
                self.set_theme(theme, true);
                Some(true)
            }
            Key::Enter | Key::Space if focus.is_some() => {
                let (rect, hit) = at.map(|i| controls[i])?;
                match hit {
                    ThemeHit::Slider(_) => Some(true),
                    h => Some(self.theme_hit(h, rect)),
                }
            }
            _ => None,
        }
    }

    fn theme_hit(&mut self, hit: ThemeHit, rect: Rect) -> bool {
        let mut theme = self.config.theme.clone();
        // Clicking anywhere ends colour typing.
        if let Some(Overlay::Theme(ed)) = &mut self.overlay {
            ed.editing = None;
        }
        match hit {
            ThemeHit::Close => self.overlay = None,
            ThemeHit::Preset(i) => {
                if let Some(t) = tb_config::PRESETS.get(i).and_then(|n| tb_config::preset(n)) {
                    // Keep the user's ghost, chrome, drawer and window opacity: presets don't define them.
                    let mut t = ThemeConfig {
                        suggestion_opacity: theme.suggestion_opacity,
                        chrome_text: theme.chrome_text,
                        dim_text: theme.dim_text,
                        drawer_opacity: theme.drawer_opacity,
                        ..t
                    };
                    t.background.opacity = theme.background.opacity;
                    theme = t;
                }
            }
            ThemeHit::Kind(k) => {
                theme.background.kind = k;
                theme.mark_edited();
            }
            ThemeHit::Color(f) => {
                if let Some(Overlay::Theme(ed)) = &mut self.overlay {
                    ed.editing = Some((f, f.get(&theme).to_string()[1..].to_string()));
                }
            }
            ThemeHit::Section(i) => {
                if let Some(Overlay::Theme(ed)) = &mut self.overlay {
                    let c = &mut ed.collapsed[i.min(3)];
                    *c = !*c;
                }
                return true;
            }
            ThemeHit::Slider(f) => {
                self.drag = Some(Drag::Slider { field: f, track: rect });
                f.set_frac(&mut theme, (self.pointer.0 - rect.x) / rect.w.max(1.0));
                theme.mark_edited();
            }
        }
        self.set_theme(theme, true);
        true
    }

    /// Keys while a colour is being typed. Returns None if not consumed.
    fn color_key(&mut self, key: &Key, text: Option<&str>, mods: &Mods) -> Option<bool> {
        let Some(Overlay::Theme(ThemeEditor { editing: Some((field, buf)), .. })) = &mut self.overlay else {
            return None;
        };
        let field = *field;
        if mods.cmd {
            return None;
        }
        match key {
            Key::Escape | Key::Enter | Key::Tab => {
                if let Some(Overlay::Theme(ed)) = &mut self.overlay {
                    ed.editing = None;
                }
                return Some(true);
            }
            Key::Backspace => {
                buf.pop();
            }
            Key::Char(_) => {
                let t = text.unwrap_or_default().trim_start_matches('#');
                for c in t.chars().filter(|c| c.is_ascii_hexdigit()) {
                    if buf.len() < 6 {
                        buf.push(c.to_ascii_lowercase());
                    }
                }
            }
            _ => return Some(false),
        }
        if buf.len() == 6
            && let Some(c) = tb_config::Color::parse(&format!("#{buf}"))
        {
            let mut theme = self.config.theme.clone();
            field.set(&mut theme, c);
            theme.mark_edited();
            self.set_theme(theme, true);
        }
        Some(true)
    }

    // ------------------------------------------------------------ input

    /// Handle one input event. Returns true if the window needs a redraw.
    pub fn handle(&mut self, event: InputEvent) -> bool {
        match event {
            InputEvent::Key { key, text, mods } => {
                let was_off = !self.blink.on;
                self.blink.reset(Instant::now());
                self.key(key, text, mods) || was_off
            }
            InputEvent::Paste(text) => {
                self.blink.reset(Instant::now());
                if let Some(r) = self.paste_to_layer(&text) {
                    return r;
                }
                let (home, history) = (self.home.clone(), &mut self.history);
                let id = self.tabs[self.active].focused;
                self.panes.get_mut(&id).is_some_and(|p| p.paste(text, history, &home))
            }
            InputEvent::Scroll { lines, mods, .. } => self.wheel(lines, mods),
            InputEvent::Mouse { kind, mods, .. } => match kind {
                MouseKind::Press(b) => self.pointer_down(b, mods),
                MouseKind::Release(b) => self.pointer_up(b, mods),
                MouseKind::Move(_) => self.pointer_moved(self.pointer, mods),
            },
            InputEvent::Focus(focused) => {
                self.focused = focused;
                self.blink.reset(Instant::now());
                true
            }
        }
    }

    /// The routing algorithm of ARCHITECTURE §7.3.
    fn key(&mut self, key: Key, text: Option<String>, mods: Mods) -> bool {
        if key == Key::Escape && self.pane_drag_live() {
            return self.cancel_pane_drag();
        }
        // 0. Renaming a tab takes every key.
        if let Some((_, f)) = &mut self.renaming {
            match key {
                Key::Enter => self.end_rename(true),
                Key::Escape => self.end_rename(false),
                _ => {
                    let _ = f.key(&key, text.as_deref(), &mods) != Edit::Ignored;
                }
            }
            return true;
        }
        // 1. The overlay.
        if let Some(r) = self.color_key(&key, text.as_deref(), &mods) {
            return r;
        }
        if let Some(r) = self.all_key(&key, text.as_deref(), &mods) {
            return r;
        }
        if let Some(r) = self.palette_key(&key, text.as_deref(), &mods) {
            return r;
        }
        if let Some(r) = self.layouts_key(&key, &mods) {
            return r;
        }
        if let Some(r) = self.drawer_key(&key, &mods) {
            return r;
        }
        // The keys list is a modal: other plain keys don't reach the pane behind it.
        if matches!(self.overlay, Some(Overlay::Keys)) && key != Key::Escape && !mods.cmd {
            return false;
        }
        if key == Key::Escape && self.overlay.is_some() && !mods.cmd {
            self.overlay = None;
            return true;
        }
        // 2. The keymap.
        if let Some(a) = self.keymap.lookup(&key, &mods) {
            return self.dispatch(a);
        }
        // 3. The focused pane's layers: line filter, search bar, block selection.
        if let Some(r) = self.pane_layer_key(&key, text.as_deref(), &mods) {
            return r;
        }
        // 4. The focused pane.
        let id = self.tabs[self.active].focused;
        if self.widgets.contains_key(&id) {
            if let Some(r) = self.widget_find_key(id, &key, text.as_deref(), &mods) {
                return r;
            }
            return self.widget_key(id, &key, &mods);
        }
        let home = self.home.clone();
        let Some(p) = self.panes.get_mut(&id) else { return false };
        if mods.cmd {
            return p.command_key(&key, &mods, &mut self.history, &home);
        }
        let esc = key == Key::Escape;
        let (handled, redraw) = p.key(key, text, mods, &mut self.history, &home);
        if esc && !handled && self.magnified() == Some(id) {
            self.toggle_magnify(id);
            return true;
        }
        redraw
    }

    fn cell_at(&self, pane: PaneId, (x, y): (f32, f32)) -> Option<(u16, u16)> {
        let p = self.panes.get(&pane)?;
        let (ox, oy) = p.screen_origin?;
        let cell = self.geometry.cell?;
        let (col, row) = ((x - ox) / cell.width, (y - oy) / cell.height);
        let g = p.grid;
        (col >= 0.0 && row >= 0.0 && (col as u16) < g.cols && (row as u16) < g.rows).then_some((col as u16, row as u16))
    }

    fn pane_under(&self, pos: (f32, f32)) -> Option<PaneId> {
        match self.geometry.hit(pos.0, pos.1)?.1 {
            Hit::PaneBody(p)
            | Hit::PaneHeader(p)
            | Hit::PaneButton(p, _)
            | Hit::Block(p, ..)
            | Hit::HiddenRun(p)
            | Hit::Link(p, ..)
            | Hit::Search(p, _)
            | Hit::LineFilter(p, ..)
            | Hit::Gutter(p) => Some(p),
            _ => None,
        }
    }

    pub fn pointer_moved(&mut self, pos: (f32, f32), mods: Mods) -> bool {
        self.pointer = pos;
        if let Some(r) = self.pane_drag_moved(pos) {
            return r;
        }
        match &mut self.drag {
            Some(Drag::Gap { index, last }) => {
                let index = *index;
                let Some(gap) = self.geometry.gaps.get(index).cloned() else { return false };
                let delta = if gap.dir == Dir::Row { pos.0 - last.0 } else { pos.1 - last.1 };
                *last = pos;
                let min = MIN_PANE * self.geometry.scale.max(1.0);
                return self.tabs[self.active].tree.drag_gap(&gap.path, gap.index, delta, gap.span, min);
            }
            Some(Drag::Slider { field, track }) => {
                let (field, track) = (*field, *track);
                let mut theme = self.config.theme.clone();
                field.set_frac(&mut theme, (pos.0 - track.x) / track.w.max(1.0));
                theme.mark_edited();
                self.set_theme(theme, true);
                return true;
            }
            None => {}
        }
        if matches!(self.overlay, Some(Overlay::Palette(_)))
            && let Some((_, Hit::Pal(i))) = self.geometry.hit(pos.0, pos.1)
        {
            return self.palette_hover(i);
        }
        // The hovered block shows its buttons.
        let hover = match self.geometry.hit(pos.0, pos.1) {
            Some((_, Hit::Block(p, b, _))) => Some((p, b)),
            _ => None,
        };
        // Widget panes have hover too (tooltips, highlights, buttons): redraw on every move
        // over one, not at the next sampling tick.
        let over_widget = self.geometry.panes.iter().any(|pg| {
            self.widgets.contains_key(&pg.id)
                && pos.0 >= pg.rect.x
                && pos.1 >= pg.rect.y
                && pos.0 < pg.rect.x + pg.rect.w
                && pos.1 < pg.rect.y + pg.rect.h
        });
        let hover_changed = hover != self.hover || over_widget;
        self.hover = hover;
        // Mouse reporting to the pane under the pointer, when the cell changes.
        let Some(pane) = self.pane_under(pos).filter(|p| *p == self.focused_id()) else { return hover_changed };
        let cell = self.cell_at(pane, pos);
        if cell.is_some() && cell != self.last_cell.filter(|(p, _)| *p == pane).map(|(_, c)| c) {
            self.last_cell = cell.map(|c| (pane, c));
            let held = self.held;
            if let Some(p) = self.panes.get_mut(&pane) {
                return p.mouse(MouseKind::Move(held), cell, mods) || hover_changed;
            }
        }
        hover_changed
    }

    pub fn pointer_down(&mut self, button: MouseButton, mods: Mods) -> bool {
        self.held = Some(button);
        let Some((rect, hit)) = self.geometry.hit(self.pointer.0, self.pointer.1) else { return false };
        let now = Instant::now();
        let double = button == MouseButton::Left
            && self.last_click.as_ref().is_some_and(|(t, h)| now.duration_since(*t) < DOUBLE_CLICK && *h == hit);
        self.last_click = if double { None } else { Some((now, hit.clone())) };
        if button != MouseButton::Left {
            // Right/middle clicks only matter to programs with mouse reporting.
            if let Hit::PaneBody(p) = hit {
                let cell = self.cell_at(p, self.pointer);
                return self.panes.get_mut(&p).is_some_and(|t| t.mouse(MouseKind::Press(button), cell, mods));
            }
            return false;
        }
        // A click anywhere but on the tab being renamed keeps what was typed.
        if let Some((ri, _)) = &self.renaming
            && hit != Hit::Tab(*ri)
        {
            self.end_rename(true);
        }
        // Clicking outside the colour field ends typing in it.
        if let Some(Overlay::Theme(ed)) = &mut self.overlay {
            ed.focus = None;
            if !matches!(hit, Hit::Theme(_)) {
                ed.editing = None;
            }
        }
        if let Some(r) = self.block_hit(&hit, double) {
            return r;
        }
        match hit {
            Hit::Tab(i) => {
                self.active = i.min(self.tabs.len() - 1);
                if double {
                    self.start_rename(i);
                }
                true
            }
            Hit::TabClose(i) => {
                self.close_tab(i);
                true
            }
            Hit::Action(a) => self.dispatch(a),
            Hit::PaneHeader(p) => {
                self.focus(p);
                // A strip is a collapsed widget: a click on it opens it full size.
                if self.geometry.pane(p).is_some_and(|g| g.collapsed) {
                    self.toggle_magnify(p);
                    return true;
                }
                if double {
                    self.toggle_magnify(p);
                } else {
                    self.arm_pane_drag(p);
                }
                true
            }
            Hit::PaneButton(p, PaneButton::Magnify) => {
                self.toggle_magnify(p);
                true
            }
            Hit::PaneButton(p, PaneButton::Close) => {
                self.close_pane(p);
                true
            }
            Hit::PaneBody(p) => {
                if self.focused_id() != p {
                    self.focus(p);
                    return true;
                }
                if let Some(t) = self.panes.get_mut(&p)
                    && t.ui.focus != view::Focus::Editor
                {
                    t.ui.focus = view::Focus::Editor;
                    return true;
                }
                let cell = self.cell_at(p, self.pointer);
                self.panes.get_mut(&p).is_some_and(|t| t.mouse(MouseKind::Press(button), cell, mods))
            }
            Hit::Gap(i) => {
                if double {
                    let Some(gap) = self.geometry.gaps.get(i).cloned() else { return false };
                    let changed = self.tabs[self.active].tree.equalize(&gap.path, gap.index);
                    self.layout_changed();
                    return changed;
                }
                self.drag = Some(Drag::Gap { index: i, last: self.pointer });
                false
            }
            Hit::MagnifyBackdrop => {
                if let Some(p) = self.magnified() {
                    self.toggle_magnify(p);
                }
                true
            }
            Hit::Theme(h) => self.theme_hit(h, rect),
            Hit::Pal(i) => self.palette_run(i),
            Hit::PalBackdrop => {
                self.overlay = None;
                true
            }
            Hit::Layouts(h) => self.layouts_hit(h),
            Hit::Menu(h) => self.menu_hit(h),
            Hit::MenuBackdrop => {
                self.overlay = None;
                true
            }
            Hit::Drawer | Hit::Keys | Hit::PalPanel => true,
            Hit::KeysBackdrop => {
                self.overlay = None;
                true
            }
            Hit::Widget(p, target) => {
                self.focus(p);
                if target.starts_with("__files:") {
                    return self.files_click(p, &target, double) || true;
                }
                self.widget_click(p, &target) || true
            }
            // Handled by `block_hit`.
            _ => false,
        }
    }

    pub fn pointer_up(&mut self, button: MouseButton, mods: Mods) -> bool {
        self.held = None;
        if let Some(r) = self.pane_drag_released() {
            return r;
        }
        match self.drag.take() {
            Some(Drag::Gap { .. }) => {
                self.layout_changed();
                return true;
            }
            Some(Drag::Slider { .. }) => return true,
            None => {}
        }
        let Some(p) = self.pane_under(self.pointer).filter(|p| *p == self.focused_id()) else { return false };
        let cell = self.cell_at(p, self.pointer);
        self.panes.get_mut(&p).is_some_and(|t| t.mouse(MouseKind::Release(button), cell, mods))
    }

    /// Wheel/trackpad: scrolls the pane under the pointer (macOS convention).
    fn wheel(&mut self, lines: f32, mods: Mods) -> bool {
        let Some(p) = self.pane_under(self.pointer).or(Some(self.focused_id())) else { return false };
        if self.widgets.contains_key(&p) {
            let line = self.geometry.small.map_or(20.0, |s| s.height);
            return self.widget_scroll(p, lines * line * 1.5);
        }
        let cell = self.cell_at(p, self.pointer);
        self.panes.get_mut(&p).is_some_and(|t| t.scroll(lines, cell, mods))
    }

    /// The pointer cursor shape for the current position: `Some(dir)` over a gap.
    pub fn resize_cursor(&self) -> Option<Dir> {
        if let Some(Drag::Gap { index, .. }) = &self.drag {
            return self.geometry.gaps.get(*index).map(|g| g.dir);
        }
        match self.geometry.hit(self.pointer.0, self.pointer.1)?.1 {
            Hit::Gap(i) => self.geometry.gaps.get(i).map(|g| g.dir),
            _ => None,
        }
    }

    // ------------------------------------------------------------ IO and timers

    /// Called on wake: collects what the IO thread and the watcher changed. Returns true
    /// if a redraw is due (only for changes in the visible tab).
    pub fn poll(&mut self) -> bool {
        let mut redraw = false;
        if self.config_changed_flag.swap(false, Ordering::AcqRel) {
            self.config_reload_at = Some(Instant::now() + CONFIG_DEBOUNCE);
        }
        if self.plugins_flag.swap(false, Ordering::AcqRel) {
            self.plugins_reload_at = Some(Instant::now() + widgets::PLUGIN_DEBOUNCE);
        }
        // Plugin output and git results wake us: drain them now, not at the next timer.
        redraw |= self.tick_widgets(Instant::now());
        if let Some(rx) = &self.history_rx
            && let Ok(entries) = rx.try_recv()
        {
            self.history.merge_file(entries);
            self.history_rx = None;
        }
        redraw |= self.apply_done();
        let visible: Vec<PaneId> = self.tab().tree.leaves();
        let mut exited = Vec::new();
        let mut layout = false;
        let mut hist = None;
        let mut blocks_changed = false;
        let mut chip_panes = Vec::new();
        for (id, p) in self.panes.iter_mut() {
            let out = p.poll();
            blocks_changed |= out.redraw;
            if out.redraw && visible.contains(id) {
                redraw = true;
            }
            if out.exited {
                exited.push(*id);
            }
            layout |= out.cwd_changed;
            if out.prompt || out.cwd_changed {
                chip_panes.push(*id);
            }
            hist = hist.or(out.hist_file);
        }
        for id in chip_panes {
            self.refresh_chips(id);
        }
        for p in self.panes.values_mut() {
            p.update_decoration_counts();
        }
        redraw |= self.drain_chips();
        if let Some(path) = hist
            && self.history_rx.is_none()
            && self.history.len() < 2
        {
            let (tx, rx) = mpsc::channel();
            let wake = self.wake.clone();
            let spawned = std::thread::Builder::new().name("tb-history".into()).spawn(move || {
                let entries = tb_shell::read_history(&path).unwrap_or_default();
                let _ = tx.send(entries);
                wake();
            });
            if spawned.is_ok() {
                self.history_rx = Some(rx);
            }
        }
        if blocks_changed {
            self.enforce_total_cap();
            self.refresh_searches();
        }
        for id in exited {
            log::info!("pane {id}: shell exited");
            self.close_pane(id);
            redraw = true;
        }
        if layout {
            self.layout_changed();
            redraw = true; // tab titles show cwds
        }
        redraw
    }

    fn reload_config(&mut self) {
        let Some(path) = self.config_path.clone() else { return };
        let text = std::fs::read_to_string(&path).ok();
        if text.is_some() && text == self.last_written {
            return; // our own write
        }
        self.last_written = text;
        match Config::load(&path) {
            Ok((c, warnings)) => {
                for w in warnings {
                    self.toast(format!("config.toml: {w}"), false);
                }
                self.set_theme(c.theme.clone(), false);
                if c.limits != self.config.limits {
                    let l = limits_of(&c);
                    for p in self.panes.values() {
                        p.set_limits(l);
                    }
                }
                if c.general != self.config.general {
                    self.config_changed = true;
                }
                self.config = c;
                self.apply_layouts(true);
                log::info!("config reloaded");
            }
            Err(e) => self.toast(format!("config.toml not reloaded (previous config stays): {e}"), true),
        }
    }

    /// Write the session file now (on quit, and 2 s after a layout change).
    pub fn save_session(&mut self) {
        self.session_save_at = None;
        let Some(path) = self.session_path.clone() else { return };
        let home = self.home.clone();
        let tabs = self
            .tabs
            .iter()
            .map(|t| {
                let leaves = t.tree.leaves();
                session::SessionTab {
                    name: t.name.clone(),
                    focused: leaves.iter().position(|&p| p == t.focused).unwrap_or(0),
                    root: t.tree.to_spec(&mut |id| {
                        if let Some(w) = self.widgets.get(&id) {
                            match &w.source {
                                Source::Builtin(k) => LeafSpec {
                                    kind: "widget".into(),
                                    widget: Some(k.name().into()),
                                    // The files widget's folder.
                                    cwd: w.files.as_ref().map(|f| session::contract(&f.listing.dir, &home)),
                                    ..Default::default()
                                },
                                Source::Plugin(n) => {
                                    LeafSpec { kind: "plugin".into(), plugin: Some(n.clone()), ..Default::default() }
                                }
                                Source::Manager => LeafSpec { kind: "manager".into(), ..Default::default() },
                            }
                        } else {
                            LeafSpec {
                                kind: "terminal".into(),
                                cwd: self
                                    .panes
                                    .get(&id)
                                    .and_then(|p| p.cwd.as_deref())
                                    .map(|c| session::contract(c, &home)),
                                ..Default::default()
                            }
                        }
                    }),
                }
            })
            .collect();
        let file = session::SessionFile { active: self.active, tabs };
        if let Err(e) = session::save(&path, &file) {
            log::warn!("cannot save the session: {e}");
        }
    }

    /// The next time a timer needs the UI thread, if any. `None` = sleep until an event.
    pub fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        let blinking = self.focused && self.blink.last_input.elapsed() < BLINK_STOP_AFTER;
        let blink = (blinking || !self.blink.on).then_some(self.blink.next_toggle);
        let anim = self.tab().magnify.filter(|m| m.animating(now) || m.closing).map(|_| now + ANIMATION_TICK);
        let toast = self.toasts.iter().map(|t| t.until).min();
        let panes = self.panes.values().filter_map(|p| p.next_deadline()).min();
        let widgets = self.widgets_deadline();
        [
            blink,
            anim,
            toast,
            panes,
            widgets,
            self.config_reload_at,
            self.plugins_reload_at,
            self.theme_write_at,
            self.session_save_at,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Run due timers. Returns true if a redraw is due.
    pub fn on_timer(&mut self, now: Instant) -> bool {
        let mut redraw = false;
        for p in self.panes.values_mut() {
            redraw |= p.on_timer(now);
        }
        redraw |= self.tick_widgets(now);
        let before = self.toasts.len();
        self.toasts.retain(|t| t.until > now);
        redraw |= self.toasts.len() != before;
        if self.plugins_reload_at.is_some_and(|t| now >= t) {
            self.plugins_reload_at = None;
            redraw |= self.reload_plugins();
        }
        if self.config_reload_at.is_some_and(|t| now >= t) {
            self.config_reload_at = None;
            self.reload_config();
            redraw = true;
        }
        if self.theme_write_at.is_some_and(|t| now >= t) {
            self.theme_write_at = None;
            self.write_theme();
        }
        if self.session_save_at.is_some_and(|t| now >= t) {
            self.save_session();
        }
        // Magnify animation: a frame per tick; a finished restore clears the state.
        let t = &mut self.tabs[self.active];
        if let Some(m) = t.magnify {
            if m.animating(now) {
                redraw = true;
            } else if m.closing {
                t.magnify = None;
                redraw = true;
            }
        }
        if now >= self.blink.next_toggle {
            let still_blinking = self.focused && now.duration_since(self.blink.last_input) < BLINK_STOP_AFTER;
            if still_blinking {
                self.blink.on = !self.blink.on;
                self.blink.next_toggle = now + BLINK_INTERVAL;
                redraw = true;
            } else if !self.blink.on {
                // Blink stopped: leave the cursor solid.
                self.blink.on = true;
                redraw = true;
            }
        }
        redraw
    }

    /// Quit: write pending files.
    pub fn shutdown(&mut self) {
        if self.theme_write_at.take().is_some() {
            self.write_theme();
        }
        self.save_session();
    }
}

/// Inverse of the ease-out cubic in [`Magnify::progress`].
fn inverse_ease(p: f32) -> f32 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).cbrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnify_reverses_smoothly() {
        for p in [0.0, 0.3, 0.8, 1.0] {
            let t = inverse_ease(p);
            assert!(((1.0 - (1.0 - t).powi(3)) - p).abs() < 1e-4);
        }
        let now = Instant::now();
        let m = Magnify { pane: 1, started: now - MAGNIFY_DURATION, closing: false };
        assert_eq!(m.progress(now), 1.0);
        let m = Magnify { pane: 1, started: now - MAGNIFY_DURATION, closing: true };
        assert_eq!(m.progress(now), 0.0);
    }

    #[test]
    fn palettes_follow_the_theme() {
        let night = tb_config::preset("glass night").unwrap();
        let p = palette_for(&Tokens::derive(&night), &night);
        assert_eq!(p.foreground(), Rgb::hex("#d7dae0").unwrap());
        let paper = tb_config::preset("paper").unwrap();
        let p = palette_for(&Tokens::derive(&paper), &paper);
        assert_eq!(p.foreground(), Rgb::hex("#2b2a27").unwrap());
        assert_eq!(p.get(15), Rgb::hex("#2b2a27").unwrap(), "bright white is dark on light themes");
    }
}
