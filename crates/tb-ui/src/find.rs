//! The search bar (FEATURES §4: query, case, regex, scope, only matching, count, filters),
//! a block's line-filter strip, the pane header's filter chip, and the text field they
//! share. Each has one layout function that both hit-testing and drawing use.

use tb_app::view::{LineFilter, Scope, StatusFilter};
use tb_app::{Hit, LinePart, SearchPart, TerminalPane};
use tb_layout::PaneId;
use tb_scene::{CellMetrics, Layer, Quad, Rect};
use tb_term::{Block, Session};

use crate::list::ListCtx;
use crate::{Tones, contains, small_text, width};

/// A control: what it does, where it is, its label, whether it is on.
pub(crate) type Control<P> = (P, Rect, String, bool);

pub(crate) struct Bar {
    pub rect: Rect,
    pub field: Rect,
    pub controls: Vec<Control<SearchPart>>,
    /// Count text and its colour kind (0 = normal, 1 = dim, 2 = error).
    pub count: Option<(f32, f32, String, u8)>,
    /// The "FILTER" label position, and the summary on the right of the filter row.
    pub filter_label: Option<(f32, f32)>,
    pub summary: Option<(f32, f32, String)>,
}

fn label_w(m: CellMetrics, s: f32, label: &str) -> f32 {
    (width(label) as f32 * m.width + 14.0 * s).round()
}

