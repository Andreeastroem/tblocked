//! Layout and Scene building (ARCHITECTURE §3.1, §9): app state in, [`Geometry`] and
//! [`Scene`] out. No GPU and no window types, so it can be tested headless.
//!
//! Phase 2: the title bar with tabs, the rail, the active tab's split tree of panes with
//! headers, magnify (with a blurred, dimmed backdrop), the theme drawer and toasts. Pane
//! content is in [`pane`], the drawer in [`drawer`].

mod all;
mod drawer;
mod find;
mod images;
mod input;
mod keys;
mod layouts;
mod list;
mod manager;
mod menu;
mod paint;
mod palette;
mod pane;
mod viewdraw;
mod widgetfind;

use std::time::Instant;

use tb_app::{Action, App, Geometry, Hit, MagnifyGeom, Overlay, PaneButton, PaneGeom};
use tb_config::Tokens;
use tb_layout::Dir;
use tb_scene::{Blur, CellGlyph, CellMetrics, FontStyle, Layer, Panel, Quad, Rect, Rgba, Scene};
use tb_term::GridSize;
use unicode_width::UnicodeWidthChar;

pub use pane::{Clock, set_clock, short_path};

/// Logical-pixel constants (scaled by the display's scale factor), after the demo.
const TITLEBAR: f32 = 36.0;
/// Room for the window's traffic lights.
const LIGHTS: f32 = 78.0;
const TAB_PAD: f32 = 14.0;
const TAB_MAX: f32 = 200.0;
const RAIL: f32 = 52.0;
const RAIL_BUTTON: f32 = 44.0;
const WORKSPACE_PAD: f32 = 8.0;
const GAP: f32 = 8.0;
const HEADER: f32 = 28.0;
const PADDING: f32 = 10.0;
const DRAWER_W: f32 = 320.0;

/// The window and fonts the layout is for.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub cell: CellMetrics,
    pub small: CellMetrics,
}

/// Every colour the UI draws with (from the theme's derived tokens and palette).
#[derive(Clone, Debug)]
pub(crate) struct Tones {
    pub fg: Rgba,
    pub dim: Rgba,
    pub faint: Rgba,
    pub ghost: Rgba,
    /// Rail labels and pane-header buttons (theme `chrome_text`).
    pub chrome: Rgba,
    pub accent: Rgba,
    pub on_accent: Rgba,
    pub ok: Rgba,
    pub err: Rgba,
    pub warn: Rgba,
    /// The pane tint, opaque: text drawn on the block cursor.
    pub bg: Rgba,
    pub cursor: Rgba,
    pub surface: Rgba,
    pub ink: Rgba,
    pub hover: Rgba,
    pub line: Rgba,
    pub k: Tokens,
}

impl Tones {
    /// Tones for measuring only (a view's height doesn't depend on colour).
    fn sizing() -> Tones {
        let k = Tokens::derive(&tb_config::ThemeConfig::default());
        let z = Rgba::default();
        Tones {
            fg: k.fg,
            dim: k.fg_dim,
            chrome: k.chrome,
            faint: z,
            ghost: z,
            accent: k.accent,
            on_accent: z,
            ok: z,
            err: z,
            warn: z,
            bg: z,
            cursor: z,
            surface: z,
            ink: k.ink,
            hover: z,
            line: z,
            k,
        }
    }

    fn new(app: &App) -> Tones {
        let k = &app.tokens;
        let p = &app.palette;
        let c = |c: tb_term::Rgb| Rgba::rgb8(c.r, c.g, c.b);
        Tones {
            fg: k.fg,
            dim: k.fg_dim,
            chrome: k.chrome,
            faint: k.ink.with_alpha(0.08),
            ghost: k.ghost,
            accent: k.accent,
            on_accent: k.on_accent,
            ok: k.ok,
            err: k.err,
            warn: k.warn,
            bg: c(p.background()),
            cursor: c(p.cursor()),
            surface: k.surface,
            ink: k.ink,
            hover: k.hover,
            line: k.line,
            k: k.clone(),
        }
    }
}

fn lerp(a: Rect, b: Rect, t: f32) -> Rect {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Rect::new(m(a.x, b.x), m(a.y, b.y), m(a.w, b.w), m(a.h, b.h))
}

fn contains(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

/// Display width of `s` in cells.
fn width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Text in the chrome (small) font, cut to `max_w` pixels with an ellipsis.
pub(crate) fn small_text(layer: &mut Layer, m: CellMetrics, x: f32, y: f32, s: &str, color: Rgba, max_w: f32) -> f32 {
    let fits = (max_w / m.width).floor().max(0.0) as usize;
    let total = width(s);
    let mut x = x;
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if w == 0 {
            continue;
        }
        if total > fits && used + w + 1 > fits {
            if fits > used {
                layer.glyphs.push(CellGlyph { x, y, ch: '…', style: FontStyle::SMALL, color });
                x += m.width;
            }
            break;
        }
        if c != ' ' {
            layer.glyphs.push(CellGlyph { x, y, ch: c, style: FontStyle::SMALL, color });
        }
        x += w as f32 * m.width;
        used += w;
    }
    x
}

/// Same, in the terminal font (icons that should be full size).
fn big_text(layer: &mut Layer, m: CellMetrics, x: f32, y: f32, s: &str, color: Rgba) -> f32 {
    let mut x = x;
    for c in s.chars() {
        let w = c.width().unwrap_or(0) as f32;
        if c != ' ' && w > 0.0 {
            layer.glyphs.push(CellGlyph { x, y, ch: c, style: FontStyle::default(), color });
        }
        x += w * m.width;
    }
    x
}

