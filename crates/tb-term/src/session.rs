//! One terminal pane's shell session (ARCHITECTURE §5.2): the OSC splitter feeding the
//! live emulator, the phase machine driven by OSC 133 marks, and the frozen blocks.
//!
//! The IO thread calls [`Session::feed`] under the pane lock; the UI thread reads the
//! blocks and the live screen under the same lock.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use crate::blocks::{Block, BlockKind, FrozenLines, Limits};
use crate::images::state::ImageState;
use crate::images::{ImagePool, SharedPool};
use crate::osc::{Mark, OscSplitter, Piece};
use crate::{Emulator, GridSize};

/// History rows `Term` keeps between drains while blocks are on. Output is fed in
/// [`FEED_CHUNK`] slices and drained after each, so a slice can scroll at most that many
/// newlines into history: nothing is lost, and the live grid stays one screen plus a bit.
const LIVE_HISTORY: usize = 5_000;
const FEED_CHUNK: usize = 4 * 1024;
/// History rows in `Classic` mode (no integration: a plain terminal).
pub const CLASSIC_HISTORY: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Spawned, waiting for the integration's first prompt. The live grid is shown as-is.
    Startup,
    /// `A`: the shell is drawing its (hidden) prompt.
    Prompt,
    /// `B`: the shell's line editor is idle; our editor has the input.
    Input,
    /// `C`: a command runs; its output goes into the live block.
    Output,
    /// No integration: a plain terminal with scrollback in the emulator.
    Classic,
}

pub struct Session {
    pub emu: Emulator,
    splitter: OscSplitter,
    pub phase: Phase,
    /// Oldest first. While a command runs, the last block is `live`.
    pub blocks: VecDeque<Block>,
    pub cwd: Option<PathBuf>,
    /// The integration announced itself (hello or a prompt mark).
    pub integrated: bool,
    /// Private OSC 6973 messages for the host, in order.
    pub messages: Vec<String>,
    /// Something visible changed since the UI last looked.
    pub dirty: bool,
    /// Phase or blocks changed (the UI recomputes modes and layout).
    pub marks_changed: bool,
    /// Prompts seen so far (`A` marks): the host submits at most one command per prompt.
    pub prompts: u64,
    /// Bumped whenever the set of blocks or a finished block's output changes (a block
    /// starts, finishes, is evicted or thinned, ⌘K): search results go stale.
    pub generation: u64,
    pending_command: Option<String>,
    next_id: u64,
    limits: Limits,
    /// Bytes held by finished blocks (the live block is measured directly).
    finished_bytes: usize,
    /// Kitty ids, transfers and live placements (ARCHITECTURE §18).
    pub img: ImageState,
    /// The alternate screen was on after the last feed.
    was_alt: bool,
}

fn text_bytes(f: &FrozenLines) -> usize {
    f.weight()
}

impl Session {
    pub fn new(size: GridSize, palette: std::sync::Arc<crate::Palette>, limits: Limits) -> Session {
        Session::with_pool(size, palette, limits, ImagePool::global().clone())
    }

    pub fn with_pool(
        size: GridSize,
        palette: std::sync::Arc<crate::Palette>,
        limits: Limits,
        pool: SharedPool,
    ) -> Session {
        Session {
            emu: Emulator::new(size, LIVE_HISTORY, palette),
            splitter: OscSplitter::default(),
            phase: Phase::Startup,
            blocks: VecDeque::new(),
            cwd: None,
            integrated: false,
            messages: Vec::new(),
            dirty: true,
            marks_changed: true,
            prompts: 0,
            generation: 0,
            pending_command: None,
            next_id: 1,
            limits,
            finished_bytes: 0,
            img: ImageState::new(pool),
            was_alt: false,
        }
    }

    /// The command text the host just submitted; it names the next block.
    pub fn submitted(&mut self, command: &str) {
        self.pending_command = Some(command.to_string());
    }