/// Lay out the search bar at the top of `clip`. `screen`: the match count on a full-screen
/// app's screen (the bar then has no filter row).
pub(crate) fn bar_layout(
    pane: &TerminalPane,
    s: &Session,
    clip: Rect,
    m: CellMetrics,
    sc: f32,
    screen: Option<usize>,
) -> Bar {
    let ui = &pane.ui;
    let q = &ui.search;
    let pad = (8.0 * sc).round();
    let row_h = (m.height + 10.0 * sc).round();
    let full = screen.is_some();
    let h = pad + row_h + if full { 0.0 } else { 6.0 * sc + row_h } + pad;
    let mut rect = Rect::new(clip.x, clip.y, clip.w, h.round());
    let mut controls: Vec<Control<SearchPart>> = Vec::new();
    let gap = (4.0 * sc).round();
    let y1 = rect.y + pad;
    let bh = row_h;

    // Row 1, right to left: ✕ ↓ ↑ count.
    let mut right = rect.x + rect.w - pad - 10.0 * sc;
    for (part, label) in [(SearchPart::Close, "✕"), (SearchPart::Next, "↓"), (SearchPart::Prev, "↑")] {
        let w = label_w(m, sc, label);
        right -= w;
        controls.push((part, Rect::new(right, y1, w, bh), label.into(), false));
        right -= gap;
    }
    let count_text = if let Some(e) = &q.error {
        Some((format!("invalid regex: {e}"), 2u8))
    } else if q.field.text().is_empty() {
        None
    } else if let Some(n) = screen {
        Some((if n == 0 { "no matches on screen".to_string() } else { format!("{n} on screen") }, (n == 0) as u8))
    } else {
        match &q.results {
            None => Some(("searching…".to_string(), 1)),
            Some(r) if r.total == 0 => Some(("no matches".to_string(), 1)),
            Some(r) => {
                let cur = q.current.map_or("–".to_string(), |c| (c + 1).to_string());
                let nb = r.per_block.len();
                Some((format!("{cur} / {} in {nb} block{}", r.total, if nb == 1 { "" } else { "s" }), 0))
            }
        }
    };
    let count_w = count_text.as_ref().map_or(0.0, |(t, _)| (width(t).min(36) as f32 * m.width).round() + 8.0 * sc);
    right -= count_w;
    let count = count_text.map(|(t, k)| (right, y1 + ((bh - m.height) / 2.0).round(), t, k));

    // Row 1, left to right: field, Aa, .*, scope, only matching (dropped when narrow).
    let x0 = rect.x + pad;
    let mut toggles: Vec<Control<SearchPart>> =
        vec![(SearchPart::Case, "Aa".into(), q.case), (SearchPart::Regex, ".*".into(), q.regex)]
            .into_iter()
            .map(|(p, l, on): (SearchPart, String, bool)| (p, Rect::default(), l, on))
            .collect();
    if !full {
        for (sc_, l) in [(Scope::All, "all"), (Scope::Commands, "commands"), (Scope::Output, "output")] {
            toggles.push((SearchPart::Scope(sc_), Rect::default(), l.into(), q.scope == sc_));
        }
        toggles.push((SearchPart::Only, Rect::default(), "only matching".into(), q.only));
    }
    let min_field = 14.0 * m.width;
    // Drop optional toggles (only, then scope) until the field gets its minimum width; what
    // was dropped is behind a `⋯` button, which opens a row of its own.
    let need = |ts: &[Control<SearchPart>]| ts.iter().map(|t| label_w(m, sc, &t.2) + gap).sum::<f32>();
    let more_w = label_w(m, sc, "⋯") + gap;
    let mut dropped: Vec<Control<SearchPart>> = Vec::new();
    while toggles.len() > 2
        && right - x0 - need(&toggles) - gap - if dropped.is_empty() { 0.0 } else { more_w } < min_field
    {
        let drop_scope = matches!(toggles.last().map(|t| t.0), Some(SearchPart::Scope(_)));
        dropped.insert(0, toggles.pop().unwrap());
        if drop_scope {
            while toggles.len() > 2 {
                dropped.insert(0, toggles.pop().unwrap());
            }
        }
    }
    let field_w =
        (right - x0 - need(&toggles) - gap - if dropped.is_empty() { 0.0 } else { more_w }).max(4.0 * m.width);
    let field = Rect::new(x0, y1, field_w, bh);
    let mut x = x0 + field_w + gap;
    for (p, _, l, on) in toggles {
        let w = label_w(m, sc, &l);
        let seg = matches!(p, SearchPart::Scope(_));
        controls.push((p, Rect::new(x, y1, w, bh), l, on));
        x += w + if seg { 0.0 } else { gap };
        if matches!(p, SearchPart::Scope(Scope::Output)) {
            x += gap;
        }
    }
    // The extra row (when open) sits between the search row and the filter row.
    let mut next_y = y1 + bh + 6.0 * sc;
    if !dropped.is_empty() {
        let w = label_w(m, sc, "⋯");
        controls.push((SearchPart::More, Rect::new(x, y1, w, bh), "⋯".into(), q.more));
        if q.more {
            let mut dx = x0;
            for (p, _, l, on) in dropped {
                let w = label_w(m, sc, &l);
                let seg = matches!(p, SearchPart::Scope(_));
                controls.push((p, Rect::new(dx, next_y, w, bh), l, on));
                dx += w + if seg { 0.0 } else { gap };
                if matches!(p, SearchPart::Scope(Scope::Output)) {
                    dx += gap;
                }
            }
            next_y += bh + 6.0 * sc;
            rect.h = (rect.h + bh + 6.0 * sc).round();
        }
    }

    // Row 2: FILTER  all | ✗ failed | ✓ ok   slow > 1s   dir: …        showing X of Y · clear
    let (mut filter_label, mut summary) = (None, None);
    if !full {
        let y2 = next_y;
        let ty = y2 + ((bh - m.height) / 2.0).round();
        filter_label = Some((x0, ty));
        let mut x = x0 + (7.0 * m.width).round();
        let f = &ui.filters;
        for (st, l) in [(StatusFilter::All, "all"), (StatusFilter::Failed, "✗ failed"), (StatusFilter::Ok, "✓ ok")]
        {
            let w = label_w(m, sc, l);
            controls.push((SearchPart::Status(st), Rect::new(x, y2, w, bh), l.into(), f.status == st));
            x += w;
        }
        x += gap * 2.0;
        let w = label_w(m, sc, "slow > 1s");
        controls.push((SearchPart::Slow, Rect::new(x, y2, w, bh), "slow > 1s".into(), f.slow));
        x += w + gap * 2.0;
        let dir = match &f.cwd {
            Some(c) => format!("dir: {} ▸", crate::short_path(c)),
            None => "dir: any ▸".into(),
        };
        let w = label_w(m, sc, &dir).min((rect.x + rect.w - pad - x).max(0.0));
        controls.push((SearchPart::Dir, Rect::new(x, y2, w, bh), dir, f.cwd.is_some()));
        x += w + gap * 2.0;
        let total = s.blocks.len();
        let shown = s.blocks.iter().filter(|b| ui.visible(b)).count();
        let filtering = f.active() || ui.only_matching();
        let text = if filtering { format!("showing {shown} of {total} blocks ·") } else { format!("{total} blocks") };
        let tw = width(&text) as f32 * m.width;
        let clear_w = if filtering { label_w(m, sc, "clear") } else { 0.0 };
        let sx = rect.x + rect.w - pad - 10.0 * sc - clear_w - tw;
        if sx > x {
            summary = Some((sx, ty, text));
            if filtering {
                controls.push((SearchPart::ClearFilters, Rect::new(sx + tw, y2, clear_w, bh), "clear".into(), false));
            }
        }
    }
    Bar { rect, field, controls, count, filter_label, summary }
}

