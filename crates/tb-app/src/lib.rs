//! App state, input routing and timers (ARCHITECTURE §4, §7). Draws nothing: `tb-ui`
//! reads this state to build a Scene.
//!
//! Phase 1: one terminal pane with shell integration: blocks, our own input editor, and
//! the three input modes (§7.2). Without integration (not zsh, or no hello within 3 s)
//! the pane falls back to `Classic`, a plain terminal.

pub mod input;
pub mod keys;

use std::collections::VecDeque;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tb_editor::{Action, Commands, Ctx, Editor, History, Motion, Outcome};
use tb_io::{Io, ReadStatus, Source, SourceId};
use tb_platform::{Pty, SpawnOptions, WinSize};
use tb_shell::{Message, Runtime};
use tb_term::{GridSize, Limits, Palette, Phase, Session};

pub use input::{InputEvent, Key, Mods, MouseButton, MouseKind};

/// Wakes the UI thread. The binary wraps winit's `EventLoopProxy` with coalescing.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

const READ_CHUNK: usize = 64 * 1024;
/// Reads per readiness event before yielding to other panes (fairness, §10).
const READS_PER_WAKE: usize = 4;
/// Cursor blink half-period, and how long after the last input it keeps blinking (§5).
pub const BLINK_INTERVAL: Duration = Duration::from_millis(530);
pub const BLINK_STOP_AFTER: Duration = Duration::from_secs(30);
/// No hello from the integration by then: fall back to `Classic` (§5.2 step 6).
const INTEGRATION_TIMEOUT: Duration = Duration::from_secs(3);
const NOTICE_FOR: Duration = Duration::from_secs(4);

