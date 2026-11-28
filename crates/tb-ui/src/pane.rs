//! A terminal pane's content (Phase 1's whole UI, now per pane): the block list (header,
//! command, output) with our input editor pinned to the bottom, or the emulator grid over
//! the whole body for a full-screen app or a plain (Classic) terminal. Only the visible
//! lines are laid out and drawn.

use std::path::Path;

use tb_app::{InputMode, TerminalPane};
use tb_scene::{CellGlyph, CellMetrics, FontStyle, Layer, Quad, Rect, Rgba};
use tb_term::{Block, BlockKind, CursorStyle, Emulator, GridSize, Phase, Rgb, Session, attr};
use unicode_width::UnicodeWidthChar;

use crate::Tones;

/// Space between blocks, in rows.
const BLOCK_GAP: f32 = 0.6;
/// Completion menu: rows shown at most.
const MENU_ROWS: usize = 8;

/// Where a pane's content goes.
pub(crate) struct PaneArea {
    /// The pane below its header: content is clipped to this.
    pub clip: Rect,
    /// `clip` minus the padding.
    pub body: Rect,
    pub grid: GridSize,
    pub cell: CellMetrics,
    pub scale: f32,
}

/// Focus and blink state for drawing a pane's cursor and prompt.
#[derive(Clone, Copy)]
pub(crate) struct Focus {
    /// This pane is the focused one in its tab.
    pub pane: bool,
    /// The window has key focus.
    pub window: bool,
    /// The blink is in its visible half.
    pub blink_on: bool,
}

impl Focus {
    /// Keys typed now go to this pane.
    pub fn typing(&self) -> bool {
        self.pane && self.window
    }
}

#[derive(Default)]
pub(crate) struct PaneOut {
    pub layers: Vec<Layer>,
    /// Rows the block list can scroll up.
    pub max_scroll: f32,
    /// Top-left of the live emulator screen, if it is on screen.
    pub screen_origin: Option<(f32, f32)>,
}

fn rgba(c: Rgb) -> Rgba {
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
fn draw_grid(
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
    let s = p.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && s.starts_with(&home) => format!("~{}", &s[home.len()..]),
        _ => s,
    }
}

