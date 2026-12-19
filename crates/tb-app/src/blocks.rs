//! Block power features (FEATURES §3, §4, ARCHITECTURE §14) on the app: folding, block
//! selection and actions, the search bar with filters, line filters, search all panes,
//! links, and the pane-layer keys of §7.3 step 3. The searching itself runs on the
//! worker; results come back through [`App::apply_done`].

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tb_layout::PaneId;
use tb_term::search::{Matcher, Query};
use tb_term::{BlockKind, Phase};

use crate::field::{Edit, Field};
use crate::geom::{AllPart, BlockAction, BlockPart, Hit, LinePart, PaneButton, SearchPart};
use crate::terminal::InputMode;
use crate::view::{Focus, LineFilter, Scope, ScrollTarget, can_fold};
use crate::worker::{AllGroup, BlockInput, Done, Job, PaneInput};
use crate::{App, Key, Mods, Overlay};

/// Re-run an open search over a still-running block at most this often.
const LIVE_RESEARCH: Duration = Duration::from_millis(500);

/// The search-all-panes overlay (FEATURES §4).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AllSearch {
    pub field: Field,
    pub case: bool,
    pub regex: bool,
    pub groups: Vec<AllGroup>,
    pub error: Option<String>,
    /// Index into [`AllSearch::items`].
    pub selected: usize,
    pub seq: u64,
    /// Results for the current text have arrived.
    pub done: bool,
}

/// A row of the search-all results: a pane, or one of its matching lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllItem {
    Pane(usize),
    Line(usize, usize),
}

impl AllSearch {
    pub fn items(&self) -> Vec<AllItem> {
        let mut v = Vec::new();
        for (g, group) in self.groups.iter().enumerate() {
            v.push(AllItem::Pane(g));
            v.extend((0..group.lines.len()).map(|l| AllItem::Line(g, l)));
        }
        v
    }

    pub fn total(&self) -> usize {
        self.groups.iter().map(|g| g.count).sum()
    }
}

/// `path:line[:col]` from a link's text.
pub fn parse_location(text: &str) -> Option<(&str, u32, Option<u32>)> {
    let mut parts = text.rsplitn(3, ':');
    let last = parts.next()?;
    let mid = parts.next()?;
    match parts.next() {
        Some(path) if mid.parse::<u32>().is_ok() => Some((path, mid.parse().ok()?, Some(last.parse().ok()?))),
        _ => Some((mid, last.parse().ok()?, None)),
    }
}

/// Single-quote for zsh.
pub(crate) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn alt_letter(key: &Key, mods: &Mods, letter: &str, composed: &str) -> bool {
    mods.alt()
        && !mods.cmd
        && !mods.ctrl
        && matches!(key, Key::Char(c) if c.eq_ignore_ascii_case(letter) || c == composed)
}

impl App {
    fn fold_threshold(&self) -> usize {
        self.config.limits.fold_threshold as usize
    }

    // ------------------------------------------------------------ search bar

