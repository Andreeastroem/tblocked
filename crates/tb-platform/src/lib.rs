//! The OS seam (ARCHITECTURE §3): everything macOS-specific lives here, so the rest of
//! tblocked stays portable. Phase 0: the PTY and the clipboard.

pub mod clipboard;
pub mod pty;

pub use pty::{Pty, SpawnOptions, WinSize, default_shell};
