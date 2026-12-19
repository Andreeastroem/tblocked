//! The app driven end to end without a window: real zsh panes, `tb-ui` layouts and hit
//! regions, keys and pointer events as the binary sends them.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tb_app::{Action, App, AppOptions, Hit, InputEvent, InputMode, Key, Mods, MouseButton, ThemeHit};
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
            let blocks: Vec<_> =
                t.session.blocks.iter().map(|b| (b.command.clone(), b.live, b.out.plain_text())).collect();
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
    use tb_app::view::StatusFilter;
    use tb_app::{BlockPart, PaneButton, SearchPart};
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

#[test]
fn cmd_c_on_a_selected_block_copies_its_command_and_output() {
    use tb_platform::clipboard;
    clipboard::capture_on_this_thread(); // never the real clipboard
    let mut a = app(None, None);
    let id = a.focused_id();
    for cmd in ["echo first", "echo hello; echo world"] {
        a.run_in_pane(id, cmd);
    }
    wait(&mut a, "two blocks", |a| finished_blocks(a) == 2 && a.focused_pane().mode == InputMode::Editing);

    // ⌘↑ selects the newest block; ⌘C copies `$ command`, a newline, then the output.
    // Releasing and pressing ⌘ again in between (a lone modifier, `Key::Other` with no
    // mods yet) must not end the selection.
    key(&mut a, Key::Up, cmd());
    key(&mut a, Key::Other, Mods::default());
    assert!(a.focused_pane().ui.selected.is_some());
    key(&mut a, Key::Char("c".into()), cmd());
    assert_eq!(clipboard::captured().as_deref(), Some("$ echo hello; echo world\nhello\nworld"));
    assert!(a.toasts.iter().any(|t| t.text == "command and output copied"), "{:?}", a.toasts);
    // ↑ moves to the older block; ⌘C copies that one.
    key(&mut a, Key::Up, Mods::default());
    key(&mut a, Key::Char("c".into()), cmd());
    assert_eq!(clipboard::captured().as_deref(), Some("$ echo first\nfirst"));

    // Copy output and copy command stay as actions on the current block (palette, `[keys]`).
    assert!(a.dispatch(Action::CopyOutput));
    assert_eq!(clipboard::captured().as_deref(), Some("first"));
    assert!(a.dispatch(Action::CopyCommand));
    assert_eq!(clipboard::captured().as_deref(), Some("echo first"));
    assert!(a.dispatch(Action::CopyBlock));
    assert_eq!(clipboard::captured().as_deref(), Some("$ echo first\nfirst"));

    // ⌃C is not a copy: it leaves block selection and goes to the shell.
    clipboard::capture_on_this_thread(); // forget the copies above
    key(&mut a, Key::Char("c".into()), Mods { ctrl: true, ..Mods::default() });
    assert_eq!(a.focused_pane().ui.selected, None);
    assert_eq!(clipboard::captured(), None);

    // Text selected in the input wins: ⌘C copies that text, not the block.
    typ(&mut a, "abc");
    key(&mut a, Key::Char("a".into()), cmd()); // select all in the input
    a.select_block(id, -1);
    assert!(a.focused_pane().ui.selected.is_some());
    key(&mut a, Key::Char("c".into()), cmd());
    assert_eq!(clipboard::captured().as_deref(), Some("abc"));

    // With no block at all, the copy actions just say so.
    a.dispatch(Action::ClearBlocks);
    relayout(&mut a);
    a.dispatch(Action::CopyBlock);
    assert!(a.toasts.iter().any(|t| t.text == "no block to copy"), "{:?}", a.toasts);
}

// ---- Phase 4: widget panes ------------------------------------------------------------

#[test]
fn closing_the_terminal_next_to_widgets_does_not_panic() {
    let mut a = app(None, None);
    a.dispatch(Action::Widget(tb_widgets::Kind::Clock));
    relayout(&mut a);
    let widget = a.focused_id();
    assert!(a.widgets.contains_key(&widget));
    // Focus the terminal and close it (⌘W): a widget is left, `last_terminal` is stale.
    let term = *a.panes.keys().next().unwrap();
    a.dispatch(Action::FocusPane(1));
    assert_eq!(a.focused_id(), term);
    key(&mut a, Key::Char("w".into()), cmd());
    assert!(a.panes.is_empty() && a.widgets.len() == 1);
    // Everything that used to index `panes[last_terminal]` must survive.
    assert!(a.terminal_pane().is_none());
    let _ = a.tab_title(0);
    relayout(&mut a);
    a.dispatch(Action::ClearBlocks);
    a.dispatch(Action::Search);
    a.dispatch(Action::NewTab); // a new tab starts a shell again, in the home directory
    relayout(&mut a);
    assert!(a.terminal_pane().is_some());
}

#[test]
fn moving_over_a_widget_asks_for_a_redraw() {
    let mut a = app(None, None);
    a.dispatch(Action::Widget(tb_widgets::Kind::Cpu));
    relayout(&mut a);
    let w = *a.widgets.keys().next().unwrap();
    let r = a.geometry.pane(w).unwrap().rect;
    // Every move over the widget redraws (tooltips follow the pointer); outside it, no.
    assert!(a.pointer_moved((r.x + 40.0, r.y + 120.0), Mods::default()));
    assert!(a.pointer_moved((r.x + 44.0, r.y + 124.0), Mods::default()));
    let t = *a.panes.keys().next().unwrap();
    let tr = a.geometry.pane(t).unwrap().rect;
    assert!(!a.pointer_moved((tr.x + 40.0, tr.y + 300.0), Mods::default()));
}

