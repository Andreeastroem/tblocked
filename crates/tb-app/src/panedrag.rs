//! Moving panes by dragging their header (FEATURES §18, issue #17, demo 08 variant A).
//!
//! Over another pane: its four edge zones (split along the diagonals) put the pane on that
//! side; the centre box (40% × 40%) swaps the two. Near an edge of the whole tab: the pane
//! runs along that edge. Over another tab: the pane moves into it (split right of its last
//! pane); over ＋: it becomes a tab of its own. Esc cancels.

use tb_layout::{Direction, PaneId, Removed, Tree};
use tb_scene::Rect;

use crate::geom::Hit;
use crate::{Action, App, Tab};

/// The pointer has to move this far (logical px) before a header press becomes a drag.
const DRAG_START: f32 = 5.0;
/// Strips along the edges of the pane area (logical px) that mean "the whole tab's edge".
const TAB_EDGE: f32 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneDrop {
    /// Trade places with that pane.
    Swap(PaneId),
    /// On that side of that pane.
    Beside(PaneId, Direction),
    /// Along that edge of the whole tab.
    TabEdge(Direction),
    /// Into another tab.
    Tab(usize),
    /// A tab of its own.
    NewTab,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaneDrag {
    pub pane: PaneId,
    pub from: (f32, f32),
    pub live: bool,
    pub drop: Option<PaneDrop>,
}

/// What the UI needs to draw a drag in progress.
#[derive(Clone, Debug)]
pub struct DragView {
    pub pane: PaneId,
    pub drop: Option<PaneDrop>,
    /// The active tab's tree as it would be after the drop (for drops within the tab).
    pub preview: Option<Tree>,
}

impl PaneDrop {
    /// A short description for the label next to the pointer.
    pub fn describe(&self, app: &App) -> String {
        let num = |p: PaneId| app.geometry.pane(p).map_or(0, |g| g.number);
        let side = |d: Direction| match d {
            Direction::Left => "left",
            Direction::Right => "right",
            Direction::Up => "top",
            Direction::Down => "bottom",
        };
        match *self {
            PaneDrop::Swap(p) => format!("swap with pane {}", num(p)),
            PaneDrop::Beside(p, d) => format!("{} of pane {}", side(d), num(p)),
            PaneDrop::TabEdge(d) => format!("along the {} edge", side(d)),
            PaneDrop::Tab(i) => format!("move to tab {}", i + 1),
            PaneDrop::NewTab => "new tab".into(),
        }
    }
}

/// Which zone of `r` the point is in: the centre box swaps, else the nearest edge.
fn zone(x: f32, y: f32, r: Rect) -> Option<Direction> {
    let u = (x - r.x) / r.w.max(1.0);
    let v = (y - r.y) / r.h.max(1.0);
    if (0.3..0.7).contains(&u) && (0.3..0.7).contains(&v) {
        return None;
    }
    let edges = [(u, Direction::Left), (1.0 - u, Direction::Right), (v, Direction::Up), (1.0 - v, Direction::Down)];
    edges.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, d)| d)
}

impl App {
    /// A press on a pane header may start a drag (not on a strip, not while magnified).
    pub(crate) fn arm_pane_drag(&mut self, pane: PaneId) {
        let strip = self.geometry.pane(pane).is_some_and(|g| g.collapsed);
        if !strip && self.magnified().is_none() {
            self.pane_drag = Some(PaneDrag { pane, from: self.pointer, live: false, drop: None });
        }
    }

    /// Pointer motion while a header is held. `None`: no drag armed.
    pub(crate) fn pane_drag_moved(&mut self, pos: (f32, f32)) -> Option<bool> {
        let s = self.geometry.scale.max(1.0);
        let d = self.pane_drag.as_ref()?;
        if !d.live && (pos.0 - d.from.0).hypot(pos.1 - d.from.1) < DRAG_START * s {
            return Some(false);
        }
        let drop = self.drop_at(d.pane, pos);
        // A press that became a drag is not half of a double-click.
        self.last_click = None;
        let d = self.pane_drag.as_mut()?;
        d.live = true;
        d.drop = drop;
        // Redraw on every move while live: the label follows the pointer.
        Some(true)
    }

    fn drop_at(&self, pane: PaneId, (x, y): (f32, f32)) -> Option<PaneDrop> {
        let g = &self.geometry;
        let s = g.scale.max(1.0);
        match g.hit(x, y).map(|(_, h)| h) {
            Some(Hit::Tab(i) | Hit::TabClose(i)) => return (i != self.active).then_some(PaneDrop::Tab(i)),
            Some(Hit::Action(Action::NewTab)) => {
                return (self.tab().tree.leaves().len() > 1).then_some(PaneDrop::NewTab);
            }
            _ => {}
        }
        let a = g.panes_area;
        let inside = x >= a.x && y >= a.y && x < a.x + a.w && y < a.y + a.h;
        if !inside {
            return None;
        }
        if self.tab().tree.leaves().len() > 1 {
            let e = TAB_EDGE * s;
            let edge = if x < a.x + e {
                Some(Direction::Left)
            } else if x >= a.x + a.w - e {
                Some(Direction::Right)
            } else if y < a.y + e {
                Some(Direction::Up)
            } else if y >= a.y + a.h - e {
                Some(Direction::Down)
            } else {
                None
            };
            if let Some(d) = edge {
                return Some(PaneDrop::TabEdge(d));
            }
        }
        let over = g.panes.iter().find(|p| {
            p.id != pane && x >= p.rect.x && y >= p.rect.y && x < p.rect.x + p.rect.w && y < p.rect.y + p.rect.h
        })?;
        Some(match zone(x, y, over.rect) {
            None => PaneDrop::Swap(over.id),
            Some(d) => PaneDrop::Beside(over.id, d),
        })
    }

