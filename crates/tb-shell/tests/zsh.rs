//! End to end: a real zsh in a PTY with the integration, commands sent through the submit
//! protocol, the output parsed by `tb_term::Session` into blocks.
//!
//! Hermetic: the user's dotfiles are not read (TBLOCKED_USER_ZDOTDIR points at an empty
//! directory, so history also goes there).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tb_platform::{Pty, SpawnOptions, WinSize};
use tb_shell::{COMPLETE_KEY, Message, Runtime, SUBMIT_KEY};
use tb_term::{GridSize, Limits, Palette, Phase, Session};

struct Shell {
    pty: Pty,
    session: Session,
    runtime: Runtime,
    _tmp: TempDir,
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Shell {
    fn start() -> Shell {
        Shell::start_with(None)
    }

    /// With a `.zshrc` of the given content in the (otherwise empty) user ZDOTDIR.
    fn start_with(zshrc: Option<&str>) -> Shell {
        let tmp = std::env::temp_dir().join(format!("tb-shell-test-{}-{:?}", std::process::id(), Instant::now()));
        let home = tmp.join("zdotdir");
        std::fs::create_dir_all(&home).unwrap();
        if let Some(rc) = zshrc {
            std::fs::write(home.join(".zshrc"), rc).unwrap();
        }
        let shell_dir = tb_shell::install(&tmp).unwrap();
        let runtime = Runtime::create(rand_pane()).unwrap();
        let env = tb_shell::env(&shell_dir, &runtime, Some(home.to_str().unwrap()), 1);
        let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        env.push(("TERM", "xterm-256color"));
        let size = WinSize { cols: 80, rows: 24, cell_w: 8, cell_h: 16 };
        let pty = Pty::spawn(&SpawnOptions {
            program: Path::new("/bin/zsh"),
            login: true,
            args: &[],
            cwd: Some(&tmp),
            env: &env,
            size,
        })
        .unwrap();
        let session = Session::new(
            GridSize { cols: 80, rows: 24, cell_w: 8, cell_h: 16 },
            Arc::new(Palette::default()),
            Limits::default(),
        );
        Shell { pty, session, runtime, _tmp: TempDir(tmp) }
    }

    fn pump_until(&mut self, what: &str, mut done: impl FnMut(&Session) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut buf = [0u8; 65536];
        while !done(&self.session) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}; phase {:?}", self.session.phase);
            match self.pty.read(&mut buf) {
                Ok(0) => panic!("shell exited while waiting for {what}"),
                Ok(n) => {
                    if std::env::var_os("TB_DEBUG").is_some() {
                        eprintln!("<<{}>>", String::from_utf8_lossy(&buf[..n]).escape_debug());
                    }
                    self.session.feed(&buf[..n]);
                    let replies = self.session.emu.take_replies();
                    if !replies.is_empty() {
                        self.pty.write(&replies).unwrap();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("read: {e}"),
            }
        }
    }

    fn submit(&mut self, cmd: &str) {
        self.runtime.write_command(cmd).unwrap();
        self.session.submitted(cmd);
        self.pty.write(SUBMIT_KEY).unwrap();
    }

    fn run(&mut self, cmd: &str) -> &tb_term::Block {
        let before = self.session.blocks.iter().filter(|b| !b.live).count();
        self.submit(cmd);
        self.pump_until(cmd, |s| s.phase == Phase::Input && s.blocks.iter().filter(|b| !b.live).count() > before);
        self.session.blocks.back().unwrap()
    }
}

/// A pane id unique within this test process (each test gets its own runtime dir).
fn rand_pane() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    1_000_000 + NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[test]
fn commands_become_blocks() {
    let mut sh = Shell::start();
    sh.pump_until("first prompt", |s| s.phase == Phase::Input);
    assert!(sh.session.integrated);
    let msgs: Vec<Message> = sh.session.messages.drain(..).map(|m| tb_shell::parse_message(&m)).collect();
    assert!(msgs.contains(&Message::Hello(1)), "{msgs:?}");
    assert!(msgs.contains(&Message::Names), "{msgs:?}");
    assert!(msgs.iter().any(|m| matches!(m, Message::Path(_))), "{msgs:?}");
    assert!(sh.runtime.read_names().iter().any(|n| n == "echo"));
    assert!(sh.session.blocks.is_empty(), "no startup block for a clean start");

    let b = sh.run("printf 'a\\nb\\n'; false");
    assert_eq!(b.command, "printf 'a\\nb\\n'; false");
    assert_eq!(b.out.plain_text(), "a\nb");
    assert_eq!(b.exit, Some(1));

    // Multi-line commands arrive byte-exact and form one block.
    let b = sh.run("echo one\necho 'two  spaces'");
    assert_eq!(b.out.plain_text(), "one\ntwo  spaces");
    assert_eq!(b.exit, Some(0));

    // Colours survive freezing.
    let b = sh.run("printf '\\e[31mred\\e[0m\\n'");
    let mut fg = None;
    b.out.visit_line(0, |_, _, s| fg = Some(s.fg));
    assert_eq!(fg, Some(tb_term::Col::Index(1)));

    // cd reports the new cwd.
    sh.run("cd /usr/bin");
    assert_eq!(sh.session.cwd.as_deref(), Some(Path::new("/usr/bin")));

    // An incomplete command asks for a continuation line.
    sh.session.messages.clear();
    sh.submit("for x in 1 2");
    sh.pump_until("continuation", |s| s.messages.iter().any(|m| m == "cont"));
    // ^C abandons it and the prompt comes back without a block.
    let blocks = sh.session.blocks.len();
    sh.pty.write(b"\x03").unwrap();
    sh.pump_until("prompt after ^C", |s| s.phase == Phase::Input);
    assert_eq!(sh.session.blocks.len(), blocks);

    // Typeahead in zsh's buffer is replaced, not prepended.
    sh.pty.write(b"garbage").unwrap();
    let b = sh.run("echo clean");
    assert_eq!(b.out.plain_text(), "clean");
}

#[test]
fn argument_completion_from_zsh() {
    let rc = "autoload -Uz compinit && compinit -u -d \"$ZDOTDIR/.zcompdump\"\n\
              _tbtest() { compadd alpha beta-two; compadd -S '' -- gamma= }\n\
              compdef _tbtest tbtest\n";
    let mut sh = Shell::start_with(Some(rc));
    sh.pump_until("first prompt", |s| s.phase == Phase::Input);
    // The pane asks: buffer + cursor, then the private key.
    sh.session.messages.clear();
    sh.runtime.write_completion_request(1, "tbtest ", 7).unwrap();
    sh.pty.write(COMPLETE_KEY).unwrap();
    sh.pump_until("completion answer", |s| s.messages.iter().any(|m| m == "cmp;1"));
    let c = sh.runtime.read_completion().unwrap();
    let inserts: Vec<&str> = c.candidates.iter().map(|c| c.insert.as_str()).collect();
    assert_eq!(inserts, ["alpha", "beta-two", "gamma="], "{c:?}");
    assert_eq!(c.candidates[2].suffix.as_deref(), Some(""));
    // Only what matches the word so far.
    sh.session.messages.clear();
    sh.runtime.write_completion_request(2, "tbtest be", 9).unwrap();
    sh.pty.write(COMPLETE_KEY).unwrap();
    sh.pump_until("second answer", |s| s.messages.iter().any(|m| m == "cmp;2"));
    let c = sh.runtime.read_completion().unwrap();
    assert_eq!(c.candidates.len(), 1);
    assert_eq!(c.candidates[0].insert, "beta-two");
    // zsh's own buffer is left as it was: the next command runs cleanly.
    let b = sh.run("echo after");
    assert_eq!(b.out.plain_text(), "after");
}
