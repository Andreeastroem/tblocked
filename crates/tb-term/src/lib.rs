//! Terminal emulation (ARCHITECTURE §5). Phase 0: a classic terminal, a thin wrapper
//! around `alacritty_terminal::Term`. The wrapper keeps alacritty types inside this crate,
//! so callers see only [`Emulator`], [`CellView`] and [`Rgb`], and the emulator could be
//! swapped later.
//!
//! Later phases add the OSC 133/7 splitter, the shell phase machine and frozen blocks here.

mod palette;

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{self, Color, CursorShape, NamedColor};

pub use palette::{Palette, Rgb};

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
    palette: Arc<Palette>,
    size: Arc<Mutex<GridSize>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let mut p = self.pending.lock().unwrap();
        match event {
            // Answers to queries (DA, DSR, OSC 10/11 colours, text area size) go back to the PTY.
            Event::PtyWrite(s) => p.replies.extend_from_slice(s.as_bytes()),
            Event::ColorRequest(index, format) => {
                let c = self.palette.get(index);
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
    pub mouse: bool,
}

impl Emulator {
    pub fn new(size: GridSize, scrollback: usize, palette: Arc<Palette>) -> Self {
        let listener = Listener { pending: Arc::default(), palette, size: Arc::new(Mutex::new(size)) };
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let term = Term::new(config, &size, listener.clone());
        Emulator { term, parser: ansi::Processor::new(), listener }
    }

    /// Feed bytes from the PTY.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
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
        }
    }

    /// Visit every visible, non-empty cell, plus the cursor.
    pub fn visit_visible(&self, mut f: impl FnMut(CellView)) -> Option<CursorView> {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let colors = content.colors;
        let palette = &self.listener.palette;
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
            let ch = if cell.flags.contains(Flags::HIDDEN) { ' ' } else { cell.c };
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

    /// The text of one visible row (for tests and debugging).
    pub fn row_text(&self, row: usize) -> String {
        let grid = self.term.grid();
        let line = Line(row as i32 - grid.display_offset() as i32);
        let mut s: String = (0..grid.columns()).map(|c| grid[line][Column(c)].c).collect();
        s.truncate(s.trim_end().len());
        s
    }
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
    fn alt_screen_mode_is_reported() {
        let mut e = emu();
        e.feed(b"\x1b[?1049h");
        assert!(e.modes().alt_screen);
        e.feed(b"\x1b[?1049l");
        assert!(!e.modes().alt_screen);
    }
}
