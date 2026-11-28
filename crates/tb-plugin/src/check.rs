//! `tb plugin check`: manifest, command, handshake, view schema, permissions, then a
//! soak test with audit of child processes and sockets (FEATURES §8.5, ARCHITECTURE §11.4).
//! The audit is not a sandbox: it catches an agent forgetting to declare what it uses.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::host::{Event, Instance};
use crate::manifest::{Kind, Manifest, Plugin};
use crate::protocol::{BlockInfo, HostMsg, PaneSize, Target, ThemeInfo};
use crate::view::Problem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<Problem>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub plugin: String,
    pub ok: bool,
    pub checks: Vec<Check>,
    pub renders: u32,
    pub peak_rss_mb: Option<f64>,
}

impl Report {
    fn add(&mut self, name: &'static str, status: Status, detail: impl Into<String>, problems: Vec<Problem>) {
        self.checks.push(Check { name, status, detail: detail.into(), problems });
    }
    fn finish(mut self) -> Report {
        self.ok = !self.checks.iter().any(|c| c.status == Status::Fail);
        self
    }

    pub fn human(&self) -> String {
        let mut s = String::new();
        for c in &self.checks {
            let mark = match c.status {
                Status::Pass => "ok  ",
                Status::Warn => "warn",
                Status::Fail => "FAIL",
            };
            s += &format!("{mark}  {}: {}\n", c.name, c.detail);
            for p in &c.problems {
                s += &format!("        at {}: {}\n        fix: {}\n", p.path, p.error, p.hint);
            }
        }
        s += if self.ok { "\nplugin check passed\n" } else { "\nplugin check FAILED\n" };
        s
    }
}

/// RSS above this makes `check` warn (FEATURES §11: plugin processes are the real cost).
pub const RSS_BUDGET_MB: f64 = 60.0;
/// More renders per second than this makes `check` warn.
pub const RENDER_BUDGET_PER_S: f64 = 10.0;

