//! App state, input routing and timers (ARCHITECTURE §4, §7). Draws nothing: `tb-ui`
//! reads this state to build a Scene.
//!
//! Phase 0: one terminal pane in `Classic` mode (a plain terminal, raw input).

pub mod input;
pub mod keys;

use std::io;
use std::os::fd::BorrowedFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tb_io::{Io, ReadStatus, Source, SourceId};
use tb_platform::{Pty, SpawnOptions, WinSize};
use tb_term::{Emulator, GridSize, Palette};

pub use input::{InputEvent, Key, Mods};

/// Wakes the UI thread. The binary wraps winit's `EventLoopProxy` with coalescing.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

const READ_CHUNK: usize = 64 * 1024;
/// Reads per readiness event before yielding to other panes (fairness, §10).
const READS_PER_WAKE: usize = 4;
/// Cursor blink half-period, and how long after the last input it keeps blinking (§5).
pub const BLINK_INTERVAL: Duration = Duration::from_millis(530);
pub const BLINK_STOP_AFTER: Duration = Duration::from_secs(30);

/// Terminal state shared between the IO thread (writes) and the UI thread (reads).
pub struct TermShared {
    pub emu: Emulator,
    pub dirty: bool,
    pub closed: bool,
}

/// Counters for the measurement plan (ARCHITECTURE §15).
#[derive(Default)]
pub struct Counters {
    pub bytes_read: AtomicU64,
    pub io_wakes: AtomicU64,
}

struct PtySource {
    pty: Arc<Pty>,
    shared: Arc<Mutex<TermShared>>,
    wake: Waker,
    counters: Arc<Counters>,
    buf: Box<[u8]>,
}

impl Source for PtySource {
    fn fd(&self) -> BorrowedFd<'_> {
        self.pty.fd()
    }

    fn on_readable(&mut self) -> ReadStatus {
        let mut status = ReadStatus::Open;
        let mut got = 0usize;
        let mut replies = Vec::new();
        for _ in 0..READS_PER_WAKE {
            match self.pty.read(&mut self.buf) {
                Ok(0) => {
                    status = ReadStatus::Closed;
                    break;
                }
                Ok(n) => {
                    got += n;
                    let mut s = self.shared.lock().unwrap();
                    s.emu.feed(&self.buf[..n]);
                    replies.extend(s.emu.take_replies());
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    // EIO: the shell side is gone.
                    status = ReadStatus::Closed;
                    break;
                }
            }
        }
        if !replies.is_empty() {
            let _ = self.pty.write(&replies);
        }
        if got > 0 || status == ReadStatus::Closed {
            self.counters.bytes_read.fetch_add(got as u64, Ordering::Relaxed);
            self.counters.io_wakes.fetch_add(1, Ordering::Relaxed);
            self.shared.lock().unwrap().dirty = true;
            (self.wake)();
        }
        status
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pty.write(bytes)
    }

    fn on_closed(&mut self) {
        self.shared.lock().unwrap().closed = true;
        (self.wake)();
    }
}

pub struct TerminalPane {
    pty: Arc<Pty>,
    shared: Arc<Mutex<TermShared>>,
    source: SourceId,
}

impl TerminalPane {
    pub fn term(&self) -> MutexGuard<'_, TermShared> {
        self.shared.lock().unwrap()
    }

    pub fn shell_pid(&self) -> u32 {
        self.pty.pid()
    }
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
    pub grid: GridSize,
    pub scrollback: usize,
}

pub struct App {
    io: Io,
    pub pane: TerminalPane,
    pub focused: bool,
    blink: Blink,
    scroll_accum: f32,
    pub title: Option<String>,
    pub exit_code: Option<i32>,
    pub counters: Arc<Counters>,
    pub palette: Arc<Palette>,
}

fn win_size(g: GridSize) -> WinSize {
    WinSize { cols: g.cols, rows: g.rows, cell_w: g.cell_w, cell_h: g.cell_h }
}

