//! Linux backend: inotify. One thread blocked in `poll` on the inotify fd and a stop pipe,
//! no timeout. Unlike kqueue, a watch on a directory also reports writes to the files in it,
//! so only directories are watched: for `FileWatcher` the file's directory, filtered by the
//! file's name; for `TreeWatcher` the root and each plugin directory. One batch of events
//! (everything readable at once) calls `changed` at most once.

use std::ffi::OsStr;
use std::io::{self, PipeReader, PipeWriter};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

/// What counts as a change. `CLOSE_WRITE` rather than `MODIFY`: one event per save instead
/// of one per write chunk, and a new file is reported once it is complete.
const CHANGE: WatchFlags = WatchFlags::CLOSE_WRITE
    .union(WatchFlags::MOVED_TO)
    .union(WatchFlags::MOVED_FROM)
    .union(WatchFlags::CREATE)
    .union(WatchFlags::DELETE);

/// The thread's side: the inotify fd (non-blocking) and the read end of the stop pipe.
struct Waiter {
    fd: OwnedFd,
    stop: PipeReader,
    buf: Vec<MaybeUninit<u8>>,
}

impl Waiter {
    fn new() -> io::Result<(Waiter, PipeWriter)> {
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let (stop, stop_tx) = std::io::pipe()?;
        Ok((Waiter { fd, stop, buf: vec![MaybeUninit::uninit(); 4096] }, stop_tx))
    }

    fn watch(&self, dir: &Path, flags: WatchFlags) -> io::Result<i32> {
        Ok(inotify::add_watch(&self.fd, dir, flags | WatchFlags::ONLYDIR)?)
    }

    /// Block until events arrive; call `on_event(wd, mask, name)` for each one readable now.
    /// Returns false when told to stop (the pipe's write end was dropped) or on an error.
    fn wait(&mut self, mut on_event: impl FnMut(i32, ReadFlags, Option<&OsStr>)) -> bool {
        loop {
            let mut fds = [PollFd::new(&self.fd, PollFlags::IN), PollFd::new(&self.stop, PollFlags::IN)];
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(e) => {
                    log::warn!("file watcher stopped: {e}");
                    return false;
                }
            }
            if !fds[1].revents().is_empty() {
                return false;
            }
            if fds[0].revents().is_empty() {
                continue;
            }
            break;
        }
        let mut reader = inotify::Reader::new(&self.fd, &mut self.buf);
        loop {
            match reader.next() {
                Ok(ev) => {
                    let name = ev.file_name().map(|c| OsStr::from_bytes(c.to_bytes()));
                    on_event(ev.wd(), ev.events(), name);
                }
                Err(Errno::INTR) => continue,
                Err(Errno::AGAIN) => return true,
                Err(e) => {
                    log::warn!("file watcher stopped: {e}");
                    return false;
                }
            }
        }
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(body)
}

fn stop_and_join(stop: &mut Option<PipeWriter>, thread: &mut Option<JoinHandle<()>>) {
    // EOF on the pipe makes it readable: the thread sees it and returns.
    drop(stop.take());
    if let Some(t) = thread.take() {
        let _ = t.join();
    }
}

pub struct FileWatcher {
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl FileWatcher {
    /// Watch `file` (it may not exist yet; its directory is created). `changed` runs on
    /// the watcher's thread for any change to the file.
    pub fn new(file: &Path, changed: impl Fn() + Send + 'static) -> io::Result<FileWatcher> {
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        std::fs::create_dir_all(&dir)?;
        let name = file.file_name().map(OsStr::to_os_string).unwrap_or_default();
        let (mut w, stop) = Waiter::new()?;
        w.watch(&dir, CHANGE | WatchFlags::ATTRIB)?;
        let thread = spawn("tb-watch", move || {
            loop {
                let mut hit = false;
                if !w.wait(|_, _, n| hit |= n == Some(name.as_os_str())) {
                    return;
                }
                if hit {
                    changed();
                }
            }
        })?;
        Ok(FileWatcher { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        stop_and_join(&mut self.stop, &mut self.thread);
    }
}

/// Plugin directories watched at most (inotify's default per-user limit is 8192 watches).
const DIR_CAP: usize = 256;

/// Names whose changes never matter: dotfiles (editor swap files), caches, dependencies.
fn ignored(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b".") || name == "__pycache__" || name == "node_modules"
}

/// (Re)watch every plugin directory under `root`. Re-adding an existing watch just returns
/// its descriptor; watches on removed directories go away by themselves.
fn watch_plugin_dirs(w: &Waiter, root: &Path) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten().filter(|e| !ignored(&e.file_name())).take(DIR_CAP) {
        if e.path().is_dir() {
            let _ = w.watch(&e.path(), CHANGE);
        }
    }
}

pub struct TreeWatcher {
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl TreeWatcher {
    pub fn new(root: &Path, changed: impl Fn() + Send + 'static) -> io::Result<TreeWatcher> {
        std::fs::create_dir_all(root)?;
        let (mut w, stop) = Waiter::new()?;
        let root_wd = w.watch(root, CHANGE)?;
        watch_plugin_dirs(&w, root);
        let root = root.to_path_buf();
        let thread = spawn("tb-watch-plugins", move || {
            loop {
                let (mut hit, mut dirs_changed) = (false, false);
                let ok = w.wait(|wd, mask, n| {
                    if n.is_some_and(|n| !ignored(n)) {
                        hit = true;
                        dirs_changed |= wd == root_wd && mask.contains(ReadFlags::ISDIR);
                    }
                });
                if !ok {
                    return;
                }
                if dirs_changed {
                    watch_plugin_dirs(&w, &root);
                }
                if hit {
                    changed();
                }
            }
        })?;
        Ok(TreeWatcher { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for TreeWatcher {
    fn drop(&mut self) {
        stop_and_join(&mut self.stop, &mut self.thread);
    }
}
