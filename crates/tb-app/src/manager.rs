//! The plugin manager pane (FEATURES §8.5): the installed plugins with status dots, and per
//! plugin Overview, `plugin.toml`, Source and a live Protocol log. It is a widget pane whose
//! body is a view built here; `tb-ui` draws the plugin list and the tab strip around it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tb_layout::PaneId;
use tb_plugin::manifest::{Kind as ManifestKind, Manifest};
use tb_plugin::{Tone, ViewNode};

use crate::App;
use crate::widgets::{Source, Status};

pub const REFRESH: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MgrTab {
    #[default]
    Overview,
    Toml,
    Source,
    Protocol,
}

impl MgrTab {
    pub const ALL: [MgrTab; 4] = [MgrTab::Overview, MgrTab::Toml, MgrTab::Source, MgrTab::Protocol];

    pub fn id(self) -> &'static str {
        match self {
            MgrTab::Overview => "overview",
            MgrTab::Toml => "plugin.toml",
            MgrTab::Source => "source",
            MgrTab::Protocol => "protocol",
        }
    }

    pub fn from_id(s: &str) -> Option<MgrTab> {
        MgrTab::ALL.into_iter().find(|t| t.id() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    Ok,
    Err,
    Dim,
}

/// One row of the plugin list.
#[derive(Clone, Debug, PartialEq)]
pub struct MgrItem {
    pub name: String,
    pub icon: String,
    pub sub: String,
    pub dot: Dot,
}

/// A manager pane's own state.
/// Result lines of `run check` (None while it runs).
type CheckLines = Option<Vec<(Tone, String)>>;

#[derive(Clone, Debug, Default)]
pub struct MgrState {
    pub sel: Option<String>,
    pub tab: MgrTab,
    pub items: Vec<MgrItem>,
    /// `run check`: plugin name and its result lines (None while it runs).
    pub check: Option<(String, CheckLines)>,
    pub next: Option<Instant>,
}

struct Entry {
    dir: PathBuf,
    name: String,
    manifest: Result<Manifest, Vec<tb_plugin::view::Problem>>,
    disabled: bool,
}

fn text(value: impl Into<String>, tone: Option<Tone>) -> ViewNode {
    ViewNode::Text { value: value.into(), tone, size: None }
}

fn stat(label: &str, value: impl Into<String>) -> ViewNode {
    ViewNode::Stat { label: label.into(), value: value.into(), unit: None, tone: None }
}

fn col(children: Vec<ViewNode>) -> ViewNode {
    ViewNode::Col { children, gap: None }
}

pub fn disabled_marker(dir: &Path) -> PathBuf {
    dir.join(".disabled")
}

fn read_lines(path: &Path, cap: usize) -> Result<(Vec<String>, usize), String> {
    let t = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let n = t.lines().count();
    Ok((t.lines().take(cap).map(|l| l.replace('\t', "    ")).collect(), n))
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_string() }
}

impl App {
    fn mgr_entries(&self) -> Vec<Entry> {
        tb_plugin::manifest::scan(&tb_plugin::plugins_dir())
            .into_iter()
            .map(|(dir, manifest)| {
                let name = manifest
                    .as_ref()
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|_| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                let disabled = disabled_marker(&dir).exists();
                Entry { dir, name, manifest, disabled }
            })
            .collect()
    }

    /// The widget panes running plugin `name`.
    fn plugin_panes(&self, name: &str) -> Vec<PaneId> {
        let mut v: Vec<PaneId> =
            self.widgets.iter().filter(|(_, w)| w.source == Source::Plugin(name.into())).map(|(id, _)| *id).collect();
        v.sort();
        v
    }

