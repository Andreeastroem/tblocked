//! The block list of a terminal pane (FEATURES §3, §4): blocks with folding, line
//! filters, "blocks hidden" rows, the pinned (sticky) header, block buttons, search
//! highlights, links and the scrollbar markers.
//!
//! [`plan`] lays out only what is visible and returns rows with their positions plus the
//! hit regions; [`draw`] paints a plan. `layout()` and `build()` both plan, so what is
//! clickable is exactly what is drawn. Everything is measured in rows of the cell
//! height; only visible lines are touched.

use std::sync::OnceLock;

use tb_app::view::{FOLD_HEAD, FOLD_TAIL, Focus, PaneUi, ScrollTarget};
use tb_app::{BlockAction, BlockPart, Hit, InputMode, ListGeom};
use tb_layout::PaneId;
use tb_scene::{CellMetrics, FontStyle, Layer, Quad, Rect, Rgba};
use tb_term::blocks::char_width;
use tb_term::search::{Matcher, Query};
use tb_term::{Block, BlockKind, FrozenLines, Session};
use unicode_width::UnicodeWidthChar;

use crate::paint::{Painter, draw_grid, fmt_duration, hms, rgba, short_path, wrap};
use crate::{Tones, small_text, width};

/// Space between blocks, in rows.
const BLOCK_GAP: f32 = 0.6;
/// Cells taken by line numbers in a filtered block.
pub(crate) const NUM_CELLS: u16 = 6;
/// Search-match markers drawn at most (distinct lines).
const MAX_MATCH_TICKS: usize = 2000;

/// What the list needs from outside the pane.
#[derive(Clone, Copy)]
pub(crate) struct ListCtx {
    pub id: PaneId,
    pub threshold: usize,
    pub hover: Option<u64>,
    pub cell: CellMetrics,
    pub small: CellMetrics,
    pub scale: f32,
    /// Keys go to this pane's editor (draws the cursor of a running command).
    pub cursor: Option<(bool, bool)>,
}

/// A link found in a line: cells and text.
#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub start: u32,
    pub end: u32,
    pub text: String,
}

#[derive(Clone, Debug)]
pub(crate) enum Kind {
    Header,
    /// Wrapped row `k` of the command, bytes `a..e`.
    Command {
        k: usize,
        a: usize,
        e: usize,
    },
    /// A logical output line, drawn from `y` (its first row; may start above the view).
    Line {
        line: usize,
        cols: u16,
        numbered: bool,
        links: Vec<Link>,
    },
    Dropped(u64),
    FoldRow {
        hidden: usize,
        matches: usize,
    },
    Collapsed(usize),
    Gap(usize),
    NoLines,
    Strip,
    Live(usize),
    /// A plugin result: its rows (the first is the label).
    Result(f32),
}

#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub y: f32,
    /// Index into `session.blocks`.
    pub b: usize,
    pub kind: Kind,
}

/// A block on screen: its index, top and bottom (pixels, unclipped).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placed {
    pub b: usize,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Plan {
    pub rows: Vec<Row>,
    pub blocks: Vec<Placed>,
    /// "··· N blocks hidden" rows: (y, count).
    pub hidden: Vec<(f32, usize)>,
    /// Block index of the pinned header, and "line N / total" for it.
    pub sticky: Option<(usize, Option<(usize, usize)>)>,
    pub geom: Option<ListGeom>,
    /// Marker ticks: (y, colour kind 0 = block, 1 = failed block, 2 = match).
    pub ticks: Vec<(f32, u8)>,
    pub hits: Vec<(Rect, Hit)>,
    /// Top-left of the live screen, if on screen.
    pub screen_origin: Option<(f32, f32)>,
    /// Images in frozen output that are (partly) in view (FEATURES §20).
    pub images: Vec<crate::images::Placed>,
}

#[derive(Clone, Debug)]
enum Seg<'a> {
    Header,
    Cmd(u32),
    Strip,
    /// All output lines (with the "lines dropped" marker).
    All,
    Range(usize, usize),
    Fold(usize),
    /// Line-filtered: the shown lines, wrapped at `cols`.
    Shown(&'a [u32], u16),
    Collapsed(usize),
    NoLines,
    Live(u32),
    /// A plugin's answer under the block: a label row, then the view.
    Result(f32),
}

/// Rows a plugin's result takes: a label row plus its view (at most 40 rows).
fn result_rows(view: &tb_plugin::ViewNode, c: &ListCtx, cols: u16) -> f32 {
    let t = Tones::sizing();
    let ctx = crate::viewdraw::ViewCtx {
        t: &t,
        cell: c.cell,
        small: c.small,
        scale: c.scale,
        pointer: (-1.0, -1.0),
        find: None,
        find_cur: 0,
    };
    let area = Rect::new(0.0, 0.0, cols.saturating_sub(NUM_CELLS) as f32 * c.cell.width, 1.0e6);
    let h = crate::viewdraw::draw(view, area, 0.0, &ctx).height;
    1.0 + (h / c.cell.height).ceil().min(40.0)
}

fn seg_rows(seg: &Seg, out: &FrozenLines, cols: u16) -> f32 {
    match seg {
        Seg::Header | Seg::Strip | Seg::Fold(_) | Seg::Collapsed(_) | Seg::NoLines => 1.0,
        Seg::Cmd(n) | Seg::Live(n) => *n as f32,
        Seg::Result(n) => *n,
        Seg::All => out.rows(cols) as f32,
        Seg::Range(a, b) => (out.rows_before(cols, *b) - out.rows_before(cols, *a)) as f32,
        Seg::Shown(lines, c) => {
            let mut rows = 0u32;
            let mut prev: Option<u32> = None;
            for &l in lines.iter() {
                if prev.is_some_and(|p| l > p + 1) {
                    rows += 1;
                }
                rows += out.line_rows(l as usize, *c);
                prev = Some(l);
            }
            rows as f32
        }
    }
}

