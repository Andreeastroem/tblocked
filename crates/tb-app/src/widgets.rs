//! Widget panes: built-in widgets and plugin widgets (FEATURES §6, §8; ARCHITECTURE §11, §13).
//!
//! Both kinds show a [`ViewNode`]; `tb-ui` draws it. Costs are paid only for what is visible:
//! a built-in kind is sampled only while a pane of that kind is in the active tab, and a
//! plugin process is paused (SIGSTOP) when its pane is hidden and stopped after 5 minutes.

use std::time::{Duration, Instant};

use tb_layout::{Dir, PaneId};
use tb_plugin::host::{self, Event, Instance};
use tb_plugin::manifest::{Kind as ManifestKind, Plugin, Restart};
use tb_plugin::protocol::{HostMsg, PaneSize, Target, ThemeInfo};
use tb_plugin::{Tone, ViewNode};
use tb_widgets::Kind;

use crate::{App, Tab};

/// A plugin hidden for this long is stopped (its pages stay resident while paused).
pub const IDLE_STOP: Duration = Duration::from_secs(300);
const HELLO_WITHIN: Duration = Duration::from_secs(5);
/// Plugin files change in bursts (editor saves, agents writing several files).
pub const PLUGIN_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Builtin(Kind),
    Plugin(String),
    /// The plugin manager pane.
    Manager,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Not started yet (waiting to become visible).
    Idle,
    Starting,
    Running,
    /// Hidden for too long: stopped; starts again when shown.
    Stopped,
    Crashed(String),
}

/// ⌘F in a widget, plugin or manager pane: the visible text of its view.
#[derive(Clone, Debug, Default)]
pub struct WidgetFind {
    pub field: crate::field::Field,
    pub case: bool,
    pub regex: bool,
    /// Which match (of the runs containing one) is current.
    pub current: usize,
    /// Scroll to the current match at the next layout (the offsets arrive with it).
    pub jump: bool,
}

pub struct WidgetPane {
    /// ⌘F, while open.
    pub find: Option<WidgetFind>,
    pub source: Source,
    /// What is drawn: `raw` with the table sorted and steadied.
    pub view: ViewNode,
    /// The view as the widget or plugin sent it.
    raw: ViewNode,
    /// Table sort chosen by clicking a header (or `s`): column, descending.
    pub sort: Option<crate::tablesort::Sort>,
    /// The plugin manager's state (unused by other panes).
    pub mgr: crate::manager::MgrState,
    /// The files widget's listing and connected pane (files panes only).
    pub files: Option<crate::files::FilesState>,
    /// Keep the view scrolled to its end as it grows (the protocol log).
    pub follow: bool,
    order: Vec<String>,
    ranked_at: Option<Instant>,
    pub scroll: f32,
    pub max_scroll: f32,
    pub status: Status,
    inst: Option<Instance>,
    paused: bool,
    hidden_since: Option<Instant>,
    hello_by: Option<Instant>,
    restarts: u32,
    restart_at: Option<Instant>,
    grid: (u16, u16),
    sent_cwd: Option<String>,
    /// Newest mtime in the plugin's directory when it was started (hot reload compares).
    stamp: Option<std::time::SystemTime>,
}

impl WidgetPane {
    fn new(source: Source) -> WidgetPane {
        let view = match &source {
            Source::Builtin(_) => ViewNode::Text { value: "…".into(), tone: Some(Tone::Dim), size: None },
            Source::Plugin(_) => ViewNode::Text { value: "starting…".into(), tone: Some(Tone::Dim), size: None },
            Source::Manager => ViewNode::Text { value: "…".into(), tone: Some(Tone::Dim), size: None },
        };
        WidgetPane {
            source,
            raw: view.clone(),
            view,
            sort: None,
            find: None,
            mgr: Default::default(),
            files: None,
            follow: false,
            order: Vec::new(),
            ranked_at: None,
            scroll: 0.0,
            max_scroll: 0.0,
            status: Status::Idle,
            inst: None,
            paused: false,
            hidden_since: None,
            hello_by: None,
            restarts: 0,
            restart_at: None,
            grid: (60, 20),
            sent_cwd: None,
            stamp: None,
        }
    }

