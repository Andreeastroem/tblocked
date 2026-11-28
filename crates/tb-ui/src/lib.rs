//! Layout and Scene building (ARCHITECTURE §3.1, §9): app state in, [`Scene`] out.
//! No GPU and no window types, so it can be tested headless.
//!
//! Phase 0: one glass pane holding one terminal grid, under the transparent title bar.

use tb_app::App;
use tb_scene::{Background, BackgroundKind, CellGlyph, CellMetrics, FontStyle, Layer, Panel, Quad, Rect, Rgba, Scene};
use tb_term::{CursorStyle, GridSize, Rgb};

/// The theme's input values (FEATURES §7). Phase 0 hard-codes "glass night";
/// config.toml and derivation arrive in Phase 2.
#[derive(Clone, Debug)]
pub struct Theme {
    pub background: Background,
    pub pane_tint: Rgba,
    pub pane_opacity: f32,
    pub pane_border: f32,
    pub pane_radius: f32,
}

impl Default for Theme {
    fn default() -> Self {
        let h = |s| Rgba::hex(s).unwrap();
        Theme {
            background: Background {
                kind: BackgroundKind::Mesh,
                colors: [h("#0b0d14"), h("#1e2a4a"), h("#3b1f4a")],
                angle_deg: 135.0,
            },
            pane_tint: h("#141824"),
            pane_opacity: 0.55,
            pane_border: 0.10,
            pane_radius: 10.0,
        }
    }
}

/// Logical-pixel constants (scaled by the display's scale factor).
const TITLEBAR: f32 = 30.0;
const MARGIN: f32 = 8.0;
const PADDING: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub pane: Rect,
    pub grid_origin: (f32, f32),
    pub grid: GridSize,
    pub scale: f32,
}

pub fn layout(width: f32, height: f32, scale: f32, cell: CellMetrics) -> Layout {
    let pane = Rect::new(
        MARGIN * scale,
        TITLEBAR * scale,
        (width - 2.0 * MARGIN * scale).max(0.0),
        (height - (TITLEBAR + MARGIN) * scale).max(0.0),
    );
    let inner = pane.inset(PADDING * scale);
    let cols = ((inner.w / cell.width).floor() as u16).max(2);
    let rows = ((inner.h / cell.height).floor() as u16).max(1);
    Layout {
        pane,
        grid_origin: (inner.x, inner.y),
        grid: GridSize { cols, rows, cell_w: cell.width as u16, cell_h: cell.height as u16 },
        scale,
    }
}

fn rgba(c: Rgb) -> Rgba {
    Rgba::rgb8(c.r, c.g, c.b)
}

pub fn build_scene(app: &App, l: &Layout, theme: &Theme, cell: CellMetrics) -> Scene {
    let mut layer = Layer { clip: Some(l.pane), ..Default::default() };
    let (ox, oy) = l.grid_origin;
    let (cw, ch) = (cell.width, cell.height);
    let line = (1.0 * l.scale).round().max(1.0);
    let pane_bg = rgba(app.palette.background());
    let cursor_color = rgba(app.palette.cursor());

    let term = app.pane.term();
    let mut cells = Vec::new();
    let cursor = term.emu.visit_visible(|c| cells.push(c));
    drop(term);

    let cursor_cell =
        cursor.filter(|c| app.cursor_on() && c.style != CursorStyle::Hidden).map(|c| (c.col, c.row, c.style));
    let block_inverts = |col: u16, row: u16| matches!(cursor_cell, Some((cc, cr, CursorStyle::Block)) if app.focused && cc == col && cr == row);

    for c in &cells {
        let x = ox + c.col as f32 * cw;
        let y = oy + c.row as f32 * ch;
        let w = if c.wide { 2.0 * cw } else { cw };
        if let Some(bg) = c.bg {
            layer.quads.push(Quad { rect: Rect::new(x, y, w, ch), color: rgba(bg) });
        }
        let fg = rgba(c.fg);
        if c.underline {
            layer.quads.push(Quad { rect: Rect::new(x, y + ch - 2.0 * line, w, line), color: fg });
        }
        if c.strike {
            layer.quads.push(Quad { rect: Rect::new(x, y + (ch / 2.0).round(), w, line), color: fg });
        }
    }

    // Cursor quads go after cell backgrounds, before glyphs.
    if let Some((col, row, style)) = cursor_cell {
        let x = ox + col as f32 * cw;
        let y = oy + row as f32 * ch;
        let bar = (2.0 * l.scale).round();
        let rects: Vec<Rect> = match (style, app.focused) {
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
        layer.quads.extend(rects.into_iter().map(|rect| Quad { rect, color: cursor_color }));
    }

    for c in &cells {
        if c.ch == ' ' {
            continue;
        }
        let color = if block_inverts(c.col, c.row) { pane_bg } else { rgba(c.fg) };
        layer.glyphs.push(CellGlyph {
            x: ox + c.col as f32 * cw,
            y: oy + c.row as f32 * ch,
            ch: c.ch,
            style: FontStyle { bold: c.bold, italic: c.italic },
            color,
        });
    }

    Scene {
        background: theme.background,
        panels: vec![Panel {
            rect: l.pane,
            radius: theme.pane_radius * l.scale,
            tint: theme.pane_tint,
            opacity: theme.pane_opacity,
            border: theme.pane_border,
            border_width: line,
        }],
        layers: vec![layer],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_fits_whole_cells_inside_the_pane() {
        let cell = CellMetrics { width: 16.0, height: 32.0 };
        let l = layout(1960.0, 1240.0, 2.0, cell);
        assert_eq!(l.pane.y, 60.0);
        let inner_w = l.pane.w - 40.0;
        assert_eq!(l.grid.cols, (inner_w / 16.0).floor() as u16);
        assert!(l.grid_origin.1 + l.grid.rows as f32 * 32.0 <= l.pane.y + l.pane.h);
    }
}
