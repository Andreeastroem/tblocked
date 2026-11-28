//! tblocked binary: the only place that knows about winit (ARCHITECTURE §3.1).
//! Translates winit events into `tb_app::InputEvent`, asks `tb-ui` for a Scene and hands
//! it to `tb-render`. Render on damage only: the event loop sleeps (`ControlFlow::Wait`)
//! until input, PTY output or a timer needs it.
//!
//! Measurement flags (ARCHITECTURE §15.2):
//!   --run <cmd>         type `cmd` + Enter into the shell once it has started
//!   --exit-after <secs> quit by itself after that long
//!   --stats             print counters as one JSON line on stdout at exit
//!   --snapshot <png>    at exit, render the last frame offscreen into a PNG

mod png;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tb_app::{App, AppOptions, InputEvent, Key, Mods};
use tb_render::Renderer;
use tb_ui::{Layout, Theme};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WKey, ModifiersKeyState, ModifiersState, NamedKey};
use winit::platform::macos::{OptionAsAlt, WindowAttributesExtMacOS};
use winit::window::{Window, WindowId};

const FONT_PT: f32 = 13.0;
const SCROLLBACK: usize = 10_000;

#[derive(Default)]
struct Args {
    run: Option<String>,
    exit_after: Option<Duration>,
    stats: bool,
    snapshot: Option<std::path::PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--run" => args.run = Some(it.next().ok_or("--run needs a command")?),
            "--exit-after" => {
                let s: f64 = it.next().ok_or("--exit-after needs seconds")?.parse().map_err(|_| "bad seconds")?;
                args.exit_after = Some(Duration::from_secs_f64(s));
            }
            "--stats" => args.stats = true,
            "--snapshot" => args.snapshot = Some(it.next().ok_or("--snapshot needs a path")?.into()),
            "-h" | "--help" => {
                println!("usage: tblocked [--run <cmd>] [--exit-after <secs>] [--stats] [--snapshot <png>]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(args)
}

/// Wakes the event loop from the IO thread, at most one pending wake at a time.
#[derive(Clone)]
struct Wake;

struct Running {
    window: Arc<Window>,
    renderer: Renderer,
    app: App,
    layout: Layout,
    theme: Theme,
}

struct Main {
    args: Args,
    proxy: EventLoopProxy<Wake>,
    wake_pending: Arc<AtomicBool>,
    io: tb_io::Io,
    running: Option<Running>,
    started: Instant,
    exit_at: Option<Instant>,
    run_sent: bool,
    exiting: bool,
    mods: ModifiersState,
    lalt: bool,
    ralt: bool,
    wakes: Arc<AtomicU64>,
    redraw_requests: u64,
    event_loop_wakeups: u64,
}

impl Main {
    fn request_redraw(&mut self) {
        if let Some(r) = &self.running {
            r.window.request_redraw();
            self.redraw_requests += 1;
        }
    }

    fn relayout(&mut self) {
        let Some(r) = &mut self.running else { return };
        let size = r.window.inner_size();
        let scale = r.window.scale_factor() as f32;
        r.layout = tb_ui::layout(size.width as f32, size.height as f32, scale, r.renderer.cell_metrics());
        r.app.resize(r.layout.grid);
    }

    fn print_stats(&self) {
        if !self.args.stats {
            return;
        }
        let (frames, bytes, io_wakes) = match &self.running {
            Some(r) => (
                r.renderer.frames,
                r.app.counters.bytes_read.load(Ordering::Relaxed),
                r.app.counters.io_wakes.load(Ordering::Relaxed),
            ),
            None => (0, 0, 0),
        };
        println!(
            "{{\"uptime_s\":{:.2},\"frames\":{},\"redraw_requests\":{},\"ui_wakes_from_io\":{},\"io_wakes\":{},\"event_loop_wakeups\":{},\"pty_bytes\":{}}}",
            self.started.elapsed().as_secs_f64(),
            frames,
            self.redraw_requests,
            self.wakes.load(Ordering::Relaxed),
            io_wakes,
            self.event_loop_wakeups,
            bytes
        );
    }

    fn exit(&mut self, el: &ActiveEventLoop) {
        if std::mem::replace(&mut self.exiting, true) {
            return;
        }
        self.print_stats();
        self.write_snapshot();
        self.io.shutdown();
        el.exit();
    }

    fn write_snapshot(&mut self) {
        let (Some(path), Some(r)) = (self.args.snapshot.clone(), &mut self.running) else { return };
        let scene = tb_ui::build_scene(&r.app, &r.layout, &r.theme, r.renderer.cell_metrics());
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
        Mods {
            shift: self.mods.shift_key(),
            ctrl: self.mods.control_key(),
            alt_left: self.lalt,
            alt_right: self.ralt,
            cmd: self.mods.super_key(),
        }
    }
}

fn map_key(ev: &KeyEvent) -> Key {
    match &ev.logical_key {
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
            let now = Instant::now();
            if self.exit_at.is_some_and(|t| now >= t) {
                self.exit(el);
                return;
            }
            let due = self.running.as_mut().is_some_and(|r| r.app.on_timer(now));
            if due {
                self.request_redraw();
            }
        }
    }

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("tblocked")
            .with_inner_size(LogicalSize::new(980.0, 620.0))
            .with_min_inner_size(LogicalSize::new(320.0, 200.0))
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
            .with_option_as_alt(OptionAsAlt::OnlyLeft);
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
        let renderer = match Renderer::new(window.clone(), size.width, size.height, scale, FONT_PT) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("tblocked: cannot start the renderer: {e}");
                el.exit();
                return;
            }
        };
        let layout = tb_ui::layout(size.width as f32, size.height as f32, scale, renderer.cell_metrics());
        let proxy = self.proxy.clone();
        let pending = self.wake_pending.clone();
        let wakes = self.wakes.clone();
        let waker: tb_app::Waker = Arc::new(move || {
            if !pending.swap(true, Ordering::AcqRel) {
                wakes.fetch_add(1, Ordering::Relaxed);
                let _ = proxy.send_event(Wake);
            }
        });
        let app = match App::new(AppOptions { grid: layout.grid, scrollback: SCROLLBACK }, self.io.clone(), waker) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("tblocked: cannot start the shell: {e}");
                el.exit();
                return;
            }
        };
        log::info!("shell pid {}", app.pane.shell_pid());
        self.running = Some(Running { window, renderer, app, layout, theme: Theme::default() });
        self.request_redraw();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, _: Wake) {
        // Clear first, so output arriving while we work triggers a new wake.
        self.wake_pending.store(false, Ordering::Release);
        let Some(r) = &mut self.running else { return };
        let dirty = r.app.poll();
        if let Some(code) = r.app.exit_code {
            log::info!("shell exited with {code}");
            self.exit(el);
            return;
        }
        if !self.run_sent
            && dirty
            && let Some(cmd) = self.args.run.clone()
        {
            // The shell has produced output (its first prompt): type the command.
            self.run_sent = true;
            r.app.write_pty(format!("{cmd}\r").as_bytes());
        }
        if dirty {
            self.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.exit(el),
            WindowEvent::Resized(size) => {
                if let Some(r) = &mut self.running {
                    r.renderer.resize(size.width, size.height);
                }
                self.relayout();
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(r) = &mut self.running
                    && let Err(e) = r.renderer.set_scale(scale_factor as f32)
                {
                    log::error!("{e}");
                }
                self.relayout();
                self.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let Some(r) = &mut self.running else { return };
                let scene = tb_ui::build_scene(&r.app, &r.layout, &r.theme, r.renderer.cell_metrics());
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
                if redraw {
                    self.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let mods = self.mods();
                let key = map_key(&event);
                let Some(r) = &mut self.running else { return };
                let input = if mods.cmd {
                    match &key {
                        Key::Char(c) if c == "v" => match tb_platform::clipboard::get_text() {
                            Some(text) => InputEvent::Paste(text),
                            None => return,
                        },
                        _ => return,
                    }
                } else {
                    InputEvent::Key { key, text: event.text.as_ref().map(|t| t.to_string()), mods }
                };
                if r.app.handle(input) {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let Some(r) = &mut self.running else { return };
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / r.renderer.cell_metrics().height,
                };
                if r.app.handle(InputEvent::Scroll(lines)) {
                    self.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let timer = self.running.as_ref().and_then(|r| r.app.next_deadline());
        let next = match (timer, self.exit_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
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
    let started = Instant::now();
    let mut main = Main {
        exit_at: args.exit_after.map(|d| started + d),
        args,
        proxy: event_loop.create_proxy(),
        wake_pending: Arc::new(AtomicBool::new(false)),
        io,
        running: None,
        started,
        run_sent: false,
        exiting: false,
        mods: ModifiersState::empty(),
        lalt: false,
        ralt: false,
        wakes: Arc::new(AtomicU64::new(0)),
        redraw_requests: 0,
        event_loop_wakeups: 0,
    };
    if let Err(e) = event_loop.run_app(&mut main) {
        eprintln!("tblocked: {e}");
        std::process::exit(1);
    }
}
