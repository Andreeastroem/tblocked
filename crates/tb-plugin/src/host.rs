//! Plugin processes (ARCHITECTURE §11.2): spawn in their own process group, frame stdout
//! into NDJSON, enforce the permissions that go through our protocol, keep capped logs.
//!
//! Threading: per running plugin a stdout reader (which also reaps the child), a stderr
//! reader and a stdin writer, all blocked in `read`/`recv`, so they cost nothing while idle.
//! The app drains `Instance::events` on its main loop. (tb-io's kqueue loop is not used for
//! pipes yet: three parked threads per plugin is cheaper than the complexity, and plugin
//! processes are the real cost; see ARCHITECTURE Phase 4 notes.)

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::manifest::{Plugin, Restart};
use crate::protocol::{HostMsg, Level, MAX_LINE, PluginMsg, Target};
use crate::view::{Problem, ViewNode};

/// Called after an event is queued, to wake the UI loop.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// What the host's UI loop receives from one plugin.
#[derive(Debug)]
pub enum Event {
    Hello,
    Render {
        view: ViewNode,
        target: Target,
    },
    Notify(String),
    Run(String),
    OpenUrl(String),
    Log {
        level: Level,
        msg: String,
    },
    Choices(Vec<crate::protocol::Choice>),
    /// A message the manifest does not allow. `fix` is the exact manifest line to add.
    Denied {
        kind: &'static str,
        fix: String,
    },
    /// A line that is not a valid message, with every problem and its JSON path.
    Invalid {
        line: String,
        problems: Vec<Problem>,
    },
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
        ran: Duration,
    },
}

/// Capped text ring: oldest lines go first once `cap` bytes are exceeded.
#[derive(Debug, Default)]
pub struct Ring {
    lines: VecDeque<String>,
    bytes: usize,
    cap: usize,
}

impl Ring {
    pub fn new(cap: usize) -> Ring {
        Ring { cap, ..Ring::default() }
    }
    pub fn push(&mut self, line: String) {
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.bytes > self.cap && self.lines.len() > 1 {
            if let Some(l) = self.lines.pop_front() {
                self.bytes -= l.len();
            }
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.lines.iter()
    }
    pub fn last(&self, n: usize) -> Vec<String> {
        let skip = self.lines.len().saturating_sub(n);
        self.lines.iter().skip(skip).cloned().collect()
    }
}

#[derive(Debug)]
pub struct Logs {
    /// stderr, 256 KB.
    pub stderr: Ring,
    /// Both directions, 512 KB: `→` to the plugin, `←` from it.
    pub protocol: Ring,
    pub sent: u64,
    pub received: u64,
    pub started: Instant,
}

impl Logs {
    fn new() -> Logs {
        Logs {
            stderr: Ring::new(256 << 10),
            protocol: Ring::new(512 << 10),
            sent: 0,
            received: 0,
            started: Instant::now(),
        }
    }
}

/// Permission check for the messages that go through our protocol (FEATURES §8.3).
/// Returns `(kind, fix)` when denied.
pub fn denied(p: &Plugin, msg: &PluginMsg) -> Option<(&'static str, String)> {
    let perms = &p.manifest.permissions;
    match msg {
        PluginMsg::Run { .. } if !perms.terminal.iter().any(|t| t == "run") => {
            Some(("run", "add to plugin.toml:\n[permissions]\nterminal = [\"run\"]".into()))
        }
        PluginMsg::OpenUrl { .. } if !perms.open_url => {
            Some(("open_url", "add to plugin.toml:\n[permissions]\nopen_url = true".into()))
        }
        _ => None,
    }
}

/// Whether `context` messages may be sent to this plugin.
pub fn may_receive(p: &Plugin, msg: &HostMsg) -> bool {
    !matches!(msg, HostMsg::Context { .. }) || p.manifest.permissions.context
}

pub struct Instance {
    pub plugin: Plugin,
    pub pid: u32,
    pub events: Receiver<Event>,
    pub logs: Arc<Mutex<Logs>>,
    tx: SyncSender<String>,
    exited: Arc<AtomicBool>,
}

impl Instance {
    /// Spawn and send `init`. The caller waits for `Event::Hello` (≤ 5 s) and restarts or
    /// reports on `Event::Exited`.
    pub fn spawn(plugin: &Plugin, init: &HostMsg) -> std::io::Result<Instance> {
        Self::spawn_notify(plugin, init, None)
    }

