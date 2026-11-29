//! Built-in widgets (FEATURES §6, ARCHITECTURE §13). A collector samples the system and
//! produces a [`ViewNode`], the same type plugins send, so built-in and plugin widgets share
//! one renderer, one hover behaviour and one ⌘F text extraction.
//!
//! Cost control: nothing here runs on its own. The app calls [`Collector::sample`] from a
//! timer that exists only while a widget pane of that kind is visible, and each kind
//! refreshes only what it shows (`sysinfo` with minimal refresh kinds). Samples live in
//! ring buffers of 120 points.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use sysinfo::{
    CpuRefreshKind, MemoryRefreshKind, Networks, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System,
};
use tb_plugin::view::{Cell, Series};
use tb_plugin::{Tone, ViewNode};

pub const HISTORY: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Cpu,
    Memory,
    Network,
    Processes,
    Git,
    Clock,
}

pub const ALL: [Kind; 6] = [Kind::Cpu, Kind::Memory, Kind::Network, Kind::Processes, Kind::Git, Kind::Clock];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Cpu => "cpu",
            Kind::Memory => "memory",
            Kind::Network => "network",
            Kind::Processes => "processes",
            Kind::Git => "git",
            Kind::Clock => "clock",
        }
    }
    pub fn from_name(s: &str) -> Option<Kind> {
        ALL.into_iter().find(|k| k.name() == s)
    }
    pub fn title(self) -> &'static str {
        match self {
            Kind::Cpu => "CPU",
            Kind::Memory => "Memory",
            Kind::Network => "Network",
            Kind::Processes => "Processes",
            Kind::Git => "Git",
            Kind::Clock => "Clock",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Cpu => "▤",
            Kind::Memory => "▦",
            Kind::Network => "⇅",
            Kind::Processes => "☰",
            Kind::Git => "⎇",
            Kind::Clock => "◷",
        }
    }
    /// How often the app should call `sample` while the widget is visible.
    pub fn interval(self) -> Duration {
        match self {
            Kind::Cpu | Kind::Memory | Kind::Network | Kind::Clock => Duration::from_secs(1),
            // ⚠ the costly one: a process table refresh.
            Kind::Processes => Duration::from_secs(2),
            Kind::Git => Duration::from_secs(3),
        }
    }
}

fn push(q: &mut VecDeque<f64>, v: f64) {
    if q.len() == HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

fn tone_for(pct: f64) -> Tone {
    if pct >= 90.0 {
        Tone::Err
    } else if pct >= 70.0 {
        Tone::Warn
    } else {
        Tone::Accent
    }
}

fn bytes(n: f64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n, 0);
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{v:.0} B") } else { format!("{v:.1} {}", U[i]) }
}