#[test]
fn a_session_of_only_widgets_restores_without_a_shell() {
    let dir = tmp("widget-session");
    let session = dir.join("session.toml");
    {
        let mut a = app(None, Some(&session));
        a.dispatch(Action::WidgetTab(tb_widgets::Kind::Cpu));
        a.dispatch(Action::Widget(tb_widgets::Kind::Git));
        relayout(&mut a);
        a.close_tab(0); // the shell's tab
        relayout(&mut a);
        assert!(a.panes.is_empty() && a.widgets.len() == 2);
        a.shutdown();
    }
    let text = std::fs::read_to_string(&session).unwrap();
    assert!(text.contains("widget = \"cpu\"") && text.contains("widget = \"git\""), "{text}");
    let mut a = app(None, Some(&session));
    assert!(a.panes.is_empty(), "no shell was started");
    assert_eq!(a.widgets.len(), 2);
    // It runs: samples, draws, and ⌘W on a widget closes only it.
    a.on_timer(Instant::now());
    relayout(&mut a);
    key(&mut a, Key::Char("w".into()), cmd());
    assert_eq!(a.widgets.len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_tab_can_be_renamed_and_the_name_survives_a_restart() {
    let dir = tmp("rename");
    let session = dir.join("session.toml");
    let mut a = app(None, Some(&session));
    a.dispatch(Action::Widget(tb_widgets::Kind::Clock));
    relayout(&mut a);
    // Automatic label: the terminal's title, then `+N` for the other panes.
    assert!(a.tab_title(0).ends_with(" +1"), "{}", a.tab_title(0));
    // Double-click the tab: a field opens with the label, selected.
    let r = a.geometry.tabs[0].0;
    a.pointer_moved((r.x + 20.0, r.y + 10.0), Mods::default());
    a.pointer_down(MouseButton::Left, Mods::default());
    a.pointer_up(MouseButton::Left, Mods::default());
    a.pointer_down(MouseButton::Left, Mods::default());
    assert!(a.renaming().is_some(), "double-click starts renaming");
    relayout(&mut a);
    for c in "work".chars() {
        let s = c.to_string();
        a.handle(InputEvent::Key { key: Key::Char(s.clone()), text: Some(s), mods: Mods::default() });
    }
    assert_eq!(a.tab_title(0), "work");
    key(&mut a, Key::Enter, Mods::default());
    assert!(a.renaming().is_none());
    assert_eq!(a.tab_title(0), "work");
    // Esc drops an edit; an empty name goes back to the automatic label.
    a.dispatch(Action::RenameTab);
    a.handle(InputEvent::Key { key: Key::Char("x".into()), text: Some("x".into()), mods: Mods::default() });
    key(&mut a, Key::Escape, Mods::default());
    assert_eq!(a.tab_title(0), "work");
    a.dispatch(Action::RenameTab);
    key(&mut a, Key::Backspace, Mods::default());
    key(&mut a, Key::Enter, Mods::default());
    assert!(a.tab_title(0).ends_with(" +1"), "{}", a.tab_title(0));
    // Persisted.
    a.dispatch(Action::RenameTab);
    for c in "keep".chars() {
        let s = c.to_string();
        a.handle(InputEvent::Key { key: Key::Char(s.clone()), text: Some(s), mods: Mods::default() });
    }
    key(&mut a, Key::Enter, Mods::default());
    a.save_session();
    drop(a);
    let b = app(None, Some(&session));
    assert_eq!(b.tab_title(0), "keep");
}

#[test]
fn a_short_widget_pane_collapses_to_its_header_with_a_summary() {
    let mut a = app(None, None);
    for _ in 0..10 {
        a.dispatch(Action::Widget(tb_widgets::Kind::Clock));
        relayout(&mut a);
    }
    let collapsed: Vec<_> = a.geometry.panes.iter().filter(|p| p.collapsed).collect();
    assert!(!collapsed.is_empty(), "ten splits leave short panes");
    for p in collapsed {
        assert_eq!(p.rect.h, p.header.h);
    }
}

#[test]
fn keys_typed_while_a_command_runs_are_queued_not_sent_to_it() {
    let mut a = app(None, None);
    wait(&mut a, "prompt", |a| a.terminal_pane().is_some_and(|p| p.idle_at_prompt()));
    typ(&mut a, "sleep 1");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "running", |a| a.terminal_pane().is_some_and(|p| p.typing_ahead()));
    typ(&mut a, "echo typed-ahead");
    key(&mut a, Key::Enter, Mods::default());
    assert_eq!(a.terminal_pane().unwrap().queued_len(), 1);
    // After the sleep ends the queued line runs as a block of its own, with its command text.
    wait(&mut a, "queued command ran", |a| {
        a.terminal_pane().is_some_and(|p| {
            let t = p.term();
            t.session.blocks.iter().any(|b| b.command == "echo typed-ahead" && !b.live)
        })
    });
    let p = a.terminal_pane().unwrap();
    let t = p.term();
    let sleep = t.session.blocks.iter().find(|b| b.command == "sleep 1").unwrap();
    assert_eq!(sleep.out.len(), 0, "nothing was echoed into the sleep block");
}

fn palette_type(a: &mut App, s: &str) {
    for c in s.chars() {
        let t = c.to_string();
        let k = if c == ' ' { Key::Space } else { Key::Char(t.clone()) };
        a.handle(InputEvent::Key { key: k, text: Some(t), mods: Mods::default() });
    }
    relayout(a);
}

#[test]
fn the_palette_runs_commands_and_has_two_step_entries() {
    let mut a = app(None, None);
    key(&mut a, Key::Char("p".into()), Mods { cmd: true, shift: true, ..Mods::default() });
    assert!(matches!(a.overlay, Some(tb_app::Overlay::Palette(_))), "⌘⇧P opens it");
    // Ranked fuzzy: "sr" finds "Split right" first; ↩ runs it.
    palette_type(&mut a, "sr");
    assert_eq!(a.palette_list()[0].label, "Split right");
    key(&mut a, Key::Enter, Mods::default());
    assert!(a.overlay.is_none());
    assert_eq!(a.tab().tree.leaves().len(), 2);
    // Two-step: "Open widget…" → a list of widgets; Esc goes back one step, then closes.
    key(&mut a, Key::Char("p".into()), Mods { cmd: true, shift: true, ..Mods::default() });
    palette_type(&mut a, "open widget");
    key(&mut a, Key::Enter, Mods::default());
    let stage = a.palette_list();
    assert!(stage.iter().any(|i| i.label.contains("Clock")), "{stage:?}");
    palette_type(&mut a, "clock");
    key(&mut a, Key::Enter, Mods::default());
    assert!(a.overlay.is_none());
    assert_eq!(a.widgets.len(), 1);
    key(&mut a, Key::Char("p".into()), Mods { cmd: true, shift: true, ..Mods::default() });
    palette_type(&mut a, "go to");
    key(&mut a, Key::Enter, Mods::default());
    assert!(a.palette_list().iter().all(|i| i.label.starts_with(char::is_numeric)));
    key(&mut a, Key::Escape, Mods::default());
    assert!(matches!(a.overlay, Some(tb_app::Overlay::Palette(_))), "Esc goes back a step first");
    key(&mut a, Key::Escape, Mods::default());
    assert!(a.overlay.is_none());
}

#[test]
fn plugin_palette_entries_start_the_plugin_only_when_used_and_two_step_entries_ask_for_choices() {
    let dir = tmp("pluginpal");
    let p = dir.join("demo-actions");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(
        p.join("plugin.toml"),
        r#"name = "demo-actions"
version = "0.1.0"
kind = "command"
command = ["python3", "main.py"]
protocol = 1

[[palette]]
id = "ping"
label = "Demo: ping"

[[palette]]
id = "pick"
label = "Demo: choose…"
"#,
    )
    .unwrap();
    std::fs::write(
        p.join("main.py"),
        r#"import json, sys
def send(m): print(json.dumps(m), flush=True)
sys.stdin.readline()
send({"type": "hello", "protocol": 1})
for line in sys.stdin:
    m = json.loads(line)
    if m.get("type") != "invoke":
        continue
    if m["action"] == "ping":
        send({"type": "notify", "text": "pong"})
    elif m["action"] == "pick" and m.get("arg") is None:
        send({"type": "choices", "items": [{"label": "alpha", "hint": "first"}, {"label": "beta", "value": "b2"}]})
    elif m["action"] == "pick":
        send({"type": "notify", "text": "picked " + m["arg"]})
"#,
    )
    .unwrap();
    unsafe { std::env::set_var("TBLOCKED_PLUGINS_DIR", &dir) };
    let mut a = app(None, None);
    a.rescan_plugins();
    let pal = |a: &mut App| key(a, Key::Char("p".into()), Mods { cmd: true, shift: true, ..Mods::default() });
    // The entries are in the palette, tagged with their plugin when filtering.
    pal(&mut a);
    palette_type(&mut a, "demo");
    let list = a.palette_list();
    assert!(list.iter().any(|i| i.label == "Demo: ping" && i.src == "demo-actions"), "{list:?}");
    // A one-step entry: starts the process, which answers with a toast.
    palette_type(&mut a, ": ping");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "pong", |a| a.toasts.iter().any(|t| t.text == "demo-actions: pong"));
    // A two-step entry: choices come from the plugin; the pick goes back as `arg`.
    pal(&mut a);
    palette_type(&mut a, "choose");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "choices", |a| a.palette_list().len() == 2);
    assert_eq!(a.palette_list()[0].label, "alpha");
    key(&mut a, Key::Down, Mods::default());
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "picked b2", |a| a.toasts.iter().any(|t| t.text == "demo-actions: picked b2"));
}