pub fn run(dir: &Path, soak: Duration) -> Report {
    let mut r = Report { plugin: dir.display().to_string(), ok: false, checks: vec![], renders: 0, peak_rss_mb: None };

    // 1. manifest
    let text = match std::fs::read_to_string(dir.join("plugin.toml")) {
        Ok(t) => t,
        Err(e) => {
            r.add("manifest", Status::Fail, format!("cannot read plugin.toml: {e}"), vec![]);
            return r.finish();
        }
    };
    let manifest = match Manifest::parse(&text) {
        Ok(m) => m,
        Err(ps) => {
            r.add("manifest", Status::Fail, "plugin.toml is invalid", ps);
            return r.finish();
        }
    };
    r.plugin = manifest.name.clone();
    r.add(
        "manifest",
        Status::Pass,
        format!("{} v{}", manifest.name, manifest.version.as_deref().unwrap_or("?")),
        vec![],
    );
    let plugin = Plugin { dir: dir.to_path_buf(), manifest };

    // 2. command
    if let Some(exe) = plugin.manifest.command.first() {
        if resolve(exe, dir) {
            r.add("command", Status::Pass, plugin.manifest.command.join(" "), vec![]);
        } else {
            r.add(
                "command",
                Status::Fail,
                format!("\"{exe}\" not found on PATH or in the plugin directory"),
                vec![Problem {
                    path: "command[0]".into(),
                    error: "executable not found".into(),
                    hint: "install it, or use an absolute path or one relative to the plugin directory".into(),
                }],
            );
            return r.finish();
        }
    }
    if plugin.manifest.command.is_empty() {
        r.add("command", Status::Pass, "none (static contributions only)", vec![]);
        r.add("soak", Status::Pass, "nothing to run", vec![]);
        if !plugin.manifest.chip.is_empty() {
            check_chips(&plugin, &mut r);
        }
        check_decorations(&plugin, &mut r);
        return r.finish();
    }

    // 3. handshake
    let init = HostMsg::Init {
        protocol: 1,
        pane: PaneSize { cols: 60, rows: 20 },
        theme: ThemeInfo { dark: true },
        config: serde_json::to_value(&plugin.manifest.config).unwrap_or_default(),
    };
    let inst = match Instance::spawn(&plugin, &init) {
        Ok(i) => i,
        Err(e) => {
            r.add("handshake", Status::Fail, format!("cannot start: {e}"), vec![]);
            return r.finish();
        }
    };
    let mut events: Vec<Event> = vec![];
    let hello_deadline = Instant::now() + Duration::from_secs(5);
    let mut hello = false;
    while Instant::now() < hello_deadline && !hello {
        match inst.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Hello) => hello = true,
            Ok(Event::Exited { code, .. }) => {
                let err = inst.logs.lock().unwrap().stderr.last(5).join("\n");
                r.add("handshake", Status::Fail, format!("exited ({code:?}) before hello. stderr:\n{err}"), vec![]);
                return r.finish();
            }
            Ok(e) => events.push(e),
            Err(_) => {}
        }
    }
    if !hello {
        r.add(
            "handshake",
            Status::Fail,
            "no hello within 5 s",
            vec![Problem {
                path: "$".into(),
                error: "plugin did not reply to init".into(),
                hint: r#"read one line from stdin, then print {"type":"hello","protocol":1} and flush"#.into(),
            }],
        );
        inst.stop();
        return r.finish();
    }
    r.add("handshake", Status::Pass, "hello received", vec![]);

    // 4. soak (block actions: one invoke instead)
    let block_action = plugin.manifest.kind == Kind::BlockAction;
    if block_action {
        inst.send(&HostMsg::Invoke {
            action: plugin.manifest.block_action.as_ref().map(|b| b.label.clone()).unwrap_or_default(),
            block: Some(BlockInfo { command: "echo '{\"a\":1}'".into(), output: "{\"a\":1}\n".into(), exit: Some(0) }),
            arg: None,
        });
    }
    let no_pane = plugin.manifest.kind == Kind::Command;
    let end = Instant::now() + if block_action || no_pane { soak.min(Duration::from_secs(5)) } else { soak };
    let mut peak_kb = 0u64;
    let mut children: BTreeSet<String> = BTreeSet::new();
    let mut sockets: BTreeSet<String> = BTreeSet::new();
    let mut resized = false;
    let started = Instant::now();
    let mut exited: Option<(Option<i32>, Duration)> = None;
    let mut next_audit = Instant::now();
    while Instant::now() < end && exited.is_none() {
        if let Ok(e) = inst.events.recv_timeout(Duration::from_millis(100)) {
            if let Event::Exited { code, ran, .. } = &e {
                exited = Some((*code, *ran));
            }
            events.push(e);
        }
        if !resized && started.elapsed() > soak / 3 {
            resized = true;
            inst.send(&HostMsg::Resize { pane: PaneSize { cols: 100, rows: 30 } });
            inst.send(&HostMsg::Context { cwd: Some("/tmp".into()), git: None });
            inst.send(&HostMsg::Event {
                event: "click".into(),
                target: Some("check".into()),
                data: serde_json::Value::Null,
            });
        }
        if Instant::now() >= next_audit {
            next_audit = Instant::now() + Duration::from_millis(500);
            let (rss, kids) = group_stats(inst.pid);
            peak_kb = peak_kb.max(rss);
            children.extend(kids);
            if inst.is_running() {
                sockets.extend(group_sockets(inst.pid));
            }
        }
    }
    let dying_logs = inst.logs.lock().unwrap().stderr.last(5).join("\n");
    inst.stop();
    let stop_deadline = Instant::now() + Duration::from_secs(4);
    let mut stopped = exited.is_some();
    while !stopped && Instant::now() < stop_deadline {
        if let Ok(Event::Exited { .. }) = inst.events.recv_timeout(Duration::from_millis(100)) {
            stopped = true;
        }
    }

    // collect findings
    let mut bad_msgs = vec![];
    let mut denials = vec![];
    let mut renders = 0u32;
    let mut block_render = false;
    for e in &events {
        match e {
            Event::Invalid { line, problems } => {
                for p in problems {
                    bad_msgs.push(Problem {
                        path: p.path.clone(),
                        error: format!("{} (in: {line})", p.error),
                        hint: p.hint.clone(),
                    });
                }
            }
            Event::Denied { kind, fix } => denials.push(Problem {
                path: format!("permissions ({kind})"),
                error: format!("plugin sent `{kind}` without permission"),
                hint: fix.clone(),
            }),
            Event::Render { target, .. } => {
                renders += 1;
                block_render |= *target == Target::Block;
            }
            _ => {}
        }
    }
    r.renders = renders;
    if bad_msgs.is_empty() {
        r.add("messages", Status::Pass, format!("{renders} renders, all valid"), vec![]);
    } else {
        r.add("messages", Status::Fail, format!("{} invalid message problem(s)", bad_msgs.len()), bad_msgs);
    }
    if denials.is_empty() {
        r.add("permissions", Status::Pass, "no undeclared use of run / open_url", vec![]);
    } else {
        r.add("permissions", Status::Fail, "used a permission it did not declare", denials);
    }
    if block_action {
        if block_render {
            r.add("block_action", Status::Pass, "answered invoke with render target=\"block\"", vec![]);
        } else {
            r.add(
                "block_action",
                Status::Fail,
                "no render with target \"block\" after invoke",
                vec![Problem {
                    path: "$".into(),
                    error: "no block result".into(),
                    hint: r#"answer invoke with {"type":"render","target":"block","view":{…}}"#.into(),
                }],
            );
        }
    } else if no_pane {
        r.add("soak", Status::Pass, "no pane: nothing to render", vec![]);
    } else if let Some((code, ran)) = exited {
        let kind = if plugin.manifest.restart == crate::manifest::Restart::Never { Status::Fail } else { Status::Warn };
        r.add(
            "soak",
            kind,
            format!(
                "exited after {:.1}s with {code:?} (a widget should keep running). stderr:\n{dying_logs}",
                ran.as_secs_f64()
            ),
            vec![],
        );
    } else if renders == 0 && r.checks.iter().any(|c| c.name == "messages" && c.status == Status::Fail) {
        r.add("soak", Status::Fail, "no valid render (see messages)", vec![]);
    } else if renders == 0 {
        r.add(
            "soak",
            Status::Fail,
            format!("ran {:.0}s but never rendered", soak.as_secs_f64()),
            vec![Problem {
                path: "$".into(),
                error: "no render message".into(),
                hint: r#"print {"type":"render","view":{…}} after hello"#.into(),
            }],
        );
    } else {
        let rate = renders as f64 / soak.as_secs_f64().max(1.0);
        if rate > RENDER_BUDGET_PER_S {
            r.add(
                "soak",
                Status::Warn,
                format!("{rate:.0} renders/s; every render re-lays-out the pane, aim for ≤ {RENDER_BUDGET_PER_S}/s"),
                vec![],
            );
        } else {
            r.add(
                "soak",
                Status::Pass,
                format!("ran {:.0}s, {renders} renders ({rate:.1}/s)", soak.as_secs_f64()),
                vec![],
            );
        }
    }
    r.add(
        "shutdown",
        if stopped { Status::Pass } else { Status::Fail },
        if stopped { "stops on SIGTERM" } else { "still running 4 s after SIGTERM" },
        vec![],
    );

    // audit
    let mut declared: BTreeSet<&str> = plugin.manifest.permissions.exec.iter().map(|s| base(s)).collect();
    // forks of the plugin's own interpreter (a bash subshell) are not new programs
    declared.insert(base(&plugin.manifest.command[0]));
    let undeclared: Vec<Problem> = children
        .iter()
        .filter(|c| !declared.contains(c.as_str()))
        .map(|c| Problem {
            path: "permissions.exec".into(),
            error: format!("started `{c}` without declaring it"),
            hint: format!("add to plugin.toml:\n[permissions]\nexec = [\"{c}\"]"),
        })
        .collect();
    if undeclared.is_empty() {
        r.add(
            "exec audit",
            Status::Pass,
            if children.is_empty() {
                "started no other programs".to_string()
            } else {
                format!("started only declared programs ({})", children.iter().cloned().collect::<Vec<_>>().join(", "))
            },
            vec![],
        );
    } else {
        r.add("exec audit", Status::Fail, "started undeclared programs (an audit, not a sandbox)", undeclared);
    }
    if sockets.is_empty() {
        r.add("net audit", Status::Pass, "no network connections seen", vec![]);
    } else if plugin.manifest.permissions.net.is_empty() {
        let hosts: Vec<_> = sockets.iter().cloned().collect();
        r.add(
            "net audit",
            Status::Fail,
            format!("connected to {} without declaring `net`", hosts.join(", ")),
            vec![Problem {
                path: "permissions.net".into(),
                error: "undeclared network use".into(),
                hint: "add to plugin.toml:\n[permissions]\nnet = [\"host.example.com\"]".into(),
            }],
        );
    } else {
        r.add(
            "net audit",
            Status::Pass,
            format!(
                "connections seen: {} (declared: {})",
                sockets.iter().cloned().collect::<Vec<_>>().join(", "),
                plugin.manifest.permissions.net.join(", ")
            ),
            vec![],
        );
    }
    let mb = peak_kb as f64 / 1024.0;
    r.peak_rss_mb = Some((mb * 10.0).round() / 10.0);
    if mb > RSS_BUDGET_MB {
        r.add("memory", Status::Warn, format!("peak {mb:.0} MB RSS, above the {RSS_BUDGET_MB:.0} MB budget"), vec![]);
    } else {
        r.add("memory", Status::Pass, format!("peak {mb:.0} MB RSS"), vec![]);
    }
    if !plugin.manifest.palette.is_empty() {
        check_palette(&plugin, &init, &mut r);
    }
    if !plugin.manifest.chip.is_empty() {
        check_chips(&plugin, &mut r);
    }
    check_decorations(&plugin, &mut r);
    r.finish()
}