pub(crate) fn bar_hits(bar: &Bar, id: PaneId, hits: &mut Vec<(Rect, Hit)>) {
    hits.push((bar.rect, Hit::Search(id, SearchPart::Field)));
    hits.push((bar.field, Hit::Search(id, SearchPart::Field)));
    for (p, r, _, _) in &bar.controls {
        hits.push((*r, Hit::Search(id, *p)));
    }
}

/// A text field: box, text (or placeholder), caret while focused, select-all highlight.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_field(
    layer: &mut Layer,
    r: Rect,
    field: &tb_app::field::Field,
    placeholder: &str,
    focused: bool,
    error: bool,
    m: CellMetrics,
    sc: f32,
    t: &Tones,
) {
    let line = (1.0 * sc).round().max(1.0);
    let border = if error {
        t.err
    } else if focused {
        t.accent
    } else {
        t.line
    };
    layer.quads.push(Quad::rounded(r, border, 6.0 * sc));
    layer.quads.push(Quad::rounded(r.inset(line), t.k.tint, 5.0 * sc));
    let ty = r.y + ((r.h - m.height) / 2.0).round();
    let tx = r.x + 8.0 * sc;
    let x = small_text(layer, m, tx, ty, "⌕", t.dim, m.width * 2.0) + m.width * 0.5;
    let avail = r.x + r.w - x - 6.0 * sc;
    if field.text().is_empty() {
        small_text(layer, m, x, ty, placeholder, t.dim.with_alpha(0.7), avail);
    } else {
        if field.all_selected() {
            let w = (width(field.text()) as f32 * m.width).min(avail);
            layer.quads.push(Quad::rounded(
                Rect::new(x - 1.0 * sc, ty, w + 2.0 * sc, m.height),
                t.accent.with_alpha(0.3),
                3.0 * sc,
            ));
        }
        // Keep the caret in view: show the tail of long text.
        let fits = (avail / m.width).floor().max(1.0) as usize;
        let text = field.text();
        let caret = field.caret_cells();
        let skip = caret.saturating_sub(fits.saturating_sub(1));
        let shown: String = {
            let mut acc = 0;
            text.chars()
                .skip_while(|c| {
                    let w = unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0);
                    let s = acc < skip;
                    if s {
                        acc += w;
                    }
                    s
                })
                .collect()
        };
        small_text(layer, m, x, ty, &shown, t.fg, avail);
        if focused && !field.all_selected() {
            let cx = x + (caret - skip.min(caret)) as f32 * m.width;
            layer.quads.push(Quad::new(Rect::new(cx, ty, (1.5 * sc).round().max(1.0), m.height), t.cursor));
        }
    }
    if focused && field.text().is_empty() {
        layer.quads.push(Quad::new(Rect::new(x, ty, (1.5 * sc).round().max(1.0), m.height), t.cursor));
    }
}

