//! The command palette overlay (⌘⇧P, FEATURES §9). One layout function serves hit-testing
//! and drawing.

use tb_app::palette::Item;
use tb_app::{App, Hit, Overlay};
use tb_scene::{Layer, Panel, Quad, Rect};

use crate::find::draw_field;
use crate::{Tones, Window, small_text, width};

pub(crate) enum Row {
    Group(String, Rect),
    Entry(usize, Rect),
}

pub(crate) struct PalLayout {
    pub panel: Rect,
    pub field: Rect,
    pub stage: Option<Rect>,
    pub rows: Vec<Row>,
    pub foot: Rect,
    pub items: Vec<Item>,
    pub more_above: bool,
    pub more_below: bool,
}

pub(crate) fn layout(app: &App, workspace: Rect, w: &Window) -> Option<PalLayout> {
    let Some(Overlay::Palette(p)) = &app.overlay else { return None };
    let (s, m) = (w.scale, w.small);
    let items = app.palette_list();
    let pw = (640.0 * s).min(workspace.w - 32.0 * s).round();
    let pad = (12.0 * s).round();
    let row_h = (m.height + 10.0 * s).round();
    let grouped = p.stage.is_none() && p.field.text().is_empty();
    // Display rows: group headers (only with an empty filter, at the root) and entries.
    let mut disp: Vec<(Option<&str>, usize)> = Vec::new();
    let mut last = "";
    for (i, it) in items.iter().enumerate() {
        if grouped && it.grp != last {
            last = &it.grp;
            disp.push((Some(&it.grp), i));
        }
        disp.push((None, i));
    }
    let stage_h = if p.stage.is_some() { row_h } else { 0.0 };
    let chrome = 2.0 * pad + row_h + 8.0 * s + stage_h + row_h;
    let max_rows = (((workspace.h * 0.8) - chrome) / row_h).floor().max(3.0) as usize;
    let shown = disp.len().min(max_rows).max(1);
    // Keep the selected entry in view.
    let sel_at = disp.iter().position(|(g, i)| g.is_none() && *i == p.sel).unwrap_or(0);
    let first = sel_at.saturating_sub(shown - 1).min(disp.len().saturating_sub(shown));
    let ph = (chrome + shown as f32 * row_h).round();
    let panel = Rect::new(workspace.x + ((workspace.w - pw) / 2.0).round(), workspace.y + (36.0 * s).round(), pw, ph);
    let field = Rect::new(panel.x + pad, panel.y + pad, panel.w - 2.0 * pad, row_h);
    let mut y = field.y + row_h + 8.0 * s;
    let stage = p.stage.is_some().then(|| {
        let r = Rect::new(panel.x + pad, y, panel.w - 2.0 * pad, row_h);
        y += row_h;
        r
    });
    let mut rows = Vec::new();
    for (g, i) in disp.iter().skip(first).take(shown) {
        let r = Rect::new(panel.x + 4.0 * s, y, panel.w - 8.0 * s, row_h);
        rows.push(match g {
            Some(name) => Row::Group(name.to_string(), r),
            None => Row::Entry(*i, r),
        });
        y += row_h;
    }
    let foot = Rect::new(panel.x + pad, panel.y + panel.h - pad - row_h + 4.0 * s, panel.w - 2.0 * pad, row_h);
    let more_below = first + shown < disp.len();
    Some(PalLayout { panel, field, stage, rows, foot, items, more_above: first > 0, more_below })
}

pub(crate) fn hits(l: &PalLayout, window: Rect, out: &mut Vec<(Rect, Hit)>) {
    out.push((window, Hit::PalBackdrop));
    out.push((l.panel, Hit::PalPanel));
    for r in &l.rows {
        if let Row::Entry(i, rect) = r {
            out.push((*rect, Hit::Pal(*i)));
        }
    }
}