    fn plugin_status(&self, e: &Entry) -> (&'static str, Dot) {
        if e.manifest.is_err() {
            return ("invalid", Dot::Err);
        }
        if e.disabled {
            return ("disabled", Dot::Dim);
        }
        let panes = self.plugin_panes(&e.name);
        let st = panes
            .iter()
            .filter_map(|id| self.widgets.get(id))
            .map(|w| &w.status)
            .find(|s| matches!(s, Status::Running | Status::Starting | Status::Crashed(_)));
        match st {
            Some(Status::Running) => ("running", Dot::Ok),
            Some(Status::Starting) => ("starting", Dot::Dim),
            Some(Status::Crashed(_)) => ("crashed", Dot::Err),
            _ => ("not running", Dot::Dim),
        }
    }

    /// Open the manager as a pane (or focus one that is open), showing `plugin` if given.
    pub fn open_manager(&mut self, plugin: Option<&str>) {
        let existing = self
            .tab()
            .tree
            .leaves()
            .into_iter()
            .find(|id| self.widgets.get(id).is_some_and(|w| w.source == Source::Manager));
        let id = match existing {
            Some(id) => {
                self.focus(id);
                id
            }
            None => {
                self.open_widget(Source::Manager);
                self.focused_id()
            }
        };
        if let Some(p) = plugin
            && let Some(w) = self.widgets.get_mut(&id)
        {
            w.mgr.sel = Some(p.to_string());
            w.mgr.tab = MgrTab::Overview;
        }
        self.refresh_manager(id);
    }

    /// Rebuild a manager pane's list and body from the current state.
    pub(crate) fn refresh_manager(&mut self, id: PaneId) -> bool {
        let Some(w) = self.widgets.get(&id) else { return false };
        let (sel, tab) = (w.mgr.sel.clone(), w.mgr.tab);
        let entries = self.mgr_entries();
        let sel = sel
            .filter(|s| entries.iter().any(|e| e.name == *s))
            .or_else(|| entries.iter().find(|e| e.manifest.is_ok()).or(entries.first()).map(|e| e.name.clone()));
        let items: Vec<MgrItem> = entries
            .iter()
            .map(|e| {
                let (status, dot) = self.plugin_status(e);
                let (icon, kind) = match &e.manifest {
                    Ok(m) => (
                        m.icon_glyph(),
                        (if m.kind == ManifestKind::Widget {
                            "widget"
                        } else if m.kind == ManifestKind::Command {
                            "command"
                        } else {
                            "block action"
                        })
                        .to_string(),
                    ),
                    Err(_) => ("⚠".into(), "invalid".into()),
                };
                let sub =
                    if e.manifest.is_err() { "invalid plugin.toml".to_string() } else { format!("{kind} · {status}") };
                MgrItem { name: e.name.clone(), icon, sub, dot }
            })
            .collect();
        let body = match sel.as_ref().and_then(|s| entries.iter().find(|e| e.name == *s)) {
            Some(e) => self.mgr_body(id, e, tab),
            None => col(vec![
                text("no plugins installed", Some(Tone::Dim)),
                text(format!("they live in {}", tb_plugin::plugins_dir().display()), Some(Tone::Dim)),
                text("an agent can scaffold one with `tb plugin new <name> --lang python`,", None),
                text("then verify it with `tb plugin check <name>`.", None),
            ]),
        };
        let now = Instant::now();
        let Some(w) = self.widgets.get_mut(&id) else { return false };
        w.mgr.sel = sel;
        let changed_items = w.mgr.items != items;
        w.mgr.items = items;
        w.mgr.next = Some(now + REFRESH);
        w.set_view(body, now) | changed_items
    }

