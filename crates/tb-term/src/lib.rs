//! Terminal emulation and blocks (ARCHITECTURE §5). [`Emulator`] is a thin wrapper
//! around `alacritty_terminal::Term` that keeps alacritty types inside this crate, so the
//! emulator could be swapped later. [`Session`] adds the OSC splitter, the shell phase
//! machine and frozen blocks on top: one live emulator per pane plus frozen blocks.

pub mod blocks;
pub mod images;
pub mod osc;
mod palette;
pub mod search;
mod session;

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{self, Color, CursorShape, NamedColor};

pub use blocks::{Block, BlockKind, Col, FrozenLines, ImageRef, Limits, Style, attr};
pub use palette::{Palette, Rgb};
pub use session::{Phase, Session};

use alacritty_terminal::grid::Row;
use alacritty_terminal::term::cell::Cell;

/// Grid size in cells, plus the cell size in pixels (for `TextAreaSizeRequest`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// Events from the emulator that the host acts on.
#[derive(Default)]
struct Pending {
    replies: Vec<u8>,
    title: Option<Option<String>>,
    bell: bool,
}

#[derive(Clone)]
pub struct Listener {
    pending: Arc<Mutex<Pending>>,
    /// Swappable (theme changes recolour everything, including frozen output).
    palette: Arc<Mutex<Arc<Palette>>>,
    size: Arc<Mutex<GridSize>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let mut p = self.pending.lock().unwrap();
        match event {
            // Answers to queries (DA, DSR, OSC 10/11 colours, text area size) go back to the PTY.
            Event::PtyWrite(s) => p.replies.extend_from_slice(s.as_bytes()),
            Event::ColorRequest(index, format) => {
                let c = self.palette.lock().unwrap().get(index);
                let rgb = alacritty_terminal::vte::ansi::Rgb { r: c.r, g: c.g, b: c.b };
                p.replies.extend_from_slice(format(rgb).as_bytes());
            }
            Event::TextAreaSizeRequest(format) => {
                let s = *self.size.lock().unwrap();
                let ws =
                    WindowSize { num_lines: s.rows, num_cols: s.cols, cell_width: s.cell_w, cell_height: s.cell_h };
                p.replies.extend_from_slice(format(ws).as_bytes());
            }
            Event::Title(t) => p.title = Some(Some(t)),
            Event::ResetTitle => p.title = Some(None),
            Event::Bell => p.bell = true,
            _ => {}
        }
    }
}

pub struct Emulator {
    term: Term<Listener>,
    parser: ansi::Processor,
    listener: Listener,
    /// Scratch for freezing rows (reused, so freezing allocates nothing per row).
    scratch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyle {
    Block,
    Beam,
    Underline,
    Hidden,
}

/// One visible cell, already resolved to colours.
#[derive(Clone, Copy, Debug)]
pub struct CellView {
    pub col: u16,
    pub row: u16,
    pub ch: char,
    pub fg: Rgb,
    /// `None` = the default background (draw nothing; the pane glass shows through).
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Occupies two columns.
    pub wide: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct CursorView {
    pub col: u16,
    pub row: u16,
    pub style: CursorStyle,
}

/// Terminal modes the input encoder needs.
#[derive(Clone, Copy, Debug, Default)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub alt_screen: bool,
    /// Any mouse reporting (1000, 1002 or 1003).
    pub mouse: bool,
    /// Report motion while a button is held (1002).
    pub mouse_drag: bool,
    /// Report all motion (1003).
    pub mouse_motion: bool,
    /// SGR encoding (1006).
    pub sgr_mouse: bool,
}

impl Emulator {
    pub fn new(size: GridSize, scrollback: usize, palette: Arc<Palette>) -> Self {
        let listener = Listener {
            pending: Arc::default(),
            palette: Arc::new(Mutex::new(palette)),
            size: Arc::new(Mutex::new(size)),
        };
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let term = Term::new(config, &size, listener.clone());
        Emulator { term, parser: ansi::Processor::new(), listener, scratch: String::new() }
    }

    /// Feed bytes from the PTY.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// Queue bytes to write back to the PTY (our own replies, e.g. kitty graphics).
    pub fn reply(&self, bytes: &[u8]) {
        self.listener.pending.lock().unwrap().replies.extend_from_slice(bytes);
    }

    /// Cursor column on the live screen.
    pub fn cursor_col(&self) -> u16 {
        self.term.grid().cursor.point.column.0 as u16
    }