#[test]
fn the_plugin_manager_lists_plugins_shows_their_traffic_and_can_disable_them() {
    let dir = tmp("manager");
    let p = dir.join("w1");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(
        p.join("plugin.toml"),
        "name = \"w1\"\nversion = \"0.2.0\"\nkind = \"widget\"\ncommand = [\"python3\", \"main.py\"]\nprotocol = 1\n",
    )
    .unwrap();
    std::fs::write(
        p.join("main.py"),
        "import json, sys\nsys.stdin.readline()\nprint(json.dumps({'type':'hello','protocol':1}), flush=True)\nprint(json.dumps({'type':'render','view':{'type':'text','value':'hi from w1'}}), flush=True)\nfor l in sys.stdin: pass\n",
    )
    .unwrap();
    unsafe { std::env::set_var("TBLOCKED_PLUGINS_DIR", &dir) };
    let mut a = app(None, None);
    a.rescan_plugins();
    a.dispatch(Action::PluginWidget(0));
    wait(&mut a, "the plugin renders", |a| a.widgets.values().any(|w| w.view.text().contains("hi from w1")));
    a.dispatch(Action::PluginManager);
    relayout(&mut a);
    let mgr = *a.widgets.iter().find(|(_, w)| w.source == tb_app::Source::Manager).unwrap().0;
    let items = |a: &App| a.widgets[&mgr].mgr.items.clone();
    assert!(items(&a).iter().any(|i| i.name == "w1" && i.dot == tb_app::manager::Dot::Ok), "{:?}", items(&a));
    // Overview shows its facts and permissions.
    let text = |a: &App| a.widgets[&mgr].view.text();
    assert!(text(&a).contains("v0.2.0") && text(&a).contains("python3 main.py"), "{}", text(&a));
    // Protocol tab: the live log has the init we sent and the hello it answered.
    a.widget_click(mgr, "__mgr_tab:protocol");
    assert!(text(&a).contains("\"type\":\"init\"") && text(&a).contains("hello"), "{}", text(&a));
    // Source tab: the file next to plugin.toml.
    a.widget_click(mgr, "__mgr_tab:source");
    assert!(text(&a).contains("main.py") && text(&a).contains("readline"), "{}", text(&a));
    // Disable: a marker file, and it leaves the rail and palette lists.
    a.widget_click(mgr, "__mgr_tab:overview");
    a.widget_click(mgr, "__mgr_act:toggle");
    assert!(p.join(".disabled").exists());
    assert!(a.plugin_widgets.is_empty());
    assert!(items(&a).iter().any(|i| i.name == "w1" && i.sub.contains("disabled")));
    a.widget_click(mgr, "__mgr_act:toggle");
    assert!(!p.join(".disabled").exists());
    assert_eq!(a.plugin_widgets.len(), 1);
}

