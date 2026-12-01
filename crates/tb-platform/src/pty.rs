//! Pseudo-terminal: open a PTY pair, spawn a shell on the slave side, resize, write.
//!
//! The master fd is non-blocking; reading happens on the IO thread (`tb-io`), writing
//! from the UI thread (`Pty::write`), with the IO thread as fallback for large writes.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use rustix::fs::{Mode, OFlags};
use rustix::io::FdFlags;
use rustix::process::{Pid, Signal};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::Winsize;

/// Terminal size in cells, plus the cell size in pixels (some programs use it, e.g. for images).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl WinSize {
    fn to_rustix(self) -> Winsize {
        Winsize {
            ws_row: self.rows,
            ws_col: self.cols,
            ws_xpixel: self.cols.saturating_mul(self.cell_w),
            ws_ypixel: self.rows.saturating_mul(self.cell_h),
        }
    }
}

pub struct SpawnOptions<'a> {
    pub program: &'a Path,
    /// Start as a login shell (`argv[0]` prefixed with `-`), the macOS terminal convention.
    pub login: bool,
    pub args: &'a [&'a str],
    pub cwd: Option<&'a Path>,
    pub env: &'a [(&'a str, &'a str)],
    pub size: WinSize,
}

/// The user's login shell: `$SHELL`, else `/bin/zsh`.
pub fn default_shell() -> PathBuf {
    std::env::var_os("SHELL").filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/bin/zsh"))
}

pub struct Pty {
    master: OwnedFd,
    pid: Pid,
    child: Mutex<Child>,
}

impl Pty {
    pub fn spawn(opts: &SpawnOptions<'_>) -> io::Result<Pty> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        rustix::io::fcntl_setfd(&master, FdFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let name = ptsname(&master, Vec::new())?;
        let slave = rustix::fs::open(name.as_c_str(), OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())?;
        rustix::termios::tcsetwinsize(&slave, opts.size.to_rustix())?;

        let mut cmd = Command::new(opts.program);
        if opts.login {
            let base =
                opts.program.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "zsh".into());
            cmd.arg0(format!("-{base}"));
        }
        cmd.args(opts.args);
        if let Some(cwd) = opts.cwd {
            cmd.current_dir(cwd);
        }
        for (k, v) in opts.env {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave));
        // SAFETY: only async-signal-safe syscalls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?;
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        rustix::io::ioctl_fionbio(&master, true)?;
        Ok(Pty { master, pid: Pid::from_child(&child), child: Mutex::new(child) })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.master.as_fd()
    }

    pub fn pid(&self) -> u32 {
        self.pid.as_raw_nonzero().get() as u32
    }

    /// Tell the kernel (and so the shell, via SIGWINCH) about a new size.
    pub fn resize(&self, size: WinSize) -> io::Result<()> {
        Ok(rustix::termios::tcsetwinsize(&self.master, size.to_rustix())?)
    }

    /// Non-blocking write. Returns how many bytes were written (may be fewer than asked,
    /// or `WouldBlock`); the caller queues the rest on the IO thread.
    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        Ok(rustix::io::write(&self.master, bytes)?)
    }

    /// The program in the foreground reads keys itself: it turned off line editing
    /// (raw or cbreak mode: claude, fzf, REPLs, ssh) or echo (a password prompt). The
    /// master side reports the slave's settings. One `tcgetattr`, no allocation.
    pub fn wants_keys(&self) -> bool {
        use rustix::termios::LocalModes;
        rustix::termios::tcgetattr(&self.master)
            .is_ok_and(|t| !t.local_modes.contains(LocalModes::ICANON) || !t.local_modes.contains(LocalModes::ECHO))
    }

    /// Non-blocking read into `buf`.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(rustix::io::read(&self.master, buf)?)
    }

    /// `Some(exit code)` once the shell has exited (reaps it).
    pub fn try_wait(&self) -> Option<i32> {
        let mut child = self.child.lock().unwrap();
        match child.try_wait() {
            Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
            _ => None,
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // Like closing a terminal window: hang up the shell's whole process group.
        let _ = rustix::process::kill_process_group(self.pid, Signal::HUP);
        let _ = self.child.lock().map(|mut c| c.try_wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawns_and_reads_output() {
        let size = WinSize { cols: 40, rows: 10, cell_w: 8, cell_h: 16 };
        let pty = Pty::spawn(&SpawnOptions {
            program: Path::new("/bin/sh"),
            login: false,
            args: &["-c", "printf 'cols=%s' \"$(tput cols)\""],
            cwd: None,
            env: &[("TERM", "xterm-256color")],
            size,
        })
        .unwrap();
        let mut out = Vec::new();
        let mut buf = [0u8; 256];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match pty.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if pty.try_wait().is_some() && !out.is_empty() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break, // EIO once the child has exited
            }
        }
        assert_eq!(String::from_utf8_lossy(&out), "cols=40");
    }
}
