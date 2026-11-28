//! The app driven end to end without a window: real zsh panes, `tb-ui` layouts and hit
//! regions, keys and pointer events as the binary sends them.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tb_app::{Action, App, AppOptions, Hit, InputEvent, Key, Mods, MouseButton, ThemeHit};
use tb_layout::Node;
use tb_scene::CellMetrics;
use tb_term::GridSize;

const WIN: tb_ui::Window = tb_ui::Window {
    width: 1960.0,
    height: 1240.0,
    scale: 2.0,
    cell: CellMetrics { width: 16.0, height: 32.0 },
    small: CellMetrics { width: 14.0, height: 28.0 },
};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("tb-app-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn app(config: Option<&Path>, session: Option<&Path>) -> App {
    let (io, _t) = tb_io::Io::spawn().unwrap();
    let grid = GridSize { cols: 80, rows: 24, cell_w: 16, cell_h: 32 };
    let opts =
        AppOptions { grid, config_path: config.map(Path::to_path_buf), session_path: session.map(Path::to_path_buf) };
    let mut a = App::new(opts, io, Arc::new(|| {})).unwrap();
    relayout(&mut a);
    a
}

fn relayout(a: &mut App) {
    let g = tb_ui::layout(a, &WIN, Instant::now() + Duration::from_secs(1));
    a.set_geometry(g);
    let f = tb_ui::build(a, &a.geometry);
    for (id, m, o) in f.panes {
        a.after_frame(id, m, o);
    }
}

fn key(a: &mut App, k: Key, mods: Mods) -> bool {
    let r = a.handle(InputEvent::Key { key: k, text: None, mods });
    relayout(a);
    r
}

fn cmd() -> Mods {
    Mods { cmd: true, ..Default::default() }
}

fn click(a: &mut App, x: f32, y: f32) {
    a.pointer_moved((x, y), Mods::default());
    a.pointer_down(MouseButton::Left, Mods::default());
    a.pointer_up(MouseButton::Left, Mods::default());
    relayout(a);
}

fn find(a: &App, want: impl Fn(&Hit) -> bool) -> tb_scene::Rect {
    a.geometry.hits.iter().rev().find(|(_, h)| want(h)).map(|(r, _)| *r).expect("hit region")
}

