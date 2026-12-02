//! One terminal pane (ARCHITECTURE §4.1): PTY + zsh + shell integration + blocks + our
//! input editor, and the input modes of §7.2. Everything here was the whole app in
//! Phase 1; Phase 2 runs one of these per terminal pane.

use std::collections::VecDeque;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tb_editor::{Action, Commands, Ctx, Editor, History, Motion, Outcome};
use tb_io::{Io, ReadStatus, Source, SourceId};
use tb_layout::PaneId;
use tb_platform::{Pty, SpawnOptions, WinSize};
use tb_shell::{Message, Runtime};
use tb_term::{GridSize, Limits, Palette, Phase, Session};

use crate::view::PaneUi;
use crate::{Key, Mods, MouseKind, Waker, keys};

const READ_CHUNK: usize = 64 * 1024;
/// Reads per readiness event before yielding to other panes (fairness, §10).
const READS_PER_WAKE: usize = 4;
/// No hello from the integration by then: fall back to `Classic` (§5.2 step 6).
const INTEGRATION_TIMEOUT: Duration = Duration::from_secs(3);
/// A shell completion answer later than this is dropped (ARCHITECTURE §8 said 300 ms;
/// the first Tab for a command makes zsh load its completion function, often slower).
/// A late answer only applies if nothing was typed since Tab.
const SHELL_COMPLETION_TIMEOUT: Duration = Duration::from_secs(1);
pub const NOTICE_FOR: Duration = Duration::from_secs(4);
/// Output from a running command that stops this long on an unfinished line that looks
/// like a question (`continue? [y/N] `) hands the keys to the program (issue #15).
const PROMPT_STALL: Duration = Duration::from_millis(300);

/// Terminal state shared between the IO thread (writes) and the UI thread (reads).
pub struct TermShared {
    pub session: Session,
    pub closed: bool,
    /// Something changed since the UI last polled this pane.
    pub woke: bool,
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
                    let v = s.session.dirty || s.session.marks_changed;
                    s.woke |= v;
                    visible |= v;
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
        let mut s = self.shared.lock().unwrap();
        s.closed = true;
        s.woke = true;
        drop(s);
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

/// What a pane needs from the app to start.
pub struct SpawnCtx<'a> {
    pub io: &'a Io,
    pub wake: &'a Waker,
    pub palette: &'a Arc<Palette>,
    pub limits: Limits,
    pub counters: &'a Arc<Counters>,
}

/// What polling a pane found.
#[derive(Default)]
pub struct Polled {
    pub redraw: bool,
    /// The shell exited.
    pub exited: bool,
    /// The cwd changed (the session file records it).
    pub cwd_changed: bool,
    /// The shell is at a (new) prompt.
    pub prompt: bool,
    /// The integration told us where the history file is.
    pub hist_file: Option<PathBuf>,
}

