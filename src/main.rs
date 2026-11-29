//! tblocked binary: the only place that knows about winit (ARCHITECTURE §3.1).
//! Translates winit events into `tb_app` input, asks `tb-ui` for a Geometry and a Scene
//! and hands the Scene to `tb-render`. Render on damage only: the event loop sleeps
//! (`ControlFlow::Wait`) until input, PTY output or a timer needs it.
//!
//! Flags:
//!   --config <path>     use this config.toml instead of ~/.config/tblocked/config.toml
//!   --no-session        don't restore or save the session (tabs, splits, cwds)
//!
//! Measurement flags (ARCHITECTURE §15.2); any of them implies --no-session:
//!   --run <cmd>         run `cmd` once the shell is ready (through the submit protocol);
//!                       repeat for several commands, one block each
//!   --type <text>       once the shell is idle, type `text` into the editor (\t = Tab,
//!                       \n = ↩); for visual checks of the editor
//!   --exit-after <secs> quit by itself after that long
//!   --script <file>     play timed steps (type, wait, action…) once the shell is ready; see script.rs
//!   --fullscreen        start borderless fullscreen (for screen recordings)
//!   --stats             print counters as one JSON line on stdout at exit
//!   --snapshot <png>    at exit, render the last frame offscreen into a PNG
//!   --action <name>     dispatch an action at startup (names as in `[keys]`, e.g.
//!                       split_right, magnify, theme_drawer); repeat, run in order before
//!                       the --run commands, which go to the pane focused afterwards
//!   --then <name>       dispatch an action once the --run commands are done and the shell
//!                       is idle (before --type), e.g. search, select_prev_block,
//!                       filter_lines; repeat, run in order

mod png;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tb_app::{App, AppOptions, InputEvent, Key, Mods, MouseButton};
use tb_layout::Dir;
use tb_render::Renderer;
mod script;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::MouseButton as WButton;
use winit::event::{ElementState, KeyEvent, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WKey, ModifiersKeyState, ModifiersState, NamedKey};
use winit::platform::macos::{OptionAsAlt, WindowAttributesExtMacOS, WindowExtMacOS};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, Window, WindowId};

