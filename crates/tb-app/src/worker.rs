//! The worker thread (ARCHITECTURE §10): pane search, search all panes and line filters
//! run here over `Arc<FrozenLines>` snapshots, so the UI never waits on a big scrollback.
//! The thread starts with the first job and exits after 30 s without one. A newer job
//! for the same target cancels the older one (sequence numbers).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tb_layout::PaneId;
use tb_term::FrozenLines;
use tb_term::search::{Matcher, search_block};

use crate::Waker;
use crate::view::{MATCH_LIMIT, Match, Results, filter_lines};

const IDLE_EXIT: Duration = Duration::from_secs(30);
/// Search all panes: lines listed per pane.
pub const ALL_LINES_PER_PANE: usize = 4;

/// One block as a job sees it.
#[derive(Clone)]
pub struct BlockInput {
    pub id: u64,
    /// `None` = not searched (scope).
    pub command: Option<String>,
    pub out: Option<Arc<FrozenLines>>,
}

pub struct PaneInput {
    pub pane: PaneId,
    /// Title and cwd count as matches (FEATURES §4).
    pub meta: String,
    pub blocks: Vec<BlockInput>,
}

pub enum Job {
    Search { pane: PaneId, seq: u64, matcher: Matcher, blocks: Vec<BlockInput> },
    LineFilter { pane: PaneId, block: u64, seq: u64, matcher: Matcher, out: Arc<FrozenLines>, context: usize },
    All { seq: u64, matcher: Matcher, panes: Vec<PaneInput> },
}

/// One matching line in search all panes.
#[derive(Clone, Debug, PartialEq)]
pub struct AllLine {
    pub block: u64,
    pub line: i32,
    pub command: String,
    /// The line's text (the command for line -1), cut to a sensible length.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AllGroup {
    pub pane: PaneId,
    pub count: usize,
    /// The title or cwd matched.
    pub meta: bool,
    pub lines: Vec<AllLine>,
    /// Matching lines not listed.
    pub more: usize,
}

pub enum Done {
    Search { pane: PaneId, seq: u64, results: Results },
    LineFilter { pane: PaneId, block: u64, seq: u64, shown: Vec<u32>, hits: usize },
    All { seq: u64, groups: Vec<AllGroup> },
}

/// Cancellation: the latest sequence number per target.
#[derive(Default)]
struct Latest {
    map: Mutex<HashMap<(u8, PaneId, u64), u64>>,
}

impl Latest {
    fn set(&self, key: (u8, PaneId, u64), seq: u64) {
        self.map.lock().unwrap().insert(key, seq);
    }
    fn is(&self, key: (u8, PaneId, u64), seq: u64) -> bool {
        self.map.lock().unwrap().get(&key).is_none_or(|&s| s == seq)
    }
}

fn key_of(job: &Job) -> ((u8, PaneId, u64), u64) {
    match job {
        Job::Search { pane, seq, .. } => ((0, *pane, 0), *seq),
        Job::LineFilter { pane, block, seq, .. } => ((1, *pane, *block), *seq),
        Job::All { seq, .. } => ((2, 0, 0), *seq),
    }
}

pub struct Worker {
    tx: Option<Sender<Job>>,
    done_tx: Sender<Done>,
    pub done: Receiver<Done>,
    latest: Arc<Latest>,
    wake: Waker,
    next_seq: AtomicU64,
}

impl Worker {
    pub fn new(wake: Waker) -> Worker {
        let (done_tx, done) = mpsc::channel();
        Worker { tx: None, done_tx, done, latest: Arc::default(), wake, next_seq: AtomicU64::new(1) }
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq.fetch_add(1, Ordering::Relaxed)
    }

