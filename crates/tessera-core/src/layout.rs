//! Tiling layout: a tree of splits whose leaves are panes, each pane holding tabs.
//! Arbitrary splits (any count, any direction), presets, focus movement, maximize, save/restore.
use crate::nav::Tab;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub type PaneId = u32;

/// `Row` puts children side by side; `Column` stacks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dir {
    Row,
    Column,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Pane(PaneId),
    Split { dir: Dir, weights: Vec<f32>, children: Vec<Node> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneModel {
    pub tabs: Vec<Tab>,
    pub active: usize,
    closed: Vec<PathBuf>,
}

impl PaneModel {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { tabs: vec![Tab::new(path)], active: 0, closed: vec![] }
    }
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
    pub fn open_tab(&mut self, path: impl Into<PathBuf>) {
        self.tabs.push(Tab::new(path));
        self.active = self.tabs.len() - 1;
    }
    /// Closes a tab. Pinned tabs and the last tab stay. Returns whether it closed.
    pub fn close_tab(&mut self, i: usize) -> bool {
        if self.tabs.len() <= 1 || i >= self.tabs.len() || self.tabs[i].pinned {
            return false;
        }
        let t = self.tabs.remove(i);
        self.closed.push(t.path);
        if self.active >= self.tabs.len() || self.active > i {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        true
    }
    pub fn reopen_closed(&mut self) -> bool {
        match self.closed.pop() {
            Some(p) => {
                self.open_tab(p);
                true
            }
            None => false,
        }
    }
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from < self.tabs.len() && to < self.tabs.len() {
            let active_path = self.tabs[self.active].path.clone();
            let t = self.tabs.remove(from);
            self.tabs.insert(to, t);
            self.active = self.tabs.iter().position(|t| t.path == active_path).unwrap_or(0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toward {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layout {
    root: Node,
    panes: BTreeMap<PaneId, PaneModel>,
    focus: PaneId,
    maximized: Option<PaneId>,
    next_id: PaneId,
}

impl Layout {
    pub fn single(path: impl Into<PathBuf>) -> Self {
        let mut panes = BTreeMap::new();
        panes.insert(0, PaneModel::new(path));
        Self { root: Node::Pane(0), panes, focus: 0, maximized: None, next_id: 1 }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }
    pub fn focus(&self) -> PaneId {
        self.focus
    }
    pub fn pane_ids(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.panes.keys().copied()
    }
    pub fn pane(&self, id: PaneId) -> Option<&PaneModel> {
        self.panes.get(&id)
    }
    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut PaneModel> {
        self.panes.get_mut(&id)
    }
    pub fn set_focus(&mut self, id: PaneId) {
        if self.panes.contains_key(&id) {
            self.focus = id;
        }
    }
    pub fn maximized(&self) -> Option<PaneId> {
        self.maximized
    }
    pub fn toggle_maximize(&mut self) {
        self.maximized = if self.maximized.is_some() { None } else { Some(self.focus) };
    }

    /// Splits `id` in `dir`; the new pane opens on the same folder and takes focus.
    pub fn split(&mut self, id: PaneId, dir: Dir) -> Option<PaneId> {
        let path = self.panes.get(&id)?.tab().path.clone();
        let new = self.next_id;
        self.next_id += 1;
        self.panes.insert(new, PaneModel::new(path));
        split_node(&mut self.root, id, new, dir);
        self.focus = new;
        self.maximized = None;
        Some(new)
    }

    /// Closes a pane. The last pane cannot be closed.
    pub fn close(&mut self, id: PaneId) -> bool {
        if self.panes.len() <= 1 || !self.panes.contains_key(&id) {
            return false;
        }
        remove_node(&mut self.root, id);
        collapse(&mut self.root);
        self.panes.remove(&id);
        if self.focus == id {
            self.focus = self.panes.keys().next().copied().unwrap();
        }
        if self.maximized == Some(id) {
            self.maximized = None;
        }
        true
    }

    /// Pane rectangles in the unit square, honoring split weights. A maximized pane fills it.
    pub fn rects(&self) -> Vec<(PaneId, Rect)> {
        if let Some(m) = self.maximized {
            return vec![(m, Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 })];
        }
        let mut out = vec![];
        place(&self.root, Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut out);
        out
    }

    /// Moves focus to the nearest pane in a direction. Returns whether focus changed.
    pub fn move_focus(&mut self, toward: Toward) -> bool {
        let rects = self.rects();
        let Some((_, cur)) = rects.iter().find(|(id, _)| *id == self.focus) else { return false };
        let (cx, cy) = cur.center();
        let best = rects
            .iter()
            .filter(|(id, _)| *id != self.focus)
            .filter_map(|(id, r)| {
                let (x, y) = r.center();
                let (along, across) = match toward {
                    Toward::Left => (cx - x, (cy - y).abs()),
                    Toward::Right => (x - cx, (cy - y).abs()),
                    Toward::Up => (cy - y, (cx - x).abs()),
                    Toward::Down => (y - cy, (cx - x).abs()),
                };
                (along > 1e-4).then_some((*id, along + across * 2.0))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((id, _)) => {
                self.focus = id;
                true
            }
            None => false,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("layout serializes")
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }

    /// Builds a preset layout, every pane opened on `path`.
    pub fn from_preset(p: Preset, path: impl Into<PathBuf> + Clone) -> Self {
        let mut l = Layout::single(path);
        l.next_id = 1;
        let root = build(&p.shape(), &mut l);
        l.root = root;
        l.focus = 0;
        l
    }
}

/// A shape template used to build presets: `P` is a pane.
enum Shape {
    P,
    S(Dir, Vec<Shape>),
}

fn build(shape: &Shape, l: &mut Layout) -> Node {
    fn go(shape: &Shape, l: &mut Layout, first: &mut bool) -> Node {
        match shape {
            Shape::P => {
                let id = if *first {
                    *first = false;
                    0
                } else {
                    let id = l.next_id;
                    l.next_id += 1;
                    let path = l.panes[&0].tab().path.clone();
                    l.panes.insert(id, PaneModel::new(path));
                    id
                };
                Node::Pane(id)
            }
            Shape::S(dir, kids) => {
                let children: Vec<Node> = kids.iter().map(|k| go(k, l, first)).collect();
                Node::Split { dir: *dir, weights: vec![1.0; children.len()], children }
            }
        }
    }
    let mut first = true;
    go(shape, l, &mut first)
}

/// The twelve built-in layouts, one to four panes. The set covers every arrangement of up to
/// four panes that a tiling file manager needs; QSpace's own list is not published, so this is
/// our definition of "all 12".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Preset {
    Single,
    TwoColumns,
    TwoRows,
    LeftAndTwoRight,
    RightAndTwoLeft,
    TopAndTwoBottom,
    BottomAndTwoTop,
    ThreeColumns,
    ThreeRows,
    Grid2x2,
    FourColumns,
    FourRows,
}

impl Preset {
    pub const ALL: [Preset; 12] = [
        Preset::Single,
        Preset::TwoColumns,
        Preset::TwoRows,
        Preset::LeftAndTwoRight,
        Preset::RightAndTwoLeft,
        Preset::TopAndTwoBottom,
        Preset::BottomAndTwoTop,
        Preset::ThreeColumns,
        Preset::ThreeRows,
        Preset::Grid2x2,
        Preset::FourColumns,
        Preset::FourRows,
    ];

    /// The action-registry id that selects this preset.
    pub fn action_id(self) -> &'static str {
        match self {
            Preset::Single => "layout.single",
            Preset::TwoColumns => "layout.two_columns",
            Preset::TwoRows => "layout.two_rows",
            Preset::LeftAndTwoRight => "layout.left_and_two_right",
            Preset::RightAndTwoLeft => "layout.right_and_two_left",
            Preset::TopAndTwoBottom => "layout.top_and_two_bottom",
            Preset::BottomAndTwoTop => "layout.bottom_and_two_top",
            Preset::ThreeColumns => "layout.three_columns",
            Preset::ThreeRows => "layout.three_rows",
            Preset::Grid2x2 => "layout.grid",
            Preset::FourColumns => "layout.four_columns",
            Preset::FourRows => "layout.four_rows",
        }
    }

    pub fn pane_count(self) -> usize {
        use Preset::*;
        match self {
            Single => 1,
            TwoColumns | TwoRows => 2,
            LeftAndTwoRight | RightAndTwoLeft | TopAndTwoBottom | BottomAndTwoTop | ThreeColumns | ThreeRows => 3,
            Grid2x2 | FourColumns | FourRows => 4,
        }
    }

    fn shape(self) -> Shape {
        use Dir::*;
        use Shape::*;
        let many = |dir, n: usize| S(dir, (0..n).map(|_| P).collect());
        match self {
            Preset::Single => P,
            Preset::TwoColumns => many(Row, 2),
            Preset::TwoRows => many(Column, 2),
            Preset::LeftAndTwoRight => S(Row, vec![P, many(Column, 2)]),
            Preset::RightAndTwoLeft => S(Row, vec![many(Column, 2), P]),
            Preset::TopAndTwoBottom => S(Column, vec![P, many(Row, 2)]),
            Preset::BottomAndTwoTop => S(Column, vec![many(Row, 2), P]),
            Preset::ThreeColumns => many(Row, 3),
            Preset::ThreeRows => many(Column, 3),
            Preset::Grid2x2 => S(Column, vec![many(Row, 2), many(Row, 2)]),
            Preset::FourColumns => many(Row, 4),
            Preset::FourRows => many(Column, 4),
        }
    }
}

fn split_node(n: &mut Node, target: PaneId, new: PaneId, dir: Dir) -> bool {
    match n {
        Node::Pane(id) if *id == target => {
            *n = Node::Split { dir, weights: vec![1.0, 1.0], children: vec![Node::Pane(target), Node::Pane(new)] };
            true
        }
        Node::Pane(_) => false,
        Node::Split { dir: d, weights, children } => {
            if let Some(i) = children.iter().position(|c| matches!(c, Node::Pane(id) if *id == target)) {
                if *d == dir {
                    // Same direction: add a sibling instead of nesting.
                    children.insert(i + 1, Node::Pane(new));
                    weights.insert(i + 1, weights[i]);
                    return true;
                }
            }
            children.iter_mut().any(|c| split_node(c, target, new, dir))
        }
    }
}

fn remove_node(n: &mut Node, target: PaneId) {
    if let Node::Split { weights, children, .. } = n {
        if let Some(i) = children.iter().position(|c| matches!(c, Node::Pane(id) if *id == target)) {
            children.remove(i);
            weights.remove(i);
        } else {
            children.iter_mut().for_each(|c| remove_node(c, target));
        }
    }
}

/// Removes single-child splits and merges nested splits that now share a direction.
fn collapse(n: &mut Node) {
    if let Node::Split { dir, weights, children } = n {
        children.iter_mut().for_each(collapse);
        let mut i = 0;
        while i < children.len() {
            let merge = matches!(&children[i], Node::Split { dir: d, .. } if d == dir);
            if merge {
                let w = weights.remove(i);
                if let Node::Split { weights: cw, children: cc, .. } = children.remove(i) {
                    let total: f32 = cw.iter().sum();
                    for (k, (cwk, cck)) in cw.into_iter().zip(cc).enumerate() {
                        weights.insert(i + k, w * cwk / total);
                        children.insert(i + k, cck);
                    }
                }
            } else {
                i += 1;
            }
        }
        if children.len() == 1 {
            *n = children.remove(0);
        }
    }
}

fn place(n: &Node, r: Rect, out: &mut Vec<(PaneId, Rect)>) {
    match n {
        Node::Pane(id) => out.push((*id, r)),
        Node::Split { dir, weights, children } => {
            let total: f32 = weights.iter().sum();
            let mut off = 0.0;
            for (c, w) in children.iter().zip(weights) {
                let frac = w / total;
                let cr = match dir {
                    Dir::Row => Rect { x: r.x + off * r.w, y: r.y, w: r.w * frac, h: r.h },
                    Dir::Column => Rect { x: r.x, y: r.y + off * r.h, w: r.w, h: r.h * frac },
                };
                place(c, cr, out);
                off += frac;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(l: &Layout) -> f32 {
        l.rects().iter().map(|(_, r)| r.w * r.h).sum()
    }

    #[test]
    fn every_preset_builds_tiles_the_window_and_round_trips() {
        for p in Preset::ALL {
            let l = Layout::from_preset(p, "/tmp");
            assert_eq!(l.pane_ids().count(), p.pane_count(), "{p:?}");
            assert!((area(&l) - 1.0).abs() < 1e-4, "{p:?} must tile the window");
            let again = Layout::from_json(&l.to_json()).unwrap();
            assert_eq!(again.root(), l.root(), "{p:?}");
            assert_eq!(again.rects(), l.rects(), "{p:?}");
        }
    }

    #[test]
    fn six_pane_workspace_survives_save_and_restore() {
        let mut l = Layout::from_preset(Preset::Grid2x2, "/Users/x");
        let a = l.split(1, Dir::Row).unwrap();
        l.split(a, Dir::Column).unwrap();
        assert_eq!(l.pane_ids().count(), 6);
        l.pane_mut(0).unwrap().open_tab("/etc");
        l.pane_mut(0).unwrap().tab_mut().pinned = true;
        l.pane_mut(2).unwrap().tab_mut().go("/var");
        l.toggle_maximize();
        let r = Layout::from_json(&l.to_json()).unwrap();
        assert_eq!(r.root(), l.root());
        assert_eq!(r.focus(), l.focus());
        assert_eq!(r.maximized(), l.maximized());
        assert_eq!(r.pane(0).unwrap().tabs.len(), 2);
        assert!(r.pane(0).unwrap().tabs[1].pinned);
        assert_eq!(r.pane(2).unwrap().tab().path, std::path::Path::new("/var"));
        assert_eq!(r.to_json(), l.to_json());
    }

    #[test]
    fn close_collapses_the_tree() {
        let mut l = Layout::single("/");
        let b = l.split(0, Dir::Row).unwrap();
        l.split(b, Dir::Column).unwrap();
        assert!(l.close(2));
        assert!(l.close(1));
        assert_eq!(l.root(), &Node::Pane(0));
        assert!(!l.close(0), "last pane stays");
    }

    #[test]
    fn same_direction_split_adds_a_sibling() {
        let mut l = Layout::single("/");
        let b = l.split(0, Dir::Row).unwrap();
        l.split(b, Dir::Row).unwrap();
        match l.root() {
            Node::Split { children, .. } => assert_eq!(children.len(), 3),
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn focus_moves_spatially() {
        let mut l = Layout::from_preset(Preset::Grid2x2, "/");
        l.set_focus(0);
        assert!(l.move_focus(Toward::Right));
        assert_eq!(l.focus(), 1);
        assert!(l.move_focus(Toward::Down));
        assert_eq!(l.focus(), 3);
        assert!(l.move_focus(Toward::Left));
        assert_eq!(l.focus(), 2);
        assert!(!l.move_focus(Toward::Left));
    }

    #[test]
    fn tabs_pin_reorder_reopen() {
        let mut p = PaneModel::new("/a");
        p.open_tab("/b");
        p.open_tab("/c");
        p.tabs[0].pinned = true;
        assert!(!p.close_tab(0), "pinned stays");
        assert!(p.close_tab(2));
        assert!(p.reopen_closed());
        assert_eq!(p.tab().path, std::path::Path::new("/c"));
        p.move_tab(2, 1);
        assert_eq!(p.tabs[1].path, std::path::Path::new("/c"));
        assert_eq!(p.tab().path, std::path::Path::new("/c"), "active tab follows the move");
    }
}