    /// Put placement `id` into the grid at the cursor: one marker cell per covered row
    /// (ARCHITECTURE §18.2), scrolling as needed. Then the cursor moves past the image
    /// (to the column after it, on its last row) unless `move_cursor` is false.
    pub fn put_markers(&mut self, id: u32, cols: u16, rows: u16, move_cursor: bool) {
        let (r, g, b) = images::id_to_rgb(id);
        let fg = Color::Spec(ansi::Rgb { r, g, b });
        let col0 = self.term.grid().cursor.point.column;
        let last_col = self.term.columns().saturating_sub(1);
        for i in 0..rows {
            {
                let grid = self.term.grid_mut();
                let line = grid.cursor.point.line;
                let cell = &mut grid[line][col0];
                // Keep the cell's background: a page drawn by a full-screen program
                // shows through around a transparent or narrow image.
                let bg = cell.bg;
                *cell = Cell::default();
                cell.bg = bg;
                cell.c = if i == 0 { images::ANCHOR } else { images::FILL };
                cell.fg = fg;
            }
            if i + 1 < rows {
                self.feed(b"\n");
                self.term.grid_mut().cursor.point.column = col0;
            }
        }
        let grid = self.term.grid_mut();
        if move_cursor {
            grid.cursor.point.column = Column((col0.0 + cols as usize).min(last_col));
        } else {
            let up = rows.saturating_sub(1) as i32;
            grid.cursor.point.line = Line((grid.cursor.point.line.0 - up).max(0));
            grid.cursor.point.column = col0;
        }
    }

    /// Blank the marker cells of placement `id` on the screen (it was deleted).
    pub fn erase_markers(&mut self, id: u32) {
        let (r, g, b) = images::id_to_rgb(id);
        let grid = self.term.grid_mut();
        let cols = grid.columns();
        for l in 0..grid.screen_lines() {
            let row = &mut grid[Line(l as i32)];
            for c in 0..cols {
                let cell = &mut row[Column(c)];
                if images::is_marker(cell.c) && cell.fg == Color::Spec(ansi::Rgb { r, g, b }) {
                    let bg = cell.bg;
                    *cell = Cell::default();
                    cell.bg = bg;
                }
            }
        }
    }

    /// Placements whose anchor is on the screen.
    pub fn anchors_on_screen(&self) -> Vec<u32> {
        let mut out = Vec::new();
        self.visit_anchors(|_, _, id| out.push(id));
        out
    }

    /// Visit the anchor cells on the visible screen: (row, col, placement).
    pub fn visit_anchors(&self, mut f: impl FnMut(u16, u16, u32)) {
        let grid = self.term.grid();
        let offset = grid.display_offset() as i32;
        let cols = grid.columns();
        for r in 0..grid.screen_lines() {
            let row = &grid[Line(r as i32 - offset)];
            for c in 0..cols {
                let cell = &row[Column(c)];
                if cell.c == images::ANCHOR
                    && let Color::Spec(rgb) = cell.fg
                {
                    f(r as u16, c as u16, images::rgb_to_id(rgb.r, rgb.g, rgb.b));
                }
            }
        }
    }

    /// Bytes the emulator wants written back to the PTY (query replies).
    pub fn take_replies(&self) -> Vec<u8> {
        std::mem::take(&mut self.listener.pending.lock().unwrap().replies)
    }

    /// `Some(new title)` if the program changed it (`Some(None)` = reset).
    pub fn take_title(&self) -> Option<Option<String>> {
        self.listener.pending.lock().unwrap().title.take()
    }

    pub fn take_bell(&self) -> bool {
        std::mem::take(&mut self.listener.pending.lock().unwrap().bell)
    }

    pub fn resize(&mut self, size: GridSize) {
        *self.listener.size.lock().unwrap() = size;
        self.term.resize(size);
    }

    pub fn size(&self) -> GridSize {
        *self.listener.size.lock().unwrap()
    }

    /// Scroll the view through history by `lines` (positive = up, into history).
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn modes(&self) -> Modes {
        let m = self.term.mode();
        Modes {
            app_cursor: m.contains(TermMode::APP_CURSOR),
            app_keypad: m.contains(TermMode::APP_KEYPAD),
            bracketed_paste: m.contains(TermMode::BRACKETED_PASTE),
            alt_screen: m.contains(TermMode::ALT_SCREEN),
            mouse: m.intersects(TermMode::MOUSE_MODE),
            mouse_drag: m.contains(TermMode::MOUSE_DRAG),
            mouse_motion: m.contains(TermMode::MOUSE_MOTION),
            sgr_mouse: m.contains(TermMode::SGR_MOUSE),
        }
    }

