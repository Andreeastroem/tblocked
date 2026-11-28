//! zsh integration (ARCHITECTURE §6): the scripts (embedded), their installation into
//! tblocked's own ZDOTDIR, the per-pane runtime directory for the submit protocol, the
//! decoding of our private OSC 6973 messages, and zsh history files.
//!
//! Nothing here touches the user's dotfiles.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const ZSHENV: &str = include_str!("../zsh/zshenv.zsh");
const INTEGRATION: &str = include_str!("../zsh/tblocked.zsh");

/// The private key sequence bound to the `_tb_submit` widget (§6.4).
pub const SUBMIT_KEY: &[u8] = b"\x1b[6973~";
/// The private key sequence bound to the `_tb_complete` widget (§8).
pub const COMPLETE_KEY: &[u8] = b"\x1b[6974~";

/// One candidate from zsh's completion system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCandidate {
    /// The text to insert (already quoted for the shell).
    pub insert: String,
    /// What zsh would display (e.g. `commit  -- record changes`), if it differs.
    pub display: Option<String>,
    /// The suffix zsh would add after it (`None` = the default space).
    pub suffix: Option<String>,
}

/// zsh's answer to a completion request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCompletion {
    pub seq: u64,
    /// A prefix of the word zsh keeps (`--file=`): candidates replace what follows it.
    pub ignored_prefix: String,
    pub candidates: Vec<ShellCandidate>,
}

pub fn parse_completion(text: &str) -> Option<ShellCompletion> {
    let mut lines = text.split('\n');
    let seq = lines.next()?.trim().parse().ok()?;
    let ignored_prefix = lines.next().unwrap_or("").to_string();
    let mut candidates: Vec<ShellCandidate> = Vec::new();
    for l in lines {
        let mut f = l.split('\t');
        let insert = f.next().unwrap_or("");
        if insert.is_empty() || candidates.iter().any(|c| c.insert == insert) {
            continue;
        }
        let display = f.next().filter(|d| !d.is_empty() && *d != insert).map(str::to_string);
        let suffix = f.next().and_then(|s| s.strip_prefix("S:")).map(str::to_string);
        candidates.push(ShellCandidate { insert: insert.to_string(), display, suffix });
    }
    Some(ShellCompletion { seq, ignored_prefix, candidates })
}

/// `~/Library/Application Support/tblocked`.
pub fn support_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Application Support/tblocked"))
}

/// Write the zsh scripts under `base/shell/zsh` (only files whose content changed) and
/// return that directory: it becomes zsh's ZDOTDIR.
pub fn install(base: &Path) -> io::Result<PathBuf> {
    let dir = base.join("shell/zsh");
    fs::create_dir_all(&dir)?;
    for (name, content) in [(".zshenv", ZSHENV), ("tblocked.zsh", INTEGRATION)] {
        let path = dir.join(name);
        if fs::read(&path).ok().as_deref() != Some(content.as_bytes()) {
            write_atomic(&path, content.as_bytes())?;
        }
    }
    Ok(dir)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
    }
    fs::rename(&tmp, path)
}

/// A pane's private directory, `$TMPDIR/tblocked-$UID/<pid>-<pane>-<n>` (mode 0700): the
/// command file for submits and the names file from the integration. Removed on drop.
pub struct Runtime {
    dir: PathBuf,
}