/// The rail's buttons (FEATURES §2): openers on top (a terminal, the built-in widgets, then
/// installed widget plugins), drawer toggles at the bottom. The layouts drawer comes later.
fn rail_top(app: &App) -> Vec<(Action, String, String)> {
    let mut v = vec![(Action::NewPane, "›_".to_string(), "term".to_string())];
    for k in tb_widgets::ALL {
        let label = match k {
            tb_widgets::Kind::Processes => "procs".to_string(),
            tb_widgets::Kind::Memory => "mem".to_string(),
            tb_widgets::Kind::Network => "net".to_string(),
            k => k.name().to_string(),
        };
        v.push((Action::Widget(k), k.icon().to_string(), label));
    }
    for (i, p) in app.plugin_widgets.iter().enumerate() {
        v.push((Action::PluginWidget(i as u16), p.manifest.icon_glyph(), p.manifest.name.chars().take(5).collect()));
    }
    v
}
/// A widget pane shorter than its header plus this many text rows collapses to its header.
const COLLAPSE_BELOW: f32 = 6.0;
/// Extra space (points) above the first plugin button, where the divider is drawn.
const RAIL_DIVIDER: f32 = 10.0;
const RAIL_BOTTOM: &[(Action, &str, &str)] = &[
    (Action::LayoutsDrawer, "▦", "layout"),
    (Action::PluginManager, "⬡", "manage"),
    (Action::Keys, "?", "keys"),
    (Action::ThemeDrawer, "◐", "theme"),
];

fn grid_for(body: Rect, cell: CellMetrics) -> GridSize {
    let cols = ((body.w / cell.width).floor() as u16).max(4);
    let rows = ((body.h / cell.height).floor() as u16).max(1);
    GridSize { cols, rows, cell_w: cell.width as u16, cell_h: cell.height as u16 }
}

fn pane_parts(rect: Rect, s: f32, small: CellMetrics) -> (Rect, Rect, Vec<(PaneButton, Rect)>) {
    let header = Rect::new(rect.x, rect.y, rect.w, (HEADER * s).round());
    let content = Rect::new(rect.x, header.y + header.h, rect.w, (rect.h - header.h).max(0.0));
    let body = content.inset(PADDING * s);
    let bw = (24.0 * s).round();
    let bh = (20.0 * s).round();
    let by = header.y + ((header.h - bh) / 2.0).round();
    let right = header.x + header.w - (6.0 * s).round();
    let mut buttons = vec![
        (PaneButton::Close, Rect::new(right - bw, by, bw, bh)),
        (PaneButton::Magnify, Rect::new(right - 2.0 * bw - 2.0 * s, by, bw, bh)),
    ];
    // Secondary buttons only where there is room (they all have keys).
    if rect.w >= 380.0 * s {
        let mut x = right - 2.0 * bw - 2.0 * s;
        let wide = (3.0 * small.width + 10.0 * s).round();
        for (b, w) in [
            (PaneButton::SearchAll, wide),
            (PaneButton::Search, bw),
            (PaneButton::AutoFold, (9.0 * small.width + 10.0 * s).round()),
        ] {
            x -= w + 2.0 * s;
            buttons.push((b, Rect::new(x, by, w, bh)));
        }
    }
    (header, body, buttons)
}