    /// Visit every visible, non-empty cell, plus the cursor.
    pub fn visit_visible(&self, mut f: impl FnMut(CellView)) -> Option<CursorView> {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let colors = content.colors;
        let palette = &*self.palette();
        for indexed in content.display_iter {
            let cell = indexed.cell;
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = resolve(cell.fg, colors, palette);
            let mut bg = match cell.bg {
                Color::Named(NamedColor::Background) => None,
                c => Some(resolve(c, colors, palette)),
            };
            if cell.flags.contains(Flags::DIM) {
                fg = fg.scale(0.66);
            }
            if cell.flags.contains(Flags::INVERSE) {
                let old_bg = bg.unwrap_or_else(|| palette.background());
                bg = Some(fg);
                fg = old_bg;
            }
            let ch = if cell.flags.contains(Flags::HIDDEN) || images::is_marker(cell.c) { ' ' } else { cell.c };
            if ch == ' ' && bg.is_none() && !cell.flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                continue;
            }
            let row = indexed.point.line.0 + offset;
            if row < 0 {
                continue;
            }
            f(CellView {
                col: indexed.point.column.0 as u16,
                row: row as u16,
                ch,
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                strike: cell.flags.contains(Flags::STRIKEOUT),
                wide: cell.flags.contains(Flags::WIDE_CHAR),
            });
        }
        let cur = content.cursor;
        let row = cur.point.line.0 + offset;
        let style = match cur.shape {
            CursorShape::Hidden => CursorStyle::Hidden,
            CursorShape::Beam => CursorStyle::Beam,
            CursorShape::Underline => CursorStyle::Underline,
            _ => CursorStyle::Block,
        };
        (row >= 0 && (row as usize) < self.term.screen_lines()).then_some(CursorView {
            col: cur.point.column.0 as u16,
            row: row as u16,
            style,
        })
    }

    pub fn palette(&self) -> Arc<Palette> {
        self.listener.palette.lock().unwrap().clone()
    }

    pub fn set_palette(&mut self, palette: Arc<Palette>) {
        *self.listener.palette.lock().unwrap() = palette;
    }

    /// Change how many rows of history `Term` keeps.
    pub fn set_scrollback(&mut self, rows: usize) {
        let config = Config { scrolling_history: rows, ..Config::default() };
        self.term.set_options(config);
    }

    /// Clear the screen and history, cursor home. Used at block boundaries.
    ///
    /// Done through the grid rather than `ESC[2J`: alacritty implements 2J by scrolling the
    /// screen into history, and history grows by at least 1000 rows at a time (about 3 MB
    /// at 120 columns) that then stay cached.
    pub fn clear_all(&mut self) {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.feed(b"\x1b[?1049l");
        }
        let grid = self.term.grid_mut();
        grid.reset_region::<Color, _>(..);
        grid.clear_history();
        grid.cursor.point = alacritty_terminal::index::Point::new(Line(0), Column(0));
    }

    /// Rows of the screen in use: up to the last non-blank row or the cursor, whichever is
    /// lower.
    pub fn used_rows(&self) -> usize {
        let grid = self.term.grid();
        let cols = grid.columns();
        let cursor = grid.cursor.point.line.0.max(0) as usize;
        let last = (0..grid.screen_lines()).rev().find(|&r| row_end(&grid[Line(r as i32)], cols) > 0);
        last.map_or(0, |l| l + 1).max(cursor + 1)
    }

    /// Rows of the screen with content, ignoring the cursor.
    pub fn content_rows(&self) -> usize {
        let grid = self.term.grid();
        let cols = grid.columns();
        (0..grid.screen_lines()).rev().find(|&r| row_end(&grid[Line(r as i32)], cols) > 0).map_or(0, |l| l + 1)
    }

    pub fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    /// Move every history row (oldest first) into `out`, then clear the history. Rows that
    /// scrolled off can never change again, so this is the incremental freeze (§5.2 step 3).
    pub fn drain_history(&mut self, out: &mut FrozenLines) {
        let grid = self.term.grid_mut();
        let n = grid.history_size();
        if n == 0 {
            return;
        }
        let cols = grid.columns();
        for k in (1..=n).rev() {
            freeze_row(&grid[Line(-(k as i32))], cols, out, &mut self.scratch);
        }
        grid.clear_history();
    }

    /// Freeze the screen rows that have content into `out` (end of a block).
    pub fn freeze_screen(&mut self, out: &mut FrozenLines) {
        let rows = self.content_rows();
        let grid = self.term.grid();
        let cols = grid.columns();
        for r in 0..rows {
            freeze_row(&grid[Line(r as i32)], cols, out, &mut self.scratch);
        }
    }

    /// The text of one visible row with wide-character spacers left out, so display
    /// cells follow from the characters' widths (for searching the screen of a
    /// full-screen app).
    pub fn screen_line(&self, row: usize) -> String {
        let grid = self.term.grid();
        let line = Line(row as i32 - grid.display_offset() as i32);
        let mut s = String::with_capacity(grid.columns());
        for c in 0..grid.columns() {
            let cell = &grid[line][Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            s.push(if cell.c == '\0' || images::is_marker(cell.c) { ' ' } else { cell.c });
        }
        s.truncate(s.trim_end().len());
        s
    }

    /// The text left of the cursor on its row, when the cursor sits after text on the live
    /// screen (an unfinished line such as `continue? [y/N] `). `None` at column 0.
    pub fn text_before_cursor(&self) -> Option<String> {
        let grid = self.term.grid();
        let p = grid.cursor.point;
        if p.column.0 == 0 || p.line.0 < 0 {
            return None;
        }
        let s: String = (0..p.column.0.min(grid.columns())).map(|c| grid[p.line][Column(c)].c).collect();
        Some(s)
    }

    /// The text of one visible row (for tests and debugging).
    pub fn row_text(&self, row: usize) -> String {
        let grid = self.term.grid();
        let line = Line(row as i32 - grid.display_offset() as i32);
        let mut s: String = (0..grid.columns()).map(|c| grid[line][Column(c)].c).collect();
        s.truncate(s.trim_end().len());
        s
    }
}

