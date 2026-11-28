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

/// Poll until `cond` holds (real zsh output arrives asynchronously).
fn wait(a: &mut App, what: &str, cond: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !cond(a) {
        if Instant::now() >= deadline {
            let p = a.focused_pane();
            let t = p.term();
            let blocks: Vec<_> = t.session.blocks.iter().map(|b| (b.command.clone(), b.live, b.out.plain_text())).collect();
            panic!(
                "timed out waiting for {what}: phase {:?}, mode {:?}, blocks {blocks:?}, toasts {:?}, screen {:?}",
                t.session.phase,
                p.mode,
                a.toasts,
                (0..5).map(|r| t.session.emu.row_text(r)).collect::<Vec<_>>()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
        a.poll();
        a.on_timer(Instant::now());
        relayout(a);
    }
}

fn finished_blocks(a: &App) -> usize {
    a.focused_pane().term().session.blocks.iter().filter(|b| !b.live).count()
}

fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        a.handle(InputEvent::Key { key: Key::Char(c.to_string()), text: Some(c.to_string()), mods: Mods::default() });
    }
    relayout(a);
}

fn has(a: &App, want: impl Fn(&Hit) -> bool) -> bool {
    a.geometry.hits.iter().any(|(_, h)| want(h))
}

#[test]
fn blocks_fold_select_search_filter() {
    use tb_app::{BlockPart, PaneButton, SearchPart};
    use tb_app::view::StatusFilter;
    let mut a = app(None, None);
    let id = a.focused_id();
    for cmd in ["seq 1 400", "echo hello; false", "printf 'see src/main.rs:3:5 here\\n'"] {
        a.run_in_pane(id, cmd);
    }
    wait(&mut a, "three blocks", |a| finished_blocks(a) == 3 && a.focused_pane().mode == tb_app::InputMode::Editing);
    let ids: Vec<u64> = a.focused_pane().term().session.blocks.iter().map(|b| b.id).collect();
    let (seq, fail, link) = (ids[0], ids[1], ids[2]);

    // Long output is folded by default (> 300 lines): its fold row is on screen.
    key(&mut a, Key::Up, cmd()); // ⌘↑ selects the newest block…
    assert_eq!(a.focused_pane().ui.selected, Some(link));
    key(&mut a, Key::Up, cmd());
    key(&mut a, Key::Up, cmd()); // …and further up.
    assert_eq!(a.focused_pane().ui.selected, Some(seq));
    assert!(has(&a, |h| *h == Hit::Block(id, seq, BlockPart::FoldRow)), "folded");
    // ⌘. unfolds the selected block; again folds it.
    key(&mut a, Key::Char(".".into()), cmd());
    assert!(!has(&a, |h| *h == Hit::Block(id, seq, BlockPart::FoldRow)));
    key(&mut a, Key::Char(".".into()), cmd());
    assert!(has(&a, |h| *h == Hit::Block(id, seq, BlockPart::FoldRow)));
    // Esc returns to the input.
    key(&mut a, Key::Escape, Mods::default());
    assert_eq!(a.focused_pane().ui.selected, None);

    // Links in output: path:line:col.
    assert!(has(&a, |h| matches!(h, Hit::Link(p, b, t) if *p == id && *b == link && t == "src/main.rs:3:5")));

    // ⌘F, type: matches in the command and the output of the failing block.
    key(&mut a, Key::Char("f".into()), cmd());
    assert!(a.focused_pane().ui.search.open);
    typ(&mut a, "hello");
    wait(&mut a, "search results", |a| a.focused_pane().ui.search.results.is_some());
    let s = &a.focused_pane().ui.search;
    let r = s.results.as_ref().unwrap();
    assert_eq!((r.total, r.per_block.len()), (2, 1), "{r:?}");
    assert_eq!(s.current, Some(1), "jumps to the newest match");
    // ↩ moves on (wrapping).
    key(&mut a, Key::Enter, Mods::default());
    assert_eq!(a.focused_pane().ui.search.current, Some(0));

    // Filter: failed blocks only; the others collapse into a "hidden" row.
    let r = find(&a, |h| *h == Hit::Search(id, SearchPart::Status(StatusFilter::Failed)));
    click(&mut a, center(r).0, center(r).1);
    assert_eq!(a.focused_pane().ui.filters.status, StatusFilter::Failed);
    assert!(has(&a, |h| *h == Hit::HiddenRun(id)));
    assert!(!has(&a, |h| matches!(h, Hit::Block(_, b, BlockPart::Header) if *b == seq)));
    // Esc closes the bar; the filter stays, shown as a chip in the header.
    key(&mut a, Key::Escape, Mods::default());
    assert!(!a.focused_pane().ui.search.open);
    assert!(has(&a, |h| *h == Hit::PaneButton(id, PaneButton::FilterChip)));
    let x = find(&a, |h| *h == Hit::PaneButton(id, PaneButton::FilterChipClear));
    click(&mut a, center(x).0, center(x).1);
    assert!(!a.focused_pane().ui.filters.active());
    assert!(!has(&a, |h| *h == Hit::PaneButton(id, PaneButton::FilterChip)));

    // Line filter on the long block: matching lines only.
    a.select_block(id, -1);
    a.select_block(id, -1);
    a.select_block(id, -1);
    key(&mut a, Key::Char("f".into()), Mods { alt_left: true, ..cmd() });
    assert_eq!(a.focused_pane().ui.focus, tb_app::view::Focus::LineFilter(seq));
    typ(&mut a, "^39");
    wait(&mut a, "line filter", |a| a.focused_pane().ui.line_filter(seq).is_some_and(|l| l.shown.is_some()));
    let lf = a.focused_pane().ui.line_filter(seq).unwrap();
    assert_eq!(lf.hits, 11, "39 and 390–399");
    assert!(has(&a, |h| matches!(h, Hit::LineFilter(p, b, _) if *p == id && *b == seq)));
    key(&mut a, Key::Escape, Mods::default());
    assert!(a.focused_pane().ui.line_filter(seq).is_none());
    let _ = fail;

    // ⌘⇧F: search all panes; ↩ goes to the pane with its search open.
    a.dispatch(Action::SplitRight);
    relayout(&mut a);
    assert_ne!(a.focused_id(), id);
    key(&mut a, Key::Char("f".into()), Mods { shift: true, ..cmd() });
    assert!(matches!(a.overlay, Some(tb_app::Overlay::SearchAll(_))));
    typ(&mut a, "hello");
    wait(&mut a, "search all", |a| matches!(&a.overlay, Some(tb_app::Overlay::SearchAll(s)) if s.done));
    if let Some(tb_app::Overlay::SearchAll(s)) = &a.overlay {
        assert_eq!(s.groups.len(), 1);
        assert_eq!(s.groups[0].pane, id);
    }
    key(&mut a, Key::Enter, Mods::default());
    assert!(a.overlay.is_none());
    assert_eq!(a.focused_id(), id);
    assert!(a.focused_pane().ui.search.open);
}