pub struct TerminalPane {
    pub id: PaneId,
    io: Io,
    pty: Arc<Pty>,
    shared: Arc<Mutex<TermShared>>,
    source: SourceId,
    runtime: Option<Runtime>,
    pub editor: Editor,
    commands: Commands,
    /// Submitted commands not sent yet: one goes per prompt (before the first prompt, or
    /// typed ahead while the previous one hasn't started).
    queued: VecDeque<String>,
    /// The user chose where keys go while this command runs: `Some(true)` the program
    /// (clicked its output, or ⌘J), `Some(false)` the next command (⌘J). Cleared when it ends.
    pub input_choice: Option<bool>,
    /// The program turned off line editing or echo on the tty (claude, fzf, a REPL, a
    /// password prompt): it reads keys itself.
    tty_wants_keys: bool,
    /// The output stopped on an unfinished line that asks something (see [`PROMPT_STALL`]).
    asks: bool,
    /// When the running command last printed, while the question check is pending.
    output_at: Option<Instant>,
    /// The prompt count when the last command was sent.
    sent_at_prompt: Option<u64>,
    last_submit: Option<String>,
    spawned: Instant,
    pub mode: InputMode,
    pub cwd: Option<PathBuf>,
    pub git_branch: Option<String>,
    /// The title set by the program (OSC 0/2).
    pub title: Option<String>,
    /// The title was set by a layout (or the user): programs can't change it.
    pub pinned_title: bool,
    /// Chips from plugins (label, text), set by the app from its cache.
    pub chips: Vec<(String, String)>,
    pub exit_code: Option<i32>,
    /// A short message shown above the input (e.g. "incomplete command").
    pub notice: Option<(String, Instant)>,
    /// Rows scrolled up from the bottom of the block list (0 = following the bottom).
    pub scroll: f32,
    scroll_accum: f32,
    /// Set by the UI after drawing: how far up the content goes, and where the live
    /// screen was drawn (for mouse reporting).
    pub max_scroll: f32,
    pub screen_origin: Option<(f32, f32)>,
    /// The grid size the PTY was last given.
    pub grid: GridSize,
    /// Folding, selection, search and filters of the block list.
    pub ui: PaneUi,
    /// The shell completion request in flight: (sequence number, sent at).
    completion: Option<(u64, Instant)>,
    completion_seq: u64,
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

impl TerminalPane {
    pub fn spawn(id: PaneId, grid: GridSize, cwd: &Path, ctx: &SpawnCtx<'_>) -> io::Result<TerminalPane> {
        let shell = tb_platform::default_shell();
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
        let is_zsh = shell.file_name().is_some_and(|n| n == "zsh");
        let runtime = if is_zsh { integration(&mut env, id) } else { None };

        let env_ref: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let pty = Arc::new(Pty::spawn(&SpawnOptions {
            program: &shell,
            login: true,
            args: &[],
            cwd: Some(cwd),
            env: &env_ref,
            size: win_size(grid),
        })?);
        let mut session = Session::new(grid, ctx.palette.clone(), ctx.limits);
        if runtime.is_none() {
            session.set_classic();
        }
        let shared = Arc::new(Mutex::new(TermShared { session, closed: false, woke: true }));
        let source = ctx.io.add(Box::new(PtySource {
            pty: pty.clone(),
            shared: shared.clone(),
            wake: ctx.wake.clone(),
            counters: ctx.counters.clone(),
            buf: vec![0u8; READ_CHUNK].into_boxed_slice(),
        }));
        let mode = if runtime.is_some() { InputMode::Editing } else { InputMode::Classic };
        Ok(TerminalPane {
            id,
            io: ctx.io.clone(),
            pty,
            shared,
            source,
            runtime,
            editor: Editor::default(),
            commands: Commands::default(),
            queued: VecDeque::new(),
            input_choice: None,
            tty_wants_keys: false,
            asks: false,
            output_at: None,
            sent_at_prompt: None,
            last_submit: None,
            spawned: Instant::now(),
            mode,
            cwd: Some(cwd.to_path_buf()),
            git_branch: git_branch(cwd),
            title: None,
            pinned_title: false,
            chips: Vec::new(),
            exit_code: None,
            notice: None,
            scroll: 0.0,
            scroll_accum: 0.0,
            max_scroll: 0.0,
            screen_origin: None,
            grid,
            ui: PaneUi::default(),
            completion: None,
            completion_seq: 0,
        })
    }

    pub fn term(&self) -> MutexGuard<'_, TermShared> {
        self.shared.lock().unwrap()
    }

    pub fn shell_pid(&self) -> u32 {
        self.pty.pid()
    }

    pub fn integrated(&self) -> bool {
        self.runtime.is_some()
    }

