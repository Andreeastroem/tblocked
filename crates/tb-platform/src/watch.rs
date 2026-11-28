//! Watching one file for changes (config hot reload, ARCHITECTURE §12) with kqueue:
//! one thread blocked in `kevent` with no timeout, so an idle watcher costs no wakeups.
//! (The FSEvents backend of the `notify` crate cost two threads and ~3 wakeups/s.)
//!
//! Both the file and its directory are watched: editors often save by writing a new file
//! and renaming it over the old one, which only the directory sees.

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn wait_for(n: &AtomicUsize, at_least: usize) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if n.load(Ordering::SeqCst) >= at_least {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn sees_writes_creates_and_atomic_replaces() {
        let dir = std::env::temp_dir().join(format!("tb-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("config.toml");
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let w = FileWatcher::new(&file, move || {
            n2.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        // Created.
        std::fs::write(&file, "a = 1\n").unwrap();
        assert!(wait_for(&n, 1), "create");
        // Written in place.
        let before = n.load(Ordering::SeqCst);
        std::fs::write(&file, "a = 2\n").unwrap();
        assert!(wait_for(&n, before + 1), "write");
        // Replaced by rename (how editors and our own writer save).
        let before = n.load(Ordering::SeqCst);
        std::fs::write(dir.join("tmp"), "a = 3\n").unwrap();
        std::fs::rename(dir.join("tmp"), &file).unwrap();
        assert!(wait_for(&n, before + 1), "rename");
        // And still watched after the replace.
        let before = n.load(Ordering::SeqCst);
        std::fs::write(&file, "a = 4\n").unwrap();
        assert!(wait_for(&n, before + 1), "write after replace");
        drop(w); // joins the thread
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
