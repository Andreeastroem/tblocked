//! Per-pane view state of the block list (ARCHITECTURE §4 `PaneUi`): folding, block
//! selection, the search bar and its results, block filters, line filters, and where to
//! scroll next. Pure state and rules; `tb-ui` places and draws it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tb_term::search::Matcher;
use tb_term::{Block, FrozenLines, Session};

use crate::field::Field;

/// A folded block shows its first and last lines (FEATURES §3).
pub const FOLD_HEAD: usize = 12;
pub const FOLD_TAIL: usize = 8;
/// Matches kept for highlighting per pane search (all of them are counted).
pub const MATCH_LIMIT: usize = 100_000;
/// "Slow" in the block filter (FEATURES §4).
pub const SLOW: Duration = Duration::from_secs(1);

/// Whether a block has enough lines to fold (a fold must hide something worthwhile).
pub fn can_fold(lines: usize) -> bool {
    lines > FOLD_HEAD + FOLD_TAIL + 4
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineFilter {
    pub field: Field,
    /// Lines of context around each match: 0, 2 or 5.
    pub context: u8,
    /// Shown line indices, ascending, for the current query (`None` = all lines: empty
    /// query, or still computing).
    pub shown: Option<Vec<u32>>,
    pub hits: usize,
    pub error: Option<String>,
    /// The job whose result is wanted (older results are dropped).
    pub seq: u64,
}

impl LineFilter {
    pub fn new() -> LineFilter {
        LineFilter::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockUi {
    /// An explicit fold choice (⌘., the fold row); `None` = auto-fold decides.
    pub fold: Option<bool>,
    /// The whole output is hidden (the block's "fold" button, Space on a selected block).
    pub collapsed: bool,
    pub line_filter: Option<LineFilter>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusFilter {
    #[default]
    All,
    Failed,
    Ok,
}

/// Block filters (FEATURES §4), remembered after the search bar closes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    pub status: StatusFilter,
    pub slow: bool,
    pub cwd: Option<PathBuf>,
}

impl Filters {
    pub fn active(&self) -> bool {
        self.status != StatusFilter::All || self.slow || self.cwd.is_some()
    }

    pub fn passes(&self, b: &Block) -> bool {
        let status = match self.status {
            StatusFilter::All => true,
            StatusFilter::Failed => b.failed(),
            StatusFilter::Ok => !b.failed(),
        };
        let slow = !self.slow || b.duration.unwrap_or_else(|| b.started.elapsed()) > SLOW;
        let cwd = self.cwd.as_ref().is_none_or(|c| b.cwd.as_ref() == Some(c));
        status && slow && cwd
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Commands,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    pub block: u64,
    /// -1 = the command.
    pub line: i32,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Results {
    /// Sorted by (block, line, start); block ids grow with age, so this is list order.
    pub matches: Vec<Match>,
    /// Including matches beyond [`MATCH_LIMIT`].
    pub total: usize,
    pub per_block: HashMap<u64, usize>,
}

impl Results {
    /// The matches on one line (for highlighting).
    pub fn on_line(&self, block: u64, line: i32) -> &[Match] {
        let a = self.matches.partition_point(|m| (m.block, m.line) < (block, line));
        let b = self.matches.partition_point(|m| (m.block, m.line) <= (block, line));
        &self.matches[a..b]
    }

    /// Matches in `block` with lines in `from..to` (the folded part).
    pub fn in_lines(&self, block: u64, from: usize, to: usize) -> usize {
        let a = self.matches.partition_point(|m| (m.block, m.line) < (block, from as i32));
        let b = self.matches.partition_point(|m| (m.block, m.line) < (block, to as i32));
        b - a
    }
}

#[derive(Clone, Debug, Default)]
pub struct Search {
    pub open: bool,
    pub field: Field,
    pub case: bool,
    pub regex: bool,
    pub scope: Scope,
    /// "Only matching blocks" (⌥L).
    pub only: bool,
    /// The `⋯` row is open: the options that did not fit beside the field (narrow panes).
    pub more: bool,
    /// The compiled query (`None`: empty or invalid).
    pub matcher: Option<Matcher>,
    pub results: Option<Results>,
    pub error: Option<String>,
    /// Index into `results.matches`.
    pub current: Option<usize>,
    /// Jump to a match once results for the current query arrive: the newest one, or a
    /// given (block, line) (from search all panes).
    pub jump: Option<Option<(u64, i32)>>,
    pub seq: u64,
    /// Session generation and live line count the results were computed for.
    pub searched: Option<(u64, usize)>,
    pub searched_at: Option<Instant>,
}

impl Search {
    pub fn query(&self) -> tb_term::search::Query {
        tb_term::search::Query { text: self.field.text().to_string(), case: self.case, regex: self.regex }
    }

    /// Search highlights apply (the bar is open and there is a query).
    pub fn active(&self) -> bool {
        self.open && !self.field.text().is_empty()
    }
}

/// Where typed keys go in a terminal pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focus {
    #[default]
    Editor,
    Search,
    LineFilter(u64),
}

/// Where the next layout should scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollTarget {
    /// The block's header at the top of the list.
    Block(u64),
    /// A line of a block (-1 = its command), centred.
    Line(u64, i32),
}

/// A plugin's decoration rule, compiled (FEATURES §8.4): matches become links and/or
/// matching lines are counted in the block header.
#[derive(Clone)]
pub struct DecoRule {
    pub plugin: String,
    pub matcher: std::sync::Arc<tb_term::search::Matcher>,
    pub open: bool,
    pub count: Option<String>,
    pub tone: Option<tb_plugin::Tone>,
}

impl std::fmt::Debug for DecoRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecoRule")
            .field("plugin", &self.plugin)
            .field("open", &self.open)
            .field("count", &self.count)
            .finish()
    }
}

/// What a plugin's block action answered, shown under the block.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockResult {
    pub plugin: String,
    pub label: String,
    pub view: tb_plugin::ViewNode,
}

