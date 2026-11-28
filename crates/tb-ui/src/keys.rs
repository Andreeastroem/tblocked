//! The keybindings modal (the rail's `keys` button, ⌘/): what each key does, with the keys
//! in force. One layout function serves hit-testing and drawing.

use tb_app::{App, Hit, keyhelp};
use tb_scene::{CellGlyph, FontStyle, Layer, Panel, Quad, Rect};

use crate::{Tones, Window, small_text, width};

pub(crate) struct KeysLayout {
    pub panel: Rect,
    pub rows: Vec<(Rect, String, String)>,
    pub title: (f32, f32),
    pub key_w: f32,
    /// Rows that did not fit.
    pub cut: usize,
}

pub(crate) fn layout(app: &App, workspace: Rect, w: &Window) -> KeysLayout {
    let (s, m) = (w.scale, w.small);
    let pad = (16.0 * s).round();
    let row_h = (m.height + 3.0 * s).round();
    let rows = keyhelp::rows(&app.keymap);
    let key_cells = rows.iter().map(|(k, _)| width(k)).max().unwrap_or(10);
    let desc_cells = rows.iter().map(|(_, d)| width(d)).max().unwrap_or(20);
    let key_w = ((key_cells + 3) as f32 * m.width).round();
    let pw = (key_w + desc_cells as f32 * m.width + 2.0 * pad).min(workspace.w - 32.0 * s).round();
    let head = row_h + 10.0 * s;
    let foot = (m.height + 2.0 * s).round();
    let fit = (((workspace.h - 24.0 * s - 2.0 * pad - head - foot) / row_h).floor().max(3.0)) as usize;
    let shown = rows.len().min(fit);
    let ph = (2.0 * pad + head + shown as f32 * row_h + foot).round();
    let panel = Rect::new(
        workspace.x + ((workspace.w - pw) / 2.0).round(),
        workspace.y + ((workspace.h - ph) / 2.0).max(12.0 * s).round(),
        pw,
        ph,
    );
    let mut y = panel.y + pad + head;
    let out = rows
        .into_iter()
        .take(shown)
        .map(|(k, d)| {
            let r = Rect::new(panel.x + pad, y, panel.w - 2.0 * pad, row_h);
            y += row_h;
            (r, k, d)
        })
        .collect::<Vec<_>>();
    let cut = keyhelp::rows(&app.keymap).len() - shown;
    KeysLayout { panel, rows: out, title: (panel.x + pad, panel.y + pad), key_w, cut }
}

pub(crate) fn hits(l: &KeysLayout, window: Rect, out: &mut Vec<(Rect, Hit)>) {
    out.push((window, Hit::KeysBackdrop));
    out.push((l.panel, Hit::Keys));
}

pub(crate) fn draw(l: &KeysLayout, t: &Tones, w: &Window) -> Vec<Layer> {
    let (s, m) = (w.scale, w.small);
    let mut back = Layer::default();
    let mut panel = Panel::new(l.panel, 10.0 * s, t.k.tint, t.k.opacity.max(0.92));
    panel.backdrop = true;
    panel.border = t.line;
    panel.border_width = (1.0 * s).round().max(1.0);
    back.panels.push(panel);
    let mut fg = Layer { clip: Some(l.panel), ..Default::default() };
    let mut x = l.title.0;
    for ch in "Keybindings".chars() {
        fg.glyphs.push(CellGlyph {
            x,
            y: l.title.1,
            ch,
            style: FontStyle { bold: true, small: true, italic: false },
            color: t.fg,
        });
        x += m.width;
    }
    small_text(
        &mut fg,
        m,
        x + 2.0 * m.width,
        l.title.1,
        "esc closes · your [keys] overrides are shown",
        t.dim,
        l.panel.w,
    );
    for (i, (r, k, d)) in l.rows.iter().enumerate() {
        if i % 2 == 1 {
            fg.quads.push(Quad::rounded(*r, t.hover, 4.0 * s));
        }
        let ty = r.y + ((r.h - m.height) / 2.0).round();
        small_text(&mut fg, m, r.x + 6.0 * s, ty, k, t.accent, l.key_w);
        small_text(&mut fg, m, r.x + l.key_w, ty, d, t.fg, r.w - l.key_w);
    }
    if l.cut > 0 {
        let y = l.panel.y + l.panel.h - m.height - 8.0 * s;
        small_text(&mut fg, m, l.title.0, y, &format!("… {} more (make the window taller)", l.cut), t.dim, l.panel.w);
    }
    vec![back, fg]
}
