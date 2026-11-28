//! Clipboard. Phase 0 shells out to `pbpaste` (only on ⌘V, so the cost is one short-lived
//! process per paste). Replace with NSPasteboard via objc2 when copy/selection lands.

use std::process::Command;

pub fn get_text() -> Option<String> {
    let out = Command::new("/usr/bin/pbpaste").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}