    fn mgr_body(&mut self, id: PaneId, e: &Entry, tab: MgrTab) -> ViewNode {
        let m = match &e.manifest {
            Ok(m) => m,
            Err(problems) => {
                let mut c = vec![text("plugin.toml is invalid", Some(Tone::Err))];
                for p in problems {
                    c.push(text(format!("at {}: {}", p.path, p.error), Some(Tone::Warn)));
                    c.push(text(format!("   fix: {}", p.hint), Some(Tone::Dim)));
                }
                return col(c);
            }
        };
        match tab {
            MgrTab::Overview => self.mgr_overview(id, e, m),
            MgrTab::Toml => match read_lines(&e.dir.join("plugin.toml"), 400) {
                Ok((lines, _)) => col(lines.into_iter().map(|l| text(l, None)).collect()),
                Err(err) => text(err, Some(Tone::Err)),
            },
            MgrTab::Source => {
                // The first command argument that is a file in the plugin's directory.
                let file = m
                    .command
                    .iter()
                    .skip(1)
                    .find(|a| e.dir.join(a).is_file())
                    .or_else(|| m.command.first().filter(|a| e.dir.join(a).is_file()));
                let Some(file) = file else {
                    return text(
                        "no source file found next to plugin.toml (command: ".to_string() + &m.command.join(" ") + ")",
                        Some(Tone::Dim),
                    );
                };
                match read_lines(&e.dir.join(file), 400) {
                    Ok((lines, total)) => {
                        let mut c = vec![text(
                            format!(
                                "{file} · {total} lines{}",
                                if total > lines.len() { " (first 400 shown)" } else { "" }
                            ),
                            Some(Tone::Dim),
                        )];
                        c.extend(lines.into_iter().enumerate().map(|(i, l)| text(format!("{:>4} │ {l}", i + 1), None)));
                        col(c)
                    }
                    Err(err) => text(err, Some(Tone::Err)),
                }
            }
            MgrTab::Protocol => {
                let Some(pane) =
                    self.plugin_panes(&e.name).into_iter().find(|p| self.widgets.get(p).is_some_and(|w| w.running()))
                else {
                    return col(vec![
                        text("not running: no traffic to show", Some(Tone::Dim)),
                        text(
                            "open it as a pane (Overview → open as pane); its stdin, stdout and stderr show up here live.",
                            Some(Tone::Dim),
                        ),
                    ]);
                };
                let logs = self.widgets.get(&pane).and_then(|w| w.logs()).map(|l| {
                    let l = l.lock().unwrap();
                    (l.protocol.last(200), l.stderr.last(60))
                });
                let Some((proto, err)) = logs else { return text("no log", Some(Tone::Dim)) };
                let mut c = vec![text(
                    "→ stdin (host → plugin)   ← stdout (plugin → host)   ! stderr / problems",
                    Some(Tone::Dim),
                )];
                for l in proto {
                    let tone = if l.starts_with('→') {
                        Tone::Accent2
                    } else if l.starts_with('←') {
                        Tone::Accent
                    } else {
                        Tone::Err
                    };
                    c.push(text(clip(&l, 400), Some(tone)));
                }
                for l in err {
                    c.push(text(format!("! {}", clip(&l, 400)), Some(Tone::Warn)));
                }
                col(c)
            }
        }
    }

