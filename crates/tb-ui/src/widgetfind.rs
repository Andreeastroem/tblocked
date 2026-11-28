//! ⌘F in widget, plugin and manager panes (FEATURES §14.3): a one-row bar at the top of the
//! pane body; the view below highlights the matches of its visible text.

use tb_app::widgets::WidgetFind;
use tb_scene::{CellMetrics, Layer, Rect};
use tb_term::search::{Matcher, Query};

use crate::find::{draw_control, draw_field};
use crate::{Tones, Window, small_text, width};

pub(crate) struct Bar {
    pub rect: Rect,
    pub field: Rect,
    pub case: Rect,
    pub regex: Rect,
    pub count: (f32, f32),
    pub prev: Rect,
    pub next: Rect,
    pub close: Rect,
}

/// Split `body` into the find bar (when open) and what is left for the view.
pub(crate) fn split(body: Rect, open: bool, w: &Window) -> (Option<Bar>, Rect) {
    if !open {
        return (None, body);
    }
    let (s, m) = (w.scale, w.small);
    let pad = (4.0 * s).round();
    let row = (m.height + 10.0 * s).round();
    let h = row + 2.0 * pad;
    let rect = Rect::new(body.x, body.y, body.w, h);
    let btn = |label: &str| ((width(label) + 2) as f32 * m.width + 4.0 * s).round();
    let mut right = body.x + body.w;
    let mut take = |wd: f32| {
        right -= wd;
        let r = Rect::new(right, body.y + pad, wd, row);
        right -= 3.0 * s;
        r
    };
    let close = take(btn("✕"));
    let next = take(btn("↓"));
    let prev = take(btn("↑"));
    let regex = take(btn(".*"));
    let case = take(btn("Aa"));
    let count_w = 14.0 * m.width;
    right -= count_w;
    let count = (right, body.y + pad + ((row - m.height) / 2.0).round());
    let field = Rect::new(body.x, body.y + pad, (right - body.x - 6.0 * s).max(4.0 * m.width), row);
    (
        Some(Bar { rect, field, case, regex, count, prev, next, close }),
        Rect::new(body.x, body.y + h, body.w, (body.h - h).max(0.0)),
    )
}

/// The matcher for the bar's query (None when empty or an invalid regex).
pub(crate) fn matcher(f: &WidgetFind) -> Option<Matcher> {
    let q = Query { text: f.field.text().to_string(), case: f.case, regex: f.regex };
    Matcher::new(&q).ok().flatten()
}

pub(crate) fn hit_ids(b: &Bar) -> Vec<(Rect, &'static str)> {
    vec![
        (b.field, "__find:field"),
        (b.case, "__find:case"),
        (b.regex, "__find:regex"),
        (b.prev, "__find:prev"),
        (b.next, "__find:next"),
        (b.close, "__find:close"),
    ]
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    b: &Bar,
    f: &WidgetFind,
    matches: usize,
    pointer: (f32, f32),
    t: &Tones,
    m: CellMetrics,
    s: f32,
) -> Layer {
    let mut l = Layer { clip: Some(b.rect), ..Default::default() };
    draw_field(&mut l, b.field, &f.field, "search this pane  (↩ next · ⇧↩ previous)", true, false, m, s, t);
    draw_control(&mut l, b.case, "Aa", f.case, pointer, m, s, t);
    draw_control(&mut l, b.regex, ".*", f.regex, pointer, m, s, t);
    draw_control(&mut l, b.prev, "↑", false, pointer, m, s, t);
    draw_control(&mut l, b.next, "↓", false, pointer, m, s, t);
    draw_control(&mut l, b.close, "✕", false, pointer, m, s, t);
    let text = if f.field.text().is_empty() {
        String::new()
    } else if matches == 0 {
        "no matches".to_string()
    } else {
        format!("{} / {matches}", f.current.min(matches - 1) + 1)
    };
    small_text(
        &mut l,
        m,
        b.count.0,
        b.count.1,
        &text,
        if matches == 0 && !f.field.text().is_empty() { t.warn } else { t.dim },
        14.0 * m.width,
    );
    l
}