fn hms(t: std::time::SystemTime) -> String {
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

/// Rows a block takes in the list (header + command + output), excluding the gap.
fn block_rows(b: &Block, s: &Session, cols: u16) -> f32 {
    let cmd = if b.kind == BlockKind::Command { wrap(&b.command, cols as usize - 2).len() } else { 0 };
    let live = if b.live && !s.emu.modes().alt_screen { s.emu.used_rows() as u32 } else { 0 };
    let out = if b.out.is_empty() { 0 } else { b.out.rows(cols) };
    1.0 + cmd as f32 + (out + live) as f32
}

pub(crate) fn draw_pane(pane: &TerminalPane, a: &PaneArea, focus: Focus, t: &Tones) -> PaneOut {
    let l = a;
    let mut out = PaneOut::default();
    let term = pane.term();
    let s = &term.session;
    let mode = pane.mode;
    // cursor = Some((blink phase on, typing here)).
    let cursor = Some((focus.blink_on || !focus.typing(), focus.typing()));

    // Full screen, or a plain terminal: the grid owns the whole body.
    if matches!(mode, InputMode::FullScreen | InputMode::Classic) {
        let mut p = Painter::new(l.clip, l.cell, l.scale);
        let origin = (l.body.x, l.body.y);
        draw_grid(&mut p, &s.emu, origin, l.grid.rows as usize, cursor, t);
        out.screen_origin = Some(origin);
        out.layers.push(p.layer);
        return out;
    }

    let (cw, ch) = (l.cell.width, l.cell.height);
    let cols = l.grid.cols;
    let editing = mode == InputMode::Editing;

    // ---- input area (bottom), only while the shell is idle ----
    let (edit_rows, caret) = pane.editor.layout(cols as usize - 2);
    let input_h = if editing { (1 + edit_rows.len()) as f32 * ch + (6.0 * l.scale).round() } else { 0.0 };
    let list = Rect::new(l.body.x, l.body.y, l.body.w, (l.body.h - input_h).max(0.0));

    // ---- block list ----
    let gap = (BLOCK_GAP * ch).round();
    let startup_rows = if s.phase == Phase::Startup { s.emu.content_rows() } else { 0 };
    let heights: Vec<f32> = s.blocks.iter().map(|b| block_rows(b, s, cols) * ch + gap).collect();
    let total: f32 = heights.iter().sum::<f32>() + startup_rows as f32 * ch;
    out.max_scroll = ((total - list.h) / ch).max(0.0).ceil();
    let scroll = pane.scroll.min(out.max_scroll) * ch;
    let mut y = if total <= list.h { list.y } else { list.y + list.h - total + scroll };
    let bottom = list.y + list.h;
    let mut p = Painter::new(Rect::new(l.clip.x, list.y, l.clip.w, list.h), l.cell, l.scale);
    let max_x = l.body.x + cols as f32 * cw;

    for (b, &h) in s.blocks.iter().zip(&heights) {
        if y + h < list.y {
            y += h;
            continue;
        }
        if y > bottom {
            break;
        }
        draw_block(&mut p, b, s, (l.body.x, y), cols, max_x, (list.y, bottom), mode, cursor, t, l.scale, &mut out);
        y += h;
    }
    if startup_rows > 0 {
        // Shell startup is still printing (or asking something): show it live.
        draw_grid(&mut p, &s.emu, (l.body.x, y), startup_rows, cursor, t);
        out.screen_origin = Some((l.body.x, y));
    }
    out.layers.push(p.layer);

    if editing {
        draw_input(pane, l, focus, t, list, &edit_rows, caret, &mut out);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_block(
    p: &mut Painter,
    b: &Block,
    s: &Session,
    (x0, y0): (f32, f32),
    cols: u16,
    max_x: f32,
    (top, bottom): (f32, f32),
    mode: InputMode,
    cursor: Option<(bool, bool)>,
    t: &Tones,
    scale: f32,
    po: &mut PaneOut,
) {
    let (cw, ch) = (p.cw, p.ch);
    let palette = s.emu.palette();
    let palette = &*palette;
    let rows = block_rows(b, s, cols);
    if b.failed() {
        let edge = (3.0 * scale).round();
        p.layer.quads.push(Quad::rounded(Rect::new(x0 - 6.0 * scale, y0, edge, rows * ch), t.err, edge / 2.0));
    }

    // Header: status · duration · cwd · start time · lines.
    let mut x = x0;
    let (status, color) = match (b.kind, b.live, b.exit) {
        (BlockKind::Startup, _, _) => ("shell startup".to_string(), t.warn),
        (_, true, _) => ("◐ running".to_string(), t.warn),
        (_, false, Some(0)) => ("✓ 0".to_string(), t.ok),
        (_, false, Some(c)) => (format!("✗ {c}"), t.err),
        (_, false, None) => ("✓".to_string(), t.dim),
    };
    if y0 + ch > top && y0 < bottom {
        x = p.text(x, y0, &status, color, false, max_x);
        let mut parts = Vec::new();
        if let Some(d) = b.duration {
            parts.push(fmt_duration(d));
        }
        if let Some(cwd) = &b.cwd {
            parts.push(short_path(cwd));
        }
        parts.push(hms(b.started_at));
        let n = b.out.len() + b.out.dropped().map_or(0, |(d, _)| d as usize);
        if n > 0 && !b.live {
            parts.push(format!("{n} line{}", if n == 1 { "" } else { "s" }));
        }
        for part in parts {
            x = p.text(x, y0, "  ", t.dim, false, max_x);
            x = p.text(x, y0, &part, t.dim, false, max_x);
        }
    }
    let mut y = y0 + ch;

    // Command.
    if b.kind == BlockKind::Command {
        let prompt = if b.failed() { t.err } else { t.accent };
        for (i, (a, e)) in wrap(&b.command, cols as usize - 2).into_iter().enumerate() {
            if y + ch > top && y < bottom {
                if i == 0 {
                    p.text(x0, y, "❯", prompt, false, max_x);
                }
                p.text(x0 + 2.0 * cw, y, &b.command[a..e], t.fg, true, max_x);
            }
            y += ch;
        }
    }

    // Frozen output: jump to the first visible line (row index), draw until the bottom.
    let out = &b.out;
    let marker_at = out.dropped().map(|(_, at)| at);
    let y_out = y;
    if !out.is_empty() {
        let skip = ((top - y_out) / ch).floor().max(0.0) as u32;
        let marker_row = marker_at.map(|a| out.rows_before(cols, a));
        let target = match marker_row {
            Some(m) if skip > m => skip - 1,
            _ => skip,
        };
        let (first, first_row) = out.line_at_row(cols, target);
        let below_marker = |i: usize| marker_at.is_some_and(|a| i >= a) as u32;
        y = y_out + (first_row + below_marker(first)) as f32 * ch;
        let marker = |p: &mut Painter, y: f32| {
            if y + ch > top && y < bottom {
                let n = out.dropped().map_or(0, |(n, _)| n);
                p.text(x0, y, &format!("··· {n} lines dropped (scrollback cap)"), t.dim, false, max_x);
            }
        };
        for i in first..out.len() {
            if marker_at == Some(i) {
                if i == first {
                    marker(p, y - ch);
                } else {
                    marker(p, y);
                    y += ch;
                }
            }
            if y >= bottom {
                return;
            }
            let ly = y;
            out.visit_line(i, |off, c, style| {
                let (fg, bg) = tb_term::resolve_style(style, palette);
                let row = (off / cols as u32) as f32;
                let col = (off % cols as u32) as f32;
                let cy = ly + row * ch;
                if cy + ch > top && cy < bottom {
                    let wide = c.width().unwrap_or(1) == 2;
                    p.cell(x0 + col * cw, cy, c, wide, rgba(fg), bg.map(rgba), style.attr);
                }
            });
            y += out.line_rows(i, cols) as f32 * ch;
        }
        y = y_out + out.rows(cols) as f32 * ch;
    }

    // The live screen of a running command.
    if b.live && !s.emu.modes().alt_screen {
        let used = s.emu.used_rows();
        if y < bottom && y + used as f32 * ch > top {
            let cur = if mode == InputMode::Running { cursor } else { None };
            draw_grid(p, &s.emu, (x0, y), used, cur, t);
        }
        po.screen_origin = Some((x0, y));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_input(
    pane: &TerminalPane,
    a: &PaneArea,
    focus: Focus,
    t: &Tones,
    list: Rect,
    edit_rows: &[std::ops::Range<usize>],
    caret: (usize, usize),
    out: &mut PaneOut,
) {
    let l = a;
    let (cw, ch) = (l.cell.width, l.cell.height);
    let s = l.scale;
    let ed = &pane.editor;
    let text = ed.text();
    let x0 = l.body.x;
    let max_x = l.body.x + l.grid.cols as f32 * cw;
    let mut p = Painter::new(l.clip, l.cell, l.scale);
    let top = list.y + list.h + (6.0 * s).round();

    // Separator between the blocks and the input.
    p.quad(Rect::new(l.clip.x, top - (3.0 * s).round(), l.clip.w, p.line), t.faint);

    // Context chips: cwd and git branch (FEATURES §5), then any notice.
    let mut x = x0;
    let chip = |p: &mut Painter, x: f32, label: &str, color: Rgba| -> f32 {
        let w = label.chars().map(|c| c.width().unwrap_or(0)).sum::<usize>() as f32 * cw;
        let pad = 0.6 * cw;
        let rect = Rect::new(x, top + 1.0 * s, w + 2.0 * pad, ch - 2.0 * s);
        p.layer.quads.push(Quad::rounded(rect, color.with_alpha(0.13), rect.h / 2.0));
        p.text(x + pad, top, label, color, false, max_x);
        x + w + 2.0 * pad + 0.6 * cw
    };
    if let Some(cwd) = &pane.cwd {
        x = chip(&mut p, x, &short_path(cwd), t.fg.with_alpha(0.8));
    }
    if let Some(branch) = &pane.git_branch {
        x = chip(&mut p, x, &format!("⎇ {branch}"), t.accent);
    }
    if let Some((msg, _)) = &pane.notice {
        p.text(x, top, msg, t.warn, false, max_x);
    }

    // The editor: `❯` then the text, wrapped; ghost suggestion dimmed after the caret.
    let ey = top + ch;
    let prompt_color = if !focus.typing() {
        t.accent.with_alpha(0.35)
    } else if focus.blink_on {
        t.accent
    } else {
        t.accent.with_alpha(0.15)
    };
    p.text(x0, ey, "❯", prompt_color, false, max_x);
    let tx = x0 + 2.0 * cw;
    let sel = ed.selection();
    for (i, r) in edit_rows.iter().enumerate() {
        let y = ey + i as f32 * ch;
        let mut x = tx;
        for (off, c) in text[r.clone()].char_indices() {
            let at = r.start + off;
            let w = c.width().unwrap_or(0) as f32 * cw;
            if let Some(sel) = &sel
                && sel.contains(&at)
            {
                p.quad(Rect::new(x, y, w.max(cw * 0.5), ch), t.accent.with_alpha(0.32));
            }
            if c != ' ' && w > 0.0 {
                p.layer.glyphs.push(CellGlyph { x, y, ch: c, style: FontStyle::default(), color: t.fg });
            }
            x += w;
        }
        if i + 1 == edit_rows.len()
            && let Some(g) = ed.ghost()
        {
            let first = g.lines().next().unwrap_or("");
            p.text(x, y, first, t.ghost, false, max_x);
        }
    }
    if focus.typing() {
        let cx = tx + caret.1 as f32 * cw;
        let cy = ey + caret.0 as f32 * ch;
        p.quad(Rect::new(cx, cy + 1.0 * s, (2.0 * s).round(), ch - 2.0 * s), t.cursor);
    }
    out.layers.push(p.layer);

    // Completion menu, above the chips.
    if let Some(menu) = ed.menu() {
        let n = menu.items.len().min(MENU_ROWS);
        let first = menu.selected.map_or(0, |sel| sel.saturating_sub(n - 1));
        let label_w =
            menu.items.iter().map(|c| c.label.chars().count()).max().unwrap_or(0).min(l.grid.cols as usize - 4);
        let more = menu.items.len() > n;
        let rows = n + more as usize;
        let w = (label_w + 2).max(14) as f32 * cw;
        let h = rows as f32 * ch + 8.0 * s;
        let rect = Rect::new(tx - cw, top - h - 4.0 * s, w, h);
        let mut m = Painter::new(l.clip, l.cell, l.scale);
        m.layer.quads.push(Quad::rounded(rect, t.surface, 6.0 * s));
        m.layer.quads.push(Quad::rounded(rect.inset(-p.line), t.fg.with_alpha(0.12), 7.0 * s));
        // (the border quad goes first so the fill covers its middle)
        m.layer.quads.swap(0, 1);
        for (k, item) in menu.items.iter().enumerate().skip(first).take(n) {
            let y = rect.y + 4.0 * s + (k - first) as f32 * ch;
            if menu.selected == Some(k) {
                m.layer.quads.push(Quad::rounded(
                    Rect::new(rect.x + 2.0 * s, y, rect.w - 4.0 * s, ch),
                    t.accent.with_alpha(0.25),
                    4.0 * s,
                ));
            }
            let color = if item.is_dir { t.accent } else { t.fg };
            m.text(rect.x + cw, y, &item.label, color, false, rect.x + rect.w - cw);
        }
        if more {
            let y = rect.y + 4.0 * s + n as f32 * ch;
            let label = format!("{} of {}", menu.selected.map_or(0, |i| i + 1), menu.items.len());
            m.text(rect.x + cw, y, &label, t.dim, false, rect.x + rect.w);
        }
        out.layers.push(m.layer);
    }
}