impl Runtime {
    pub fn create(pane: u64) -> io::Result<Runtime> {
        let uid = rustix::process::getuid().as_raw();
        let root = std::env::temp_dir().join(format!("tblocked-{uid}"));
        let mut b = fs::DirBuilder::new();
        b.recursive(true).mode(0o700);
        b.create(&root)?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        // Unique per Runtime, even when several apps share a process (tests).
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = root.join(format!("{}-{pane}-{n}", std::process::id()));
        b.create(&dir)?;
        Ok(Runtime { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Write the command for the next submit (atomically).
    pub fn write_command(&self, command: &str) -> io::Result<()> {
        write_atomic(&self.dir.join("cmd"), command.as_bytes())
    }

    /// Ask for completions: the buffer and the caret (in characters, zsh's CURSOR).
    pub fn write_completion_request(&self, seq: u64, buffer: &str, caret_chars: usize) -> io::Result<()> {
        write_atomic(&self.dir.join("cmp"), format!("{seq}\n{caret_chars}\n{buffer}").as_bytes())
    }

    /// The answer to the last completion request.
    pub fn read_completion(&self) -> Option<ShellCompletion> {
        parse_completion(&fs::read_to_string(self.dir.join("cmpout")).ok()?)
    }

    /// Alias, function, builtin and reserved-word names written by the integration.
    pub fn read_names(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("names"))
            .map(|s| s.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
            .unwrap_or_default()
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Environment for a zsh with the integration. `user_zdotdir` is the ZDOTDIR tblocked
/// itself was started with, if any.
pub fn env(shell_dir: &Path, runtime: &Runtime, user_zdotdir: Option<&str>, pane: u64) -> Vec<(String, String)> {
    let mut env = vec![
        ("ZDOTDIR".to_string(), shell_dir.display().to_string()),
        ("TBLOCKED_SHELL_DIR".to_string(), shell_dir.display().to_string()),
        ("TBLOCKED_RUNTIME".to_string(), runtime.dir().display().to_string()),
        ("TBLOCKED_PANE".to_string(), pane.to_string()),
    ];
    if let Some(z) = user_zdotdir {
        env.push(("TBLOCKED_USER_ZDOTDIR".to_string(), z.to_string()));
    }
    env
}

/// A decoded private OSC 6973 message.
#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Hello(u32),
    Path(String),
    Names,
    HistFile(PathBuf),
    /// zsh asked for a continuation line: the submitted command was incomplete.
    Continuation,
    /// Completion candidates for request `seq` are ready.
    Completion(u64),
    Unknown(String),
}

pub fn parse_message(s: &str) -> Message {
    let (kind, rest) = s.split_once(';').unwrap_or((s, ""));
    match kind {
        "hello" => Message::Hello(rest.parse().unwrap_or(0)),
        "path" => Message::Path(rest.to_string()),
        "names" => Message::Names,
        "histfile" => Message::HistFile(PathBuf::from(rest)),
        "cont" => Message::Continuation,
        "cmp" => match rest.parse() {
            Ok(seq) => Message::Completion(seq),
            Err(_) => Message::Unknown(s.to_string()),
        },
        _ => Message::Unknown(s.to_string()),
    }
}

/// Read a zsh history file: plain or EXTENDED_HISTORY lines, metafied bytes decoded,
/// backslash-continued lines joined into multi-line commands. Oldest first.
pub fn read_history(path: &Path) -> io::Result<Vec<String>> {
    let raw = fs::read(path)?;
    Ok(parse_history(&raw))
}

pub fn parse_history(raw: &[u8]) -> Vec<String> {
    // Unmetafy: 0x83 marks a byte stored XOR 0x20.
    let mut bytes = Vec::with_capacity(raw.len());
    let mut it = raw.iter();
    while let Some(&b) = it.next() {
        if b == 0x83 {
            if let Some(&n) = it.next() {
                bytes.push(n ^ 0x20);
            }
        } else {
            bytes.push(b);
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for line in text.split('\n') {
        let line = match cur {
            Some(_) => line,
            None => strip_extended(line),
        };
        let (body, cont) = match line.strip_suffix('\\') {
            Some(b) if !b.ends_with('\\') => (b, true),
            _ => (line, false),
        };
        let continuing = cur.is_some();
        let c = cur.get_or_insert_with(String::new);
        if continuing {
            c.push('\n');
        }
        c.push_str(body);
        if !cont {
            let done = cur.take().unwrap();
            if !done.trim().is_empty() {
                out.push(done);
            }
        }
    }
    out
}

/// `: 1700000000:0;cmd` → `cmd`.
fn strip_extended(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix(": ")
        && let Some((meta, cmd)) = rest.split_once(';')
        && meta.bytes().all(|b| b.is_ascii_digit() || b == b':')
    {
        return cmd;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_formats() {
        let raw = b": 1700000000:0;git status\nls -la\n: 1700000001:3;for x in a b\\\ndo echo $x\\\ndone\necho caf\x83\xe3\xa9\n\n";
        // "caf" + metafied 0xc3 (0xe3 ^ 0x20) + 0xa9 = "café"
        assert_eq!(parse_history(raw), ["git status", "ls -la", "for x in a b\ndo echo $x\ndone", "echo café"]);
    }

    #[test]
    fn messages() {
        assert_eq!(parse_message("hello;1"), Message::Hello(1));
        assert_eq!(parse_message("path;/bin:/usr/bin"), Message::Path("/bin:/usr/bin".into()));
        assert_eq!(parse_message("cont"), Message::Continuation);
        assert_eq!(parse_message("names"), Message::Names);
        assert_eq!(parse_message("cmp;7"), Message::Completion(7));
    }

    #[test]
    fn completion_answers() {
        let c = parse_completion("7\n--file=\nmain\tmain  -- default branch\t\nsrc/\t\tS:/\nmain\t\t\n").unwrap();
        assert_eq!(c.seq, 7);
        assert_eq!(c.ignored_prefix, "--file=");
        assert_eq!(c.candidates.len(), 2, "duplicates dropped");
        assert_eq!(c.candidates[0].display.as_deref(), Some("main  -- default branch"));
        assert_eq!(c.candidates[0].suffix, None);
        assert_eq!(c.candidates[1].suffix.as_deref(), Some("/"));
    }
}
