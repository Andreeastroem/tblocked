//! Clipboard. Shells out to `pbpaste` / `pbcopy`, only on ⌘V / ⌘C, so the cost is one
//! short-lived process per paste or copy and nothing while idle. Replace with
//! NSPasteboard via objc2 if that ever shows up in measurements.

use std::cell::RefCell;
use std::io::Write;
use std::process::{Command, Stdio};

thread_local! {
    /// Test seam: while `Some`, `set_text` on this thread stores the text here instead of
    /// touching the system clipboard.
    static CAPTURE: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

/// For tests: from now on, copies made on this thread are kept (see [`captured`]) and
/// never reach the system clipboard.
pub fn capture_on_this_thread() {
    CAPTURE.with(|c| *c.borrow_mut() = Some(None));
}

/// For tests: the last text copied on this thread since [`capture_on_this_thread`].
pub fn captured() -> Option<String> {
    CAPTURE.with(|c| c.borrow().clone().flatten())
}

pub fn get_text() -> Option<String> {
    let out = Command::new("/usr/bin/pbpaste").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn set_text(text: &str) {
    let captured = CAPTURE.with(|c| match c.borrow_mut().as_mut() {
        Some(slot) => {
            *slot = Some(text.to_string());
            true
        }
        None => false,
    });
    if captured {
        return;
    }
    let child = Command::new("/usr/bin/pbcopy").stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
    match child {
        Ok(mut c) => {
            if let Some(mut stdin) = c.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = c.wait();
        }
        Err(e) => log::warn!("pbcopy: {e}"),
    }
}