    /// No integration: behave like a plain terminal from now on.
    pub fn set_classic(&mut self) {
        if self.phase == Phase::Startup {
            self.phase = Phase::Classic;
            self.emu.set_scrollback(CLASSIC_HISTORY);
            self.marks_changed = true;
            self.dirty = true;
        }
    }

    /// New scrollback limits (config hot reload); applied as output arrives.
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    pub fn live_block(&self) -> Option<&Block> {
        self.blocks.back().filter(|b| b.live)
    }

    /// Whether the live grid is drawn as-is (no blocks): before integration, or without it.
    pub fn shows_raw_grid(&self) -> bool {
        matches!(self.phase, Phase::Startup | Phase::Classic)
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let mut splitter = std::mem::take(&mut self.splitter);
        splitter.image_limit = self.img.pool().lock().unwrap().cap().saturating_mul(2).max(1 << 20);
        splitter.feed(bytes, &mut |p| match p {
            Piece::Bytes(b) => self.bytes(b),
            Piece::Mark(m) => self.mark(m),
            Piece::Kitty(b) => self.image(b, true),
            Piece::Iterm(b) => self.image(b, false),
        });
        self.splitter = splitter;
    }

    /// An image sequence: placed into the live grid as marker cells (§18.2).
    fn image(&mut self, body: &[u8], kitty: bool) {
        if kitty {
            self.img.kitty(&mut self.emu, body);
        } else {
            self.img.iterm(&mut self.emu, body);
        }
        if self.phase == Phase::Output {
            self.drain_live();
        }
        if !matches!(self.phase, Phase::Prompt | Phase::Input) {
            self.dirty = true;
        }
    }

    /// Release the placements of the alternate screen once it is left (§20.8).
    fn check_alt(&mut self) {
        let alt = self.emu.modes().alt_screen;
        if self.was_alt && !alt {
            self.img.release_live(true);
        }
        self.was_alt = alt;
    }

    /// Clear the live grid; images on it go too (block boundaries).
    fn clear_screen(&mut self) {
        self.emu.clear_all();
        self.img.release_live(false);
        self.was_alt = false;
    }

    /// Release the placements of output that is being dropped.
    fn release_block(&self, b: &Block) {
        if !b.out.images().is_empty() {
            self.img.release(b.out.images().iter().map(|r| r.placement));
        }
    }

    fn bytes(&mut self, b: &[u8]) {
        match self.phase {
            Phase::Output => {
                for chunk in b.chunks(FEED_CHUNK) {
                    self.emu.feed(chunk);
                    self.drain_live();
                }
                self.dirty = true;
            }
            // The prompt and the shell's own line editor are hidden (§6.3): keep the VT
            // state right, but nothing visible changes.
            Phase::Prompt | Phase::Input => self.emu.feed(b),
            Phase::Startup | Phase::Classic => {
                self.emu.feed(b);
                self.dirty = true;
            }
        }
        if !self.img.live.is_empty() || self.was_alt {
            self.check_alt();
        } else {
            self.was_alt = self.emu.modes().alt_screen;
        }
    }

    fn mark(&mut self, m: Mark) {
        match m {
            Mark::PromptStart => {
                match self.phase {
                    Phase::Output => self.end_command(None),
                    Phase::Startup | Phase::Classic => self.freeze_startup(),
                    _ => {}
                }
                if !self.integrated || self.phase == Phase::Classic {
                    self.emu.set_scrollback(LIVE_HISTORY);
                }
                self.integrated = true;
                self.clear_screen();
                self.phase = Phase::Prompt;
                self.prompts += 1;
            }
            Mark::InputStart => {
                if self.phase == Phase::Prompt {
                    self.phase = Phase::Input;
                }
            }
            Mark::CommandStart => {
                if self.phase == Phase::Output {
                    self.end_command(None);
                }
                self.clear_screen();
                let command = self.pending_command.take().unwrap_or_default();
                let id = self.next_id;
                self.next_id += 1;
                self.blocks.push_back(Block::new(id, BlockKind::Command, command, self.cwd.clone()));
                self.generation += 1;
                self.phase = Phase::Output;
            }
            Mark::CommandEnd(code) => {
                if self.phase == Phase::Output {
                    self.end_command(code);
                    self.clear_screen();
                    self.phase = Phase::Prompt;
                }
            }
            Mark::Cwd(p) => {
                if self.cwd.as_ref() != Some(&p) {
                    self.cwd = Some(p);
                }
            }
            Mark::Private(s) => {
                if s.starts_with("hello") {
                    self.integrated = true;
                }
                self.messages.push(s);
            }
        }
        self.dirty = true;
        self.marks_changed = true;
    }