/// A plugin's block-action button, as the block list needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockActionDef {
    pub label: String,
    pub when: tb_plugin::manifest::When,
}

#[derive(Clone, Debug)]
pub struct PaneUi {
    /// Plugin block-action buttons (synced by the app when plugins change).
    pub block_actions: Vec<BlockActionDef>,
    /// Plugin results shown under blocks.
    pub results: HashMap<u64, BlockResult>,
    /// Decoration rules of the enabled plugins.
    pub decorations: std::sync::Arc<Vec<DecoRule>>,
    /// Per finished block: (label, tone, lines matched) for each counting rule that matched.
    pub deco_counts: HashMap<u64, Vec<(String, tb_plugin::Tone, usize)>>,
    /// Fold long outputs automatically (⇧⌘., the header toggle).
    pub auto_fold: bool,
    pub blocks: HashMap<u64, BlockUi>,
    pub selected: Option<u64>,
    pub search: Search,
    pub filters: Filters,
    pub focus: Focus,
    pub scroll_to: Option<ScrollTarget>,
    /// From the last layout: the block whose header is pinned at the top.
    pub sticky: Option<u64>,
}

impl Default for PaneUi {
    fn default() -> Self {
        PaneUi {
            block_actions: Vec::new(),
            results: HashMap::new(),
            decorations: Default::default(),
            deco_counts: HashMap::new(),
            auto_fold: true,
            blocks: HashMap::new(),
            selected: None,
            search: Search::default(),
            filters: Filters::default(),
            focus: Focus::Editor,
            scroll_to: None,
            sticky: None,
        }
    }
}

impl PaneUi {
    pub fn block(&self, id: u64) -> Option<&BlockUi> {
        self.blocks.get(&id)
    }

    pub fn block_mut(&mut self, id: u64) -> &mut BlockUi {
        self.blocks.entry(id).or_default()
    }

    pub fn collapsed(&self, id: u64) -> bool {
        self.block(id).is_some_and(|b| b.collapsed)
    }

    pub fn line_filter(&self, id: u64) -> Option<&LineFilter> {
        self.block(id).and_then(|b| b.line_filter.as_ref())
    }

    /// Whether a block shows only its head and tail.
    pub fn folded(&self, b: &Block, threshold: usize) -> bool {
        let n = b.out.len();
        !b.live && can_fold(n) && self.block(b.id).and_then(|u| u.fold).unwrap_or(self.auto_fold && n > threshold)
    }

    /// "Only matching blocks" is in effect.
    pub fn only_matching(&self) -> bool {
        self.search.only && self.search.active()
    }

    /// Shown in the list (filters, and "only matching" while searching).
    pub fn visible(&self, b: &Block) -> bool {
        if !self.filters.passes(b) {
            return false;
        }
        if self.only_matching() {
            return self.search.results.as_ref().is_some_and(|r| r.per_block.contains_key(&b.id));
        }
        true
    }

