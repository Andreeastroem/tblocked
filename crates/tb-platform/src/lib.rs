//! The OS seam (ARCHITECTURE §3): everything OS-specific (macOS, Linux) lives here, so the rest of
//! tblocked stays portable: the PTY, the clipboard, local time, file watching and
//! data directories.

pub mod clipboard;
pub mod dirs;
pub mod open;
pub mod pty;
pub mod time;
pub mod watch;

pub use dirs::data_dir;
pub use pty::{Pty, SpawnOptions, WinSize, default_shell};