fn center(r: tb_scene::Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

#[test]
fn splits_tabs_and_closing() {
    let mut a = app(None, None);
    let first = a.focused_id();
    // ⌘D splits right, ⌘⇧D down; the new pane gets focus.
    key(&mut a, Key::Char("d".into()), cmd());
    let second = a.focused_id();
    assert_ne!(first, second);
    key(&mut a, Key::Char("d".into()), Mods { shift: true, ..cmd() });
    assert_eq!(a.tab().tree.leaves().len(), 3);
    assert_eq!(a.geometry.panes.len(), 3);
    // Every pane's PTY was sized to its body.
    for pg in &a.geometry.panes {
        assert_eq!(a.panes[&pg.id].grid, pg.grid);
        assert!(pg.grid.cols < 80, "split panes are narrower than the window");
    }
    // ⌃⇧1 focuses pane 1; ⌃⇧→ moves right.
    let cs = Mods { ctrl: true, shift: true, ..Default::default() };
    key(&mut a, Key::Char("1".into()), cs);
    assert_eq!(a.focused_id(), first);
    key(&mut a, Key::Right, cs);
    assert_eq!(a.focused_id(), second);
    // Clicking a pane focuses it.
    let r = a.geometry.pane(first).unwrap().body;
    click(&mut a, r.x + 20.0, r.y + 20.0);
    assert_eq!(a.focused_id(), first);
    // ⌘T: a second tab; ⌘1 / ⌘] switch.
    key(&mut a, Key::Char("t".into()), cmd());
    assert_eq!((a.tabs.len(), a.active), (2, 1));
    key(&mut a, Key::Char("1".into()), cmd());
    assert_eq!(a.active, 0);
    key(&mut a, Key::Char("]".into()), cmd());
    assert_eq!(a.active, 1);
    // ⌘W on the only pane of tab 2 closes the tab.
    key(&mut a, Key::Char("w".into()), cmd());
    assert_eq!(a.tabs.len(), 1);
    // Close the rest: the last one quits.
    for _ in 0..3 {
        assert!(!a.quit);
        key(&mut a, Key::Char("w".into()), cmd());
    }
    assert!(a.quit);
    assert_eq!(a.panes.len(), 1, "the last pane stays until the window closes");
}

#[test]
fn drag_and_double_click_gaps() {
    let mut a = app(None, None);
    a.dispatch(Action::SplitRight);
    relayout(&mut a);
    let shares = |a: &App| match &a.tab().tree.root {
        Node::Split { children, .. } => children.iter().map(|c| c.1).collect::<Vec<_>>(),
        _ => vec![],
    };
    let gap = find(&a, |h| matches!(h, Hit::Gap(0)));
    let (x, y) = center(gap);
    a.pointer_moved((x, y), Mods::default());
    assert!(a.resize_cursor().is_some());
    a.pointer_down(MouseButton::Left, Mods::default());
    a.pointer_moved((x + 300.0, y), Mods::default());
    a.pointer_up(MouseButton::Left, Mods::default());
    relayout(&mut a);
    let s = shares(&a);
    assert!(s[0] > 0.6, "{s:?}");
    // Double-click the gap: both sides equal again.
    let gap = find(&a, |h| matches!(h, Hit::Gap(0)));
    let (x, y) = center(gap);
    click(&mut a, x, y);
    click(&mut a, x, y);
    let s = shares(&a);
    assert!((s[0] - 0.5).abs() < 1e-4, "{s:?}");
}

#[test]
fn magnify_and_escape() {
    let mut a = app(None, None);
    a.dispatch(Action::SplitRight);
    relayout(&mut a);
    let id = a.focused_id();
    let slot = a.geometry.pane(id).unwrap().rect;
    let grid_before = a.panes[&id].grid;
    key(&mut a, Key::Enter, Mods { shift: true, ..cmd() });
    assert_eq!(a.magnified(), Some(id));
    let g = a.geometry.magnify.clone().expect("magnify geometry");
    assert_eq!(g.slot, slot);
    assert!(a.geometry.pane(id).unwrap().rect.w > slot.w, "magnified pane is bigger");
    assert!(a.panes[&id].grid.cols > grid_before.cols, "and its PTY follows");
    // While magnified, the rest is behind a backdrop: no gaps to drag.
    assert!(!a.geometry.hits.iter().any(|(_, h)| matches!(h, Hit::Gap(_))));
    // Esc with nothing else open restores it (FEATURES §14.1 step 7).
    key(&mut a, Key::Escape, Mods::default());
    assert_eq!(a.magnified(), None);
    // Double-clicking the header magnifies too.
    let h = a.geometry.pane(id).unwrap().header;
    click(&mut a, h.x + 200.0, h.y + 10.0);
    click(&mut a, h.x + 200.0, h.y + 10.0);
    assert_eq!(a.magnified(), Some(id));
    // A click on the backdrop restores.
    click(&mut a, 4.0, WIN.height - 4.0);
    assert_eq!(a.magnified(), None);
}

#[test]
fn session_round_trip() {
    let dir = tmp("session");
    let session = dir.join("session.toml");
    let sub = dir.join("work");
    std::fs::create_dir_all(&sub).unwrap();
    {
        let mut a = app(None, Some(&session));
        a.dispatch(Action::SplitRight);
        a.dispatch(Action::NewTab);
        // Pretend the shell cd'ed (OSC 7 arrives asynchronously in real life).
        a.focused_pane_mut().cwd = Some(sub.clone());
        a.shutdown();
    }
    let text = std::fs::read_to_string(&session).unwrap();
    assert!(text.contains("split = \"row\""), "{text}");
    let a = app(None, Some(&session));
    assert_eq!(a.tabs.len(), 2);
    assert_eq!(a.active, 1);
    assert_eq!(a.tabs[0].tree.leaves().len(), 2);
    assert_eq!(a.focused_pane().cwd.as_deref(), Some(sub.as_path()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn theme_drawer_writes_config_and_hot_reload_applies() {
    let dir = tmp("config");
    let path = dir.join("config.toml");
    std::fs::write(&path, "# mine\n[general]\neditor = \"vim\" # keep\n").unwrap();
    let mut a = app(Some(&path), None);
    assert_eq!(a.config.theme.name, "glass night");
    // ⌘, opens the drawer; click the "paper" preset.
    key(&mut a, Key::Char(",".into()), cmd());
    let paper = tb_config::PRESETS.iter().position(|p| *p == "paper").unwrap();
    let r = find(&a, |h| *h == Hit::Theme(ThemeHit::Preset(paper)));
    click(&mut a, center(r).0, center(r).1);
    assert_eq!(a.config.theme.name, "paper");
    assert!(a.tokens.light);
    // Written shortly after, keeping the user's comments.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && !std::fs::read_to_string(&path).unwrap().contains("paper") {
        std::thread::sleep(Duration::from_millis(50));
        a.on_timer(Instant::now());
    }
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# mine\n[general]\neditor = \"vim\" # keep"), "{text}");
    assert!(text.contains("name = \"paper\""), "{text}");
    // Esc closes the drawer.
    key(&mut a, Key::Escape, Mods::default());
    assert!(a.overlay.is_none());

    // Someone edits the file: the watcher notices, the app reloads after the debounce.
    let edited = text.replace("name = \"paper\"", "name = \"mine\"").replace("#3a6ea5", "#ff0000");
    std::fs::write(&path, &edited).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && a.config.theme.name != "mine" {
        std::thread::sleep(Duration::from_millis(50));
        a.poll();
        a.on_timer(Instant::now());
    }
    assert_eq!(a.config.theme.name, "mine");
    assert_eq!(a.tokens.accent, tb_scene::Rgba::rgb8(255, 0, 0));
    // A broken file keeps the previous config and says why.
    std::fs::write(&path, "[theme.pane]\nopacity = \"high\"\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && a.toasts.is_empty() {
        std::thread::sleep(Duration::from_millis(50));
        a.poll();
        a.on_timer(Instant::now());
    }
    assert_eq!(a.config.theme.name, "mine");
    assert!(a.toasts.iter().any(|t| t.error && t.text.contains("line 2")), "{:?}", a.toasts);
    std::fs::remove_dir_all(&dir).unwrap();
}