const LAYOUT_CFG: &str = r#"
[general]
startup_layout = ""

[layouts.dev]
desc = "shell + cpu"
key = "cmd+alt+7"
split = "row"
sizes = [2, 1]
panes = [{ type = "terminal", title = "build", run = "echo from-layout" }, { split = "col", sizes = [1, 1], panes = [{ type = "widget", widget = "cpu" }, { type = "widget", widget = "clock" }] }]
"#;

#[test]
fn layouts_open_in_a_new_tab_or_in_place_and_run_their_commands() {
    let dir = tmp("layouts-open");
    let cfg = dir.join("config.toml");
    std::fs::write(&cfg, LAYOUT_CFG).unwrap();
    let mut a = app(Some(&cfg), None);
    assert_eq!(a.layouts.len(), 1);
    assert_eq!(a.tabs.len(), 1);
    // Its own hotkey opens it as a new tab: a terminal (pinned title, runs a command) + 2 widgets.
    key(&mut a, Key::Char("7".into()), Mods { cmd: true, alt_left: true, ..Mods::default() });
    assert_eq!(a.tabs.len(), 2);
    assert_eq!(a.active, 1);
    assert_eq!(a.tab().tree.leaves().len(), 3);
    assert_eq!(a.widgets.len(), 2);
    let term = a.tab().tree.leaves().into_iter().find(|id| a.panes.contains_key(id)).unwrap();
    assert_eq!(a.panes[&term].title.as_deref(), Some("build"));
    assert!(a.panes[&term].pinned_title);
    wait(&mut a, "the layout's command ran", |a| {
        a.panes[&term].term().session.blocks.iter().any(|b| b.command == "echo from-layout" && !b.live)
    });
    // Replace this tab: the old panes (and their shells) go.
    let before = a.panes.len();
    a.open_layout(0, Some(tb_app::layouts::OpenIn::ReplaceTab));
    assert_eq!(a.tabs.len(), 2);
    assert_eq!(a.panes.len(), before, "one shell out, one in");
    assert_eq!(a.widgets.len(), 2);
}

#[test]
fn layouts_can_be_saved_deleted_undone_and_set_as_startup() {
    let dir = tmp("layouts-save");
    let cfg = dir.join("config.toml");
    std::fs::write(&cfg, "# my config\n[general]\nfont_size = 14\n").unwrap();
    let mut a = app(Some(&cfg), None);
    a.dispatch(Action::Widget(tb_widgets::Kind::Clock));
    relayout(&mut a);
    // Save this tab through the palette's name step.
    key(&mut a, Key::Char("p".into()), Mods { cmd: true, shift: true, ..Mods::default() });
    palette_type(&mut a, "save current");
    key(&mut a, Key::Enter, Mods::default());
    palette_type(&mut a, "mine");
    assert_eq!(a.palette_list()[0].label, "Save as “mine”");
    key(&mut a, Key::Enter, Mods::default());
    let text = std::fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("# my config") && text.contains("font_size = 14"), "{text}");
    assert!(text.contains("[layouts.mine]"), "{text}");
    assert_eq!(a.layouts.len(), 1);
    assert_eq!(tb_app::layouts::summary(&a.layouts[0].root), "2 panes: shell, clock");
    // Startup, then delete (which resets startup), then undo.
    a.set_startup_layout(Some("mine"));
    assert!(std::fs::read_to_string(&cfg).unwrap().contains("startup_layout = \"mine\""));
    a.delete_layout("mine");
    let text = std::fs::read_to_string(&cfg).unwrap();
    assert!(!text.contains("[layouts.mine]") && !text.contains("startup_layout = \"mine\""), "{text}");
    assert!(a.layouts.is_empty());
    assert!(a.undo_delete_layout());
    assert_eq!(a.layouts.len(), 1);
    assert!(std::fs::read_to_string(&cfg).unwrap().contains("[layouts.mine]"));
}

