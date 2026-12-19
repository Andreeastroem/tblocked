//! A terminal pane's content: the search bar (while open), the block list, and our input
//! editor pinned to the bottom; or the emulator grid over the whole body for a full-screen
//! app or a plain (Classic) terminal, with ⌘F highlighting matches on its screen.
//!
//! [`arrange`] decides where everything goes; `layout()` takes the hit regions from it
//! and `build()` draws it, so the two always agree.

use tb_app::view::Focus as UiFocus;
use tb_app::{Hit, InputMode, ListGeom, TerminalPane};
use tb_layout::PaneId;
use tb_scene::{CellMetrics, Layer, Quad, Rect};
use tb_term::{GridSize, Session};

use crate::Tones;
use crate::find::{Bar, bar_hits, bar_layout, draw_bar};
use crate::list::{ListCtx, Plan};
use crate::paint::{Painter, draw_grid};
use crate::width as tb_scene_width;

pub use crate::paint::{Clock, set_clock, short_path};

/// Where a pane's content goes.
pub(crate) struct PaneArea {
    /// The pane below its header: content is clipped to this.
    pub clip: Rect,
    /// `clip` minus the padding.
    pub body: Rect,
    pub grid: GridSize,
    pub cell: CellMetrics,
    pub small: CellMetrics,
    pub scale: f32,
}

/// Focus and blink state for drawing a pane's cursor and prompt.
#[derive(Clone, Copy)]
pub(crate) struct Focus {
    /// This pane is the focused one in its tab.
    pub pane: bool,
    /// The window has key focus.
    pub window: bool,
    /// The blink is in its visible half.
    pub blink_on: bool,
}

impl Focus {
    /// Keys typed now go to this pane.
    pub fn typing(&self) -> bool {
        self.pane && self.window
    }
}

/// What the pane needs from the app.
#[derive(Clone, Copy)]
pub(crate) struct PaneCtx {
    pub id: PaneId,
    pub threshold: usize,
    pub hover: Option<u64>,
    pub pointer: (f32, f32),
    pub focus: Focus,
}

#[derive(Default)]
pub(crate) struct PaneOut {
    pub layers: Vec<Layer>,
    /// Rows the block list can scroll up.
    pub max_scroll: f32,
    /// Top-left of the live emulator screen, if it is on screen.
    pub screen_origin: Option<(f32, f32)>,
}

struct Arranged {
    bar: Option<Bar>,
    full: bool,
    list: Rect,
    edit_rows: Vec<std::ops::Range<usize>>,
    caret: (usize, usize),
    plan: Option<Plan>,
    /// ⌘F over a full-screen app: (screen row, start cell, end cell).
    screen_matches: Vec<(usize, u32, u32)>,
    list_ctx: ListCtx,
}

fn arrange(pane: &TerminalPane, s: &Session, a: &PaneArea, c: &PaneCtx) -> Arranged {
    let sc = a.scale;
    let (cw, ch) = (a.cell.width, a.cell.height);
    let ui = &pane.ui;
    let full = matches!(pane.mode, InputMode::FullScreen | InputMode::Classic);
    let cursor = Some((c.focus.blink_on || !c.focus.typing(), c.focus.typing()));
    let list_ctx =
        ListCtx { id: c.id, threshold: c.threshold, hover: c.hover, cell: a.cell, small: a.small, scale: sc, cursor };

    // ⌘F over a full-screen app: matches on its visible screen only.
    let mut screen_matches = Vec::new();
    if full
        && ui.search.active()
        && let Some(m) = &ui.search.matcher
    {
        for row in 0..a.grid.rows as usize {
            let line = s.emu.screen_line(row);
            m.find_cells(&line, |st, e| screen_matches.push((row, st, e)));
        }
    }
    let bar = ui.search.open.then(|| bar_layout(pane, s, a.clip, a.small, sc, full.then_some(screen_matches.len())));
    if full {
        return Arranged {
            bar,
            full,
            list: a.body,
            edit_rows: Vec::new(),
            caret: (0, 0),
            plan: None,
            screen_matches,
            list_ctx,
        };
    }

    let cols = a.grid.cols;
    let editing = shows_input(pane);
    let (edit_rows, caret) = pane.editor.layout(cols as usize - 2);
    let input_h = if editing { (1 + edit_rows.len()) as f32 * ch + (6.0 * sc).round() } else { 0.0 };
    let top = match &bar {
        Some(b) => (b.rect.y + b.rect.h + 6.0 * sc).max(a.body.y),
        None => a.body.y,
    };
    let list = Rect::new(a.body.x, top, cols as f32 * cw, (a.body.y + a.body.h - input_h - top).max(0.0));
    let plan = crate::list::plan(pane, s, list, a.clip, cols, a.cell, &list_ctx);
    Arranged { bar, full, list, edit_rows, caret, plan: Some(plan), screen_matches, list_ctx }
}

