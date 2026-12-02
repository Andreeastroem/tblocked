//! The input editor (FEATURES §5, ARCHITECTURE §3): our own text editor pinned to the
//! bottom of a terminal pane, not zsh's line editor. Pure: it takes [`Action`]s (the key
//! mapping lives in tb-app) and knows nothing about drawing.
//!
//! macOS editing (graphemes, word motions, selection), undo/redo, history browsing,
//! fish-style ghost suggestions and local tab completion.

pub mod complete;
pub mod history;

use std::ops::Range;
use std::path::Path;

use unicode_segmentation::GraphemeCursor;
use unicode_width::UnicodeWidthChar;

pub use complete::{Candidate, Commands};
pub use history::History;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    Up,
    Down,
    Start,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Typed or pasted text (newlines kept).
    Insert(String),
    Newline,
    Backspace,
    Delete,
    DeleteWordBack,
    DeleteWordForward,
    DeleteToLineStart,
    DeleteToLineEnd,
    Move {
        motion: Motion,
        select: bool,
    },
    SelectAll,
    Undo,
    Redo,
    /// Ctrl+C at the prompt: drop the input.
    Clear,
    /// ↩: run (or accept the completion menu's choice).
    Submit,
    /// Tab: complete; in the menu, the next item.
    Complete,
    /// ⇧Tab: the previous menu item.
    CompleteBack,
    /// Esc: close the completion menu.
    Escape,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not handled here (e.g. Esc with nothing to close): the caller may act on it.
    Ignored,
    Changed,
    Submit(String),
}

/// What the editor needs from its pane and the app.
pub struct Ctx<'a> {
    pub history: &'a History,
    pub cwd: &'a Path,
    pub commands: &'a mut Commands,
}

#[derive(Clone)]
struct Snap {
    buf: String,
    caret: usize,
}

struct Nav {
    /// Position in history (newest-relative); `None` = not moved yet.
    index: Option<usize>,
    prefix: String,
    saved: String,
}

pub struct Menu {
    pub items: Vec<Candidate>,
    pub selected: Option<usize>,
    /// The buffer range the menu's choice replaces.
    range: Range<usize>,
}

const UNDO_DEPTH: usize = 200;

/// Ask the shell for completions of an argument (ARCHITECTURE §8): the buffer and caret
/// at the time of Tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellRequest {
    pub buffer: String,
    pub caret: usize,
}

/// A Tab whose shell answer is still due: what the buffer was, what local completion
/// made of it, and the word being completed.
struct PendingShell {
    before: (String, usize),
    after: (String, usize),
    word: (usize, usize),
    local: Vec<Candidate>,
}