/// Where everything goes, for the app's current state. Also the hit regions.
pub fn layout(app: &App, w: &Window, now: Instant) -> Geometry {
    let s = w.scale;
    let window = Rect::new(0.0, 0.0, w.width, w.height);
    let titlebar = Rect::new(0.0, 0.0, w.width, (TITLEBAR * s).round());
    let mut g = Geometry { scale: s, cell: Some(w.cell), small: Some(w.small), window, titlebar, ..Default::default() };

    // Tabs.
    let mut x = (LIGHTS * s).round();
    let close_w = (18.0 * s).round();
    for i in 0..app.tabs.len() {
        let label = app.tab_title(i);
        let tw =
            ((width(&label) as f32 * w.small.width) + 2.0 * TAB_PAD * s + close_w + 6.0 * s).min(TAB_MAX * s).round();
        let r = Rect::new(x, 0.0, tw, titlebar.h);
        let close =
            Rect::new(r.x + r.w - close_w - (8.0 * s).round(), r.y + ((r.h - close_w) / 2.0).round(), close_w, close_w);
        g.hits.push((r, Hit::Tab(i)));
        g.hits.push((close, Hit::TabClose(i)));
        g.tabs.push((r, close));
        x += tw;
    }
    let pb = (30.0 * s).round();
    g.new_tab = Rect::new(x + (4.0 * s).round(), ((titlebar.h - pb) / 2.0).round(), pb, pb);
    g.hits.push((g.new_tab, Hit::Action(Action::NewTab)));
    g.tab_menu = Rect::new(g.new_tab.x + g.new_tab.w + (2.0 * s).round(), g.new_tab.y, (22.0 * s).round(), g.new_tab.h);
    g.hits.push((g.tab_menu, Hit::Action(Action::TabMenu)));

    // Rail.
    let main = Rect::new(0.0, titlebar.h, w.width, (w.height - titlebar.h).max(0.0));
    let rail_w = if app.config.general.rail { (RAIL * s).round() } else { 0.0 };
    if rail_w > 0.0 {
        let rail = Rect::new(main.x + main.w - rail_w, main.y, rail_w, main.h);
        let bh = (RAIL_BUTTON * s).round();
        let inset = (4.0 * s).round();
        let mut y = rail.y + (8.0 * s).round();
        // Only what fits above the bottom buttons (the palette will list the rest).
        let step = bh + 2.0 * s;
        let room = rail.h - (8.0 * s).round() - (RAIL_BOTTOM.len() as f32 * step) - (16.0 * s).round();
        let fit = (room / step).floor().max(1.0) as usize;
        for (a, ..) in rail_top(app).into_iter().take(fit) {
            if a == Action::PluginWidget(0) {
                y += RAIL_DIVIDER * s; // room for the line between built-ins and plugins
            }
            g.hits.push((Rect::new(rail.x + inset, y, rail.w - 2.0 * inset, bh), Hit::Action(a)));
            y += bh + 2.0 * s;
        }
        let mut y = rail.y + rail.h - (8.0 * s).round();
        for (a, ..) in RAIL_BOTTOM.iter().rev() {
            y -= bh;
            g.hits.push((Rect::new(rail.x + inset, y, rail.w - 2.0 * inset, bh), Hit::Action(*a)));
            y -= 2.0 * s;
        }
        g.rail = Some(rail);
    }
    g.workspace = Rect::new(main.x, main.y, main.w - rail_w, main.h);

    // Panes.
    let tab = app.tab();
    let area = g.workspace.inset((WORKSPACE_PAD * s).round());
    g.panes_area = area;
    // Panes too short for their view collapse to a header strip (pass 1: by their slot);
    // the strips then keep just their height and the rest goes to their neighbours (pass 2).
    let strip_h = (HEADER * s).round();
    let short = |id: tb_layout::PaneId, r: Rect| {
        app.widgets.contains_key(&id) && r.h < strip_h + COLLAPSE_BELOW * w.cell.height
    };
    let first = tab.tree.place(area, (GAP * s).round());
    let strips: Vec<tb_layout::PaneId> =
        first.panes.iter().filter(|(id, r)| short(*id, *r)).map(|(id, _)| *id).collect();
    let placed = if strips.is_empty() {
        first
    } else {
        tab.tree.place_with(area, (GAP * s).round(), &|id| strips.contains(&id).then_some(strip_h))
    };
    let magnify = tab.magnify.and_then(|m| {
        let slot = placed.rect(m.pane)?;
        Some((m, slot))
    });
    let target = {
        let a = g.workspace;
        Rect::new(a.x + (a.w * 0.05).round(), a.y + (a.h * 0.05).round(), (a.w * 0.9).round(), (a.h * 0.9).round())
    };
    let mut magnified_geom = None;
    for (i, &(id, rect)) in placed.panes.iter().enumerate() {
        let (drawn, final_rect) = match magnify {
            Some((m, slot)) if m.pane == id => {
                let p = m.progress(now);
                g.magnify = Some(MagnifyGeom { pane: id, slot, progress: p });
                (lerp(slot, target, p), if m.closing { slot } else { target })
            }
            _ => (rect, rect),
        };
        let (header, body, mut buttons) = pane_parts(drawn, s, w.small);
        let (_, final_body, _) = pane_parts(final_rect, s, w.small);
        let is_widget = app.widgets.contains_key(&id);
        if is_widget {
            buttons.retain(|(b, _)| matches!(b, PaneButton::Close | PaneButton::Magnify));
        }
        let mut pg = PaneGeom {
            id,
            number: i + 1,
            rect: drawn,
            header,
            body,
            grid: grid_for(final_body, w.cell),
            buttons,
            list: None,
            view_height: 0.0,
            collapsed: false,
            finds: Vec::new(),
        };
        if is_widget && !g.magnify.as_ref().is_some_and(|m| m.pane == id) && strips.contains(&id) {
            // Too short for its view: just the header (the slot below stays empty).
            pg.collapsed = true;
            pg.rect.h = pg.header.h;
            pg.body = Rect::new(pg.header.x, pg.header.y + pg.header.h, pg.header.w, 0.0);
        }
        let (content, list) = if is_widget {
            let (hits, height, finds) = widget_hits(app, &pg, w);
            pg.view_height = height;
            pg.finds = finds;
            (hits, None)
        } else {
            content_hits(app, &pg, w)
        };
        pg.list = list;
        if g.magnify.as_ref().is_some_and(|m| m.pane == id) {
            magnified_geom = Some((pg.clone(), content));
        } else {
            push_pane_hits(&mut g.hits, &pg);
            g.hits.extend(content);
        }
        g.panes.push(pg);
    }
    g.gaps = placed.gaps;
    if magnify.is_none() {
        for (i, gap) in g.gaps.iter().enumerate() {
            // A slightly wider grab area than the visible gap.
            let r = match gap.dir {
                Dir::Row => Rect::new(gap.rect.x - 2.0 * s, gap.rect.y, gap.rect.w + 4.0 * s, gap.rect.h),
                Dir::Col => Rect::new(gap.rect.x, gap.rect.y - 2.0 * s, gap.rect.w, gap.rect.h + 4.0 * s),
            };
            g.hits.push((r, Hit::Gap(i)));
        }
    }
    if let Some((pg, content)) = magnified_geom {
        g.hits.push((window, Hit::MagnifyBackdrop));
        push_pane_hits(&mut g.hits, &pg);
        g.hits.extend(content);
    }

    // The drawer (over everything but the rail and title bar).
    if let Some(Overlay::Theme(ed)) = &app.overlay {
        let m = (WORKSPACE_PAD * s).round();
        let dw = (DRAWER_W * s).round().min(g.workspace.w - 2.0 * m);
        let r = Rect::new(g.workspace.x + g.workspace.w - dw - m, g.workspace.y + m, dw, g.workspace.h - 2.0 * m);
        g.hits.push((r, Hit::Drawer));
        for c in drawer::controls(r, w, ed.collapsed) {
            if let Some(h) = c.hit {
                g.hits.push((c.rect, Hit::Theme(h)));
            }
        }
        g.drawer = Some(r);
    }
    if let Some(Overlay::Layouts(_)) = &app.overlay {
        let m = (WORKSPACE_PAD * s).round();
        let dw = (DRAWER_W * s).round().min(g.workspace.w - 2.0 * m);
        let r = Rect::new(g.workspace.x + g.workspace.w - dw - m, g.workspace.y + m, dw, g.workspace.h - 2.0 * m);
        g.hits.push((r, Hit::Drawer));
        for c in layouts::controls(app, r, w) {
            if let Some(h) = c.hit {
                g.hits.push((c.rect, Hit::Layouts(h)));
            }
        }
        g.drawer = Some(r);
    }
    if let Some(Overlay::TabMenu) = &app.overlay {
        let l = menu::layout(app, g.tab_menu, w);
        menu::hits(&l, window, &mut g.hits);
    }
    if let Some(Overlay::Keys) = &app.overlay {
        let l = keys::layout(app, g.workspace, w);
        keys::hits(&l, window, &mut g.hits);
    }
    if let Some(Overlay::Image(v)) = &app.overlay {
        let l = images::viewer_layout(v, g.workspace, w.small, w.scale);
        images::viewer_hits(&l, window, &mut g.hits);
    }
    if let Some(l) = palette::layout(app, g.workspace, w) {
        palette::hits(&l, window, &mut g.hits);
    }
    if let Some(Overlay::SearchAll(st)) = &app.overlay {
        let l = all::layout(st, g.workspace, w);
        all::hits(&l, window, &mut g.hits);
    }
    g
}

