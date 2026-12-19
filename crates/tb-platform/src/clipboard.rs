//! Clipboard. Shells out to `pbpaste` / `pbcopy`, only on ⌘V / ⌘C, so the cost is one
//! short-lived process per paste or copy and nothing while idle. Replace with
//! NSPasteboard via objc2 if that ever shows up in measurements.

use std::io::Write;
use std::process::{Command, Stdio};

pub fn get_text() -> Option<String> {
    let out = Command::new("/usr/bin/pbpaste").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Put a PNG image on the clipboard (FEATURES §20.7). Like text, through a short-lived
/// process: AppleScript on macOS (`pbcopy` carries only text), `wl-copy` or `xclip`
/// elsewhere. Returns false if that failed.
pub fn set_png(png: &[u8]) -> bool {
    let path = std::env::temp_dir().join(format!("tblocked-copy-{}.png", std::process::id()));
    if std::fs::write(&path, png).is_err() {
        return false;
    }
    let ok = if cfg!(target_os = "macos") {
        let script = format!(
            "set the clipboard to (read (POSIX file \"{}\") as «class PNGf»)",
            path.display().to_string().replace('"', "\\\"")
        );
        Command::new("/usr/bin/osascript").args(["-e", &script]).status().is_ok_and(|s| s.success())
    } else {
        let wl = std::fs::File::open(&path)
            .ok()
            .and_then(|f| Command::new("wl-copy").args(["--type", "image/png"]).stdin(f).status().ok());
        wl.is_some_and(|s| s.success())
            || Command::new("xclip")
                .args(["-selection", "clipboard", "-t", "image/png", "-i"])
                .arg(&path)
                .status()
                .is_ok_and(|s| s.success())
    };
    let _ = std::fs::remove_file(&path);
    ok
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
