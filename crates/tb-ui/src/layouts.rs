//! The layouts drawer (FEATURES §10): a card per layout with a thumbnail, and for the
//! selected one its buttons and TOML. One layout function serves hit-testing and drawing.

use tb_app::layouts::{LayoutDef, LayoutsHit};
use tb_app::{App, Overlay};
use tb_layout::{Dir, Spec};
use tb_scene::{CellMetrics, Layer, Panel, Quad, Rect, Rgba};

use crate::{Tones, Window, contains, small_text, width};

pub(crate) enum Part {
    Title,
    Card(usize),
    /// The selected card's buttons: (label, hit).
    Button(&'static str, bool),
    Preview(Vec<String>),
    Save,
    Hint,
}

pub(crate) struct Control {
    pub rect: Rect,
    pub hit: Option<LayoutsHit>,
    pub part: Part,
}

pub(crate) fn controls(app: &App, r: Rect, w: &Window) -> Vec<Control> {
    let Some(Overlay::Layouts(ui)) = &app.overlay else { return Vec::new() };
    let (s, m) = (w.scale, w.small);
    let pad = (14.0 * s).round();
    let row = (m.height * 1.65).round();
    let x0 = r.x + pad;
    let inner_w = r.w - 2.0 * pad;
    let mut out = Vec::new();
    let mut y = r.y + pad;
    out.push(Control { rect: Rect::new(x0, y, inner_w, row), hit: None, part: Part::Title });
    let cb = (24.0 * s).round();
    out.push(Control {
        rect: Rect::new(r.x + r.w - pad - cb, y + ((row - cb) / 2.0).round(), cb, cb),
        hit: Some(LayoutsHit::Close),
        part: Part::Button("✕", false),
    });
    y += row + 6.0 * s;
    let bottom = r.y + r.h - pad - row - m.height * 2.0 - 8.0 * s;
    let card_h = (m.height * 2.0 + 18.0 * s).round().max((44.0 * s).round());
    if app.layouts.is_empty() {
        out.push(Control { rect: Rect::new(x0, y, inner_w, m.height * 4.0), hit: None, part: Part::Hint });
    }
    for (i, _) in app.layouts.iter().enumerate() {
        if y + card_h > bottom {
            break;
        }
        out.push(Control {
            rect: Rect::new(x0, y, inner_w, card_h),
            hit: Some(LayoutsHit::Card(i)),
            part: Part::Card(i),
        });
        y += card_h + 4.0 * s;
        if i == ui.sel {
            // Buttons of the selected card, then its TOML.
            let mut x = x0;
            let bh = (m.height + 10.0 * s).round();
            for (label, hit) in [
                ("open in new tab", LayoutsHit::OpenNew(i)),
                ("replace this tab", LayoutsHit::Replace(i)),
                ("★", LayoutsHit::Star(i)),
                ("✕", LayoutsHit::Delete(i)),
            ] {
                let bw = ((width(label) + 3) as f32 * m.width).round();
                if x + bw > x0 + inner_w {
                    x = x0;
                    y += bh + 4.0 * s;
                }
                out.push(Control {
                    rect: Rect::new(x, y, bw, bh),
                    hit: Some(hit),
                    part: Part::Button(label, hit == LayoutsHit::Delete(i)),
                });
                x += bw + 4.0 * s;
            }
            y += bh + 6.0 * s;
            let room = (((bottom - y) / m.height).floor().max(0.0) as usize).min(14);
            let lines: Vec<String> = app.layouts[i].toml.lines().take(room).map(str::to_string).collect();
            if !lines.is_empty() {
                let h = lines.len() as f32 * m.height + 8.0 * s;
                out.push(Control { rect: Rect::new(x0, y, inner_w, h), hit: None, part: Part::Preview(lines) });
                y += h + 6.0 * s;
            }
        }
    }
    let by = r.y + r.h - pad - row - m.height * 2.0 - 4.0 * s;
    out.push(Control { rect: Rect::new(x0, by, inner_w, row), hit: Some(LayoutsHit::Save), part: Part::Save });
    out.push(Control { rect: Rect::new(x0, by + row + 4.0 * s, inner_w, m.height * 2.0), hit: None, part: Part::Hint });
    out
}

/// A mini picture of a split tree.
fn thumb(layer: &mut Layer, spec: &Spec, r: Rect, t: &Tones, s: f32) {
    match spec {
        Spec::Leaf(l) => {
            let c = match l.kind.as_str() {
                "widget" => t.accent.with_alpha(0.45),
                "plugin" | "manager" => t.k.accent2.with_alpha(0.45),
                _ => t.ink.with_alpha(0.22),
            };
            layer.quads.push(Quad::rounded(r.inset(1.0 * s), c, 2.0 * s));
        }
        Spec::Split { split, sizes, panes } => {
            let n = panes.len().max(1);
            let given: Vec<f32> = (0..n).map(|i| sizes.get(i).copied().filter(|v| *v > 0.0).unwrap_or(1.0)).collect();
            let total: f32 = given.iter().sum();
            let mut pos = if *split == Dir::Row { r.x } else { r.y };
            for (p, g) in panes.iter().zip(given) {
                let span = g / total * if *split == Dir::Row { r.w } else { r.h };
                let cr = match split {
                    Dir::Row => Rect::new(pos, r.y, span, r.h),
                    Dir::Col => Rect::new(r.x, pos, r.w, span),
                };
                thumb(layer, p, cr, t, s);
                pos += span;
            }
        }
    }
}

pub(crate) fn draw(app: &App, r: Rect, t: &Tones, small: CellMetrics, cell: CellMetrics, s: f32) -> Vec<Layer> {
    let Some(Overlay::Layouts(ui)) = &app.overlay else { return Vec::new() };
    let w = Window { width: 0.0, height: 0.0, scale: s, cell, small };
    let m = small;
    let line = (1.0 * s).round().max(1.0);
    let mut back = Layer { clip: Some(r), ..Default::default() };
    let mut panel = Panel::new(r, t.k.radius.max(6.0) * s, t.k.tint, t.k.drawer_opacity);
    panel.backdrop = true;
    panel.border = t.line.with_alpha(t.line.a.max(0.12));
    panel.border_width = line;
    back.panels.push(panel);
    let mut l = Layer { clip: Some(r), ..Default::default() };
    let hover = |r: Rect| contains(r, app.pointer.0, app.pointer.1);
    let startup = app.config.general.startup_layout.as_str();
    for c in controls(app, r, &w) {
        let rect = c.rect;
        let mid = rect.y + ((rect.h - m.height) / 2.0).round();
        match c.part {
            Part::Title => {
                let mut x = rect.x;
                for ch in "Layouts".chars() {
                    l.glyphs.push(tb_scene::CellGlyph {
                        x,
                        y: mid,
                        ch,
                        style: tb_scene::FontStyle { bold: true, small: true, italic: false },
                        color: t.fg,
                    });
                    x += m.width;
                }
            }
            Part::Card(i) => {
                let def: &LayoutDef = &app.layouts[i];
                let on = i == ui.sel;
                l.quads.push(Quad::rounded(
                    rect,
                    if on {
                        t.accent.with_alpha(0.16)
                    } else if hover(rect) {
                        t.hover
                    } else {
                        t.hover.with_alpha(t.hover.a * 0.5)
                    },
                    6.0 * s,
                ));
                let th = Rect::new(rect.x + 8.0 * s, rect.y + 8.0 * s, (56.0 * s).round(), rect.h - 16.0 * s);
                l.quads.push(Quad::rounded(th, t.ink.with_alpha(0.06), 3.0 * s));
                thumb(&mut l, &def.root, th, t, s);
                let tx = th.x + th.w + 10.0 * s;
                let star = if def.name == startup { "★ " } else { "" };
                let mut x = small_text(&mut l, m, tx, rect.y + 6.0 * s, star, t.warn, 3.0 * m.width);
                x = small_text(&mut l, m, x, rect.y + 6.0 * s, &def.name, t.fg, rect.x + rect.w - x - 6.0 * s);
                let _ = x;
                let sub = if def.desc.is_empty() { tb_app::layouts::summary(&def.root) } else { def.desc.clone() };
                small_text(&mut l, m, tx, rect.y + 6.0 * s + m.height, &sub, t.dim, rect.x + rect.w - tx - 6.0 * s);
                if let Some(k) = &def.key {
                    let kw = (width(k) as f32 * m.width).min(rect.w * 0.3);
                    small_text(&mut l, m, rect.x + rect.w - kw - 8.0 * s, rect.y + 6.0 * s, k, t.accent, kw + m.width);
                }
            }
            Part::Button(label, danger) => {
                let hot = hover(rect);
                let star_on = label == "★"
                    && c.hit.is_some_and(|h| matches!(h, LayoutsHit::Star(i) if app.layouts[i].name == startup));
                l.quads.push(Quad::rounded(rect, if hot { t.hover.with_alpha(0.2) } else { t.hover }, 5.0 * s));
                let color = if danger {
                    t.err
                } else if star_on {
                    t.warn
                } else if hot {
                    t.fg
                } else {
                    t.dim
                };
                let lw = width(label) as f32 * m.width;
                small_text(
                    &mut l,
                    m,
                    rect.x + ((rect.w - lw) / 2.0).round(),
                    rect.y + ((rect.h - m.height) / 2.0).round(),
                    label,
                    color,
                    rect.w,
                );
            }
            Part::Preview(lines) => {
                l.quads.push(Quad::rounded(rect, t.k.editor_bg, 5.0 * s));
                for (k, text) in lines.iter().enumerate() {
                    small_text(
                        &mut l,
                        m,
                        rect.x + 6.0 * s,
                        rect.y + 4.0 * s + k as f32 * m.height,
                        text,
                        t.dim,
                        rect.w - 12.0 * s,
                    );
                }
            }
            Part::Save => {
                l.quads.push(Quad::rounded(
                    rect,
                    if hover(rect) { t.accent.with_alpha(0.3) } else { t.accent.with_alpha(0.18) },
                    6.0 * s,
                ));
                let label = "＋ save this tab as a layout…";
                let lw = width(label) as f32 * m.width;
                small_text(&mut l, m, rect.x + ((rect.w - lw) / 2.0).round(), mid, label, t.fg, rect.w);
            }
            Part::Hint => {
                if app.layouts.is_empty() {
                    small_text(&mut l, m, rect.x, rect.y, "no layouts yet", t.dim, rect.w);
                    small_text(&mut l, m, rect.x, rect.y + m.height, "save this tab as one below,", t.dim, rect.w);
                    small_text(&mut l, m, rect.x, rect.y + 2.0 * m.height, "or write [layouts.name]", t.dim, rect.w);
                    small_text(&mut l, m, rect.x, rect.y + 3.0 * m.height, "in config.toml", t.dim, rect.w);
                } else {
                    small_text(&mut l, m, rect.x, rect.y, "↑↓ pick · ↩ open · ★ = at launch", t.dim, rect.w);
                    small_text(&mut l, m, rect.x, rect.y + m.height, "(only without a saved session)", t.dim, rect.w);
                }
            }
        }
    }
    let _ = Rgba::default();
    vec![back, l]
}