/// `263M`, `6M`, `1.2G`: short enough for a narrow table column.
fn compact_bytes(n: f64) -> String {
    const U: [&str; 5] = ["B", "K", "M", "G", "T"];
    let (mut v, mut i) = (n, 0);
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i >= 3 && v < 10.0 { format!("{v:.1}{}", U[i]) } else { format!("{v:.0}{}", U[i]) }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitInfo {
    pub cwd: String,
    pub branch: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<(String, String)>,
    pub not_a_repo: bool,
}

/// `git status` for `cwd`. One short process; the app runs it off the UI thread.
pub fn git_status(cwd: &Path) -> GitInfo {
    let mut info = GitInfo { cwd: cwd.display().to_string(), ..Default::default() };
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(cwd)
        .args(["status", "--porcelain=v1", "-b"])
        .output();
    let Ok(out) = out else {
        info.not_a_repo = true;
        return info;
    };
    if !out.status.success() {
        info.not_a_repo = true;
        return info;
    }
    parse_git(&String::from_utf8_lossy(&out.stdout), &mut info);
    info
}

pub fn parse_git(text: &str, info: &mut GitInfo) {
    for (i, line) in text.lines().enumerate() {
        if i == 0 {
            let l = line.trim_start_matches("## ");
            let (name, rest) = l.split_once(" [").map(|(a, b)| (a, Some(b))).unwrap_or((l, None));
            let name = name.split("...").next().unwrap_or(name);
            info.branch = Some(name.strip_prefix("No commits yet on ").unwrap_or(name).to_string());
            for part in rest.unwrap_or("").trim_end_matches(']').split(", ") {
                if let Some(n) = part.strip_prefix("ahead ") {
                    info.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix("behind ") {
                    info.behind = n.parse().unwrap_or(0);
                }
            }
        } else if line.len() > 3 {
            info.changes.push((line[..2].trim().to_string(), line[3..].to_string()));
        }
    }
}

pub struct Collector {
    sys: System,
    nets: Networks,
    pub cpu: VecDeque<f64>,
    pub cores: Vec<f32>,
    pub mem: VecDeque<f64>,
    pub swap_pct: f64,
    pub down: VecDeque<f64>,
    pub up: VecDeque<f64>,
    pub git: Option<GitInfo>,
    pub now: String,
    /// Process refreshes so far: CPU % needs two to mean anything.
    proc_samples: u32,
}

impl Default for Collector {
    fn default() -> Self {
        Self::new()
    }
}

impl Collector {
    pub fn new() -> Collector {
        Collector {
            sys: System::new_with_specifics(RefreshKind::nothing()),
            nets: Networks::new(),
            cpu: VecDeque::new(),
            cores: vec![],
            mem: VecDeque::new(),
            swap_pct: 0.0,
            down: VecDeque::new(),
            up: VecDeque::new(),
            git: None,
            now: String::new(),
            proc_samples: 0,
        }
    }

    /// Resident memory of one process, in bytes (a targeted refresh, not a full walk).
    pub fn rss(&mut self, pid: u32) -> Option<u64> {
        let pid = sysinfo::Pid::from_u32(pid);
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        self.sys.process(pid).map(|p| p.memory())
    }

    /// Refresh only what `kind` shows.
    pub fn sample(&mut self, kind: Kind) {
        match kind {
            Kind::Cpu => {
                self.sys.refresh_cpu_specifics(CpuRefreshKind::nothing().with_cpu_usage());
                push(&mut self.cpu, self.sys.global_cpu_usage() as f64);
                self.cores = self.sys.cpus().iter().map(|c| c.cpu_usage()).collect();
            }
            Kind::Memory => {
                self.sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram().with_swap());
                let total = self.sys.total_memory().max(1) as f64;
                push(&mut self.mem, self.sys.used_memory() as f64 / total * 100.0);
                let st = self.sys.total_swap();
                self.swap_pct = if st == 0 { 0.0 } else { self.sys.used_swap() as f64 / st as f64 * 100.0 };
            }
            Kind::Network => {
                self.nets.refresh(true);
                let (mut d, mut u) = (0u64, 0u64);
                for n in self.nets.values() {
                    d += n.received();
                    u += n.transmitted();
                }
                push(&mut self.down, d as f64);
                push(&mut self.up, u as f64);
            }
            Kind::Processes => {
                self.sys.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );
                self.proc_samples = self.proc_samples.saturating_add(1);
            }
            Kind::Clock => self.now = clock_now(),
            Kind::Git => {}
        }
    }

    pub fn view(&self, kind: Kind) -> ViewNode {
        match kind {
            Kind::Cpu => self.cpu_view(),
            Kind::Memory => self.memory_view(),
            Kind::Network => self.network_view(),
            Kind::Processes => self.processes_view(),
            Kind::Git => git_view(self.git.as_ref()),
            Kind::Clock => clock_view(&self.now),
        }
    }

    fn cpu_view(&self) -> ViewNode {
        let last = self.cpu.back().copied().unwrap_or(0.0);
        let mut children = vec![
            ViewNode::Stat {
                label: "CPU".into(),
                value: format!("{last:.0}"),
                unit: Some("%".into()),
                tone: Some(tone_for(last)),
            },
            ViewNode::Sparkline {
                series: vec![Series {
                    name: "cpu".into(),
                    values: self.cpu.iter().copied().collect(),
                    tone: Some(Tone::Accent),
                }],
                unit: Some("%".into()),
                step: Some(1.0),
                x: None,
                max: Some(100.0),
            },
            ViewNode::Divider {},
        ];
        for (i, c) in self.cores.iter().enumerate() {
            children.push(ViewNode::Bar {
                value: *c as f64,
                max: 100.0,
                label: Some(format!("core {i}")),
                tone: Some(tone_for(*c as f64)),
            });
        }
        ViewNode::Col { children, gap: None }
    }

    fn memory_view(&self) -> ViewNode {
        let used = self.sys.used_memory() as f64;
        let total = self.sys.total_memory() as f64;
        let last = self.mem.back().copied().unwrap_or(0.0);
        ViewNode::Col {
            gap: None,
            children: vec![
                ViewNode::Stat {
                    label: "memory".into(),
                    value: format!("{} / {}", bytes(used), bytes(total)),
                    unit: None,
                    tone: Some(tone_for(last)),
                },
                ViewNode::Bar { value: last, max: 100.0, label: Some("RAM".into()), tone: Some(tone_for(last)) },
                ViewNode::Sparkline {
                    series: vec![Series {
                        name: "used".into(),
                        values: self.mem.iter().copied().collect(),
                        tone: Some(Tone::Accent2),
                    }],
                    unit: Some("%".into()),
                    step: Some(1.0),
                    x: None,
                    max: Some(100.0),
                },
                ViewNode::Bar { value: self.swap_pct, max: 100.0, label: Some("swap".into()), tone: Some(Tone::Dim) },
            ],
        }
    }

    fn network_view(&self) -> ViewNode {
        let (d, u) = (self.down.back().copied().unwrap_or(0.0), self.up.back().copied().unwrap_or(0.0));
        ViewNode::Col {
            gap: None,
            children: vec![
                ViewNode::Row {
                    gap: None,
                    children: vec![
                        ViewNode::Stat {
                            label: "down".into(),
                            value: format!("{}/s", bytes(d)),
                            unit: None,
                            tone: Some(Tone::Ok),
                        },
                        ViewNode::Stat {
                            label: "up".into(),
                            value: format!("{}/s", bytes(u)),
                            unit: None,
                            tone: Some(Tone::Accent2),
                        },
                    ],
                },
                ViewNode::Sparkline {
                    series: vec![
                        Series {
                            name: "down".into(),
                            values: self.down.iter().copied().collect(),
                            tone: Some(Tone::Ok),
                        },
                        Series {
                            name: "up".into(),
                            values: self.up.iter().copied().collect(),
                            tone: Some(Tone::Accent2),
                        },
                    ],
                    unit: Some("B/s".into()),
                    step: Some(1.0),
                    x: None,
                    max: None,
                },
            ],
        }
    }

    fn processes_view(&self) -> ViewNode {
        let ready = self.proc_samples >= 2;
        if std::env::var_os("TB_DEMO_PROCS").is_some() {
            return demo_processes(self.proc_samples);
        }
        // The busiest by cpu and the biggest by memory (so sorting by either column is
        // right); the pane scrolls through them and the app orders the rows.
        let mut by_cpu: Vec<_> = self.sys.processes().values().collect();
        by_cpu.sort_by(|a, b| b.cpu_usage().total_cmp(&a.cpu_usage()));
        let mut by_mem = by_cpu.clone();
        by_mem.sort_by_key(|p| std::cmp::Reverse(p.memory()));
        let mut seen = std::collections::HashSet::new();
        let rows = by_cpu
            .iter()
            .take(PROCESS_ROWS)
            .chain(by_mem.iter().take(PROCESS_ROWS))
            .filter(|p| seen.insert(p.pid()))
            .map(|p| {
                let c = p.cpu_usage() as f64;
                let cpu = if ready {
                    Cell::Toned { text: format!("{c:.0}%"), tone: Some(tone_for(c)) }
                } else {
                    Cell::Plain("–".into())
                };
                vec![
                    Cell::Plain(p.name().to_string_lossy().into_owned()),
                    cpu,
                    Cell::Plain(compact_bytes(p.memory() as f64)),
                    Cell::Plain(p.pid().to_string()),
                ]
            })
            .collect();
        ViewNode::Table {
            columns: vec!["process".into(), "cpu".into(), "mem".into(), "pid".into()],
            rows,
            actions: None,
        }
    }
}

