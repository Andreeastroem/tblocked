//! The split tree of one tab (ARCHITECTURE §3 `tb-layout`, FEATURES §2). Pure: no panes,
//! no drawing, just which pane sits where and how big it is.
//!
//! Rules from the spec:
//! - splitting in the same direction as the parent adds a sibling instead of nesting;
//! - closing a pane gives its space back to the pane it was split from, else to the
//!   neighbour before it, else the one after; the other panes keep their sizes;
//! - closing flattens any nesting left behind.
//!
//! The same tree is written as TOML for layout templates and the session file
//! ([`Spec`]).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tb_scene::Rect;

pub type PaneId = u64;

/// `Row`: children side by side (split right). `Col`: stacked (split down).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    Row,
    Col,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(PaneId),
    /// Children with their share of the split (the shares sum to 1).
    Split {
        dir: Dir,
        children: Vec<(Node, f32)>,
    },
}

impl Node {
    fn leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(p) => out.push(*p),
            Node::Split { children, .. } => children.iter().for_each(|(c, _)| c.leaves(out)),
        }
    }

    fn contains(&self, pane: PaneId) -> bool {
        match self {
            Node::Leaf(p) => *p == pane,
            Node::Split { children, .. } => children.iter().any(|(c, _)| c.contains(pane)),
        }
    }

    fn at_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        match path.split_first() {
            None => Some(self),
            Some((&i, rest)) => match self {
                Node::Split { children, .. } => children.get_mut(i)?.0.at_mut(rest),
                Node::Leaf(_) => None,
            },
        }
    }

    /// Path to the leaf holding `pane`.
    fn path_to(&self, pane: PaneId) -> Option<Vec<usize>> {
        match self {
            Node::Leaf(p) => (*p == pane).then(Vec::new),
            Node::Split { children, .. } => children.iter().enumerate().find_map(|(i, (c, _))| {
                c.path_to(pane).map(|mut p| {
                    p.insert(0, i);
                    p
                })
            }),
        }
    }
}

/// A draggable gap between two siblings of a split.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    /// Path of the split node.
    pub path: Vec<usize>,
    /// The gap sits after child `index`.
    pub index: usize,
    pub dir: Dir,
    pub rect: Rect,
    /// Pixels shared by the split's children (its size minus the gaps).
    pub span: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    /// Every pane with its rectangle, in tree order (the pane numbers of ⌃⇧N).
    pub panes: Vec<(PaneId, Rect)>,
    pub gaps: Vec<Gap>,
}

