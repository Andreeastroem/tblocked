//! Command history shared by every editor (one per app): the zsh history file plus the
//! commands submitted in this session. Used for ↑/↓ browsing and ghost suggestions.

/// Most entries kept (oldest are dropped).
const MAX_ENTRIES: usize = 20_000;

#[derive(Default)]
pub struct History {
    /// Oldest first, consecutive duplicates removed.
    entries: Vec<String>,
}

impl History {
    pub fn new(mut entries: Vec<String>) -> History {
        entries.dedup();
        if entries.len() > MAX_ENTRIES {
            entries.drain(..entries.len() - MAX_ENTRIES);
        }
        History { entries }
    }

    /// Replace the loaded file contents, keeping commands submitted in this session that
    /// the file doesn't have yet (the file may load after the first commands ran).
    pub fn merge_file(&mut self, file: Vec<String>) {
        let session = std::mem::take(&mut self.entries);
        let mut h = History::new(file);
        for e in session {
            h.push(&e);
        }
        *self = h;
    }

    pub fn push(&mut self, command: &str) {
        let command = command.trim_end();
        if command.trim().is_empty() || self.entries.last().is_some_and(|l| l == command) {
            return;
        }
        // Moving a repeated command to the end keeps suggestions recent.
        if let Some(i) = self.entries.iter().rposition(|e| e == command)
            && self.entries.len() - i < 200
        {
            self.entries.remove(i);
        }
        self.entries.push(command.to_string());
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entry `i`, counted from the newest (0 = newest).
    pub fn newest(&self, i: usize) -> Option<&str> {
        self.entries.len().checked_sub(i + 1).map(|j| self.entries[j].as_str())
    }

    /// The newest entry that starts with `prefix` and is longer: the ghost suggestion.
    pub fn suggest(&self, prefix: &str) -> Option<&str> {
        if prefix.is_empty() {
            return None;
        }
        self.entries.iter().rev().find(|e| e.len() > prefix.len() && e.starts_with(prefix)).map(String::as_str)
    }

    /// From position `from` (newest-relative, exclusive), the next older entry starting
    /// with `prefix` and different from `skip`.
    pub fn older(&self, from: Option<usize>, prefix: &str, skip: &str) -> Option<(usize, &str)> {
        let start = from.map_or(0, |i| i + 1);
        (start..self.entries.len())
            .filter_map(|i| self.newest(i).map(|e| (i, e)))
            .find(|(_, e)| e.starts_with(prefix) && *e != skip)
    }

    /// Towards newer entries from position `from` (exclusive).
    pub fn newer(&self, from: usize, prefix: &str, skip: &str) -> Option<(usize, &str)> {
        (0..from)
            .rev()
            .filter_map(|i| self.newest(i).map(|e| (i, e)))
            .find(|(_, e)| e.starts_with(prefix) && *e != skip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggest_and_browse() {
        let mut h = History::new(vec!["git status".into(), "ls".into(), "git push".into(), "git push".into()]);
        assert_eq!(h.len(), 3);
        assert_eq!(h.suggest("git"), Some("git push"));
        assert_eq!(h.suggest("git push"), None);
        let (i, e) = h.older(None, "git", "").unwrap();
        assert_eq!((i, e), (0, "git push"));
        let (i, e) = h.older(Some(i), "git", e).unwrap();
        assert_eq!((i, e), (2, "git status"));
        assert_eq!(h.newer(i, "git", e), Some((0, "git push")));
        h.push("git status");
        assert_eq!(h.newest(0), Some("git status"));
        assert_eq!(h.len(), 3);
    }
}