fn segs<'a>(b: &Block, ui: &'a PaneUi, s: &Session, cols: u16, threshold: usize, c: &ListCtx) -> Vec<Seg<'a>> {
    let mut v = vec![Seg::Header];
    if b.kind == BlockKind::Command {
        v.push(Seg::Cmd(wrap(&b.command, cols as usize - 2).len() as u32));
    }
    let n = b.out.len();
    if ui.collapsed(b.id) && n > 0 {
        v.push(Seg::Collapsed(n));
    } else if let Some(lf) = ui.line_filter(b.id) {
        v.push(Seg::Strip);
        match &lf.shown {
            None => v.push(Seg::All),
            Some(lines) if lines.is_empty() => v.push(Seg::NoLines),
            Some(lines) => v.push(Seg::Shown(lines, cols.saturating_sub(NUM_CELLS).max(8))),
        }
    } else if ui.folded(b, threshold) {
        v.push(Seg::Range(0, FOLD_HEAD));
        v.push(Seg::Fold(n - FOLD_HEAD - FOLD_TAIL));
        v.push(Seg::Range(n - FOLD_TAIL, n));
    } else if n > 0 {
        v.push(Seg::All);
    }
    if let Some(r) = ui.results.get(&b.id) {
        v.push(Seg::Result(result_rows(&r.view, c, cols)));
    }
    if b.live && !s.emu.modes().alt_screen {
        v.push(Seg::Live(s.emu.used_rows() as u32));
    }
    v
}

/// Rows from the block's top to `line` (-1 = the command) in its current presentation.
fn line_offset(segs: &[Seg], out: &FrozenLines, cols: u16, line: i32) -> Option<f32> {
    let mut at = 0.0;
    for seg in segs {
        match seg {
            Seg::Cmd(_) if line < 0 => return Some(at),
            Seg::All if line >= 0 => {
                let l = line as usize;
                let marker = out.dropped().is_some_and(|(_, m)| l >= m) as u32;
                return Some(at + (out.rows_before(cols, l) + marker) as f32);
            }
            Seg::Range(a, b) if line >= 0 && (*a..*b).contains(&(line as usize)) => {
                return Some(at + (out.rows_before(cols, line as usize) - out.rows_before(cols, *a)) as f32);
            }
            Seg::Shown(lines, c) if line >= 0 => {
                let mut rows = 0u32;
                let mut prev: Option<u32> = None;
                for &l in lines.iter() {
                    if prev.is_some_and(|p| l > p + 1) {
                        rows += 1;
                    }
                    if l as i32 == line {
                        return Some(at + rows as f32);
                    }
                    rows += out.line_rows(l as usize, *c);
                    prev = Some(l);
                }
            }
            Seg::Collapsed(_) => return Some(at),
            _ => {}
        }
        at += seg_rows(seg, out, cols);
    }
    None
}

enum Item {
    Block(usize, f32),
    Hidden(usize),
}

fn link_matcher() -> &'static Matcher {
    static M: OnceLock<Matcher> = OnceLock::new();
    M.get_or_init(|| {
        let q = Query {
            text: r#"https?://[^\s<>"'`]+[^\s<>"'`.,;:!?)\]}]|(?:~|\.{1,2})?/?(?:[\w.@+-]+/)*[\w@+-][\w.@+-]*\.[A-Za-z0-9]{1,8}:\d+(?::\d+)?"#
                .into(),
            case: true,
            regex: true,
        };
        Matcher::new(&q).unwrap().unwrap()
    })
}

/// Links in a line (FEATURES §3, §8.4): URLs and `path:line[:col]`.
pub(crate) fn links_in(s: &str, rules: &[tb_app::view::DecoRule]) -> Vec<Link> {
    let mut v = Vec::new();
    if s.contains(':') {
        link_matcher().find_spans(s, |r, a, b| v.push(Link { start: a, end: b, text: s[r].to_string() }));
    }
    // Plugin decoration rules with `action = "open"` add links (not over an existing one).
    for rule in rules.iter().filter(|r| r.open) {
        rule.matcher.find_spans(s, |r, a, b| {
            if !v.iter().any(|l| a < l.end && b > l.start) {
                v.push(Link { start: a, end: b, text: s[r].to_string() });
            }
        });
    }
    v.sort_by_key(|l| l.start);
    v
}