/// Canned, gently moving process rows for promo footage (`TB_DEMO_PROCS=1`): the real list
/// shows whatever the recording machine happens to run.
fn demo_processes(tick: u32) -> ViewNode {
    const ROWS: [(&str, f64, f64, u32); 12] = [
        ("rustc", 38.0, 912e6, 41822),
        ("cargo", 6.0, 118e6, 41790),
        ("rust-analyzer", 9.0, 1.4e9, 40117),
        ("node", 7.0, 412e6, 39930),
        ("postgres", 3.0, 188e6, 1204),
        ("redis-server", 1.0, 36e6, 1190),
        ("nginx", 1.0, 22e6, 1177),
        ("docker", 4.0, 640e6, 1311),
        ("tb", 1.0, 131e6, 42001),
        ("zsh", 0.0, 6e6, 42010),
        ("ssh-agent", 0.0, 4e6, 811),
        ("launchd", 0.0, 12e6, 1),
    ];
    let rows = ROWS
        .iter()
        .enumerate()
        .map(|(i, &(name, cpu, mem, pid))| {
            let wob = (((tick as usize + i * 7) % 11) as f64 - 5.0) * 0.12;
            let c = (cpu * (1.0 + wob)).max(0.0);
            vec![
                Cell::Plain(name.into()),
                Cell::Toned { text: format!("{c:.0}%"), tone: Some(tone_for(c)) },
                Cell::Plain(compact_bytes(mem)),
                Cell::Plain(pid.to_string()),
            ]
        })
        .collect();
    ViewNode::Table { columns: vec!["process".into(), "cpu".into(), "mem".into(), "pid".into()], rows, actions: None }
}