#[derive(Default)]
pub struct Editor {
    buf: String,
    caret: usize,
    anchor: Option<usize>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    /// The last edit was a typed character: the next one joins its undo step.
    typing: bool,
    nav: Option<Nav>,
    ghost: Option<String>,
    menu: Option<Menu>,
    shell: Option<PendingShell>,
    request: Option<ShellRequest>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.buf
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        let a = self.anchor?;
        (a != self.caret).then(|| a.min(self.caret)..a.max(self.caret))
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.selection().map(|r| &self.buf[r])
    }

    /// The suggested rest of the command, drawn dimmed after the caret.
    pub fn ghost(&self) -> Option<&str> {
        self.ghost.as_deref()
    }

    pub fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    /// Put text in the editor (e.g. an incomplete command handed back by the shell).
    pub fn set_text(&mut self, text: &str) {
        self.snapshot(false);
        self.buf = text.to_string();
        self.caret = self.buf.len();
        self.anchor = None;
        self.ghost = None;
    }

    pub fn handle(&mut self, action: Action, ctx: &mut Ctx<'_>) -> Outcome {
        if self.menu.is_some()
            && let Some(o) = self.menu_action(&action)
        {
            return o;
        }
        let keeps_nav = matches!(action, Action::Move { motion: Motion::Up | Motion::Down, select: false });
        if !keeps_nav {
            self.nav = None;
        }
        let was_typing = std::mem::take(&mut self.typing);
        let out = match action {
            Action::Insert(text) => {
                let single = text.chars().count() == 1 && !text.contains(char::is_whitespace);
                self.snapshot(single && was_typing && self.selection().is_none());
                self.replace_selection(&text);
                self.typing = single;
                Outcome::Changed
            }
            Action::Newline => self.edit(|e| e.replace_selection("\n")),
            Action::Backspace => self.delete_with(|e| e.prev_grapheme(e.caret)),
            Action::Delete => self.delete_with(|e| e.next_grapheme(e.caret)),
            Action::DeleteWordBack => self.delete_with(|e| e.word_left(e.caret)),
            Action::DeleteWordForward => self.delete_with(|e| e.word_right(e.caret)),
            Action::DeleteToLineStart => self.delete_with(|e| {
                let s = e.line_start(e.caret);
                if s == e.caret { e.prev_grapheme(e.caret) } else { s }
            }),
            Action::DeleteToLineEnd => self.delete_with(|e| {
                let s = e.line_end(e.caret);
                if s == e.caret { e.next_grapheme(e.caret) } else { s }
            }),
            Action::Move { motion, select } => self.motion(motion, select, ctx),
            Action::SelectAll => {
                self.anchor = Some(0);
                self.caret = self.buf.len();
                Outcome::Changed
            }
            Action::Undo => self.undo_redo(true),
            Action::Redo => self.undo_redo(false),
            Action::Clear => {
                if self.buf.is_empty() {
                    return Outcome::Ignored;
                }
                self.edit(|e| {
                    e.buf.clear();
                    e.caret = 0;
                    e.anchor = None;
                })
            }
            Action::Submit => {
                if self.buf.trim().is_empty() {
                    return Outcome::Ignored;
                }
                let text = std::mem::take(&mut self.buf);
                *self = Editor::default();
                return Outcome::Submit(text);
            }
            // Tab only completes: history is decoration, taken with → (#18).
            Action::Complete => self.complete(ctx),
            Action::CompleteBack | Action::Escape => Outcome::Ignored,
        };
        if out == Outcome::Changed {
            self.update_ghost(ctx.history);
        }
        out
    }

    fn menu_action(&mut self, action: &Action) -> Option<Outcome> {
        let n = self.menu.as_ref()?.items.len();
        let step = |cur: Option<usize>, fwd: bool| match (cur, fwd) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        let pick = match action {
            Action::Complete | Action::Move { motion: Motion::Down, select: false } => Some(true),
            Action::CompleteBack | Action::Move { motion: Motion::Up, select: false } => Some(false),
            Action::Submit | Action::Escape => {
                let m = self.menu.take().unwrap();
                if let (Action::Submit, Some(i)) = (action, m.selected)
                    && !m.items[i].is_dir
                {
                    self.insert_at_caret(" ");
                }
                return Some(Outcome::Changed);
            }
            _ => {
                self.menu = None;
                None
            }
        }?;
        let m = self.menu.as_mut().unwrap();
        let i = step(m.selected, pick);
        m.selected = Some(i);
        let insert = m.items[i].insert.clone();
        let range = m.range.clone();
        self.buf.replace_range(range.clone(), &insert);
        self.caret = range.start + insert.len();
        self.anchor = None;
        self.menu.as_mut().unwrap().range = range.start..self.caret;
        self.ghost = None;
        Some(Outcome::Changed)
    }

    fn complete(&mut self, ctx: &mut Ctx<'_>) -> Outcome {
        self.shell = None;
        if self.selection().is_some() {
            return Outcome::Ignored;
        }
        let (word, items) = complete::complete(&self.buf, self.caret, ctx.cwd, ctx.commands);
        let before = (self.buf.clone(), self.caret);
        let out = self.apply_candidates(word.start, word.end, items.clone());
        // Arguments: also ask the shell's own completion; its answer merges in later.
        if !word.command_position {
            self.shell = Some(PendingShell {
                before: before.clone(),
                after: (self.buf.clone(), self.caret),
                word: (word.start, word.end),
                local: items,
            });
            self.request = Some(ShellRequest { buffer: before.0, caret: before.1 });
        }
        out
    }

    /// Take the completion request for the shell made by the last Tab, if any.
    pub fn take_shell_request(&mut self) -> Option<ShellRequest> {
        self.request.take()
    }

    /// The shell's candidates for the last Tab. They merge with the local ones if nothing
    /// was typed since; `ignored_prefix` is a part of the word the shell keeps (`--file=`).
    /// Returns true if the editor changed.
    pub fn offer_shell_completions(&mut self, ignored_prefix: &str, candidates: Vec<Candidate>) -> bool {
        let Some(p) = self.shell.take() else { return false };
        if (self.buf.as_str(), self.caret) != (p.after.0.as_str(), p.after.1) {
            return false;
        }
        let mut merged = p.local.clone();
        // zsh lists a folder without its slash: `code` and our `code/` are one candidate.
        let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
        for c in candidates {
            if !merged.iter().any(|m| same(&m.insert, &c.insert)) {
                merged.push(c);
            }
        }
        if merged.len() == p.local.len() {
            return false;
        }
        // Redo the Tab on the original text with every candidate.
        self.buf = p.before.0;
        self.caret = p.before.1;
        self.menu = None;
        let (mut start, end) = p.word;
        if !ignored_prefix.is_empty() && self.buf[start..end].starts_with(ignored_prefix) {
            start += ignored_prefix.len();
        }
        self.apply_candidates(start, end, merged);
        true
    }

    /// Put candidates for `start..end` into the buffer: one is inserted, several insert
    /// their common prefix and open the menu.
    fn apply_candidates(&mut self, start: usize, end: usize, items: Vec<Candidate>) -> Outcome {
        struct W {
            start: usize,
            end: usize,
        }
        let word = W { start, end };
        match items.len() {
            0 => Outcome::Ignored,
            1 => {
                self.snapshot(false);
                let c = &items[0];
                let tail = if c.is_dir { "" } else { " " };
                self.buf.replace_range(word.start..word.end, &format!("{}{tail}", c.insert));
                self.caret = word.start + c.insert.len() + tail.len();
                Outcome::Changed
            }
            _ => {
                self.snapshot(false);
                let lcp = complete::common_prefix(&items).to_string();
                let current = &self.buf[word.start..word.end];
                let insert = if lcp.len() > current.len() { lcp } else { current.to_string() };
                self.buf.replace_range(word.start..word.end, &insert);
                self.caret = word.start + insert.len();
                self.menu = Some(Menu { items, selected: None, range: word.start..self.caret });
                self.ghost = None;
                Outcome::Changed
            }
        }
    }

    fn motion(&mut self, motion: Motion, select: bool, ctx: &mut Ctx<'_>) -> Outcome {
        // → / ⌥→ at the very end accept the ghost suggestion (all of it / one word).
        if !select
            && self.caret == self.buf.len()
            && let Some(g) = self.ghost.clone()
        {
            let take = match motion {
                Motion::Right | Motion::LineEnd | Motion::End => Some(g.len()),
                Motion::WordRight => {
                    let start = g.find(is_word).unwrap_or(g.len());
                    Some(g[start..].find(|c| !is_word(c)).map_or(g.len(), |i| start + i))
                }
                _ => None,
            };
            if let Some(n) = take {
                self.snapshot(false);
                self.insert_at_caret(&g[..n]);
                self.update_ghost(ctx.history);
                return Outcome::Changed;
            }
        }
        if !select && let Some(sel) = self.selection() {
            // Like any text field: ← / → collapse the selection to its edge.
            match motion {
                Motion::Left => {
                    self.caret = sel.start;
                    self.anchor = None;
                    return Outcome::Changed;
                }
                Motion::Right => {
                    self.caret = sel.end;
                    self.anchor = None;
                    return Outcome::Changed;
                }
                _ => {}
            }
        }
        let target = match motion {
            Motion::Left => self.prev_grapheme(self.caret),
            Motion::Right => self.next_grapheme(self.caret),
            Motion::WordLeft => self.word_left(self.caret),
            Motion::WordRight => self.word_right(self.caret),
            Motion::LineStart => self.line_start(self.caret),
            Motion::LineEnd => self.line_end(self.caret),
            Motion::Start => 0,
            Motion::End => self.buf.len(),
            Motion::Up | Motion::Down => {
                let up = motion == Motion::Up;
                let edge =
                    if up { self.line_start(self.caret) == 0 } else { self.line_end(self.caret) == self.buf.len() };
                if edge && !select {
                    return self.browse(up, ctx.history);
                }
                if edge { if up { 0 } else { self.buf.len() } } else { self.vertical(up) }
            }
        };
        if select {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = target;
        self.ghost = None;
        if self.caret == self.buf.len() && !select {
            self.update_ghost(ctx.history);
        }
        Outcome::Changed
    }

    /// ↑ / ↓ on the first / last line: browse history, filtered by what was typed.
    fn browse(&mut self, older: bool, history: &History) -> Outcome {
        let nav = self.nav.get_or_insert_with(|| Nav {
            index: None,
            prefix: if self.buf.contains('\n') { String::new() } else { self.buf.clone() },
            saved: self.buf.clone(),
        });
        let found = if older {
            history.older(nav.index, &nav.prefix, &self.buf).map(|(i, e)| (Some(i), e.to_string()))
        } else {
            match nav.index {
                Some(i) => Some(
                    history
                        .newer(i, &nav.prefix, &self.buf)
                        .map(|(i, e)| (Some(i), e.to_string()))
                        .unwrap_or((None, nav.saved.clone())),
                ),
                None => None,
            }
        };
        let Some((index, text)) = found else { return Outcome::Ignored };
        nav.index = index;
        let done = index.is_none();
        self.buf = text;
        self.caret = self.buf.len();
        self.anchor = None;
        self.ghost = None;
        if done {
            self.nav = None;
        }
        Outcome::Changed
    }

    fn vertical(&self, up: bool) -> usize {
        let start = self.line_start(self.caret);
        let col = self.buf[start..self.caret].chars().count();
        let (ls, le) = if up {
            let prev_end = start - 1;
            (self.line_start(prev_end), prev_end)
        } else {
            let next = self.line_end(self.caret) + 1;
            (next, self.line_end(next))
        };
        self.buf[ls..le].char_indices().nth(col).map_or(le, |(i, _)| ls + i)
    }

    fn update_ghost(&mut self, history: &History) {
        self.ghost = None;
        if self.caret == self.buf.len() && self.anchor.is_none() && self.menu.is_none() {
            self.ghost = history.suggest(&self.buf).map(|e| e[self.buf.len()..].to_string());
        }
    }

    fn snapshot(&mut self, coalesce: bool) {
        if coalesce {
            return;
        }
        self.undo.push(Snap { buf: self.buf.clone(), caret: self.caret });
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn undo_redo(&mut self, undo: bool) -> Outcome {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(s) = from.pop() else { return Outcome::Ignored };
        to.push(Snap { buf: std::mem::replace(&mut self.buf, s.buf), caret: self.caret });
        self.caret = s.caret.min(self.buf.len());
        self.anchor = None;
        self.menu = None;
        Outcome::Changed
    }

    fn edit(&mut self, f: impl FnOnce(&mut Self)) -> Outcome {
        self.snapshot(false);
        f(self);
        Outcome::Changed
    }

    /// Delete the selection, or from the caret to `target(self)`.
    fn delete_with(&mut self, target: impl FnOnce(&Self) -> usize) -> Outcome {
        let range = match self.selection() {
            Some(r) => r,
            None => {
                let t = target(self);
                self.caret.min(t)..self.caret.max(t)
            }
        };
        if range.is_empty() {
            return Outcome::Ignored;
        }
        self.snapshot(false);
        self.buf.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        Outcome::Changed
    }

    fn replace_selection(&mut self, text: &str) {
        if let Some(r) = self.selection() {
            self.buf.replace_range(r.clone(), "");
            self.caret = r.start;
        }
        self.anchor = None;
        self.insert_at_caret(text);
    }

    fn insert_at_caret(&mut self, text: &str) {
        self.buf.insert_str(self.caret, text);
        self.caret += text.len();
    }

    fn prev_grapheme(&self, pos: usize) -> usize {
        GraphemeCursor::new(pos, self.buf.len(), true).prev_boundary(&self.buf, 0).ok().flatten().unwrap_or(0)
    }

    fn next_grapheme(&self, pos: usize) -> usize {
        GraphemeCursor::new(pos, self.buf.len(), true)
            .next_boundary(&self.buf, 0)
            .ok()
            .flatten()
            .unwrap_or(self.buf.len())
    }

    fn word_left(&self, pos: usize) -> usize {
        let mut it = self.buf[..pos].char_indices().rev().peekable();
        let mut at = pos;
        while let Some((i, _)) = it.next_if(|&(_, c)| !is_word(c)) {
            at = i;
        }
        while let Some((i, _)) = it.next_if(|&(_, c)| is_word(c)) {
            at = i;
        }
        at
    }

    fn word_right(&self, pos: usize) -> usize {
        let mut it = self.buf[pos..].char_indices().peekable();
        while it.next_if(|&(_, c)| !is_word(c)).is_some() {}
        while it.next_if(|&(_, c)| is_word(c)).is_some() {}
        it.peek().map_or(self.buf.len(), |&(i, _)| pos + i)
    }

    fn line_start(&self, pos: usize) -> usize {
        self.buf[..pos].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self, pos: usize) -> usize {
        self.buf[pos..].find('\n').map_or(self.buf.len(), |i| pos + i)
    }

    /// Wrap the buffer into visual rows `cols` cells wide: byte ranges per row, and the
    /// caret's (row, column).
    pub fn layout(&self, cols: usize) -> (Vec<Range<usize>>, (usize, usize)) {
        let cols = cols.max(1);
        let mut rows = Vec::new();
        let mut caret = (0, 0);
        let mut start = 0;
        let mut width = 0;
        for (i, c) in self.buf.char_indices() {
            if i == self.caret {
                caret = (rows.len(), width);
            }
            if c == '\n' {
                rows.push(start..i);
                start = i + 1;
                width = 0;
                continue;
            }
            let w = c.width().unwrap_or(0);
            if width + w > cols {
                rows.push(start..i);
                start = i;
                width = 0;
                if i == self.caret {
                    caret = (rows.len(), 0);
                }
            }
            width += w;
        }
        if self.caret >= self.buf.len() {
            caret = (rows.len(), width);
        }
        rows.push(start..self.buf.len());
        (rows, caret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        e: Editor,
        h: History,
        c: Commands,
    }

    impl T {
        fn new(hist: &[&str]) -> T {
            T {
                e: Editor::default(),
                h: History::new(hist.iter().map(|s| s.to_string()).collect()),
                c: Commands::default(),
            }
        }
        fn act(&mut self, a: Action) -> Outcome {
            let mut ctx = Ctx { history: &self.h, cwd: Path::new("/"), commands: &mut self.c };
            self.e.handle(a, &mut ctx)
        }
        fn typ(&mut self, s: &str) {
            for c in s.chars() {
                self.act(Action::Insert(c.to_string()));
            }
        }
        fn mv(&mut self, motion: Motion, select: bool) {
            self.act(Action::Move { motion, select });
        }
        /// The buffer with `|` at the caret and `[`…`]` around the selection.
        fn show(&self) -> String {
            let mut s = self.e.text().to_string();
            match self.e.selection() {
                Some(r) => {
                    s.insert(r.end, ']');
                    s.insert(r.start, '[');
                }
                None => s.insert(self.e.caret(), '|'),
            }
            s
        }
    }

    #[test]
    fn typing_and_deleting() {
        let mut t = T::new(&[]);
        t.typ("git commit -m");
        t.act(Action::DeleteWordBack);
        assert_eq!(t.show(), "git commit -|");
        t.act(Action::DeleteWordBack);
        assert_eq!(t.show(), "git |");
        t.typ("pu");
        t.mv(Motion::WordLeft, false);
        assert_eq!(t.show(), "git |pu");
        t.act(Action::DeleteToLineEnd);
        assert_eq!(t.show(), "git |");
        t.act(Action::DeleteToLineStart);
        assert_eq!(t.show(), "|");
    }

    #[test]
    fn graphemes_move_as_one() {
        let mut t = T::new(&[]);
        t.typ("ae\u{301}👍🏽");
        t.act(Action::Backspace);
        assert_eq!(t.show(), "ae\u{301}|");
        t.mv(Motion::Left, false);
        assert_eq!(t.show(), "a|e\u{301}");
    }

    #[test]
    fn selection_and_replace() {
        let mut t = T::new(&[]);
        t.typ("echo hello");
        t.mv(Motion::WordLeft, true);
        assert_eq!(t.show(), "echo [hello]");
        t.typ("x");
        assert_eq!(t.show(), "echo x|");
        t.act(Action::SelectAll);
        t.mv(Motion::Left, false);
        assert_eq!(t.show(), "|echo x");
    }

    #[test]
    fn undo_groups_typing() {
        let mut t = T::new(&[]);
        t.typ("ls");
        t.typ(" ");
        t.typ("-la");
        t.act(Action::Undo);
        assert_eq!(t.e.text(), "ls ");
        t.act(Action::Undo);
        assert_eq!(t.e.text(), "ls");
        t.act(Action::Redo);
        assert_eq!(t.e.text(), "ls ");
    }

    #[test]
    fn multi_line_and_vertical_moves() {
        let mut t = T::new(&["old"]);
        t.typ("for x in a");
        t.act(Action::Newline);
        t.typ("do");
        t.mv(Motion::Up, false);
        assert_eq!(t.show(), "fo|r x in a\ndo");
        t.mv(Motion::Down, false);
        assert_eq!(t.show(), "for x in a\ndo|");
        // ↓ on the last line with no history position: nothing to do.
        assert_eq!(t.act(Action::Move { motion: Motion::Down, select: false }), Outcome::Ignored);
    }

    #[test]
    fn history_browse_filters_by_prefix() {
        let mut t = T::new(&["git status", "ls", "git push"]);
        t.mv(Motion::Up, false);
        assert_eq!(t.e.text(), "git push");
        t.mv(Motion::Up, false);
        assert_eq!(t.e.text(), "ls");
        t.mv(Motion::Down, false);
        t.mv(Motion::Down, false);
        assert_eq!(t.e.text(), "");
        t.typ("git");
        t.mv(Motion::Up, false);
        t.mv(Motion::Up, false);
        assert_eq!(t.e.text(), "git status");
        t.mv(Motion::Down, false);
        t.mv(Motion::Down, false);
        assert_eq!(t.e.text(), "git", "back to what was typed");
    }

    #[test]
    fn ghost_suggestion() {
        let mut t = T::new(&["cargo test --workspace", "cargo build"]);
        t.typ("cargo t");
        assert_eq!(t.e.ghost(), Some("est --workspace"));
        t.mv(Motion::WordRight, false);
        assert_eq!(t.e.text(), "cargo test");
        // Tab never takes the ghost (#18), not even when completion finds nothing.
        t.act(Action::Complete);
        assert!(!t.e.offer_shell_completions("", vec![]));
        assert_eq!(t.e.text(), "cargo test");
        let mut t = T::new(&["zzqx-tool --flag"]);
        t.typ("zzqx-t");
        assert_eq!(t.act(Action::Complete), Outcome::Ignored);
        assert_eq!(t.e.text(), "zzqx-t");
    }

    #[test]
    fn tab_lists_real_folders_before_history() {
        // Issue #18: `cd ~/code` + Tab offered the last `cd` from history.
        let dir = std::env::temp_dir().join(format!("tb-editor-cd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["code/programs/tblocked", "code/web"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let root = dir.to_str().unwrap();
        let mut t = T::new(&[&format!("cd {root}/code/programs/tblocked")]);
        t.typ(&format!("cd {root}/code"));
        assert_eq!(t.e.ghost(), Some("/programs/tblocked"), "history still decorates");
        let mut ctx = Ctx { history: &t.h, cwd: &dir, commands: &mut t.c };
        t.e.handle(Action::Complete, &mut ctx);
        assert_eq!(t.e.text(), format!("cd {root}/code/"));
        t.e.handle(Action::Complete, &mut ctx);
        let items: Vec<_> = t.e.menu().expect("a menu of the folders").items.iter().map(|c| c.label.clone()).collect();
        assert_eq!(items, ["programs/", "web/"]);
        // A late shell answer with nothing new keeps the menu.
        assert!(!t.e.offer_shell_completions("", vec![]));
        assert!(t.e.menu().is_some());
        // → still takes the ghost.
        let mut t = T::new(&[&format!("cd {root}/code/programs/tblocked")]);
        t.typ(&format!("cd {root}/code"));
        t.mv(Motion::Right, false);
        assert_eq!(t.e.text(), format!("cd {root}/code/programs/tblocked"));
        // Relative, as reported: `cd code` + Tab where `code/` exists. zsh answers `code`
        // (no slash): the same folder, so no menu.
        let mut t = T::new(&["cd code/programs/tblocked"]);
        t.typ("cd code");
        let mut ctx = Ctx { history: &t.h, cwd: &dir, commands: &mut t.c };
        t.e.handle(Action::Complete, &mut ctx);
        assert_eq!(t.e.text(), "cd code/");
        let zsh = Candidate { insert: "code".into(), label: "code".into(), is_dir: true };
        assert!(!t.e.offer_shell_completions("", vec![zsh]));
        assert_eq!(t.e.text(), "cd code/");
        assert!(t.e.menu().is_none());
        // And where there is no `code/`: Tab leaves the line alone.
        let mut t = T::new(&["cd code/programs/tblocked"]);
        t.typ("cd code");
        let elsewhere = dir.join("code/web");
        let mut ctx = Ctx { history: &t.h, cwd: &elsewhere, commands: &mut t.c };
        t.e.handle(Action::Complete, &mut ctx);
        assert!(!t.e.offer_shell_completions("", vec![]));
        assert_eq!(t.e.text(), "cd code");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn submit_and_clear() {
        let mut t = T::new(&[]);
        assert_eq!(t.act(Action::Submit), Outcome::Ignored);
        t.typ("ls");
        assert_eq!(t.act(Action::Submit), Outcome::Submit("ls".into()));
        assert_eq!(t.e.text(), "");
        t.typ("x");
        t.act(Action::Clear);
        assert!(t.e.is_empty());
        assert_eq!(t.act(Action::Clear), Outcome::Ignored);
    }

    #[test]
    fn completion_menu() {
        let dir = std::env::temp_dir().join(format!("tb-editor-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["alpha.txt", "alps.txt"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let mut t = T::new(&[]);
        t.typ("cat a");
        let mut ctx = Ctx { history: &t.h, cwd: &dir, commands: &mut t.c };
        t.e.handle(Action::Complete, &mut ctx);
        assert_eq!(t.e.text(), "cat alp");
        assert_eq!(t.e.menu().unwrap().items.len(), 2);
        t.e.handle(Action::Complete, &mut ctx);
        assert_eq!(t.e.text(), "cat alpha.txt");
        t.e.handle(Action::Complete, &mut ctx);
        assert_eq!(t.e.text(), "cat alps.txt");
        assert_eq!(t.e.handle(Action::Submit, &mut ctx), Outcome::Changed, "↩ picks, doesn't run");
        assert_eq!(t.e.text(), "cat alps.txt ");
        assert!(t.e.menu().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shell_completions_merge_unless_typed_since() {
        let dir = std::env::temp_dir().join(format!("tb-editor-shell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cand = |s: &str| Candidate { insert: s.into(), label: s.into(), is_dir: false };
        let mut t = T::new(&[]);
        t.typ("git checkout ma");
        let mut ctx = Ctx { history: &t.h, cwd: &dir, commands: &mut t.c };
        // No local match for "ma" in an empty dir; the shell is asked.
        t.e.handle(Action::Complete, &mut ctx);
        let req = t.e.take_shell_request().expect("asks the shell");
        assert_eq!((req.buffer.as_str(), req.caret), ("git checkout ma", 15));
        assert!(t.e.offer_shell_completions("", vec![cand("main"), cand("master")]));
        assert_eq!(t.e.text(), "git checkout ma");
        assert_eq!(t.e.menu().unwrap().items.len(), 2);
        // One candidate is inserted with a space; an ignored prefix stays.
        let mut t = T::new(&[]);
        t.typ("tool --file=ab");
        let mut ctx = Ctx { history: &t.h, cwd: &dir, commands: &mut t.c };
        t.e.handle(Action::Complete, &mut ctx);
        t.e.take_shell_request().unwrap();
        assert!(t.e.offer_shell_completions("--file=", vec![cand("abc.txt")]));
        assert_eq!(t.e.text(), "tool --file=abc.txt ");
        // Typing after Tab: a late answer is dropped.
        let mut t = T::new(&[]);
        t.typ("git checkout ma");
        let mut ctx = Ctx { history: &t.h, cwd: &dir, commands: &mut t.c };
        t.e.handle(Action::Complete, &mut ctx);
        t.typ("i");
        assert!(!t.e.offer_shell_completions("", vec![cand("main")]));
        assert_eq!(t.e.text(), "git checkout mai");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn layout_wraps_and_places_caret() {
        let mut t = T::new(&[]);
        t.typ("abcdef\nxy");
        let (rows, caret) = t.e.layout(4);
        let texts: Vec<&str> = rows.iter().map(|r| &t.e.text()[r.clone()]).collect();
        assert_eq!(texts, ["abcd", "ef", "xy"]);
        assert_eq!(caret, (2, 2));
    }
}