fn pane_ctx(app: &App, id: u64, focused: bool) -> pane::PaneCtx {
    pane::PaneCtx {
        id,
        threshold: app.config.limits.fold_threshold as usize,
        hover: app.hover.filter(|(p, _)| *p == id).map(|(_, b)| b),
        pointer: app.pointer,
        // Search all panes has the keys: no caret in the pane (the theme drawer doesn't).
        focus: pane::Focus {
            pane: focused && !matches!(app.overlay, Some(Overlay::SearchAll(_))),
            window: app.focused,
            blink_on: app.cursor_on(),
        },
    }
}

fn area_of(pg: &PaneGeom, cell: CellMetrics, small: CellMetrics, s: f32) -> pane::PaneArea {
    let content = Rect::new(pg.rect.x, pg.header.y + pg.header.h, pg.rect.w, (pg.rect.h - pg.header.h).max(0.0));
    pane::PaneArea { clip: content, body: pg.body, grid: pg.grid, cell, small, scale: s }
}

/// The header chip's place, given the buttons.
fn chip_of(app: &App, pg: &PaneGeom, small: CellMetrics, s: f32) -> Option<(Rect, Rect, String)> {
    let pane = app.panes.get(&pg.id)?;
    let right = pg.buttons.iter().map(|(_, r)| r.x).fold(pg.header.x + pg.header.w, f32::min) - 6.0 * s;
    find::chip_layout(pane, pg.header, right, small, s)
}

/// Hit regions inside a pane (blocks, search bar, chip) and its list geometry.
fn content_hits(app: &App, pg: &PaneGeom, w: &Window) -> (Vec<(Rect, Hit)>, Option<tb_app::ListGeom>) {
    let Some(pane) = app.panes.get(&pg.id) else { return (Vec::new(), None) };
    let ctx = pane_ctx(app, pg.id, app.focused_id() == pg.id);
    let (mut hits, list) = pane::hits(pane, &area_of(pg, w.cell, w.small, w.scale), &ctx);
    if let Some((chip, x, _)) = chip_of(app, pg, w.small, w.scale) {
        hits.push((chip, Hit::PaneButton(pg.id, PaneButton::FilterChip)));
        hits.push((x, Hit::PaneButton(pg.id, PaneButton::FilterChipClear)));
    }
    (hits, list)
}

/// The clickable parts of a widget pane's view, and the view's height.
fn widget_hits(app: &App, pg: &PaneGeom, w: &Window) -> (Vec<(Rect, Hit)>, f32, Vec<f32>) {
    let Some(wp) = app.widgets.get(&pg.id) else { return (Vec::new(), 0.0, Vec::new()) };
    let t = Tones::new(app);
    // ⌘F: a bar on top, and the view highlights the matches.
    let (bar, inner) = widgetfind::split(pg.body, wp.find.is_some(), w);
    let matcher = wp.find.as_ref().and_then(widgetfind::matcher);
    let ctx = viewdraw::ViewCtx {
        t: &t,
        cell: w.cell,
        small: w.small,
        scale: w.scale,
        pointer: (-1.0, -1.0),
        find: matcher.as_ref(),
        find_cur: wp.find.as_ref().map_or(0, |f| f.current),
    };
    // The plugin manager draws its list and tabs around the view.
    let mg = (wp.source == tb_app::Source::Manager).then(|| manager::geom(inner, &wp.mgr.items, w));
    let area = mg.as_ref().map_or(inner, |g| g.content);
    let out = viewdraw::draw(&wp.display_view(), area, wp.scroll, &ctx);
    let clip = area;
    let mut hits: Vec<(Rect, Hit)> = out
        .hits
        .into_iter()
        .filter(|(r, _)| r.y + r.h > clip.y && r.y < clip.y + clip.h)
        .map(|(r, id)| (r, Hit::Widget(pg.id, id)))
        .collect();
    if let Some(g) = &mg {
        hits.extend(manager::hit_ids(g, &wp.mgr.items).into_iter().map(|(r, id)| (r, Hit::Widget(pg.id, id))));
    }
    if let Some(b) = &bar {
        hits.extend(widgetfind::hit_ids(b).into_iter().map(|(r, id)| (r, Hit::Widget(pg.id, id.to_string()))));
    }
    // The scroll range counts the whole body, chrome included.
    let height = out.height + (pg.body.h - area.h);
    (hits, height, out.finds)
}

fn push_pane_hits(hits: &mut Vec<(Rect, Hit)>, pg: &PaneGeom) {
    hits.push((pg.rect, Hit::PaneBody(pg.id)));
    hits.push((pg.header, Hit::PaneHeader(pg.id)));
    for (b, r) in &pg.buttons {
        hits.push((*r, Hit::PaneButton(pg.id, *b)));
    }
}

/// What drawing a pane found out: (pane, max scroll in rows, live screen origin).
pub type PaneDrawn = (u64, f32, Option<(f32, f32)>);

/// A built frame plus what the app needs back: per pane, the scroll range and where
/// the live terminal screen is.
pub struct Frame {
    pub scene: Scene,
    pub panes: Vec<PaneDrawn>,
}

