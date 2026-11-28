//! The input area at the bottom of a terminal pane: context chips, our editor with the
//! ghost suggestion, and the completion menu (FEATURES §5).

use tb_app::TerminalPane;
use tb_scene::{CellGlyph, FontStyle, Quad, Rect, Rgba};
use unicode_width::UnicodeWidthChar;

use crate::Tones;
use crate::pane::{Focus, PaneArea, PaneOut};
use crate::paint::{Painter, short_path};

/// Completion menu: rows shown at most.
const MENU_ROWS: usize = 8;

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_input(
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
    for (_, text) in &pane.chips {
        x = chip(&mut p, x, text, t.k.accent2);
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
