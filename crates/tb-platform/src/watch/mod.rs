//! Watching files for changes: `FileWatcher` for one file (config hot reload,
//! ARCHITECTURE §12), `TreeWatcher` for the plugins directory (one level of plugin
//! directories and the files in them). Each is one thread blocked in the kernel with no
//! timeout, so an idle watcher costs no wakeups. Both see edits in place and editors that
//! save by renaming a new file over the old one. Dropping a watcher stops and joins its
//! thread.
//!
//! Backends: kqueue on macOS, inotify on Linux. Same API; `changed` runs on the watcher's
//! thread.

#[cfg(target_os = "macos")]
mod kqueue;
#[cfg(target_os = "macos")]
pub use kqueue::{FileWatcher, TreeWatcher};

#[cfg(target_os = "linux")]
mod inotify;
#[cfg(target_os = "linux")]
pub use inotify::{FileWatcher, TreeWatcher};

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

    #[test]
    fn tree_watcher_sees_edits_new_plugins_and_new_files() {
        let root = std::env::temp_dir().join(format!("tb-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/main.py"), "1").unwrap();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let _w = TreeWatcher::new(&root, move || {
            n2.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        // editing a file in place
        std::fs::write(root.join("a/main.py"), "2").unwrap();
        assert!(wait_for(&n, 1), "in-place edit");
        // a new plugin directory
        let before = n.load(Ordering::SeqCst);
        std::fs::create_dir_all(root.join("b")).unwrap();
        assert!(wait_for(&n, before + 1), "new plugin dir");
        // a file created in it, then edited (needs the rebuilt watch list)
        std::fs::write(root.join("b/plugin.toml"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let before = n.load(Ordering::SeqCst);
        std::fs::write(root.join("b/plugin.toml"), "yy").unwrap();
        assert!(wait_for(&n, before + 1), "edit of a file created after start");
        let _ = std::fs::remove_dir_all(&root);
    }
}