    /// The header chip text ("✗ failed · slow · ~/code"), if any filter is on.
    pub fn filter_summary(&self) -> Option<String> {
        let f = &self.filters;
        let mut parts = Vec::new();
        match f.status {
            StatusFilter::Failed => parts.push("✗ failed".to_string()),
            StatusFilter::Ok => parts.push("✓ ok".to_string()),
            StatusFilter::All => {}
        }
        if f.slow {
            parts.push("slow".into());
        }
        if let Some(c) = &f.cwd {
            parts.push(crate::short_path(c));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    /// Drop state of blocks that are gone (evicted, ⌘K).
    pub fn prune(&mut self, s: &Session) {
        if !self.results.is_empty() && self.results.keys().any(|id| !s.blocks.iter().any(|b| b.id == *id)) {
            self.results.retain(|id, _| s.blocks.iter().any(|b| b.id == *id));
        }
        if self.deco_counts.len() > s.blocks.len() {
            self.deco_counts.retain(|id, _| s.blocks.iter().any(|b| b.id == *id));
        }
        if self.blocks.len() > s.blocks.len() {
            self.blocks.retain(|id, _| s.blocks.iter().any(|b| b.id == *id));
        }
        if self.selected.is_some_and(|id| !s.blocks.iter().any(|b| b.id == id)) {
            self.selected = None;
        }
        if let Focus::LineFilter(id) = self.focus
            && self.line_filter(id).is_none()
        {
            self.focus = if self.search.open { Focus::Search } else { Focus::Editor };
        }
    }

    /// The block ⌘. acts on: the selected one, else the one whose header is pinned, else
    /// the newest with output.
    pub fn current_block(&self, s: &Session) -> Option<u64> {
        let exists = |id: u64| s.blocks.iter().any(|b| b.id == id);
        self.selected
            .filter(|&id| exists(id))
            .or(self.sticky.filter(|&id| exists(id)))
            .or_else(|| s.blocks.iter().rev().find(|b| !b.out.is_empty() && self.visible(b)).map(|b| b.id))
    }
}

/// Line filter (⌥⌘F): the matching lines plus `context` lines around each, and the
/// number of matching lines.
pub fn filter_lines(out: &FrozenLines, m: &Matcher, context: usize, cancelled: &dyn Fn() -> bool) -> (Vec<u32>, usize) {
    let n = out.len();
    let mut shown: Vec<u32> = Vec::new();
    let mut hits = 0;
    for i in 0..n {
        if i % 4096 == 0 && cancelled() {
            break;
        }
        if m.is_match(out.line_text(i)) {
            hits += 1;
            let from = i.saturating_sub(context).max(shown.last().map_or(0, |&l| l as usize + 1));
            for k in from..=(i + context).min(n - 1) {
                shown.push(k as u32);
            }
        }
    }
    (shown, hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tb_term::Style;
    use tb_term::search::Query;

    #[test]
    fn line_filter_merges_context() {
        let mut out = FrozenLines::default();
        out.push_str("a\nerr 1\nb\nc\nd\nerr 2\ne\nf\ng\nh\nerr 3", Style::default());
        let m = Matcher::new(&Query { text: "err".into(), ..Default::default() }).unwrap().unwrap();
        let (shown, hits) = filter_lines(&out, &m, 0, &|| false);
        assert_eq!((shown, hits), (vec![1, 5, 10], 3));
        let (shown, _) = filter_lines(&out, &m, 2, &|| false);
        assert_eq!(shown, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        let (shown, _) = filter_lines(&out, &m, 1, &|| false);
        assert_eq!(shown, vec![0, 1, 2, 4, 5, 6, 9, 10]);
    }

    #[test]
    fn results_by_line() {
        let r = Results {
            matches: vec![
                Match { block: 1, line: -1, start: 0, end: 1 },
                Match { block: 1, line: 3, start: 0, end: 1 },
                Match { block: 1, line: 3, start: 4, end: 5 },
                Match { block: 2, line: 0, start: 0, end: 1 },
            ],
            total: 4,
            per_block: HashMap::new(),
        };
        assert_eq!(r.on_line(1, 3).len(), 2);
        assert_eq!(r.on_line(1, 2).len(), 0);
        assert_eq!(r.in_lines(1, 0, 10), 2);
        assert_eq!(r.in_lines(2, 0, 1), 1);
    }
}