/// Rows taken from each of the cpu and memory rankings.
const PROCESS_ROWS: usize = 60;

fn clock_now() -> String {
    // Local time without a time crate: ask libc.
    unsafe { libc_time() }
}

unsafe fn libc_time() -> String {
    unsafe extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    #[repr(C)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: i64,
        zone: *const u8,
    }
    let mut tm = Tm {
        sec: 0,
        min: 0,
        hour: 0,
        mday: 0,
        mon: 0,
        year: 0,
        wday: 0,
        yday: 0,
        isdst: 0,
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    let t = unsafe { time(std::ptr::null_mut()) };
    unsafe { localtime_r(&t, &mut tm) };
    const D: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!(
        "{:02}:{:02}:{:02}|{} {} {}",
        tm.hour,
        tm.min,
        tm.sec,
        D[(tm.wday as usize) % 7],
        tm.mday,
        M[(tm.mon as usize) % 12]
    )
}

pub fn clock_view(now: &str) -> ViewNode {
    let (time, date) = now.split_once('|').unwrap_or((now, ""));
    ViewNode::Col {
        gap: None,
        children: vec![
            ViewNode::Text { value: time.into(), tone: Some(Tone::Accent), size: Some(tb_plugin::view::Size::Large) },
            ViewNode::Text { value: date.into(), tone: Some(Tone::Dim), size: None },
        ],
    }
}