    fn drain_live(&mut self) {
        if let Some(b) = self.blocks.back_mut().filter(|b| b.live) {
            if self.emu.history_size() > 0 {
                let out = Arc::make_mut(&mut b.out);
                let before = out.images().len();
                self.emu.drain_history(out);
                if out.images().len() > before {
                    self.img.frozen(out.images()[before..].iter().map(|r| r.placement));
                }
            }
            self.enforce_cap();
        }
    }

    fn end_command(&mut self, code: Option<i32>) {
        let Some(b) = self.blocks.back_mut().filter(|b| b.live) else { return };
        self.generation += 1;
        let out = Arc::make_mut(&mut b.out);
        let before = out.images().len();
        self.emu.drain_history(out);
        if self.emu.modes().alt_screen {
            // The program died in full screen: its screen is not output.
            self.emu.feed(b"\x1b[?1049l");
            self.img.release_live(true);
            self.was_alt = false;
        }
        self.emu.freeze_screen(out);
        if out.images().len() > before {
            self.img.frozen(out.images()[before..].iter().map(|r| r.placement));
        }
        b.finish(code);
        self.finished_bytes += text_bytes(&b.out);
        self.enforce_cap();
    }

    /// Output before the first prompt (e.g. an error from .zshrc) becomes a startup block,
    /// if it has any visible text.
    fn freeze_startup(&mut self) {
        let mut out = FrozenLines::default();
        self.emu.drain_history(&mut out);
        self.emu.freeze_screen(&mut out);
        self.img.frozen(out.images().iter().map(|r| r.placement));
        if (0..out.len()).any(|i| !out.line_text(i).trim().is_empty()) {
            let id = self.next_id;
            self.next_id += 1;
            let mut b = Block::new(id, BlockKind::Startup, String::new(), self.cwd.clone());
            b.out = Arc::new(out);
            self.generation += 1;
            b.finish(None);
            self.finished_bytes += text_bytes(&b.out);
            self.blocks.push_back(b);
        } else {
            self.img.release(out.images().iter().map(|r| r.placement));
        }
    }

    /// ⌘K: drop every finished block.
    pub fn clear_blocks(&mut self) {
        for b in self.blocks.iter().filter(|b| !b.live) {
            self.release_block(b);
        }
        self.blocks.retain(|b| b.live);
        self.finished_bytes = 0;
        self.generation += 1;
        if self.shows_raw_grid() {
            self.clear_screen();
        }
        self.dirty = true;
        self.marks_changed = true;
    }

