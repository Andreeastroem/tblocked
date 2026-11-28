//! The OS seam (ARCHITECTURE §3): everything macOS-specific lives here, so the rest of
//! tblocked stays portable: the PTY, the clipboard and local time.

pub mod clipboard;
pub mod pty;
pub mod time;

pub use pty::{Pty, SpawnOptions, WinSize, default_shell};