#[derive(Default)]
struct Args {
    run: Vec<String>,
    typed: Option<String>,
    exit_after: Option<Duration>,
    stats: bool,
    fullscreen: bool,
    script: Option<std::path::PathBuf>,
    snapshot: Option<std::path::PathBuf>,
    config: Option<std::path::PathBuf>,
    no_session: bool,
    actions: Vec<tb_app::Action>,
    then: Vec<tb_app::Action>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--run" => args.run.push(it.next().ok_or("--run needs a command")?),
            "--type" => args.typed = Some(it.next().ok_or("--type needs text")?),
            "--exit-after" => {
                let s: f64 = it.next().ok_or("--exit-after needs seconds")?.parse().map_err(|_| "bad seconds")?;
                args.exit_after = Some(Duration::from_secs_f64(s));
            }
            "--stats" => args.stats = true,
            "--fullscreen" => args.fullscreen = true,
            "--script" => args.script = Some(it.next().ok_or("--script needs a file")?.into()),
            "--snapshot" => args.snapshot = Some(it.next().ok_or("--snapshot needs a path")?.into()),
            "--config" => args.config = Some(it.next().ok_or("--config needs a path")?.into()),
            "--no-session" => args.no_session = true,
            "--then" => {
                let name = it.next().ok_or("--then needs a name")?;
                args.then.push(tb_app::Action::parse(&name).ok_or(format!("unknown action: {name}"))?);
            }
            "--action" => {
                let name = it.next().ok_or("--action needs a name")?;
                args.actions.push(tb_app::Action::parse(&name).ok_or(format!("unknown action: {name}"))?);
            }
            "-h" | "--help" => {
                println!(
                    "usage: tblocked [--config <path>] [--no-session] [--action <name>]… [--run <cmd>]… [--then <name>]… [--type <text>] [--exit-after <secs>] [--stats] [--fullscreen] [--script <file>] [--snapshot <png>]"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let measuring = !args.run.is_empty()
        || args.typed.is_some()
        || args.exit_after.is_some()
        || args.snapshot.is_some()
        || args.script.is_some()
        || !args.actions.is_empty()
        || !args.then.is_empty();
    args.no_session |= measuring;
    Ok(args)
}

/// Wakes the event loop from the IO thread, at most one pending wake at a time.
#[derive(Clone)]
struct Wake;

struct Running {
    window: Arc<Window>,
    renderer: Renderer,
    app: App,
    cursor: CursorIcon,
    /// The window lets the desktop show through (theme window opacity below 1).
    transparent: bool,
}

impl Running {
    fn win(&self) -> tb_ui::Window {
        let size = self.window.inner_size();
        tb_ui::Window {
            width: size.width as f32,
            height: size.height as f32,
            scale: self.window.scale_factor() as f32,
            cell: self.renderer.cell_metrics(),
            small: self.renderer.small_metrics(),
        }
    }

    /// Lay out (resizing PTYs whose pane changed size), then build the scene.
    fn frame(&mut self) -> tb_scene::Scene {
        let g = tb_ui::layout(&self.app, &self.win(), Instant::now());
        self.app.set_geometry(g);
        let frame = tb_ui::build(&self.app, &self.app.geometry);
        for (id, max_scroll, origin) in frame.panes {
            self.app.after_frame(id, max_scroll, origin);
        }
        let transparent = frame.scene.background.opacity < 1.0;
        if transparent != self.transparent {
            self.transparent = transparent;
            self.window.set_transparent(transparent);
        }
        frame.scene
    }

    /// Only the geometry (for hit-testing right after a state change, before a redraw).
    fn relayout(&mut self) {
        let g = tb_ui::layout(&self.app, &self.win(), Instant::now());
        self.app.set_geometry(g);
    }

    fn update_cursor(&mut self) {
        let icon = match self.app.resize_cursor() {
            Some(Dir::Row) => CursorIcon::ColResize,
            Some(Dir::Col) => CursorIcon::RowResize,
            None => CursorIcon::Default,
        };
        if icon != self.cursor {
            self.cursor = icon;
            self.window.set_cursor(icon);
        }
    }
}

fn option_as_alt(s: &str) -> OptionAsAlt {
    match s {
        "right" => OptionAsAlt::OnlyRight,
        "both" => OptionAsAlt::Both,
        "none" => OptionAsAlt::None,
        _ => OptionAsAlt::OnlyLeft,
    }
}

struct Main {
    args: Args,
    proxy: EventLoopProxy<Wake>,
    wake_pending: Arc<AtomicBool>,
    io: tb_io::Io,
    running: Option<Running>,
    started: Instant,
    exit_at: Option<Instant>,
    script: Option<script::Script>,
    exiting: bool,
    mods: ModifiersState,
    lalt: bool,
    ralt: bool,
    wakes: Arc<AtomicU64>,
    redraw_requests: u64,
    event_loop_wakeups: u64,
    /// Wakeups by cause: a timer deadline, window events, IO wakes.
    timer_wakeups: u64,
    window_events: u64,
    /// The window is fully hidden: build no frames (macOS presents nothing anyway).
    occluded: bool,
    last_frame: Option<Instant>,
    /// A redraw held back by the frame cap.
    redraw_at: Option<Instant>,
    /// Frame cap while output streams (ARCHITECTURE §9.4, `max_fps`).
    frame_min: Duration,
}

impl Main {
    fn request_redraw(&mut self) {
        let Some(r) = &self.running else { return };
        self.redraw_requests += 1;
        if self.occluded {
            return;
        }
        match self.last_frame {
            Some(t) if t.elapsed() < self.frame_min => {
                self.redraw_at.get_or_insert(t + self.frame_min);
            }
            _ => r.window.request_redraw(),
        }
    }

    fn print_stats(&self) {
        if !self.args.stats {
            return;
        }
        let (frames, bytes, io_wakes, blocks, frozen, panes) = match &self.running {
            Some(r) => {
                let (blocks, frozen) = match r.app.terminal_pane() {
                    // One lock for both (the guard is not reentrant).
                    Some(p) => {
                        let t = p.term();
                        (t.session.blocks.len(), t.session.frozen_heap_bytes())
                    }
                    None => (0, 0),
                };
                (
                    r.renderer.frames,
                    r.app.counters.bytes_read.load(Ordering::Relaxed),
                    r.app.counters.io_wakes.load(Ordering::Relaxed),
                    blocks,
                    frozen,
                    r.app.panes.len(),
                )
            }
            None => (0, 0, 0, 0, 0, 0),
        };
        println!(
            "{{\"uptime_s\":{:.2},\"frames\":{},\"redraw_requests\":{},\"ui_wakes_from_io\":{},\"io_wakes\":{},\"event_loop_wakeups\":{},\"timer_wakeups\":{},\"window_events\":{},\"pty_bytes\":{},\"panes\":{},\"blocks\":{},\"frozen_bytes\":{}}}",
            self.started.elapsed().as_secs_f64(),
            frames,
            self.redraw_requests,
            self.wakes.load(Ordering::Relaxed),
            io_wakes,
            self.event_loop_wakeups,
            self.timer_wakeups,
            self.window_events,
            bytes,
            panes,
            blocks,
            frozen
        );
    }

    fn exit(&mut self, el: &ActiveEventLoop) {
        if std::mem::replace(&mut self.exiting, true) {
            return;
        }
        if let Some(r) = &mut self.running {
            r.app.shutdown();
        }
        self.print_stats();
        self.write_snapshot();
        self.io.shutdown();
        el.exit();
    }

    fn write_snapshot(&mut self) {
        let (Some(path), Some(r)) = (self.args.snapshot.clone(), &mut self.running) else { return };
        let scene = r.frame();
        match r.renderer.snapshot(&scene) {
            Ok((w, h, rgba)) => {
                if let Err(e) = std::fs::write(&path, png::encode_rgba(w, h, &rgba)) {
                    eprintln!("tblocked: cannot write {}: {e}", path.display());
                }
            }
            Err(e) => eprintln!("tblocked: snapshot failed: {e}"),
        }
    }

    fn mods(&self) -> Mods {
        // Which ⌥ is Meta follows `option_as_meta` (FEATURES §5); the other composes.
        let meta = self.running.as_ref().map_or("left", |r| r.app.config.general.option_as_meta.as_str());
        let (l_meta, r_meta) = match meta {
            "right" => (false, true),
            "both" => (true, true),
            "none" => (false, false),
            _ => (true, false),
        };
        Mods {
            shift: self.mods.shift_key(),
            ctrl: self.mods.control_key(),
            alt_left: (self.lalt && l_meta) || (self.ralt && r_meta),
            alt_right: (self.lalt && !l_meta) || (self.ralt && !r_meta),
            cmd: self.mods.super_key(),
        }
    }

    /// After anything that may have changed app state: quit, config, redraw.
    /// Advance `--script`: run every step that is due (or the next typed character).
    fn drive_script(&mut self, el: &ActiveEventLoop) {
        let (Some(r), Some(sc)) = (&mut self.running, &mut self.script) else { return };
        let idle = r.app.terminal_pane().is_some_and(|p| p.idle_at_prompt());
        if !sc.started {
            if !idle {
                return;
            }
            sc.started = true;
            sc.due = Instant::now();
        }
        let mut dirty = false;
        let mut quit = false;
        loop {
            let now = Instant::now();
            if now < sc.due {
                break;
            }
            if let Some(c) = sc.chars.pop_front() {
                r.app.handle(InputEvent::Key {
                    key: Key::Char(c.to_string()),
                    text: Some(c.to_string()),
                    mods: Mods::default(),
                });
                sc.due = now + sc.char_delay();
                dirty = true;
                break;
            }
            let Some(step) = sc.steps.pop_front() else { break };
            match step {
                script::Step::Wait(s) => sc.due = now + Duration::from_secs_f64(s),
                script::Step::WaitIdle => {
                    if !idle {
                        sc.steps.push_front(script::Step::WaitIdle);
                        sc.due = now + Duration::from_millis(100);
                        break;
                    }
                }
                script::Step::Type(t) => sc.chars.extend(t.chars()),
                script::Step::Enter => {
                    r.app.handle(InputEvent::Key { key: Key::Enter, text: Some("\n".into()), mods: Mods::default() });
                    dirty = true;
                    // The shell needs a moment to leave the prompt before wait_idle can mean anything.
                    sc.due = now + Duration::from_millis(250);
                }
                script::Step::Key(k) => {
                    r.app.handle(InputEvent::Key { key: k, text: None, mods: Mods::default() });
                    dirty = true;
                }
                script::Step::Speed(ms) => sc.char_ms = ms,
                script::Step::Action(a) => {
                    r.relayout();
                    r.app.dispatch(a);
                    r.relayout();
                    dirty = true;
                }
                script::Step::Exit => {
                    quit = true;
                    break;
                }
            }
        }
        if quit {
            self.exit(el);
        } else if dirty {
            self.after(el, true);
        }
    }

    fn after(&mut self, el: &ActiveEventLoop, redraw: bool) {
        let Some(r) = &mut self.running else { return };
        if r.app.quit {
            self.exit(el);
            return;
        }
        if std::mem::take(&mut r.app.config_changed) {
            let g = r.app.config.general.clone();
            r.window.set_option_as_alt(option_as_alt(&g.option_as_meta));
            self.frame_min = Duration::from_secs_f64(1.0 / g.max_fps as f64);
            let scale = r.window.scale_factor() as f32;
            if let Err(e) = r.renderer.set_font_size(g.font_size, scale) {
                log::error!("{e}");
            }
            self.request_redraw();
            return;
        }
        if redraw {
            // Keep hit regions current for the next pointer event.
            r.relayout();
            r.update_cursor();
            self.request_redraw();
        }
    }
}

fn map_key(ev: &KeyEvent, mods: &Mods) -> Key {
    // With ⌘ or ⌃ held, match bindings on the unmodified key (⌘⇧[ is "[", ⌃⇧1 is "1").
    let logical = if mods.cmd || mods.ctrl { ev.key_without_modifiers() } else { ev.logical_key.clone() };
    match &logical {
        WKey::Named(n) => match n {
            NamedKey::Enter => Key::Enter,
            NamedKey::Tab => Key::Tab,
            NamedKey::Backspace => Key::Backspace,
            NamedKey::Escape => Key::Escape,
            NamedKey::Space => Key::Space,
            NamedKey::ArrowUp => Key::Up,
            NamedKey::ArrowDown => Key::Down,
            NamedKey::ArrowLeft => Key::Left,
            NamedKey::ArrowRight => Key::Right,
            NamedKey::Home => Key::Home,
            NamedKey::End => Key::End,
            NamedKey::PageUp => Key::PageUp,
            NamedKey::PageDown => Key::PageDown,
            NamedKey::Insert => Key::Insert,
            NamedKey::Delete => Key::Delete,
            NamedKey::F1 => Key::F(1),
            NamedKey::F2 => Key::F(2),
            NamedKey::F3 => Key::F(3),
            NamedKey::F4 => Key::F(4),
            NamedKey::F5 => Key::F(5),
            NamedKey::F6 => Key::F(6),
            NamedKey::F7 => Key::F(7),
            NamedKey::F8 => Key::F(8),
            NamedKey::F9 => Key::F(9),
            NamedKey::F10 => Key::F(10),
            NamedKey::F11 => Key::F(11),
            NamedKey::F12 => Key::F(12),
            _ => Key::Other,
        },
        WKey::Character(s) => Key::Char(s.to_string()),
        _ => Key::Other,
    }
}

impl ApplicationHandler<Wake> for Main {
    fn new_events(&mut self, el: &ActiveEventLoop, cause: StartCause) {
        self.event_loop_wakeups += 1;
        if let StartCause::ResumeTimeReached { .. } = cause {
            self.timer_wakeups += 1;
            let now = Instant::now();
            if self.redraw_at.is_some_and(|t| now >= t) {
                self.redraw_at = None;
                if let Some(r) = &self.running {
                    r.window.request_redraw();
                }
            }
            if self.exit_at.is_some_and(|t| now >= t) {
                self.exit(el);
                return;
            }
            let due = self.running.as_mut().is_some_and(|r| r.app.on_timer(now));
            self.after(el, due);
        }
    }

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        // The config decides the font and ⌥ before the window exists.
        let config_path = self.args.config.clone().or_else(tb_config::default_path);
        let general = config_path
            .as_deref()
            .and_then(|p| tb_config::Config::load(p).ok())
            .map(|(c, _)| c.general)
            .unwrap_or_default();
        self.frame_min = Duration::from_secs_f64(1.0 / general.max_fps as f64);
        let mut attrs = Window::default_attributes()
            .with_title("tblocked")
            .with_inner_size(LogicalSize::new(980.0, 620.0))
            .with_min_inner_size(LogicalSize::new(420.0, 260.0))
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
            .with_option_as_alt(option_as_alt(&general.option_as_meta));
        if self.args.fullscreen {
            attrs = attrs.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        let window = match el.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("tblocked: cannot create window: {e}");
                el.exit();
                return;
            }
        };
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let renderer = match Renderer::new(window.clone(), size.width, size.height, scale, general.font_size) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("tblocked: cannot start the renderer: {e}");
                el.exit();
                return;
            }
        };
        let proxy = self.proxy.clone();
        let pending = self.wake_pending.clone();
        let wakes = self.wakes.clone();
        let waker: tb_app::Waker = Arc::new(move || {
            if !pending.swap(true, Ordering::AcqRel) {
                wakes.fetch_add(1, Ordering::Relaxed);
                let _ = proxy.send_event(Wake);
            }
        });
        // A first guess at a pane's grid; the first layout corrects it.
        let cell = renderer.cell_metrics();
        let grid = tb_term::GridSize {
            cols: ((size.width as f32 * 0.9) / cell.width) as u16,
            rows: ((size.height as f32 * 0.8) / cell.height) as u16,
            cell_w: cell.width as u16,
            cell_h: cell.height as u16,
        };
        let opts = AppOptions {
            grid,
            config_path,
            session_path: if self.args.no_session { None } else { tb_app::session::default_path() },
        };
        let app = match App::new(opts, self.io.clone(), waker) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("tblocked: cannot start the shell: {e}");
                el.exit();
                return;
            }
        };
        let mut r = Running { window, renderer, app, cursor: CursorIcon::Default, transparent: false };
        for a in &self.args.actions {
            // Each action sees the layout the previous one produced (⌘N picks a side).
            r.relayout();
            r.app.dispatch(*a);
        }
        let app = &mut r.app;
        let mut history = std::mem::take(&mut app.history);
        for cmd in &self.args.run {
            // Queued: one per prompt, starting at the shell's first.
            if app.terminal_pane().is_some() {
                app.focused_pane_mut().run_command(cmd, &mut history);
            }
        }
        app.history = history;
        r.relayout();
        self.running = Some(r);
        self.request_redraw();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, _: Wake) {
        // Clear first, so output arriving while we work triggers a new wake.
        self.wake_pending.store(false, Ordering::Release);
        let Some(r) = &mut self.running else { return };
        let mut dirty = r.app.poll();
        let idle = r.app.terminal_pane().is_some_and(|p| p.idle_at_prompt());
        if idle && !self.args.then.is_empty() {
            for a in std::mem::take(&mut self.args.then) {
                // Each action sees the layout the previous one left (scroll targets, hits).
                r.app.dispatch(a);
                r.relayout();
            }
            dirty = true;
        }
        if idle && let Some(text) = self.args.typed.take() {
            for c in text.chars() {
                let key = match c {
                    '\t' => Key::Tab,
                    '\n' => Key::Enter,
                    c => Key::Char(c.to_string()),
                };
                r.app.handle(InputEvent::Key { key, text: Some(c.to_string()), mods: Mods::default() });
            }
            dirty = true;
        }
        self.after(el, dirty);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        self.window_events += 1;
        log::debug!("window event: {event:?}");
        match event {
            WindowEvent::CloseRequested => self.exit(el),
            WindowEvent::Resized(size) => {
                if let Some(r) = &mut self.running {
                    r.renderer.resize(size.width, size.height);
                }
                self.after(el, true);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(r) = &mut self.running
                    && let Err(e) = r.renderer.set_scale(scale_factor as f32)
                {
                    log::error!("{e}");
                }
                self.after(el, true);
            }
            WindowEvent::Occluded(o) => {
                self.occluded = o;
                if !o {
                    self.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if self.occluded {
                    return;
                }
                self.last_frame = Some(Instant::now());
                self.redraw_at = None;
                let Some(r) = &mut self.running else { return };
                let scene = r.frame();
                r.window.pre_present_notify();
                if let Err(e) = r.renderer.render(&scene) {
                    log::error!("render: {e}");
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
                self.lalt = m.lalt_state() == ModifiersKeyState::Pressed;
                self.ralt = m.ralt_state() == ModifiersKeyState::Pressed;
            }
            WindowEvent::Focused(f) => {
                let redraw = self.running.as_mut().is_some_and(|r| r.app.handle(InputEvent::Focus(f)));
                self.after(el, redraw);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let mods = self.mods();
                let key = map_key(&event, &mods);
                let Some(r) = &mut self.running else { return };
                let input = InputEvent::Key { key, text: event.text.as_ref().map(|t| t.to_string()), mods };
                let redraw = r.app.handle(input);
                self.after(el, redraw);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let mods = self.mods();
                let Some(r) = &mut self.running else { return };
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / r.renderer.cell_metrics().height,
                };
                let redraw = r.app.handle(InputEvent::Scroll { lines, cell: None, mods });
                self.after(el, redraw);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let mods = self.mods();
                let Some(r) = &mut self.running else { return };
                let before = r.app.geometry.hit(r.app.pointer.0, r.app.pointer.1);
                let pos = (position.x as f32, position.y as f32);
                let mut redraw = r.app.pointer_moved(pos, mods);
                if redraw {
                    r.relayout();
                }
                // Hover feedback: redraw when the pointer moves onto another element.
                redraw |= r.app.geometry.hit(pos.0, pos.1) != before;
                r.update_cursor();
                if redraw {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let mods = self.mods();
                let Some(r) = &mut self.running else { return };
                let button = match button {
                    WButton::Left => MouseButton::Left,
                    WButton::Middle => MouseButton::Middle,
                    WButton::Right => MouseButton::Right,
                    _ => return,
                };
                let redraw = match state {
                    ElementState::Pressed => r.app.pointer_down(button, mods),
                    ElementState::Released => r.app.pointer_up(button, mods),
                };
                self.after(el, redraw);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.drive_script(el);
        let timer = self.running.as_ref().and_then(|r| r.app.next_deadline());
        let script_due = self.script.as_ref().filter(|s| s.started && s.pending()).map(|s| s.due);
        let next = [timer, self.exit_at, self.redraw_at, script_due].into_iter().flatten().min();
        el.set_control_flow(match next {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        });
    }
}

struct StderrLog(log::LevelFilter);

impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= self.0 && m.target().starts_with("tb")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("[{} {}] {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some("plugin") {
        std::process::exit(tb_plugin::cli::run(&argv[1..]));
    }
    let level = match std::env::var("TBLOCKED_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("info") => log::LevelFilter::Info,
        _ => log::LevelFilter::Warn,
    };
    let _ = log::set_logger(Box::leak(Box::new(StderrLog(level)))).map(|()| log::set_max_level(level));

    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("tblocked: {e}");
            std::process::exit(2);
        }
    };
    let event_loop = match EventLoop::<Wake>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => {
            eprintln!("tblocked: {e}");
            std::process::exit(1);
        }
    };
    let (io, _io_thread) = match tb_io::Io::spawn() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("tblocked: cannot start the IO thread: {e}");
            std::process::exit(1);
        }
    };
    tb_ui::set_clock(tb_platform::time::local_hms);
    let started = Instant::now();
    let script = match args.script.as_deref().map(script::Script::load).transpose() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("tblocked: {e}");
            std::process::exit(2);
        }
    };
    let mut main = Main {
        exit_at: args.exit_after.map(|d| started + d),
        script,
        args,
        proxy: event_loop.create_proxy(),
        wake_pending: Arc::new(AtomicBool::new(false)),
        io,
        running: None,
        started,
        exiting: false,
        mods: ModifiersState::empty(),
        lalt: false,
        ralt: false,
        wakes: Arc::new(AtomicU64::new(0)),
        redraw_requests: 0,
        event_loop_wakeups: 0,
        timer_wakeups: 0,
        window_events: 0,
        occluded: false,
        last_frame: None,
        redraw_at: None,
        frame_min: Duration::from_micros(16_667),
    };
    if let Err(e) = event_loop.run_app(&mut main) {
        eprintln!("tblocked: {e}");
        std::process::exit(1);
    }
}
