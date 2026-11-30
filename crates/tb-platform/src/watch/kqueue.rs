//! macOS backend: kqueue. One thread blocked in `kevent` with no timeout, so an idle
//! watcher costs no wakeups. (The FSEvents backend of the `notify` crate cost two threads
//! and ~3 wakeups/s.) kqueue sees only fds it holds, so the file and its directory are both
//! opened: editors often save by renaming a new file over the old one, which only the
//! directory sees.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use rustix::event::kqueue::{Event, EventFilter, EventFlags, VnodeEvents, kevent, kqueue};

pub struct FileWatcher {
    /// Dropping it (closing the write end) wakes the thread to stop.
    stop: Option<std::io::PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

fn open_evtonly(p: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_EVTONLY).open(p)
}

/// Apply a change list without waiting for events.
///
/// # Safety
/// Every fd in `changes` must be open.
unsafe fn register(kq: &OwnedFd, changes: &[Event]) -> io::Result<()> {
    let mut none: Vec<Event> = Vec::new();
    // SAFETY: per the caller.
    unsafe { kevent(kq, changes, &mut none, None)? };
    Ok(())
}

fn vnode(fd: &File, flags: VnodeEvents) -> Event {
    Event::new(
        EventFilter::Vnode { vnode: fd.as_raw_fd(), flags },
        EventFlags::ADD | EventFlags::CLEAR,
        std::ptr::null_mut(),
    )
}

impl FileWatcher {
    /// Watch `file` (it may not exist yet; its directory is created). `changed` runs on
    /// the watcher's thread for any change to the file or its directory.
    pub fn new(file: &Path, changed: impl Fn() + Send + 'static) -> io::Result<FileWatcher> {
        let dir_path = file.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        std::fs::create_dir_all(&dir_path)?;
        let kq = kqueue()?;
        let dir = open_evtonly(&dir_path)?;
        let (stop_rx, stop_tx) = std::io::pipe()?;
        let stop = Event::new(EventFilter::Read(stop_rx.as_raw_fd()), EventFlags::ADD, std::ptr::null_mut());
        let file_flags = VnodeEvents::WRITE
            | VnodeEvents::EXTEND
            | VnodeEvents::DELETE
            | VnodeEvents::RENAME
            | VnodeEvents::ATTRIBUTES;
        let watched = open_evtonly(file).ok();
        let mut changes = vec![stop, vnode(&dir, VnodeEvents::WRITE)];
        changes.extend(watched.as_ref().map(|f| vnode(f, file_flags)));
        // SAFETY: the fds in `changes` are open (owned by `dir` and `watched`).
        unsafe { register(&kq, &changes)? };

        let file = file.to_path_buf();
        let thread = std::thread::Builder::new().name("tb-watch".into()).spawn(move || {
            // Keep these fds open while watching.
            let (_dir, _stop_rx) = (dir, stop_rx);
            let mut _watched = watched;
            let mut buf: Vec<Event> = Vec::with_capacity(8);
            loop {
                buf.clear();
                // SAFETY: no change list; the registered fds stay open in this thread.
                if let Err(e) = unsafe { kevent(&kq, &[], rustix::buffer::spare_capacity(&mut buf), None) } {
                    if e == rustix::io::Errno::INTR {
                        continue;
                    }
                    log::warn!("file watcher stopped: {e}");
                    return;
                }
                if buf.iter().any(|ev| matches!(ev.filter(), EventFilter::Read(_))) {
                    return;
                }
                // The file may have been replaced: watch whatever is at the path now.
                // (Closing the old fd removes its registration.)
                _watched = open_evtonly(&file).ok();
                if let Some(f) = &_watched {
                    // SAFETY: `f` is open.
                    let _ = unsafe { register(&kq, &[vnode(f, file_flags)]) };
                }
                changed();
            }
        })?;
        Ok(FileWatcher { stop: Some(stop_tx), thread: Some(thread) })
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        // EOF on the pipe makes it readable: the thread sees it and returns.
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Watches a plugins directory: the root, each plugin's directory and the files in them
/// (one level; editing `main.py` does not touch its directory, so the files are watched
/// too). One thread blocked in `kevent`; after any change the watch list is rebuilt, so new
/// plugins and replaced files are picked up.
pub struct TreeWatcher {
    stop: Option<std::io::PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

const FILE_CAP: usize = 256;

fn tree_files(root: &Path) -> Vec<File> {
    let mut out = Vec::new();
    out.extend(open_evtonly(root).ok());
    let Ok(rd) = std::fs::read_dir(root) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        out.extend(open_evtonly(&p).ok());
        let Ok(inner) = std::fs::read_dir(&p) else { continue };
        for f in inner.flatten() {
            let name = f.file_name();
            let name = name.to_string_lossy();
            if out.len() >= FILE_CAP || name.starts_with('.') || name == "node_modules" || name == "__pycache__" {
                continue;
            }
            if f.path().is_file() {
                out.extend(open_evtonly(&f.path()).ok());
            }
        }
    }
    out
}

impl TreeWatcher {
    pub fn new(root: &Path, changed: impl Fn() + Send + 'static) -> io::Result<TreeWatcher> {
        std::fs::create_dir_all(root)?;
        let kq = kqueue()?;
        let (stop_rx, stop_tx) = std::io::pipe()?;
        let stop = Event::new(EventFilter::Read(stop_rx.as_raw_fd()), EventFlags::ADD, std::ptr::null_mut());
        let flags = VnodeEvents::WRITE | VnodeEvents::EXTEND | VnodeEvents::DELETE | VnodeEvents::RENAME;
        let mut watched = tree_files(root);
        let mut changes = vec![stop];
        changes.extend(watched.iter().map(|f| vnode(f, flags)));
        // SAFETY: the fds in `changes` are open (owned by `watched` and `stop_rx`).
        unsafe { register(&kq, &changes)? };
        let root = root.to_path_buf();
        let thread = std::thread::Builder::new().name("tb-watch-plugins".into()).spawn(move || {
            let _stop_rx = stop_rx;
            let mut buf: Vec<Event> = Vec::with_capacity(16);
            loop {
                buf.clear();
                // SAFETY: no change list; the registered fds stay open in this thread.
                if let Err(e) = unsafe { kevent(&kq, &[], rustix::buffer::spare_capacity(&mut buf), None) } {
                    if e == rustix::io::Errno::INTR {
                        continue;
                    }
                    log::warn!("plugin watcher stopped: {e}");
                    return;
                }
                if buf.iter().any(|ev| matches!(ev.filter(), EventFilter::Read(_))) {
                    return;
                }
                // Rebuild: closing the old fds removes their registrations.
                watched.clear();
                watched.extend(tree_files(&root));
                let ch: Vec<Event> = watched.iter().map(|f| vnode(f, flags)).collect();
                // SAFETY: the fds in `ch` are open (owned by `watched`).
                let _ = unsafe { register(&kq, &ch) };
                changed();
            }
        })?;
        Ok(TreeWatcher { stop: Some(stop_tx), thread: Some(thread) })
    }
}

impl Drop for TreeWatcher {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