pub(crate) fn draw(app: &App, l: &PalLayout, t: &Tones, w: &Window) -> Vec<Layer> {
    let Some(Overlay::Palette(p)) = &app.overlay else { return Vec::new() };
    let (s, m) = (w.scale, w.small);
    let mut back = Layer::default();
    let mut panel = Panel::new(l.panel, 10.0 * s, t.k.tint, t.k.opacity.max(0.92));
    panel.backdrop = true;
    panel.border = t.line;
    panel.border_width = (1.0 * s).round().max(1.0);
    back.panels.push(panel);
    let mut fg = Layer { clip: Some(l.panel), ..Default::default() };
    let placeholder = if p.stage.is_some() { "filter…" } else { "type a command…" };
    draw_field(&mut fg, l.field, &p.field, placeholder, true, false, m, s, t);
    if let (Some(r), Some(st)) = (l.stage, &p.stage) {
        let ty = r.y + ((r.h - m.height) / 2.0).round();
        let x = small_text(&mut fg, m, r.x + 6.0 * s, ty, "‹ ", t.accent, 3.0 * m.width);
        small_text(&mut fg, m, x, ty, &st.title, t.fg, r.w);
        let back_hint = "⌫ back";
        let bw = width(back_hint) as f32 * m.width;
        small_text(&mut fg, m, r.x + r.w - bw - 6.0 * s, ty, back_hint, t.dim, bw + m.width);
    }
    for row in &l.rows {
        match row {
            Row::Group(name, r) => {
                let ty = r.y + ((r.h - m.height) / 2.0).round();
                small_text(&mut fg, m, r.x + 8.0 * s, ty, &name.to_uppercase(), t.dim, r.w);
            }
            Row::Entry(i, r) => {
                let it = &l.items[*i];
                if *i == p.sel {
                    fg.quads.push(Quad::rounded(*r, t.accent.with_alpha(0.22), 6.0 * s));
                }
                let ty = r.y + ((r.h - m.height) / 2.0).round();
                let right = r.x + r.w - 10.0 * s;
                let kw = width(&it.key) as f32 * m.width;
                if !it.key.is_empty() {
                    small_text(&mut fg, m, right - kw, ty, &it.key, t.accent, kw + m.width);
                }
                // With a filter, results from one list: say where each comes from.
                let tag = if !p.field.text().is_empty() && p.stage.is_none() { it.src.as_str() } else { "" };
                let tw = if tag.is_empty() { 0.0 } else { (width(tag) as f32 + 2.0) * m.width };
                if !tag.is_empty() {
                    small_text(&mut fg, m, right - kw - tw, ty, tag, t.dim, tw);
                }
                let room = right - kw - tw - r.x - 16.0 * s;
                let x = small_text(&mut fg, m, r.x + 8.0 * s, ty, &it.label, t.fg, room);
                if !it.hint.is_empty() && room - (x - r.x) > 6.0 * m.width {
                    small_text(&mut fg, m, x + 2.0 * m.width, ty, &it.hint, t.dim, room - (x - r.x) - 2.0 * m.width);
                }
            }
        }
    }
    if l.items.is_empty() {
        let r = l.field;
        let y = r.y + r.h + 8.0 * s + if l.stage.is_some() { r.h } else { 0.0 };
        let note = p.stage.as_ref().and_then(|st| st.note.clone()).unwrap_or_else(|| "no matches".into());
        small_text(&mut fg, m, l.panel.x + 20.0 * s, y, &note, t.dim, l.panel.w);
    }
    let foot = format!(
        "↑↓ move · ↩ {} · {}{}",
        if l.items.get(p.sel).is_some_and(|i| matches!(i.then, tb_app::palette::Then::Next(_))) {
            "open"
        } else {
            "run"
        },
        if p.stage.is_some() { "esc / ⌫ back" } else { "esc close" },
        if l.more_above || l.more_below { " · more ↕" } else { "" }
    );
    small_text(&mut fg, m, l.foot.x, l.foot.y, &foot, t.dim, l.foot.w);
    vec![back, fg]
}
