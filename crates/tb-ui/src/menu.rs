//! The `＋ ▾` menu (FEATURES §10): layouts to open in a new tab (✕ deletes one), then
//! "save tab as layout…" and the layouts drawer.

use tb_app::geom::MenuHit;
use tb_app::{App, Hit};
use tb_scene::{Layer, Panel, Quad, Rect};

use crate::{Tones, Window, contains, small_text, width};

pub(crate) struct MenuLayout {
    pub panel: Rect,
    /// (rect, hit, label, right-hand text, is a delete button)
    pub items: Vec<(Rect, MenuHit, String, String, bool)>,
    pub divider: Option<f32>,
    pub empty: bool,
}

pub(crate) fn layout(app: &App, anchor: Rect, w: &Window) -> MenuLayout {
    let (s, m) = (w.scale, w.small);
    let pad = (6.0 * s).round();
    let row = (m.height + 10.0 * s).round();
    let names =
        app.layouts.iter().map(|l| width(&l.name) + l.key.as_deref().map_or(0, |k| width(k) + 3)).max().unwrap_or(0);
    let cells = names.max(width("save this tab as a layout…")).max(24) + 8;
    let pw = (cells as f32 * m.width + 2.0 * pad).round();
    let x = anchor.x.min(w.width.max(pw) - pw - 8.0 * s).max(8.0 * s);
    let y = anchor.y + anchor.h + 2.0 * s;
    let mut items = Vec::new();
    let mut cy = y + pad;
    for (i, l) in app.layouts.iter().enumerate() {
        let r = Rect::new(x + pad, cy, pw - 2.0 * pad, row);
        items.push((r, MenuHit::Layout(i), l.name.clone(), l.key.clone().unwrap_or_default(), false));
        let d = (22.0 * s).round();
        items.push((Rect::new(r.x + r.w - d, r.y, d, row), MenuHit::Delete(i), "✕".into(), String::new(), true));
        cy += row;
    }
    let empty = app.layouts.is_empty();
    if empty {
        cy += row;
    }
    let divider = Some(cy + 3.0 * s);
    cy += 7.0 * s;
    for (hit, label) in [(MenuHit::Save, "save this tab as a layout…"), (MenuHit::Drawer, "layouts drawer")] {
        items.push((Rect::new(x + pad, cy, pw - 2.0 * pad, row), hit, label.into(), String::new(), false));
        cy += row;
    }
    MenuLayout { panel: Rect::new(x, y, pw, cy + pad - y), items, divider, empty }
}

pub(crate) fn hits(l: &MenuLayout, window: Rect, out: &mut Vec<(Rect, Hit)>) {
    out.push((window, Hit::MenuBackdrop));
    out.push((l.panel, Hit::Drawer));
    // Delete buttons come after (and so win over) the row they sit on.
    for (r, h, _, _, del) in &l.items {
        if !del {
            out.push((*r, Hit::Menu(*h)));
        }
    }
    for (r, h, _, _, del) in &l.items {
        if *del {
            out.push((*r, Hit::Menu(*h)));
        }
    }
}

pub(crate) fn draw(app: &App, l: &MenuLayout, t: &Tones, w: &Window) -> Vec<Layer> {
    let (s, m) = (w.scale, w.small);
    let mut back = Layer::default();
    let mut panel = Panel::new(l.panel, 8.0 * s, t.k.tint, t.k.opacity.max(0.94));
    panel.backdrop = true;
    panel.border = t.line;
    panel.border_width = (1.0 * s).round().max(1.0);
    back.panels.push(panel);
    let mut fg = Layer { clip: Some(l.panel), ..Default::default() };
    let hover = |r: Rect| contains(r, app.pointer.0, app.pointer.1);
    for (r, h, label, right, del) in &l.items {
        let row_hot = hover(*r) || (*del && false);
        let ty = r.y + ((r.h - m.height) / 2.0).round();
        if *del {
            let hot = hover(*r);
            if hot {
                fg.quads.push(Quad::rounded(*r, t.hover, 4.0 * s));
            }
            small_text(
                &mut fg,
                m,
                r.x + ((r.w - m.width) / 2.0).round(),
                ty,
                label,
                if hot { t.err } else { t.dim.with_alpha(0.5) },
                r.w,
            );
            continue;
        }
        // The row is hot while the pointer is anywhere on it, its ✕ included.
        let hot = row_hot
            || matches!(h, MenuHit::Layout(i) if l.items.iter().any(|(dr, dh, _, _, d)| *d && *dh == MenuHit::Delete(*i) && hover(*dr)));
        if hot {
            fg.quads.push(Quad::rounded(*r, t.accent.with_alpha(0.16), 4.0 * s));
        }
        small_text(
            &mut fg,
            m,
            r.x + 8.0 * s,
            ty,
            label,
            if matches!(h, MenuHit::Layout(_)) { t.fg } else { t.dim },
            r.w - 30.0 * s,
        );
        if !right.is_empty() {
            let rw = width(right) as f32 * m.width;
            small_text(&mut fg, m, r.x + r.w - rw - 28.0 * s, ty, right, t.accent, rw + m.width);
        }
    }
    if l.empty {
        let y = l.items.first().map_or(l.panel.y, |_| l.panel.y) + 6.0 * s;
        small_text(&mut fg, m, l.panel.x + 14.0 * s, y + 4.0 * s, "no layouts yet", t.dim, l.panel.w);
    }
    if let Some(y) = l.divider {
        fg.quads.push(Quad::new(
            Rect::new(l.panel.x + 8.0 * s, y, l.panel.w - 16.0 * s, (1.0 * s).round().max(1.0)),
            t.line,
        ));
    }
    vec![back, fg]
}
