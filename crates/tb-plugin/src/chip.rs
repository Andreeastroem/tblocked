//! Running a chip command (FEATURES §8.4): a short program in a directory, no shell, its
//! first output line is the chip. Shared by the app and `plugin check`.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A chip command that runs longer is killed.
pub const CHIP_TIMEOUT: Duration = Duration::from_secs(2);

/// What a chip command printed: its first non-empty line, at most 40 characters.
pub fn first_line(out: &str) -> Option<String> {
    let l = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(if l.chars().count() > 40 { format!("{}…", l.chars().take(39).collect::<String>()) } else { l.to_string() })
}

/// Run a chip command in `cwd` (no shell; killed after [`CHIP_TIMEOUT`]). `plugin_dir`
/// resolves a program that ships with the plugin.
pub fn run_chip(command: &[String], plugin_dir: &Path, cwd: &Path) -> Option<String> {
    let exe = command.first()?;
    let shipped = plugin_dir.join(exe);
    let exe = if shipped.is_file() { shipped.into_os_string() } else { exe.into() };
    let mut child = Command::new(exe)
        .args(&command[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout).take(4096).read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let out = reader.join().unwrap_or_default();
                return if st.success() { first_line(&out) } else { None };
            }
            Ok(None) if start.elapsed() < CHIP_TIMEOUT => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_non_empty_line_is_the_chip() {
        assert_eq!(first_line("\n  v1.2  \nmore"), Some("v1.2".into()));
        assert_eq!(first_line("   \n"), None);
        assert_eq!(first_line(&"x".repeat(60)).unwrap().chars().count(), 40);
    }

    #[test]
    fn runs_in_the_directory_and_gives_up_on_failure_or_timeout() {
        let dir = std::env::temp_dir();
        assert_eq!(run_chip(&["pwd".into()], &dir, &dir).map(|s| s.is_empty()), Some(false));
        assert_eq!(run_chip(&["false".into()], &dir, &dir), None);
        assert_eq!(run_chip(&["definitely-not-a-program".into()], &dir, &dir), None);
        let t = Instant::now();
        assert_eq!(run_chip(&["sleep".into(), "5".into()], &dir, &dir), None);
        assert!(t.elapsed() < Duration::from_secs(4));
    }
}