/// Decorations are our regexes (the manifest already refused ones that don't compile).
fn check_decorations(plugin: &Plugin, r: &mut Report) {
    let d = &plugin.manifest.decoration;
    if d.is_empty() {
        return;
    }
    let links = d.iter().filter(|x| x.action.is_some()).count();
    let counts = d.iter().filter(|x| x.count.is_some()).count();
    r.add("decorations", Status::Pass, format!("{} rule(s): {links} link, {counts} counting", d.len()), vec![]);
}

/// Chips: each command is run once in the plugin's folder; it must print a line, finish
/// within 2 s, and its program must be declared in `permissions.exec`.
fn check_chips(plugin: &Plugin, r: &mut Report) {
    let mut problems = vec![];
    let mut notes = vec![];
    let mut seen = vec![];
    for (i, c) in plugin.manifest.chip.iter().enumerate() {
        let Some(exe) = c.command.first() else { continue };
        if !resolve(exe, &plugin.dir) {
            problems.push(Problem {
                path: format!("chip[{i}].command[0]"),
                error: format!("\"{exe}\" not found on PATH or in the plugin directory"),
                hint: "install it, or ship a script in the plugin folder".into(),
            });
            continue;
        }
        let started = Instant::now();
        match crate::chip::run_chip(&c.command, &plugin.dir, &plugin.dir) {
            Some(line) => seen.push(format!("{}: {line}", c.label)),
            None if started.elapsed() >= crate::chip::CHIP_TIMEOUT => problems.push(Problem {
                path: format!("chip[{i}].command"),
                error: "took longer than 2 s and was killed".into(),
                hint: "a chip runs at every new prompt: keep it to a few milliseconds, or cache inside the command".into(),
            }),
            None => notes.push(format!("{}: exited non-zero or printed nothing in the plugin's folder (fine if it needs a repository or project)", c.label)),
        }
        let name = base(exe);
        if !plugin.dir.join(exe).is_file() && !plugin.manifest.permissions.exec.iter().any(|e| base(e) == name) {
            problems.push(Problem {
                path: format!("permissions.exec ({name})"),
                error: format!("chip \"{}\" runs `{name}` without declaring it", c.label),
                hint: format!("add to plugin.toml:\n[permissions]\nexec = [\"{name}\"]"),
            });
        }
    }
    if !problems.is_empty() {
        r.add("chips", Status::Fail, format!("{} chip problem(s)", problems.len()), problems);
    } else if !notes.is_empty() {
        r.add("chips", Status::Warn, notes.join("; "), vec![]);
    } else {
        r.add("chips", Status::Pass, seen.join("; "), vec![]);
    }
}

