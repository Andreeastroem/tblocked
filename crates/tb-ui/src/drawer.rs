//! The theme drawer (FEATURES §7, demo 07's ◐ drawer): presets, background kind, colours
//! and sliders. One function lays the controls out; hit-testing and drawing both use it,
//! so they can't disagree.

use tb_app::{App, ColorField, SliderField, ThemeEditor, ThemeHit};
use tb_config::theme::BgKind;
use tb_scene::{CellMetrics, Layer, Panel, Quad, Rect, Rgba};

use crate::{Tones, Window, contains, small_text, width};

#[derive(Clone, Debug)]
pub(crate) enum Item {
    Title,
    /// Section header: (name, collapsed).
    Section(&'static str, bool),
    Close,
    Preset(usize),
    Kind(BgKind),
    RowLabel(&'static str),
    Swatch(ColorField),
    Slider(SliderField),
    GhostPreview,
    Footer,
}

#[derive(Clone, Debug)]
pub(crate) struct Control {
    pub rect: Rect,
    pub hit: Option<ThemeHit>,
    pub item: Item,
}

const LABEL_CHARS: f32 = 9.0;

pub(crate) fn controls(r: Rect, w: &Window, collapsed: [bool; 4]) -> Vec<Control> {
    let s = w.scale;
    let m = w.small;
    let pad = (14.0 * s).round();
    let row = (m.height * 1.65).round();
    let x0 = r.x + pad;
    let inner_w = r.w - 2.0 * pad;
    let mut out = Vec::new();
    let mut push = |rect: Rect, hit: Option<ThemeHit>, item: Item| out.push(Control { rect, hit, item });
    let mut y = r.y + pad;

    push(Rect::new(x0, y, inner_w, row), None, Item::Title);
    let cb = (24.0 * s).round();
    push(Rect::new(r.x + r.w - pad - cb, y + ((row - cb) / 2.0).round(), cb, cb), Some(ThemeHit::Close), Item::Close);
    y += row + 4.0 * s;

    // Presets: pills that wrap.
    push(Rect::new(x0, y, inner_w, row), Some(ThemeHit::Section(0)), Item::Section("PRESETS", collapsed[0]));
    y += row;
    let ph = (m.height + 10.0 * s).round();
    if !collapsed[0] {
        let mut x = x0;
        for (i, name) in tb_config::PRESETS.iter().enumerate() {
            let pw = (width(name) as f32 * m.width + 20.0 * s).round();
            if x + pw > x0 + inner_w {
                x = x0;
                y += ph + 6.0 * s;
            }
            push(Rect::new(x, y, pw, ph), Some(ThemeHit::Preset(i)), Item::Preset(i));
            x += pw + 6.0 * s;
        }
        y += ph + 12.0 * s;
    } else {
        y += 6.0 * s;
    }

    // Background.
    push(Rect::new(x0, y, inner_w, row), Some(ThemeHit::Section(1)), Item::Section("WINDOW BACKGROUND", collapsed[1]));
    y += row;
    let label_w = LABEL_CHARS * m.width;
    let swatch_row = |out: &mut Vec<Control>, y: f32, label: &'static str, fields: &[ColorField]| {
        out.push(Control { rect: Rect::new(x0, y, label_w, row), hit: None, item: Item::RowLabel(label) });
        let mut x = x0 + label_w;
        let each = ((inner_w - label_w) / fields.len() as f32).floor();
        for f in fields {
            out.push(Control {
                rect: Rect::new(x, y, each - 4.0 * s, row),
                hit: Some(ThemeHit::Color(*f)),
                item: Item::Swatch(*f),
            });
            x += each;
        }
    };
    let slider = |out: &mut Vec<Control>, y: f32, f: SliderField| {
        let value_w = 6.0 * m.width;
        let track = Rect::new(x0 + label_w, y, inner_w - label_w - value_w, row);
        out.push(Control { rect: track, hit: Some(ThemeHit::Slider(f)), item: Item::Slider(f) });
    };
    if !collapsed[1] {
        let kinds = [BgKind::Solid, BgKind::Linear, BgKind::Mesh];
        let kw = (inner_w / 3.0).floor();
        for (i, k) in kinds.iter().enumerate() {
            out.push(Control {
                rect: Rect::new(x0 + i as f32 * kw, y, kw, ph),
                hit: Some(ThemeHit::Kind(*k)),
                item: Item::Kind(*k),
            });
        }
        y += ph + 8.0 * s;
        swatch_row(&mut out, y, "colors", &[ColorField::Bg(0), ColorField::Bg(1), ColorField::Bg(2)]);
        y += row;
        slider(&mut out, y, SliderField::Angle);
        y += row;
        slider(&mut out, y, SliderField::Window);
        y += row + 10.0 * s;
    } else {
        y += 6.0 * s;
    }

    // Panes.
    out.push(Control {
        rect: Rect::new(x0, y, inner_w, row),
        hit: Some(ThemeHit::Section(2)),
        item: Item::Section("PANES (GLASS)", collapsed[2]),
    });
    y += row;
    if !collapsed[2] {
        swatch_row(&mut out, y, "tint", &[ColorField::Tint]);
        y += row;
        swatch_row(&mut out, y, "borders", &[ColorField::Border, ColorField::ActiveBorder]);
        y += row;
        for f in SliderField::ALL_PANE {
            slider(&mut out, y, f);
            y += row;
        }
        slider(&mut out, y, SliderField::Drawer);
        y += row + 10.0 * s;
    } else {
        y += 6.0 * s;
    }

    // Text.
    out.push(Control {
        rect: Rect::new(x0, y, inner_w, row),
        hit: Some(ThemeHit::Section(3)),
        item: Item::Section("TEXT & ACCENTS", collapsed[3]),
    });
    y += row;
    if !collapsed[3] {
        swatch_row(&mut out, y, "text", &[ColorField::Fg]);
        y += row;
        swatch_row(&mut out, y, "accent", &[ColorField::Accent, ColorField::Accent2]);
        y += row;
        slider(&mut out, y, SliderField::Chrome);
        y += row;
        slider(&mut out, y, SliderField::Dim);
        y += row;
        slider(&mut out, y, SliderField::Ghost);
        y += row;
        out.push(Control {
            rect: Rect::new(x0, y, inner_w, w.cell.height + 8.0 * s),
            hit: None,
            item: Item::GhostPreview,
        });
        y += w.cell.height + 14.0 * s;
    } else {
        y += 6.0 * s;
    }
    // Two lines of hint if they fit; on a short window only the path.
    let fh = if y + row * 2.0 <= r.y + r.h { row * 2.0 } else { row };
    out.push(Control { rect: Rect::new(x0, y, inner_w, fh), hit: None, item: Item::Footer });
    out
}
pub(crate) fn draw(
    app: &App,
    ed: &ThemeEditor,
    r: Rect,
    t: &Tones,
    cell: CellMetrics,
    small: CellMetrics,
    s: f32,
) -> Vec<Layer> {
    let w = Window { width: 0.0, height: 0.0, scale: s, cell, small };
    let line = (1.0 * s).round().max(1.0);
    let theme = &app.config.theme;
    let mut l = Layer { clip: Some(r), ..Default::default() };
    let mut panel = Panel::new(r, t.k.radius.max(6.0) * s, t.k.tint, t.k.drawer_opacity);
    panel.backdrop = true;
    panel.border = t.line.with_alpha(t.line.a.max(0.12));
    panel.border_width = line;
    l.panels.push(panel);
    let hover = |r: Rect| contains(r, app.pointer.0, app.pointer.1);
    let mid = |rect: Rect| rect.y + ((rect.h - small.height) / 2.0).round();
    let pill = |l: &mut Layer, rect: Rect, on: bool, label: &str| {
        let fill = if on {
            t.accent.with_alpha(0.22)
        } else if hover(rect) {
            t.hover.with_alpha(0.12)
        } else {
            t.hover
        };
        l.quads.push(Quad::rounded(rect, if on { t.accent.with_alpha(0.7) } else { t.line }, 6.0 * s));
        l.quads.push(Quad::rounded(rect.inset(line), fill, 5.0 * s));
        let lw = width(label) as f32 * small.width;
        small_text(
            l,
            small,
            rect.x + ((rect.w - lw) / 2.0).round(),
            mid(rect),
            label,
            if on { t.fg } else { t.dim },
            rect.w,
        );
    };

    let mut field: Option<(f32, Rect, String)> = None;
    for c in controls(r, &w, ed.collapsed) {
        let rect = c.rect;
        if c.hit.is_some() && c.hit == ed.focus {
            // The keyboard is here (Tab / ⇧Tab / ← → ↩).
            let ring = rect.inset(-2.0 * s);
            let c = t.accent.with_alpha(0.95);
            l.quads.push(Quad::new(Rect::new(ring.x, ring.y, ring.w, line), c));
            l.quads.push(Quad::new(Rect::new(ring.x, ring.y + ring.h - line, ring.w, line), c));
            l.quads.push(Quad::new(Rect::new(ring.x, ring.y, line, ring.h), c));
            l.quads.push(Quad::new(Rect::new(ring.x + ring.w - line, ring.y, line, ring.h), c));
        }
        match c.item {
            Item::Title => {
                let mut x = rect.x;
                for ch in "Theme".chars() {
                    l.glyphs.push(tb_scene::CellGlyph {
                        x,
                        y: mid(rect),
                        ch,
                        style: tb_scene::FontStyle { bold: true, small: true, italic: false },
                        color: t.fg,
                    });
                    x += small.width;
                }
            }
            Item::Close => {
                if hover(rect) {
                    l.quads.push(Quad::rounded(rect, t.hover, 4.0 * s));
                }
                small_text(
                    &mut l,
                    small,
                    rect.x + ((rect.w - small.width) / 2.0).round(),
                    mid(rect),
                    "✕",
                    t.dim,
                    rect.w,
                );
            }
            Item::Section(name, folded) => {
                let c = if hover(rect) { t.fg } else { t.dim };
                small_text(&mut l, small, rect.x, mid(rect), if folded { "▸" } else { "▾" }, c, 2.0 * small.width);
                small_text(&mut l, small, rect.x + 2.0 * small.width, mid(rect), name, c, rect.w - 2.0 * small.width);
            }
            Item::Preset(i) => {
                let name = tb_config::PRESETS[i];
                pill(&mut l, rect, theme.name == name, name);
            }
            Item::Kind(k) => {
                let label = match k {
                    BgKind::Solid => "solid",
                    BgKind::Linear => "gradient",
                    BgKind::Mesh => "mesh",
                };
                pill(
                    &mut l,
                    Rect::new(rect.x + s, rect.y, rect.w - 2.0 * s, rect.h),
                    theme.background.kind == k,
                    label,
                );
            }
            Item::RowLabel(name) => {
                small_text(&mut l, small, rect.x, mid(rect), name, t.dim, rect.w);
            }
            Item::Swatch(f) => {
                let color = f.get(theme);
                // Unused background colours are dimmed (solid uses only the first).
                let unused =
                    matches!(f, ColorField::Bg(1) | ColorField::Bg(2)) && theme.background.kind == BgKind::Solid;
                let sw = Rect::new(
                    rect.x,
                    rect.y + ((rect.h - 18.0 * s) / 2.0).round(),
                    (26.0 * s).round(),
                    (18.0 * s).round(),
                );
                let a = if unused { 0.35 } else { 1.0 };
                l.quads.push(Quad::rounded(sw, t.line.with_alpha(0.5 * a), 4.0 * s));
                l.quads.push(Quad::rounded(sw.inset(line), color.rgba().with_alpha(a), 3.0 * s));
                let tx = sw.x + sw.w + 6.0 * s;
                let editing = ed.editing.as_ref().filter(|(ef, _)| *ef == f);
                match editing {
                    // Drawn last, over its neighbours (the background row is narrow).
                    Some((_, buf)) => field = Some((tx, rect, format!("#{buf}"))),
                    // The hex value, when it fits beside the swatch.
                    None if rect.x + rect.w - tx >= 7.0 * small.width => {
                        let c = if hover(rect) { t.fg } else { t.dim };
                        small_text(
                            &mut l,
                            small,
                            tx,
                            mid(rect),
                            &color.to_string(),
                            c.with_alpha(c.a * a),
                            rect.x + rect.w - tx,
                        );
                    }
                    None => {}
                }
            }
            Item::Slider(f) => {
                let dimmed = f == SliderField::Angle && theme.background.kind != BgKind::Linear;
                let a = if dimmed { 0.35 } else { 1.0 };
                let label_x = rect.x - LABEL_CHARS * small.width;
                small_text(
                    &mut l,
                    small,
                    label_x,
                    mid(rect),
                    f.label(),
                    t.dim.with_alpha(t.dim.a * a),
                    LABEL_CHARS * small.width,
                );
                let (lo, hi, _) = f.range();
                let frac = ((f.get(theme) - lo) / (hi - lo)).clamp(0.0, 1.0);
                let th = (4.0 * s).round();
                let ty = rect.y + ((rect.h - th) / 2.0).round();
                let track = Rect::new(rect.x, ty, rect.w - 8.0 * s, th);
                l.quads.push(Quad::rounded(track, t.ink.with_alpha(0.14 * a), th / 2.0));
                l.quads.push(Quad::rounded(
                    Rect::new(track.x, ty, track.w * frac, th),
                    t.accent.with_alpha(a),
                    th / 2.0,
                ));
                let k = (12.0 * s).round();
                let kx = track.x + track.w * frac - k / 2.0;
                let knob = Rect::new(kx, rect.y + ((rect.h - k) / 2.0).round(), k, k);
                l.quads.push(Quad::rounded(knob, t.fg.with_alpha(a), k / 2.0));
                small_text(
                    &mut l,
                    small,
                    rect.x + rect.w + 2.0 * s,
                    mid(rect),
                    &f.display(theme),
                    t.dim,
                    6.0 * small.width,
                );
            }
            Item::GhostPreview => {
                let box_ = rect;
                l.quads.push(Quad::rounded(box_, t.k.editor_bg, 6.0 * s));
                let y = box_.y + ((box_.h - cell.height) / 2.0).round();
                let mut x = box_.x + 8.0 * s;
                let glyph = |l: &mut Layer, x: f32, ch: char, color: Rgba| {
                    if ch != ' ' {
                        l.glyphs.push(tb_scene::CellGlyph { x, y, ch, style: Default::default(), color });
                    }
                };
                glyph(&mut l, x, '❯', t.accent);
                x += 2.0 * cell.width;
                for ch in "git sta".chars() {
                    glyph(&mut l, x, ch, t.fg);
                    x += cell.width;
                }
                for ch in "tus --short".chars() {
                    glyph(&mut l, x, ch, t.ghost);
                    x += cell.width;
                }
            }
            Item::Footer => {
                let path = app.config_path().map(crate::short_path).unwrap_or_else(|| "config.toml (not saved)".into());
                let two = rect.h > small.height * 1.5;
                if two {
                    small_text(
                        &mut l,
                        small,
                        rect.x,
                        rect.y,
                        "click a colour to type its hex value",
                        t.dim.with_alpha(0.8),
                        rect.w,
                    );
                }
                small_text(
                    &mut l,
                    small,
                    rect.x,
                    rect.y + if two { small.height * 1.3 } else { 0.0 },
                    &format!("saved to {path}"),
                    t.dim.with_alpha(0.8),
                    rect.w,
                );
            }
        }
    }
    if let Some((tx, rect, text)) = field {
        let f = Rect::new(tx - 4.0 * s, rect.y + 3.0 * s, 8.0 * small.width + 8.0 * s, rect.h - 6.0 * s);
        l.quads.push(Quad::rounded(f, t.accent.with_alpha(0.8), 4.0 * s));
        l.quads.push(Quad::rounded(f.inset(line), t.surface.with_alpha(1.0), 3.0 * s));
        let end = small_text(&mut l, small, tx, mid(rect), &text, t.fg, 8.0 * small.width);
        l.quads.push(Quad::new(Rect::new(end, mid(rect), (1.5 * s).round(), small.height), t.accent));
    }
    vec![l]
}