impl Placed {
    pub fn rect(&self, pane: PaneId) -> Option<Rect> {
        self.panes.iter().find(|(p, _)| *p == pane).map(|(_, r)| *r)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// What closing a pane did.
#[derive(Debug, PartialEq, Eq)]
pub enum Removed {
    /// The pane was not in this tree.
    NotFound,
    /// Removed; other panes remain.
    Done,
    /// It was the only pane: the tab is now empty.
    Last,
}

#[derive(Clone, Debug)]
pub struct Tree {
    pub root: Node,
    /// pane → the pane it was split from (FEATURES §2 "space goes back").
    split_from: HashMap<PaneId, PaneId>,
}

impl Tree {
    pub fn new(pane: PaneId) -> Tree {
        Tree { root: Node::Leaf(pane), split_from: HashMap::new() }
    }

    pub fn leaves(&self) -> Vec<PaneId> {
        let mut v = Vec::new();
        self.root.leaves(&mut v);
        v
    }

    pub fn contains(&self, pane: PaneId) -> bool {
        self.root.contains(pane)
    }

    pub fn split_from(&self, pane: PaneId) -> Option<PaneId> {
        self.split_from.get(&pane).copied()
    }

    /// Put `new` next to `target` (after it). Returns false if `target` isn't here.
    pub fn split(&mut self, target: PaneId, new: PaneId, dir: Dir) -> bool {
        let side = if dir == Dir::Row { Direction::Right } else { Direction::Down };
        self.insert_beside(target, new, side)
    }

    /// Put `new` on `side` of `target`: a sibling taking half of the target's share when
    /// the parent splits that way, else the target's slot is split in two.
    pub fn insert_beside(&mut self, target: PaneId, new: PaneId, side: Direction) -> bool {
        let Some(path) = self.root.path_to(target) else { return false };
        let (dir, before) = side_dir(side);
        self.split_from.insert(new, target);
        if let Some((&last, parent)) = path.split_last()
            && let Some(Node::Split { dir: pdir, children }) = self.root.at_mut(parent)
            && *pdir == dir
        {
            let half = children[last].1 / 2.0;
            children[last].1 = half;
            children.insert(if before { last } else { last + 1 }, (Node::Leaf(new), half));
            return true;
        }
        let node = self.root.at_mut(&path).expect("path from path_to");
        let pair = if before { [new, target] } else { [target, new] };
        *node = Node::Split { dir, children: pair.map(|p| (Node::Leaf(p), 0.5)).into() };
        true
    }

    /// Drag-and-drop onto an edge of another pane (FEATURES §18): take `pane` out and put
    /// it on `side` of `target`. False if either is missing, they are the same, or `pane`
    /// is the only pane.
    pub fn move_beside(&mut self, pane: PaneId, target: PaneId, side: Direction) -> bool {
        if pane == target || !self.contains(target) || self.remove(pane) != Removed::Done {
            return false;
        }
        self.insert_beside(target, pane, side)
    }

    /// Drop near an edge of the whole tab: `pane` runs along that edge with a third of the
    /// space.
    pub fn move_to_edge(&mut self, pane: PaneId, side: Direction) -> bool {
        if self.remove(pane) != Removed::Done {
            return false;
        }
        let (dir, before) = side_dir(side);
        let leaf = (Node::Leaf(pane), 1.0 / 3.0);
        match &mut self.root {
            Node::Split { dir: d, children } if *d == dir => {
                children.iter_mut().for_each(|(_, s)| *s *= 2.0 / 3.0);
                if before { children.insert(0, leaf) } else { children.push(leaf) }
            }
            root => {
                let old = (std::mem::replace(root, Node::Leaf(pane)), 2.0 / 3.0);
                *root = Node::Split { dir, children: if before { vec![leaf, old] } else { vec![old, leaf] } };
            }
        }
        true
    }

    /// Swap two panes' places; every slot keeps its size (Wave's "swap" drop, ⌃⇧⌘ arrows).
    /// Returns false unless both are here and differ.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> bool {
        if a == b || !self.contains(a) || !self.contains(b) {
            return false;
        }
        fn walk(n: &mut Node, a: PaneId, b: PaneId) {
            match n {
                Node::Leaf(p) if *p == a => *p = b,
                Node::Leaf(p) if *p == b => *p = a,
                Node::Leaf(_) => {}
                Node::Split { children, .. } => children.iter_mut().for_each(|(c, _)| walk(c, a, b)),
            }
        }
        walk(&mut self.root, a, b);
        true
    }

    /// Close `pane`, giving its space back (see the module docs).
    pub fn remove(&mut self, pane: PaneId) -> Removed {
        let Some(path) = self.root.path_to(pane) else { return Removed::NotFound };
        let Some((&last, parent_path)) = path.split_last() else {
            return Removed::Last;
        };
        let from = self.split_from.get(&pane).copied();
        let Some(Node::Split { children, .. }) = self.root.at_mut(parent_path) else { unreachable!() };
        let (_, freed) = children.remove(last);
        let heir = from
            .and_then(|f| children.iter().position(|(c, _)| c.contains(f)))
            .unwrap_or(last.saturating_sub(1).min(children.len() - 1));
        children[heir].1 += freed;
        // Panes split from the closed one now count as split from its own origin.
        for v in self.split_from.values_mut() {
            if *v == pane
                && let Some(f) = from
            {
                *v = f;
            }
        }
        self.split_from.remove(&pane);
        self.split_from.retain(|_, v| *v != pane);
        self.normalize_at(parent_path);
        Removed::Done
    }

    /// After a removal: a split with one child becomes that child, and a split inside a
    /// split of the same direction is merged into it.
    fn normalize_at(&mut self, path: &[usize]) {
        let node = self.root.at_mut(path).expect("valid path");
        if let Node::Split { children, .. } = node
            && children.len() == 1
        {
            let (only, _) = children.pop().unwrap();
            *node = only;
        }
        // Merge `node` into its parent if both split the same way.
        let Some((&idx, parent_path)) = path.split_last() else { return };
        let Some(Node::Split { dir: pdir, children: pch }) = self.root.at_mut(parent_path) else { return };
        let pdir = *pdir;
        if let (Node::Split { dir, children: inner }, share) = &pch[idx]
            && *dir == pdir
        {
            let share = *share;
            let inner: Vec<(Node, f32)> = inner.iter().map(|(n, s)| (n.clone(), s * share)).collect();
            pch.splice(idx..=idx, inner);
        }
    }

    /// Lay the tree out in `area`, with `gap` pixels between siblings.
    pub fn place(&self, area: Rect, gap: f32) -> Placed {
        self.place_with(area, gap, &|_| None)
    }

    /// Like [`Tree::place`], but a pane for which `fixed` gives a height keeps exactly that
    /// height inside a stacked split (a collapsed strip); its neighbours share the rest.
    pub fn place_with(&self, area: Rect, gap: f32, fixed: &dyn Fn(PaneId) -> Option<f32>) -> Placed {
        let mut out = Placed::default();
        place(&self.root, area, gap, fixed, &mut Vec::new(), &mut out);
        out
    }

    /// Move the gap after child `index` of the split at `path` by `delta` pixels, keeping
    /// both sides at least `min` pixels wide.
    pub fn drag_gap(&mut self, path: &[usize], index: usize, delta: f32, span: f32, min: f32) -> bool {
        let Some(Node::Split { children, .. }) = self.root.at_mut(path) else { return false };
        if index + 1 >= children.len() || span <= 0.0 {
            return false;
        }
        let (a, b) = (children[index].1, children[index + 1].1);
        let min = (min / span).min((a + b) / 2.0);
        let d = (delta / span).clamp(min - a, b - min);
        if d == 0.0 {
            return false;
        }
        children[index].1 = a + d;
        children[index + 1].1 = b - d;
        true
    }

    /// Make both sides of a gap equal (double-click, FEATURES §2).
    pub fn equalize(&mut self, path: &[usize], index: usize) -> bool {
        let Some(Node::Split { children, .. }) = self.root.at_mut(path) else { return false };
        if index + 1 >= children.len() {
            return false;
        }
        let avg = (children[index].1 + children[index + 1].1) / 2.0;
        children[index].1 = avg;
        children[index + 1].1 = avg;
        true
    }

    /// Serialize; `leaf` describes each pane.
    pub fn to_spec(&self, leaf: &mut impl FnMut(PaneId) -> LeafSpec) -> Spec {
        to_spec(&self.root, leaf)
    }

    /// Build a tree from a spec; `leaf` creates each pane and returns its id. `None` if a
    /// split has no panes.
    pub fn from_spec(spec: &Spec, leaf: &mut impl FnMut(&LeafSpec) -> PaneId) -> Option<Tree> {
        Some(Tree { root: from_spec(spec, leaf)?, split_from: HashMap::new() })
    }
}

/// The height a node needs if all of it is fixed-height strips.
fn fixed_height(node: &Node, gap: f32, fixed: &dyn Fn(PaneId) -> Option<f32>) -> Option<f32> {
    match node {
        Node::Leaf(p) => fixed(*p),
        Node::Split { dir, children } => {
            let hs: Option<Vec<f32>> = children.iter().map(|(c, _)| fixed_height(c, gap, fixed)).collect();
            let hs = hs?;
            Some(match dir {
                Dir::Row => hs.into_iter().fold(0.0, f32::max),
                Dir::Col => hs.iter().sum::<f32>() + gap * (hs.len().saturating_sub(1)) as f32,
            })
        }
    }
}

fn place(
    node: &Node,
    area: Rect,
    gap: f32,
    fixed: &dyn Fn(PaneId) -> Option<f32>,
    path: &mut Vec<usize>,
    out: &mut Placed,
) {
    match node {
        Node::Leaf(p) => out.panes.push((*p, area)),
        Node::Split { dir, children } => {
            let n = children.len() as f32;
            let total = if *dir == Dir::Row { area.w } else { area.h };
            let span = (total - gap * (n - 1.0)).max(0.0);
            // Stacked children that are fixed strips keep their height; the others share the rest.
            let fixes: Vec<Option<f32>> = if *dir == Dir::Col {
                children.iter().map(|(c, _)| fixed_height(c, gap, fixed)).collect()
            } else {
                vec![None; children.len()]
            };
            let fixed_sum: f32 = fixes.iter().flatten().sum();
            let flex_share: f32 = children.iter().zip(&fixes).filter(|(_, f)| f.is_none()).map(|((_, s), _)| *s).sum();
            let flex_span = (span - fixed_sum).max(0.0);
            let mut pos = if *dir == Dir::Row { area.x } else { area.y };
            for (i, (child, share)) in children.iter().enumerate() {
                let size = match fixes[i] {
                    Some(h) => h,
                    None if fixes.iter().any(Option::is_some) => share / flex_share.max(1e-6) * flex_span,
                    None => share * span,
                };
                // Round to whole pixels; the last child takes what is left.
                let end = if i + 1 == children.len() && fixes.iter().all(Option::is_none) {
                    if *dir == Dir::Row { area.x + area.w } else { area.y + area.h }
                } else {
                    (pos + size).round()
                };
                let r = match dir {
                    Dir::Row => Rect::new(pos, area.y, end - pos, area.h),
                    Dir::Col => Rect::new(area.x, pos, area.w, end - pos),
                };
                path.push(i);
                place(child, r, gap, fixed, path, out);
                path.pop();
                if i + 1 < children.len() {
                    let rect = match dir {
                        Dir::Row => Rect::new(end, area.y, gap, area.h),
                        Dir::Col => Rect::new(area.x, end, area.w, gap),
                    };
                    out.gaps.push(Gap { path: path.clone(), index: i, dir: *dir, rect, span });
                }
                pos = end + gap;
            }
        }
    }
}

/// The pane next to `from` in direction `d`: among the panes on that side that overlap it
/// on the other axis, the nearest, then the one with the most overlap.
/// The split direction a side belongs to, and whether it comes first.
fn side_dir(side: Direction) -> (Dir, bool) {
    match side {
        Direction::Left => (Dir::Row, true),
        Direction::Right => (Dir::Row, false),
        Direction::Up => (Dir::Col, true),
        Direction::Down => (Dir::Col, false),
    }
}

pub fn neighbor(placed: &Placed, from: PaneId, d: Direction) -> Option<PaneId> {
    let a = placed.rect(from)?;
    let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.0);
    placed
        .panes
        .iter()
        .filter(|(p, _)| *p != from)
        .filter_map(|&(p, b)| {
            let (dist, ov) = match d {
                Direction::Left => (a.x - (b.x + b.w), overlap(a.y, a.y + a.h, b.y, b.y + b.h)),
                Direction::Right => (b.x - (a.x + a.w), overlap(a.y, a.y + a.h, b.y, b.y + b.h)),
                Direction::Up => (a.y - (b.y + b.h), overlap(a.x, a.x + a.w, b.x, b.x + b.w)),
                Direction::Down => (b.y - (a.y + a.h), overlap(a.x, a.x + a.w, b.x, b.x + b.w)),
            };
            (dist >= -0.5 && ov > 0.0).then_some((p, dist, ov))
        })
        .min_by(|x, y| x.1.total_cmp(&y.1).then(y.2.total_cmp(&x.2)))
        .map(|(p, _, _)| p)
}