    /// The id of the highlighted list item (the files widget's selection).
    pub fn selected_item(&self) -> Option<String> {
        self.files.as_ref().map(|f| f.selected_id())
    }

    /// Keep the highlighted item in view at the next layout (then forget it).
    pub fn take_reveal(&mut self) -> bool {
        self.files.as_mut().is_some_and(|f| std::mem::take(&mut f.reveal))
    }

    pub fn name(&self) -> &str {
        match &self.source {
            Source::Builtin(k) => k.name(),
            Source::Plugin(n) => n,
            Source::Manager => "manager",
        }
    }

    /// What to draw: the plugin's view, or the crash report.
    pub fn display_view(&self) -> ViewNode {
        let Status::Crashed(msg) = &self.status else { return self.view.clone() };
        let mut children =
            vec![ViewNode::Text { value: "this plugin stopped".into(), tone: Some(Tone::Err), size: None }];
        for line in msg.lines() {
            children.push(ViewNode::Text { value: line.to_string(), tone: Some(Tone::Dim), size: None });
        }
        children.push(ViewNode::Row {
            children: vec![
                ViewNode::Button { id: "__restart".into(), label: "restart".into() },
                ViewNode::Button { id: "__open_manager".into(), label: "open in manager".into() },
            ],
            gap: None,
        });
        ViewNode::Col { children, gap: None }
    }

    /// Take a new view from the widget or plugin; true if what is drawn changed.
    pub fn set_view(&mut self, raw: ViewNode, now: Instant) -> bool {
        self.raw = raw;
        self.rearrange(now)
    }

    fn rearrange(&mut self, now: Instant) -> bool {
        let mut v = self.raw.clone();
        // Processes start sorted by cpu (column 1); other tables keep their order until clicked.
        let default = matches!(self.source, Source::Builtin(Kind::Processes)).then_some((1, true));
        crate::tablesort::arrange(&mut v, self.sort, default, &mut self.order, &mut self.ranked_at, now);
        let changed = v != self.view;
        self.view = v;
        changed
    }

    /// Sort by column `col`; again on the same column reverses it.
    pub fn sort_by(&mut self, col: usize) {
        let current =
            self.sort.or_else(|| matches!(self.source, Source::Builtin(Kind::Processes)).then_some((1, true)));
        self.sort = Some(match current {
            Some((c, d)) if c == col => (c, !d),
            _ => (col, crate::tablesort::first_direction(&self.raw, col)),
        });
        self.ranked_at = None;
        self.rearrange(Instant::now());
    }

    /// Columns of the view's first table (0 if it has none).
    pub fn table_columns(&self) -> usize {
        fn n(v: &ViewNode) -> Option<usize> {
            match v {
                ViewNode::Table { columns, .. } => Some(columns.len()),
                ViewNode::Col { children, .. } | ViewNode::Row { children, .. } => children.iter().find_map(n),
                _ => None,
            }
        }
        n(&self.raw).unwrap_or(0)
    }

    /// The running process's logs.
    pub fn logs(&self) -> Option<std::sync::Arc<std::sync::Mutex<host::Logs>>> {
        self.inst.as_ref().map(|i| i.logs.clone())
    }

    /// (pid, messages sent, messages received, uptime, restarts) of the running process.
    pub fn process_info(&self) -> Option<(u32, u64, u64, Duration, u32)> {
        let i = self.inst.as_ref()?;
        let l = i.logs.lock().unwrap();
        Some((i.pid, l.sent, l.received, l.started.elapsed(), self.restarts))
    }

    pub fn set_follow(&mut self, on: bool) {
        self.follow = on;
    }

    /// Stop the process. With a reason it stays down (shown as a stopped plugin); without,
    /// it starts again when next visible.
    pub fn stop_with(&mut self, reason: Option<String>) {
        if let Some(i) = self.inst.take() {
            i.stop();
        }
        self.hello_by = None;
        self.restart_at = None;
        self.paused = false;
        self.status = match reason {
            Some(r) => Status::Crashed(r),
            None => Status::Idle,
        };
    }