/// Lay out the visible part of the block list in `list`. `clip` is the pane content
/// (block highlights and the gutter span it).
pub(crate) fn plan(
    pane: &tb_app::TerminalPane,
    s: &Session,
    list: Rect,
    clip: Rect,
    cols: u16,
    cell: CellMetrics,
    c: &ListCtx,
) -> Plan {
    let ui = &pane.ui;
    let ch = cell.height;
    let sc = c.scale;
    let mut p = Plan::default();
    let searching = ui.search.active();
    let results = ui.search.results.as_ref().filter(|_| searching);
    // Freed images take one row: update which lines collapse before measuring.
    crate::images::sync_collapsed(s);

    // ---- pass 1: heights ----
    let mut items: Vec<(Item, f32)> = Vec::new(); // (item, top row)
    let mut total = 0.0f32;
    let mut hidden_run = 0usize;
    let mut all_segs: Vec<Option<Vec<Seg>>> = Vec::with_capacity(s.blocks.len());
    for (i, b) in s.blocks.iter().enumerate() {
        if !ui.visible(b) {
            hidden_run += 1;
            all_segs.push(None);
            continue;
        }
        if hidden_run > 0 {
            items.push((Item::Hidden(hidden_run), total));
            total += 1.0 + BLOCK_GAP;
            hidden_run = 0;
        }
        let sg = segs(b, ui, s, cols, c.threshold, c);
        let h: f32 = sg.iter().map(|g| seg_rows(g, &b.out, cols)).sum();
        items.push((Item::Block(i, h), total));
        total += h + BLOCK_GAP;
        all_segs.push(Some(sg));
    }
    if hidden_run > 0 {
        items.push((Item::Hidden(hidden_run), total));
        total += 1.0 + BLOCK_GAP;
    }
    let startup_rows = if s.phase == tb_term::Phase::Startup { s.emu.content_rows() } else { 0 };
    total += startup_rows as f32;

    // ---- scroll (rows from the bottom), resolving a pending target ----
    let view = (list.h / ch).max(1.0);
    let max_scroll = (total - view).max(0.0).ceil();
    let mut scroll = pane.scroll.min(max_scroll);
    if let Some(target) = ui.scroll_to {
        let (id, line) = match target {
            ScrollTarget::Block(id) => (id, None),
            ScrollTarget::Line(id, l) => (id, Some(l)),
        };
        let found = items.iter().find_map(|(it, top)| match it {
            Item::Block(i, _) if s.blocks[*i].id == id => Some((*i, *top)),
            _ => None,
        });
        if let Some((i, top)) = found {
            let row = match line {
                None => Some(top),
                Some(l) => all_segs[i]
                    .as_ref()
                    .and_then(|sg| line_offset(sg, &s.blocks[i].out, cols, l))
                    .map(|o| top + o - (view / 2.0).floor()),
            };
            if let Some(row) = row {
                scroll = (total - view - row.max(0.0)).round().clamp(0.0, max_scroll);
            }
        }
    }
    let top_row = if total <= view { 0.0 } else { (total - view - scroll).max(0.0) };
    let origin = list.y - top_row * ch;
    let bottom = list.y + list.h;
    let y_of = |row: f32| origin + row * ch;

    // ---- pass 2: visible rows ----
    for (it, top) in &items {
        let (i, h) = match it {
            Item::Hidden(n) => {
                let y = y_of(*top);
                if y + ch > list.y && y < bottom {
                    p.hidden.push((y, *n));
                    p.hits.push((Rect::new(list.x, y, list.w, ch), Hit::HiddenRun(c.id)));
                }
                continue;
            }
            Item::Block(i, h) => (*i, *h),
        };
        let (y0, y1) = (y_of(*top), y_of(*top + h));
        if y1 <= list.y {
            continue;
        }
        if y0 >= bottom {
            break;
        }
        let b = &s.blocks[i];
        p.blocks.push(Placed { b: i, top: y0, bottom: y1 });
        let area = Rect::new(clip.x, y0.max(list.y), clip.w, y1.min(bottom) - y0.max(list.y));
        p.hits.push((area, Hit::Block(c.id, b.id, BlockPart::Area)));
        let sg = all_segs[i].as_ref().unwrap();
        let mut at = *top;
        for seg in sg {
            let rows = seg_rows(seg, &b.out, cols);
            let (sy, ey) = (y_of(at), y_of(at + rows));
            if ey > list.y && sy < bottom {
                emit(&mut p, seg, b, i, sy, list, cols, ch, results, c, ui);
            }
            at += rows;
        }
    }
    if startup_rows > 0 {
        p.screen_origin = Some((list.x, y_of(total - startup_rows as f32)));
    }

    // ---- sticky header: the block crossing the top edge, with its header scrolled off ----
    if total > view
        && let Some(pl) = p.blocks.iter().find(|pl| pl.top < list.y - 0.5 && pl.bottom > list.y + ch)
    {
        let pos = p
            .rows
            .iter()
            .filter(|r| r.b == pl.b && r.y >= list.y + ch - 0.5)
            .find_map(|r| match r.kind {
                Kind::Line { line, .. } => Some(line + 1),
                _ => None,
            })
            .map(|n| (n, s.blocks[pl.b].out.len()));
        p.sticky = Some((pl.b, pos));
        let b = &s.blocks[pl.b];
        let r = Rect::new(clip.x, list.y, clip.w, ch);
        // The pinned header covers what is under it.
        p.hits.retain(|(h, hit)| {
            !(h.y < r.y + r.h && h.y + h.h > r.y && !matches!(hit, Hit::Block(_, _, BlockPart::Area)))
        });
        p.hits.push((r, Hit::Block(c.id, b.id, BlockPart::Sticky)));
        for (a, br, _) in block_buttons(b, ui, list.x + list.w, list.y, c) {
            p.hits.push((br, Hit::Block(c.id, b.id, BlockPart::Action(a))));
        }
    }

    // ---- scrollbar markers ----
    let gutter = Rect::new(clip.x + clip.w - (7.0 * sc).round(), list.y, (5.0 * sc).round(), list.h);
    if total > view {
        let frac = |row: f32| list.y + (row / total) * list.h;
        for (it, top) in &items {
            if let Item::Block(i, _) = it {
                p.ticks.push((frac(*top), s.blocks[*i].failed() as u8));
            }
        }
        if let Some(r) = results {
            let mut last: Option<(u64, i32)> = None;
            let mut n = 0;
            for m in &r.matches {
                if last == Some((m.block, m.line)) {
                    continue;
                }
                last = Some((m.block, m.line));
                n += 1;
                if n > MAX_MATCH_TICKS {
                    break;
                }
                let Some((i, top)) = items.iter().find_map(|(it, top)| match it {
                    Item::Block(i, _) if s.blocks[*i].id == m.block => Some((*i, *top)),
                    _ => None,
                }) else {
                    continue;
                };
                if let Some(o) = all_segs[i].as_ref().and_then(|sg| line_offset(sg, &s.blocks[i].out, cols, m.line)) {
                    p.ticks.push((frac(top + o), 2));
                }
            }
        }
        p.hits.push((Rect::new(gutter.x - 3.0 * sc, gutter.y, gutter.w + 6.0 * sc, gutter.h), Hit::Gutter(c.id)));
    }

    p.geom = Some(ListGeom { total, view, scroll, max_scroll, sticky: p.sticky.map(|(i, _)| s.blocks[i].id), gutter });
    crate::images::plan_list(&mut p, s, list, cell, c.id);
    p
}