    pub fn open_search(&mut self, id: PaneId) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let was = p.ui.search.open;
        p.ui.search.open = true;
        p.ui.search.field.select_all();
        p.ui.focus = Focus::Search;
        p.ui.selected = None;
        if !was {
            self.rerun_search(id, true);
        }
        true
    }

    pub fn close_search(&mut self, id: PaneId) {
        let Some(p) = self.panes.get_mut(&id) else { return };
        let s = &mut p.ui.search;
        s.open = false;
        s.current = None;
        s.jump = None;
        s.results = None;
        s.searched = None;
        s.seq = 0;
        if p.ui.focus == Focus::Search {
            p.ui.focus = Focus::Editor;
        }
    }

    /// Search the pane's blocks again (query, toggles, filters or blocks changed).
    /// `jump`: go to the newest match once the results are in.
    pub(crate) fn rerun_search(&mut self, id: PaneId, jump: bool) {
        let seq = self.worker.next_seq();
        let Some(p) = self.panes.get_mut(&id) else { return };
        if !p.ui.search.open {
            return;
        }
        let q = p.ui.search.query();
        let matcher = match Matcher::new(&q) {
            Err(e) => {
                let s = &mut p.ui.search;
                (s.error, s.matcher, s.results, s.current, s.searched) = (Some(e), None, None, None, None);
                return;
            }
            Ok(None) => {
                let s = &mut p.ui.search;
                (s.error, s.matcher, s.results, s.current, s.searched) = (None, None, None, None, None);
                return;
            }
            Ok(Some(m)) => m,
        };
        let scope = p.ui.search.scope;
        let t = p.term();
        let blocks: Vec<BlockInput> = t
            .session
            .blocks
            .iter()
            .filter(|b| p.ui.filters.passes(b))
            .map(|b| BlockInput {
                id: b.id,
                command: (scope != Scope::Output && b.kind == BlockKind::Command).then(|| b.command.clone()),
                out: (scope != Scope::Commands).then(|| b.out.clone()),
            })
            .collect();
        let searched = (t.session.generation, t.session.live_block().map_or(0, |b| b.out.len()));
        drop(t);
        let s = &mut p.ui.search;
        s.error = None;
        s.matcher = Some(matcher.clone());
        s.seq = seq;
        s.searched = Some(searched);
        s.searched_at = Some(Instant::now());
        if jump {
            s.jump = Some(None);
            s.current = None;
        }
        self.worker.submit(Job::Search { pane: id, seq, matcher, blocks });
    }

    /// ⌘G / ⇧⌘G, ↩ / ⇧↩ in the search bar.
    pub fn goto_match(&mut self, id: PaneId, delta: i32) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let s = &mut p.ui.search;
        let Some(n) = s.results.as_ref().map(|r| r.matches.len()).filter(|&n| n > 0) else { return false };
        let i = match s.current {
            None => n - 1,
            Some(c) => (c as i64 + delta as i64).rem_euclid(n as i64) as usize,
        };
        s.current = Some(i);
        let m = s.results.as_ref().unwrap().matches[i];
        self.reveal(id, m.block, m.line);
        true
    }

    /// Make a line visible: unfold or uncollapse its block, drop a line filter hiding it,
    /// and scroll it to the middle of the list.
    pub fn reveal(&mut self, id: PaneId, block: u64, line: i32) {
        let threshold = self.fold_threshold();
        let Some(p) = self.panes.get_mut(&id) else { return };
        let (folded, n) = {
            let t = p.term();
            match t.session.blocks.iter().find(|b| b.id == block) {
                Some(b) => (p.ui.folded(b, threshold), b.out.len()),
                None => return,
            }
        };
        let u = p.ui.block_mut(block);
        u.collapsed = false;
        let l = line.max(0) as usize;
        if folded && line >= 0 && l >= crate::view::FOLD_HEAD && l < n.saturating_sub(crate::view::FOLD_TAIL) {
            u.fold = Some(false);
        }
        if line >= 0
            && let Some(lf) = &u.line_filter
            && lf.shown.as_ref().is_some_and(|s| s.binary_search(&(l as u32)).is_err())
        {
            u.line_filter = None;
            if p.ui.focus == Focus::LineFilter(block) {
                p.ui.focus = if p.ui.search.open { Focus::Search } else { Focus::Editor };
            }
        }
        p.ui.scroll_to = Some(ScrollTarget::Line(block, line));
    }

    fn search_part(&mut self, id: PaneId, part: SearchPart) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let s = &mut p.ui.search;
        let mut rerun = true;
        match part {
            SearchPart::Field => {
                p.ui.focus = Focus::Search;
                rerun = false;
            }
            SearchPart::Case => s.case = !s.case,
            SearchPart::Regex => s.regex = !s.regex,
            SearchPart::Scope(sc) => s.scope = sc,
            SearchPart::Only => {
                s.only = !s.only;
                rerun = false;
            }
            SearchPart::More => {
                s.more = !s.more;
                rerun = false;
            }
            SearchPart::Prev | SearchPart::Next => {
                p.ui.focus = Focus::Search;
                return self.goto_match(id, if part == SearchPart::Next { 1 } else { -1 });
            }
            SearchPart::Close => {
                self.close_search(id);
                return true;
            }
            SearchPart::Status(st) => p.ui.filters.status = st,
            SearchPart::Slow => p.ui.filters.slow = !p.ui.filters.slow,
            SearchPart::Dir => {
                let dirs = self.block_dirs(id);
                let p = self.panes.get_mut(&id).unwrap();
                let f = &mut p.ui.filters;
                let at = f.cwd.as_ref().and_then(|c| dirs.iter().position(|d| d == c));
                f.cwd = match at {
                    None => dirs.first().cloned(),
                    Some(i) => dirs.get(i + 1).cloned(),
                };
            }
            SearchPart::ClearFilters => {
                self.clear_filters(id);
                return true;
            }
        }
        if rerun {
            self.rerun_search(id, true);
        }
        true
    }

    /// The directories of a pane's blocks, in order of first appearance.
    pub fn block_dirs(&self, id: PaneId) -> Vec<PathBuf> {
        let Some(p) = self.panes.get(&id) else { return Vec::new() };
        let t = p.term();
        let mut dirs: Vec<PathBuf> = Vec::new();
        for b in &t.session.blocks {
            if let Some(c) = &b.cwd
                && !dirs.contains(c)
            {
                dirs.push(c.clone());
            }
        }
        dirs
    }

    pub fn clear_filters(&mut self, id: PaneId) {
        let Some(p) = self.panes.get_mut(&id) else { return };
        p.ui.filters = Default::default();
        p.ui.search.only = false;
        self.rerun_search(id, false);
    }

    // ------------------------------------------------------------ folding and selection

    /// ⌘.: fold/unfold the current block (or collapse/expand a short one).
    pub fn fold_current(&mut self, id: PaneId) -> bool {
        let threshold = self.fold_threshold();
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let t = p.term();
        let Some(bid) = p.ui.current_block(&t.session) else { return false };
        let Some(b) = t.session.blocks.iter().find(|b| b.id == bid) else { return false };
        let (foldable, folded) = (!b.live && can_fold(b.out.len()), p.ui.folded(b, threshold));
        drop(t);
        let pinned = p.ui.sticky == Some(bid);
        let u = p.ui.block_mut(bid);
        if foldable && !u.collapsed {
            u.fold = Some(!folded);
        } else {
            u.collapsed = !u.collapsed;
        }
        if pinned {
            p.ui.scroll_to = Some(ScrollTarget::Block(bid));
        }
        true
    }

    /// ⇧⌘.: auto-fold on/off for the pane; explicit fold choices are forgotten.
    pub fn toggle_auto_fold(&mut self, id: PaneId) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        p.ui.auto_fold = !p.ui.auto_fold;
        for u in p.ui.blocks.values_mut() {
            u.fold = None;
        }
        let on = p.ui.auto_fold;
        self.toast(format!("auto-fold long output: {} for this pane", if on { "on" } else { "off" }), false);
        true
    }

    /// ⌘↑ / ⌘↓ (and ↑↓ while a block is selected): move the selection through the
    /// visible blocks. Down past the last block returns to the input.
    pub fn select_block(&mut self, id: PaneId, delta: i32) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let ids: Vec<u64> = {
            let t = p.term();
            t.session.blocks.iter().filter(|b| p.ui.visible(b)).map(|b| b.id).collect()
        };
        if ids.is_empty() {
            return false;
        }
        let next = match p.ui.selected.and_then(|s| ids.iter().position(|&i| i == s)) {
            None if delta < 0 => Some(ids.len() - 1),
            None => return false,
            Some(i) => {
                let j = i as i64 + delta as i64;
                if j < 0 {
                    Some(0)
                } else if j as usize >= ids.len() {
                    None
                } else {
                    Some(j as usize)
                }
            }
        };
        p.ui.selected = next.map(|i| ids[i]);
        p.ui.focus = Focus::Editor;
        p.ui.scroll_to = match p.ui.selected {
            Some(b) => Some(ScrollTarget::Block(b)),
            None => {
                p.scroll = 0.0;
                None
            }
        };
        true
    }

    // ------------------------------------------------------------ block actions

    /// Give every pane the current plugin block-action buttons.
    pub(crate) fn sync_block_actions(&mut self) {
        let defs: Vec<crate::view::BlockActionDef> = self
            .block_plugins
            .iter()
            .filter_map(|p| p.manifest.block_action.as_ref())
            .map(|b| crate::view::BlockActionDef { label: b.label.clone(), when: b.when })
            .collect();
        for p in self.panes.values_mut() {
            p.ui.block_actions = defs.clone();
            if !std::sync::Arc::ptr_eq(&p.ui.decorations, &self.deco_rules) {
                p.ui.decorations = self.deco_rules.clone();
                p.ui.deco_counts.clear(); // recounted with the new rules
            }
        }
    }

    pub fn block_action(&mut self, id: PaneId, block: u64, action: BlockAction) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let (command, output) = {
            let t = p.term();
            let Some(b) = t.session.blocks.iter().find(|b| b.id == block) else { return false };
            let out = match action {
                BlockAction::CopyOutput => Some(b.out.plain_text()),
                BlockAction::CopyBlock => {
                    let cmd = (b.kind == BlockKind::Command).then_some(b.command.as_str());
                    Some(block_text(cmd, &b.out.plain_text()))
                }
                _ => None,
            };
            (b.command.clone(), out)
        };
        match action {
            BlockAction::CopyBlock => {
                tb_platform::clipboard::set_text(&output.unwrap_or_default());
                self.toast("command and output copied".into(), false);
            }
            BlockAction::CopyOutput => {
                tb_platform::clipboard::set_text(&output.unwrap_or_default());
                self.toast("output copied".into(), false);
            }
            BlockAction::CopyCommand => {
                tb_platform::clipboard::set_text(&command);
                self.toast("command copied".into(), false);
            }
            BlockAction::Rerun => return self.run_in_pane(id, &command),
            BlockAction::Fold => {
                let u = p.ui.block_mut(block);
                u.collapsed = !u.collapsed;
            }
            BlockAction::FilterLines => return self.open_line_filter(id, Some(block)),
            BlockAction::Plugin(i) => return self.run_block_plugin(id, block, i as usize),
        }
        true
    }

    /// Run a command in a pane as if typed (re-run, open in editor). Only at the prompt.
    pub fn run_in_pane(&mut self, id: PaneId, command: &str) -> bool {
        if command.trim().is_empty() {
            return false;
        }
        let Some(p) = self.panes.get_mut(&id) else { return false };
        if p.mode != InputMode::Editing || !p.integrated() {
            self.toast("this pane is busy: wait for the command to finish (Ctrl+C interrupts it)".into(), false);
            return true;
        }
        p.ui.selected = None;
        p.ui.focus = if p.ui.search.open { Focus::Search } else { Focus::Editor };
        p.run_command(command, &mut self.history);
        true
    }

    /// A click on a link in block output: a URL opens in the browser, `path:line:col`
    /// opens in the editor (vim) in this pane (FEATURES §3).
    pub fn open_link(&mut self, id: PaneId, block: u64, text: &str) -> bool {
        if text.starts_with("http://") || text.starts_with("https://") {
            tb_platform::open::open_url(text);
            return true;
        }
        // A decoration may match just a path: open it at the top.
        let Some((path, line, col)) = parse_location(text).or(Some((text, 1, None))) else { return false };
        let Some(p) = self.panes.get(&id) else { return false };
        let base = {
            let t = p.term();
            t.session.blocks.iter().find(|b| b.id == block).and_then(|b| b.cwd.clone())
        }
        .or_else(|| p.cwd.clone())
        .unwrap_or_else(|| self.home.clone());
        let full = if let Some(rest) = path.strip_prefix("~/") { self.home.join(rest) } else { base.join(path) };
        if !full.is_file() {
            self.toast(format!("no such file: {}", crate::short_path(&full)), true);
            return true;
        }
        // A path relative to the pane's own cwd stays short in the command (and in history).
        let shown = match p.cwd.as_deref().and_then(|c| full.strip_prefix(c).ok()) {
            Some(rel) => rel.to_path_buf(),
            None => full.clone(),
        };
        let cmd = editor_command(&self.config.general.editor, &shown, line, col);
        self.run_in_pane(id, &cmd)
    }

    // ------------------------------------------------------------ line filter

    /// ⌥⌘F or a block's "filter lines": open the line-filter strip on a block.
    pub fn open_line_filter(&mut self, id: PaneId, block: Option<u64>) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let target = {
            let t = p.term();
            let bid = block.or_else(|| p.ui.current_block(&t.session));
            bid.and_then(|bid| t.session.blocks.iter().find(|b| b.id == bid)).map(|b| (b.id, b.live, b.out.is_empty()))
        };
        let Some((bid, live, empty)) = target else { return false };
        if live || empty {
            let why = if live { "wait for the command to finish" } else { "this block has no output" };
            self.toast(format!("filter lines: {why}"), false);
            return true;
        }
        let u = p.ui.block_mut(bid);
        u.collapsed = false;
        let lf = u.line_filter.get_or_insert_with(LineFilter::new);
        lf.field.select_all();
        p.ui.focus = Focus::LineFilter(bid);
        p.ui.selected = None;
        p.ui.scroll_to = Some(ScrollTarget::Block(bid));
        true
    }

    pub fn close_line_filter(&mut self, id: PaneId, block: u64) {
        let Some(p) = self.panes.get_mut(&id) else { return };
        if let Some(u) = p.ui.blocks.get_mut(&block) {
            u.line_filter = None;
        }
        if p.ui.focus == Focus::LineFilter(block) {
            p.ui.focus = if p.ui.search.open { Focus::Search } else { Focus::Editor };
        }
    }

    fn rerun_line_filter(&mut self, id: PaneId, block: u64) {
        let seq = self.worker.next_seq();
        let Some(p) = self.panes.get_mut(&id) else { return };
        let out = {
            let t = p.term();
            t.session.blocks.iter().find(|b| b.id == block).map(|b| b.out.clone())
        };
        let Some(out) = out else { return };
        let Some(lf) = p.ui.blocks.get_mut(&block).and_then(|u| u.line_filter.as_mut()) else { return };
        // The line filter is a regex (plain text works as one), ignoring case.
        let q = Query { text: lf.field.text().to_string(), case: false, regex: true };
        match Matcher::new(&q) {
            Ok(None) => (lf.shown, lf.hits, lf.error) = (None, 0, None),
            Err(e) => (lf.shown, lf.hits, lf.error) = (Some(Vec::new()), 0, Some(e)),
            Ok(Some(matcher)) => {
                lf.error = None;
                lf.seq = seq;
                let context = lf.context as usize;
                self.worker.submit(Job::LineFilter { pane: id, block, seq, matcher, out, context });
            }
        }
    }

    fn line_part(&mut self, id: PaneId, block: u64, part: LinePart) -> bool {
        let Some(p) = self.panes.get_mut(&id) else { return false };
        match part {
            LinePart::Field => p.ui.focus = Focus::LineFilter(block),
            LinePart::Context(c) => {
                if let Some(lf) = p.ui.blocks.get_mut(&block).and_then(|u| u.line_filter.as_mut()) {
                    lf.context = c;
                }
                self.rerun_line_filter(id, block);
            }
            LinePart::Close => self.close_line_filter(id, block),
        }
        true
    }

    // ------------------------------------------------------------ search all panes

    pub fn toggle_search_all(&mut self) -> bool {
        if matches!(self.overlay, Some(Overlay::SearchAll(_))) {
            self.overlay = None;
            return true;
        }
        let from = self.panes.get(&self.focused_id()).map(|p| &p.ui.search);
        let mut st = AllSearch::default();
        if let Some(s) = from {
            st.field.set(s.field.text());
            (st.case, st.regex) = (s.case, s.regex);
        }
        st.field.select_all();
        self.overlay = Some(Overlay::SearchAll(st));
        self.rerun_all();
        true
    }

    fn rerun_all(&mut self) {
        let seq = self.worker.next_seq();
        let Some(Overlay::SearchAll(st)) = &mut self.overlay else { return };
        let q = Query { text: st.field.text().to_string(), case: st.case, regex: st.regex };
        st.selected = 0;
        let matcher = match Matcher::new(&q) {
            Ok(Some(m)) => m,
            Ok(None) => {
                (st.groups, st.error, st.done) = (Vec::new(), None, false);
                return;
            }
            Err(e) => {
                (st.groups, st.error, st.done) = (Vec::new(), Some(e), false);
                return;
            }
        };
        st.error = None;
        st.seq = seq;
        // Every terminal pane of every tab, in tab and tree order.
        let mut panes = Vec::new();
        for tab in &self.tabs {
            for id in tab.tree.leaves() {
                let Some(p) = self.panes.get(&id) else { continue };
                let title = p.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "zsh".into());
                let cwd = p.cwd.as_deref().map(crate::short_path).unwrap_or_default();
                let t = p.term();
                let blocks = t
                    .session
                    .blocks
                    .iter()
                    .map(|b| BlockInput {
                        id: b.id,
                        command: (b.kind == BlockKind::Command).then(|| b.command.clone()),
                        out: Some(b.out.clone()),
                    })
                    .collect();
                panes.push(PaneInput { pane: id, meta: format!("{title} {cwd}"), blocks });
            }
        }
        self.worker.submit(Job::All { seq, matcher, panes });
    }

    /// ↩ on a result: go to that pane (switching tabs) and open its search on the match.
    fn choose_all(&mut self, index: usize) -> bool {
        let Some(Overlay::SearchAll(st)) = &self.overlay else { return false };
        let items = st.items();
        let Some(item) = items.get(index).copied() else { return false };
        let (g, line) = match item {
            AllItem::Pane(g) => (g, None),
            AllItem::Line(g, l) => (g, Some(l)),
        };
        let group = &st.groups[g];
        let pane = group.pane;
        let target = line.map(|l| (group.lines[l].block, group.lines[l].line));
        let (text, case, regex) = (st.field.text().to_string(), st.case, st.regex);
        self.overlay = None;
        let Some(ti) = self.tabs.iter().position(|t| t.tree.contains(pane)) else { return true };
        self.active = ti;
        if self.tabs[ti].magnify.is_some_and(|m| m.pane != pane) {
            self.tabs[ti].magnify = None;
        }
        self.tabs[ti].focused = pane;
        let Some(p) = self.panes.get_mut(&pane) else { return true };
        let s = &mut p.ui.search;
        s.field.set(&text);
        (s.case, s.regex, s.scope) = (case, regex, Scope::All);
        s.open = true;
        p.ui.focus = Focus::Search;
        p.ui.selected = None;
        // Filters could hide the match: they stay, but a chosen line must show.
        if target.is_some() {
            p.ui.filters = Default::default();
            p.ui.search.only = false;
        }
        self.rerun_search(pane, true);
        if let Some(p) = self.panes.get_mut(&pane) {
            p.ui.search.jump = Some(target);
        }
        true
    }

    fn all_part(&mut self, part: AllPart) -> bool {
        let Some(Overlay::SearchAll(st)) = &mut self.overlay else { return false };
        match part {
            AllPart::Case => st.case = !st.case,
            AllPart::Regex => st.regex = !st.regex,
            AllPart::Item(i) => return self.choose_all(i),
            AllPart::Field | AllPart::Panel => return true,
        }
        self.rerun_all();
        true
    }

    /// Keys while search all panes is open (§7.3 step 1). `None`: not consumed.
    pub(crate) fn all_key(&mut self, key: &Key, text: Option<&str>, mods: &Mods) -> Option<bool> {
        let Some(Overlay::SearchAll(st)) = &mut self.overlay else { return None };
        let n = st.items().len();
        match key {
            Key::Escape if !mods.cmd => {
                self.overlay = None;
                return Some(true);
            }
            Key::Down | Key::Up if !mods.cmd => {
                if n > 0 {
                    st.selected =
                        if *key == Key::Down { (st.selected + 1).min(n - 1) } else { st.selected.saturating_sub(1) };
                }
                return Some(true);
            }
            Key::Enter => {
                let i = st.selected;
                return Some(self.choose_all(i));
            }
            _ => {}
        }
        if alt_letter(key, mods, "c", "ç") {
            return Some(self.all_part(AllPart::Case));
        }
        if alt_letter(key, mods, "r", "®") {
            return Some(self.all_part(AllPart::Regex));
        }
        match st.field.key(key, text, mods) {
            Edit::Changed => {
                self.rerun_all();
                Some(true)
            }
            Edit::Moved => Some(true),
            // ⌘ keys go on to the keymap (⌘⇧F closes, ⌘W …); everything else stays here.
            Edit::Ignored if mods.cmd => None,
            Edit::Ignored => Some(false),
        }
    }

    // ------------------------------------------------------------ pane layer keys

    /// §7.3 step 3: the focused pane's layers (line filter, search bar, block selection).
    /// `None`: not consumed, the key goes on to the pane.
    pub(crate) fn pane_layer_key(&mut self, key: &Key, text: Option<&str>, mods: &Mods) -> Option<bool> {
        let id = self.focused_id();
        let p = self.panes.get_mut(&id)?;
        let full = matches!(p.mode, InputMode::FullScreen | InputMode::Classic);
        if *key == Key::Escape && !mods.cmd && !mods.ctrl {
            // While a full-screen app runs, Esc is the app's, except for an open search bar.
            if full && !p.ui.search.open {
                return None;
            }
            let lf = match p.ui.focus {
                Focus::LineFilter(b) => Some(b),
                _ => p.ui.blocks.iter().filter(|(_, u)| u.line_filter.is_some()).map(|(b, _)| *b).max(),
            };
            if let Some(b) = lf.filter(|_| !full) {
                self.close_line_filter(id, b);
                return Some(true);
            }
            if p.ui.search.open {
                self.close_search(id);
                return Some(true);
            }
            if p.ui.selected.take().is_some() {
                return Some(true);
            }
            return None;
        }
        match p.ui.focus {
            Focus::Search if p.ui.search.open => {
                if *key == Key::Enter && !mods.cmd {
                    return Some(self.goto_match(id, if mods.shift { -1 } else { 1 }));
                }
                let toggle =
                    [("c", "ç", SearchPart::Case), ("r", "®", SearchPart::Regex), ("l", "¬", SearchPart::Only)]
                        .into_iter()
                        .find(|(l, c, _)| alt_letter(key, mods, l, c));
                if let Some((_, _, part)) = toggle {
                    return Some(self.search_part(id, part));
                }
                match p.ui.search.field.key(key, text, mods) {
                    Edit::Changed => {
                        self.rerun_search(id, true);
                        Some(true)
                    }
                    Edit::Moved => Some(true),
                    // ⌘ and ⌃ keys the field doesn't use go on (⌘Z, Ctrl+C to a command).
                    Edit::Ignored if mods.cmd || mods.ctrl => None,
                    Edit::Ignored => Some(false),
                }
            }
            Focus::LineFilter(b) if !full => {
                let lf = p.ui.blocks.get_mut(&b).and_then(|u| u.line_filter.as_mut())?;
                match lf.field.key(key, text, mods) {
                    Edit::Changed => {
                        self.rerun_line_filter(id, b);
                        Some(true)
                    }
                    Edit::Moved => Some(true),
                    Edit::Ignored if mods.cmd || mods.ctrl => None,
                    Edit::Ignored => Some(false),
                }
            }
            _ => {
                let sel = p.ui.selected?;
                match key {
                    Key::Up if !mods.cmd => Some(self.select_block(id, -1)),
                    Key::Down if !mods.cmd => Some(self.select_block(id, 1)),
                    Key::Enter if !mods.cmd && !mods.shift => Some(self.block_action(id, sel, BlockAction::Rerun)),
                    Key::Space if !mods.cmd && !mods.ctrl => Some(self.block_action(id, sel, BlockAction::Fold)),
                    // ⌘C copies the whole block, command and output (issue #24), unless
                    // text is selected in the input: then that text, as always.
                    Key::Char(c) if mods.cmd && !mods.shift && !mods.ctrl && c.eq_ignore_ascii_case("c") => {
                        if p.editor.selected_text().is_some() {
                            return None;
                        }
                        Some(self.block_action(id, sel, BlockAction::CopyBlock))
                    }
                    _ if mods.cmd => None,
                    // A key with no meaning here (a lone modifier, say) keeps the selection.
                    Key::Other => Some(false),
                    // Anything else returns to the input (and is typed there).
                    _ => {
                        p.ui.selected = None;
                        None
                    }
                }
            }
        }
    }

    /// A paste while a search field has the keys goes there. `None`: not consumed.
    pub(crate) fn paste_to_layer(&mut self, text: &str) -> Option<bool> {
        if let Some(Overlay::SearchAll(st)) = &mut self.overlay {
            if st.field.paste(text) == Edit::Changed {
                self.rerun_all();
            }
            return Some(true);
        }
        let id = self.focused_id();
        let p = self.panes.get_mut(&id)?;
        match p.ui.focus {
            Focus::Search if p.ui.search.open => {
                if p.ui.search.field.paste(text) == Edit::Changed {
                    self.rerun_search(id, true);
                }
                Some(true)
            }
            Focus::LineFilter(b) => {
                let lf = p.ui.blocks.get_mut(&b).and_then(|u| u.line_filter.as_mut())?;
                if lf.field.paste(text) == Edit::Changed {
                    self.rerun_line_filter(id, b);
                }
                Some(true)
            }
            _ => None,
        }
    }

    // ------------------------------------------------------------ pointer

    /// Clicks on block-list, search-bar and overlay regions. `None`: not one of them.
    pub(crate) fn block_hit(&mut self, hit: &Hit, double: bool) -> Option<bool> {
        let r = match hit.clone() {
            Hit::Block(p, b, part) => {
                self.focus_pane_for_click(p);
                match part {
                    BlockPart::Area => {
                        let pane = self.panes.get_mut(&p)?;
                        pane.ui.focus = Focus::Editor;
                        // Clicking the running command's output: keys go to the program.
                        let live = pane.term().session.blocks.iter().any(|x| x.id == b && x.live);
                        if live && pane.mode == crate::InputMode::Running {
                            pane.input_choice = Some(true);
                        }
                        true
                    }
                    BlockPart::Header | BlockPart::Sticky => {
                        let ui = &mut self.panes.get_mut(&p)?.ui;
                        ui.selected = Some(b);
                        ui.focus = Focus::Editor;
                        if part == BlockPart::Sticky {
                            ui.scroll_to = Some(ScrollTarget::Block(b));
                        }
                        if double && part == BlockPart::Header {
                            return Some(self.block_action(p, b, BlockAction::Fold));
                        }
                        true
                    }
                    BlockPart::FoldRow => {
                        let pane = self.panes.get_mut(&p)?;
                        let lines = pane.term().session.blocks.iter().find(|x| x.id == b).map_or(0, |x| x.out.len());
                        let u = pane.ui.block_mut(b);
                        let added = if u.collapsed {
                            u.collapsed = false;
                            0
                        } else {
                            u.fold = Some(false);
                            // The fold row (1 row) becomes the hidden lines.
                            lines.saturating_sub(crate::view::FOLD_HEAD + crate::view::FOLD_TAIL).saturating_sub(1)
                        };
                        // Scroll counts rows from the bottom: the rows that appear below the
                        // fold row are added to it, so the fold row stays where it was.
                        pane.scroll += added as f32;
                        true
                    }
                    BlockPart::Action(a) => self.block_action(p, b, a),
                    BlockPart::CloseResult => {
                        self.panes.get_mut(&p)?.ui.results.remove(&b);
                        true
                    }
                }
            }
            Hit::HiddenRun(p) => {
                self.clear_filters(p);
                true
            }
            Hit::Link(p, b, text) => {
                self.focus_pane_for_click(p);
                self.open_link(p, b, &text)
            }
            Hit::Search(p, part) => {
                self.focus_pane_for_click(p);
                self.search_part(p, part)
            }
            Hit::LineFilter(p, b, part) => {
                self.focus_pane_for_click(p);
                self.line_part(p, b, part)
            }
            Hit::Gutter(p) => {
                self.focus_pane_for_click(p);
                self.gutter_click(p)
            }
            Hit::All(part) => self.all_part(part),
            Hit::AllBackdrop => {
                self.overlay = None;
                true
            }
            Hit::PaneButton(p, b @ (PaneButton::AutoFold | PaneButton::Search | PaneButton::SearchAll)) => {
                self.focus_pane_for_click(p);
                match b {
                    PaneButton::AutoFold => self.toggle_auto_fold(p),
                    PaneButton::Search => self.open_search(p),
                    _ => self.toggle_search_all(),
                }
            }
            Hit::PaneButton(p, PaneButton::FilterChip) => {
                self.focus_pane_for_click(p);
                self.open_search(p)
            }
            Hit::PaneButton(p, PaneButton::FilterChipClear) => {
                self.clear_filters(p);
                true
            }
            _ => return None,
        };
        Some(r)
    }

    fn focus_pane_for_click(&mut self, p: PaneId) {
        let t = &mut self.tabs[self.active];
        if t.tree.contains(p) {
            t.focused = p;
        }
    }

    /// A click on the marker strip: scroll so that point of the list is at the top.
    fn gutter_click(&mut self, id: PaneId) -> bool {
        let Some(pg) = self.geometry.pane(id) else { return false };
        let Some(list) = pg.list else { return false };
        let g = list.gutter;
        let frac = ((self.pointer.1 - g.y) / g.h.max(1.0)).clamp(0.0, 1.0);
        let top = (frac * list.total).floor();
        let Some(p) = self.panes.get_mut(&id) else { return false };
        p.scroll = (list.total - list.view - top).clamp(0.0, list.max_scroll);
        true
    }

    // ------------------------------------------------------------ worker results

    /// Take finished jobs from the worker. Returns true if something visible changed.
    pub(crate) fn apply_done(&mut self) -> bool {
        let mut redraw = false;
        while let Ok(done) = self.worker.done.try_recv() {
            match done {
                Done::Search { pane, seq, results } => {
                    let Some(p) = self.panes.get_mut(&pane) else { continue };
                    let s = &mut p.ui.search;
                    if s.seq != seq || !s.open {
                        continue;
                    }
                    let n = results.matches.len();
                    s.results = Some(results);
                    redraw = true;
                    match s.jump.take() {
                        Some(target) => {
                            let r = s.results.as_ref().unwrap();
                            let at = match target {
                                Some((b, l)) => r.matches.iter().position(|m| (m.block, m.line) >= (b, l)),
                                None => n.checked_sub(1),
                            };
                            s.current = at.filter(|&i| i < n);
                            if let Some(i) = s.current {
                                let m = r.matches[i];
                                self.reveal(pane, m.block, m.line);
                            }
                        }
                        None => s.current = s.current.filter(|&c| c < n),
                    }
                }
                Done::LineFilter { pane, block, seq, shown, hits } => {
                    let Some(lf) = self
                        .panes
                        .get_mut(&pane)
                        .and_then(|p| p.ui.blocks.get_mut(&block))
                        .and_then(|u| u.line_filter.as_mut())
                    else {
                        continue;
                    };
                    if lf.seq == seq {
                        (lf.shown, lf.hits) = (Some(shown), hits);
                        redraw = true;
                    }
                }
                Done::All { seq, groups } => {
                    if let Some(Overlay::SearchAll(st)) = &mut self.overlay
                        && st.seq == seq
                    {
                        st.groups = groups;
                        st.done = true;
                        st.selected = st.selected.min(st.items().len().saturating_sub(1));
                        redraw = true;
                    }
                }
            }
        }
        redraw
    }

    /// Open searches whose blocks changed get searched again (new blocks, a block
    /// finished, eviction; a running block's new output at most every 500 ms).
    pub(crate) fn refresh_searches(&mut self) {
        let now = Instant::now();
        let mut stale = Vec::new();
        for (id, p) in &self.panes {
            let s = &p.ui.search;
            if !s.open || s.matcher.is_none() {
                continue;
            }
            let t = p.term();
            let cur = (t.session.generation, t.session.live_block().map_or(0, |b| b.out.len()));
            let live = t.session.phase == Phase::Output;
            drop(t);
            match s.searched {
                Some((g, _)) if g != cur.0 => stale.push(*id),
                Some((_, n))
                    if n != cur.1 && live && s.searched_at.is_none_or(|at| now.duration_since(at) >= LIVE_RESEARCH) =>
                {
                    stale.push(*id)
                }
                None => stale.push(*id),
                _ => {}
            }
        }
        for id in stale {
            self.rerun_search(id, false);
        }
    }

    /// The scrollback cap over all panes (FEATURES §13 Q5: 64 MB in total): evict the
    /// oldest finished blocks, whichever pane they are in.
    pub(crate) fn enforce_total_cap(&mut self) {
        let cap = self.config.total_scrollback_bytes();
        let mut total: usize = self.panes.values().map(|p| p.term().session.frozen_bytes()).sum();
        while total > cap {
            // The pane whose oldest finished block started first.
            let oldest = self
                .panes
                .iter()
                .filter_map(|(id, p)| {
                    let t = p.term();
                    let b = t.session.blocks.front().filter(|b| !b.live && t.session.blocks.len() > 1)?;
                    Some((b.started, *id))
                })
                .min();
            let Some((_, id)) = oldest else { break };
            let freed = self.panes[&id].term().session.evict_oldest();
            if freed == 0 {
                break;
            }
            total = total.saturating_sub(freed);
        }
    }
}