pub fn build(app: &App, g: &Geometry) -> Frame {
    let t = Tones::new(app);
    let s = g.scale;
    let (Some(cell), Some(small)) = (g.cell, g.small) else {
        return Frame { scene: Scene::new(t.k.background), panes: Vec::new() };
    };
    let mut scene = Scene::new(t.k.background);
    // Window opacity applies to the pane area only; the title bar and rail stay opaque.
    scene.see_through = Some(g.workspace);
    let mut frame_panes = Vec::new();
    let line = (1.0 * s).round().max(1.0);
    let hover = |r: Rect| contains(r, app.pointer.0, app.pointer.1);

    // ---- title bar ----
    let mut chrome = Layer::default();
    let mut bar = Panel::new(g.titlebar, 0.0, t.k.tint, t.k.opacity * 0.75);
    bar.border = Rgba::default();
    chrome.panels.push(bar);
    chrome.quads.push(Quad::new(Rect::new(0.0, g.titlebar.h - line, g.titlebar.w, line), t.line));
    let ty = g.titlebar.y + ((g.titlebar.h - small.height) / 2.0).round();
    for (i, (r, close)) in g.tabs.iter().enumerate() {
        let active = i == app.active;
        if active {
            chrome.quads.push(Quad::new(*r, t.hover));
            chrome.quads.push(Quad::new(Rect::new(r.x, r.y + r.h - 2.0 * s, r.w, 2.0 * s), t.accent));
        } else if hover(*r) {
            chrome.quads.push(Quad::new(*r, t.hover.with_alpha(t.hover.a * 0.6)));
        }
        let color = if active { t.fg } else { t.dim };
        let label = app.tab_title(i);
        small_text(&mut chrome, small, r.x + TAB_PAD * s, ty, &label, color, close.x - r.x - TAB_PAD * s - 4.0 * s);
        if let Some((ri, f)) = app.renaming()
            && ri == i
        {
            // The label is the text being typed: show it as a field with a caret.
            let tx = r.x + TAB_PAD * s;
            let field = Rect::new(r.x + 4.0 * s, ty - 3.0 * s, r.w - 8.0 * s, small.height + 6.0 * s);
            chrome.quads.push(Quad::rounded(field, t.accent.with_alpha(0.7), 4.0 * s));
            chrome.quads.push(Quad::rounded(field.inset(line), t.surface.with_alpha(1.0), 3.0 * s));
            if f.all_selected() {
                chrome.quads.push(Quad::new(
                    Rect::new(tx, ty, width(f.text()) as f32 * small.width, small.height),
                    t.accent.with_alpha(0.35),
                ));
            }
            let cx = tx + f.caret_cells() as f32 * small.width;
            chrome.quads.push(Quad::new(Rect::new(cx, ty, (1.5 * s).round().max(1.0), small.height), t.accent));
        }
        if hover(*r) || active {
            if hover(*close) {
                chrome.quads.push(Quad::rounded(*close, t.hover, 4.0 * s));
            }
            let cx = close.x + ((close.w - small.width) / 2.0).round();
            small_text(&mut chrome, small, cx, ty, "✕", if hover(*close) { t.fg } else { t.dim }, small.width * 2.0);
        }
    }
    let nt = g.new_tab;
    if hover(nt) {
        chrome.quads.push(Quad::rounded(nt, t.hover, 6.0 * s));
    }
    let nx = nt.x + ((nt.w - cell.width) / 2.0).round();
    big_text(&mut chrome, cell, nx, nt.y + ((nt.h - cell.height) / 2.0).round(), "+", t.dim);
    let tm = g.tab_menu;
    if hover(tm) || matches!(app.overlay, Some(Overlay::TabMenu)) {
        chrome.quads.push(Quad::rounded(tm, t.hover, 6.0 * s));
    }
    small_text(
        &mut chrome,
        small,
        tm.x + ((tm.w - small.width) / 2.0).round(),
        tm.y + ((tm.h - small.height) / 2.0).round(),
        "▾",
        t.dim,
        tm.w,
    );

    // ---- rail ----
    if let Some(rail) = g.rail {
        let mut p = Panel::new(rail, 0.0, t.k.tint, t.k.opacity * 0.75);
        p.border = Rgba::default();
        chrome.panels.push(p);
        chrome.quads.push(Quad::new(Rect::new(rail.x, rail.y, line, rail.h), t.line));
        let drawer_open = matches!(app.overlay, Some(Overlay::Theme(_)));
        let top = rail_top(app);
        let items = top
            .iter()
            .map(|(a, i, l)| (a, i.as_str(), l.as_str()))
            .chain(RAIL_BOTTOM.iter().map(|(a, i, l)| (a, *i, *l)));
        for (a, icon, label) in items {
            let Some((r, _)) =
                g.hits.iter().find(|(r, h)| *h == Hit::Action(*a) && contains(rail, r.x + 1.0, r.y + 1.0))
            else {
                continue;
            };
            if *a == Action::PluginWidget(0) {
                let ly = r.y - (RAIL_DIVIDER / 2.0 + 1.0) * s;
                chrome.quads.push(Quad::new(
                    Rect::new(rail.x + 12.0 * s, ly, rail.w - 24.0 * s, line),
                    t.line.with_alpha(t.line.a.max(0.15)),
                ));
            }
            let on = *a == Action::ThemeDrawer && drawer_open;
            if on {
                chrome.quads.push(Quad::rounded(*r, t.accent.with_alpha(0.18), 6.0 * s));
            } else if hover(*r) {
                chrome.quads.push(Quad::rounded(*r, t.hover, 6.0 * s));
            }
            let color = if on || hover(*r) { t.fg } else { t.chrome };
            let iw = width(icon) as f32 * cell.width;
            big_text(&mut chrome, cell, r.x + ((r.w - iw) / 2.0).round(), r.y + 3.0 * s, icon, color);
            let lw = width(label) as f32 * small.width;
            small_text(
                &mut chrome,
                small,
                r.x + ((r.w - lw) / 2.0).round(),
                r.y + 3.0 * s + cell.height,
                label,
                color,
                r.w,
            );
        }
    }
    scene.layers.push(chrome);

    // ---- gaps (a subtle handle while hovered or dragged) ----
    if g.magnify.is_none() {
        let mut gl = Layer::default();
        for (i, gap) in g.gaps.iter().enumerate() {
            let active = app.resize_cursor().is_some()
                && g.hit(app.pointer.0, app.pointer.1).is_some_and(|(_, h)| h == Hit::Gap(i));
            if active {
                let r = match gap.dir {
                    Dir::Row => Rect::new(
                        gap.rect.x + gap.rect.w / 2.0 - s,
                        gap.rect.y + 10.0 * s,
                        2.0 * s,
                        gap.rect.h - 20.0 * s,
                    ),
                    Dir::Col => Rect::new(
                        gap.rect.x + 10.0 * s,
                        gap.rect.y + gap.rect.h / 2.0 - s,
                        gap.rect.w - 20.0 * s,
                        2.0 * s,
                    ),
                };
                gl.quads.push(Quad::rounded(r, t.accent.with_alpha(0.6), s));
            }
        }
        scene.layers.push(gl);
    }

    // ---- panes ----
    let focused = app.focused_id();
    let magnified = g.magnify.as_ref().map(|m| m.pane);
    for pg in g.panes.iter().filter(|p| Some(p.id) != magnified) {
        let out = draw_pane_with_chrome(app, pg, focused == pg.id, false, &t, cell, small, s);
        frame_panes.push((pg.id, out.max_scroll, out.screen_origin));
        scene.layers.extend(out.layers);
    }

    // ---- dragging a pane by its header (FEATURES §18) ----
    if let Some(dv) = app.pane_drag_view() {
        scene.layers.push(draw_pane_drag(app, g, &dv, &t, small, s));
    }

    // ---- magnify: blur what is behind, dim it, draw the pane above ----
    if let Some(m) = &g.magnify {
        // The empty slot would show the bare wallpaper, brighter than the glass panes around
        // it: fill it with the same glass so it is blurred and dimmed like them.
        let mut hole = Layer::default();
        let mut p = Panel::new(m.slot, t.k.radius * s, t.k.tint, t.k.opacity);
        p.border = t.line;
        p.border_width = line;
        hole.panels.push(p);
        scene.layers.push(hole);
        scene.blur = Some(Blur { at: scene.layers.len(), radius: 6.0 * s });
        let mut back = Layer::default();
        let mut dim = Panel::new(g.window, 0.0, Rgba::new(0.0, 0.0, 0.0, 1.0), 0.28);
        dim.backdrop = true;
        dim.alpha = m.progress;
        back.panels.push(dim);
        // The pane's old slot: a dashed outline.
        dashed(&mut back, m.slot, t.accent.with_alpha(0.45 * m.progress), line, 6.0 * s, 4.0 * s);
        scene.layers.push(back);
        if let Some(pg) = g.pane(m.pane) {
            let out = draw_pane_with_chrome(app, pg, focused == pg.id, true, &t, cell, small, s);
            frame_panes.push((pg.id, out.max_scroll, out.screen_origin));
            scene.layers.extend(out.layers);
        }
    }

    // ---- drawer ----
    if let (Some(Overlay::Theme(ed)), Some(r)) = (&app.overlay, g.drawer) {
        if scene.blur.is_none() {
            scene.blur = Some(Blur { at: scene.layers.len(), radius: t.k.blur.max(8.0) * s });
        }
        scene.layers.extend(drawer::draw(app, ed, r, &t, cell, small, s));
    }

    // ---- the ＋ ▾ menu ----
    if let Some(Overlay::TabMenu) = &app.overlay {
        let win = Window { width: g.window.w, height: g.window.h, scale: s, cell, small };
        if scene.blur.is_none() {
            scene.blur = Some(Blur { at: scene.layers.len(), radius: t.k.blur.max(8.0) * s });
        }
        let l = menu::layout(app, g.tab_menu, &win);
        scene.layers.extend(menu::draw(app, &l, &t, &win));
    }

    // ---- layouts drawer ----
    if let (Some(Overlay::Layouts(_)), Some(r)) = (&app.overlay, g.drawer) {
        if scene.blur.is_none() {
            scene.blur = Some(Blur { at: scene.layers.len(), radius: t.k.blur.max(8.0) * s });
        }
        scene.layers.extend(layouts::draw(app, r, &t, small, cell, s));
    }

    // ---- command palette ----
    {
        let win = Window { width: g.window.w, height: g.window.h, scale: s, cell, small };
        if let Some(l) = palette::layout(app, g.workspace, &win) {
            if scene.blur.is_none() {
                scene.blur = Some(Blur { at: scene.layers.len(), radius: t.k.blur.max(8.0) * s });
            }
            scene.layers.extend(palette::draw(app, &l, &t, &win));
        }
    }

    // ---- keybindings ----
    if let Some(Overlay::Keys) = &app.overlay {
        let win = Window { width: g.window.w, height: g.window.h, scale: s, cell, small };
        if scene.blur.is_none() {
            scene.blur = Some(Blur { at: scene.layers.len(), radius: t.k.blur.max(8.0) * s });
        }
        let l = keys::layout(app, g.workspace, &win);
        scene.layers.extend(keys::draw(&l, &t, &win));
    }

    // ---- image viewer ----
    if let Some(Overlay::Image(v)) = &app.overlay {
        if scene.blur.is_none() {
            scene.blur = Some(Blur { at: scene.layers.len(), radius: t.k.blur.max(8.0) * s });
        }
        let l = images::viewer_layout(v, g.workspace, small, s);
        scene.layers.push(images::draw_viewer(&l, g.window, g.workspace, small, &t));
    }

    // ---- search all panes ----
    if let Some(Overlay::SearchAll(st)) = &app.overlay {
        let win = Window { width: g.window.w, height: g.window.h, scale: s, cell, small };
        let l = all::layout(st, g.workspace, &win);
        if scene.blur.is_none() {
            scene.blur = Some(Blur { at: scene.layers.len(), radius: t.k.blur.max(8.0) * s });
        }
        scene.layers.extend(all::draw(app, st, &l, &t, small, s));
    }

    // ---- toasts (top centre of the workspace, clear of the input) ----
    if !app.toasts.is_empty() {
        let mut tl = Layer::default();
        let mut y = g.workspace.y + (WORKSPACE_PAD * s).round() + (HEADER * s).round() + (8.0 * s).round();
        let max_chars = ((g.workspace.w * 0.8) / small.width) as usize;
        for toast in &app.toasts {
            let n = width(&toast.text).min(max_chars);
            let tw = n as f32 * small.width + 28.0 * s;
            let th = small.height + 16.0 * s;
            let r = Rect::new(g.workspace.x + ((g.workspace.w - tw) / 2.0).round(), y, tw.round(), th.round());
            let mut p = Panel::new(r, 8.0 * s, t.k.tint, t.k.opacity.max(0.94));
            p.border = if toast.error { t.err } else { t.line };
            p.border_width = line;
            tl.panels.push(p);
            let color = if toast.error { t.err } else { t.fg };
            small_text(&mut tl, small, r.x + 14.0 * s, r.y + 8.0 * s, &toast.text, color, r.w - 28.0 * s);
            y += th + 6.0 * s;
        }
        scene.layers.push(tl);
    }

    Frame { scene, panes: frame_panes }
}

