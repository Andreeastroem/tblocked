//! Open a URL in the user's default app (`/usr/bin/open`): one short-lived process per
//! click, nothing while idle.

use std::process::{Command, Stdio};

pub fn open_url(url: &str) {
    // Only web URLs: `open` would also launch apps and files from other schemes.
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        log::warn!("not opening {url}: only http(s) links are opened");
        return;
    }
    let spawned = Command::new("/usr/bin/open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        // Reap it off the UI thread.
        Ok(mut c) => {
            std::thread::spawn(move || c.wait());
        }
        Err(e) => log::warn!("open {url}: {e}"),
    }
}
