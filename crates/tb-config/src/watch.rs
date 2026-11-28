//! Hot reload (ARCHITECTURE §12): calls back when config.toml changes. Debouncing is the
//! caller's job (a timer on the UI thread), so the watcher thread only forwards. The
//! kqueue watcher lives in `tb-platform` (the OS seam).

use std::path::Path;

pub struct Watcher {
    _inner: tb_platform::watch::FileWatcher,
}

impl Watcher {
    /// Watch `file` (which may not exist yet); `changed` runs on the watcher's thread.
    pub fn new(file: &Path, changed: impl Fn() + Send + 'static) -> std::io::Result<Watcher> {
        Ok(Watcher { _inner: tb_platform::watch::FileWatcher::new(file, changed)? })
    }
}