#[test]
fn the_startup_layout_opens_when_there_is_no_saved_session() {
    let dir = tmp("layouts-startup");
    let cfg = dir.join("config.toml");
    std::fs::write(&cfg, format!("{}\n", LAYOUT_CFG.replace("startup_layout = \"\"", "startup_layout = \"dev\"")))
        .unwrap();
    let a = app(Some(&cfg), None);
    assert_eq!(a.tabs.len(), 1);
    assert_eq!(a.tab().tree.leaves().len(), 3, "the layout, not a single terminal");
}

#[test]
fn the_plus_menu_opens_and_deletes_layouts() {
    let dir = tmp("layouts-menu");
    let cfg = dir.join("config.toml");
    std::fs::write(&cfg, LAYOUT_CFG).unwrap();
    let mut a = app(Some(&cfg), None);
    let click = |a: &mut App, want: tb_app::Hit| {
        let r = a.geometry.hits.iter().rev().find(|(_, h)| *h == want).map(|(r, _)| *r).expect("hit region exists");
        a.pointer_moved((r.x + r.w / 2.0, r.y + r.h / 2.0), Mods::default());
        a.pointer_down(MouseButton::Left, Mods::default());
        a.pointer_up(MouseButton::Left, Mods::default());
        relayout(a);
    };
    // ▾ opens the menu; a layout opens in a new tab and closes the menu.
    click(&mut a, tb_app::Hit::Action(Action::TabMenu));
    assert!(matches!(a.overlay, Some(tb_app::Overlay::TabMenu)));
    click(&mut a, tb_app::Hit::Menu(tb_app::geom::MenuHit::Layout(0)));
    assert!(a.overlay.is_none());
    assert_eq!(a.tabs.len(), 2);
    // ✕ deletes it and the menu stays open; Esc closes.
    click(&mut a, tb_app::Hit::Action(Action::TabMenu));
    click(&mut a, tb_app::Hit::Menu(tb_app::geom::MenuHit::Delete(0)));
    assert!(matches!(a.overlay, Some(tb_app::Overlay::TabMenu)));
    assert!(a.layouts.is_empty());
    key(&mut a, Key::Escape, Mods::default());
    assert!(a.overlay.is_none());
}

#[test]
fn plugin_chips_appear_above_the_input_from_a_short_command() {
    let dir = tmp("chips");
    let p = dir.join("rusty");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(
        p.join("plugin.toml"),
        "name = \"rusty\"\nversion = \"0.1.0\"\nkind = \"command\"\nprotocol = 1\n\n[permissions]\nexec = [\"printf\"]\n\n[[chip]]\nlabel = \"toolchain\"\ncommand = [\"printf\", \"rust 1.83\\n\"]\n\n[[chip]]\nlabel = \"silent\"\ncommand = [\"printf\", \"\"]\n",
    )
    .unwrap();
    unsafe { std::env::set_var("TBLOCKED_PLUGINS_DIR", &dir) };
    let mut a = app(None, None);
    a.rescan_plugins();
    let term = *a.panes.keys().next().unwrap();
    wait(&mut a, "the chip", |a| a.panes[&term].chips.iter().any(|(l, t)| l == "toolchain" && t == "rust 1.83"));
    // A chip with nothing to say is not shown.
    assert_eq!(a.panes[&term].chips.len(), 1, "{:?}", a.panes[&term].chips);
}

#[test]
fn a_plugin_block_action_answers_under_its_block() {
    let dir = tmp("blockact");
    let p = dir.join("shout");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(
        p.join("plugin.toml"),
        "name = \"shout\"\nversion = \"0.1.0\"\nkind = \"block-action\"\ncommand = [\"python3\", \"main.py\"]\nprotocol = 1\n\n[block_action]\nlabel = \"shout\"\nwhen = \"always\"\n",
    )
    .unwrap();
    std::fs::write(
        p.join("main.py"),
        r#"import json, sys
def send(m): print(json.dumps(m), flush=True)
sys.stdin.readline()
send({"type": "hello", "protocol": 1})
for line in sys.stdin:
    m = json.loads(line)
    if m.get("type") == "invoke":
        b = m["block"]
        send({"type": "render", "target": "block", "view": {"type": "col", "children": [
            {"type": "text", "value": "got: " + b["command"]},
            {"type": "text", "value": "output: " + b["output"].strip(), "tone": "dim"}]}})
"#,
    )
    .unwrap();
    unsafe { std::env::set_var("TBLOCKED_PLUGINS_DIR", &dir) };
    let mut a = app(None, None);
    a.rescan_plugins();
    wait(&mut a, "prompt", |a| a.terminal_pane().is_some_and(|p| p.idle_at_prompt()));
    let term = *a.panes.keys().next().unwrap();
    assert_eq!(a.panes[&term].ui.block_actions.len(), 1);
    typ(&mut a, "echo hi");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "the block finished", |a| {
        a.panes[&term].term().session.blocks.iter().any(|b| b.command == "echo hi" && !b.live)
    });
    let block = a.panes[&term].term().session.blocks.iter().find(|b| b.command == "echo hi").unwrap().id;
    a.block_action(term, block, tb_app::BlockAction::Plugin(0));
    relayout(&mut a); // "running…" is laid out under the block
    wait(&mut a, "the answer", |a| {
        a.panes[&term].ui.results.get(&block).is_some_and(|r| r.view.text().contains("got: echo hi"))
    });
    assert!(a.panes[&term].ui.results[&block].view.text().contains("output: hi"));
    relayout(&mut a);
    // ✕ removes it.
    let hit = a
        .geometry
        .hits
        .iter()
        .rev()
        .find(|(_, h)| matches!(h, tb_app::Hit::Block(_, _, tb_app::BlockPart::CloseResult)))
        .map(|(r, _)| *r)
        .expect("a close hit");
    a.pointer_moved((hit.x + hit.w / 2.0, hit.y + hit.h / 2.0), Mods::default());
    a.pointer_down(MouseButton::Left, Mods::default());
    assert!(a.panes[&term].ui.results.is_empty());
}