/// Palette entries: each is invoked on a fresh process. A label ending in "…" must be
/// answered with `choices`; the others must not produce invalid messages.
fn check_palette(plugin: &Plugin, init: &HostMsg, r: &mut Report) {
    let Ok(inst) = Instance::spawn(plugin, init) else {
        r.add("palette", Status::Fail, "cannot start the plugin for the palette check", vec![]);
        return;
    };
    let mut problems = vec![];
    let mut hello = false;
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until && !hello {
        match inst.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Hello) => hello = true,
            Ok(Event::Exited { .. }) => break,
            _ => {}
        }
    }
    if !hello {
        r.add("palette", Status::Fail, "no hello when started for a palette entry", vec![]);
        inst.stop();
        return;
    }
    for (i, e) in plugin.manifest.palette.iter().enumerate() {
        inst.send(&HostMsg::Invoke { action: e.id.clone(), block: None, arg: None });
        let wants_choices = e.label.trim_end().ends_with('…');
        let mut got_choices = false;
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && !(wants_choices && got_choices) {
            match inst.events.recv_timeout(Duration::from_millis(100)) {
                Ok(Event::Choices(items)) => {
                    got_choices = true;
                    if items.is_empty() {
                        problems.push(Problem {
                            path: format!("palette[{i}]"),
                            error: "`choices` had no items".into(),
                            hint: r#"send {"type":"choices","items":[{"label":"…"}]}"#.into(),
                        });
                    }
                    // Picking one: the same process gets the value back.
                    if let Some(c) = items.first() {
                        inst.send(&HostMsg::Invoke {
                            action: e.id.clone(),
                            block: None,
                            arg: Some(c.value.clone().unwrap_or_else(|| c.label.clone())),
                        });
                    }
                }
                Ok(Event::Invalid { problems: ps, line }) => {
                    problems.extend(ps.into_iter().map(|p| Problem {
                        path: p.path,
                        error: format!("{} (in: {line})", p.error),
                        hint: p.hint,
                    }));
                }
                Ok(Event::Exited { .. }) => break,
                _ => {}
            }
        }
        if wants_choices && !got_choices {
            problems.push(Problem {
                path: format!("palette[{i}]"),
                error: format!("\"{}\" ends in \"…\" but no `choices` message came within 3 s of invoke", e.label),
                hint: r#"answer invoke (no arg) with {"type":"choices","items":[{"label":"…","value":"…"}]}, or drop the "…" from the label"#.into(),
            });
        }
    }
    inst.stop();
    if problems.is_empty() {
        r.add(
            "palette",
            Status::Pass,
            format!(
                "{} entr{} answered",
                plugin.manifest.palette.len(),
                if plugin.manifest.palette.len() == 1 { "y" } else { "ies" }
            ),
            vec![],
        );
    } else {
        r.add("palette", Status::Fail, format!("{} palette problem(s)", problems.len()), problems);
    }
}

