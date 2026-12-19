//! Where things are on screen. `tb-ui` computes a [`Geometry`] from the app state and the
//! window size; the app keeps the last one to size PTYs, move focus by direction and
//! hit-test the pointer. Physical pixels throughout.

use tb_layout::{Gap, PaneId};
use tb_scene::{CellMetrics, Rect};
use tb_term::GridSize;

use crate::actions::Action;
use crate::theme_edit::ThemeHit;
use crate::view::{Scope, StatusFilter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneButton {
    Magnify,
    Close,
    /// Auto-fold on/off (⇧⌘.).
    AutoFold,
    /// ⌘F.
    Search,
    /// ⌘⇧F.
    SearchAll,
    /// The remembered-filter chip: opens the search bar.
    FilterChip,
    /// The ✕ on the chip: clears the filters.
    FilterChipClear,
}

/// Buttons on a block header (FEATURES §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockAction {
    FilterLines,
    Fold,
    CopyOutput,
    CopyCommand,
    Rerun,
    /// A plugin's block action (an index into the enabled `block_action` plugins).
    Plugin(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockPart {
    /// Anywhere on the block (hover shows its buttons).
    Area,
    Header,
    /// The pinned header at the top of the list.
    Sticky,
    /// The "··· N lines folded" or "folded · N lines" row.
    FoldRow,
    Action(BlockAction),
    /// ✕ on a plugin's result under the block.
    CloseResult,
}

/// Controls of the search bar (FEATURES §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchPart {
    Field,
    Case,
    Regex,
    Scope(Scope),
    Only,
    Prev,
    Next,
    Close,
    /// `⋯`: show or hide the options that did not fit.
    More,
    Status(StatusFilter),
    Slow,
    /// Cycles through the directories of the pane's blocks.
    Dir,
    ClearFilters,
}

/// Controls of a block's line-filter strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinePart {
    Field,
    Context(u8),
    Close,
}

/// The search-all-panes overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllPart {
    Field,
    Case,
    Regex,
    /// A result row (index into the flattened list).
    Item(usize),
    /// Inside the panel, on nothing in particular.
    Panel,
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
    /// A control of the layouts drawer.
    Layouts(crate::layouts::LayoutsHit),
    /// An item of the `＋ ▾` menu, and outside it (closes it).
    Menu(MenuHit),
    MenuBackdrop,
    /// Inside a drawer, on nothing in particular.
    Drawer,
    /// A clickable thing in a widget or plugin pane: a button id, or `action#row`.
    Widget(PaneId, String),
    Block(PaneId, u64, BlockPart),
    /// "··· N blocks hidden by filter": clears the filters.
    HiddenRun(PaneId),
    /// A link in a block's output: (pane, block, link text).
    Link(PaneId, u64, String),
    /// An image in a block's output: (pane, block, image id). Double-click views it.
    Image(PaneId, u64, u64),
    /// "reload" on a freed image's stub: (pane, image id).
    ImageReload(PaneId, u64),
    /// The image viewer: on the image (true: toggles fit / 1:1) or around it (closes).
    ImageView(bool),
    Search(PaneId, SearchPart),
    LineFilter(PaneId, u64, LinePart),
    /// The scrollbar marker strip.
    Gutter(PaneId),
    All(AllPart),
    /// Outside the search-all panel: closes it.
    AllBackdrop,
    /// The keybindings list, and outside it (closes it).
    Keys,
    KeysBackdrop,
    /// A palette entry (its index in the shown list), the panel, and outside it.
    Pal(usize),
    PalPanel,
    PalBackdrop,
}

/// An item of the `＋ ▾` menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuHit {
    /// Open layout `i` in a new tab.
    Layout(usize),
    /// Delete layout `i` (the menu stays open).
    Delete(usize),
    Save,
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
    /// What the block-list layout found (terminal panes showing blocks).
    pub list: Option<ListGeom>,
    /// Widget panes: the height of the whole view in pixels, for scrolling.
    pub view_height: f32,
    /// A widget pane too short to show its view: drawn as just its header, with a one-line
    /// summary (`CPU 24%`) next to the title.
    pub collapsed: bool,
    /// Widget panes with ⌘F open: where each text run containing a match starts, as an
    /// offset into the view (px).
    pub finds: Vec<f32>,
}

/// The block list of a pane as laid out: its scroll range and what is pinned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListGeom {
    /// All rows of the list, and the rows that fit in view.
    pub total: f32,
    pub view: f32,
    /// The scroll (rows from the bottom) the layout used; a pending scroll target was
    /// resolved into it.
    pub scroll: f32,
    pub max_scroll: f32,
    /// The block whose header is pinned at the top.
    pub sticky: Option<u64>,
    /// The scrollbar marker strip.
    pub gutter: Rect,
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
    /// The `▾` beside `＋`: the layouts menu.
    pub tab_menu: Rect,
    pub rail: Option<Rect>,
    pub workspace: Rect,
    /// Where the active tab's panes are laid out (the workspace minus its padding).
    pub panes_area: Rect,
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