    fn mgr_overview(&mut self, id: PaneId, e: &Entry, m: &Manifest) -> ViewNode {
        let (status, _) = self.plugin_status(e);
        let tone = match status {
            "running" => Tone::Ok,
            "crashed" | "invalid" => Tone::Err,
            _ => Tone::Dim,
        };
        let mut c = vec![ViewNode::Row {
            children: vec![
                text(m.display_title().to_string(), Some(Tone::Accent)),
                ViewNode::Badge { text: status.into(), tone: Some(tone) },
                text(format!("v{}", m.version.as_deref().unwrap_or("?")), Some(Tone::Dim)),
            ],
            gap: None,
        }];
        if let Some(d) = &m.description {
            c.push(text(d.clone(), None));
        }
        c.push(ViewNode::Divider {});
        let kind = match m.kind {
            ManifestKind::Widget => "widget",
            ManifestKind::BlockAction => "block action",
            ManifestKind::Command => "command (no pane)",
        };
        c.push(stat("kind", kind));
        c.push(stat(
            "command",
            if m.command.is_empty() { "none (static contributions)".into() } else { m.command.join(" ") },
        ));
        c.push(stat("restart", format!("{:?}", m.restart).to_lowercase()));
        c.push(stat("protocol", m.protocol.to_string()));
        if !m.chip.is_empty() {
            c.push(stat(
                "chips",
                m.chip.iter().map(|c| format!("{} ({})", c.label, c.command.join(" "))).collect::<Vec<_>>().join(", "),
            ));
        }
        if !m.palette.is_empty() {
            c.push(stat("palette", m.palette.iter().map(|p| p.label.clone()).collect::<Vec<_>>().join(", ")));
        }
        // Processes: one per open pane running it.
        c.push(ViewNode::Divider {});
        c.push(text("processes", Some(Tone::Dim)));
        let panes = self.plugin_panes(&e.name);
        let mut any = false;
        let mut restarts = 0;
        for p in panes {
            let info = self.widgets.get(&p).and_then(|w| w.process_info());
            let Some((pid, sent, received, up, r)) = info else { continue };
            restarts += r;
            any = true;
            let rss = self
                .collector
                .rss(pid)
                .map(|b| format!("{:.0} MB", b as f64 / 1048576.0))
                .unwrap_or_else(|| "?".into());
            c.push(text(format!("pid {pid} · {rss} · up {} · {received} msgs in · {sent} out", dur(up)), None));
        }
        if !any {
            c.push(text("none running", Some(Tone::Dim)));
        }
        c.push(stat("restarts", restarts.to_string()));
        // Permissions.
        c.push(ViewNode::Divider {});
        c.push(text("permissions", Some(Tone::Dim)));
        let p = &m.permissions;
        let list = |v: &[String]| if v.is_empty() { "—".to_string() } else { v.join(", ") };
        c.push(stat("exec", list(&p.exec)));
        c.push(stat("net", list(&p.net)));
        c.push(stat("context", if p.context { "yes" } else { "—" }));
        c.push(stat("terminal", list(&p.terminal)));
        c.push(stat("open_url", if p.open_url { "yes" } else { "—" }));
        // Actions.
        c.push(ViewNode::Divider {});
        let mut acts = vec![ViewNode::Button {
            id: "__mgr_act:toggle".into(),
            label: if e.disabled { "enable".into() } else { "disable".into() },
        }];
        if m.kind == ManifestKind::Widget && !e.disabled {
            acts.push(ViewNode::Button { id: "__mgr_act:open".into(), label: "open as pane".into() });
            acts.push(ViewNode::Button { id: "__mgr_act:restart".into(), label: "restart".into() });
        }
        acts.push(ViewNode::Button { id: "__mgr_act:check".into(), label: "run check".into() });
        c.push(ViewNode::Row { children: acts, gap: None });
        if let Some((name, res)) = self.widgets.get(&id).and_then(|w| w.mgr.check.clone())
            && name == e.name
        {
            c.push(ViewNode::Divider {});
            match res {
                None => c.push(text("checking (about 5 s)…", Some(Tone::Dim))),
                Some(lines) => c.extend(lines.into_iter().map(|(t, l)| text(l, Some(t)))),
            }
        }
        col(c)
    }

    /// A click in a manager pane. True if handled.
    pub(crate) fn manager_click(&mut self, id: PaneId, target: &str) -> bool {
        if let Some(name) = target.strip_prefix("__mgr_sel:") {
            if let Some(w) = self.widgets.get_mut(&id) {
                w.mgr.sel = Some(name.to_string());
                w.scroll = 0.0;
            }
        } else if let Some(t) = target.strip_prefix("__mgr_tab:").and_then(MgrTab::from_id) {
            if let Some(w) = self.widgets.get_mut(&id) {
                w.mgr.tab = t;
                w.scroll = 0.0;
                w.set_follow(t == MgrTab::Protocol);
            }
        } else if let Some(act) = target.strip_prefix("__mgr_act:") {
            let Some(name) = self.widgets.get(&id).and_then(|w| w.mgr.sel.clone()) else { return true };
            match act {
                "open" => self.open_widget(Source::Plugin(name)),
                "restart" => {
                    for p in self.plugin_panes(&name) {
                        self.restart_plugin_pane(p);
                    }
                }
                "toggle" => self.toggle_plugin_disabled(&name),
                "check" => self.run_check(id, &name),
                _ => {}
            }
        } else {
            return false;
        }
        self.refresh_manager(id);
        true
    }