// ---------------------------------------------------------------- TOML form

/// A split tree as written in `config.toml` layouts and the session file (FEATURES §10):
/// a split has `split`, `sizes` and `panes`; a leaf has `type` and its options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Spec {
    Split {
        split: Dir,
        /// Relative sizes (any positive numbers; written as percentages).
        #[serde(default)]
        sizes: Vec<f32>,
        panes: Vec<Spec>,
    },
    Leaf(LeafSpec),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LeafSpec {
    /// `terminal` (widgets and plugins arrive in Phase 4).
    #[serde(rename = "type", default = "terminal")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

fn terminal() -> String {
    "terminal".into()
}

fn to_spec(node: &Node, leaf: &mut impl FnMut(PaneId) -> LeafSpec) -> Spec {
    match node {
        Node::Leaf(p) => Spec::Leaf(leaf(*p)),
        Node::Split { dir, children } => Spec::Split {
            split: *dir,
            sizes: children.iter().map(|(_, s)| (s * 1000.0).round() / 10.0).collect(),
            panes: children.iter().map(|(c, _)| to_spec(c, leaf)).collect(),
        },
    }
}

fn from_spec(spec: &Spec, leaf: &mut impl FnMut(&LeafSpec) -> PaneId) -> Option<Node> {
    match spec {
        Spec::Leaf(l) => Some(Node::Leaf(leaf(l))),
        Spec::Split { split, sizes, panes } => {
            let mut children: Vec<(Node, f32)> = Vec::new();
            for (i, p) in panes.iter().enumerate() {
                let share = sizes.get(i).copied().filter(|s| s.is_finite() && *s > 0.0).unwrap_or(0.0);
                if let Some(n) = from_spec(p, leaf) {
                    children.push((n, share));
                }
            }
            match children.len() {
                0 => None,
                1 => children.pop().map(|(n, _)| n),
                n => {
                    // Missing sizes share equally; then normalize to 1.
                    let given: f32 = children.iter().map(|c| c.1).sum();
                    let missing = children.iter().filter(|c| c.1 == 0.0).count();
                    let fill = if given > 0.0 { given / (n - missing).max(1) as f32 } else { 1.0 };
                    for c in &mut children {
                        if c.1 == 0.0 {
                            c.1 = fill;
                        }
                    }
                    let sum: f32 = children.iter().map(|c| c.1).sum();
                    children.iter_mut().for_each(|c| c.1 /= sum);
                    Some(Node::Split { dir: *split, children })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shares(t: &Tree) -> Vec<f32> {
        match &t.root {
            Node::Split { children, .. } => children.iter().map(|c| (c.1 * 1000.0).round() / 1000.0).collect(),
            Node::Leaf(_) => vec![1.0],
        }
    }

    #[test]
    fn same_direction_split_adds_a_sibling() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        t.split(2, 3, Dir::Row);
        assert_eq!(t.leaves(), [1, 2, 3]);
        assert_eq!(shares(&t), [0.5, 0.25, 0.25]);
        // Other direction nests.
        t.split(3, 4, Dir::Col);
        assert_eq!(t.leaves(), [1, 2, 3, 4]);
        assert!(matches!(&t.root, Node::Split { children, .. } if children.len() == 3));
    }

    #[test]
    fn split_then_close_restores_sizes() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        let r = t.place(Rect::new(0.0, 0.0, 1000.0, 500.0), 0.0);
        t.drag_gap(&r.gaps[0].path, 0, 200.0, r.gaps[0].span, 50.0);
        assert_eq!(shares(&t), [0.7, 0.3]);
        let before = t.clone().root;
        t.split(1, 3, Dir::Row); // 1 | 3 | 2
        assert_eq!(t.leaves(), [1, 3, 2]);
        assert_eq!(t.remove(3), Removed::Done);
        assert_eq!(t.root, before);
    }

    #[test]
    fn close_gives_space_to_origin_else_before_else_after() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row); // 1 | 2
        t.split(2, 3, Dir::Row); // 1 | 2 | 3  (0.5, 0.25, 0.25)
        t.split(1, 4, Dir::Row); // 1 | 4 | 2 | 3  (0.25, 0.25, 0.25, 0.25)
        // 3 was split from 2: 2 gets it back.
        t.remove(3);
        assert_eq!(t.leaves(), [1, 4, 2]);
        assert_eq!(shares(&t), [0.25, 0.25, 0.5]);
        // 1 has no origin: its space goes to the one after (nothing before).
        t.remove(1);
        assert_eq!(t.leaves(), [4, 2]);
        assert_eq!(shares(&t), [0.5, 0.5]);
    }

    #[test]
    fn closing_flattens_nesting() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row); // row[1, 2]
        t.split(2, 3, Dir::Col); // row[1, col[2, 3]]
        t.split(3, 4, Dir::Row); // row[1, col[2, row[3, 4]]]
        t.remove(2); // col has one child: row[3,4] → merged into the outer row
        assert_eq!(t.leaves(), [1, 3, 4]);
        match &t.root {
            Node::Split { dir: Dir::Row, children } => {
                assert_eq!(children.len(), 3);
                assert!(children.iter().all(|c| matches!(c.0, Node::Leaf(_))));
                let sum: f32 = children.iter().map(|c| c.1).sum();
                assert!((sum - 1.0).abs() < 1e-5);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(t.remove(1), Removed::Done);
        assert_eq!(t.remove(3), Removed::Done);
        assert_eq!(t.root, Node::Leaf(4));
        assert_eq!(t.remove(4), Removed::Last);
        assert_eq!(t.remove(9), Removed::NotFound);
    }

    #[test]
    fn place_gaps_and_neighbors() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        t.split(2, 3, Dir::Col);
        let p = t.place(Rect::new(0.0, 0.0, 1010.0, 510.0), 10.0);
        assert_eq!(p.rect(1), Some(Rect::new(0.0, 0.0, 500.0, 510.0)));
        assert_eq!(p.rect(2), Some(Rect::new(510.0, 0.0, 500.0, 250.0)));
        assert_eq!(p.rect(3), Some(Rect::new(510.0, 260.0, 500.0, 250.0)));
        assert_eq!(p.gaps.len(), 2);
        assert_eq!(neighbor(&p, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&p, 3, Direction::Up), Some(2));
        assert_eq!(neighbor(&p, 3, Direction::Left), Some(1));
        assert_eq!(neighbor(&p, 1, Direction::Left), None);
    }

    #[test]
    fn drag_respects_min_and_equalize() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        assert!(t.drag_gap(&[], 0, 10_000.0, 1000.0, 100.0));
        assert_eq!(shares(&t), [0.9, 0.1]);
        assert!(t.equalize(&[], 0));
        assert_eq!(shares(&t), [0.5, 0.5]);
    }

    #[test]
    fn spec_round_trip_through_toml() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        t.split(2, 3, Dir::Col);
        let spec = t.to_spec(&mut |p| LeafSpec {
            cwd: Some(format!("/tmp/{p}")),
            ..LeafSpec { kind: "terminal".into(), ..Default::default() }
        });
        #[derive(Serialize, Deserialize)]
        struct Doc {
            root: Spec,
        }
        let text = toml::to_string(&Doc { root: spec.clone() }).unwrap();
        let back: Doc = toml::from_str(&text).unwrap();
        assert_eq!(back.root, spec);
        let mut next = 10;
        let mut cwds = Vec::new();
        let t2 = Tree::from_spec(&back.root, &mut |l| {
            cwds.push(l.cwd.clone().unwrap());
            next += 1;
            next
        })
        .unwrap();
        assert_eq!(t2.leaves(), [11, 12, 13]);
        assert_eq!(cwds, ["/tmp/1", "/tmp/2", "/tmp/3"]);
        // A leaf with only `type`.
        let leaf: Spec = toml::from_str("type = \"terminal\"\ncwd = \"~\"").unwrap();
        assert!(matches!(leaf, Spec::Leaf(LeafSpec { ref kind, .. }) if kind == "terminal"));
    }

    #[test]
    fn swap_trades_places_and_keeps_sizes() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        t.split(2, 3, Dir::Col);
        let before = t.clone();
        assert!(t.swap(1, 3));
        assert_eq!(t.leaves(), vec![3, 2, 1]);
        assert!(!t.swap(1, 1));
        assert!(!t.swap(1, 9));
        t.swap(3, 1);
        assert_eq!(t.root, before.root);
    }

    #[test]
    fn moving_beside_a_pane_follows_the_drop_side() {
        // row(1, col(2, 3))
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        t.split(2, 3, Dir::Col);
        // 3 left of 1: a sibling in the row, before 1; the column collapses to 2.
        assert!(t.move_beside(3, 1, Direction::Left));
        assert_eq!(t.leaves(), vec![3, 1, 2]);
        assert!(matches!(&t.root, Node::Split { dir: Dir::Row, children } if children.len() == 3));
        // 3 above 2: 2's slot splits into a column, 3 first.
        assert!(t.move_beside(3, 2, Direction::Up));
        assert_eq!(t.leaves(), vec![1, 3, 2]);
        assert!(!t.move_beside(1, 1, Direction::Up));
        assert!(!t.move_beside(1, 9, Direction::Up));
        let shares: f32 = match &t.root {
            Node::Split { children, .. } => children.iter().map(|(_, s)| s).sum(),
            _ => 0.0,
        };
        assert!((shares - 1.0).abs() < 1e-4);
    }

    #[test]
    fn moving_to_a_tab_edge_spans_it() {
        let mut t = Tree::new(1);
        t.split(1, 2, Dir::Row);
        t.split(2, 3, Dir::Row);
        assert!(t.move_to_edge(3, Direction::Down));
        match &t.root {
            Node::Split { dir: Dir::Col, children } => {
                assert_eq!(children.len(), 2);
                assert_eq!(children[1].0, Node::Leaf(3));
                assert!((children[1].1 - 1.0 / 3.0).abs() < 1e-4);
            }
            other => panic!("{other:?}"),
        }
        // Same direction as the root: joins it.
        assert!(t.move_to_edge(1, Direction::Up));
        assert_eq!(t.leaves(), vec![1, 2, 3]);
        let mut one = Tree::new(1);
        assert!(!one.move_to_edge(1, Direction::Left), "the only pane stays");
    }
}
