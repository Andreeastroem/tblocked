//! Search all panes (⌘⇧F, FEATURES §4): an overlay over the workspace with a query field
//! and results grouped by pane (tab · pane number, title, cwd, count, the first matching
//! lines). One layout function serves hit-testing and drawing.

use tb_app::{AllItem, AllPart, AllSearch, App, Hit};
use tb_scene::{CellMetrics, Layer, Panel, Quad, Rect};

use crate::find::{draw_control, draw_field};
use crate::{Tones, Window, small_text, width};

pub(crate) struct AllLayout {
    pub panel: Rect,
    pub field: Rect,
    pub case: Rect,
    pub regex: Rect,
    pub count: (f32, f32),
    /// Visible result rows: (item index, rect).
    pub rows: Vec<(usize, Rect)>,
    pub more_below: bool,
}

pub(crate) fn layout(st: &AllSearch, workspace: Rect, w: &Window) -> AllLayout {
    let s = w.scale;
    let m = w.small;
    let pw = (760.0 * s).min(workspace.w - 32.0 * s).round();
    let pad = (12.0 * s).round();
    let row_h = (m.height + 10.0 * s).round();
    let items = st.items();
    let max_rows = (((workspace.h * 0.72) - 3.0 * row_h) / row_h).floor().max(3.0) as usize;
    let shown = items.len().min(max_rows).max(1);
    let ph = pad * 2.0 + row_h + 8.0 * s + shown as f32 * row_h + row_h;
    let panel =
        Rect::new(workspace.x + ((workspace.w - pw) / 2.0).round(), workspace.y + (36.0 * s).round(), pw, ph.round());
    let bw = (width("Aa") as f32 * m.width + 14.0 * s).round();
    let regex = Rect::new(panel.x + panel.w - pad - bw, panel.y + pad, bw, row_h);
    let case = Rect::new(regex.x - bw - 4.0 * s, regex.y, bw, row_h);
    let count_w = 22.0 * m.width;
    let field = Rect::new(panel.x + pad, panel.y + pad, case.x - 8.0 * s - count_w - panel.x - pad, row_h);
    let count = (field.x + field.w + 8.0 * s, field.y + ((row_h - m.height) / 2.0).round());
    // Keep the selection in view.
    let first = st.selected.saturating_sub(shown - 1);
    let mut rows = Vec::new();
    let mut y = field.y + row_h + 8.0 * s;
    for i in first..items.len().min(first + shown) {
        rows.push((i, Rect::new(panel.x + 4.0 * s, y, panel.w - 8.0 * s, row_h)));
        y += row_h;
    }
    AllLayout { panel, field, case, regex, count, rows, more_below: first + shown < items.len() }
}

pub(crate) fn hits(l: &AllLayout, window: Rect, out: &mut Vec<(Rect, Hit)>) {
    out.push((window, Hit::AllBackdrop));
    out.push((l.panel, Hit::All(AllPart::Panel)));
    out.push((l.field, Hit::All(AllPart::Field)));
    out.push((l.case, Hit::All(AllPart::Case)));
    out.push((l.regex, Hit::All(AllPart::Regex)));
    for (i, r) in &l.rows {
        out.push((*r, Hit::All(AllPart::Item(*i))));
    }
}

/// "tab 2 · 3": the tab and pane number of a pane.
fn place(app: &App, pane: u64) -> String {
    for (ti, t) in app.tabs.iter().enumerate() {
        if let Some(n) = t.tree.leaves().iter().position(|&p| p == pane) {
            return format!("tab {} · {}", ti + 1, n + 1);
        }
    }
    String::new()
}