/// A pane drag: the dragged pane dimmed, a filled dashed box where it will land (the
/// target's old slot too, for a swap), the tab or ＋ it would move to, and a label.
fn draw_pane_drag(app: &App, g: &Geometry, dv: &tb_app::DragView, t: &Tones, small: CellMetrics, s: f32) -> Layer {
    let mut l = Layer::default();
    let line = (2.0 * s).round().max(1.0);
    let r = t.k.radius * s;
    if let Some(pg) = g.pane(dv.pane) {
        l.quads.push(Quad::rounded(pg.rect, Rgba::new(0.0, 0.0, 0.0, 0.35), r));
    }
    let landing = |l: &mut Layer, rect: Rect, color: Rgba| {
        l.quads.push(Quad::rounded(rect, color.with_alpha(0.16), r));
        dashed(l, rect, color.with_alpha(0.9), line, 6.0 * s, 4.0 * s);
    };
    if let Some(tree) = &dv.preview {
        let placed = tree.place(g.panes_area, (GAP * s).round());
        if let Some(rect) = placed.rect(dv.pane) {
            landing(&mut l, rect, t.accent);
        }
        if let Some(tb_app::PaneDrop::Swap(other)) = dv.drop
            && let Some(rect) = placed.rect(other)
        {
            landing(&mut l, rect, t.k.accent2);
        }
    }
    match dv.drop {
        Some(tb_app::PaneDrop::Tab(i)) => {
            if let Some((rect, _)) = g.tabs.get(i) {
                landing(&mut l, rect.inset((3.0 * s).round()), t.accent);
            }
        }
        Some(tb_app::PaneDrop::NewTab) => landing(&mut l, g.new_tab, t.accent),
        _ => {}
    }
    if let Some(drop) = dv.drop {
        let text = drop.describe(app);
        let pad = (8.0 * s).round();
        let w = width(&text) as f32 * small.width + 2.0 * pad;
        let h = small.height + pad;
        let x = (app.pointer.0 + 14.0 * s).min(g.window.w - w - 4.0 * s).max(0.0);
        let y = (app.pointer.1 + 16.0 * s).min(g.window.h - h - 4.0 * s).max(0.0);
        let bx = Rect::new(x.round(), y.round(), w.round(), h.round());
        l.quads.push(Quad::rounded(bx, t.surface.with_alpha(0.96), (6.0 * s).round()));
        small_text(&mut l, small, bx.x + pad, bx.y + (pad / 2.0).round(), &text, t.fg, w);
    }
    l
}