    /// Queue a job (cancelling older ones for the same target), starting the thread if
    /// it isn't running.
    pub fn submit(&mut self, job: Job) {
        let (key, seq) = key_of(&job);
        self.latest.set(key, seq);
        let job = match &self.tx {
            Some(tx) => match tx.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        // Not running (never started, or exited when idle): start it.
        let (tx, rx) = mpsc::channel();
        let (done, latest, wake) = (self.done_tx.clone(), self.latest.clone(), self.wake.clone());
        let spawned = std::thread::Builder::new().name("tb-worker".into()).spawn(move || run(rx, done, latest, wake));
        match spawned {
            Ok(_) => {
                let _ = tx.send(job);
                self.tx = Some(tx);
            }
            Err(e) => log::error!("cannot start the worker thread: {e}"),
        }
    }

    /// Forget a target (its pane closed, or its search ended): pending jobs stop early.
    pub fn cancel_pane(&self, pane: PaneId) {
        self.latest.map.lock().unwrap().retain(|(_, p, _), _| *p != pane);
        self.latest.set((0, pane, 0), u64::MAX);
    }
}

fn run(rx: Receiver<Job>, done: Sender<Done>, latest: Arc<Latest>, wake: Waker) {
    loop {
        let job = match rx.recv_timeout(IDLE_EXIT) {
            Ok(j) => j,
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => return,
        };
        // Skip jobs that a newer one already replaced.
        let (key, seq) = key_of(&job);
        if !latest.is(key, seq) {
            continue;
        }
        let cancelled = || !latest.is(key, seq);
        let result = match job {
            Job::Search { pane, seq, matcher, blocks } => {
                search_pane(&matcher, &blocks, &cancelled).map(|results| Done::Search { pane, seq, results })
            }
            Job::LineFilter { pane, block, seq, matcher, out, context } => {
                let (shown, hits) = filter_lines(&out, &matcher, context, &cancelled);
                Some(Done::LineFilter { pane, block, seq, shown, hits })
            }
            Job::All { seq, matcher, panes } => {
                let mut groups = Vec::new();
                for p in &panes {
                    if cancelled() {
                        break;
                    }
                    if let Some(g) = search_all_pane(&matcher, p, &cancelled) {
                        groups.push(g);
                    }
                }
                Some(Done::All { seq, groups })
            }
        };
        if let Some(r) = result
            && !cancelled()
        {
            if done.send(r).is_err() {
                return;
            }
            wake();
        }
    }
}

pub fn search_pane(m: &Matcher, blocks: &[BlockInput], cancelled: &dyn Fn() -> bool) -> Option<Results> {
    let mut r = Results::default();
    let mut hits = Vec::new();
    for b in blocks {
        if cancelled() {
            return None;
        }
        hits.clear();
        let limit = MATCH_LIMIT.saturating_sub(r.matches.len());
        let n = search_block(m, b.command.as_deref(), b.out.as_deref(), limit, &mut hits, cancelled);
        if n > 0 {
            r.total += n;
            r.per_block.insert(b.id, n);
            r.matches.extend(hits.iter().map(|h| Match { block: b.id, line: h.line, start: h.start, end: h.end }));
        }
    }
    r.matches.sort_unstable();
    Some(r)
}

fn clip(s: &str) -> String {
    const MAX: usize = 300;
    match s.char_indices().nth(MAX) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn search_all_pane(m: &Matcher, p: &PaneInput, cancelled: &dyn Fn() -> bool) -> Option<AllGroup> {
    let meta = m.is_match(&p.meta);
    let mut g = AllGroup { pane: p.pane, count: 0, meta, lines: Vec::new(), more: 0 };
    for b in &p.blocks {
        let command = b.command.clone().unwrap_or_default();
        let add = |line: i32, text: &str, n: usize, g: &mut AllGroup| {
            g.count += n;
            if g.lines.len() < ALL_LINES_PER_PANE {
                g.lines.push(AllLine { block: b.id, line, command: clip(&command), text: clip(text) });
            } else {
                g.more += 1;
            }
        };
        let n = m.count(&command);
        if n > 0 {
            add(-1, &command, n, &mut g);
        }
        if let Some(out) = &b.out {
            for i in 0..out.len() {
                if i % 4096 == 0 && cancelled() {
                    return None;
                }
                let t = out.line_text(i);
                let n = m.count(t);
                if n > 0 {
                    add(i as i32, t, n, &mut g);
                }
            }
        }
    }
    (g.count > 0 || g.meta).then_some(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tb_term::Style;
    use tb_term::search::Query;

    fn out(s: &str) -> Arc<FrozenLines> {
        let mut f = FrozenLines::default();
        f.push_str(s, Style::default());
        Arc::new(f)
    }

    #[test]
    fn jobs_run_on_the_worker_and_newer_ones_win() {
        let mut w = Worker::new(Arc::new(|| {}));
        let m = |t: &str| Matcher::new(&Query { text: t.into(), ..Default::default() }).unwrap().unwrap();
        let blocks = vec![
            BlockInput { id: 1, command: Some("make".into()), out: Some(out("error: x\nok")) },
            BlockInput { id: 2, command: Some("echo error".into()), out: Some(out("error")) },
        ];
        w.submit(Job::Search { pane: 7, seq: 1, matcher: m("zzz"), blocks: blocks.clone() });
        w.submit(Job::Search { pane: 7, seq: 2, matcher: m("error"), blocks: blocks.clone() });
        let t = Instant::now();
        let r = loop {
            match w.done.recv_timeout(Duration::from_secs(5)).unwrap() {
                Done::Search { seq: 2, results, .. } => break results,
                Done::Search { .. } => continue,
                _ => panic!(),
            }
        };
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(r.total, 3);
        assert_eq!(r.per_block.get(&2), Some(&2));
        assert_eq!(r.matches[0].block, 1);

        w.submit(Job::All {
            seq: 3,
            matcher: m("error"),
            panes: vec![
                PaneInput { pane: 1, meta: "zsh ~/a".into(), blocks: blocks.clone() },
                PaneInput { pane: 2, meta: "zsh ~/error-dir".into(), blocks: vec![] },
            ],
        });
        let Done::All { groups, .. } = w.done.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!() };
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].count, groups[0].lines.len()), (3, 3));
        assert!(groups[1].meta && groups[1].count == 0);
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    use tb_term::Style;
    use tb_term::search::Query;