pub(crate) fn draw(app: &App, st: &AllSearch, l: &AllLayout, t: &Tones, m: CellMetrics, s: f32) -> Vec<Layer> {
    let mut back = Layer::default();
    let mut panel = Panel::new(l.panel, 10.0 * s, t.k.tint, t.k.opacity.max(0.9));
    panel.backdrop = true;
    panel.border = t.line;
    panel.border_width = (1.0 * s).round().max(1.0);
    back.panels.push(panel);
    let mut fg = Layer { clip: Some(l.panel), ..Default::default() };
    draw_field(
        &mut fg,
        l.field,
        &st.field,
        "search every terminal pane: blocks, commands, titles, directories",
        true,
        st.error.is_some(),
        m,
        s,
        t,
    );
    draw_control(&mut fg, l.case, "Aa", st.case, app.pointer, m, s, t);
    draw_control(&mut fg, l.regex, ".*", st.regex, app.pointer, m, s, t);
    let count = if let Some(e) = &st.error {
        format!("invalid regex: {e}")
    } else if st.field.text().is_empty() {
        String::new()
    } else if !st.done {
        "searching…".into()
    } else {
        let n = st.groups.len();
        format!("{} matches in {n} pane{}", st.total(), if n == 1 { "" } else { "s" })
    };
    small_text(
        &mut fg,
        m,
        l.count.0,
        l.count.1,
        &count,
        if st.error.is_some() { t.err } else { t.dim },
        22.0 * m.width,
    );
    let items = st.items();
    let focused = app.focused_id();
    let q = tb_term::search::Query { text: st.field.text().to_string(), case: st.case, regex: st.regex };
    let matcher = tb_term::search::Matcher::new(&q).ok().flatten();
    for (i, r) in &l.rows {
        let ty = r.y + ((r.h - m.height) / 2.0).round();
        if *i == st.selected {
            fg.quads.push(Quad::rounded(*r, t.accent.with_alpha(0.22), 6.0 * s));
        } else if crate::contains(*r, app.pointer.0, app.pointer.1) {
            fg.quads.push(Quad::rounded(*r, t.hover, 6.0 * s));
        }
        let right = r.x + r.w - 10.0 * s;
        match items[*i] {
            AllItem::Pane(g) => {
                let group = &st.groups[g];
                let p = app.panes.get(&group.pane);
                let title = p.and_then(|p| p.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "zsh".into());
                let cwd = p.and_then(|p| p.cwd.as_deref()).map(crate::short_path).unwrap_or_default();
                let cnt = if group.count > 0 {
                    format!("{} match{}", group.count, if group.count == 1 { "" } else { "es" })
                } else {
                    "title/cwd match".into()
                };
                let cw = width(&cnt) as f32 * m.width;
                let mut x =
                    small_text(&mut fg, m, r.x + 8.0 * s, ty, &place(app, group.pane), t.accent, 12.0 * m.width);
                x = small_text(&mut fg, m, x + m.width, ty, &title, t.fg, right - cw - x);
                x = small_text(&mut fg, m, x + m.width, ty, &cwd, t.dim, right - cw - x - m.width);
                if group.pane == focused {
                    small_text(&mut fg, m, x + m.width, ty, "this pane", t.ok, right - cw - x);
                }
                small_text(&mut fg, m, right - cw, ty, &cnt, t.warn, cw + m.width);
            }
            AllItem::Line(g, li) => {
                let line = &st.groups[g].lines[li];
                let cmd: String = line.command.lines().next().unwrap_or("").chars().take(24).collect();
                let x = small_text(&mut fg, m, r.x + 24.0 * s, ty, &cmd, t.dim, 26.0 * m.width);
                let x = small_text(&mut fg, m, x.max(r.x + 24.0 * s + 26.0 * m.width), ty, "│ ", t.line, 2.0 * m.width);
                let text = line.text.lines().next().unwrap_or("").trim_start();
                if let Some(mt) = &matcher {
                    mt.find_cells(text, |a, b| {
                        let (x0, x1) = (x + a as f32 * m.width, (x + b as f32 * m.width).min(right));
                        if x1 > x0 {
                            fg.quads.push(Quad::rounded(
                                Rect::new(x0, ty, x1 - x0, m.height),
                                t.warn.with_alpha(0.32),
                                2.0 * s,
                            ));
                        }
                    });
                }
                small_text(&mut fg, m, x, ty, text, t.fg, right - x);
            }
        }
    }
    let bottom = l.rows.last().map_or(l.field.y + l.field.h + 8.0 * s, |(_, r)| r.y + r.h);
    let hint = if l.more_below {
        "↑↓ more results · ↩ go to pane · Esc close"
    } else {
        "↑↓ choose · ↩ go to pane · Esc close"
    };
    let hint = if st.done && st.groups.is_empty() && !st.field.text().is_empty() {
        "no matches in any terminal pane"
    } else {
        hint
    };
    small_text(&mut fg, m, l.panel.x + 14.0 * s, bottom + 6.0 * s, hint, t.dim, l.panel.w);
    vec![back, fg]
}