impl App {
    pub fn new(opts: AppOptions, io: Io, wake: Waker) -> io::Result<App> {
        let palette = Arc::new(Palette::default());
        let shell = tb_platform::default_shell();
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let version = env!("CARGO_PKG_VERSION");
        let lang = std::env::var("LANG").ok().filter(|l| !l.is_empty());
        let mut env = vec![
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "tblocked"),
            ("TERM_PROGRAM_VERSION", version),
        ];
        if lang.is_none() {
            env.push(("LANG", "en_US.UTF-8"));
        }
        let pty = Arc::new(Pty::spawn(&SpawnOptions {
            program: &shell,
            login: true,
            args: &[],
            cwd: home.as_deref(),
            env: &env,
            size: win_size(opts.grid),
        })?);
        let shared = Arc::new(Mutex::new(TermShared {
            emu: Emulator::new(opts.grid, opts.scrollback, palette.clone()),
            dirty: true,
            closed: false,
        }));
        let counters = Arc::new(Counters::default());
        let source = io.add(Box::new(PtySource {
            pty: pty.clone(),
            shared: shared.clone(),
            wake,
            counters: counters.clone(),
            buf: vec![0u8; READ_CHUNK].into_boxed_slice(),
        }));
        let now = Instant::now();
        Ok(App {
            io,
            pane: TerminalPane { pty, shared, source },
            focused: true,
            blink: Blink { on: true, last_input: now, next_toggle: now + BLINK_INTERVAL },
            scroll_accum: 0.0,
            title: None,
            exit_code: None,
            counters,
            palette,
        })
    }

    /// Write to the shell; whatever would block is queued on the IO thread.
    pub fn write_pty(&self, bytes: &[u8]) {
        let mut done = 0;
        while done < bytes.len() {
            match self.pane.pty.write(&bytes[done..]) {
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    log::warn!("pty write failed: {e}");
                    return;
                }
            }
        }
        if done < bytes.len() {
            self.io.write(self.pane.source, bytes[done..].to_vec());
        }
    }

    /// Handle one input event. Returns true if the window needs a redraw.
    pub fn handle(&mut self, event: InputEvent) -> bool {
        match event {
            InputEvent::Key { key, text, mods } => {
                if mods.cmd {
                    return false; // ⌘ shortcuts are handled by the binary (paste) or not yet bound.
                }
                let modes = self.pane.term().emu.modes();
                let Some(bytes) = keys::encode(&key, text.as_deref(), &mods, &modes) else {
                    return false;
                };
                let redraw = self.snap_to_bottom();
                self.write_pty(&bytes);
                self.blink.reset(Instant::now());
                redraw || !self.blink.on
            }
            InputEvent::Paste(text) => {
                let bracketed = self.pane.term().emu.modes().bracketed_paste;
                // Terminals send newlines as CR; strip ESC so pasted text can't end the bracket.
                let body = text.replace("\r\n", "\r").replace('\n', "\r").replace('\x1b', "");
                let mut bytes = Vec::with_capacity(body.len() + 12);
                if bracketed {
                    bytes.extend_from_slice(b"\x1b[200~");
                }
                bytes.extend_from_slice(body.as_bytes());
                if bracketed {
                    bytes.extend_from_slice(b"\x1b[201~");
                }
                let redraw = self.snap_to_bottom();
                self.write_pty(&bytes);
                self.blink.reset(Instant::now());
                redraw
            }
            InputEvent::Scroll(lines) => {
                self.scroll_accum += lines;
                let whole = self.scroll_accum.trunc() as i32;
                if whole == 0 {
                    return false;
                }
                self.scroll_accum -= whole as f32;
                let modes = self.pane.term().emu.modes();
                if modes.alt_screen && !modes.mouse {
                    // Alternate scroll: full-screen apps without mouse support get arrows.
                    let arrow: &[u8] = match (whole > 0, modes.app_cursor) {
                        (true, true) => b"\x1bOA",
                        (true, false) => b"\x1b[A",
                        (false, true) => b"\x1bOB",
                        (false, false) => b"\x1b[B",
                    };
                    self.write_pty(&arrow.repeat(whole.unsigned_abs() as usize));
                    false
                } else {
                    self.pane.term().emu.scroll(whole);
                    true
                }
            }
            InputEvent::Focus(focused) => {
                self.focused = focused;
                self.blink.reset(Instant::now());
                true
            }
        }
    }

    fn snap_to_bottom(&self) -> bool {
        let mut t = self.pane.term();
        if t.emu.display_offset() > 0 {
            t.emu.scroll_to_bottom();
            true
        } else {
            false
        }
    }

    pub fn resize(&mut self, grid: GridSize) {
        let mut t = self.pane.term();
        if t.emu.size() == grid {
            return;
        }
        t.emu.resize(grid);
        drop(t);
        if let Err(e) = self.pane.pty.resize(win_size(grid)) {
            log::warn!("pty resize failed: {e}");
        }
    }

    /// Called on wake: collects what the IO thread changed. Returns true if a redraw is due.
    pub fn poll(&mut self) -> bool {
        let mut t = self.pane.term();
        let dirty = std::mem::take(&mut t.dirty);
        if let Some(title) = t.emu.take_title() {
            self.title = title;
        }
        let closed = t.closed;
        drop(t);
        if closed && self.exit_code.is_none() {
            self.exit_code = Some(self.pane.pty.try_wait().unwrap_or(0));
        }
        dirty
    }

    /// Whether the (grid) cursor is in the visible half of its blink.
    pub fn cursor_on(&self) -> bool {
        !self.focused || self.blink.on
    }

    /// The next time a timer needs the UI thread, if any. `None` = sleep until an event.
    pub fn next_deadline(&self) -> Option<Instant> {
        let blinking = self.focused && self.blink.last_input.elapsed() < BLINK_STOP_AFTER;
        if blinking || !self.blink.on { Some(self.blink.next_toggle) } else { None }
    }

    /// Run due timers. Returns true if a redraw is due.
    pub fn on_timer(&mut self, now: Instant) -> bool {
        if now < self.blink.next_toggle {
            return false;
        }
        let still_blinking = self.focused && now.duration_since(self.blink.last_input) < BLINK_STOP_AFTER;
        if still_blinking {
            self.blink.on = !self.blink.on;
            self.blink.next_toggle = now + BLINK_INTERVAL;
            true
        } else if !self.blink.on {
            // Blink stopped: leave the cursor solid.
            self.blink.on = true;
            true
        } else {
            false
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.io.remove(self.pane.source);
    }
}