fn base(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}

fn resolve(exe: &str, dir: &Path) -> bool {
    if exe.contains('/') {
        return dir.join(exe).exists();
    }
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).exists()))
}

/// (total RSS in KB, names of programs in the group other than its leader).
fn group_stats(pgid: u32) -> (u64, Vec<String>) {
    let Ok(out) = Command::new("ps").args(["-axo", "pid=,pgid=,rss=,comm="]).output() else { return (0, vec![]) };
    let text = String::from_utf8_lossy(&out.stdout);
    let (mut rss, mut kids) = (0, vec![]);
    for l in text.lines() {
        let mut it = l.split_whitespace();
        let (Some(pid), Some(g), Some(r)) = (it.next(), it.next(), it.next()) else { continue };
        if g.parse::<u32>().ok() != Some(pgid) {
            continue;
        }
        rss += r.parse::<u64>().unwrap_or(0);
        let comm: Vec<&str> = it.collect();
        if pid.parse::<u32>().ok() != Some(pgid) && !comm.first().is_some_and(|c| c.starts_with('(')) {
            kids.push(base(&comm.join(" ")).to_string());
        }
    }
    (rss, kids)
}

/// Remote endpoints of the group's sockets (`lsof`; nothing if it is missing).
fn group_sockets(pgid: u32) -> Vec<String> {
    let Ok(out) = Command::new("lsof").args(["-nP", "-i", "-a", "-g", &pgid.to_string(), "-Fn"]).output() else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix('n'))
        .filter_map(|n| n.split("->").nth(1))
        .map(String::from)
        .collect()
}