fn is_blank(cell: &Cell) -> bool {
    (cell.c == ' ' || cell.c == '\0')
        && matches!(cell.bg, Color::Named(NamedColor::Background))
        && !cell.flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::INVERSE)
        && cell.zerowidth().is_none()
}

/// Columns of `row` up to and including its last non-blank cell.
fn row_end(row: &Row<Cell>, cols: usize) -> usize {
    (0..cols).rev().find(|&c| !is_blank(&row[Column(c)])).map_or(0, |c| c + 1)
}

fn freeze_row(row: &Row<Cell>, cols: usize, out: &mut FrozenLines, buf: &mut String) {
    let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    let end = if wrapped { cols } else { row_end(row, cols) };
    // Cells are appended in runs that share a style (usually the whole row), so the
    // Style is built once per change and the text is copied once per run.
    let mut last: Option<(Color, Color, Flags)> = None;
    let mut style = Style::default();
    let mut width = 0u32;
    buf.clear();
    for c in 0..end {
        let cell = &row[Column(c)];
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let key = (cell.fg, cell.bg, cell.flags - (Flags::WRAPLINE | Flags::WIDE_CHAR));
        if last != Some(key) {
            out.push_run(buf, width, style);
            buf.clear();
            width = 0;
            style = cell_style(cell);
            last = Some(key);
        }
        let ch = if cell.c == '\0' { ' ' } else { cell.c };
        if ch == images::ANCHOR
            && let Color::Spec(rgb) = cell.fg
        {
            let (line, at) = out.write_pos();
            out.add_image(ImageRef {
                line: line as u32,
                col: at + width,
                placement: images::rgb_to_id(rgb.r, rgb.g, rgb.b),
            });
        }
        match cell.zerowidth() {
            Some(extra) => {
                out.push_run(buf, width, style);
                buf.clear();
                width = 0;
                out.push(ch, extra, style);
            }
            None => {
                buf.push(ch);
                width += blocks::char_width(ch);
            }
        }
    }
    out.push_run(buf, width, style);
    if !wrapped {
        out.end_line();
    }
}

fn col(c: Color) -> Col {
    match c {
        Color::Spec(rgb) => Col::Rgb(Rgb::new(rgb.r, rgb.g, rgb.b)),
        Color::Named(NamedColor::Foreground | NamedColor::Background) => Col::Default,
        Color::Named(n) => Col::Index(n as u16),
        Color::Indexed(i) => Col::Index(i as u16),
    }
}