    pub fn running(&self) -> bool {
        self.inst.is_some()
    }
}

/// Newest modification time of the files in a plugin directory.
pub(crate) fn dir_stamp(dir: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max()
}

impl App {
    /// Plugin files changed: rescan the list, and restart in place every plugin pane whose
    /// directory is newer than when it started (or that could not start before). Returns
    /// true if anything visible changed.
    pub(crate) fn reload_plugins(&mut self) -> bool {
        self.rescan_plugins();
        let dir = tb_plugin::plugins_dir();
        let mut changed = false;
        for w in self.widgets.values_mut() {
            let Source::Plugin(name) = &w.source else { continue };
            let now_stamp = dir_stamp(&dir.join(name));
            let stale = w.stamp != now_stamp || matches!(w.status, Status::Crashed(_)) && w.inst.is_none();
            if stale {
                if let Some(i) = w.inst.take() {
                    i.stop();
                }
                w.status = Status::Idle;
                w.restarts = 0;
                w.restart_at = None;
                w.hello_by = None;
                w.paused = false;
                w.hidden_since = None;
                w.stamp = now_stamp;
                changed = true;
                log::info!("plugin {name}: files changed, restarting");
            }
        }
        changed
    }

    /// Whether a pane is in the active tab (so it shows something).
    pub fn is_visible(&self, id: PaneId) -> bool {
        self.tabs.get(self.active).is_some_and(|t| t.tree.contains(id))
    }

    /// Widget plugins found in the plugins directory, for the rail and the palette.
    pub fn rescan_plugins(&mut self) {
        let all: Vec<Plugin> = tb_plugin::manifest::scan(&tb_plugin::plugins_dir())
            .into_iter()
            .filter_map(|(dir, m)| m.ok().map(|manifest| Plugin { dir, manifest }))
            .collect();
        let all: Vec<Plugin> = all.into_iter().filter(|p| !crate::manager::disabled_marker(&p.dir).exists()).collect();
        self.palette_plugins =
            all.iter().filter(|p| !p.manifest.palette.is_empty() && !p.manifest.command.is_empty()).cloned().collect();
        self.rebuild_chip_sources(&all);
        self.block_plugins = all
            .iter()
            .filter(|p| p.manifest.block_action.is_some() && !p.manifest.command.is_empty())
            .cloned()
            .collect();
        self.deco_rules = std::sync::Arc::new(
            all.iter()
                .flat_map(|p| p.manifest.decoration.iter().map(move |d| (p, d)))
                .filter_map(|(p, d)| {
                    let q = tb_term::search::Query { text: d.regex.clone(), case: true, regex: true };
                    let matcher = tb_term::search::Matcher::new(&q).ok().flatten()?;
                    Some(crate::view::DecoRule {
                        plugin: p.manifest.name.clone(),
                        matcher: std::sync::Arc::new(matcher),
                        open: d.action.is_some(),
                        count: d.count.clone(),
                        tone: d.tone,
                    })
                })
                .collect(),
        );
        self.sync_block_actions();
        self.plugin_widgets = all
            .into_iter()
            .filter(|p| p.manifest.kind == ManifestKind::Widget && !p.manifest.command.is_empty())
            .collect();
    }

    pub fn widget_title(&self, id: PaneId) -> Option<String> {
        let w = self.widgets.get(&id)?;
        Some(match &w.source {
            Source::Manager => "Plugin manager".to_string(),
            Source::Builtin(k) => k.title().to_string(),
            Source::Plugin(n) => self
                .plugin_widgets
                .iter()
                .find(|p| p.manifest.name == *n)
                .map(|p| p.manifest.display_title().to_string())
                .unwrap_or_else(|| n.clone()),
        })
    }

    pub fn widget_icon(&self, id: PaneId) -> String {
        match self.widgets.get(&id).map(|w| &w.source) {
            Some(Source::Builtin(k)) => k.icon().to_string(),
            Some(Source::Manager) => "⬡".to_string(),
            Some(Source::Plugin(n)) => self
                .plugin_widgets
                .iter()
                .find(|p| p.manifest.name == *n)
                .map_or("◇".into(), |p| p.manifest.icon_glyph()),
            None => "◇".into(),
        }
    }

