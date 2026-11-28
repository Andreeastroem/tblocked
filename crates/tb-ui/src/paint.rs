//! Drawing helpers shared by the pane content: a monospace painter, the emulator grid,
//! wrapping and the small formatting functions of block headers.

use std::path::Path;

use tb_scene::{CellGlyph, CellMetrics, FontStyle, Layer, Quad, Rect, Rgba};
use tb_term::{CursorStyle, Emulator, Rgb, attr};
use unicode_width::UnicodeWidthChar;

use crate::Tones;

pub(crate) fn rgba(c: Rgb) -> Rgba {
    Rgba::rgb8(c.r, c.g, c.b)
}

/// Places monospace text and cells into a layer.
pub(crate) struct Painter {
    pub layer: Layer,
    pub cw: f32,
    pub ch: f32,
    pub line: f32,
}

impl Painter {
    pub fn new(clip: Rect, cell: CellMetrics, scale: f32) -> Painter {
        Painter {
            layer: Layer { clip: Some(clip), ..Default::default() },
            cw: cell.width,
            ch: cell.height,
            line: (1.0 * scale).round().max(1.0),
        }
    }

    /// Draw `s` from (x, y); returns the x after it. Stops at `max_x`.
    pub fn text(&mut self, x: f32, y: f32, s: &str, color: Rgba, bold: bool, max_x: f32) -> f32 {
        let mut x = x;
        for c in s.chars() {
            let w = c.width().unwrap_or(0) as f32;
            if w == 0.0 {
                continue;
            }
            if x + w * self.cw > max_x + 0.5 {
                break;
            }
            if c != ' ' {
                self.layer.glyphs.push(CellGlyph {
                    x,
                    y,
                    ch: c,
                    style: FontStyle { bold, ..Default::default() },
                    color,
                });
            }
            x += w * self.cw;
        }
        x
    }

    pub fn quad(&mut self, rect: Rect, color: Rgba) {
        self.layer.quads.push(Quad::new(rect, color));
    }

    /// One terminal cell with its background and decorations.
    #[allow(clippy::too_many_arguments)]
    pub fn cell(&mut self, x: f32, y: f32, c: char, wide: bool, fg: Rgba, bg: Option<Rgba>, a: u8) {
        let w = if wide { 2.0 * self.cw } else { self.cw };
        if let Some(bg) = bg {
            self.quad(Rect::new(x, y, w, self.ch), bg);
        }
        if a & attr::UNDERLINE != 0 {
            self.quad(Rect::new(x, y + self.ch - 2.0 * self.line, w, self.line), fg);
        }
        if a & attr::STRIKE != 0 {
            self.quad(Rect::new(x, y + (self.ch / 2.0).round(), w, self.line), fg);
        }
        if c != ' ' && a & attr::HIDDEN == 0 {
            let style = FontStyle { bold: a & attr::BOLD != 0, italic: a & attr::ITALIC != 0, small: false };
            self.layer.glyphs.push(CellGlyph { x, y, ch: c, style, color: fg });
        }
    }
}

/// Draw `rows` rows of the emulator's visible screen at `origin`, plus its cursor.
pub(crate) fn draw_grid(
    p: &mut Painter,
    emu: &Emulator,
    origin: (f32, f32),
    rows: usize,
    cursor: Option<(bool, bool)>,
    t: &Tones,
) {
    let (ox, oy) = origin;
    let mut cells = Vec::new();
    let cur = emu.visit_visible(|c| {
        if (c.row as usize) < rows {
            cells.push(c)
        }
    });
    // cursor = Some((blink phase on, window focused)).
    let cur = cur.filter(|c| (c.row as usize) < rows && c.style != CursorStyle::Hidden);
    let cur = match (cur, cursor) {
        (Some(c), Some((true, focused))) => Some((c, focused)),
        _ => None,
    };
    let inverts = |col: u16, row: u16| matches!(cur, Some((c, true)) if c.style == CursorStyle::Block && c.col == col && c.row == row);
    for c in &cells {
        let a = (c.bold as u8 * attr::BOLD)
            | (c.italic as u8 * attr::ITALIC)
            | (c.underline as u8 * attr::UNDERLINE)
            | (c.strike as u8 * attr::STRIKE);
        let fg = if inverts(c.col, c.row) { t.bg } else { rgba(c.fg) };
        let x = ox + c.col as f32 * p.cw;
        let y = oy + c.row as f32 * p.ch;
        p.cell(x, y, c.ch, c.wide, fg, c.bg.map(rgba), a);
    }
    if let Some((c, focused)) = cur {
        let x = ox + c.col as f32 * p.cw;
        let y = oy + c.row as f32 * p.ch;
        let (cw, ch, line) = (p.cw, p.ch, p.line);
        let bar = (2.0 * line).max(2.0);
        let rects: Vec<Rect> = match (c.style, focused) {
            (CursorStyle::Block, true) => vec![Rect::new(x, y, cw, ch)],
            (CursorStyle::Beam, _) => vec![Rect::new(x, y, bar, ch)],
            (CursorStyle::Underline, _) => vec![Rect::new(x, y + ch - bar, cw, bar)],
            // Unfocused window: hollow block.
            _ => vec![
                Rect::new(x, y, cw, line),
                Rect::new(x, y + ch - line, cw, line),
                Rect::new(x, y, line, ch),
                Rect::new(x + cw - line, y, line, ch),
            ],
        };
        // Cursor quads go under the glyphs (layers draw quads first).
        p.layer.quads.extend(rects.into_iter().map(|r| Quad::new(r, t.cursor)));
    }
}

/// Byte ranges of `text` wrapped at `cols` cells (hard newlines respected).
pub(crate) fn wrap(text: &str, cols: usize) -> Vec<(usize, usize)> {
    let cols = cols.max(1);
    let mut rows = Vec::new();
    let (mut start, mut width) = (0, 0);
    for (i, c) in text.char_indices() {
        if c == '\n' {
            rows.push((start, i));
            start = i + 1;
            width = 0;
            continue;
        }
        let w = c.width().unwrap_or(0);
        if width + w > cols {
            rows.push((start, i));
            start = i;
            width = 0;
        }
        width += w;
    }
    rows.push((start, text.len()));
    rows
}

pub(crate) fn fmt_duration(d: std::time::Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", d.as_secs_f64())
    } else {
        let s = d.as_secs();
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

/// `~/…` for paths under home.
pub fn short_path(p: &Path) -> String {
    tb_app::short_path(p)
}

pub(crate) fn hms(t: std::time::SystemTime) -> String {
    let (h, m, s) = tb_platform_time(t);
    format!("{h:02}:{m:02}:{s:02}")
}

// tb-ui stays free of OS code; the binary installs the clock (tests use UTC).
/// (hour, minute, second) of a time, in the local time zone.
pub type Clock = fn(std::time::SystemTime) -> (u32, u32, u32);

static CLOCK: std::sync::OnceLock<Clock> = std::sync::OnceLock::new();

/// Install the local-time function used for block start times.
pub fn set_clock(f: Clock) {
    let _ = CLOCK.set(f);
}

fn tb_platform_time(t: std::time::SystemTime) -> (u32, u32, u32) {
    if let Some(f) = CLOCK.get() {
        return f(t);
    }
    let s = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    (((s / 3600) % 24) as u32, ((s / 60) % 60) as u32, (s % 60) as u32)
}