#[test]
fn plugin_decorations_count_lines_in_the_block_header() {
    let dir = tmp("deco");
    let p = dir.join("errs");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(
        p.join("plugin.toml"),
        "name = \"errs\"\nversion = \"0.1.0\"\nkind = \"command\"\nprotocol = 1\n\n[[decoration]]\nregex = \"^error\"\ncount = \"error\"\ntone = \"err\"\n\n[[decoration]]\nregex = \"src/[a-z_]+\\\\.rs\"\naction = \"open\"\n",
    )
    .unwrap();
    unsafe { std::env::set_var("TBLOCKED_PLUGINS_DIR", &dir) };
    let mut a = app(None, None);
    a.rescan_plugins();
    wait(&mut a, "prompt", |a| a.terminal_pane().is_some_and(|p| p.idle_at_prompt()));
    let term = *a.panes.keys().next().unwrap();
    typ(&mut a, "printf 'error: a\\nerror: b\\nfine\\nsee src/lib.rs now\\n'");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "the counts", |a| {
        a.panes[&term].ui.deco_counts.values().any(|v| v.iter().any(|(l, _, n)| l == "error" && *n == 2))
    });
    // The link rule is compiled for the block list (a unit test checks the spans).
    assert_eq!(a.panes[&term].ui.decorations.iter().filter(|r| r.open).count(), 1);
}

#[test]
fn cmd_f_searches_the_visible_text_of_a_widget_pane() {
    let dir = tmp("widgetfind");
    let p = dir.join("lines");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("plugin.toml"), "name = \"lines\"\nversion = \"0.1.0\"\nkind = \"widget\"\ncommand = [\"python3\", \"main.py\"]\nprotocol = 1\n").unwrap();
    std::fs::write(
        p.join("main.py"),
        r#"import json, sys
def send(m): print(json.dumps(m), flush=True)
sys.stdin.readline()
send({"type": "hello", "protocol": 1})
rows = ["alpha one"] + ["filler %d" % i for i in range(60)] + ["beta", "the ALPHA two"]
send({"type": "render", "view": {"type": "col", "children": [{"type": "text", "value": r} for r in rows]}})
for l in sys.stdin: pass
"#,
    )
    .unwrap();
    unsafe { std::env::set_var("TBLOCKED_PLUGINS_DIR", &dir) };
    let mut a = app(None, None);
    a.rescan_plugins();
    a.dispatch(Action::PluginWidget(0));
    wait(&mut a, "the plugin renders", |a| a.widgets.values().any(|w| w.view.text().contains("alpha one")));
    relayout(&mut a);
    let id = *a.widgets.keys().next().unwrap();
    assert_eq!(a.focused_id(), id);
    // ⌘F opens the bar; typing a query highlights (case-insensitively): two runs match.
    key(&mut a, Key::Char("f".into()), Mods { cmd: true, ..Mods::default() });
    assert!(a.widgets[&id].find.is_some());
    for c in "alpha".chars() {
        let s = c.to_string();
        a.handle(InputEvent::Key { key: Key::Char(s.clone()), text: Some(s), mods: Mods::default() });
    }
    relayout(&mut a);
    assert_eq!(a.geometry.pane(id).unwrap().finds.len(), 2, "{:?}", a.geometry.pane(id).unwrap().finds);
    // ↩ goes to the next match: the pane scrolls down to "the ALPHA two".
    assert_eq!(a.widgets[&id].scroll, 0.0);
    key(&mut a, Key::Enter, Mods::default());
    relayout(&mut a);
    assert_eq!(a.widgets[&id].find.as_ref().unwrap().current, 1);
    assert!(a.widgets[&id].scroll > 0.0, "scrolled to the second match");
    // Esc closes the bar and the view is back to normal.
    key(&mut a, Key::Escape, Mods::default());
    relayout(&mut a);
    assert!(a.widgets[&id].find.is_none());
    assert!(a.geometry.pane(id).unwrap().finds.is_empty());
}

#[test]
fn a_command_asking_a_question_gets_the_keys() {
    // Issue #15: `docker system prune` style `[y/N]` prompts read in canonical mode.
    let mut a = app(None, None);
    wait(&mut a, "prompt", |a| a.terminal_pane().is_some_and(|p| p.idle_at_prompt()));
    typ(&mut a, "printf 'continue? [y/N] '; read ans; echo got-$ans");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "the program has the keys", |a| {
        a.terminal_pane().is_some_and(|p| p.mode == InputMode::Running && p.program_has_keys())
    });
    typ(&mut a, "y");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "the answer arrived", |a| {
        a.terminal_pane()
            .is_some_and(|p| p.term().session.blocks.iter().any(|b| !b.live && b.out.plain_text().contains("got-y")))
    });
}

