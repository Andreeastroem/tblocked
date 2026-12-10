//! The view-node renderer (ARCHITECTURE §11.3, §13): draws a [`ViewNode`] tree with the
//! theme's tones. Built-in widgets and plugins share it, so graphs behave the same
//! everywhere: hover on a sparkline shows a dashed crosshair, a dot on each series and a
//! tooltip with the time and each value; bars and table rows show their value on hover.

use tb_plugin::view::{Cell, Item, Series};
use tb_plugin::{Tone, ViewNode};
use tb_scene::{CellGlyph, CellMetrics, FontStyle, Layer, Quad, Rect, Rgba};
use unicode_width::UnicodeWidthStr;

use crate::{Tones, big_text, small_text};

pub(crate) struct ViewCtx<'a> {
    pub t: &'a Tones,
    pub cell: CellMetrics,
    pub small: CellMetrics,
    pub scale: f32,
    pub pointer: (f32, f32),
    /// ⌘F: highlight matches in text runs, and the current one more strongly.
    pub find: Option<&'a tb_term::search::Matcher>,
    pub find_cur: usize,
    /// The list item with this id is highlighted (the files widget's selection).
    pub selected: Option<&'a str>,
}

pub(crate) struct ViewOut {
    /// Content, then the tooltip above it. Both clipped to the area.
    pub layers: Vec<Layer>,
    /// Clickable regions: a button's id, or `"<action id>#<row>"` for a table row action.
    pub hits: Vec<(Rect, String)>,
    /// Height of the whole view, for scrolling.
    pub height: f32,
    /// With ⌘F: the start of each text run containing a match, as an offset into the view.
    pub finds: Vec<f32>,
    /// Where the highlighted list item is: offset into the view and height.
    pub selected: Option<(f32, f32)>,
}

pub(crate) fn tone_color(t: &Tones, tone: Option<Tone>) -> Rgba {
    match tone {
        None => t.fg,
        Some(Tone::Dim) => t.dim,
        Some(Tone::Accent) => t.accent,
        Some(Tone::Accent2) => t.k.accent2,
        Some(Tone::Ok) => t.ok,
        Some(Tone::Warn) => t.warn,
        Some(Tone::Err) => t.err,
    }
}

/// Draw `node` into `area`, starting `scroll` pixels down.
pub(crate) fn draw(node: &ViewNode, area: Rect, scroll: f32, c: &ViewCtx) -> ViewOut {
    let mut d = Drawer {
        c,
        area,
        layer: Layer { clip: Some(area), ..Default::default() },
        tip: Layer { clip: Some(area), ..Default::default() },
        hits: Vec::new(),
        lh: (c.small.height * 1.3).round(),
        line: (1.0 * c.scale).round().max(1.0),
        finds: Vec::new(),
        selected: None,
        origin: area.y - scroll,
    };
    let h = d.node(node, area.x, area.y - scroll, area.w);
    ViewOut { layers: vec![d.layer, d.tip], hits: d.hits, height: h, finds: d.finds, selected: d.selected }
}

struct Drawer<'a> {
    c: &'a ViewCtx<'a>,
    area: Rect,
    layer: Layer,
    tip: Layer,
    hits: Vec<(Rect, String)>,
    lh: f32,
    line: f32,
    finds: Vec<f32>,
    selected: Option<(f32, f32)>,
    /// The y of the top of the view's content (the area's top minus the scroll).
    origin: f32,
}

fn cols(s: &str) -> f32 {
    s.width() as f32
}

fn contains(r: Rect, p: (f32, f32)) -> bool {
    p.0 >= r.x && p.1 >= r.y && p.0 < r.x + r.w && p.1 < r.y + r.h
}

/// "12s ago" for a sample `age` seconds old.
/// Samples a sparkline is sized for (the built-in rings hold 120).
const SPARK_SLOTS: usize = 120;

pub(crate) fn ago(age: f64) -> String {
    if age < 0.5 {
        "now".into()
    } else if age < 90.0 {
        format!("{age:.0}s ago")
    } else {
        format!("{:.0}m ago", age / 60.0)
    }
}

