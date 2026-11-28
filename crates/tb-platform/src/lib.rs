//! The OS seam (ARCHITECTURE §3): everything macOS-specific lives here, so the rest of
//! tblocked stays portable: the PTY, the clipboard, local time and file watching.

pub mod clipboard;
pub mod open;
pub mod pty;
pub mod time;
pub mod watch;

pub use pty::{Pty, SpawnOptions, WinSize, default_shell};