    /// Like [`Instance::spawn`]; `notify` is called (from a reader thread) after every event
    /// is queued, so the app's event loop can wake and drain `events`.
    pub fn spawn_notify(plugin: &Plugin, init: &HostMsg, notify: Option<Notify>) -> std::io::Result<Instance> {
        use std::os::unix::process::CommandExt;
        let Some((exe, args)) = plugin.manifest.command.split_first() else {
            return Err(std::io::Error::other("plugin.toml has no command"));
        };
        let mut child = Command::new(exe)
            .args(args)
            .current_dir(&plugin.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let pid = child.id();
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let logs = Arc::new(Mutex::new(Logs::new()));
        let exited = Arc::new(AtomicBool::new(false));
        let (etx, events) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel::<String>(64);

        // writer
        {
            let logs = logs.clone();
            std::thread::Builder::new().name("tb-plugin-w".into()).spawn(move || {
                let mut stdin = stdin;
                while let Ok(line) = rx.recv() {
                    if stdin
                        .write_all(line.as_bytes())
                        .and_then(|_| stdin.write_all(b"\n"))
                        .and_then(|_| stdin.flush())
                        .is_err()
                    {
                        break;
                    }
                    let mut l = logs.lock().unwrap();
                    l.sent += 1;
                    l.protocol.push(format!("→ {line}"));
                }
            })?;
        }
        // stderr
        {
            let logs = logs.clone();
            std::thread::Builder::new().name("tb-plugin-e".into()).spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    logs.lock().unwrap().stderr.push(line);
                }
            })?;
        }
        // stdout + reaper
        {
            let logs = logs.clone();
            let exited = exited.clone();
            let plugin = plugin.clone();
            let notify = notify.clone();
            std::thread::Builder::new().name("tb-plugin-r".into()).spawn(move || {
                read_stdout(stdout, &plugin, &logs, &etx, notify.as_deref());
                let status = child.wait().ok();
                exited.store(true, Ordering::SeqCst);
                use std::os::unix::process::ExitStatusExt;
                let ran = logs.lock().unwrap().started.elapsed();
                let _ = etx.send(Event::Exited {
                    code: status.and_then(|s| s.code()),
                    signal: status.and_then(|s| s.signal()),
                    ran,
                });
                if let Some(n) = &notify {
                    n();
                }
            })?;
        }
        let inst = Instance { plugin: plugin.clone(), pid, events, logs, tx, exited };
        inst.send(init);
        Ok(inst)
    }

    /// Queue a message. Dropped (and logged) if the plugin is not reading (queue of 64 full).
    pub fn send(&self, msg: &HostMsg) {
        if !may_receive(&self.plugin, msg) {
            return;
        }
        let line = serde_json::to_string(msg).expect("host messages serialize");
        if self.tx.try_send(line).is_err() {
            self.logs.lock().unwrap().protocol.push("! dropped a message: plugin is not reading".into());
        }
    }

    pub fn is_running(&self) -> bool {
        !self.exited.load(Ordering::SeqCst)
    }

    fn signal(&self, sig: i32) {
        if self.is_running() {
            unsafe { libc::killpg(self.pid as i32, sig) };
        }
    }

    /// Hidden pane: stop the whole group with SIGSTOP (no CPU, pages stay resident).
    pub fn pause(&self) {
        self.signal(libc::SIGSTOP);
    }
    pub fn resume(&self) {
        self.signal(libc::SIGCONT);
    }

    /// SIGTERM the group (after waking it), SIGKILL after 2 s if it is still there.
    pub fn stop(&self) {
        self.signal(libc::SIGCONT);
        self.signal(libc::SIGTERM);
        let (pid, exited) = (self.pid as i32, self.exited.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            if !exited.load(Ordering::SeqCst) {
                unsafe { libc::killpg(pid, libc::SIGKILL) };
            }
        });
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if self.is_running() {
            self.stop();
        }
    }
}

fn read_stdout(
    stdout: impl Read,
    plugin: &Plugin,
    logs: &Arc<Mutex<Logs>>,
    tx: &mpsc::Sender<Event>,
    notify: Option<&(dyn Fn() + Send + Sync)>,
) {
    let mut r = BufReader::new(stdout);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        // read one line, at most MAX_LINE bytes
        let n = match (&mut r).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        if n > MAX_LINE && buf.last() != Some(&b'\n') {
            // too long: skip the rest of the line
            let mut sink = Vec::new();
            let _ = r.read_until(b'\n', &mut sink);
            let _ = tx.send(Event::Invalid {
                line: String::from_utf8_lossy(&buf[..80]).into_owned() + "…",
                problems: vec![Problem {
                    path: "$".into(),
                    error: format!("line longer than {MAX_LINE} bytes"),
                    hint: "send smaller views; lists and tables should be truncated by the plugin".into(),
                }],
            });
            continue;
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(['\n', '\r']);
        if line.trim().is_empty() {
            continue;
        }
        {
            let mut l = logs.lock().unwrap();
            l.received += 1;
            // keep the protocol log cheap: renders can be large
            let shown: String = line.chars().take(2000).collect();
            l.protocol.push(format!("← {shown}"));
        }
        let ev = match crate::protocol::parse_line(line) {
            Err(problems) => Event::Invalid { line: line.chars().take(200).collect(), problems },
            Ok(msg) => match denied(plugin, &msg) {
                Some((kind, fix)) => {
                    logs.lock().unwrap().stderr.push(format!("tblocked: denied `{kind}`: {fix}"));
                    Event::Denied { kind, fix }
                }
                None => match msg {
                    PluginMsg::Hello { .. } => Event::Hello,
                    PluginMsg::Render { view, target } => Event::Render { view, target },
                    PluginMsg::Notify { text } => Event::Notify(text),
                    PluginMsg::Run { command } => Event::Run(command),
                    PluginMsg::OpenUrl { url } => Event::OpenUrl(url),
                    PluginMsg::Log { level, msg } => Event::Log { level, msg },
                    PluginMsg::Choices { items } => Event::Choices(items),
                },
            },
        };
        if tx.send(ev).is_err() {
            return;
        }
        if let Some(n) = notify {
            n();
        }
    }
}

