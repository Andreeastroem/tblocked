//! Local tab completion (ARCHITECTURE §8): paths relative to the pane's cwd, and command
//! names (from `$PATH`, plus the aliases, functions and builtins the integration sends).
//! Instant and in-process; argument completion through zsh arrives in Phase 3.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Command names, rebuilt only when `PATH` or the shell's names change.
#[derive(Default)]
pub struct Commands {
    path: String,
    shell_names: Vec<String>,
    names: Option<Vec<String>>,
}

impl Commands {
    pub fn set_path(&mut self, path: &str) {
        if self.path != path {
            self.path = path.to_string();
            self.names = None;
        }
    }

    pub fn set_shell_names(&mut self, names: Vec<String>) {
        self.shell_names = names;
        self.names = None;
    }

    /// Sorted, deduplicated. Scans `$PATH` on first use (a few ms; no stat per file).
    pub fn names(&mut self) -> &[String] {
        if self.names.is_none() {
            let mut set: BTreeSet<String> = self.shell_names.iter().cloned().collect();
            for dir in self.path.split(':').filter(|d| !d.is_empty()) {
                let Ok(rd) = std::fs::read_dir(dir) else { continue };
                for e in rd.flatten() {
                    if e.file_type().is_ok_and(|t| !t.is_dir())
                        && let Some(n) = e.file_name().to_str()
                    {
                        set.insert(n.to_string());
                    }
                }
            }
            self.names = Some(set.into_iter().collect());
        }
        self.names.as_deref().unwrap()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// What replaces the word (already escaped for the shell).
    pub insert: String,
    /// What the menu shows.
    pub label: String,
    pub is_dir: bool,
}

/// The word being completed: byte range in the buffer, and whether it is in command
/// position.
#[derive(Debug, PartialEq, Eq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub command_position: bool,
}

/// Find the word that ends at `caret`.
pub fn word_at(buf: &str, caret: usize) -> Word {
    let before = &buf[..caret];
    let bytes = before.as_bytes();
    let mut start = caret;
    while start > 0 {
        let c = bytes[start - 1];
        let escaped = start >= 2 && bytes[start - 2] == b'\\';
        if (c == b' ' || c == b'\t' || c == b'\n' || b";|&(<>".contains(&c)) && !escaped {
            break;
        }
        start -= 1;
    }
    // Command position: only separators (or nothing) before this word.
    let prev = before[..start].trim_end_matches([' ', '\t']);
    let command_position = prev.is_empty()
        || prev.ends_with(['|', ';', '&', '(', '\n'])
        || prev.ends_with("sudo")
            && prev[..prev.len() - 4].trim_end().is_empty();
    Word { start, end: caret, command_position }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(n) = it.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if " \t\n'\"\\$`!&|;()<>*?[]{}#".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Candidates for the word ending at `caret`, sorted.
pub fn complete(buf: &str, caret: usize, cwd: &Path, commands: &mut Commands) -> (Word, Vec<Candidate>) {
    let word = word_at(buf, caret);
    let raw = &buf[word.start..word.end];
    let text = unescape(raw);
    let mut out = Vec::new();
    if word.command_position && !text.contains('/') && !text.starts_with('~') && !text.starts_with('.') {
        if !text.is_empty() {
            for n in commands.names().iter().filter(|n| n.starts_with(&text)) {
                out.push(Candidate { insert: escape(n), label: n.clone(), is_dir: false });
            }
        }
        // Directories also work in command position (auto_cd), so offer local ones too.
        out.extend(paths(&text, cwd).into_iter().filter(|c| c.is_dir));
        out.sort_by(|a, b| a.label.cmp(&b.label));
        out.dedup_by(|a, b| a.label == b.label);
    } else {
        out = paths(&text, cwd);
    }
    (word, out)
}

fn paths(text: &str, cwd: &Path) -> Vec<Candidate> {
    let (dir_part, prefix) = match text.rfind('/') {
        Some(i) => (&text[..=i], &text[i + 1..]),
        None => ("", text),
    };
    let dir: PathBuf = if let Some(rest) = dir_part.strip_prefix("~/") {
        home().map(|h| h.join(rest)).unwrap_or_default()
    } else if dir_part == "~" || text == "~" {
        return home()
            .map(|_| vec![Candidate { insert: "~/".into(), label: "~/".into(), is_dir: true }])
            .unwrap_or_default();
    } else if dir_part.starts_with('/') {
        PathBuf::from(dir_part)
    } else {
        cwd.join(dir_part)
    };
    let Ok(rd) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut out: Vec<Candidate> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                return None;
            }
            // Follow symlinks for "is it a directory" (one stat, only for matches).
            let is_dir = e.file_type().ok()?.is_dir() || (e.file_type().ok()?.is_symlink() && e.path().is_dir());
            let full = format!("{dir_part}{name}{}", if is_dir { "/" } else { "" });
            let insert = match full.strip_prefix('~') {
                Some(rest) => format!("~{}", escape(rest)),
                None => escape(&full),
            };
            Some(Candidate { insert, label: format!("{name}{}", if is_dir { "/" } else { "" }), is_dir })
        })
        .collect();
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

/// Longest common prefix of the candidates' insert texts.
pub fn common_prefix(c: &[Candidate]) -> &str {
    let Some(first) = c.first() else { return "" };
    let mut end = first.insert.len();
    for x in &c[1..] {
        let common: usize =
            first.insert.chars().zip(x.insert.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        end = end.min(common);
    }
    &first.insert[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_positions() {
        assert_eq!(word_at("gi", 2), Word { start: 0, end: 2, command_position: true });
        assert_eq!(word_at("git sta", 7), Word { start: 4, end: 7, command_position: false });
        assert_eq!(word_at("ls | gr", 7), Word { start: 5, end: 7, command_position: true });
        assert_eq!(word_at("cat my\\ fi", 10), Word { start: 4, end: 10, command_position: false });
        assert!(word_at("sudo vi", 7).command_position);
    }

    #[test]
    fn paths_complete_with_escaping() {
        let dir = std::env::temp_dir().join(format!("tb-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src dir")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("Cargo.lock"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let mut cmds = Commands::default();
        let (_, c) = complete("cat Car", 7, &dir, &mut cmds);
        assert_eq!(c.iter().map(|c| c.insert.as_str()).collect::<Vec<_>>(), ["Cargo.lock", "Cargo.toml"]);
        assert_eq!(common_prefix(&c), "Cargo.");
        let (_, c) = complete("cd s", 4, &dir, &mut cmds);
        assert_eq!(c[0].insert, "src\\ dir/");
        assert!(c[0].is_dir);
        let (_, c) = complete("ls ", 3, &dir, &mut cmds);
        assert_eq!(c.len(), 3, "hidden files only with a dot prefix");
        let (_, c) = complete("ls .h", 5, &dir, &mut cmds);
        assert_eq!(c.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn commands_from_path_and_shell() {
        let mut cmds = Commands::default();
        cmds.set_path("/bin");
        cmds.set_shell_names(vec!["gst".into()]);
        let (_, c) = complete("ech", 3, Path::new("/"), &mut cmds);
        assert!(c.iter().any(|c| c.insert == "echo"));
        let (_, c) = complete("gs", 2, Path::new("/"), &mut cmds);
        assert!(c.iter().any(|c| c.insert == "gst"));
    }
}