/// The command that opens `path` at a line in the configured editor.
pub fn editor_command(editor: &str, path: &Path, line: u32, col: Option<u32>) -> String {
    let path = quote(&path.display().to_string());
    let editor = if editor.trim().is_empty() { "vim" } else { editor.trim() };
    let is_vim = matches!(Path::new(editor.split_whitespace().next().unwrap_or("")).file_name(), Some(n) if n == "vim" || n == "nvim" || n == "vi");
    match col {
        Some(c) if is_vim => format!("{editor} \"+call cursor({line}, {c})\" {path}"),
        _ => format!("{editor} +{line} {path}"),
    }
}

/// A block as plain text for the clipboard: `$ command`, a newline, then the output
/// (FEATURES §3, issue #24). A block without a command (shell startup output) is just its
/// output; a command without output is just its line.
pub(crate) fn block_text(command: Option<&str>, output: &str) -> String {
    let mut s = String::new();
    if let Some(c) = command.map(str::trim_end).filter(|c| !c.is_empty()) {
        s.push_str("$ ");
        s.push_str(c);
        if !output.is_empty() {
            s.push('\n');
        }
    }
    s.push_str(output);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_copies_as_its_command_line_then_its_output() {
        assert_eq!(block_text(Some("echo hi; echo there"), "hi\nthere"), "$ echo hi; echo there\nhi\nthere");
        assert_eq!(block_text(Some("true"), ""), "$ true");
        assert_eq!(block_text(None, "zshrc: oops"), "zshrc: oops");
        assert_eq!(block_text(Some("ls \n"), "a"), "$ ls\na");
    }

    #[test]
    fn locations_and_editor_commands() {
        assert_eq!(parse_location("src/main.rs:12:5"), Some(("src/main.rs", 12, Some(5))));
        assert_eq!(parse_location("a.py:3"), Some(("a.py", 3, None)));
        assert_eq!(parse_location("nope"), None);
        let p = Path::new("src/it's.rs");
        assert_eq!(editor_command("vim", p, 12, Some(5)), r#"vim "+call cursor(12, 5)" 'src/it'\''s.rs'"#);
        assert_eq!(editor_command("hx", p, 3, Some(1)), r"hx +3 'src/it'\''s.rs'");
    }
}