/// Rows of one segment that are (partly) visible.
#[allow(clippy::too_many_arguments)]
fn emit(
    p: &mut Plan,
    seg: &Seg,
    b: &Block,
    i: usize,
    sy: f32,
    list: Rect,
    cols: u16,
    ch: f32,
    results: Option<&tb_app::view::Results>,
    c: &ListCtx,
    p_ui: &PaneUi,
) {
    let bottom = list.y + list.h;
    let first_row = ((list.y - sy) / ch).floor().max(0.0) as u32;
    let out = &b.out;
    let line_row = |p: &mut Plan, line: usize, y: f32, cols: u16, numbered: bool| {
        // Search highlights win over links (FEATURES §14.4).
        let has_matches = results.is_some_and(|r| !r.on_line(b.id, line as i32).is_empty());
        let links = if has_matches { Vec::new() } else { links_in(out.line_text(line), &p_ui.decorations) };
        let xb = list.x + if numbered { NUM_CELLS as f32 * c.cell.width } else { 0.0 };
        for l in &links {
            for rect in cell_rects(l.start, l.end, cols, y, xb, c.cell) {
                if rect.y + rect.h > list.y && rect.y < bottom {
                    p.hits.push((rect, Hit::Link(c.id, b.id, l.text.clone())));
                }
            }
        }
        p.rows.push(Row { y, b: i, kind: Kind::Line { line, cols, numbered, links } });
    };
    match seg {
        Seg::Header => {
            p.rows.push(Row { y: sy, b: i, kind: Kind::Header });
            p.hits.push((
                Rect::new(list.x - 8.0 * c.scale, sy, list.w + 8.0 * c.scale, ch),
                Hit::Block(c.id, b.id, BlockPart::Header),
            ));
            if shows_buttons(p_ui, b.id, c.hover) {
                for (a, r, _) in block_buttons(b, p_ui, list.x + list.w, sy, c) {
                    p.hits.push((r, Hit::Block(c.id, b.id, BlockPart::Action(a))));
                }
            }
        }
        Seg::Cmd(_) => {
            for (k, (a, e)) in wrap(&b.command, cols as usize - 2).into_iter().enumerate() {
                let y = sy + k as f32 * ch;
                if y + ch > list.y && y < bottom {
                    p.rows.push(Row { y, b: i, kind: Kind::Command { k, a, e } });
                }
            }
        }
        Seg::Strip => {
            p.rows.push(Row { y: sy, b: i, kind: Kind::Strip });
            if let Some(lf) = p_ui.line_filter(b.id) {
                let st = crate::find::strip_layout(b, lf, list, sy, ch, c);
                crate::find::strip_hits(&st, c.id, b.id, &mut p.hits);
            }
        }
        Seg::Fold(hidden) => {
            let matches = results.map_or(0, |r| r.in_lines(b.id, FOLD_HEAD, out.len() - FOLD_TAIL));
            p.rows.push(Row { y: sy, b: i, kind: Kind::FoldRow { hidden: *hidden, matches } });
            p.hits.push((Rect::new(list.x, sy, list.w, ch), Hit::Block(c.id, b.id, BlockPart::FoldRow)));
        }
        Seg::Collapsed(n) => {
            p.rows.push(Row { y: sy, b: i, kind: Kind::Collapsed(*n) });
            p.hits.push((Rect::new(list.x, sy, list.w, ch), Hit::Block(c.id, b.id, BlockPart::FoldRow)));
        }
        Seg::NoLines => p.rows.push(Row { y: sy, b: i, kind: Kind::NoLines }),
        Seg::Result(n) => {
            p.rows.push(Row { y: sy, b: i, kind: Kind::Result(*n) });
            let w = (3.0 * c.small.width).round();
            p.hits.push((Rect::new(list.x + list.w - w, sy, w, ch), Hit::Block(c.id, b.id, BlockPart::CloseResult)));
        }
        Seg::Live(n) => {
            p.rows.push(Row { y: sy, b: i, kind: Kind::Live(*n as usize) });
            p.screen_origin = Some((list.x, sy));
        }
        Seg::All => {
            let marker = out.dropped().map(|(n, at)| (n, at, out.rows_before(cols, at)));
            // Map the first visible row to a line, skipping the marker row.
            let (target, marker_shown_first) = match marker {
                Some((_, _, m)) if first_row > m => (first_row - 1, false),
                Some((_, _, m)) if first_row == m => (m, true),
                _ => (first_row, false),
            };
            let (mut line, row) = out.line_at_row(cols, target);
            let below = |l: usize| marker.is_some_and(|(_, at, _)| l >= at) as u32;
            let mut y = sy + (row + below(line)) as f32 * ch;
            if marker_shown_first && let Some((n, ..)) = marker {
                p.rows.push(Row { y: y - ch, b: i, kind: Kind::Dropped(n) });
            }
            while line < out.len() && y < bottom {
                if let Some((n, at, _)) = marker
                    && at == line
                    && !marker_shown_first
                    && line > 0
                {
                    p.rows.push(Row { y, b: i, kind: Kind::Dropped(n) });
                    y += ch;
                }
                line_row(p, line, y, cols, false);
                y += out.line_rows(line, cols) as f32 * ch;
                line += 1;
            }
        }
        Seg::Range(a, bnd) => {
            let base = out.rows_before(cols, *a);
            let (mut line, row) = out.line_at_row(cols, base + first_row);
            line = line.max(*a);
            let mut y = sy + (row.max(base) - base) as f32 * ch;
            while line < *bnd && y < bottom {
                line_row(p, line, y, cols, false);
                y += out.line_rows(line, cols) as f32 * ch;
                line += 1;
            }
        }
        Seg::Shown(lines, nc) => {
            let mut y = sy;
            let mut prev: Option<u32> = None;
            for &l in lines.iter() {
                if y >= bottom {
                    break;
                }
                if let Some(pv) = prev
                    && l > pv + 1
                {
                    if y + ch > list.y {
                        p.rows.push(Row { y, b: i, kind: Kind::Gap((l - pv - 1) as usize) });
                    }
                    y += ch;
                }
                let h = out.line_rows(l as usize, *nc) as f32 * ch;
                if y + h > list.y {
                    line_row(p, l as usize, y, *nc, true);
                }
                y += h;
                prev = Some(l);
            }
        }
    }
}

