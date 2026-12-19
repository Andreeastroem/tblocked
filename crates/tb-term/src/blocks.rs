//! Blocks and the frozen-line store (ARCHITECTURE §4.2). A block's output is stored as
//! logical (unwrapped) lines: one `String` plus offsets, widths and style runs, about
//! 1.1 bytes per character instead of 24 bytes per grid cell. Lines re-wrap to any width
//! from their stored display width alone.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use unicode_width::UnicodeWidthChar;

use crate::palette::Rgb;

/// A colour as the program set it, resolved through the palette at draw time so frozen
/// output follows theme changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Col {
    #[default]
    Default,
    /// 0..=255 indexed, or alacritty's named slots (256 = foreground, …).
    Index(u16),
    Rgb(Rgb),
}

pub mod attr {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKE: u8 = 8;
    pub const DIM: u8 = 16;
    pub const INVERSE: u8 = 32;
    pub const HIDDEN: u8 = 64;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Style {
    pub fg: Col,
    pub bg: Col,
    pub attr: u8,
}

#[derive(Clone, Copy, Debug)]
struct Run {
    at: u32,
    style: Style,
}

/// Display width of a character in cells (0 for combining marks).
#[inline]
pub fn char_width(c: char) -> u32 {
    if (' '..='~').contains(&c) { 1 } else { c.width().unwrap_or(0) as u32 }
}

/// An image anchor in frozen output (ARCHITECTURE §18.2): placement `placement` starts at
/// cell `col` of logical line `line`; its further rows are the following lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageRef {
    pub line: u32,
    pub col: u32,
    pub placement: u32,
}

/// Lines between row-index checkpoints.
const CHECKPOINT: usize = 1024;

/// Wrapped-row index for one width, extended as lines are added (§4.2): the total row
/// count of the closed lines, and the rows before every [`CHECKPOINT`]-th line, so
/// finding the line at a given row is a binary search plus a short walk.
#[derive(Default, Debug, Clone)]
struct RowIndex {
    cols: u16,
    /// Closed lines counted so far.
    counted: usize,
    rows: u32,
    /// `checkpoints[k]` = rows before line `k * CHECKPOINT`.
    checkpoints: Vec<u32>,
}

/// Output of one block. Finished blocks are shared (`Arc`) with the search worker, so
/// this is `Sync`: the cached row index sits behind a mutex nobody contends.
#[derive(Default, Debug)]
pub struct FrozenLines {
    text: String,
    line_start: Vec<u32>,
    line_width: Vec<u32>,
    runs: Vec<Run>,
    /// The last line is still being appended to (it wrapped into rows not frozen yet).
    open: bool,
    /// Lines removed from the middle by the scrollback cap, and where they were.
    dropped: u64,
    dropped_at: usize,
    /// Cached for the last width asked; rebuilt on a width change or a cut.
    index: Mutex<RowIndex>,
    /// Image anchors, in line order. Empty for nearly every block.
    images: Vec<ImageRef>,
    /// Line ranges `(first, count)` that take no rows: the further rows of freed images
    /// (FEATURES §20.3). Set by the UI from the pool's state; sorted, non-overlapping.
    collapsed: Mutex<Vec<(u32, u32)>>,
}

impl Clone for FrozenLines {
    fn clone(&self) -> Self {
        FrozenLines {
            text: self.text.clone(),
            line_start: self.line_start.clone(),
            line_width: self.line_width.clone(),
            runs: self.runs.clone(),
            open: self.open,
            dropped: self.dropped,
            dropped_at: self.dropped_at,
            index: Mutex::new(self.index.lock().unwrap().clone()),
            images: self.images.clone(),
            collapsed: Mutex::new(self.collapsed.lock().unwrap().clone()),
        }
    }
}

