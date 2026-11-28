//! `tb plugin …`, headless: no window, no wgpu.

use std::path::PathBuf;
use std::time::Duration;

use crate::{check, host, manifest, plugins_dir, scaffold};

const USAGE: &str = "usage:
  tb plugin new <name> [--lang python|ts|bash]   scaffold ~/.config/tblocked/plugins/<name>
  tb plugin check <name|path> [--json] [--soak <secs>]   manifest, handshake, schema, permissions, soak (default 15 s)
  tb plugin list [--json]                        installed plugins and manifest problems
  tb plugin schema [--manifest]                  JSON schema of the protocol, views and manifest
  tb plugin logs <name> [--seconds <n>]          run it headless for n seconds (default 5), print protocol and stderr";

/// `args` are the words after `plugin`. Returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    let mut a = args.iter().map(String::as_str);
    let Some(cmd) = a.next() else { return usage("") };
    let rest: Vec<&str> = a.collect();
    let flag = |f: &str| rest.contains(&f);
    let value = |f: &str| rest.iter().position(|x| *x == f).and_then(|i| rest.get(i + 1)).copied();
    let positional = || {
        let mut skip = false;
        let mut out = None;
        for w in &rest {
            if skip {
                skip = false;
                continue;
            }
            if matches!(*w, "--lang" | "--soak" | "--seconds") {
                skip = true;
                continue;
            }
            if !w.starts_with("--") {
                out = Some(*w);
                break;
            }
        }
        out
    };
    match cmd {
        "new" => {
            let Some(name) = positional() else { return usage("new needs a name") };
            let Some(lang) = scaffold::Lang::parse(value("--lang").unwrap_or("python")) else {
                return usage("--lang must be python, ts or bash");
            };
            match scaffold::create(&plugins_dir(), name, lang) {
                Ok(d) => {
                    println!("created {}\nnext: tb plugin check {name}", d.display());
                    0
                }
                Err(e) => fail(&e),
            }
        }
        "check" => {
            let Some(target) = positional() else { return usage("check needs a plugin name or path") };
            let dir = resolve_dir(target);
            let soak = Duration::from_secs_f64(value("--soak").and_then(|s| s.parse().ok()).unwrap_or(15.0));
            let report = check::run(&dir, soak);
            if flag("--json") {
                println!("{}", serde_json::to_string_pretty(&report).expect("report serializes"));
            } else {
                print!("{}", report.human());
            }
            if report.ok { 0 } else { 1 }
        }
        "list" => {
            let found = manifest::scan(&plugins_dir());
            if flag("--json") {
                let v: Vec<_> = found.iter().map(|(d, m)| match m {
                    Ok(m) => serde_json::json!({"dir": d, "name": m.name, "kind": m.kind, "version": m.version, "ok": true}),
                    Err(p) => serde_json::json!({"dir": d, "ok": false, "problems": p}),
                }).collect();
                println!("{}", serde_json::to_string_pretty(&v).expect("serializes"));
            } else if found.is_empty() {
                println!("no plugins in {} (try `tb plugin new <name>`)", plugins_dir().display());
            }
            if !flag("--json") {
                for (d, m) in &found {
                    match m {
                        Ok(m) => println!("{:<20} {:?} {}", m.name, m.kind, m.version.as_deref().unwrap_or("")),
                        Err(ps) => {
                            println!(
                                "{:<20} BROKEN",
                                d.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
                            );
                            for p in ps {
                                println!("    {}: {}", p.path, p.error)
                            }
                        }
                    }
                }
            }
            0
        }
        "schema" => {
            println!("{}", if flag("--manifest") { scaffold::manifest_schema_json() } else { scaffold::schema_json() });
            0
        }
        "logs" => {
            let Some(name) = positional() else { return usage("logs needs a plugin name") };
            let secs: f64 = value("--seconds").and_then(|s| s.parse().ok()).unwrap_or(5.0);
            logs(name, Duration::from_secs_f64(secs))
        }
        _ => usage(&format!("unknown subcommand \"{cmd}\"")),
    }
}

fn logs(name: &str, dur: Duration) -> i32 {
    let plugin = match manifest::load(&plugins_dir(), name) {
        Ok(p) => p,
        Err(e) => return fail(&e),
    };
    let init = crate::protocol::HostMsg::Init {
        protocol: 1,
        pane: crate::protocol::PaneSize { cols: 60, rows: 20 },
        theme: crate::protocol::ThemeInfo { dark: true },
        config: serde_json::to_value(&plugin.manifest.config).unwrap_or_default(),
    };
    let inst = match host::Instance::spawn(&plugin, &init) {
        Ok(i) => i,
        Err(e) => return fail(&format!("cannot start: {e}")),
    };
    let end = std::time::Instant::now() + dur;
    while std::time::Instant::now() < end {
        if let Ok(host::Event::Exited { .. }) = inst.events.recv_timeout(Duration::from_millis(100)) {
            break;
        }
    }
    inst.stop();
    std::thread::sleep(Duration::from_millis(200));
    let l = inst.logs.lock().unwrap();
    println!("--- protocol ({} sent, {} received)", l.sent, l.received);
    for line in l.protocol.last(200) {
        println!("{line}")
    }
    println!("--- stderr");
    for line in l.stderr.last(100) {
        println!("{line}")
    }
    0
}

fn resolve_dir(target: &str) -> PathBuf {
    let p = PathBuf::from(target);
    if target.contains('/') || p.join("plugin.toml").exists() { p } else { plugins_dir().join(target) }
}

fn usage(msg: &str) -> i32 {
    if !msg.is_empty() {
        eprintln!("error: {msg}\n")
    }
    eprintln!("{USAGE}");
    2
}

fn fail(msg: &str) -> i32 {
    eprintln!("error: {msg}");
    1
}