/// Rects of cells `start..end` of a logical line drawn from (`x0`, `y`), wrapped at `cols`.
fn cell_rects(start: u32, end: u32, cols: u16, y: f32, x0: f32, cell: CellMetrics) -> Vec<Rect> {
    let (cw, ch) = (cell.width, cell.height);
    let cols = cols.max(1) as u32;
    let mut v = Vec::new();
    let mut a = start;
    while a < end {
        let row = a / cols;
        let row_end = ((row + 1) * cols).min(end);
        v.push(Rect::new(x0 + (a % cols) as f32 * cw, y + row as f32 * ch, (row_end - a) as f32 * cw, ch));
        a = row_end;
    }
    v
}

/// Whether a plugin's block action shows on this block. `output_is_json` is a cheap check
/// (the output starts with `{`/`[` and ends with `}`/`]`); the plugin does the real parsing.
fn plugin_action_applies(b: &Block, when: tb_plugin::manifest::When) -> bool {
    use tb_plugin::manifest::When;
    match when {
        When::Always => true,
        When::ExitNonzero => b.exit.is_some_and(|c| c != 0),
        When::OutputIsJson => {
            let n = b.out.len();
            if n == 0 {
                return false;
            }
            let first = (0..n).map(|i| b.out.line_text(i).trim()).find(|l| !l.is_empty()).unwrap_or("");
            let last = (0..n).rev().map(|i| b.out.line_text(i).trim()).find(|l| !l.is_empty()).unwrap_or("");
            (first.starts_with('{') || first.starts_with('[')) && (last.ends_with('}') || last.ends_with(']'))
        }
    }
}

/// The buttons of a block header, right-aligned at `right` (FEATURES §3): (action, rect,
/// label), left to right.
pub(crate) fn block_buttons(
    b: &Block,
    ui: &PaneUi,
    right: f32,
    y: f32,
    c: &ListCtx,
) -> Vec<(BlockAction, Rect, String)> {
    let m = c.small;
    let s = c.scale;
    let n = b.out.len();
    let mut items: Vec<(BlockAction, String)> = Vec::new();
    if n > 0 && !b.live {
        items.push((BlockAction::FilterLines, "filter lines".into()));
    }
    if n > 0 {
        items.push((BlockAction::Fold, if ui.collapsed(b.id) { "unfold" } else { "fold" }.into()));
        items.push((BlockAction::CopyOutput, "copy".into()));
    }
    if b.kind == BlockKind::Command {
        items.push((BlockAction::CopyCommand, "copy cmd".into()));
        if !b.live {
            items.push((BlockAction::Rerun, "re-run".into()));
        }
        // Plugin actions (FEATURES §8.4): on finished blocks that match their `when`.
        if !b.live {
            for (i, d) in ui.block_actions.iter().enumerate() {
                if plugin_action_applies(b, d.when) {
                    items.push((BlockAction::Plugin(i as u16), d.label.clone()));
                }
            }
        }
    }
    let ch = c.cell.height;
    let bh = (m.height + 2.0 * s).round().min(ch);
    let by = y + ((ch - bh) / 2.0).round();
    let mut x = right;
    let mut out = Vec::new();
    for (a, label) in items.into_iter().rev() {
        let w = (width(&label) as f32 * m.width + 12.0 * s).round();
        x -= w;
        out.push((a, Rect::new(x, by, w, bh), label));
        x -= 2.0 * s;
    }
    out.reverse();
    out
}

/// Show a block's buttons: hovered, selected or pinned.
pub(crate) fn shows_buttons(ui: &PaneUi, id: u64, hover: Option<u64>) -> bool {
    hover == Some(id) || ui.selected == Some(id)
}

// =====================================================================================
// drawing

fn status(b: &Block, t: &Tones) -> (String, Rgba) {
    match (b.kind, b.live, b.exit) {
        (BlockKind::Startup, _, _) => ("shell startup".to_string(), t.warn),
        (_, true, _) => ("◐ running".to_string(), t.warn),
        (_, false, Some(0)) => ("✓ 0".to_string(), t.ok),
        (_, false, Some(c)) => (format!("✗ {c}"), t.err),
        (_, false, None) => ("✓".to_string(), t.dim),
    }
}

/// Header text: status · duration · cwd · start time · lines · matches.
#[allow(clippy::too_many_arguments)]
fn draw_header(
    p: &mut Painter,
    b: &Block,
    ui: &PaneUi,
    x0: f32,
    y: f32,
    max_x: f32,
    t: &Tones,
    sticky: Option<Option<(usize, usize)>>,
) {
    let (st, color) = status(b, t);
    let mut x = p.text(x0, y, &st, color, false, max_x);
    let mut parts: Vec<(String, Rgba)> = Vec::new();
    match b.duration {
        Some(d) => parts.push((fmt_duration(d), t.dim)),
        None if b.live => parts.push((fmt_duration(b.started.elapsed()), t.dim)),
        None => {}
    }
    if let Some(cwd) = &b.cwd {
        parts.push((short_path(cwd), t.dim));
    }
    if sticky.is_none() {
        parts.push((hms(b.started_at), t.dim));
        let n = b.out.len() + b.out.dropped().map_or(0, |(d, _)| d as usize);
        if n > 0 && !b.live {
            parts.push((format!("{n} line{}", if n == 1 { "" } else { "s" }), t.dim));
        }
    }
    // Counts from plugins' decoration rules ("2 errors").
    if let Some(counts) = ui.deco_counts.get(&b.id) {
        for (label, tone, n) in counts {
            let plural = if *n == 1 || label.ends_with('s') { "" } else { "s" };
            parts.push((format!("{n} {label}{plural}"), crate::viewdraw::tone_color(t, Some(*tone))));
        }
    }
    if let Some(n) = ui.search.results.as_ref().filter(|_| ui.search.active()).and_then(|r| r.per_block.get(&b.id)) {
        parts.push((format!("{n} match{}", if *n == 1 { "" } else { "es" }), t.warn));
    }
    for (part, c) in parts {
        x = p.text(x, y, "  ", t.dim, false, max_x);
        x = p.text(x, y, &part, c, false, max_x);
    }
    if let Some(pos) = sticky {
        if b.kind == BlockKind::Command {
            x = p.text(x, y, "  ❯ ", t.accent, false, max_x);
            let first = b.command.lines().next().unwrap_or("");
            x = p.text(x, y, first, t.fg, true, max_x);
        }
        if let Some((n, total)) = pos {
            x = p.text(x, y, "  ", t.dim, false, max_x);
            p.text(x, y, &format!("line {n} / {total}  ↑ top"), t.accent, false, max_x);
        }
    }
}