    /// Scrollback cap (§15.1): evict the oldest finished blocks, then thin a huge block
    /// in the middle (it keeps its head and tail).
    fn enforce_cap(&mut self) {
        let cap = self.limits.pane_bytes;
        let live_bytes = |s: &Self| s.live_block().map_or(0, |b| text_bytes(&b.out));
        if self.finished_bytes + live_bytes(self) <= cap {
            return;
        }
        while self.finished_bytes + live_bytes(self) > cap && self.blocks.len() > 1 && !self.blocks[0].live {
            let b = self.blocks.pop_front().unwrap();
            self.release_block(&b);
            self.finished_bytes -= text_bytes(&b.out).min(self.finished_bytes);
            self.marks_changed = true;
            self.generation += 1;
        }
        if self.finished_bytes + live_bytes(self) > cap
            && let Some(b) = self.blocks.back_mut()
        {
            // Thin to 3/4 of what is left for this block, so cutting is amortized.
            let was = text_bytes(&b.out);
            let others = self.finished_bytes - if b.live { 0 } else { was.min(self.finished_bytes) };
            let target = cap.saturating_sub(others) * 3 / 4;
            let out = Arc::make_mut(&mut b.out);
            let had: Vec<u32> = out.images().iter().map(|r| r.placement).collect();
            out.drop_middle(self.limits.head_lines, self.limits.tail_lines, target);
            if had.len() != out.images().len() {
                let kept: Vec<u32> = out.images().iter().map(|r| r.placement).collect();
                self.img.release(had.into_iter().filter(|p| !kept.contains(p)));
            }
            if !b.live {
                out.shrink();
                self.generation += 1;
                self.finished_bytes = others + text_bytes(&b.out);
            }
        }
    }

    /// Drop the oldest finished block (the cap over all panes). Returns the bytes freed.
    pub fn evict_oldest(&mut self) -> usize {
        if self.blocks.len() < 2 || self.blocks[0].live {
            return 0;
        }
        let b = self.blocks.pop_front().unwrap();
        self.release_block(&b);
        let freed = text_bytes(&b.out);
        self.finished_bytes -= freed.min(self.finished_bytes);
        self.generation += 1;
        self.marks_changed = true;
        self.dirty = true;
        freed
    }

    /// Every placement this session's blocks hold (for the UI and tests).
    pub fn image_refs(&self) -> impl Iterator<Item = (u64, &crate::ImageRef)> {
        self.blocks.iter().flat_map(|b| b.out.images().iter().map(move |r| (b.id, r)))
    }

    pub fn resize(&mut self, size: GridSize) {
        self.emu.resize(size);
        self.dirty = true;
    }

    /// What the cap counts for this pane.
    pub fn frozen_bytes(&self) -> usize {
        self.blocks.iter().map(|b| text_bytes(&b.out)).sum()
    }