/// Dashed rectangle outline made of small quads.
pub(crate) fn dashed(layer: &mut Layer, r: Rect, color: Rgba, lw: f32, dash: f32, gap: f32) {
    if color.a <= 0.0 {
        return;
    }
    let step = dash + gap;
    let mut x = r.x;
    while x < r.x + r.w {
        let w = dash.min(r.x + r.w - x);
        layer.quads.push(Quad::new(Rect::new(x, r.y, w, lw), color));
        layer.quads.push(Quad::new(Rect::new(x, r.y + r.h - lw, w, lw), color));
        x += step;
    }
    let mut y = r.y;
    while y < r.y + r.h {
        let h = dash.min(r.y + r.h - y);
        layer.quads.push(Quad::new(Rect::new(r.x, y, lw, h), color));
        layer.quads.push(Quad::new(Rect::new(r.x + r.w - lw, y, lw, h), color));
        y += step;
    }
}

/// One pane: glass panel, header, then its content.
#[allow(clippy::too_many_arguments)]
fn draw_pane_with_chrome(
    app: &App,
    pg: &PaneGeom,
    focused: bool,
    magnified: bool,
    t: &Tones,
    cell: CellMetrics,
    small: CellMetrics,
    s: f32,
) -> pane::PaneOut {
    let term = app.panes.get(&pg.id);
    let widget = app.widgets.get(&pg.id);
    if term.is_none() && widget.is_none() {
        return pane::PaneOut::default();
    }
    let line = (1.0 * s).round().max(1.0);
    let mut head = Layer::default();
    let mut panel =
        Panel::new(pg.rect, t.k.radius * s, t.k.tint, if magnified { t.k.opacity.max(0.9) } else { t.k.opacity });
    panel.border = if focused { t.accent.with_alpha(0.6) } else { t.line };
    panel.border_width = line;
    panel.backdrop = magnified;
    head.panels.push(panel);

    // Header: number · icon · title (+ cwd) ··· magnify · close.
    let h = pg.header;
    head.clip = Some(pg.rect);
    head.quads.push(Quad::new(Rect::new(h.x + line, h.y + h.h - line, h.w - 2.0 * line, line), t.line));
    let ty = h.y + ((h.h - small.height) / 2.0).round();
    let mut x = h.x + (8.0 * s).round();
    let num = pg.number.to_string();
    let bw = (width(&num) as f32 * small.width + 8.0 * s).max(16.0 * s).round();
    let badge = Rect::new(x, h.y + ((h.h - 16.0 * s) / 2.0).round(), bw, (16.0 * s).round());
    head.quads.push(Quad::rounded(badge, if focused { t.accent } else { t.hover }, 4.0 * s));
    small_text(
        &mut head,
        small,
        badge.x + ((bw - width(&num) as f32 * small.width) / 2.0).round(),
        ty,
        &num,
        if focused { t.on_accent } else { t.dim },
        bw,
    );
    x = badge.x + badge.w + (8.0 * s).round();
    let icon = if term.is_some() { "›_".to_string() } else { app.widget_icon(pg.id) };
    if !pg.collapsed {
        x = small_text(&mut head, small, x, ty, &icon, t.dim, 3.0 * small.width) + small.width;
    }
    if let Some(wp) = widget
        && matches!(wp.source, tb_app::Source::Plugin(_))
    {
        // Plugin panes show a status dot: running / starting / crashed.
        let color = match wp.status {
            tb_app::WidgetStatus::Running => t.ok,
            tb_app::WidgetStatus::Crashed(_) => t.err,
            _ => t.dim,
        };
        let d = (7.0 * s).round();
        head.quads.push(Quad::rounded(Rect::new(x, h.y + ((h.h - d) / 2.0).round(), d, d), color, d / 2.0));
        x += d + (6.0 * s).round();
    }
    let chip = chip_of(app, pg, small, s);
    let buttons_x =
        chip.as_ref().map(|c| c.0.x).unwrap_or_else(|| pg.buttons.iter().map(|(_, r)| r.x).fold(h.x + h.w, f32::min))
            - 6.0 * s;
    let title = match (term, widget) {
        (Some(pane), _) => pane.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "zsh".into()),
        _ => app.widget_title(pg.id).unwrap_or_default(),
    };
    if pg.collapsed {
        // A strip has room for one thing: what the widget says right now.
        if let Some(wp) = widget {
            let sum = wp.display_view().summary();
            if buttons_x - x > 4.0 * small.width {
                small_text(&mut head, small, x, ty, &sum, if focused { t.fg } else { t.accent }, buttons_x - x);
            }
        }
    } else {
        x = small_text(&mut head, small, x, ty, &title, if focused { t.fg } else { t.dim }, buttons_x - x);
    }
    if let Some(cwd) = term.and_then(|p| p.cwd.as_ref()) {
        let c = short_path(cwd);
        if !title.contains(&c) && buttons_x - x > 6.0 * small.width {
            small_text(&mut head, small, x + small.width, ty, &c, t.dim, buttons_x - x - small.width);
        }
    }
    for (b, r) in &pg.buttons {
        let hovered = contains(*r, app.pointer.0, app.pointer.1);
        if hovered {
            head.quads.push(Quad::rounded(*r, t.hover, 4.0 * s));
        }
        let auto = term.is_some_and(|p| p.ui.auto_fold);
        let searching = term.is_some_and(|p| p.ui.search.open);
        let (icon, on) = match (b, magnified) {
            (PaneButton::Magnify, false) => ("⤢", false),
            (PaneButton::Magnify, true) => ("⤡", false),
            (PaneButton::Close, _) => ("✕", false),
            (PaneButton::AutoFold, _) => (if auto { "fold:auto" } else { "fold:off" }, auto),
            (PaneButton::Search, _) => ("⌕", searching),
            (PaneButton::SearchAll, _) => ("⌕⌕", matches!(app.overlay, Some(Overlay::SearchAll(_)))),
            _ => continue,
        };
        let iw = width(icon) as f32 * small.width;
        let ix = r.x + ((r.w - iw) / 2.0).round();
        let color = if on {
            t.accent
        } else if hovered {
            t.fg
        } else {
            t.chrome
        };
        small_text(&mut head, small, ix, ty, icon, color, r.w);
    }
    if let Some(c) = &chip {
        find::draw_chip(&mut head, c, app.pointer, small, s, t);
    }

    if pg.collapsed {
        return pane::PaneOut { layers: vec![head], max_scroll: 0.0, screen_origin: None };
    }
    if let Some(wp) = widget {
        let win = Window { width: 0.0, height: 0.0, scale: s, cell, small };
        let (bar, inner) = widgetfind::split(pg.body, wp.find.is_some(), &win);
        let matcher = wp.find.as_ref().and_then(widgetfind::matcher);
        let vctx = viewdraw::ViewCtx {
            t,
            cell,
            small,
            scale: s,
            pointer: app.pointer,
            find: matcher.as_ref(),
            find_cur: wp.find.as_ref().map_or(0, |f| f.current),
        };
        let mut layers = vec![head];
        let area = if wp.source == tb_app::Source::Manager {
            let g = manager::geom(inner, &wp.mgr.items, &win);
            layers.push(manager::draw_chrome(
                &g,
                &wp.mgr.items,
                wp.mgr.sel.as_deref(),
                wp.mgr.tab,
                app.pointer,
                t,
                small,
                s,
            ));
            g.content
        } else {
            inner
        };
        let v = viewdraw::draw(&wp.display_view(), area, wp.scroll, &vctx);
        layers.extend(v.layers);
        if let (Some(b), Some(f)) = (&bar, &wp.find) {
            layers.push(widgetfind::draw(b, f, v.finds.len(), app.pointer, t, small, s));
        }
        return pane::PaneOut { layers, max_scroll: wp.max_scroll, screen_origin: None };
    }
    let area = area_of(pg, cell, small, s);
    let ctx = pane_ctx(app, pg.id, focused);
    let mut out = pane::draw_pane(term.expect("a terminal pane"), &area, &ctx, t);
    out.layers.insert(0, head);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_parts_fit_whole_cells() {
        let cell = CellMetrics { width: 16.0, height: 32.0 };
        let (header, body, buttons) = pane_parts(Rect::new(0.0, 72.0, 1000.0, 600.0), 2.0, cell);
        assert_eq!(header.h, 56.0);
        assert_eq!(body.y, 72.0 + 56.0 + 20.0);
        let g = grid_for(body, cell);
        assert_eq!(g.cols, ((1000.0 - 40.0) / 16.0f32).floor() as u16);
        assert!(body.y + g.rows as f32 * 32.0 <= 72.0 + 600.0);
        assert!(buttons.iter().all(|(_, r)| r.x + r.w <= 1000.0));
    }

    #[test]
    fn ellipsis_when_text_is_too_long() {
        let m = CellMetrics { width: 10.0, height: 20.0 };
        let mut l = Layer::default();
        small_text(&mut l, m, 0.0, 0.0, "abcdefghij", Rgba::default(), 50.0);
        let s: String = l.glyphs.iter().map(|g| g.ch).collect();
        assert_eq!(s, "abcd…");
    }
}