pub fn git_view(info: Option<&GitInfo>) -> ViewNode {
    let Some(g) = info else {
        return ViewNode::Text { value: "waiting for a terminal…".into(), tone: Some(Tone::Dim), size: None };
    };
    if g.not_a_repo {
        return ViewNode::Col {
            gap: None,
            children: vec![
                ViewNode::Text { value: "not a git repository".into(), tone: Some(Tone::Dim), size: None },
                ViewNode::Text {
                    value: g.cwd.clone(),
                    tone: Some(Tone::Dim),
                    size: Some(tb_plugin::view::Size::Small),
                },
            ],
        };
    }
    let mut head = vec![ViewNode::Stat {
        label: "branch".into(),
        value: g.branch.clone().unwrap_or_default(),
        unit: None,
        tone: Some(Tone::Accent),
    }];
    if g.ahead > 0 {
        head.push(ViewNode::Badge { text: format!("↑{}", g.ahead), tone: Some(Tone::Ok) });
    }
    if g.behind > 0 {
        head.push(ViewNode::Badge { text: format!("↓{}", g.behind), tone: Some(Tone::Warn) });
    }
    let mut children = vec![ViewNode::Row { children: head, gap: None }];
    if g.changes.is_empty() {
        children.push(ViewNode::Text { value: "clean".into(), tone: Some(Tone::Ok), size: None });
    } else {
        let rows = g
            .changes
            .iter()
            .take(30)
            .map(|(s, f)| {
                let tone = match s.as_str() {
                    "M" | "MM" => Tone::Warn,
                    "A" | "AM" => Tone::Ok,
                    "D" => Tone::Err,
                    _ => Tone::Dim,
                };
                vec![Cell::Toned { text: s.clone(), tone: Some(tone) }, Cell::Plain(f.clone())]
            })
            .collect();
        children.push(ViewNode::Table { columns: vec!["".into(), "file".into()], rows, actions: None });
    }
    ViewNode::Col { children, gap: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_samples_and_validates() {
        let mut c = Collector::new();
        for k in ALL {
            c.sample(k);
            std::thread::sleep(Duration::from_millis(150));
            c.sample(k);
            let v = serde_json::to_value(c.view(k)).unwrap();
            let mut problems = vec![];
            tb_plugin::view::validate(&v, "$", &mut problems);
            assert!(problems.is_empty(), "{k:?}: {problems:?}");
            assert!(!c.view(k).text().is_empty() || k == Kind::Git);
        }
        assert!(!c.cores.is_empty());
    }

    #[test]
    fn rings_are_capped() {
        let mut q = VecDeque::new();
        for i in 0..500 {
            push(&mut q, i as f64);
        }
        assert_eq!(q.len(), HISTORY);
        assert_eq!(*q.back().unwrap(), 499.0);
    }

    #[test]
    fn parses_git_status() {
        let mut g = GitInfo::default();
        parse_git("## main...origin/main [ahead 2, behind 1]\n M src/a.rs\n?? new.txt\nA  b.rs\n", &mut g);
        assert_eq!(g.branch.as_deref(), Some("main"));
        assert_eq!((g.ahead, g.behind), (2, 1));
        assert_eq!(
            g.changes,
            vec![("M".into(), "src/a.rs".into()), ("??".into(), "new.txt".into()), ("A".into(), "b.rs".into())]
        );
        let v = git_view(Some(&g));
        assert!(v.text().contains("src/a.rs"));
    }

    #[test]
    fn git_status_on_this_repo() {
        let g = git_status(Path::new(env!("CARGO_MANIFEST_DIR")));
        assert!(!g.not_a_repo);
        assert!(g.branch.is_some());
        assert!(git_status(Path::new("/")).not_a_repo);
    }

    #[test]
    fn clock_text() {
        let c = clock_now();
        assert!(c.contains(':') && c.contains('|'), "{c}");
    }

    #[test]
    fn bytes_format() {
        assert_eq!(bytes(512.0), "512 B");
        assert_eq!(bytes(1536.0), "1.5 KB");
        assert_eq!(compact_bytes(263.4 * 1048576.0), "263M");
        assert_eq!(compact_bytes(1.5 * 1073741824.0), "1.5G");
    }
}