    /// `cargo test --release -p tb-app timing -- --ignored --nocapture`: search and line
    /// filter over a full pane (16 MB of output).
    #[test]
    #[ignore]
    fn search_a_full_pane() {
        let mut f = FrozenLines::default();
        let mut i = 0u64;
        while f.weight() < 16 << 20 {
            f.push_str(
                &format!("{i:08} the quick brown fox jumps over the lazy dog INFO request handled"),
                Style::default(),
            );
            i += 1;
        }
        let out = Arc::new(f);
        let blocks = vec![BlockInput { id: 1, command: Some("cmd".into()), out: Some(out.clone()) }];
        for (text, regex) in [("lazy", false), ("0012345", false), ("ERROR", false), (r"\d{4}99 the", true)] {
            let m = Matcher::new(&Query { text: text.into(), case: false, regex }).unwrap().unwrap();
            let t = std::time::Instant::now();
            let r = search_pane(&m, &blocks, &|| false).unwrap();
            println!(
                "search {text:>12} ({} lines): {:>6.1} ms, {} matches",
                out.len(),
                t.elapsed().as_secs_f64() * 1e3,
                r.total
            );
        }
        let m = Matcher::new(&Query { text: "99 the".into(), case: false, regex: true }).unwrap().unwrap();
        let t = std::time::Instant::now();
        let (shown, hits) = filter_lines(&out, &m, 2, &|| false);
        println!("line filter: {:.1} ms, {hits} hits, {} shown", t.elapsed().as_secs_f64() * 1e3, shown.len());
    }
}