    /// Open a widget as a new pane, split along the focused pane's longer side.
    pub fn open_widget(&mut self, source: Source) {
        let target = self.focused_id();
        let dir = match self.geometry.pane(target) {
            Some(g) if g.rect.h > g.rect.w => Dir::Col,
            _ => Dir::Row,
        };
        self.add_widget(source, target, dir);
    }

    pub(crate) fn add_widget(&mut self, source: Source, target: PaneId, dir: Dir) {
        let id = self.next_id;
        self.next_id += 1;
        self.widgets.insert(id, self.new_widget_pane(source, None));
        let t = &mut self.tabs[self.active];
        t.magnify = None;
        t.tree.split(target, id, dir);
        t.focused = id;
        self.layout_changed();
    }

    /// A widget pane for session restore and layouts (not in any tree yet).
    pub(crate) fn make_widget(&mut self, source: Source) -> PaneId {
        self.make_widget_in(source, None)
    }

    /// Same, with a folder for a files widget (session restore, layouts).
    pub(crate) fn make_widget_in(&mut self, source: Source, dir: Option<std::path::PathBuf>) -> PaneId {
        let id = self.next_id;
        self.next_id += 1;
        let w = self.new_widget_pane(source, dir);
        self.widgets.insert(id, w);
        id
    }

    fn new_widget_pane(&self, source: Source, dir: Option<std::path::PathBuf>) -> WidgetPane {
        let files = source == Source::Builtin(Kind::Files);
        let mut w = WidgetPane::new(source);
        if files {
            let f = self.new_files_state(dir);
            w.set_view(f.view(), Instant::now());
            w.files = Some(f);
        }
        w
    }

    pub fn widget_scroll(&mut self, id: PaneId, delta_px: f32) -> bool {
        let Some(w) = self.widgets.get_mut(&id) else { return false };
        let before = w.scroll;
        w.scroll = (w.scroll - delta_px).clamp(0.0, w.max_scroll);
        if w.follow {
            // Scrolling up leaves the tail; scrolling back to the end follows it again.
            w.follow = w.scroll >= w.max_scroll - 1.0;
        }
        w.scroll != before
    }

    /// The geometry changed: remember each widget's size and tell plugins.
    pub(crate) fn widgets_geometry(&mut self, g: &crate::Geometry) {
        for pg in &g.panes {
            let Some(w) = self.widgets.get_mut(&pg.id) else { continue };
            w.max_scroll = (pg.view_height - pg.body.h).max(0.0);
            w.scroll = if w.follow { w.max_scroll } else { w.scroll.clamp(0.0, w.max_scroll) };
            // The files widget: keep the selection in view after a key moved it.
            if w.take_reveal()
                && let Some((top, h)) = pg.selected
            {
                if top < w.scroll {
                    w.scroll = top;
                } else if top + h > w.scroll + pg.body.h {
                    w.scroll = top + h - pg.body.h;
                }
                w.scroll = w.scroll.clamp(0.0, w.max_scroll);
            }
            if let Some(f) = &mut w.find
                && f.jump
            {
                f.jump = false;
                if !pg.finds.is_empty() {
                    let off = pg.finds[f.current.min(pg.finds.len() - 1)];
                    w.scroll = (off - pg.body.h / 3.0).clamp(0.0, w.max_scroll);
                    w.follow = false;
                }
            }
            let size = (pg.grid.cols, pg.grid.rows);
            if size != w.grid {
                w.grid = size;
                if let Some(i) = &w.inst {
                    i.send(&HostMsg::Resize { pane: PaneSize { cols: size.0, rows: size.1 } });
                }
            }
        }
    }