    /// Heap bytes held by frozen output (for the measurement counters).
    pub fn frozen_heap_bytes(&self) -> usize {
        self.blocks.iter().map(|b| b.out.bytes()).sum()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for b in &self.blocks {
            self.release_block(b);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::Palette;

    fn session() -> Session {
        Session::new(
            GridSize { cols: 20, rows: 5, cell_w: 8, cell_h: 16 },
            Arc::new(Palette::default()),
            Limits::default(),
        )
    }

    const A: &[u8] = b"\x1b]133;A\x07";
    const B: &[u8] = b"\x1b]133;B\x07";
    const C: &[u8] = b"\x1b]133;C\x07";

    fn d(code: i32) -> Vec<u8> {
        format!("\x1b]133;D;{code}\x07").into_bytes()
    }

    #[test]
    fn a_command_becomes_a_block() {
        let mut s = session();
        s.feed(b"\x1b]6973;hello;1\x07");
        assert!(s.integrated);
        s.feed(&[A, b"% prompt ", B].concat());
        assert_eq!(s.phase, Phase::Input);
        assert!(s.blocks.is_empty());
        s.submitted("echo hi");
        s.feed(&[b"echo hi\r\n".as_slice(), C, b"hi\r\n"].concat());
        assert_eq!(s.phase, Phase::Output);
        assert!(s.live_block().is_some());
        s.feed(&[d(0).as_slice(), A, B].concat());
        assert_eq!(s.blocks.len(), 1);
        let b = &s.blocks[0];
        assert_eq!(b.command, "echo hi");
        assert_eq!(b.exit, Some(0));
        assert!(!b.live);
        assert_eq!(b.out.plain_text(), "hi");
        assert_eq!(s.messages, ["hello;1"]);
    }

    #[test]
    fn long_output_freezes_incrementally_and_exactly() {
        let mut s = session();
        s.feed(&[A, B, C].concat());
        let mut want = Vec::new();
        for i in 0..20_000 {
            want.push(format!("line {i}"));
        }
        let body = want.join("\r\n") + "\r\n";
        // Feed in odd-sized reads, like a PTY would deliver.
        for chunk in body.as_bytes().chunks(7_777) {
            s.feed(chunk);
            assert!(s.emu.history_size() == 0);
        }
        s.feed(&[d(3).as_slice(), A].concat());
        let b = &s.blocks[0];
        assert_eq!(b.exit, Some(3));
        assert!(b.failed());
        assert_eq!(b.out.len(), 20_000);
        assert_eq!(b.out.line_text(0), "line 0");
        assert_eq!(b.out.line_text(19_999), "line 19999");
    }

    #[test]
    fn output_without_trailing_newline_is_kept() {
        let mut s = session();
        s.feed(&[A, B, C, b"no newline", &d(0), b"%  \r", A].concat());
        assert_eq!(s.blocks[0].out.plain_text(), "no newline");
    }

    #[test]
    fn startup_output_becomes_a_block_only_if_visible() {
        let mut s = session();
        s.feed(b"\r\n  \r\n");
        s.feed(A);
        assert!(s.blocks.is_empty());
        let mut s = session();
        s.feed(b".zshrc:3: command not found: foo\r\n");
        s.feed(A);
        assert_eq!(s.blocks.len(), 1);
        assert_eq!(s.blocks[0].kind, BlockKind::Startup);
    }

    #[test]
    fn full_screen_app_leaves_no_output() {
        let mut s = session();
        s.feed(&[A, B, C, b"before\r\n\x1b[?1049h\x1b[Hvim screen"].concat());
        assert!(s.emu.modes().alt_screen);
        s.feed(b"\x1b[?1049l");
        s.feed(&[b"after\r\n".as_slice(), &d(0), A].concat());
        assert_eq!(s.blocks[0].out.plain_text(), "before\nafter");
    }

    #[test]
    fn cap_evicts_old_blocks_and_thins_huge_ones() {
        let mut s = Session::new(
            GridSize { cols: 40, rows: 5, cell_w: 8, cell_h: 16 },
            Arc::new(Palette::default()),
            Limits { pane_bytes: 64 * 1024, head_lines: 10, tail_lines: 100 },
        );
        for n in 0..3 {
            s.feed(&[A, B, C].concat());
            let body: String = (0..5_000).map(|i| format!("block {n} line {i:05}\r\n")).collect();
            s.feed(body.as_bytes());
            s.feed(&[d(0).as_slice(), A].concat());
        }
        assert!(s.frozen_bytes() <= 64 * 1024, "{}", s.frozen_bytes());
        let last = s.blocks.back().unwrap();
        assert_eq!(last.out.line_text(0), "block 2 line 00000");
        assert_eq!(last.out.line_text(last.out.len() - 1), "block 2 line 04999");
        assert!(last.out.dropped().is_some());
    }

    #[test]
    fn evict_oldest_frees_finished_blocks_only() {
        let mut s = session();
        for cmd in ["one", "two"] {
            s.feed(&[A, B, C].concat());
            s.feed(format!("{cmd}\r\n").as_bytes());
            s.feed(&[d(0).as_slice(), A].concat());
        }
        let before = (s.frozen_bytes(), s.generation);
        let freed = s.evict_oldest();
        assert!(freed > 0);
        assert_eq!(s.frozen_bytes(), before.0 - freed);
        assert!(s.generation > before.1);
        assert_eq!(s.blocks.len(), 1);
        // The last block stays (and a running one is never evicted).
        assert_eq!(s.evict_oldest(), 0);
    }

    #[test]
    fn classic_keeps_the_grid() {
        let mut s = session();
        s.set_classic();
        s.feed(b"plain\r\n");
        assert_eq!(s.phase, Phase::Classic);
        assert_eq!(s.emu.row_text(0), "plain");
        assert!(s.blocks.is_empty());
    }
}