/// Terminal state shared between the IO thread (writes) and the UI thread (reads).
pub struct TermShared {
    pub session: Session,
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
        let mut visible = false;
        for _ in 0..READS_PER_WAKE {
            match self.pty.read(&mut self.buf) {
                Ok(0) => {
                    status = ReadStatus::Closed;
                    break;
                }
                Ok(n) => {
                    got += n;
                    let mut s = self.shared.lock().unwrap();
                    s.session.feed(&self.buf[..n]);
                    replies.extend(s.session.emu.take_replies());
                    visible |= s.session.dirty || s.session.marks_changed;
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
        self.counters.bytes_read.fetch_add(got as u64, Ordering::Relaxed);
        // Output of the hidden prompt changes nothing on screen: no wake for it.
        if visible || status == ReadStatus::Closed {
            self.counters.io_wakes.fetch_add(1, Ordering::Relaxed);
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

/// How keys are routed in a terminal pane (ARCHITECTURE §7.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    /// The shell is idle: keys go to our editor.
    Editing,
    /// A command runs: keys go raw to the PTY.
    Running,
    /// A full-screen app (alternate screen) owns the pane.
    FullScreen,
    /// No shell integration: a plain terminal.
    Classic,
}

fn mode_of(s: &Session) -> InputMode {
    let alt = s.emu.modes().alt_screen;
    match s.phase {
        Phase::Classic if alt => InputMode::FullScreen,
        Phase::Classic => InputMode::Classic,
        Phase::Output if alt => InputMode::FullScreen,
        Phase::Output => InputMode::Running,
        // Startup output before the first prompt (e.g. a question from .zshrc): raw keys.
        Phase::Startup if s.emu.content_rows() > 0 => InputMode::Running,
        Phase::Startup | Phase::Prompt | Phase::Input => InputMode::Editing,
    }
}

pub struct TerminalPane {
    pty: Arc<Pty>,
    shared: Arc<Mutex<TermShared>>,
    source: SourceId,
    runtime: Option<Runtime>,
    pub editor: Editor,
    commands: Commands,
    /// Submitted commands not sent yet: one goes per prompt (before the first prompt, or
    /// typed ahead while the previous one hasn't started).
    queued: VecDeque<String>,
    /// The prompt count when the last command was sent.
    sent_at_prompt: Option<u64>,
    last_submit: Option<String>,
    spawned: Instant,
    pub mode: InputMode,
    pub cwd: Option<PathBuf>,
    pub git_branch: Option<String>,
    /// Rows scrolled up from the bottom of the block list (0 = following the bottom).
    pub scroll: f32,
    /// Set by the UI after layout: how far up the content goes.
    pub max_scroll: f32,
}

impl TerminalPane {
    pub fn term(&self) -> MutexGuard<'_, TermShared> {
        self.shared.lock().unwrap()
    }

    pub fn shell_pid(&self) -> u32 {
        self.pty.pid()
    }

    pub fn integrated(&self) -> bool {
        self.runtime.is_some()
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
    pub history: History,
    history_rx: Option<Receiver<Vec<String>>>,
    /// A short message shown above the input (e.g. "incomplete command").
    pub notice: Option<(String, Instant)>,
    wake: Waker,
    home: PathBuf,
}

fn win_size(g: GridSize) -> WinSize {
    WinSize { cols: g.cols, rows: g.rows, cell_w: g.cell_w, cell_h: g.cell_h }
}

/// The branch (or short commit) checked out in the repository containing `cwd`. One small
/// file read, no process (§6.5).
pub fn git_branch(cwd: &Path) -> Option<String> {
    for dir in cwd.ancestors() {
        let dot = dir.join(".git");
        let head = if dot.is_dir() {
            dot.join("HEAD")
        } else if dot.is_file() {
            // Worktrees and submodules: ".git" is a file pointing at the real git dir.
            let s = std::fs::read_to_string(&dot).ok()?;
            let gitdir = s.trim().strip_prefix("gitdir:")?.trim();
            dir.join(gitdir).join("HEAD")
        } else {
            continue;
        };
        let s = std::fs::read_to_string(head).ok()?;
        let s = s.trim();
        return Some(match s.strip_prefix("ref: refs/heads/") {
            Some(b) => b.to_string(),
            None => s.chars().take(7).collect(),
        });
    }
    None
}

impl App {
    pub fn new(opts: AppOptions, io: Io, wake: Waker) -> io::Result<App> {
        let palette = Arc::new(Palette::default());
        let shell = tb_platform::default_shell();
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let version = env!("CARGO_PKG_VERSION");
        let mut env: Vec<(String, String)> = vec![
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
            ("TERM_PROGRAM".into(), "tblocked".into()),
            ("TERM_PROGRAM_VERSION".into(), version.into()),
        ];
        if std::env::var("LANG").ok().filter(|l| !l.is_empty()).is_none() {
            env.push(("LANG".into(), "en_US.UTF-8".into()));
        }

        // Shell integration for zsh (§6.1); anything else runs as a plain terminal.
        let pane_id = 1;
        let is_zsh = shell.file_name().is_some_and(|n| n == "zsh");
        let runtime = if is_zsh { integration(&mut env, pane_id) } else { None };

        let env_ref: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let pty = Arc::new(Pty::spawn(&SpawnOptions {
            program: &shell,
            login: true,
            args: &[],
            cwd: Some(&home),
            env: &env_ref,
            size: win_size(opts.grid),
        })?);
        let mut session = Session::new(opts.grid, palette.clone(), Limits::default());
        if runtime.is_none() {
            session.set_classic();
        }
        let shared = Arc::new(Mutex::new(TermShared { session, closed: false }));
        let counters = Arc::new(Counters::default());
        let source = io.add(Box::new(PtySource {
            pty: pty.clone(),
            shared: shared.clone(),
            wake: wake.clone(),
            counters: counters.clone(),
            buf: vec![0u8; READ_CHUNK].into_boxed_slice(),
        }));
        let now = Instant::now();
        let mode = if runtime.is_some() { InputMode::Editing } else { InputMode::Classic };
        Ok(App {
            io,
            pane: TerminalPane {
                pty,
                shared,
                source,
                runtime,
                editor: Editor::default(),
                commands: Commands::default(),
                queued: VecDeque::new(),
                sent_at_prompt: None,
                last_submit: None,
                spawned: now,
                mode,
                cwd: Some(home.clone()),
                git_branch: git_branch(&home),
                scroll: 0.0,
                max_scroll: 0.0,
            },
            focused: true,
            blink: Blink { on: true, last_input: now, next_toggle: now + BLINK_INTERVAL },
            scroll_accum: 0.0,
            title: None,
            exit_code: None,
            counters,
            palette,
            history: History::default(),
            history_rx: None,
            notice: None,
            wake,
            home,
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

    /// Run a command as if typed into the editor and submitted (`--run`). Queued until the
    /// shell is ready.
    /// The shell sits at a prompt with nothing queued: input typed now goes to the editor.
    pub fn idle_at_prompt(&self) -> bool {
        let t = self.pane.term();
        self.pane.mode == InputMode::Editing
            && self.pane.queued.is_empty()
            && matches!(t.session.phase, Phase::Prompt | Phase::Input)
            && self.pane.sent_at_prompt.is_none_or(|p| t.session.prompts > p)
    }

    pub fn run_command(&mut self, cmd: &str) {
        if self.pane.integrated() && self.pane.mode == InputMode::Editing {
            self.submit(cmd.to_string());
        } else {
            self.write_pty(format!("{cmd}\r").as_bytes());
        }
    }

    fn submit(&mut self, text: String) {
        self.history.push(&text);
        self.pane.scroll = 0.0;
        self.pane.queued.push_back(text);
        self.flush_queue();
    }

    /// Send the next queued command if the shell sits at a prompt it hasn't been sent one
    /// for yet.
    fn flush_queue(&mut self) {
        let (phase, prompts) = {
            let t = self.pane.term();
            (t.session.phase, t.session.prompts)
        };
        let ready = matches!(phase, Phase::Prompt | Phase::Input) && self.pane.sent_at_prompt.is_none_or(|p| prompts > p);
        if ready && let Some(text) = self.pane.queued.pop_front() {
            self.pane.sent_at_prompt = Some(prompts);
            self.send_submit(text);
        }
    }

    fn send_submit(&mut self, text: String) {
        let Some(rt) = &self.pane.runtime else { return };
        if let Err(e) = rt.write_command(&text) {
            log::error!("cannot write the command file: {e}");
            self.notice = Some((format!("cannot submit: {e}"), Instant::now()));
            return;
        }
        self.pane.term().session.submitted(&text);
        self.write_pty(tb_shell::SUBMIT_KEY);
        self.pane.last_submit = Some(text);
    }

    fn editor_action(&mut self, action: Action) -> bool {
        let p = &mut self.pane;
        let cwd = p.cwd.as_deref().unwrap_or(&self.home);
        let mut ctx = Ctx { history: &self.history, cwd, commands: &mut p.commands };
        match p.editor.handle(action, &mut ctx) {
            Outcome::Ignored => false,
            Outcome::Changed => {
                p.scroll = 0.0;
                true
            }
            Outcome::Submit(text) => {
                self.submit(text);
                true
            }
        }
    }

    fn clear_blocks(&mut self) -> bool {
        self.pane.term().session.clear_blocks();
        self.pane.scroll = 0.0;
        true
    }

    fn paste(&mut self, text: String) -> bool {
        if self.pane.mode == InputMode::Editing {
            return self.editor_action(Action::Insert(text.replace("\r\n", "\n").replace('\r', "\n")));
        }
        let bracketed = self.pane.term().session.emu.modes().bracketed_paste;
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
        redraw
    }

    /// ⌘ shortcuts: never reach the PTY (§7.2).
    fn command_key(&mut self, key: &Key, mods: &Mods) -> bool {
        let editing = self.pane.mode == InputMode::Editing;
        let select = mods.shift;
        let mv = |motion| Action::Move { motion, select };
        let action = match key {
            Key::Char(c) => match c.to_lowercase().as_str() {
                "k" => return self.clear_blocks(),
                "v" => {
                    return match tb_platform::clipboard::get_text() {
                        Some(t) => self.paste(t),
                        None => false,
                    };
                }
                "c" | "x" if editing => {
                    if let Some(t) = self.pane.editor.selected_text() {
                        tb_platform::clipboard::set_text(t);
                    }
                    if c.eq_ignore_ascii_case("x") { Action::Backspace } else { return false }
                }
                "a" => Action::SelectAll,
                "z" if mods.shift => Action::Redo,
                "z" => Action::Undo,
                _ => return false,
            },
            Key::Left => mv(Motion::LineStart),
            Key::Right => mv(Motion::LineEnd),
            // ⌘↑ / ⌘↓ are block selection (FEATURES §3), arriving in Phase 3.
            Key::Backspace => Action::DeleteToLineStart,
            Key::Delete => Action::DeleteToLineEnd,
            _ => return false,
        };
        // ⌘X with no selection must not delete a character.
        if action == Action::Backspace && self.pane.editor.selection().is_none() {
            return false;
        }
        editing && self.editor_action(action)
    }

    fn editor_key(&mut self, key: Key, text: Option<String>, mods: Mods) -> bool {
        let select = mods.shift;
        let mv = |motion| Some(Action::Move { motion, select });
        let action = match key {
            Key::Enter if mods.shift => Some(Action::Newline),
            Key::Enter => Some(Action::Submit),
            Key::Tab if mods.shift => Some(Action::CompleteBack),
            Key::Tab => Some(Action::Complete),
            Key::Backspace if mods.alt() || mods.ctrl => Some(Action::DeleteWordBack),
            Key::Backspace => Some(Action::Backspace),
            Key::Delete if mods.alt() => Some(Action::DeleteWordForward),
            Key::Delete => Some(Action::Delete),
            Key::Left if mods.alt() => mv(Motion::WordLeft),
            Key::Right if mods.alt() => mv(Motion::WordRight),
            Key::Left => mv(Motion::Left),
            Key::Right => mv(Motion::Right),
            Key::Up => mv(Motion::Up),
            Key::Down => mv(Motion::Down),
            Key::Home => mv(Motion::LineStart),
            Key::End => mv(Motion::LineEnd),
            Key::Escape => Some(Action::Escape),
            Key::Space if !mods.ctrl => Some(Action::Insert(" ".into())),
            Key::Char(c) if mods.ctrl => match c.to_lowercase().as_str() {
                "c" => Some(Action::Clear),
                "d" => {
                    // ^D on an empty input: exit the shell, like any terminal.
                    if self.pane.editor.is_empty() {
                        self.write_pty(b"\x04");
                    }
                    None
                }
                "a" => mv(Motion::LineStart),
                "e" => mv(Motion::LineEnd),
                "k" => Some(Action::DeleteToLineEnd),
                "u" => Some(Action::DeleteToLineStart),
                "w" => Some(Action::DeleteWordBack),
                "l" => return self.clear_blocks(),
                _ => None,
            },
            // Left ⌥ + letter: emacs-style word keys (right ⌥ composes characters).
            Key::Char(c) if mods.alt_left => match c.as_str() {
                "b" => mv(Motion::WordLeft),
                "f" => mv(Motion::WordRight),
                "d" => Some(Action::DeleteWordForward),
                _ => None,
            },
            Key::Char(c) => Some(Action::Insert(text.unwrap_or(c))),
            _ => None,
        };
        action.is_some_and(|a| self.editor_action(a))
    }

    /// Handle one input event. Returns true if the window needs a redraw.
    pub fn handle(&mut self, event: InputEvent) -> bool {
        match event {
            InputEvent::Key { key, text, mods } => {
                let was_off = !self.blink.on;
                self.blink.reset(Instant::now());
                let redraw = if mods.cmd {
                    self.command_key(&key, &mods)
                } else if self.pane.mode == InputMode::Editing {
                    self.editor_key(key, text, mods)
                } else {
                    let modes = self.pane.term().session.emu.modes();
                    match keys::encode(&key, text.as_deref(), &mods, &modes) {
                        Some(bytes) => {
                            let r = self.snap_to_bottom();
                            self.write_pty(&bytes);
                            r
                        }
                        None => false,
                    }
                };
                redraw || was_off
            }
            InputEvent::Paste(text) => {
                self.blink.reset(Instant::now());
                self.paste(text)
            }
            InputEvent::Scroll { lines, cell, mods } => self.scroll(lines, cell, mods),
            InputEvent::Mouse { kind, cell, mods } => {
                let raw = matches!(self.pane.mode, InputMode::FullScreen | InputMode::Running | InputMode::Classic);
                let modes = self.pane.term().session.emu.modes();
                // ⇧ bypasses mouse reporting (reserved for our own selection).
                if raw
                    && modes.mouse
                    && !mods.shift
                    && let Some(cell) = cell
                    && let Some(bytes) = keys::encode_mouse(kind, cell, &mods, &modes)
                {
                    self.write_pty(&bytes);
                }
                false
            }
            InputEvent::Focus(focused) => {
                self.focused = focused;
                self.blink.reset(Instant::now());
                true
            }
        }
    }

    fn scroll(&mut self, lines: f32, cell: Option<(u16, u16)>, mods: Mods) -> bool {
        self.scroll_accum += lines;
        let whole = self.scroll_accum.trunc() as i32;
        if whole == 0 {
            return false;
        }
        self.scroll_accum -= whole as f32;
        let mode = self.pane.mode;
        let modes = self.pane.term().session.emu.modes();
        let raw = matches!(mode, InputMode::FullScreen | InputMode::Running | InputMode::Classic);
        if raw && modes.mouse && !mods.shift && let Some(cell) = cell {
            let mut bytes = Vec::new();
            for _ in 0..whole.unsigned_abs() {
                bytes.extend(keys::encode_wheel(whole > 0, cell, &mods, &modes).unwrap_or_default());
            }
            self.write_pty(&bytes);
            return false;
        }
        match mode {
            InputMode::FullScreen => {
                // Alternate scroll: full-screen apps without mouse support get arrows.
                let arrow: &[u8] = match (whole > 0, modes.app_cursor) {
                    (true, true) => b"\x1bOA",
                    (true, false) => b"\x1b[A",
                    (false, true) => b"\x1bOB",
                    (false, false) => b"\x1b[B",
                };
                self.write_pty(&arrow.repeat(whole.unsigned_abs() as usize));
                false
            }
            InputMode::Classic => {
                self.pane.term().session.emu.scroll(whole);
                true
            }
            InputMode::Editing | InputMode::Running => {
                let before = self.pane.scroll;
                self.pane.scroll = (self.pane.scroll + whole as f32).clamp(0.0, self.pane.max_scroll.max(0.0));
                self.pane.scroll != before
            }
        }
    }

    fn snap_to_bottom(&mut self) -> bool {
        let mut redraw = self.pane.scroll != 0.0;
        self.pane.scroll = 0.0;
        let mut t = self.pane.term();
        if t.session.emu.display_offset() > 0 {
            t.session.emu.scroll_to_bottom();
            redraw = true;
        }
        redraw
    }

    pub fn resize(&mut self, grid: GridSize) {
        let mut t = self.pane.term();
        if t.session.emu.size() == grid {
            return;
        }
        t.session.resize(grid);
        drop(t);
        if let Err(e) = self.pane.pty.resize(win_size(grid)) {
            log::warn!("pty resize failed: {e}");
        }
    }

    /// Called on wake: collects what the IO thread changed. Returns true if a redraw is due.
    pub fn poll(&mut self) -> bool {
        let mut t = self.pane.term();
        let dirty = std::mem::take(&mut t.session.dirty);
        let marks = std::mem::take(&mut t.session.marks_changed);
        if let Some(title) = t.session.emu.take_title() {
            self.title = title;
        }
        let messages = std::mem::take(&mut t.session.messages);
        let cwd = t.session.cwd.clone();
        let phase = t.session.phase;
        let mode = mode_of(&t.session);
        let closed = t.closed;
        drop(t);

        let mut redraw = dirty || marks;
        if closed && self.exit_code.is_none() {
            self.exit_code = Some(self.pane.pty.try_wait().unwrap_or(0));
        }
        for m in messages {
            redraw |= self.on_message(tb_shell::parse_message(&m));
        }
        if let Some(rx) = &self.history_rx
            && let Ok(entries) = rx.try_recv()
        {
            self.history.merge_file(entries);
            self.history_rx = None;
        }
        if marks && matches!(phase, Phase::Prompt | Phase::Input) {
            if cwd.is_some() && cwd != self.pane.cwd {
                self.pane.cwd = cwd;
            }
            // Re-read at every prompt: a command may have switched branches.
            self.pane.git_branch = self.pane.cwd.as_deref().and_then(git_branch);
            self.flush_queue();
        }
        if mode != self.pane.mode {
            if mode == InputMode::Running || mode == InputMode::FullScreen {
                self.pane.scroll = 0.0;
            }
            self.pane.mode = mode;
            redraw = true;
        }
        redraw
    }

    fn on_message(&mut self, m: Message) -> bool {
        match m {
            Message::Hello(_) => false,
            Message::Path(p) => {
                self.pane.commands.set_path(&p);
                false
            }
            Message::Names => {
                if let Some(rt) = &self.pane.runtime {
                    self.pane.commands.set_shell_names(rt.read_names());
                }
                false
            }
            Message::HistFile(path) => {
                if self.history_rx.is_none() && self.history.len() < 2 {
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
                false
            }
            Message::Continuation => {
                // The command was incomplete (an open quote or `for` without `done`).
                // Cancel zsh's continuation prompt and hand the text back for editing.
                self.write_pty(b"\x03");
                if let Some(text) = self.pane.last_submit.take() {
                    self.pane.editor.set_text(&text);
                }
                self.notice = Some(("incomplete command: finish it, then ↩ (⇧↩ adds a line)".into(), Instant::now()));
                true
            }
            Message::Unknown(s) => {
                log::debug!("unknown integration message: {s}");
                false
            }
        }
    }

    /// Whether the cursor (or the editor's `❯`) is in the visible half of its blink.
    pub fn cursor_on(&self) -> bool {
        !self.focused || self.blink.on
    }

    fn startup_deadline(&self) -> Option<Instant> {
        let t = self.pane.term();
        (t.session.phase == Phase::Startup && !t.session.integrated).then_some(self.pane.spawned + INTEGRATION_TIMEOUT)
    }

    /// The next time a timer needs the UI thread, if any. `None` = sleep until an event.
    pub fn next_deadline(&self) -> Option<Instant> {
        let blinking = self.focused && self.blink.last_input.elapsed() < BLINK_STOP_AFTER;
        let blink = (blinking || !self.blink.on).then_some(self.blink.next_toggle);
        let notice = self.notice.as_ref().map(|(_, t)| *t + NOTICE_FOR);
        [blink, notice, self.startup_deadline()].into_iter().flatten().min()
    }

    /// Run due timers. Returns true if a redraw is due.
    pub fn on_timer(&mut self, now: Instant) -> bool {
        let mut redraw = false;
        if self.notice.as_ref().is_some_and(|(_, t)| now >= *t + NOTICE_FOR) {
            self.notice = None;
            redraw = true;
        }
        if self.startup_deadline().is_some_and(|t| now >= t) {
            log::warn!("no shell integration after {INTEGRATION_TIMEOUT:?}: plain terminal mode");
            self.pane.term().session.set_classic();
            self.pane.runtime = None;
            self.pane.mode = InputMode::Classic;
            // Whatever was typed meanwhile goes to the shell as typed.
            let typed = std::mem::take(&mut self.pane.editor).text().to_string();
            let queued: String = self.pane.queued.drain(..).map(|q| format!("{q}\r")).collect();
            self.write_pty(format!("{queued}{typed}").as_bytes());
            redraw = true;
        }
        if now < self.blink.next_toggle {
            return redraw;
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
            redraw
        }
    }
}

/// Install the zsh integration and add its environment. `None` (with a warning) if the
/// files can't be written: the pane then runs as a plain terminal.
fn integration(env: &mut Vec<(String, String)>, pane: u64) -> Option<Runtime> {
    let result = (|| -> io::Result<Runtime> {
        let base = tb_shell::support_dir().ok_or_else(|| io::Error::other("HOME is not set"))?;
        let dir = tb_shell::install(&base)?;
        let rt = Runtime::create(pane)?;
        let user_zdotdir = std::env::var("ZDOTDIR").ok().filter(|z| !z.is_empty());
        env.extend(tb_shell::env(&dir, &rt, user_zdotdir.as_deref(), pane));
        Ok(rt)
    })();
    match result {
        Ok(rt) => Some(rt),
        Err(e) => {
            log::warn!("shell integration unavailable ({e}); plain terminal mode");
            None
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.io.remove(self.pane.source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_branch_reads_head() {
        let dir = std::env::temp_dir().join(format!("tb-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("sub/deeper")).unwrap();
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/phase-1\n").unwrap();
        assert_eq!(git_branch(&dir.join("sub/deeper")).as_deref(), Some("phase-1"));
        std::fs::write(dir.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_branch(&dir).as_deref(), Some("0123456"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
