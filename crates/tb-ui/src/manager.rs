//! The plugin manager pane's chrome: the plugin list (a column, or a strip of chips in a
//! narrow pane) and the tab strip. The selected tab's body is an ordinary widget view drawn
//! into `content`. One geometry function serves hit-testing and drawing.

use tb_app::manager::{Dot, MgrItem, MgrTab};
use tb_scene::{CellMetrics, Layer, Quad, Rect};

use crate::{Tones, Window, small_text, width};

pub(crate) struct MgrGeom {
    pub list: Vec<(Rect, usize)>,
    pub tabs: Vec<(Rect, MgrTab)>,
    pub content: Rect,
    /// The list column's background, when there is one.
    pub side: Option<Rect>,
    pub foot: Option<Rect>,
    pub strip: bool,
}

pub(crate) fn geom(body: Rect, items: &[MgrItem], w: &Window) -> MgrGeom {
    let (s, m) = (w.scale, w.small);
    let row_h = (m.height + 10.0 * s).round();
    let gap = (8.0 * s).round();
    let strip = body.w < 64.0 * m.width;
    let mut list = Vec::new();
    let mut tabs = Vec::new();
    let (tab_x, tab_y, content_x, side, foot);
    if strip {
        // One row of chips across the top, then the tabs.
        let mut x = body.x;
        for (i, it) in items.iter().enumerate() {
            let cw = ((width(&it.name) + 4) as f32 * m.width).round();
            if x + cw > body.x + body.w {
                break;
            }
            list.push((Rect::new(x, body.y, cw, row_h), i));
            x += cw + 4.0 * s;
        }
        tab_x = body.x;
        tab_y = body.y + row_h + 4.0 * s;
        content_x = body.x;
        side = None;
        foot = None;
    } else {
        let sw = (28.0 * m.width).round().min(body.w * 0.34);
        let item_h = (m.height * 2.0 + 12.0 * s).round();
        let mut y = body.y;
        for (i, _) in items.iter().enumerate() {
            if y + item_h > body.y + body.h {
                break;
            }
            list.push((Rect::new(body.x, y, sw, item_h), i));
            y += item_h + 2.0 * s;
        }
        side = Some(Rect::new(body.x, body.y, sw, body.h));
        let fh = (m.height * 5.0).round();
        foot = (y + fh < body.y + body.h).then(|| Rect::new(body.x + 8.0 * s, body.y + body.h - fh, sw - 16.0 * s, fh));
        tab_x = body.x + sw + gap;
        tab_y = body.y;
        content_x = body.x + sw + gap;
    }
    let mut x = tab_x;
    for t in MgrTab::ALL {
        let tw = ((width(t.id()) + 3) as f32 * m.width).round();
        tabs.push((Rect::new(x, tab_y, tw, row_h), t));
        x += tw + 2.0 * s;
    }
    let cy = tab_y + row_h + 6.0 * s;
    let content = Rect::new(content_x, cy, (body.x + body.w - content_x).max(0.0), (body.y + body.h - cy).max(0.0));
    MgrGeom { list, tabs, content, side, foot, strip }
}

pub(crate) fn hit_ids(g: &MgrGeom, items: &[MgrItem]) -> Vec<(Rect, String)> {
    let mut v: Vec<(Rect, String)> =
        g.list.iter().map(|(r, i)| (*r, format!("__mgr_sel:{}", items[*i].name))).collect();
    v.extend(g.tabs.iter().map(|(r, t)| (*r, format!("__mgr_tab:{}", t.id()))));
    v
}

fn dot_color(d: Dot, t: &Tones) -> tb_scene::Rgba {
    match d {
        Dot::Ok => t.ok,
        Dot::Err => t.err,
        Dot::Dim => t.dim,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_chrome(
    g: &MgrGeom,
    items: &[MgrItem],
    sel: Option<&str>,
    tab: MgrTab,
    pointer: (f32, f32),
    t: &Tones,
    m: CellMetrics,
    s: f32,
) -> Layer {
    let mut l = Layer::default();
    let hover = |r: Rect| crate::contains(r, pointer.0, pointer.1);
    let line = (1.0 * s).round().max(1.0);
    if let Some(side) = g.side {
        l.quads.push(Quad::new(Rect::new(side.x + side.w, side.y, line, side.h), t.line));
    }
    for (r, i) in &g.list {
        let it = &items[*i];
        let on = sel == Some(it.name.as_str());
        if on {
            l.quads.push(Quad::rounded(*r, t.accent.with_alpha(0.2), 6.0 * s));
        } else if hover(*r) {
            l.quads.push(Quad::rounded(*r, t.hover, 6.0 * s));
        }
        let d = (8.0 * s).round();
        let dot = Rect::new(r.x + 8.0 * s, r.y + ((m.height - d) / 2.0).round() + 3.0 * s, d, d);
        l.quads.push(Quad::rounded(dot, dot_color(it.dot, t), d / 2.0));
        let tx = dot.x + d + 8.0 * s;
        if g.strip {
            small_text(
                &mut l,
                m,
                tx,
                r.y + ((r.h - m.height) / 2.0).round(),
                &it.name,
                if on { t.fg } else { t.dim },
                r.w - (tx - r.x),
            );
        } else {
            let x = small_text(&mut l, m, tx, r.y + 3.0 * s, &it.icon, t.dim, 3.0 * m.width) + m.width;
            small_text(
                &mut l,
                m,
                x,
                r.y + 3.0 * s,
                &it.name,
                if on { t.fg } else { t.fg.with_alpha(0.85) },
                r.x + r.w - x,
            );
            small_text(&mut l, m, tx, r.y + 3.0 * s + m.height, &it.sub, t.dim, r.x + r.w - tx);
        }
    }
    if let Some(f) = g.foot {
        let lines = [
            format!("{} installed", items.len()),
            "agents use".to_string(),
            "tb plugin new".to_string(),
            "tb plugin check".to_string(),
        ];
        for (i, text) in lines.iter().enumerate() {
            small_text(&mut l, m, f.x, f.y + i as f32 * m.height, text, t.dim.with_alpha(0.8), f.w);
        }
    }
    for (r, tb) in &g.tabs {
        let on = *tb == tab;
        if hover(*r) && !on {
            l.quads.push(Quad::rounded(*r, t.hover, 4.0 * s));
        }
        let label = tb.id();
        let lw = width(label) as f32 * m.width;
        small_text(
            &mut l,
            m,
            r.x + ((r.w - lw) / 2.0).round(),
            r.y + ((r.h - m.height) / 2.0).round(),
            label,
            if on { t.fg } else { t.dim },
            r.w,
        );
        if on {
            l.quads.push(Quad::new(Rect::new(r.x + 4.0 * s, r.y + r.h - 2.0 * s, r.w - 8.0 * s, 2.0 * s), t.accent));
        }
    }
    l
}