fn cell_style(cell: &Cell) -> Style {
    let f = cell.flags;
    let mut a = 0;
    for (flag, bit) in [
        (Flags::BOLD, attr::BOLD),
        (Flags::ITALIC, attr::ITALIC),
        (Flags::STRIKEOUT, attr::STRIKE),
        (Flags::DIM, attr::DIM),
        (Flags::INVERSE, attr::INVERSE),
        (Flags::HIDDEN, attr::HIDDEN),
    ] {
        if f.contains(flag) {
            a |= bit;
        }
    }
    if f.intersects(Flags::ALL_UNDERLINES) {
        a |= attr::UNDERLINE;
    }
    Style { fg: col(cell.fg), bg: col(cell.bg), attr: a }
}

/// A frozen style resolved to colours: (fg, bg or `None` for the default background).
pub fn resolve_style(s: Style, palette: &Palette) -> (Rgb, Option<Rgb>) {
    let get = |c: Col, default: Rgb| match c {
        Col::Default => default,
        Col::Index(i) => palette.get(i as usize),
        Col::Rgb(rgb) => rgb,
    };
    let mut fg = get(s.fg, palette.foreground());
    let mut bg = match s.bg {
        Col::Default => None,
        c => Some(get(c, palette.background())),
    };
    if s.attr & attr::DIM != 0 {
        fg = fg.scale(0.66);
    }
    if s.attr & attr::INVERSE != 0 {
        let old_bg = bg.unwrap_or_else(|| palette.background());
        bg = Some(fg);
        fg = old_bg;
    }
    (fg, bg)
}

fn resolve(c: Color, colors: &alacritty_terminal::term::color::Colors, palette: &Palette) -> Rgb {
    match c {
        Color::Spec(rgb) => Rgb::new(rgb.r, rgb.g, rgb.b),
        Color::Named(n) => override_or(colors, n as usize, palette),
        Color::Indexed(i) => override_or(colors, i as usize, palette),
    }
}

fn override_or(colors: &alacritty_terminal::term::color::Colors, i: usize, palette: &Palette) -> Rgb {
    match colors[i] {
        Some(rgb) => Rgb::new(rgb.r, rgb.g, rgb.b),
        None => palette.get(i),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emu() -> Emulator {
        Emulator::new(GridSize { cols: 20, rows: 4, cell_w: 8, cell_h: 16 }, 100, Arc::new(Palette::default()))
    }

    #[test]
    fn prints_and_wraps() {
        let mut e = emu();
        e.feed(b"hello\r\nworld");
        assert_eq!(e.row_text(0), "hello");
        assert_eq!(e.row_text(1), "world");
    }

    #[test]
    fn answers_device_status_report() {
        let mut e = emu();
        e.feed(b"ab\x1b[6n");
        assert_eq!(e.take_replies(), b"\x1b[1;3R");
    }

    #[test]
    fn colours_resolve_through_palette() {
        let mut e = emu();
        e.feed(b"\x1b[31mX");
        let mut seen = None;
        e.visit_visible(|c| seen = Some(c));
        let c = seen.unwrap();
        assert_eq!(c.ch, 'X');
        assert_eq!(c.fg, Palette::default().get(1));
    }

    #[test]
    fn drains_history_into_logical_lines() {
        let mut e = emu();
        // 25 chars on a 20-col grid wraps; then enough lines to scroll it off.
        e.feed(b"0123456789abcdefghijKLMNO\r\n\x1b[31mred\x1b[0m\r\n3\r\n4\r\n5");
        let mut out = FrozenLines::default();
        e.drain_history(&mut out);
        assert_eq!(e.history_size(), 0);
        // The two wrapped rows scrolled off and became one logical line.
        assert_eq!(out.len(), 1);
        assert_eq!(out.line_text(0), "0123456789abcdefghijKLMNO");
        assert_eq!(e.row_text(0), "red");
        e.freeze_screen(&mut out);
        assert_eq!(out.plain_text(), "0123456789abcdefghijKLMNO\nred\n3\n4\n5");
        let mut fg = None;
        out.visit_line(1, |_, _, s| fg = Some(s.fg));
        assert_eq!(fg, Some(Col::Index(1)));
    }

    #[test]
    fn clear_all_leaves_no_history() {
        let mut e = emu();
        e.feed(b"a\r\nb\r\nc");
        e.clear_all();
        assert_eq!(e.history_size(), 0);
        assert_eq!(e.used_rows(), 1);
        e.feed(b"x");
        assert_eq!(e.row_text(0), "x");
    }

    #[test]
    fn alt_screen_mode_is_reported() {
        let mut e = emu();
        e.feed(b"\x1b[?1049h");
        assert!(e.modes().alt_screen);
        e.feed(b"\x1b[?1049l");
        assert!(!e.modes().alt_screen);
    }
}