    /// A click on a button, list item or table action in a widget pane.
    pub fn widget_click(&mut self, id: PaneId, target: &str) -> bool {
        if let Some(act) = target.strip_prefix("__find:") {
            return self.widget_find_click(id, act);
        }
        if target.starts_with("__mgr_") {
            return self.manager_click(id, target);
        }
        if target == "__open_manager" {
            let name = self.widgets.get(&id).map(|w| w.name().to_string());
            self.open_manager(name.as_deref());
            return true;
        }
        let Some(w) = self.widgets.get_mut(&id) else { return false };
        if let Some(col) = target.strip_prefix("__sort#").and_then(|c| c.parse::<usize>().ok()) {
            w.sort_by(col);
            return true;
        }
        if target == "__restart" {
            w.restarts = 0;
            w.restart_at = Some(Instant::now());
            return true;
        }
        let (target, row) = match target.split_once('#') {
            Some((t, r)) => (t, r.parse::<u64>().ok()),
            None => (target, None),
        };
        if let Some(i) = &w.inst {
            let data = row.map(|r| serde_json::json!({ "row": r })).unwrap_or_default();
            i.send(&HostMsg::Event { event: "click".into(), target: Some(target.into()), data });
        }
        false
    }

    // ------------------------------------------------------------ timers