/// Restart backoff: 1 s, 2 s, 4 s … capped at 30 s.
pub fn backoff(restarts: u32) -> Duration {
    Duration::from_secs((1u64 << restarts.min(5)).min(30))
}

/// Whether the restart policy wants a restart after this exit.
pub fn should_restart(policy: Restart, clean_exit: bool) -> bool {
    match policy {
        Restart::Never => false,
        Restart::OnFailure => !clean_exit,
        Restart::Always => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use crate::protocol::{PaneSize, ThemeInfo};

    fn plugin(toml: &str) -> Plugin {
        Plugin { dir: std::env::temp_dir(), manifest: Manifest::parse(toml).unwrap() }
    }

    fn init() -> HostMsg {
        HostMsg::Init {
            protocol: 1,
            pane: PaneSize { cols: 80, rows: 24 },
            theme: ThemeInfo { dark: true },
            config: serde_json::Value::Null,
        }
    }

    #[test]
    fn permissions() {
        let p = plugin("name=\"a\"\ncommand=[\"x\"]\n");
        assert!(denied(&p, &PluginMsg::Run { command: "ls".into() }).is_some());
        assert!(denied(&p, &PluginMsg::OpenUrl { url: "u".into() }).unwrap().1.contains("open_url = true"));
        let p = plugin("name=\"a\"\ncommand=[\"x\"]\n[permissions]\nterminal=[\"run\"]\nopen_url=true\n");
        assert!(denied(&p, &PluginMsg::Run { command: "ls".into() }).is_none());
        assert!(!may_receive(&plugin("name=\"a\"\ncommand=[\"x\"]\n"), &HostMsg::Context { cwd: None, git: None }));
    }

    #[test]
    fn backoff_and_policy() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(9), Duration::from_secs(30));
        assert!(!should_restart(Restart::OnFailure, true));
        assert!(should_restart(Restart::OnFailure, false));
        assert!(should_restart(Restart::Always, true));
    }

    #[test]
    fn ring_is_capped() {
        let mut r = Ring::new(10);
        for i in 0..20 {
            r.push(format!("line{i}"));
        }
        assert!(r.iter().count() <= 2);
        assert_eq!(r.last(1), ["line19"]);
    }

    #[test]
    fn real_process_handshake_render_and_denial() {
        let script = r#"read init; echo '{"type":"hello","protocol":1}'; echo '{"type":"render","view":{"type":"text","value":"hi"}}'; echo '{"type":"run","command":"ls"}'; echo oops; echo err >&2"#;
        let p = plugin(&format!("name=\"sh\"\ncommand=[\"sh\",\"-c\",{}]\n", serde_json::to_string(script).unwrap()));
        let inst = Instance::spawn(&p, &init()).unwrap();
        let mut got = vec![];
        loop {
            let ev = inst.events.recv_timeout(Duration::from_secs(5)).expect("event");
            let done = matches!(ev, Event::Exited { .. });
            got.push(ev);
            if done {
                break;
            }
        }
        assert!(matches!(got[0], Event::Hello));
        assert!(matches!(got[1], Event::Render { .. }));
        assert!(matches!(got[2], Event::Denied { kind: "run", .. }));
        assert!(matches!(got[3], Event::Invalid { .. }));
        assert!(matches!(got[4], Event::Exited { code: Some(0), .. }));
        let logs = inst.logs.lock().unwrap();
        assert!(logs.stderr.iter().any(|l| l == "err"));
        assert!(logs.protocol.iter().any(|l| l.starts_with("→ {\"type\":\"init\"")));
    }

    #[test]
    fn pause_resume_stop() {
        let p = plugin(
            "name=\"sl\"\ncommand=[\"sh\",\"-c\",\"read x; echo '{\\\"type\\\":\\\"hello\\\",\\\"protocol\\\":1}'; sleep 30\"]\n",
        );
        let inst = Instance::spawn(&p, &init()).unwrap();
        assert!(matches!(inst.events.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Hello));
        inst.pause();
        inst.resume();
        inst.stop();
        match inst.events.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Exited { signal, .. } => assert_eq!(signal, Some(libc::SIGTERM)),
            e => panic!("{e:?}"),
        }
    }
}