fn draw_buttons(
    layer: &mut Layer,
    buttons: &[(BlockAction, Rect, String)],
    c: &ListCtx,
    pointer: (f32, f32),
    t: &Tones,
    bg: Rgba,
) {
    let Some(first) = buttons.first() else { return };
    let s = c.scale;
    let last = buttons.last().unwrap().1;
    let group = Rect::new(first.1.x - 4.0 * s, first.1.y, last.x + last.w - first.1.x + 4.0 * s, first.1.h);
    layer.quads.push(Quad::rounded(group, bg, 4.0 * s));
    for (_, r, label) in buttons {
        let hovered = crate::contains(*r, pointer.0, pointer.1);
        if hovered {
            layer.quads.push(Quad::rounded(*r, t.hover, 4.0 * s));
        }
        let ty = r.y + ((r.h - c.small.height) / 2.0).round();
        small_text(layer, c.small, r.x + 6.0 * s, ty, label, if hovered { t.fg } else { t.dim }, r.w);
    }
}

/// Paint a plan. Returns the layers (list, then pinned header and markers above it).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    plan: &Plan,
    pane: &tb_app::TerminalPane,
    s: &Session,
    list: Rect,
    clip: Rect,
    cell: CellMetrics,
    c: &ListCtx,
    pointer: (f32, f32),
    t: &Tones,
) -> Vec<Layer> {
    let ui = &pane.ui;
    let (cw, ch) = (cell.width, cell.height);
    let sc = c.scale;
    let palette = s.emu.palette();
    let palette = &*palette;
    let mut p = Painter::new(Rect::new(clip.x, list.y, clip.w, list.h), cell, sc);
    let x0 = list.x;
    let max_x = list.x + list.w;
    let results = ui.search.results.as_ref().filter(|_| ui.search.active());
    let current = ui.search.current.and_then(|i| results.and_then(|r| r.matches.get(i)).copied());
    let mark = t.warn.with_alpha(0.30);
    let mark_cur = t.warn;

    // Block backgrounds: selection, failed edge.
    for pl in &plan.blocks {
        let b = &s.blocks[pl.b];
        let h = pl.bottom - pl.top;
        if ui.selected == Some(b.id) {
            let r = Rect::new(clip.x + 3.0 * sc, pl.top - 2.0 * sc, clip.w - 6.0 * sc, h + 4.0 * sc);
            p.layer.quads.push(Quad::rounded(r.inset(-p.line), t.accent.with_alpha(0.35), 7.0 * sc));
            p.layer.quads.push(Quad::rounded(r, t.k.tint, 6.0 * sc));
            p.layer.quads.push(Quad::rounded(r, t.accent.with_alpha(0.10), 6.0 * sc));
        }
        if b.failed() {
            let edge = (3.0 * sc).round();
            p.layer.quads.push(Quad::rounded(Rect::new(x0 - 6.0 * sc, pl.top, edge, h), t.err, edge / 2.0));
        }
    }

    let hl = |p: &mut Painter, start: u32, end: u32, cols: u16, y: f32, xbase: f32, cur: bool| {
        let cols = cols.max(1) as u32;
        let mut a = start;
        while a < end {
            let row = a / cols;
            let row_end = ((row + 1) * cols).min(end);
            let r = Rect::new(xbase + (a % cols) as f32 * cw, y + row as f32 * ch, (row_end - a) as f32 * cw, ch);
            p.layer.quads.push(Quad::rounded(r, if cur { mark_cur } else { mark }, 2.0 * sc));
            a = row_end;
        }
    };

    let mut button_layers: Vec<(u64, f32)> = Vec::new();
    let mut result_views: Vec<(Rect, tb_plugin::ViewNode)> = Vec::new();
    for row in &plan.rows {
        let b = &s.blocks[row.b];
        let y = row.y;
        match &row.kind {
            Kind::Header => {
                draw_header(&mut p, b, ui, x0, y, max_x, t, None);
                if shows_buttons(ui, b.id, c.hover) && plan.sticky.map(|(i, _)| i) != Some(row.b) {
                    button_layers.push((b.id, y));
                }
            }
            Kind::Command { k, a, e } => {
                let prompt = if b.failed() { t.err } else { t.accent };
                if *k == 0 {
                    p.text(x0, y, "❯", prompt, false, max_x);
                }
                if let Some(r) = results {
                    let row_start: u32 = b.command[..*a].chars().map(char_width).sum();
                    let row_w: u32 = b.command[*a..*e].chars().map(char_width).sum();
                    for m in r.on_line(b.id, -1) {
                        let (s0, e0) = (m.start.max(row_start), m.end.min(row_start + row_w));
                        if s0 < e0 {
                            let cur = current == Some(*m);
                            hl(&mut p, s0 - row_start, e0 - row_start, u16::MAX, y, x0 + 2.0 * cw, cur);
                        }
                    }
                }
                p.text(x0 + 2.0 * cw, y, &b.command[*a..*e], t.fg, true, max_x);
            }
            Kind::Line { line, cols, numbered, links } => {
                let xb = if *numbered { x0 + NUM_CELLS as f32 * cw } else { x0 };
                if *numbered {
                    let num = format!("{:>5}", line + 1);
                    p.text(x0, y, &num, t.dim.with_alpha(0.6), false, max_x);
                }
                if let Some(r) = results {
                    for m in r.on_line(b.id, *line as i32) {
                        hl(&mut p, m.start, m.end, *cols, y, xb, current == Some(*m));
                    }
                }
                let out = &b.out;
                let top = list.y;
                let bottom = list.y + list.h;
                let colsu = *cols as u32;
                let mut li = 0usize;
                // Text on the current match is drawn dark on its bright mark.
                let cur_cells = current.filter(|m| m.block == b.id && m.line == *line as i32).map(|m| m.start..m.end);
                out.visit_line(*line, |off, ch_, style| {
                    if tb_term::images::is_marker(ch_) {
                        return;
                    }
                    let (fg, bg) = tb_term::resolve_style(style, palette);
                    let mut attr = style.attr;
                    while li < links.len() && links[li].end <= off {
                        li += 1;
                    }
                    let in_link = links.get(li).is_some_and(|l| l.start <= off && off < l.end);
                    let r = (off / colsu) as f32;
                    let col = (off % colsu) as f32;
                    let cy = y + r * ch;
                    if cy + ch > top && cy < bottom {
                        let wide = ch_.width().unwrap_or(1) == 2;
                        let fg_c = if cur_cells.as_ref().is_some_and(|r| r.contains(&off)) {
                            t.bg
                        } else if in_link {
                            attr |= tb_term::attr::UNDERLINE;
                            t.accent
                        } else {
                            rgba(fg)
                        };
                        p.cell(xb + col * cw, cy, ch_, wide, fg_c, bg.map(rgba), attr);
                    }
                });
            }
            Kind::Dropped(n) => {
                p.text(x0, y, &format!("··· {n} lines dropped (scrollback cap)"), t.dim, false, max_x);
            }
            Kind::FoldRow { hidden, matches } => {
                let r = Rect::new(x0, y + 2.0 * sc, list.w, ch - 4.0 * sc);
                let hovered = crate::contains(r, pointer.0, pointer.1);
                p.layer.quads.push(Quad::rounded(r, t.hover, 5.0 * sc));
                let ty = y + ((ch - c.small.height) / 2.0).round();
                let mut x = small_text(
                    &mut p.layer,
                    c.small,
                    x0 + 8.0 * sc,
                    ty,
                    &format!("··· {hidden} lines folded"),
                    if hovered { t.fg } else { t.dim },
                    max_x - x0,
                );
                if *matches > 0 {
                    x = small_text(&mut p.layer, c.small, x, ty, " · ", t.dim, max_x - x);
                    x = small_text(
                        &mut p.layer,
                        c.small,
                        x,
                        ty,
                        &format!("{matches} matches inside"),
                        t.warn,
                        max_x - x,
                    );
                }
                let x =
                    small_text(&mut p.layer, c.small, x, ty, " · show all (⌘.) · ⌥⌘F filter lines", t.dim, max_x - x);
                let th = (ch - 6.0 * sc).round();
                crate::images::draw_thumbs(&mut p.layer, s, b.id, x + 4.0 * sc, y + 3.0 * sc, th, max_x);
            }
            Kind::Collapsed(n) => {
                let r = Rect::new(x0, y + 2.0 * sc, list.w, ch - 4.0 * sc);
                p.layer.quads.push(Quad::rounded(r, t.hover, 5.0 * sc));
                let ty = y + ((ch - c.small.height) / 2.0).round();
                let x = small_text(
                    &mut p.layer,
                    c.small,
                    x0 + 8.0 * sc,
                    ty,
                    &format!("folded · {n} lines · click to show"),
                    t.dim,
                    list.w,
                );
                let th = (ch - 6.0 * sc).round();
                crate::images::draw_thumbs(&mut p.layer, s, b.id, x + 4.0 * sc, y + 3.0 * sc, th, max_x);
            }
            Kind::Gap(n) => {
                let ty = y + ((ch - c.small.height) / 2.0).round();
                small_text(
                    &mut p.layer,
                    c.small,
                    x0 + NUM_CELLS as f32 * cw,
                    ty,
                    &format!("··· {n} lines"),
                    t.dim,
                    list.w,
                );
            }
            Kind::NoLines => {
                let ty = y + ((ch - c.small.height) / 2.0).round();
                small_text(&mut p.layer, c.small, x0, ty, "no matching lines", t.dim, list.w);
            }
            Kind::Strip => {}
            Kind::Result(n) => {
                if let Some(r) = ui.results.get(&b.id) {
                    let ty = y + ((ch - c.small.height) / 2.0).round();
                    p.layer.quads.push(Quad::rounded(
                        Rect::new(x0, y + 2.0 * sc, list.w, n * ch - 4.0 * sc),
                        t.k.editor_bg,
                        5.0 * sc,
                    ));
                    let x = small_text(
                        &mut p.layer,
                        c.small,
                        x0 + 8.0 * sc,
                        ty,
                        &format!("⬡ {} · {}", r.plugin, r.label),
                        t.accent,
                        list.w,
                    );
                    let _ = x;
                    let cx = max_x - (3.0 * c.small.width).round() + c.small.width;
                    small_text(&mut p.layer, c.small, cx, ty, "✕", t.dim, c.small.width * 2.0);
                    let area = Rect::new(
                        x0 + NUM_CELLS as f32 * cw,
                        y + ch,
                        (list.w - NUM_CELLS as f32 * cw).max(0.0),
                        (n - 1.0) * ch,
                    );
                    result_views.push((area, r.view.clone()));
                }
            }
            Kind::Live(n) => {
                let cur = if pane.mode == InputMode::Running { c.cursor } else { None };
                draw_grid(&mut p, &s.emu, (x0, y), *n, cur, t);
                crate::images::draw_grid_images(&mut p.layer, s, (x0, y), *n, list.w, cell);
            }
        }
    }
    crate::images::draw_list(&mut p.layer, plan, cell, c.small, t);
    for (y, n) in &plan.hidden {
        let r = Rect::new(x0, y + 2.0 * sc, list.w, ch - 4.0 * sc);
        let hovered = crate::contains(r, pointer.0, pointer.1);
        crate::dashed(&mut p.layer, r, t.line.with_alpha(0.9), p.line, 4.0 * sc, 3.0 * sc);
        let ty = y + ((ch - c.small.height) / 2.0).round();
        let label = format!("··· {n} block{} hidden by filter · show", if *n == 1 { "" } else { "s" });
        small_text(&mut p.layer, c.small, x0 + 10.0 * sc, ty, &label, if hovered { t.fg } else { t.dim }, list.w);
    }
    // Startup output still printing (or asking something): live.
    if s.phase == tb_term::Phase::Startup
        && let Some(o) = plan.screen_origin
    {
        draw_grid(&mut p, &s.emu, o, s.emu.content_rows(), c.cursor, t);
        crate::images::draw_grid_images(&mut p.layer, s, o, s.emu.content_rows(), list.w, cell);
    }
    let mut layers = vec![p.layer];
    for (area, view) in &result_views {
        let ctx = crate::viewdraw::ViewCtx {
            t,
            cell,
            small: c.small,
            scale: sc,
            pointer: (-1.0, -1.0),
            find: None,
            find_cur: 0,
        };
        let out = crate::viewdraw::draw(view, *area, 0.0, &ctx);
        layers.push(out.layers.into_iter().next().unwrap_or_default());
    }

    // Above the list: line-filter strips, block buttons, the pinned header, markers.
    let mut top = Layer { clip: Some(Rect::new(clip.x, list.y, clip.w, list.h)), ..Default::default() };
    for row in &plan.rows {
        if let Kind::Strip = row.kind {
            let b = &s.blocks[row.b];
            if let Some(lf) = ui.line_filter(b.id) {
                let focused = ui.focus == Focus::LineFilter(b.id);
                crate::find::draw_strip(&mut top, b, lf, list, row.y, ch, c, focused, pointer, t);
            }
        }
    }
    for (id, y) in button_layers {
        if let Some(b) = s.blocks.iter().find(|b| b.id == id) {
            let bt = block_buttons(b, ui, max_x, y, c);
            let bg = t.k.tint;
            draw_buttons(&mut top, &bt, c, pointer, t, bg);
        }
    }
    if let Some((bi, pos)) = plan.sticky {
        let b = &s.blocks[bi];
        // Cover down to the first row that starts below the header (rows are not aligned
        // to the list top: blocks are spaced by fractions of a row).
        let cover = plan.rows.iter().map(|r| r.y).filter(|&y| y >= list.y + ch - 0.5).fold(f32::INFINITY, f32::min);
        let cover = if cover - list.y < 2.0 * ch { cover } else { list.y + ch };
        let r = Rect::new(clip.x, list.y, clip.w, cover - list.y);
        top.quads.push(Quad::new(r, t.k.tint.with_alpha(0.97)));
        top.quads.push(Quad::new(Rect::new(r.x, r.y + r.h - p_line(sc), r.w, p_line(sc)), t.line));
        top.quads.push(Quad::new(Rect::new(r.x, r.y + r.h, r.w, 3.0 * sc), Rgba::new(0.0, 0.0, 0.0, 0.18)));
        let mut hp = Painter::new(Rect::new(clip.x, list.y, clip.w, list.h), cell, sc);
        draw_header(&mut hp, b, ui, x0, list.y, max_x, t, Some(pos));
        top.quads.extend(hp.layer.quads);
        top.glyphs.extend(hp.layer.glyphs);
        let bt = block_buttons(b, ui, max_x, list.y, c);
        if crate::contains(r, pointer.0, pointer.1) || ui.selected == Some(b.id) {
            draw_buttons(&mut top, &bt, c, pointer, t, t.k.tint);
        }
    }
    if let Some(g) = plan.geom.filter(|g| g.total > g.view) {
        let gr = g.gutter;
        for (y, k) in &plan.ticks {
            let (color, h, inset) = match k {
                0 => (t.dim.with_alpha(0.5), p_line(sc), 0.0),
                1 => (t.err, 3.0 * sc, 0.0),
                _ => (t.warn, 2.0 * sc, 1.0 * sc),
            };
            top.quads.push(Quad::new(Rect::new(gr.x + inset, y.min(gr.y + gr.h - h), gr.w - 2.0 * inset, h), color));
        }
        // The scroll position: a faint thumb.
        let thumb_h = (g.view / g.total * gr.h).max(12.0 * sc);
        let top_row = (g.total - g.view - g.scroll).max(0.0);
        let ty = gr.y + top_row / g.total * gr.h;
        top.quads.push(Quad::rounded(Rect::new(gr.x, ty, gr.w, thumb_h), t.fg.with_alpha(0.10), gr.w / 2.0));
    }
    layers.push(top);
    let _ = FontStyle::default();
    layers
}

fn p_line(s: f32) -> f32 {
    (1.0 * s).round().max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(re: &str) -> tb_app::view::DecoRule {
        let q = Query { text: re.into(), case: true, regex: true };
        tb_app::view::DecoRule {
            plugin: "p".into(),
            matcher: std::sync::Arc::new(Matcher::new(&q).unwrap().unwrap()),
            open: true,
            count: None,
            tone: None,
        }
    }

    #[test]
    fn decoration_rules_add_links_but_not_over_built_in_ones() {
        let rules = [rule(r"\bsrc/[a-z_]+\.rs\b")];
        // `src/lib.rs` alone is only found by the rule; `src/lib.rs:3` is the built-in link.
        let l = links_in("see src/lib.rs now", &rules);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].start, l[0].end, l[0].text.as_str()), (4, 14, "src/lib.rs"));
        let l = links_in("at src/lib.rs:3 and src/main.rs", &rules);
        assert_eq!(l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["src/lib.rs:3", "src/main.rs"]);
        assert!(links_in("nothing here", &rules).is_empty());
    }
}