    fn toggle_plugin_disabled(&mut self, name: &str) {
        let dir = tb_plugin::plugins_dir().join(name);
        let marker = disabled_marker(&dir);
        let r = if marker.exists() {
            std::fs::remove_file(&marker)
        } else {
            std::fs::write(&marker, "disabled in the tblocked plugin manager\n")
        };
        if let Err(e) = r {
            self.toast(format!("{name}: cannot change {}: {e}", marker.display()), true);
            return;
        }
        self.reload_plugins();
        let disabled = marker.exists();
        for p in self.plugin_panes(name) {
            if let Some(w) = self.widgets.get_mut(&p) {
                w.stop_with(if disabled {
                    Some("disabled in the plugin manager (enable it there)".into())
                } else {
                    None
                });
            }
        }
    }

    fn run_check(&mut self, id: PaneId, name: &str) {
        let dir = tb_plugin::plugins_dir().join(name);
        if let Some(w) = self.widgets.get_mut(&id) {
            w.mgr.check = Some((name.to_string(), None));
        }
        let (tx, wake, name) = (self.check_tx.clone(), self.wake.clone(), name.to_string());
        std::thread::spawn(move || {
            let report = tb_plugin::check::run(&dir, Duration::from_secs(3));
            let mut lines = Vec::new();
            for c in &report.checks {
                use tb_plugin::check::Status as S;
                let (tone, mark) = match c.status {
                    S::Pass => (Tone::Ok, "✓"),
                    S::Warn => (Tone::Warn, "!"),
                    S::Fail => (Tone::Err, "✗"),
                };
                lines.push((tone, format!("{mark} {}: {}", c.name, c.detail.lines().next().unwrap_or(""))));
                for p in &c.problems {
                    lines.push((Tone::Warn, format!("    at {}: {}", p.path, p.error)));
                    lines.push((Tone::Dim, format!("    fix: {}", p.hint.replace('\n', " "))));
                }
            }
            lines.push((
                if report.ok { Tone::Ok } else { Tone::Err },
                if report.ok { "check passed".into() } else { "check FAILED".to_string() },
            ));
            let _ = tx.send((name, lines));
            wake();
        });
    }

    /// Per tick: collect check results and refresh visible manager panes once a second.
    pub(crate) fn tick_managers(&mut self, now: Instant) -> bool {
        let mut redraw = false;
        while let Ok((name, lines)) = self.check_rx.try_recv() {
            for w in self.widgets.values_mut() {
                if matches!(&w.mgr.check, Some((n, None)) if *n == name) {
                    w.mgr.check = Some((name.clone(), Some(lines.clone())));
                }
            }
            redraw = true;
        }
        let due: Vec<PaneId> = self
            .widgets
            .iter()
            .filter(|(id, w)| {
                w.source == Source::Manager && self.is_visible(**id) && w.mgr.next.is_none_or(|t| now >= t)
                    || redraw && w.source == Source::Manager
            })
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            redraw |= self.refresh_manager(id);
        }
        redraw
    }

    pub(crate) fn managers_deadline(&self) -> Option<Instant> {
        self.widgets
            .iter()
            .filter(|(id, w)| w.source == Source::Manager && self.is_visible(**id))
            .map(|(_, w)| w.mgr.next.unwrap_or_else(Instant::now))
            .min()
    }
}

fn dur(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h{:02}m", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}
