//! Clipboard. Shells out to `pbpaste` / `pbcopy`, only on ⌘V / ⌘C, so the cost is one
//! short-lived process per paste or copy and nothing while idle. Replace with
//! NSPasteboard via objc2 if that ever shows up in measurements.

use std::io::Write;
use std::process::{Command, Stdio};

pub fn get_text() -> Option<String> {
    let out = Command::new("/usr/bin/pbpaste").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn set_text(text: &str) {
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