    /// The tree after `drop`, for drops that stay in this tab.
    fn tree_after(&self, pane: PaneId, drop: PaneDrop) -> Option<Tree> {
        let mut t = self.tab().tree.clone();
        let ok = match drop {
            PaneDrop::Swap(o) => t.swap(pane, o),
            PaneDrop::Beside(o, d) => t.move_beside(pane, o, d),
            PaneDrop::TabEdge(d) => t.move_to_edge(pane, d),
            PaneDrop::Tab(_) | PaneDrop::NewTab => false,
        };
        ok.then_some(t)
    }

    /// The drag in progress, once the pointer has moved far enough.
    pub fn pane_drag_view(&self) -> Option<DragView> {
        let d = self.pane_drag.as_ref().filter(|d| d.live)?;
        Some(DragView { pane: d.pane, drop: d.drop, preview: d.drop.and_then(|x| self.tree_after(d.pane, x)) })
    }

    pub fn pane_drag_live(&self) -> bool {
        self.pane_drag.as_ref().is_some_and(|d| d.live)
    }

    /// Esc during a drag.
    pub(crate) fn cancel_pane_drag(&mut self) -> bool {
        self.pane_drag.take().is_some_and(|d| d.live)
    }

    /// Button released: apply the drop. `None`: no drag armed.
    pub(crate) fn pane_drag_released(&mut self) -> Option<bool> {
        let d = self.pane_drag.take()?;
        if !d.live {
            return Some(false);
        }
        let Some(drop) = d.drop else { return Some(true) };
        self.apply_drop(d.pane, drop);
        Some(true)
    }

    pub fn apply_drop(&mut self, pane: PaneId, drop: PaneDrop) -> bool {
        match drop {
            PaneDrop::Swap(_) | PaneDrop::Beside(..) | PaneDrop::TabEdge(_) => {
                let Some(t) = self.tree_after(pane, drop) else { return false };
                self.tabs[self.active].tree = t;
                self.focus(pane);
            }
            PaneDrop::Tab(i) => {
                let Some(last) = self.tabs.get(i).and_then(|t| t.tree.leaves().last().copied()) else { return false };
                if i == self.active || !self.take_out(pane) {
                    return false;
                }
                // Taking out the last pane closes the source tab: indexes after it shift.
                let Some(i) = self.tabs.iter().position(|t| t.tree.contains(last)) else { return false };
                self.tabs[i].tree.split(last, pane, tb_layout::Dir::Row);
                self.tabs[i].focused = pane;
                self.tabs[i].magnify = None;
                self.active = i;
                self.focus(pane);
            }
            PaneDrop::NewTab => {
                if self.tab().tree.leaves().len() < 2 || !self.take_out(pane) {
                    return false;
                }
                self.tabs.push(Tab { tree: Tree::new(pane), focused: pane, magnify: None, name: None });
                self.active = self.tabs.len() - 1;
                self.focus(pane);
            }
        }
        self.last_cell = None;
        self.layout_changed();
        true
    }

    /// Take `pane` out of the active tab without closing it. The tab goes away if it was
    /// its last pane.
    fn take_out(&mut self, pane: PaneId) -> bool {
        let a = self.active;
        match self.tabs[a].tree.remove(pane) {
            Removed::NotFound => false,
            Removed::Done => {
                if self.tabs[a].focused == pane {
                    self.tabs[a].focused = self.tabs[a].tree.leaves()[0];
                }
                if self.tabs[a].magnify.is_some_and(|m| m.pane == pane) {
                    self.tabs[a].magnify = None;
                }
                true
            }
            Removed::Last => {
                self.tabs.remove(a);
                self.active = a.min(self.tabs.len().saturating_sub(1));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_follow_the_diagonals_and_the_centre_swaps() {
        let r = Rect::new(0.0, 0.0, 100.0, 50.0);
        assert_eq!(zone(50.0, 25.0, r), None);
        assert_eq!(zone(5.0, 25.0, r), Some(Direction::Left));
        assert_eq!(zone(95.0, 25.0, r), Some(Direction::Right));
        assert_eq!(zone(50.0, 3.0, r), Some(Direction::Up));
        assert_eq!(zone(50.0, 47.0, r), Some(Direction::Down));
    }
}
