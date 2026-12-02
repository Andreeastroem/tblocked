//! Where tblocked keeps its own state (the session file, the generated zsh integration).
//! The config file is user-edited and lives in `~/.config/tblocked` on both platforms
//! (tb-config).

use std::path::PathBuf;

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// macOS: `~/Library/Application Support/tblocked`.
#[cfg(target_os = "macos")]
pub fn data_dir() -> Option<PathBuf> {
    Some(home()?.join("Library/Application Support/tblocked"))
}

/// Linux: `$XDG_DATA_HOME/tblocked`, default `~/.local/share/tblocked`.
#[cfg(not(target_os = "macos"))]
pub fn data_dir() -> Option<PathBuf> {
    match std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        Some(x) => Some(PathBuf::from(x).join("tblocked")),
        None => Some(home()?.join(".local/share/tblocked")),
    }
}