    /// Write to the shell; whatever would block is queued on the IO thread.
    pub fn write_pty(&self, bytes: &[u8]) {
        let mut done = 0;
        while done < bytes.len() {
            match self.pty.write(&bytes[done..]) {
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
            self.io.write(self.source, bytes[done..].to_vec());
        }
    }

    /// A command is running and keys edit the next command instead of reaching it (typing
    /// ahead): ↩ queues the line, which is sent when the next prompt appears. Click the
    /// command's output to type into the program instead.
    pub fn typing_ahead(&self) -> bool {
        self.mode == InputMode::Running && !self.program_has_keys()
    }

    /// While a command runs: do keys go to it? The user's choice wins; else the program
    /// gets them when it reads keys itself (tty raw / no echo) or asked a question.
    pub fn program_has_keys(&self) -> bool {
        self.input_choice.unwrap_or(self.tty_wants_keys || self.asks)
    }

    /// ⌘J: flip the keys between the running program and the next command.
    pub fn toggle_input(&mut self) -> bool {
        if self.mode != InputMode::Running {
            return false;
        }
        self.input_choice = Some(!self.program_has_keys());
        true
    }

    /// Typing ahead is under way: a question heuristic must not steal the keys mid-word.
    fn busy_typing_ahead(&self) -> bool {
        !self.editor.is_empty() || !self.queued.is_empty()
    }

    /// How many commands are waiting for the prompt.
    pub fn queued_len(&self) -> usize {
        self.queued.len()
    }

    /// The shell sits at a prompt with nothing queued: input typed now goes to the editor.
    pub fn idle_at_prompt(&self) -> bool {
        let t = self.term();
        self.mode == InputMode::Editing
            && self.queued.is_empty()
            && matches!(t.session.phase, Phase::Prompt | Phase::Input)
            && self.sent_at_prompt.is_none_or(|p| t.session.prompts > p)
    }

    /// Run a command as if typed into the editor and submitted (`--run`, layouts). Queued
    /// until the shell is ready.
    pub fn run_command(&mut self, cmd: &str, history: &mut History) {
        if self.integrated() && self.mode == InputMode::Editing {
            self.submit(cmd.to_string(), history);
        } else {
            self.write_pty(format!("{cmd}\r").as_bytes());
        }
    }

    fn submit(&mut self, text: String, history: &mut History) {
        history.push(&text);
        self.scroll = 0.0;
        self.queued.push_back(text);
        self.flush_queue();
    }

    /// Send the next queued command if the shell sits at a prompt it hasn't been sent one
    /// for yet.
    fn flush_queue(&mut self) {
        let (phase, prompts) = {
            let t = self.term();
            (t.session.phase, t.session.prompts)
        };
        let ready = matches!(phase, Phase::Prompt | Phase::Input) && self.sent_at_prompt.is_none_or(|p| prompts > p);
        if ready && let Some(text) = self.queued.pop_front() {
            self.sent_at_prompt = Some(prompts);
            self.send_submit(text);
        }
    }

    fn send_submit(&mut self, text: String) {
        let Some(rt) = &self.runtime else { return };
        if let Err(e) = rt.write_command(&text) {
            log::error!("cannot write the command file: {e}");
            self.notice = Some((format!("cannot submit: {e}"), Instant::now()));
            return;
        }
        self.term().session.submitted(&text);
        self.write_pty(tb_shell::SUBMIT_KEY);
        self.last_submit = Some(text);
    }

    fn editor_action(&mut self, action: Action, history: &mut History, home: &Path) -> bool {
        let cwd = self.cwd.clone().unwrap_or_else(|| home.to_path_buf());
        let mut ctx = Ctx { history, cwd: &cwd, commands: &mut self.commands };
        let outcome = self.editor.handle(action, &mut ctx);
        if let Some(req) = self.editor.take_shell_request() {
            self.ask_shell_completion(&req);
        }
        match outcome {
            Outcome::Ignored => false,
            Outcome::Changed => {
                self.scroll = 0.0;
                true
            }
            Outcome::Submit(text) => {
                self.submit(text, history);
                true
            }
        }
    }

    /// Ask the pane's idle zsh for argument completions (ARCHITECTURE §8): the request
    /// file, then the private key that runs our hidden widget.
    fn ask_shell_completion(&mut self, req: &tb_editor::ShellRequest) {
        let Some(rt) = &self.runtime else { return };
        if !self.idle_at_prompt() {
            return;
        }
        self.completion_seq += 1;
        let seq = self.completion_seq;
        let caret_chars = req.buffer[..req.caret].chars().count();
        if let Err(e) = rt.write_completion_request(seq, &req.buffer, caret_chars) {
            log::warn!("cannot write the completion request: {e}");
            return;
        }
        self.completion = Some((seq, Instant::now()));
        self.write_pty(tb_shell::COMPLETE_KEY);
    }

    fn on_shell_completion(&mut self, seq: u64) -> bool {
        let Some((want, sent)) = self.completion else { return false };
        if want != seq {
            return false;
        }
        self.completion = None;
        if sent.elapsed() > SHELL_COMPLETION_TIMEOUT {
            log::debug!("shell completion {seq} came too late");
            return false;
        }
        let Some(answer) = self.runtime.as_ref().and_then(|rt| rt.read_completion()) else { return false };
        if answer.seq != seq {
            return false;
        }
        let candidates = answer
            .candidates
            .into_iter()
            .map(|c| {
                let label = match &c.display {
                    // `commit  -- record changes`: keep it short in the menu.
                    Some(d) => d.chars().take(60).collect(),
                    None => c.insert.clone(),
                };
                let no_space = c.suffix.is_some() || c.insert.ends_with('/');
                tb_editor::Candidate { insert: c.insert, label, is_dir: no_space }
            })
            .collect();
        self.editor.offer_shell_completions(&answer.ignored_prefix, candidates)
    }

    pub fn clear_blocks(&mut self) -> bool {
        let shared = self.shared.clone();
        let mut t = shared.lock().unwrap();
        t.session.clear_blocks();
        self.ui.prune(&t.session);
        drop(t);
        self.scroll = 0.0;
        true
    }

    pub fn paste(&mut self, text: String, history: &mut History, home: &Path) -> bool {
        if self.mode == InputMode::Editing || self.typing_ahead() {
            let t = text.replace("\r\n", "\n").replace('\r', "\n");
            return self.editor_action(Action::Insert(t), history, home);
        }
        let bracketed = self.term().session.emu.modes().bracketed_paste;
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

    /// ⌘ keys that belong to the pane (editing, clipboard). They never reach the PTY.
    pub fn command_key(&mut self, key: &Key, mods: &Mods, history: &mut History, home: &Path) -> bool {
        let editing = self.mode == InputMode::Editing || self.typing_ahead();
        let select = mods.shift;
        let mv = |motion| Action::Move { motion, select };
        let action = match key {
            Key::Char(c) => match c.to_lowercase().as_str() {
                "v" => {
                    return match tb_platform::clipboard::get_text() {
                        Some(t) => self.paste(t, history, home),
                        None => false,
                    };
                }
                "c" | "x" if editing => {
                    if let Some(t) = self.editor.selected_text() {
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
        if action == Action::Backspace && self.editor.selection().is_none() {
            return false;
        }
        editing && self.editor_action(action, history, home)
    }

    /// A key without ⌘. Returns (handled, redraw). Esc that the editor doesn't use is
    /// reported as not handled, so the app can restore a magnified pane (§14.1 step 7).
    pub fn key(
        &mut self,
        key: Key,
        text: Option<String>,
        mods: Mods,
        history: &mut History,
        home: &Path,
    ) -> (bool, bool) {
        // ⌃C, ⌃D, ⌃Z and ⌃\ always reach the running program.
        let signal = mods.ctrl && matches!(&key, Key::Char(c) if matches!(c.as_str(), "c" | "d" | "z" | "\\"));
        if self.mode != InputMode::Editing && !(self.typing_ahead() && !signal) {
            let modes = self.term().session.emu.modes();
            return match keys::encode(&key, text.as_deref(), &mods, &modes) {
                Some(bytes) => {
                    let r = self.snap_to_bottom();
                    self.write_pty(&bytes);
                    (true, r)
                }
                None => (false, false),
            };
        }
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
            Key::Escape => {
                let changed = self.editor_action(Action::Escape, history, home);
                return (changed, changed);
            }
            Key::Space if !mods.ctrl => Some(Action::Insert(" ".into())),
            Key::Char(c) if mods.ctrl => match c.to_lowercase().as_str() {
                "c" => Some(Action::Clear),
                "d" => {
                    // ^D on an empty input: exit the shell, like any terminal.
                    if self.editor.is_empty() {
                        self.write_pty(b"\x04");
                    }
                    None
                }
                "a" => mv(Motion::LineStart),
                "e" => mv(Motion::LineEnd),
                "k" => Some(Action::DeleteToLineEnd),
                "u" => Some(Action::DeleteToLineStart),
                "w" => Some(Action::DeleteWordBack),
                "l" => return (true, self.clear_blocks()),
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
        (true, action.is_some_and(|a| self.editor_action(a, history, home)))
    }

    /// A mouse event over this pane; `cell` is the live-screen cell under the pointer.
    pub fn mouse(&mut self, kind: MouseKind, cell: Option<(u16, u16)>, mods: Mods) -> bool {
        let raw = matches!(self.mode, InputMode::FullScreen | InputMode::Running | InputMode::Classic);
        let modes = self.term().session.emu.modes();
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

    pub fn scroll(&mut self, lines: f32, cell: Option<(u16, u16)>, mods: Mods) -> bool {
        self.scroll_accum += lines;
        let whole = self.scroll_accum.trunc() as i32;
        if whole == 0 {
            return false;
        }
        self.scroll_accum -= whole as f32;
        let mode = self.mode;
        let modes = self.term().session.emu.modes();
        let raw = matches!(mode, InputMode::FullScreen | InputMode::Running | InputMode::Classic);
        if raw
            && modes.mouse
            && !mods.shift
            && let Some(cell) = cell
        {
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
                self.term().session.emu.scroll(whole);
                true
            }
            InputMode::Editing | InputMode::Running => {
                let before = self.scroll;
                self.scroll = (self.scroll + whole as f32).clamp(0.0, self.max_scroll.max(0.0));
                self.scroll != before
            }
        }
    }

    fn snap_to_bottom(&mut self) -> bool {
        let mut redraw = self.scroll != 0.0;
        self.scroll = 0.0;
        let mut t = self.term();
        if t.session.emu.display_offset() > 0 {
            t.session.emu.scroll_to_bottom();
            redraw = true;
        }
        redraw
    }

    /// Give the PTY a new size (only if it changed).
    pub fn resize(&mut self, grid: GridSize) {
        if self.grid == grid {
            return;
        }
        self.grid = grid;
        let mut t = self.term();
        if t.session.emu.size() != grid {
            t.session.resize(grid);
        }
        drop(t);
        if let Err(e) = self.pty.resize(win_size(grid)) {
            log::warn!("pty resize failed: {e}");
        }
    }

    pub fn set_palette(&self, palette: Arc<Palette>) {
        let mut t = self.term();
        t.session.emu.set_palette(palette);
        t.session.dirty = true;
    }

    pub fn set_limits(&self, limits: Limits) {
        self.term().session.set_limits(limits);
    }

    /// Count, for each finished block not counted yet, the lines the plugins' counting rules
    /// match (the header shows "2 errors"). At most 50,000 lines per block are scanned.
    pub fn update_decoration_counts(&mut self) {
        let rules: Vec<_> = self.ui.decorations.iter().filter(|r| r.count.is_some()).cloned().collect();
        if rules.is_empty() {
            return;
        }
        let shared = self.shared.clone();
        let t = shared.lock().unwrap();
        for b in t.session.blocks.iter().filter(|b| !b.live) {
            if self.ui.deco_counts.contains_key(&b.id) {
                continue;
            }
            let n = b.out.len().min(50_000);
            let mut found = Vec::new();
            for r in &rules {
                let mut count = 0usize;
                for i in 0..n {
                    let mut hit = false;
                    r.matcher.find_spans(b.out.line_text(i), |_, _, _| hit = true);
                    count += hit as usize;
                }
                if count > 0 {
                    found.push((r.count.clone().unwrap_or_default(), r.tone.unwrap_or(tb_plugin::Tone::Warn), count));
                }
            }
            self.ui.deco_counts.insert(b.id, found);
        }
    }

    /// Collect what the IO thread changed.
    pub fn poll(&mut self) -> Polled {
        let mut out = Polled::default();
        let shared = self.shared.clone();
        let mut t = shared.lock().unwrap();
        if !std::mem::take(&mut t.woke) && !t.session.dirty && !t.session.marks_changed {
            return out;
        }
        let dirty = std::mem::take(&mut t.session.dirty);
        let marks = std::mem::take(&mut t.session.marks_changed);
        if let Some(title) = t.session.emu.take_title() {
            if !self.pinned_title {
                self.title = title;
            }
            out.redraw = true;
        }
        if marks {
            self.ui.prune(&t.session);
        }
        let messages = std::mem::take(&mut t.session.messages);
        let cwd = t.session.cwd.clone();
        let phase = t.session.phase;
        let mode = mode_of(&t.session);
        let closed = t.closed;
        drop(t);

        out.redraw |= dirty || marks;
        if closed && self.exit_code.is_none() {
            self.exit_code = Some(self.pty.try_wait().unwrap_or(0));
            out.exited = true;
        }
        for m in messages {
            out.redraw |= self.on_message(tb_shell::parse_message(&m), &mut out);
        }
        if marks && matches!(phase, Phase::Prompt | Phase::Input) {
            if cwd.is_some() && cwd != self.cwd {
                self.cwd = cwd;
                out.cwd_changed = true;
            }
            // Re-read at every prompt: a command may have switched branches.
            self.git_branch = self.cwd.as_deref().and_then(git_branch);
            self.flush_queue();
            out.prompt = true;
        }
        if mode != self.mode {
            if mode == InputMode::Running || mode == InputMode::FullScreen {
                self.scroll = 0.0;
            }
            if mode == InputMode::Running {
                // Look once shortly after start too: a program may wait in raw mode silently.
                self.output_at = Some(Instant::now());
            } else {
                self.input_choice = None;
                self.tty_wants_keys = false;
                self.asks = false;
                self.output_at = None;
            }
            self.mode = mode;
            out.redraw = true;
        }
        if self.mode == InputMode::Running && dirty {
            // New output: re-read the tty modes (one syscall per output burst) and restart
            // the wait for a question.
            let had = self.program_has_keys();
            self.tty_wants_keys = self.pty.wants_keys();
            self.asks = false;
            self.output_at = Some(Instant::now());
            out.redraw |= had != self.program_has_keys();
        }
        out
    }

    fn on_message(&mut self, m: Message, out: &mut Polled) -> bool {
        match m {
            Message::Hello(_) => false,
            Message::Path(p) => {
                self.commands.set_path(&p);
                false
            }
            Message::Names => {
                if let Some(rt) = &self.runtime {
                    self.commands.set_shell_names(rt.read_names());
                }
                false
            }
            Message::Completion(seq) => self.on_shell_completion(seq),
            Message::HistFile(path) => {
                out.hist_file = Some(path);
                false
            }
            Message::Continuation => {
                // The command was incomplete (an open quote or `for` without `done`).
                // Cancel zsh's continuation prompt and hand the text back for editing.
                self.write_pty(b"\x03");
                if let Some(text) = self.last_submit.take() {
                    self.editor.set_text(&text);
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

    /// When to look whether the running command's output stopped on a question.
    fn stall_deadline(&self) -> Option<Instant> {
        let pending = self.mode == InputMode::Running && self.input_choice.is_none() && !self.tty_wants_keys;
        self.output_at.filter(|_| pending).map(|t| t + PROMPT_STALL)
    }

    /// The output stopped: does the cursor sit after something that asks for an answer?
    fn check_stall(&mut self) -> bool {
        self.output_at = None;
        if self.busy_typing_ahead() {
            return false;
        }
        // The tty may have changed without output (a program waiting in raw mode).
        self.tty_wants_keys = self.pty.wants_keys();
        let line = self.term().session.emu.text_before_cursor();
        self.asks = line.as_deref().is_some_and(looks_like_question);
        self.program_has_keys()
    }

    fn startup_deadline(&self) -> Option<Instant> {
        let t = self.term();
        (t.session.phase == Phase::Startup && !t.session.integrated).then_some(self.spawned + INTEGRATION_TIMEOUT)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let notice = self.notice.as_ref().map(|(_, t)| *t + NOTICE_FOR);
        [notice, self.startup_deadline(), self.stall_deadline()].into_iter().flatten().min()
    }

    /// Run due timers. Returns true if a redraw is due.
    pub fn on_timer(&mut self, now: Instant) -> bool {
        let mut redraw = false;
        if self.notice.as_ref().is_some_and(|(_, t)| now >= *t + NOTICE_FOR) {
            self.notice = None;
            redraw = true;
        }
        if self.stall_deadline().is_some_and(|t| now >= t) {
            redraw |= self.check_stall();
        }
        if self.startup_deadline().is_some_and(|t| now >= t) {
            log::warn!("no shell integration after {INTEGRATION_TIMEOUT:?}: plain terminal mode");
            self.term().session.set_classic();
            self.runtime = None;
            self.mode = InputMode::Classic;
            // Whatever was typed meanwhile goes to the shell as typed.
            let typed = std::mem::take(&mut self.editor).text().to_string();
            let queued: String = self.queued.drain(..).map(|q| format!("{q}\r")).collect();
            self.write_pty(format!("{queued}{typed}").as_bytes());
            redraw = true;
        }
        redraw
    }
}

/// An unfinished line that waits for an answer: `continue? [y/N] `, `Password:`,
/// `Overwrite (y/n)`, `> `. Progress lines (`45%`, `Downloading...`) don't match.
fn looks_like_question(line: &str) -> bool {
    let t = line.trim_end();
    t.chars().last().is_some_and(|c| matches!(c, '?' | ':' | ']' | ')' | '>'))
}

impl Drop for TerminalPane {
    fn drop(&mut self) {
        self.io.remove(self.source);
    }
}

/// Install the zsh integration and add its environment. `None` (with a warning) if the
/// files can't be written: the pane then runs as a plain terminal.
fn integration(env: &mut Vec<(String, String)>, pane: u64) -> Option<Runtime> {
    let result = (|| -> io::Result<Runtime> {
        let base = tb_platform::data_dir().ok_or_else(|| io::Error::other("HOME is not set"))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_recognised() {
        for q in ["Are you sure you want to continue? [y/N] ", "Password:", "Overwrite (y/n)", "> "] {
            assert!(looks_like_question(q), "{q}");
        }
        for q in ["Downloading...", "[=====>    ] 45%", "Compiling foo v0.1.0", "   "] {
            assert!(!looks_like_question(q), "{q}");
        }
    }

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