#[test]
fn a_program_in_raw_mode_gets_the_keys_and_cmd_j_takes_them_back() {
    // Issue #15: claude, fzf and REPLs switch the tty to raw mode, often silently.
    let mut a = app(None, None);
    wait(&mut a, "prompt", |a| a.terminal_pane().is_some_and(|p| p.idle_at_prompt()));
    typ(&mut a, "read -k 1 c; echo got-$c");
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "the program has the keys", |a| {
        a.terminal_pane().is_some_and(|p| p.mode == InputMode::Running && p.program_has_keys())
    });
    // ⌘J: type ahead instead; ⌘J again: back to the program.
    assert!(a.dispatch(Action::ToggleInput));
    assert!(a.terminal_pane().unwrap().typing_ahead());
    assert!(a.dispatch(Action::ToggleInput));
    assert!(!a.terminal_pane().unwrap().typing_ahead());
    typ(&mut a, "x");
    wait(&mut a, "the key arrived", |a| {
        a.terminal_pane()
            .is_some_and(|p| p.term().session.blocks.iter().any(|b| !b.live && b.out.plain_text().contains("got-x")))
    });
}

#[test]
fn panes_swap_with_their_neighbour_and_keep_focus() {
    // Issue #17: ⌃⇧⌘ arrows.
    let mut a = app(None, None);
    let first = a.focused_id();
    a.dispatch(Action::SplitRight);
    relayout(&mut a);
    let second = a.focused_id();
    assert_eq!(a.tab().tree.leaves(), vec![first, second]);
    assert!(a.dispatch(Action::SwapPane(tb_layout::Direction::Left)));
    relayout(&mut a);
    assert_eq!(a.tab().tree.leaves(), vec![second, first]);
    assert_eq!(a.focused_id(), second);
    assert!(!a.dispatch(Action::SwapPane(tb_layout::Direction::Left)), "nothing further left");
}

// ---- Files widget (issue #16) ----------------------------------------------------------

fn files_item(a: &App, w: u64, name: &str) -> tb_scene::Rect {
    let f = a.widgets[&w].files.as_ref().unwrap();
    let i = f.listing.entries.iter().position(|e| e.name == name).unwrap_or_else(|| panic!("no entry {name}"));
    let id = tb_widgets::files::item_id(f.generation, i);
    find(a, |h| matches!(h, Hit::Widget(p, t) if *p == w && *t == id))
}

fn double_click(a: &mut App, r: tb_scene::Rect) {
    let (x, y) = center(r);
    a.pointer_moved((x, y), Mods::default());
    a.pointer_down(MouseButton::Left, Mods::default());
    a.pointer_up(MouseButton::Left, Mods::default());
    relayout(a);
    a.pointer_down(MouseButton::Left, Mods::default());
    a.pointer_up(MouseButton::Left, Mods::default());
    relayout(a);
}