/// For `layout()`: the content's hit regions and the block-list geometry.
pub(crate) fn hits(pane: &TerminalPane, a: &PaneArea, c: &PaneCtx) -> (Vec<(Rect, Hit)>, Option<ListGeom>) {
    let term = pane.term();
    let ar = arrange(pane, &term.session, a, c);
    let mut hits = Vec::new();
    let mut geom = None;
    if let Some(plan) = ar.plan {
        hits = plan.hits;
        geom = plan.geom;
    }
    if let Some(bar) = &ar.bar {
        bar_hits(bar, c.id, &mut hits);
    }
    (hits, geom)
}

pub(crate) fn draw_pane(pane: &TerminalPane, a: &PaneArea, c: &PaneCtx, t: &Tones) -> PaneOut {
    let mut out = PaneOut::default();
    let term = pane.term();
    let s = &term.session;
    let ar = arrange(pane, s, a, c);
    let ui = &pane.ui;
    let sc = a.scale;
    let (cw, ch) = (a.cell.width, a.cell.height);
    let focus = c.focus;
    // cursor = Some((blink phase on, typing here)).
    let cursor = Some((focus.blink_on || !focus.typing(), focus.typing()));

    if ar.full {
        let mut p = Painter::new(a.clip, a.cell, sc);
        let origin = (a.body.x, a.body.y);
        for &(row, st, e) in &ar.screen_matches {
            let r = Rect::new(origin.0 + st as f32 * cw, origin.1 + row as f32 * ch, (e - st) as f32 * cw, ch);
            p.layer.quads.push(Quad::rounded(r, t.warn.with_alpha(0.35), 2.0 * sc));
        }
        draw_grid(&mut p, &s.emu, origin, a.grid.rows as usize, cursor, t);
        crate::images::draw_grid_images(&mut p.layer, s, origin, a.grid.rows as usize, a.body.w, a.cell);
        out.screen_origin = Some(origin);
        out.layers.push(p.layer);
    } else if let Some(plan) = &ar.plan {
        out.max_scroll = plan.geom.map_or(0.0, |g| g.max_scroll);
        out.screen_origin = plan.screen_origin;
        out.layers.extend(crate::list::draw(plan, pane, s, ar.list, a.clip, a.cell, &ar.list_ctx, c.pointer, t));
        if shows_input(pane) {
            // The editor has the keys only when no search field or block selection does,
            // and not while the running program has them.
            let editor_focus = Focus {
                pane: focus.pane
                    && ui.focus == UiFocus::Editor
                    && ui.selected.is_none()
                    && !(pane.mode == InputMode::Running && pane.program_has_keys()),
                ..focus
            };
            crate::input::draw_input(pane, a, editor_focus, t, ar.list, &ar.edit_rows, ar.caret, &mut out);
            if pane.mode == InputMode::Running {
                // Say where the keys are going (they used to vanish into the running command).
                let n = pane.queued_len();
                let hint = if pane.program_has_keys() {
                    "keys go to the program · ⌘J types the next command".to_string()
                } else if n > 0 {
                    format!("{n} queued · runs after this command · ⌘J or click the output to type into it")
                } else {
                    "typing ahead: ↩ queues it · ⌘J or click the output to type into the program".to_string()
                };
                let mut l = Layer { clip: Some(a.clip), ..Default::default() };
                let w = tb_scene_width(&hint) as f32 * a.small.width;
                let x = (ar.list.x + ar.list.w - w).max(ar.list.x);
                crate::small_text(
                    &mut l,
                    a.small,
                    x,
                    ar.list.y + ar.list.h + 6.0 * sc + ((ch - a.small.height) / 2.0).round(),
                    &hint,
                    t.dim,
                    ar.list.w,
                );
                out.layers.push(l);
            }
        }
    }
    if let Some(bar) = &ar.bar {
        out.layers.push(draw_bar(bar, pane, focus.typing(), c.pointer, a.small, sc, t));
    }
    out
}

/// The input line is drawn at a prompt, while typing ahead, and while the program has the
/// keys but text typed ahead is waiting (so it doesn't vanish).
fn shows_input(pane: &TerminalPane) -> bool {
    pane.mode == InputMode::Editing
        || pane.typing_ahead()
        || (pane.mode == InputMode::Running && (!pane.editor.is_empty() || pane.queued_len() > 0))
}