    /// Earliest time a widget needs the UI thread.
    pub(crate) fn widgets_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        let mut best: Option<Instant> = None;
        let mut min = |t: Instant| best = Some(best.map_or(t, |b| b.min(t)));
        for (id, w) in &self.widgets {
            let visible = self.is_visible(*id);
            match &w.source {
                Source::Builtin(k) if visible && k.sampled() => min(self.kind_due.get(k).copied().unwrap_or(now)),
                Source::Plugin(_) => {
                    if let Some(t) = w.restart_at
                        && visible
                    {
                        min(t);
                    }
                    if let Some(t) = w.hello_by {
                        min(t);
                    }
                    if let Some(t) = w.hidden_since.filter(|_| w.paused) {
                        min(t + IDLE_STOP);
                    }
                    if visible && w.inst.is_none() && matches!(w.status, Status::Idle | Status::Stopped) {
                        min(now);
                    }
                }
                _ => {}
            }
        }
        if let Some(t) = self.invocations_deadline() {
            min(t);
        }
        if let Some(t) = self.managers_deadline() {
            min(t);
        }
        best
    }

    /// Run what is due. Returns true if a redraw is needed.
    pub(crate) fn tick_widgets(&mut self, now: Instant) -> bool {
        let mut redraw = self.drive_invocations(now) | self.tick_managers(now);
        if self.widgets.is_empty() {
            return redraw;
        }

        // Built-in kinds: sample each visible kind once, however many panes show it.
        let mut kinds: Vec<Kind> = self
            .widgets
            .iter()
            .filter(|(id, _)| self.is_visible(**id))
            .filter_map(|(_, w)| if let Source::Builtin(k) = w.source { Some(k) } else { None })
            .filter(|k| k.sampled())
            .collect();
        kinds.sort_by_key(|k| k.name());
        kinds.dedup();
        for k in kinds {
            if now < self.kind_due.get(&k).copied().unwrap_or(now) {
                continue;
            }
            if k == Kind::Git {
                if !self.git_busy {
                    self.git_busy = true;
                    let cwd = self
                        .panes
                        .get(&self.last_terminal)
                        .and_then(|p| p.cwd.clone())
                        .unwrap_or_else(|| self.home.clone());
                    let (tx, wake) = (self.git_tx.clone(), self.wake.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(tb_widgets::git_status(&cwd));
                        wake();
                    });
                }
            } else {
                self.collector.sample(k);
                redraw |= self.refresh_views(k);
            }
            self.kind_due.insert(k, now + k.interval());
        }
        while let Ok(g) = self.git_rx.try_recv() {
            self.git_busy = false;
            self.collector.git = Some(g);
            redraw |= self.refresh_views(Kind::Git);
        }

        redraw | self.drive_plugins(now)
    }

    fn refresh_views(&mut self, k: Kind) -> bool {
        let view = self.collector.view(k);
        let mut changed = false;
        for w in self.widgets.values_mut() {
            if w.source == Source::Builtin(k) {
                changed |= w.set_view(view.clone(), Instant::now());
            }
        }
        changed
    }

    // ------------------------------------------------------------ plugins

    fn drive_plugins(&mut self, now: Instant) -> bool {
        let ids: Vec<PaneId> =
            self.widgets.iter().filter(|(_, w)| matches!(w.source, Source::Plugin(_))).map(|(i, _)| *i).collect();
        let mut redraw = false;
        for id in ids {
            redraw |= self.drain_plugin(id, now);
            let visible = self.is_visible(id);
            let cwd = self.panes.get(&self.last_terminal).and_then(|p| p.cwd.as_ref()).map(|c| c.display().to_string());
            let Some(w) = self.widgets.get_mut(&id) else { continue };
            if w.hello_by.is_some_and(|t| now >= t) {
                w.hello_by = None;
                if let Some(i) = w.inst.take() {
                    i.stop();
                }
                w.status = Status::Crashed("no hello within 5 s of starting: read the init line from stdin and answer {\"type\":\"hello\",\"protocol\":1}".into());
                redraw = true;
            }
            if visible {
                if let Some(i) = &w.inst {
                    if w.paused {
                        i.resume();
                        w.paused = false;
                        w.hidden_since = None;
                    }
                    if w.sent_cwd != cwd && w.status == Status::Running {
                        w.sent_cwd = cwd.clone();
                        i.send(&HostMsg::Context { cwd: cwd.clone(), git: None });
                    }
                } else {
                    let due = match (&w.status, w.restart_at) {
                        (Status::Idle | Status::Stopped, _) => true,
                        (Status::Crashed(_), Some(t)) => now >= t,
                        _ => false,
                    };
                    if due {
                        self.start_plugin(id, now);
                        redraw = true;
                    }
                }
            } else if let Some(i) = &w.inst {
                if !w.paused {
                    i.pause();
                    w.paused = true;
                    w.hidden_since = Some(now);
                } else if w.hidden_since.is_some_and(|t| now.duration_since(t) >= IDLE_STOP) {
                    w.inst = None; // drop: SIGTERM, SIGKILL after 2 s
                    w.paused = false;
                    w.hidden_since = None;
                    w.status = Status::Stopped;
                }
            }
        }
        redraw
    }

    /// Restart a plugin pane's process now.
    pub(crate) fn restart_plugin_pane(&mut self, id: PaneId) {
        if let Some(w) = self.widgets.get_mut(&id) {
            w.stop_with(None);
            w.restarts = 0;
        }
    }

    fn start_plugin(&mut self, id: PaneId, now: Instant) {
        let theme_dark = !self.tokens.light;
        let wake = self.wake.clone();
        let Some(w) = self.widgets.get_mut(&id) else { return };
        let Source::Plugin(name) = w.source.clone() else { return };
        w.restart_at = None;
        if crate::manager::disabled_marker(&tb_plugin::plugins_dir().join(&name)).exists() {
            w.status = Status::Crashed("disabled in the plugin manager (enable it there)".into());
            return;
        }
        let plugin = match tb_plugin::manifest::load(&tb_plugin::plugins_dir(), &name) {
            Ok(p) => p,
            Err(e) => {
                w.status = Status::Crashed(e);
                return;
            }
        };
        let init = HostMsg::Init {
            protocol: 1,
            pane: PaneSize { cols: w.grid.0, rows: w.grid.1 },
            theme: ThemeInfo { dark: theme_dark },
            config: serde_json::to_value(&plugin.manifest.config).unwrap_or_default(),
        };
        match Instance::spawn_notify(&plugin, &init, Some(wake)) {
            Ok(i) => {
                w.inst = Some(i);
                w.status = Status::Starting;
                w.hello_by = Some(now + HELLO_WITHIN);
                w.sent_cwd = None;
                w.paused = false;
                w.stamp = dir_stamp(&plugin.dir);
            }
            Err(e) => w.status = Status::Crashed(format!("cannot start `{}`: {e}", plugin.manifest.command.join(" "))),
        }
    }

    /// What a plugin message that is not about its view does: toast, run in the terminal
    /// focused last, open a URL, log. Shared by widget panes and palette invocations (the
    /// host already dropped what the manifest does not allow). True if a redraw is due.
    pub(crate) fn plugin_effect(&mut self, name: &str, ev: Event) -> bool {
        let mut redraw = false;
        match ev {
            Event::Notify(text) => {
                self.toast(format!("{name}: {text}"), false);
                redraw = true;
            }
            Event::Run(cmd) => {
                let mut history = std::mem::take(&mut self.history);
                if let Some(p) = self.panes.get_mut(&self.last_terminal) {
                    p.run_command(&cmd, &mut history);
                }
                self.history = history;
                redraw = true;
            }
            Event::OpenUrl(url) => {
                if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
                    tb_platform::open::open_url(&url);
                } else {
                    self.toast(format!("{name}: refused to open \"{url}\" (only http, https and mailto)"), true);
                    redraw = true;
                }
            }
            Event::Log { level, msg } => {
                use tb_plugin::protocol::Level;
                match level {
                    Level::Error => log::error!("plugin {name}: {msg}"),
                    Level::Warn => log::warn!("plugin {name}: {msg}"),
                    _ => log::info!("plugin {name}: {msg}"),
                }
            }
            Event::Denied { kind, fix } => {
                self.toast(format!("{name}: `{kind}` denied. {}", fix.replace('\n', " ")), true);
                redraw = true;
            }
            Event::Invalid { problems, .. } => {
                if let Some(p) = problems.first() {
                    self.toast(format!("{name}: invalid message at {}: {}", p.path, p.error), true);
                    redraw = true;
                }
            }
            _ => {}
        }
        redraw
    }

    fn drain_plugin(&mut self, id: PaneId, now: Instant) -> bool {
        let Some(w) = self.widgets.get_mut(&id) else { return false };
        let Some(inst) = &w.inst else { return false };
        let events: Vec<Event> = inst.events.try_iter().collect();
        if events.is_empty() {
            return false;
        }
        let name = w.name().to_string();
        let mut redraw = false;
        for ev in events {
            match ev {
                Event::Hello => {
                    if let Some(w) = self.widgets.get_mut(&id) {
                        w.status = Status::Running;
                        w.hello_by = None;
                    }
                    redraw = true;
                }
                Event::Render { view, target } => {
                    if target == Target::Pane
                        && let Some(w) = self.widgets.get_mut(&id)
                    {
                        redraw |= w.set_view(view, Instant::now());
                    }
                }
                Event::Choices(_) => {} // only palette invocations ask for choices
                ev @ (Event::Notify(_)
                | Event::Run(_)
                | Event::OpenUrl(_)
                | Event::Log { .. }
                | Event::Denied { .. }
                | Event::Invalid { .. }) => redraw |= self.plugin_effect(&name, ev),
                Event::Exited { code, signal, ran } => {
                    let Some(w) = self.widgets.get_mut(&id) else { continue };
                    let stderr =
                        w.inst.as_ref().map(|i| i.logs.lock().unwrap().stderr.last(4).join("\n")).unwrap_or_default();
                    let policy = w.inst.as_ref().map(|i| i.plugin.manifest.restart).unwrap_or(Restart::Never);
                    w.inst = None;
                    w.hello_by = None;
                    if ran > Duration::from_secs(60) {
                        w.restarts = 0;
                    }
                    let mut msg = format!(
                        "exited with {} after {:.0}s",
                        code.map(|c| c.to_string()).or(signal.map(|s| format!("signal {s}"))).unwrap_or_default(),
                        ran.as_secs_f64()
                    );
                    if !stderr.is_empty() {
                        msg += &format!("\n{stderr}");
                    }
                    if host::should_restart(policy, code == Some(0)) {
                        let after = host::backoff(w.restarts);
                        w.restarts += 1;
                        w.restart_at = Some(now + after);
                        msg += &format!("\nrestarting in {}s", after.as_secs());
                    }
                    w.status = Status::Crashed(msg);
                    redraw = true;
                }
            }
        }
        redraw
    }

    /// ⌘F in a widget pane (`Action::Search`): open the bar, or select its text.
    pub fn open_widget_find(&mut self, id: PaneId) -> bool {
        let Some(w) = self.widgets.get_mut(&id) else { return false };
        match &mut w.find {
            Some(f) => f.field.select_all(),
            None => {
                let mut f = WidgetFind::default();
                f.field.select_all();
                w.find = Some(f);
            }
        }
        true
    }

    /// ↩ / ⇧↩ / ⌘G / ⇧⌘G: the next or previous match.
    pub fn widget_find_step(&mut self, id: PaneId, delta: i32) -> bool {
        let n = self.geometry.pane(id).map_or(0, |g| g.finds.len());
        let Some(f) = self.widgets.get_mut(&id).and_then(|w| w.find.as_mut()) else { return false };
        if n > 0 {
            f.current = ((f.current as i64 + delta as i64).rem_euclid(n as i64)) as usize;
            f.jump = true;
        }
        true
    }

    fn widget_find_click(&mut self, id: PaneId, act: &str) -> bool {
        match act {
            "next" => return self.widget_find_step(id, 1),
            "prev" => return self.widget_find_step(id, -1),
            "close" => {
                if let Some(w) = self.widgets.get_mut(&id) {
                    w.find = None;
                }
            }
            "case" | "regex" => {
                if let Some(f) = self.widgets.get_mut(&id).and_then(|w| w.find.as_mut()) {
                    if act == "case" {
                        f.case = !f.case
                    } else {
                        f.regex = !f.regex
                    }
                    f.current = 0;
                    f.jump = true;
                }
            }
            _ => {}
        }
        true
    }

    /// Keys while a widget pane's find bar is open. None: not consumed.
    pub(crate) fn widget_find_key(
        &mut self,
        id: PaneId,
        key: &crate::Key,
        text: Option<&str>,
        mods: &crate::Mods,
    ) -> Option<bool> {
        use crate::Key;
        use crate::field::Edit;
        let f = self.widgets.get_mut(&id)?.find.as_mut()?;
        match key {
            Key::Escape if !mods.cmd => {
                self.widgets.get_mut(&id)?.find = None;
                return Some(true);
            }
            Key::Enter => return Some(self.widget_find_step(id, if mods.shift { -1 } else { 1 })),
            _ => {}
        }
        match f.field.key(key, text, mods) {
            Edit::Changed => {
                f.current = 0;
                f.jump = true;
                Some(true)
            }
            Edit::Moved => Some(true),
            // ⌘ keys go on to the keymap; the rest stays in the bar.
            Edit::Ignored if mods.cmd => None,
            Edit::Ignored => Some(false),
        }
    }

    /// Keys in a focused widget pane: scrolling, and Esc restores a magnified pane.
    pub(crate) fn widget_key(&mut self, id: PaneId, key: &crate::Key, mods: &crate::Mods) -> bool {
        use crate::Key;
        if mods.cmd {
            return false;
        }
        if let Some(r) = self.files_key(id, key, mods) {
            return r;
        }
        let line = self.geometry.small.map_or(20.0, |s| s.height);
        match key {
            Key::Escape if self.magnified() == Some(id) => {
                self.toggle_magnify(id);
                true
            }
            Key::Char(c) if c == "s" && !mods.ctrl && !mods.alt() => {
                // `s` cycles the sort column of the widget's table.
                let cols = self.widgets.get(&id).map_or(0, |w| w.table_columns());
                if cols == 0 {
                    return false;
                }
                if let Some(w) = self.widgets.get_mut(&id) {
                    let next = w.sort.map_or(1, |(c, _)| (c + 1) % cols);
                    w.sort_by(next);
                }
                true
            }
            Key::Up => self.widget_scroll(id, line),
            Key::Down => self.widget_scroll(id, -line),
            Key::PageUp => self.widget_scroll(id, line * 10.0),
            Key::PageDown => self.widget_scroll(id, -line * 10.0),
            _ => false,
        }
    }

    /// Tab title for a focused widget pane.
    pub(crate) fn widget_tab_title(&self, tab: &Tab) -> Option<String> {
        self.widget_title(tab.focused)
    }
}