pub(crate) fn fmt_value(v: f64, unit: Option<&str>) -> String {
    match unit {
        Some("B/s") => {
            const U: [&str; 4] = ["B", "KB", "MB", "GB"];
            let (mut x, mut i) = (v, 0);
            while x >= 1024.0 && i < 3 {
                x /= 1024.0;
                i += 1;
            }
            format!("{}{}/s", if i == 0 { format!("{x:.0}") } else { format!("{x:.1}") }, U[i])
        }
        Some(u) if v.abs() >= 100.0 => format!("{v:.0}{u}"),
        Some(u) => format!("{v:.1}{u}"),
        None if v.abs() >= 100.0 => format!("{v:.0}"),
        None => format!("{v:.1}"),
    }
}

impl Drawer<'_> {
    fn sw(&self) -> f32 {
        self.c.small.width
    }

    fn text(&mut self, x: f32, y: f32, s: &str, color: Rgba, max_w: f32) -> f32 {
        // ⌘F: note every run with a match (even off screen, for the count and scrolling).
        let mut spans: Vec<(u32, u32)> = Vec::new();
        if let Some(m) = self.c.find {
            m.find_spans(s, |_, a, b| spans.push((a, b)));
        }
        if !spans.is_empty() {
            let current = self.finds.len() == self.c.find_cur;
            self.finds.push(y - self.origin);
            let on_screen = !(y + self.lh < self.area.y || y > self.area.y + self.area.h);
            if on_screen {
                let sw = self.sw();
                let color = if current { self.c.t.warn.with_alpha(0.6) } else { self.c.t.warn.with_alpha(0.3) };
                for (a, b) in spans {
                    let r = Rect::new(
                        x + a as f32 * sw,
                        y + 1.0 * self.c.scale,
                        ((b - a) as f32 * sw).max(2.0),
                        self.lh - 2.0 * self.c.scale,
                    );
                    self.layer.quads.push(Quad::rounded(r, color, 2.0 * self.c.scale));
                }
            }
        }
        if y + self.lh < self.area.y || y > self.area.y + self.area.h {
            return x + cols(s) * self.sw();
        }
        small_text(
            &mut self.layer,
            self.c.small,
            x,
            y + ((self.lh - self.c.small.height) / 2.0).round(),
            s,
            color,
            max_w,
        )
    }

    fn quad(&mut self, r: Rect, color: Rgba, radius: f32) {
        self.layer.quads.push(Quad::rounded(r, color, radius));
    }

    fn natural(&self, n: &ViewNode) -> Option<f32> {
        let sw = self.sw();
        Some(match n {
            ViewNode::Text { value, size: Some(tb_plugin::view::Size::Large), .. } => cols(value) * self.c.cell.width,
            ViewNode::Text { value, .. } => cols(value) * sw,
            ViewNode::Stat { label, value, unit, .. } => {
                (cols(label) + 1.0 + cols(value) + cols(unit.as_deref().unwrap_or(""))) * sw + 12.0 * self.c.scale
            }
            ViewNode::Badge { text, .. } => (cols(text) + 2.0) * sw,
            ViewNode::Button { label, .. } => (cols(label) + 4.0) * sw,
            _ => return None,
        })
    }

    /// Draw `n` at (x, y) with width `w`; returns its height.
    fn node(&mut self, n: &ViewNode, x: f32, y: f32, w: f32) -> f32 {
        let (s, lh, t) = (self.c.scale, self.lh, self.c.t);
        match n {
            ViewNode::Col { children, gap } => {
                let g = gap.unwrap_or(4) as f32 * s;
                let mut cy = y;
                for (i, ch) in children.iter().enumerate() {
                    if i > 0 {
                        cy += g;
                    }
                    cy += self.node(ch, x, cy, w);
                }
                cy - y
            }
            ViewNode::Row { children, gap } => {
                let g = gap.unwrap_or(8) as f32 * s;
                let nat: Vec<Option<f32>> = children.iter().map(|c| self.natural(c)).collect();
                let gaps = g * children.len().saturating_sub(1) as f32;
                let fixed: f32 = nat.iter().flatten().sum();
                let flex = nat.iter().filter(|n| n.is_none()).count() as f32;
                let each = if flex > 0.0 { ((w - fixed - gaps) / flex).max(0.0) } else { 0.0 };
                let (mut cx, mut h) = (x, 0.0f32);
                for (c, nw) in children.iter().zip(nat) {
                    let cw = nw.unwrap_or(each);
                    h = h.max(self.node(c, cx, y, cw));
                    cx += cw + g;
                }
                h
            }
            ViewNode::Text { value, tone, size } => {
                let color = tone_color(t, *tone);
                match size {
                    Some(tb_plugin::view::Size::Large) => {
                        let ch = (self.c.cell.height * 1.25).round();
                        if y + ch >= self.area.y && y <= self.area.y + self.area.h {
                            big_text(
                                &mut self.layer,
                                self.c.cell,
                                x,
                                y + ((ch - self.c.cell.height) / 2.0).round(),
                                value,
                                color,
                            );
                        }
                        ch
                    }
                    Some(tb_plugin::view::Size::Small) => {
                        self.text(x, y, value, tone_color(t, tone.or(Some(Tone::Dim))), w);
                        lh
                    }
                    _ => {
                        self.text(x, y, value, color, w);
                        lh
                    }
                }
            }
            ViewNode::Stat { label, value, unit, tone } => {
                let x2 = self.text(x, y, label, t.dim, w);
                let v = format!("{value}{}", unit.as_deref().unwrap_or(""));
                self.text(x2 + self.sw(), y, &v, tone_color(t, *tone), (x + w - x2 - self.sw()).max(0.0));
                lh
            }
            ViewNode::Bar { value, max, label, tone } => self.bar(*value, *max, label.as_deref(), *tone, x, y, w),
            ViewNode::Sparkline { series, unit, step, x: xl, max } => {
                self.sparkline(series, unit.as_deref(), *step, xl.as_deref(), *max, x, y, w)
            }
            ViewNode::Table { columns, rows, actions } => self.table(columns, rows, actions.as_deref(), x, y, w),
            ViewNode::List { items } => self.list(items, x, y, w),
            ViewNode::Badge { text, tone } => {
                let bw = (cols(text) + 2.0) * self.sw();
                let color = tone_color(t, tone.or(Some(Tone::Accent)));
                self.quad(Rect::new(x, y + 1.0 * s, bw, lh - 2.0 * s), color.with_alpha(0.18), 4.0 * s);
                self.text(x + self.sw(), y, text, color, bw);
                lh
            }
            ViewNode::Button { id, label } => {
                let bw = (cols(label) + 4.0) * self.sw();
                let r = Rect::new(x, y, bw.min(w.max(bw)), lh);
                let hot = contains(r, self.c.pointer);
                self.quad(r, if hot { t.accent.with_alpha(0.35) } else { t.hover }, 5.0 * s);
                self.text(x + 2.0 * self.sw(), y, label, if hot { t.fg } else { t.accent }, bw);
                self.hits.push((r, id.clone()));
                lh
            }
            ViewNode::Divider {} => {
                let h = (lh * 0.6).round();
                self.quad(Rect::new(x, y + (h / 2.0).round(), w, self.line), t.line, 0.0);
                h
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bar(&mut self, value: f64, max: f64, label: Option<&str>, tone: Option<Tone>, x: f32, y: f32, w: f32) -> f32 {
        let (s, lh, t) = (self.c.scale, self.lh, self.c.t);
        let sw = self.sw();
        let lw = label.map(|l| (cols(l).min(9.0) + 1.0) * sw).unwrap_or(0.0);
        let pct = if max > 0.0 { (value / max).clamp(0.0, 1.0) } else { 0.0 };
        let right = format!("{:.0}%", pct * 100.0);
        let rw = 5.0 * sw;
        if let Some(l) = label {
            self.text(x, y, l, t.dim, lw);
        }
        let tw = (w - lw - rw).max(0.0);
        let th = (lh * 0.38).round().max(3.0 * s);
        let track = Rect::new(x + lw, y + ((lh - th) / 2.0).round(), tw, th);
        self.quad(track, t.faint, th / 2.0);
        if pct > 0.0 {
            self.quad(
                Rect::new(track.x, track.y, (track.w * pct as f32).max(th), th),
                tone_color(t, tone.or(Some(Tone::Accent))),
                th / 2.0,
            );
        }
        self.text(x + lw + tw + sw, y, &right, t.dim, rw);
        let row = Rect::new(x, y, w, lh);
        if contains(row, self.c.pointer) && contains(self.area, self.c.pointer) {
            let tip = format!("{}{value:.1} / {max:.1}", label.map(|l| format!("{l}: ")).unwrap_or_default());
            self.tooltip(&[(tip, t.fg)], self.c.pointer);
        }
        lh
    }

    #[allow(clippy::too_many_arguments)]
    fn sparkline(
        &mut self,
        series: &[Series],
        unit: Option<&str>,
        step: Option<f64>,
        xl: Option<&[String]>,
        max: Option<f64>,
        x: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let (s, t) = (self.c.scale, self.c.t);
        let h = (self.lh * 4.0).round();
        let r = Rect::new(x, y, w, h);
        self.quad(r, t.faint, 4.0 * s);
        let n = series.iter().map(|s| s.values.len()).max().unwrap_or(0);
        if n == 0 {
            return h;
        }
        let top =
            max.unwrap_or_else(|| series.iter().flat_map(|s| s.values.iter().copied()).fold(0.0, f64::max)).max(1e-9);
        // A sample is always the same width (as if the ring were full): a young series fills
        // from the right and the left stays empty, instead of a few fat bars.
        let slot = (w / n.max(SPARK_SLOTS) as f32).max(1.0);
        let inner = h - 2.0 * s;
        let height_of = |v: f64| ((v / top).clamp(0.0, 1.0) as f32 * inner).max(if v > 0.0 { 1.0 } else { 0.0 });
        // Samples are right-aligned: the newest is at the right edge.
        let x0 = x + w - slot * n as f32;
        for sr in series {
            let color = tone_color(t, sr.tone.or(Some(Tone::Accent)));
            let off = n - sr.values.len();
            for (i, v) in sr.values.iter().enumerate() {
                let bh = height_of(*v);
                if bh > 0.0 {
                    let bx = x0 + (off + i) as f32 * slot;
                    self.quad(
                        Rect::new(bx, y + h - s - bh, slot.max(1.0) - if slot > 3.0 { 1.0 } else { 0.0 }, bh),
                        color.with_alpha(if series.len() > 1 { 0.55 } else { 0.7 }),
                        0.0,
                    );
                }
            }
        }
        let p = self.c.pointer;
        if contains(r, p) && contains(self.area, p) && p.0 >= x0 {
            let idx = (((p.0 - x0) / slot) as usize).min(n - 1);
            let cx = x0 + (idx as f32 + 0.5) * slot;
            // dashed crosshair
            let mut dy = y;
            while dy < y + h {
                self.tip.quads.push(Quad::new(
                    Rect::new(cx - 0.5 * s, dy, self.line, (3.0 * s).min(y + h - dy)),
                    t.fg.with_alpha(0.7),
                ));
                dy += 6.0 * s;
            }
            let mut lines = vec![(
                match xl.and_then(|l| l.get(idx)) {
                    Some(label) => label.clone(),
                    None => step.map(|st| ago((n - 1 - idx) as f64 * st)).unwrap_or_else(|| format!("#{idx}")),
                },
                t.dim,
            )];
            for sr in series {
                let off = n - sr.values.len();
                let Some(v) = idx.checked_sub(off).and_then(|i| sr.values.get(i)) else { continue };
                let color = tone_color(t, sr.tone.or(Some(Tone::Accent)));
                let d = 5.0 * s;
                self.tip.quads.push(Quad::rounded(
                    Rect::new(cx - d / 2.0, y + h - s - height_of(*v) - d / 2.0, d, d),
                    color,
                    d / 2.0,
                ));
                lines.push((format!("{}: {}", sr.name, fmt_value(*v, unit)), color));
            }
            self.tooltip(&lines, p);
        }
        h
    }

    fn table(
        &mut self,
        columns: &[String],
        rows: &[Vec<Cell>],
        actions: Option<&[tb_plugin::view::Action]>,
        x: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let (s, lh, t) = (self.c.scale, self.lh, self.c.t);
        let sw = self.sw();
        let text_of = |c: &Cell| match c {
            Cell::Plain(s) => s.clone(),
            Cell::Toned { text, .. } => text.clone(),
        };
        let aw = actions.map(|a| a.iter().map(|a| cols(&a.label) + 2.0).sum::<f32>() * sw).unwrap_or(0.0);
        let gap = 2.0 * sw;
        let natural = |i: usize| -> f32 {
            let m = rows.iter().filter_map(|r| r.get(i)).map(|c| cols(&text_of(c))).fold(cols(&columns[i]), f32::max);
            m.clamp(3.0, 28.0) * sw
        };
        // Columns shown (their index in the view, for sort clicks). A `pid` column is only
        // shown when the others still have their room.
        let mut keep: Vec<usize> = (0..columns.len()).collect();
        let fits = |keep: &[usize]| {
            let first = keep.first().map_or(0.0, |_| 6.0 * sw);
            let rest: f32 = keep.iter().skip(1).map(|&i| natural(i)).sum();
            first + rest + gap * keep.len().saturating_sub(1) as f32 <= (w - aw).max(0.0)
        };
        while keep.len() > 1 && !fits(&keep) {
            match keep.iter().rposition(|&i| columns[i] == "pid") {
                Some(p) => {
                    keep.remove(p);
                }
                None => break,
            }
        }
        let mut widths: Vec<f32> = keep.iter().map(|&i| natural(i)).collect();
        let avail = (w - aw - gap * keep.len().saturating_sub(1) as f32).max(0.0);
        let sum: f32 = widths.iter().sum();
        if sum > avail && sum > 0.0 {
            // Numbers keep their width; the first column (the name) gives way first, down to
            // 6 cells, and only then do the others shrink together.
            let min0 = (6.0 * sw).min(widths[0]);
            let take = (sum - avail).min(widths[0] - min0);
            widths[0] -= take;
            let rest: f32 = widths.iter().sum();
            if rest > avail && rest > 0.0 {
                for cw in &mut widths {
                    *cw *= avail / rest;
                }
            }
        } else if sum < avail && keep.len() > 1 && widths[0] >= 10.0 * sw {
            // A table led by a wide name column (processes) gives it the slack so the numbers
            // stay together at the right; a table of short columns stays compact.
            widths[0] += avail - sum;
        }
        let mut cy = y;
        let mut cx = x;
        for (n, &i) in keep.iter().enumerate() {
            let r = Rect::new(cx, cy, widths[n] + gap, lh);
            let hot = contains(r, self.c.pointer) && contains(self.area, self.c.pointer);
            self.text(cx, cy, &columns[i], if hot { t.fg } else { t.dim }, widths[n]);
            // Clicking a header sorts by it (the host handles `__sort#<column>`).
            self.hits.push((r, format!("__sort#{i}")));
            cx += widths[n] + gap;
        }
        cy += lh;
        self.quad(Rect::new(x, cy, w, self.line), t.line, 0.0);
        cy += 3.0 * s;
        for (ri, row) in rows.iter().enumerate() {
            let rr = Rect::new(x, cy, w, lh);
            if contains(rr, self.c.pointer) && contains(self.area, self.c.pointer) {
                self.quad(rr, t.hover, 3.0 * s);
            }
            let mut cx = x;
            for (n, &i) in keep.iter().enumerate() {
                if let Some(cell) = row.get(i) {
                    let (txt, tone) = match cell {
                        Cell::Plain(s) => (s.as_str(), None),
                        Cell::Toned { text, tone } => (text.as_str(), *tone),
                    };
                    self.text(cx, cy, txt, tone_color(t, tone), widths[n]);
                }
                cx += widths[n] + gap;
            }
            if let Some(acts) = actions {
                let mut ax = x + w - aw;
                for a in acts {
                    let bw = (cols(&a.label) + 2.0) * sw;
                    let r = Rect::new(ax, cy, bw, lh);
                    let hot = contains(r, self.c.pointer);
                    self.text(ax + sw, cy, &a.label, if hot { t.fg } else { t.accent }, bw);
                    self.hits.push((r, format!("{}#{ri}", a.id)));
                    ax += bw;
                }
            }
            cy += lh;
        }
        cy - y
    }

    fn list(&mut self, items: &[Item], x: f32, y: f32, w: f32) -> f32 {
        let (s, lh, t) = (self.c.scale, self.lh, self.c.t);
        let mut cy = y;
        for it in items {
            let h = if it.subtitle.is_some() { lh * 2.0 } else { lh } + 4.0 * s;
            let r = Rect::new(x, cy, w, h);
            let hot = it.id.is_some() && contains(r, self.c.pointer);
            let sel = it.id.is_some() && it.id.as_deref() == self.c.selected;
            if sel {
                self.selected = Some((cy - self.origin, h));
                self.quad(r, t.accent.with_alpha(if hot { 0.3 } else { 0.22 }), 4.0 * s);
            } else if hot {
                self.quad(r, t.hover, 4.0 * s);
            }
            let bw = it.badge.as_deref().map(|b| (cols(b) + 2.0) * self.sw()).unwrap_or(0.0);
            self.text(x + 4.0 * s, cy + 2.0 * s, &it.title, t.fg, w - bw - 8.0 * s);
            if let Some(b) = &it.badge {
                let br = Rect::new(x + w - bw - 4.0 * s, cy + 3.0 * s, bw, lh - 2.0 * s);
                self.quad(br, t.accent.with_alpha(0.18), 4.0 * s);
                self.text(br.x + self.sw(), cy + 2.0 * s, b, t.accent, bw);
            }
            if let Some(sub) = &it.subtitle {
                self.text(x + 4.0 * s, cy + 2.0 * s + lh, sub, t.dim, w - 8.0 * s);
            }
            if let Some(id) = &it.id {
                self.hits.push((r, id.clone()));
            }
            cy += h;
        }
        cy - y
    }

    /// A small box near the pointer, kept inside the area.
    fn tooltip(&mut self, lines: &[(String, Rgba)], at: (f32, f32)) {
        let (s, t) = (self.c.scale, self.c.t);
        let sw = self.sw();
        let tw = lines.iter().map(|(l, _)| cols(l)).fold(0.0, f32::max) * sw + 12.0 * s;
        let th = lines.len() as f32 * self.lh + 8.0 * s;
        let a = self.area;
        let mut x = at.0 + 12.0 * s;
        if x + tw > a.x + a.w {
            x = at.0 - tw - 12.0 * s;
        }
        let x = x.clamp(a.x, (a.x + a.w - tw).max(a.x));
        let y = (at.1 - th - 8.0 * s).max(a.y).min((a.y + a.h - th).max(a.y));
        self.tip.quads.push(Quad::rounded(Rect::new(x, y, tw, th), t.surface, 6.0 * s));
        self.tip.quads.push(Quad::rounded(Rect::new(x, y, tw, th), t.line.with_alpha(0.0), 6.0 * s));
        for (i, (l, color)) in lines.iter().enumerate() {
            let ly = y + 4.0 * s + i as f32 * self.lh + ((self.lh - self.c.small.height) / 2.0).round();
            let mut gx = x + 6.0 * s;
            for ch in l.chars() {
                if ch != ' ' {
                    self.tip.glyphs.push(CellGlyph { x: gx, y: ly, ch, style: FontStyle::SMALL, color: *color });
                }
                gx += sw;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tb_plugin::view::Series;

    fn tones() -> Tones {
        let theme = tb_config::preset("glass night").unwrap();
        let k = tb_config::Tokens::derive(&theme);
        Tones {
            fg: k.fg,
            dim: k.fg_dim,
            faint: k.ink.with_alpha(0.08),
            ghost: k.ghost,
            chrome: k.chrome,
            accent: k.accent,
            on_accent: k.on_accent,
            ok: k.ok,
            err: k.err,
            warn: k.warn,
            bg: k.fg,
            cursor: k.fg,
            surface: k.surface,
            ink: k.ink,
            hover: k.hover,
            line: k.line,
            k,
        }
    }

    fn ctx<'a>(t: &'a Tones, pointer: (f32, f32)) -> ViewCtx<'a> {
        ViewCtx {
            t,
            cell: CellMetrics { width: 16.0, height: 32.0 },
            small: CellMetrics { width: 14.0, height: 28.0 },
            scale: 2.0,
            pointer,
            find: None,
            find_cur: 0,
            selected: None,
        }
    }

    fn spark() -> ViewNode {
        ViewNode::Sparkline {
            series: vec![Series { name: "cpu".into(), values: (0..60).map(|i| i as f64).collect(), tone: None }],
            unit: Some("%".into()),
            step: Some(1.0),
            x: None,
            max: Some(100.0),
        }
    }

    #[test]
    fn height_adds_up_and_hits_are_collected() {
        let t = tones();
        let v = ViewNode::Col {
            gap: None,
            children: vec![spark(), ViewNode::Button { id: "go".into(), label: "Go".into() }],
        };
        let out = draw(&v, Rect::new(0.0, 0.0, 600.0, 400.0), 0.0, &ctx(&t, (-1.0, -1.0)));
        assert!(out.height > 4.0 * 36.0);
        assert_eq!(out.hits.len(), 1);
        assert_eq!(out.hits[0].1, "go");
    }

    #[test]
    fn sparkline_hover_shows_crosshair_and_tooltip() {
        let t = tones();
        let area = Rect::new(0.0, 0.0, 600.0, 400.0);
        let quiet = draw(&spark(), area, 0.0, &ctx(&t, (-1.0, -1.0)));
        assert!(quiet.layers[1].quads.is_empty() && quiet.layers[1].glyphs.is_empty());
        let hot = draw(&spark(), area, 0.0, &ctx(&t, (599.0, 40.0)));
        assert!(!hot.layers[1].quads.is_empty());
        let text: String = hot.layers[1].glyphs.iter().map(|g| g.ch).collect();
        assert!(text.contains("now") && text.contains("cpu:59.0%"), "{text}");
    }

    #[test]
    fn formats() {
        assert_eq!(ago(0.0), "now");
        assert_eq!(ago(12.0), "12s ago");
        assert_eq!(ago(300.0), "5m ago");
        assert_eq!(fmt_value(1536.0, Some("B/s")), "1.5KB/s");
        assert_eq!(fmt_value(42.04, Some("%")), "42.0%");
    }

    #[test]
    fn row_gives_fixed_children_their_width_and_clips_inside_area() {
        let t = tones();
        let v = ViewNode::Row {
            gap: None,
            children: vec![
                ViewNode::Badge { text: "ok".into(), tone: None },
                ViewNode::Bar { value: 5.0, max: 10.0, label: None, tone: None },
            ],
        };
        let area = Rect::new(10.0, 10.0, 300.0, 100.0);
        let out = draw(&v, area, 0.0, &ctx(&t, (-1.0, -1.0)));
        assert!(out.layers[0].quads.iter().all(|q| q.rect.x + q.rect.w <= area.x + area.w + 0.5));
    }
}