impl FrozenLines {
    /// Bring the row index up to date for `cols` (only lines added since last time are
    /// counted, unless the width changed).
    fn indexed(&self, cols: u16) -> MutexGuard<'_, RowIndex> {
        let mut ix = self.index.lock().unwrap();
        if ix.cols != cols {
            *ix = RowIndex { cols, ..Default::default() };
        }
        let closed = self.len() - self.open as usize;
        while ix.counted < closed {
            if ix.counted.is_multiple_of(CHECKPOINT) {
                let rows = ix.rows;
                ix.checkpoints.push(rows);
            }
            ix.rows += self.line_rows(ix.counted, cols);
            ix.counted += 1;
        }
        ix
    }

    /// The line containing visual row `row` (counted from the block's first output row,
    /// without the dropped-lines marker), and the row that line starts at.
    pub fn line_at_row(&self, cols: u16, row: u32) -> (usize, u32) {
        let ix = self.indexed(cols);
        let k = ix.checkpoints.partition_point(|&r| r <= row).saturating_sub(1);
        let (mut line, mut at) = (k * CHECKPOINT, ix.checkpoints.get(k).copied().unwrap_or(0));
        drop(ix);
        while line + 1 < self.len() {
            let r = self.line_rows(line, cols);
            if at + r > row {
                break;
            }
            at += r;
            line += 1;
        }
        (line, at)
    }

    pub fn len(&self) -> usize {
        self.line_start.len()
    }

    pub fn is_empty(&self) -> bool {
        self.line_start.is_empty()
    }

    /// Heap bytes used (text + indices + runs).
    pub fn bytes(&self) -> usize {
        self.text.capacity() + (self.line_start.capacity() + self.line_width.capacity()) * 4 + self.runs.capacity() * 16
    }

    /// What the scrollback cap counts: text plus line indices plus style runs (by length,
    /// not capacity, so cutting always makes progress).
    pub fn weight(&self) -> usize {
        self.text.len() + self.len() * 8 + self.runs.len() * 16
    }

    /// Lines dropped by the scrollback cap, and the line index before which they were.
    pub fn dropped(&self) -> Option<(u64, usize)> {
        (self.dropped > 0).then_some((self.dropped, self.dropped_at))
    }

    fn start_line(&mut self) {
        self.line_start.push(self.text.len() as u32);
        self.line_width.push(0);
        self.open = true;
    }

    /// Append one cell's character (plus any combining characters) to the open line.
    #[inline]
    pub fn push(&mut self, ch: char, extra: &[char], style: Style) {
        if !self.open {
            self.start_line();
        }
        if self.runs.last().is_none_or(|r| r.style != style) {
            self.runs.push(Run { at: self.text.len() as u32, style });
        }
        self.text.push(ch);
        for &c in extra {
            self.text.push(c);
        }
        *self.line_width.last_mut().unwrap() += char_width(ch);
    }

    /// Append a run of characters that share one style and have no combining marks.
    /// `width` is their total display width.
    #[inline]
    pub fn push_run(&mut self, text: &str, width: u32, style: Style) {
        if text.is_empty() {
            return;
        }
        if !self.open {
            self.start_line();
        }
        if self.runs.last().is_none_or(|r| r.style != style) {
            self.runs.push(Run { at: self.text.len() as u32, style });
        }
        self.text.push_str(text);
        *self.line_width.last_mut().unwrap() += width;
    }

    /// Close the current line (start one first if nothing was pushed: an empty line).
    pub fn end_line(&mut self) {
        if !self.open {
            self.start_line();
        }
        self.open = false;
    }

    /// Close a line that is still open (the block finished mid-line).
    pub fn finish(&mut self) {
        self.open = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn push_str(&mut self, s: &str, style: Style) {
        for line in s.split('\n') {
            for c in line.chars() {
                self.push(c, &[], style);
            }
            self.end_line();
        }
    }

    fn line_range(&self, i: usize) -> (usize, usize) {
        let a = self.line_start[i] as usize;
        let b = self.line_start.get(i + 1).map_or(self.text.len(), |&b| b as usize);
        (a, b)
    }

    pub fn line_text(&self, i: usize) -> &str {
        let (a, b) = self.line_range(i);
        &self.text[a..b]
    }

    pub fn line_width(&self, i: usize) -> u32 {
        self.line_width[i]
    }

    /// Rows line `i` takes when wrapped at `cols` (0 for a collapsed line).
    pub fn line_rows(&self, i: usize, cols: u16) -> u32 {
        if !self.images.is_empty() && self.is_collapsed(i) {
            return 0;
        }
        self.line_width[i].div_ceil(cols.max(1) as u32).max(1)
    }

    fn is_collapsed(&self, i: usize) -> bool {
        let c = self.collapsed.lock().unwrap();
        let k = c.partition_point(|&(first, _)| first as usize <= i);
        k > 0 && {
            let (first, n) = c[k - 1];
            i < (first + n) as usize
        }
    }

    /// Where the next pushed cell goes: (line index, cell offset in that line).
    pub fn write_pos(&self) -> (usize, u32) {
        if self.open { (self.len() - 1, *self.line_width.last().unwrap()) } else { (self.len(), 0) }
    }

    pub fn add_image(&mut self, r: ImageRef) {
        self.images.push(r);
    }

    /// Image anchors in this output.
    pub fn images(&self) -> &[ImageRef] {
        &self.images
    }

    /// Set which lines take no rows (sorted `(first, count)` ranges). Returns whether
    /// anything changed; the row index is rebuilt if so.
    pub fn set_collapsed(&self, ranges: Vec<(u32, u32)>) -> bool {
        let mut c = self.collapsed.lock().unwrap();
        if *c == ranges {
            return false;
        }
        *c = ranges;
        drop(c);
        *self.index.lock().unwrap() = RowIndex::default();
        true
    }

    /// Rows before line `line` (without the dropped-lines marker).
    pub fn rows_before(&self, cols: u16, line: usize) -> u32 {
        let ix = self.indexed(cols);
        let k = (line / CHECKPOINT).min(ix.checkpoints.len().saturating_sub(1));
        let mut at = ix.checkpoints.get(k).copied().unwrap_or(0);
        drop(ix);
        for i in k * CHECKPOINT..line.min(self.len()) {
            at += self.line_rows(i, cols);
        }
        at
    }

    /// Total rows at `cols`, including the "lines dropped" marker row. Cached: only lines
    /// added since the last call are counted.
    pub fn rows(&self, cols: u16) -> u32 {
        let marker = (self.dropped > 0) as u32;
        let open = if self.open { self.line_rows(self.len() - 1, cols) } else { 0 };
        self.indexed(cols).rows + open + marker
    }

    /// Visit the cells of line `i`: (cell offset within the logical line, char, style).
    /// Combining characters are skipped (drawn as their base character).
    pub fn visit_line(&self, i: usize, mut f: impl FnMut(u32, char, Style)) {
        let (a, b) = self.line_range(i);
        let mut r = self.runs.partition_point(|r| r.at as usize <= a).saturating_sub(1);
        let mut cell = 0u32;
        for (off, ch) in self.text[a..b].char_indices() {
            let at = (a + off) as u32;
            while r + 1 < self.runs.len() && self.runs[r + 1].at <= at {
                r += 1;
            }
            let w = char_width(ch);
            if w == 0 {
                continue;
            }
            let style = self.runs.get(r).map(|r| r.style).unwrap_or_default();
            f(cell, ch, style);
            cell += w;
        }
    }

    /// The whole output as plain text, lines joined with '\n'. Image markers are left
    /// out (and the lines that held only a marker).
    pub fn plain_text(&self) -> String {
        let mut s = String::with_capacity(self.text.len() + self.len());
        let mut first = true;
        for i in 0..self.len() {
            let line = self.line_text(i);
            if self.images.is_empty() {
                if !first {
                    s.push('\n');
                }
                s.push_str(line);
            } else {
                let clean: String = line.chars().filter(|&c| !crate::images::is_marker(c)).collect();
                if clean.len() != line.len() && clean.trim().is_empty() {
                    continue;
                }
                if !first {
                    s.push('\n');
                }
                s.push_str(clean.trim_end());
            }
            first = false;
        }
        s
    }

    /// Scrollback cap (ARCHITECTURE §15.1): keep the first `head` lines and drop lines
    /// after them until the text is at most `target` bytes, always keeping `tail` lines.
    /// Returns the number of lines dropped.
    pub fn drop_middle(&mut self, head: usize, tail: usize, target: usize) -> usize {
        let n = self.len();
        if n <= head + tail || self.weight() <= target {
            return 0;
        }
        let first = if self.dropped > 0 { self.dropped_at } else { head };
        let last_allowed = n - tail; // exclusive upper bound of what may go
        if first >= last_allowed {
            return 0;
        }
        let excess = self.weight() - target;
        let base = self.line_start[first] as usize;
        let mut end = first;
        while end < last_allowed && (self.line_start[end] as usize - base) + (end - first) * 8 < excess {
            end += 1;
        }
        let end = end.max(first + 1).min(last_allowed);
        let (a, b) = (base, self.line_start[end] as usize);
        let cut = (b - a) as u32;
        // Style in effect at `b` must survive the cut.
        let keep_style = {
            let r = self.runs.partition_point(|r| r.at as usize <= b).saturating_sub(1);
            self.runs.get(r).map(|r| r.style)
        };
        self.text.drain(a..b);
        self.line_start.drain(first..end);
        self.line_width.drain(first..end);
        for s in &mut self.line_start[first..] {
            *s -= cut;
        }
        let mut runs: Vec<Run> = Vec::with_capacity(self.runs.len());
        for r in self.runs.drain(..) {
            let at = r.at as usize;
            if at < a {
                runs.push(r);
            } else if at >= b {
                runs.push(Run { at: r.at - cut, style: r.style });
            }
        }
        if let Some(style) = keep_style
            && runs.iter().all(|r| r.at as usize != a)
            && runs.last().is_none_or(|r| r.style != style || (r.at as usize) > a)
        {
            let pos = runs.partition_point(|r| (r.at as usize) < a);
            runs.insert(pos, Run { at: a as u32, style });
        }
        self.runs = runs;
        *self.index.get_mut().unwrap() = RowIndex::default();
        let gone = end - first;
        if !self.images.is_empty() {
            // Anchors in the cut go (the caller releases their placements); later ones move up.
            let (f, e) = (first as u32, end as u32);
            self.images.retain(|r| r.line < f || r.line >= e);
            for r in &mut self.images {
                if r.line >= e {
                    r.line -= e - f;
                }
            }
            self.collapsed.get_mut().unwrap().clear();
        }
        self.dropped += gone as u64;
        self.dropped_at = first;
        gone
    }

    pub fn shrink(&mut self) {
        self.text.shrink_to_fit();
        self.line_start.shrink_to_fit();
        self.line_width.shrink_to_fit();
        self.runs.shrink_to_fit();
        self.images.shrink_to_fit();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Command,
    /// Output from shell startup (e.g. an error in .zshrc), before the first prompt.
    Startup,
}

#[derive(Debug)]
pub struct Block {
    pub id: u64,
    pub kind: BlockKind,
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub started_at: SystemTime,
    pub started: Instant,
    pub duration: Option<Duration>,
    pub exit: Option<i32>,
    /// Shared with search jobs; changed through `Arc::make_mut` (copies only while a
    /// search still holds the old version).
    pub out: Arc<FrozenLines>,
    /// Still running: its tail rows come from the live emulator screen.
    pub live: bool,
}

impl Block {
    pub fn new(id: u64, kind: BlockKind, command: String, cwd: Option<PathBuf>) -> Block {
        Block {
            id,
            kind,
            command,
            cwd,
            started_at: SystemTime::now(),
            started: Instant::now(),
            duration: None,
            exit: None,
            out: Arc::default(),
            live: true,
        }
    }

    pub fn failed(&self) -> bool {
        self.exit.is_some_and(|c| c != 0)
    }

    pub fn finish(&mut self, exit: Option<i32>) {
        let out = Arc::make_mut(&mut self.out);
        out.finish();
        out.shrink();
        self.exit = exit;
        self.duration = Some(self.started.elapsed());
        self.live = false;
    }
}

/// Scrollback limits (FEATURES §13 Q5). Hard-coded until config.toml lands in Phase 2.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Frozen bytes per pane.
    pub pane_bytes: usize,
    /// A single huge block keeps this many lines at its start…
    pub head_lines: usize,
    /// …and this many at its end.
    pub tail_lines: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { pane_bytes: 16 << 20, head_lines: 2_000, tail_lines: 10_000 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(f: &FrozenLines) -> Vec<String> {
        (0..f.len()).map(|i| f.line_text(i).to_string()).collect()
    }

    #[test]
    fn push_and_wrap_counts() {
        let mut f = FrozenLines::default();
        f.push_str("hello\n\nwide 世界", Style::default());
        assert_eq!(lines(&f), ["hello", "", "wide 世界"]);
        assert_eq!(f.line_width(2), 9);
        assert_eq!(f.line_rows(0, 3), 2);
        assert_eq!(f.line_rows(1, 3), 1);
        assert_eq!(f.rows(80), 3);
        assert_eq!(f.rows(4), 2 + 1 + 3);
    }

    #[test]
    fn row_index_matches_a_plain_count() {
        let mut f = FrozenLines::default();
        for i in 0..5_000 {
            f.push_str(&"x".repeat(i % 37), Style::default());
        }
        for cols in [10u16, 80] {
            let plain: u32 = (0..f.len()).map(|i| f.line_rows(i, cols)).sum();
            assert_eq!(f.rows(cols), plain);
            let mut at = 0;
            for i in (0..f.len()).step_by(7) {
                let start: u32 = (0..i).map(|j| f.line_rows(j, cols)).sum();
                at = start;
                assert_eq!(f.line_at_row(cols, start), (i, start));
                if f.line_rows(i, cols) > 1 {
                    assert_eq!(f.line_at_row(cols, start + 1), (i, start));
                }
            }
            assert!(at > 0);
        }
        // Appending extends the cached count.
        f.push_str("more", Style::default());
        assert_eq!(f.rows(80), (0..f.len()).map(|i| f.line_rows(i, 80)).sum::<u32>());
    }

    #[test]
    fn styles_follow_runs() {
        let mut f = FrozenLines::default();
        let red = Style { fg: Col::Index(1), ..Default::default() };
        f.push('a', &[], Style::default());
        f.push('b', &[], red);
        f.end_line();
        f.push('c', &[], red);
        f.end_line();
        let mut seen = Vec::new();
        f.visit_line(0, |c, ch, s| seen.push((c, ch, s.fg)));
        f.visit_line(1, |c, ch, s| seen.push((c, ch, s.fg)));
        assert_eq!(seen, [(0, 'a', Col::Default), (1, 'b', Col::Index(1)), (0, 'c', Col::Index(1))]);
    }

    #[test]
    fn drop_middle_keeps_head_tail_and_styles() {
        let mut f = FrozenLines::default();
        let red = Style { fg: Col::Index(1), ..Default::default() };
        for i in 0..100 {
            let style = if i >= 50 { red } else { Style::default() };
            for c in format!("line{i:03}").chars() {
                f.push(c, &[], style);
            }
            f.end_line();
        }
        let gone = f.drop_middle(10, 20, 300);
        assert!(gone > 0);
        let l = lines(&f);
        assert_eq!(l[..10], (0..10).map(|i| format!("line{i:03}")).collect::<Vec<_>>()[..]);
        assert_eq!(l.last().unwrap(), "line099");
        assert!(f.len() >= 30);
        assert_eq!(f.dropped(), Some((gone as u64, 10)));
        let mut fg = None;
        f.visit_line(f.len() - 1, |_, _, s| fg = Some(s.fg));
        assert_eq!(fg, Some(Col::Index(1)));
        // A second call keeps cutting at the same place.
        let more = f.drop_middle(10, 20, 250);
        assert_eq!(f.dropped(), Some(((gone + more) as u64, 10)));
        assert_eq!(f.line_text(9), "line009");
    }
}
