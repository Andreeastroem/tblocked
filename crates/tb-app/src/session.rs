//! Session restore (FEATURES §13 Q4, ARCHITECTURE §12): tabs, split trees, sizes and each
//! terminal's cwd, written with the same TOML form as layout templates. Scrollback is not
//! kept; shells start fresh.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tb_layout::Spec;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionFile {
    /// Index of the active tab.
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub tabs: Vec<SessionTab>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionTab {
    /// Index (tree order) of the focused pane.
    #[serde(default)]
    pub focused: usize,
    /// A name the user gave the tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub root: Spec,
}

/// `~/Library/Application Support/tblocked/session.toml`.
pub fn default_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library/Application Support/tblocked/session.toml"))
}

pub fn load(path: &Path) -> Option<SessionFile> {
    let text = std::fs::read_to_string(path).ok()?;
    match toml::from_str::<SessionFile>(&text) {
        Ok(s) if !s.tabs.is_empty() => Some(s),
        Ok(_) => None,
        Err(e) => {
            log::warn!("ignoring {}: {e}", path.display());
            None
        }
    }
}

pub fn save(path: &Path, s: &SessionFile) -> std::io::Result<()> {
    let text = toml::to_string(s).map_err(std::io::Error::other)?;
    let body = format!("# Written by tblocked on quit and after layout changes. Safe to delete.\n{text}");
    tb_config::write_atomic(path, body.as_bytes())
}

/// `~` and `~/…` → home.
pub fn expand(p: &str, home: &Path) -> PathBuf {
    match p.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(p),
    }
}

/// Home → `~` (so session files survive a renamed home).
pub fn contract(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tb_layout::{Dir, LeafSpec};

    #[test]
    fn round_trip() {
        let leaf =
            |cwd: &str| Spec::Leaf(LeafSpec { kind: "terminal".into(), cwd: Some(cwd.into()), ..Default::default() });
        let s = SessionFile {
            active: 1,
            tabs: vec![
                SessionTab { focused: 0, name: None, root: leaf("~") },
                SessionTab {
                    name: Some("work".into()),
                    focused: 1,
                    root: Spec::Split {
                        split: Dir::Row,
                        sizes: vec![70.0, 30.0],
                        panes: vec![leaf("~/a"), leaf("/tmp")],
                    },
                },
            ],
        };
        let dir = std::env::temp_dir().join(format!("tb-session-{}", std::process::id()));
        let path = dir.join("session.toml");
        save(&path, &s).unwrap();
        assert_eq!(load(&path), Some(s));
        std::fs::remove_dir_all(&dir).unwrap();
        let home = Path::new("/Users/me");
        assert_eq!(expand("~/x", home), Path::new("/Users/me/x"));
        assert_eq!(contract(Path::new("/Users/me/x"), home), "~/x");
        assert_eq!(contract(home, home), "~");
    }
}
