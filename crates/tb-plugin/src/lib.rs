//! Plugin protocol v1, manifest, host and checker (ARCHITECTURE §11, FEATURES §8).
//! Pure: no window and no GPU, so the CLI (`tblocked plugin …`) and the app share
//! exactly one definition of every message.

pub mod check;
pub mod chip;
pub mod cli;
pub mod host;
pub mod manifest;
pub mod protocol;
pub mod scaffold;
pub mod view;

pub use manifest::{Manifest, Restart};
pub use protocol::{HostMsg, PluginMsg, PROTOCOL};
pub use view::{Tone, ViewNode};

/// Directory scanned for plugins: `~/.config/tblocked/plugins`.
pub fn plugins_dir() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("TBLOCKED_PLUGINS_DIR") {
        return d.into();
    }
    let home = std::env::var("HOME").unwrap_or_default();
    std::path::Path::new(&home).join(".config/tblocked/plugins")
}
