//! The IO thread (ARCHITECTURE §10): one kqueue loop (via `polling`) for every PTY and,
//! later, every plugin pipe. No async runtime.
//!
//! A [`Source`] owns an fd. When the fd is readable the IO thread calls
//! [`Source::on_readable`], which reads (and, for a PTY, parses) without blocking.
//! Writes that would block on the UI thread are queued here and flushed when the fd
//! becomes writable.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use polling::{Event, Events, Poller};

/// Identifies a source registered with the IO thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceId(usize);

/// What a source reports after reading.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadStatus {
    /// Keep watching this fd.
    Open,
    /// EOF or error: unregister and drop the source.
    Closed,
}

pub trait Source: Send {
    fn fd(&self) -> BorrowedFd<'_>;
    /// Read what is available, without blocking.
    fn on_readable(&mut self) -> ReadStatus;
    /// Non-blocking write, used to flush queued bytes.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;
    /// Called once, after the source is unregistered.
    fn on_closed(&mut self) {}
}

enum Cmd {
    Add(SourceId, Box<dyn Source>),
    Write(SourceId, Vec<u8>),
    Remove(SourceId),
    Shutdown,
}

struct Shared {
    poller: Poller,
    cmds: Mutex<Vec<Cmd>>,
    next_id: AtomicUsize,
}

/// Handle to the IO thread. Cheap to clone.
#[derive(Clone)]
pub struct Io {
    shared: Arc<Shared>,
}

impl Io {
    pub fn spawn() -> io::Result<(Io, JoinHandle<()>)> {
        let shared =
            Arc::new(Shared { poller: Poller::new()?, cmds: Mutex::new(Vec::new()), next_id: AtomicUsize::new(0) });
        let thread_shared = shared.clone();
        let handle = std::thread::Builder::new().name("tb-io".into()).spawn(move || {
            if let Err(e) = run(&thread_shared) {
                log::error!("io thread stopped: {e}");
            }
        })?;
        Ok((Io { shared }, handle))
    }

    pub fn add(&self, source: Box<dyn Source>) -> SourceId {
        let id = SourceId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        self.send(Cmd::Add(id, source));
        id
    }

    /// Queue bytes to write once the fd is writable (for writes that would block).
    pub fn write(&self, id: SourceId, bytes: Vec<u8>) {
        self.send(Cmd::Write(id, bytes));
    }

    pub fn remove(&self, id: SourceId) {
        self.send(Cmd::Remove(id));
    }

    pub fn shutdown(&self) {
        self.send(Cmd::Shutdown);
    }

    fn send(&self, cmd: Cmd) {
        self.shared.cmds.lock().unwrap().push(cmd);
        let _ = self.shared.poller.notify();
    }
}

struct Entry {
    source: Box<dyn Source>,
    pending: VecDeque<u8>,
}

fn interest(id: SourceId, e: &Entry) -> Event {
    if e.pending.is_empty() { Event::readable(id.0) } else { Event::all(id.0) }
}

fn run(shared: &Shared) -> io::Result<()> {
    let poller = &shared.poller;
    let mut entries: HashMap<usize, Entry> = HashMap::new();
    let mut events = Events::new();
    loop {
        events.clear();
        poller.wait(&mut events, None)?;

        let cmds = std::mem::take(&mut *shared.cmds.lock().unwrap());
        for cmd in cmds {
            match cmd {
                Cmd::Add(id, source) => {
                    let raw = source.fd().as_raw_fd();
                    // SAFETY: the fd stays open while registered: we delete it before
                    // dropping the source.
                    unsafe { poller.add(raw, Event::readable(id.0))? };
                    entries.insert(id.0, Entry { source, pending: VecDeque::new() });
                }
                Cmd::Write(id, bytes) => {
                    if let Some(e) = entries.get_mut(&id.0) {
                        e.pending.extend(bytes);
                        poller.modify(e.source.fd(), interest(id, e))?;
                    }
                }
                Cmd::Remove(id) => {
                    if let Some(mut e) = entries.remove(&id.0) {
                        let _ = poller.delete(e.source.fd());
                        e.source.on_closed();
                    }
                }
                Cmd::Shutdown => return Ok(()),
            }
        }

        for ev in events.iter() {
            let id = SourceId(ev.key);
            let Some(e) = entries.get_mut(&ev.key) else { continue };
            let mut closed = false;
            if ev.writable {
                flush(e);
            }
            if ev.readable && e.source.on_readable() == ReadStatus::Closed {
                closed = true;
            }
            if closed {
                let mut e = entries.remove(&ev.key).unwrap();
                let _ = poller.delete(e.source.fd());
                e.source.on_closed();
            } else {
                // polling is oneshot: re-arm.
                poller.modify(e.source.fd(), interest(id, e))?;
            }
        }
    }
}

fn flush(e: &mut Entry) {
    while !e.pending.is_empty() {
        let (front, _) = e.pending.as_slices();
        match e.source.write(front) {
            Ok(0) => break,
            Ok(n) => {
                e.pending.drain(..n);
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => {
                log::warn!("write failed, dropping {} queued bytes: {err}", e.pending.len());
                e.pending.clear();
            }
        }
    }
}
