//! The files widget's directory listing (FEATURES §21, issue #16): one `read_dir` when the
//! pane opens, navigates, is refreshed or regains focus, never on a timer. Directories come
//! first, then files, each sorted by name ignoring case; `..` leads when there is a parent.
//! At most [`MAX_ENTRIES`] entries are read, so a huge directory costs a bounded amount.

use std::path::{Path, PathBuf};

use tb_plugin::view::Item;
use tb_plugin::{Tone, ViewNode};

/// Entries read from one directory at most (≈ 100 bytes each, so ≤ ~0.5 MB).
pub const MAX_ENTRIES: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    /// `..`: the parent directory.
    pub up: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub dir: PathBuf,
    /// `..` first (if any), then directories, then files.
    pub entries: Vec<Entry>,
    /// Dotfiles left out (when hidden files are not shown).
    pub hidden: usize,
    /// More than [`MAX_ENTRIES`] entries: the rest were not read.
    pub truncated: bool,
    /// The directory could not be read.
    pub error: Option<String>,
}

impl Listing {
    /// The full path of entry `i` (the parent for `..`).
    pub fn path(&self, i: usize) -> Option<PathBuf> {
        let e = self.entries.get(i)?;
        if e.up { self.dir.parent().map(Path::to_path_buf) } else { Some(self.dir.join(&e.name)) }
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|e| !e.up && e.name == name)
    }
}

/// List `dir`, reading at most `cap` entries.
pub fn read_dir(dir: &Path, show_hidden: bool, cap: usize) -> Listing {
    let mut l = Listing { dir: dir.to_path_buf(), ..Default::default() };
    if dir.parent().is_some() {
        l.entries.push(Entry { name: "..".into(), dir: true, up: true });
    }
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            l.error = Some(e.to_string());
            return l;
        }
    };
    let mut items = Vec::new();
    for (seen, e) in rd.flatten().enumerate() {
        if seen == cap {
            l.truncated = true;
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            l.hidden += 1;
            continue;
        }
        // `file_type` doesn't follow links; a link to a directory still counts as one
        // (one extra stat, only for links).
        let dir = match e.file_type() {
            Ok(t) if t.is_symlink() => std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir()),
            Ok(t) => t.is_dir(),
            Err(_) => false,
        };
        items.push(Entry { name, dir, up: false });
    }
    sort(&mut items);
    l.entries.extend(items);
    l
}

/// Directories first, then by name ignoring case (ties broken by the exact name).
pub fn sort(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(a.name.cmp(&b.name))
    });
}

/// Hit ids of the files view: the app routes them back (`__files:` prefix).
pub fn item_id(generation: u64, i: usize) -> String {
    format!("__files:item:{generation}:{i}")
}

/// The view for a listing. `generation` changes with every new listing, so a double-click
/// can't span two listings (the first click entered a directory, the second lands there).
pub fn view(l: &Listing, generation: u64, show_hidden: bool, short_dir: &str) -> ViewNode {
    let mut children = vec![
        ViewNode::Text { value: short_dir.to_string(), tone: Some(Tone::Accent), size: None },
        ViewNode::Row {
            gap: None,
            children: vec![
                ViewNode::Button { id: "__files:refresh".into(), label: "↻ refresh".into() },
                ViewNode::Button { id: "__files:cwd".into(), label: "› terminal dir".into() },
                ViewNode::Button {
                    id: "__files:hidden".into(),
                    label: if show_hidden { "hide dotfiles".into() } else { "show dotfiles".into() },
                },
            ],
        },
        ViewNode::Divider {},
    ];
    if let Some(e) = &l.error {
        children.push(ViewNode::Text {
            value: format!("cannot read this folder: {e}"),
            tone: Some(Tone::Err),
            size: None,
        });
    }
    let items = l
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| Item {
            id: Some(item_id(generation, i)),
            title: if e.up {
                "↰ ..".into()
            } else if e.dir {
                format!("▸ {}/", e.name)
            } else {
                format!("  {}", e.name)
            },
            subtitle: None,
            badge: None,
        })
        .collect::<Vec<_>>();
    let only_up = l.entries.iter().all(|e| e.up);
    children.push(ViewNode::List { items });
    if only_up && l.error.is_none() {
        children.push(ViewNode::Text { value: "empty".into(), tone: Some(Tone::Dim), size: None });
    }
    if l.truncated {
        children.push(ViewNode::Text {
            value: format!("showing the first {MAX_ENTRIES} entries of a bigger folder"),
            tone: Some(Tone::Warn),
            size: None,
        });
    }
    if l.hidden > 0 {
        let s = if l.hidden == 1 { "" } else { "s" };
        children.push(ViewNode::Text {
            value: format!("{} dotfile{s} hidden (press . to show)", l.hidden),
            tone: Some(Tone::Dim),
            size: None,
        });
    }
    ViewNode::Col { children, gap: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tb-files-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(l: &Listing) -> Vec<&str> {
        l.entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn directories_first_then_files_by_name_ignoring_case() {
        let d = tmp("sort");
        for f in ["b.txt", "A.txt", "c.rs", ".hidden"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        for s in ["zeta", "Alpha", ".git"] {
            std::fs::create_dir(d.join(s)).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.join("zeta"), d.join("link-to-dir")).unwrap();
        let l = read_dir(&d, false, MAX_ENTRIES);
        assert_eq!(names(&l), ["..", "Alpha", "link-to-dir", "zeta", "A.txt", "b.txt", "c.rs"]);
        assert!(l.entries[0].up && l.entries[1].dir && l.entries[2].dir && !l.entries[4].dir);
        assert_eq!(l.hidden, 2);
        assert!(!l.truncated && l.error.is_none());
        assert_eq!(l.path(0).as_deref(), d.parent());
        assert_eq!(l.path(4), Some(d.join("A.txt")));
        assert_eq!(l.index_of("b.txt"), Some(5));

        let all = read_dir(&d, true, MAX_ENTRIES);
        assert_eq!(names(&all)[1..3], [".git", "Alpha"]);
        assert_eq!(all.hidden, 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_root_has_no_parent_entry() {
        let l = read_dir(Path::new("/"), false, 50);
        assert!(l.entries.iter().all(|e| !e.up));
    }

    #[test]
    fn huge_directories_are_capped() {
        let d = tmp("cap");
        for i in 0..30 {
            std::fs::write(d.join(format!("f{i:02}")), "").unwrap();
        }
        let l = read_dir(&d, false, 10);
        assert!(l.truncated);
        assert_eq!(l.entries.len(), 1 + 10);
        let full = read_dir(&d, false, 30);
        assert!(!full.truncated, "exactly at the cap is not truncated");
        assert!(view(&l, 0, false, "~/x").text().contains("showing the first"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn unreadable_directories_say_so() {
        let l = read_dir(Path::new("/definitely/not/here"), false, 10);
        assert!(l.error.is_some());
        assert_eq!(names(&l), [".."]);
        assert!(view(&l, 0, false, "x").text().contains("cannot read"));
    }

    #[test]
    fn the_view_validates_and_has_item_ids() {
        let d = tmp("view");
        std::fs::write(d.join("a"), "").unwrap();
        let l = read_dir(&d, false, MAX_ENTRIES);
        let v = view(&l, 7, false, "~/d");
        let json = serde_json::to_value(&v).unwrap();
        let mut problems = vec![];
        tb_plugin::view::validate(&json, "$", &mut problems);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(json.to_string().contains("__files:item:7:1"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
