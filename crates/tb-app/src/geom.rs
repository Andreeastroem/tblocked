//! Where things are on screen. `tb-ui` computes a [`Geometry`] from the app state and the
//! window size; the app keeps the last one to size PTYs, move focus by direction and
//! hit-test the pointer. Physical pixels throughout.

use tb_layout::{Gap, PaneId};
use tb_scene::{CellMetrics, Rect};
use tb_term::GridSize;

use crate::actions::Action;
use crate::theme_edit::ThemeHit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneButton {
    Magnify,
    Close,
}

/// What is under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Tab(usize),
    TabClose(usize),
    /// A button that runs an action (the rail, the ＋ tab button).
    Action(Action),
    PaneHeader(PaneId),
    PaneButton(PaneId, PaneButton),
    PaneBody(PaneId),
    /// Index into [`Geometry::gaps`].
    Gap(usize),
    /// The dimmed area around a magnified pane.
    MagnifyBackdrop,
    Theme(ThemeHit),
    /// Inside a drawer, on nothing in particular.
    Drawer,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaneGeom {
    pub id: PaneId,
    /// 1-based, tree order (⌃⇧N).
    pub number: usize,
    /// Where the pane is drawn (animated while magnifying).
    pub rect: Rect,
    pub header: Rect,
    /// Below the header, inside the padding: where the grid, blocks and input go.
    pub body: Rect,
    /// The PTY size: the body of the pane's final rect (magnified or in its slot).
    pub grid: GridSize,
    pub buttons: Vec<(PaneButton, Rect)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MagnifyGeom {
    pub pane: PaneId,
    /// The pane's place in the split tree (shown as a dashed outline).
    pub slot: Rect,
    /// Eased animation progress, 0 (in its slot) to 1 (magnified).
    pub progress: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    pub scale: f32,
    pub cell: Option<CellMetrics>,
    pub small: Option<CellMetrics>,
    pub window: Rect,
    pub titlebar: Rect,
    /// (tab rect, close button rect)
    pub tabs: Vec<(Rect, Rect)>,
    pub new_tab: Rect,
    pub rail: Option<Rect>,
    pub workspace: Rect,
    /// Panes of the active tab, tree order.
    pub panes: Vec<PaneGeom>,
    pub gaps: Vec<Gap>,
    pub magnify: Option<MagnifyGeom>,
    pub drawer: Option<Rect>,
    /// Hit regions, topmost last.
    pub hits: Vec<(Rect, Hit)>,
}

impl Geometry {
    pub fn hit(&self, x: f32, y: f32) -> Option<(Rect, Hit)> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h).cloned()
    }

    pub fn pane(&self, id: PaneId) -> Option<&PaneGeom> {
        self.panes.iter().find(|p| p.id == id)
    }

    /// The active tab's panes as the layout crate sees them (for directional focus).
    pub fn placed(&self) -> tb_layout::Placed {
        tb_layout::Placed { panes: self.panes.iter().map(|p| (p.id, p.rect)).collect(), gaps: self.gaps.clone() }
    }
}