#[test]
fn the_files_widget_lists_folders_and_opens_files_in_one_vim() {
    let dir = tmp("files").canonicalize().unwrap();
    let work = dir.join("work");
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::write(work.join("a.txt"), "a").unwrap();
    std::fs::write(work.join("b b.txt"), "b").unwrap();
    std::fs::write(work.join("sub/inner.rs"), "").unwrap();
    // A stand-in for vim: logs its arguments, then everything typed to it.
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join("vim.log");
    let vim = bin.join("vim");
    std::fs::write(
        &vim,
        format!("#!/bin/sh\nprintf 'args:%s\\n' \"$*\" >> '{0}'\nstty raw -echo\nexec cat >> '{0}'\n", log.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&vim, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let config = dir.join("config.toml");
    std::fs::write(&config, format!("[general]\neditor = \"{}\"\n", vim.display())).unwrap();

    let mut a = app(Some(&config), None);
    wait(&mut a, "prompt", |a| a.terminal_pane().is_some_and(|p| p.idle_at_prompt()));
    let term = a.focused_id();
    typ(&mut a, &format!("cd '{}'", work.display()));
    key(&mut a, Key::Enter, Mods::default());
    wait(&mut a, "cd", |a| {
        a.panes[&term].cwd.as_deref().and_then(|c| c.canonicalize().ok()).as_deref() == Some(work.as_path())
    });
    wait(&mut a, "prompt after cd", |a| a.panes[&term].idle_at_prompt());

    // It opens in the terminal's folder: `..`, folders, then files.
    a.dispatch(Action::Widget(tb_widgets::Kind::Files));
    relayout(&mut a);
    let w = a.focused_id();
    let names: Vec<String> =
        a.widgets[&w].files.as_ref().unwrap().listing.entries.iter().map(|e| e.name.clone()).collect();
    assert_eq!(names, ["..", "sub", "a.txt", "b b.txt"]);
    // Nothing on a timer: once due timers ran, nothing is due right away.
    a.on_timer(Instant::now());
    assert!(a.next_deadline().is_none_or(|t| t > Instant::now()), "the files widget needs no timer");

    // A click on a folder goes in; ⌫ comes back with the folder selected.
    let (x, y) = center(files_item(&a, w, "sub"));
    click(&mut a, x, y);
    assert!(a.widgets[&w].files.as_ref().unwrap().listing.dir.ends_with("sub"));
    std::thread::sleep(Duration::from_millis(450)); // not the second half of a double-click
    key(&mut a, Key::Backspace, Mods::default());
    let f = a.widgets[&w].files.as_ref().unwrap();
    assert_eq!(f.listing.dir, work);
    assert_eq!(f.listing.entries[f.selected].name, "sub");
    // ↓ moves the selection.
    key(&mut a, Key::Down, Mods::default());
    let f = a.widgets[&w].files.as_ref().unwrap();
    assert_eq!(f.listing.entries[f.selected].name, "a.txt");

    // Double-click a file: a new terminal next to the widget runs the editor on it.
    let panes_before = a.panes.len();
    let r = files_item(&a, w, "a.txt");
    double_click(&mut a, r);
    assert_eq!(a.panes.len(), panes_before + 1);
    let vim_pane = a.focused_id();
    assert!(a.panes.contains_key(&vim_pane) && a.tab().tree.contains(vim_pane));
    wait(&mut a, "vim started", |_| std::fs::read_to_string(&log).is_ok_and(|s| s.contains("args:a.txt")));
    wait(&mut a, "vim running", |a| a.panes[&vim_pane].mode == InputMode::Running);

    // Another file: the same vim saves and edits it (no second pane).
    std::thread::sleep(Duration::from_millis(450));
    let r = files_item(&a, w, "b b.txt");
    double_click(&mut a, r);
    assert_eq!(a.panes.len(), panes_before + 1);
    assert_eq!(a.focused_id(), vim_pane);
    let want = format!("\x1c\x0e:update | edit {}/b\\ b.txt\r", work.display());
    wait(&mut a, "switch keys", |_| std::fs::read_to_string(&log).is_ok_and(|s| s.contains(&want)));

    // The connected pane closed: the next file gets a new one.
    a.close_pane(vim_pane);
    relayout(&mut a);
    std::thread::sleep(Duration::from_millis(450));
    let r = files_item(&a, w, "a.txt");
    double_click(&mut a, r);
    assert_eq!(a.panes.len(), panes_before + 1);
    assert_ne!(a.focused_id(), vim_pane);
    assert!(a.panes.contains_key(&a.focused_id()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Press a pane's header, move to `to` (relayout so the drag is drawn), release.
fn drag_header(a: &mut App, pane: tb_layout::PaneId, to: (f32, f32), release: bool) {
    let h = a.geometry.pane(pane).unwrap().header;
    let from = (h.x + 30.0, h.y + h.h / 2.0);
    a.pointer_moved(from, Mods::default());
    a.pointer_down(MouseButton::Left, Mods::default());
    a.pointer_moved((from.0 + 20.0, from.1 + 20.0), Mods::default());
    a.pointer_moved(to, Mods::default());
    relayout(a);
    if release {
        a.pointer_up(MouseButton::Left, Mods::default());
        relayout(a);
    }
}

#[test]
fn panes_move_by_dragging_their_header() {
    // Issue #17, FEATURES §18 (demo 08, variant A).
    use tb_layout::Direction;
    let mut a = app(None, None);
    let p1 = a.focused_id();
    a.dispatch(Action::SplitRight);
    let p2 = a.focused_id();
    a.dispatch(Action::SplitDown);
    let p3 = a.focused_id();
    relayout(&mut a);
    assert_eq!(a.tab().tree.leaves(), vec![p1, p2, p3]);

    // Onto the lower part of pane 3: below it.
    let r = a.geometry.pane(p3).unwrap().rect;
    drag_header(&mut a, p1, (r.x + r.w / 2.0, r.y + r.h * 0.8), false);
    let dv = a.pane_drag_view().expect("dragging");
    assert_eq!(dv.drop, Some(tb_app::PaneDrop::Beside(p3, Direction::Down)));
    assert!(dv.preview.is_some());
    a.pointer_up(MouseButton::Left, Mods::default());
    relayout(&mut a);
    assert_eq!(a.tab().tree.leaves(), vec![p2, p3, p1]);
    assert_eq!(a.focused_id(), p1);

    // The centre of pane 2 swaps.
    let c = center(a.geometry.pane(p2).unwrap().rect);
    drag_header(&mut a, p1, c, true);
    assert_eq!(a.tab().tree.leaves(), vec![p1, p3, p2]);

    // Esc cancels.
    let c = center(a.geometry.pane(p3).unwrap().rect);
    drag_header(&mut a, p2, c, false);
    assert!(a.handle(InputEvent::Key { key: Key::Escape, text: None, mods: Mods::default() }));
    a.pointer_up(MouseButton::Left, Mods::default());
    assert_eq!(a.tab().tree.leaves(), vec![p1, p3, p2]);

    // Near the left edge of the whole tab: along it.
    let area = a.geometry.panes_area;
    drag_header(&mut a, p2, (area.x + 4.0, area.y + area.h / 2.0), true);
    assert_eq!(a.tab().tree.leaves()[0], p2);
    assert!(
        matches!(&a.tab().tree.root, Node::Split { dir: tb_layout::Dir::Row, children } if children[0].0 == Node::Leaf(p2))
    );

    // Onto ＋: a tab of its own; then onto tab 1: back in it.
    let plus = center(a.geometry.new_tab);
    drag_header(&mut a, p3, plus, true);
    assert_eq!(a.tabs.len(), 2);
    assert_eq!(a.active, 1);
    assert_eq!(a.tab().tree.leaves(), vec![p3]);
    let tab1 = center(a.geometry.tabs[0].0);
    drag_header(&mut a, p3, tab1, true);
    assert_eq!(a.tabs.len(), 1, "the emptied tab closes");
    assert_eq!(a.active, 0);
    assert!(a.tab().tree.contains(p3));
    assert_eq!(a.focused_id(), p3);
    assert!(a.panes.contains_key(&p3), "the shell kept running");

    // A plain click on a header is still just a click.
    let h = a.geometry.pane(p1).unwrap().header;
    let before = a.tab().tree.leaves();
    click(&mut a, h.x + 30.0, h.y + h.h / 2.0);
    assert_eq!(a.tab().tree.leaves(), before);
    assert_eq!(a.focused_id(), p1);
}