/// A toggle or button: rounded, accent when on, hover highlight.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_control(
    layer: &mut Layer,
    r: Rect,
    label: &str,
    on: bool,
    pointer: (f32, f32),
    m: CellMetrics,
    sc: f32,
    t: &Tones,
) {
    let hovered = contains(r, pointer.0, pointer.1);
    if on {
        layer.quads.push(Quad::rounded(r, t.accent.with_alpha(0.85), 5.0 * sc));
    } else if hovered {
        layer.quads.push(Quad::rounded(r, t.hover, 5.0 * sc));
    }
    let color = if on {
        t.on_accent
    } else if hovered {
        t.fg
    } else {
        t.dim
    };
    let ty = r.y + ((r.h - m.height) / 2.0).round();
    small_text(layer, m, r.x + 7.0 * sc, ty, label, color, r.w - 7.0 * sc);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_bar(
    bar: &Bar,
    pane: &TerminalPane,
    focused: bool,
    pointer: (f32, f32),
    m: CellMetrics,
    sc: f32,
    t: &Tones,
) -> Layer {
    let mut l = Layer { clip: Some(bar.rect), ..Default::default() };
    let line = (1.0 * sc).round().max(1.0);
    l.quads.push(Quad::new(bar.rect, t.k.tint.with_alpha(0.98)));
    l.quads.push(Quad::new(Rect::new(bar.rect.x, bar.rect.y + bar.rect.h - line, bar.rect.w, line), t.line));
    let q = &pane.ui.search;
    let typing = focused && pane.ui.focus == tb_app::view::Focus::Search;
    draw_field(&mut l, bar.field, &q.field, "search blocks…  (↩ / ⇧↩)", typing, q.error.is_some(), m, sc, t);
    for (_, r, label, on) in &bar.controls {
        draw_control(&mut l, *r, label, *on, pointer, m, sc, t);
    }
    if let Some((x, y, text, k)) = &bar.count {
        let c = match k {
            0 => t.fg,
            1 => t.dim,
            _ => t.err,
        };
        small_text(&mut l, m, *x, *y, text, c, 36.0 * m.width);
    }
    if let Some((x, y)) = bar.filter_label {
        small_text(&mut l, m, x, y, "FILTER", t.dim, 7.0 * m.width);
    }
    if let Some((x, y, text)) = &bar.summary {
        small_text(&mut l, m, *x, *y, text, t.dim, bar.rect.w);
    }
    l
}

// ---------------------------------------------------------------- line-filter strip

pub(crate) struct Strip {
    pub rect: Rect,
    pub label: (f32, f32),
    pub field: Rect,
    pub controls: Vec<Control<LinePart>>,
    pub info: Option<(f32, f32, String)>,
}

pub(crate) fn strip_layout(b: &Block, lf: &LineFilter, list: Rect, y: f32, ch: f32, c: &ListCtx) -> Strip {
    let m = c.small;
    let sc = c.scale;
    let rect = Rect::new(list.x, y + 1.0 * sc, list.w, ch - 2.0 * sc);
    let bh = rect.h - 4.0 * sc;
    let by = rect.y + 2.0 * sc;
    let ty = rect.y + ((rect.h - m.height) / 2.0).round();
    let mut right = rect.x + rect.w - 4.0 * sc;
    let mut controls = Vec::new();
    let w = label_w(m, sc, "✕");
    right -= w;
    controls.push((LinePart::Close, Rect::new(right, by, w, bh), "✕".to_string(), false));
    let n = b.out.len();
    let info = if lf.field.text().is_empty() {
        format!("{n} lines")
    } else if lf.error.is_some() {
        "invalid regex".to_string()
    } else {
        format!("{} of {n} lines", lf.hits)
    };
    let iw = width(&info) as f32 * m.width + 10.0 * sc;
    right -= iw;
    let info_at = (right + 4.0 * sc, ty, info);
    for ctx in [5u8, 2, 0] {
        let l = format!("±{ctx}");
        let w = label_w(m, sc, &l);
        right -= w;
        controls.push((LinePart::Context(ctx), Rect::new(right, by, w, bh), l, lf.context == ctx));
    }
    right -= (9.0 * m.width).round();
    let label = (rect.x + 8.0 * sc, ty);
    let fx = rect.x + 8.0 * sc + (13.0 * m.width).round();
    let field = Rect::new(fx, by, (right - fx).max(6.0 * m.width), bh);
    Strip { rect, label, field, controls, info: Some(info_at) }
}

pub(crate) fn strip_hits(st: &Strip, id: PaneId, block: u64, hits: &mut Vec<(Rect, Hit)>) {
    hits.push((st.rect, Hit::LineFilter(id, block, LinePart::Field)));
    for (p, r, _, _) in &st.controls {
        hits.push((*r, Hit::LineFilter(id, block, *p)));
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_strip(
    layer: &mut Layer,
    b: &Block,
    lf: &LineFilter,
    list: Rect,
    y: f32,
    ch: f32,
    c: &ListCtx,
    focused: bool,
    pointer: (f32, f32),
    t: &Tones,
) {
    let st = strip_layout(b, lf, list, y, ch, c);
    let (m, sc) = (c.small, c.scale);
    let line = (1.0 * sc).round().max(1.0);
    layer.quads.push(Quad::rounded(st.rect, t.accent, 6.0 * sc));
    layer.quads.push(Quad::rounded(st.rect.inset(line), t.k.tint, 5.0 * sc));
    small_text(layer, m, st.label.0, st.label.1, "filter lines", t.dim, 13.0 * m.width);
    draw_field(layer, st.field, &lf.field, "text or regex…", focused, lf.error.is_some(), m, sc, t);
    if let Some((x, y, text)) = &st.info {
        small_text(layer, m, *x, *y, text, t.dim, 20.0 * m.width);
    }
    small_text(
        layer,
        m,
        st.controls.last().map_or(0.0, |c| c.1.x) - 8.0 * m.width,
        st.label.1,
        "context",
        t.dim,
        8.0 * m.width,
    );
    for (_, r, label, on) in &st.controls {
        draw_control(layer, *r, label, *on, pointer, m, sc, t);
    }
}

// ---------------------------------------------------------------- header chip

/// The remembered-filter chip (FEATURES §4): "⌕ ✗ failed · 8 hidden ✕", right-aligned at
/// `right` in the header. Returns (chip, its ✕, text).
pub(crate) fn chip_layout(
    pane: &TerminalPane,
    header: Rect,
    right: f32,
    m: CellMetrics,
    sc: f32,
) -> Option<(Rect, Rect, String)> {
    let ui = &pane.ui;
    if ui.search.open {
        return None;
    }
    let summary = ui.filter_summary()?;
    let hidden = {
        let t = pane.term();
        t.session.blocks.iter().filter(|b| !ui.filters.passes(b)).count()
    };
    let text = format!("⌕ {summary} · {hidden} hidden");
    let h = (m.height + 2.0 * sc).round();
    let y = header.y + ((header.h - h) / 2.0).round();
    let xw = (m.width * 2.0 + 6.0 * sc).round();
    let tw = (width(&text) as f32 * m.width).min(header.w * 0.4);
    let w = (tw + 16.0 * sc + xw).round();
    let r = Rect::new(right - w, y, w, h);
    Some((r, Rect::new(r.x + r.w - xw, y, xw, h), text))
}

pub(crate) fn draw_chip(
    layer: &mut Layer,
    chip: &(Rect, Rect, String),
    pointer: (f32, f32),
    m: CellMetrics,
    sc: f32,
    t: &Tones,
) {
    let (r, x, text) = chip;
    layer.quads.push(Quad::rounded(*r, t.warn.with_alpha(0.14), r.h / 2.0));
    let ty = r.y + ((r.h - m.height) / 2.0).round();
    small_text(layer, m, r.x + 8.0 * sc, ty, text, t.warn, x.x - r.x - 8.0 * sc);
    let hx = contains(*x, pointer.0, pointer.1);
    small_text(layer, m, x.x + 3.0 * sc, ty, "✕", if hx { t.fg } else { t.dim }, x.w);
}
