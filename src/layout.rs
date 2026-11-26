//! Split-pane tree for one tab.

use crate::pane::PaneId;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn clip(&self) -> [f32; 4] {
        [self.x, self.y, self.right(), self.bottom()]
    }

}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Children side by side, separated by a vertical line.
    Horizontal,
    /// Children stacked, separated by a horizontal line.
    Vertical,
}

#[derive(Debug, Clone)]
pub enum Node {
    Leaf(PaneId),
    Split { axis: Axis, ratio: f32, a: Box<Node>, b: Box<Node> },
}

#[derive(Debug, Clone)]
pub struct Divider {
    /// The 1px line.
    pub line: Rect,
    pub axis: Axis,
    /// Rect of the split node, for converting a drag position into a ratio.
    pub parent: Rect,
    /// Path of child indices from the root to the split node.
    pub path: Vec<u8>,
}

impl Node {
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { a, b, .. } => {
                a.collect(out);
                b.collect(out);
            },
        }
    }

    /// Split the leaf `target`, putting `new` after it.
    pub fn split(&mut self, target: PaneId, new: PaneId, axis: Axis) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split {
                    axis,
                    ratio: 0.5,
                    a: Box::new(Node::Leaf(target)),
                    b: Box::new(Node::Leaf(new)),
                };
                true
            },
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(target, new, axis) || b.split(target, new, axis),
        }
    }

    /// Remove a leaf, collapsing its parent split. Returns false if `target` is the root leaf.
    pub fn remove(&mut self, target: PaneId) -> bool {
        let Node::Split { a, b, .. } = self else { return false };
        if matches!(**a, Node::Leaf(id) if id == target) {
            *self = (**b).clone();
            return true;
        }
        if matches!(**b, Node::Leaf(id) if id == target) {
            *self = (**a).clone();
            return true;
        }
        a.remove(target) || b.remove(target)
    }

    pub fn set_ratio(&mut self, path: &[u8], value: f32) {
        match (self, path.split_first()) {
            (Node::Split { ratio, .. }, None) => *ratio = value.clamp(0.1, 0.9),
            (Node::Split { a, b, .. }, Some((first, rest))) => {
                if *first == 0 { a.set_ratio(rest, value) } else { b.set_ratio(rest, value) }
            },
            _ => {},
        }
    }

    pub fn layout(&self, rect: Rect, panes: &mut Vec<(PaneId, Rect)>, dividers: &mut Vec<Divider>) {
        self.layout_inner(rect, panes, dividers, &mut Vec::new());
    }

    fn layout_inner(&self, rect: Rect, panes: &mut Vec<(PaneId, Rect)>, dividers: &mut Vec<Divider>, path: &mut Vec<u8>) {
        match self {
            Node::Leaf(id) => panes.push((*id, rect)),
            Node::Split { axis, ratio, a, b } => {
                let (ra, line, rb) = match axis {
                    Axis::Horizontal => {
                        let wa = ((rect.w - 1.0) * ratio).round();
                        (
                            Rect::new(rect.x, rect.y, wa, rect.h),
                            Rect::new(rect.x + wa, rect.y, 1.0, rect.h),
                            Rect::new(rect.x + wa + 1.0, rect.y, rect.w - wa - 1.0, rect.h),
                        )
                    },
                    Axis::Vertical => {
                        let ha = ((rect.h - 1.0) * ratio).round();
                        (
                            Rect::new(rect.x, rect.y, rect.w, ha),
                            Rect::new(rect.x, rect.y + ha, rect.w, 1.0),
                            Rect::new(rect.x, rect.y + ha + 1.0, rect.w, rect.h - ha - 1.0),
                        )
                    },
                };
                dividers.push(Divider { line, axis: *axis, parent: rect, path: path.clone() });
                path.push(0);
                a.layout_inner(ra, panes, dividers, path);
                path.pop();
                path.push(1);
                b.layout_inner(rb, panes, dividers, path);
                path.pop();
            },
        }
    }
}

pub struct Tab {
    pub root: Node,
    pub focused: PaneId,
    /// Color of an unseen "command finished" notification.
    pub attention: Option<crate::config::Color>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_remove() {
        let mut root = Node::Leaf(1);
        assert!(root.split(1, 2, Axis::Horizontal));
        assert!(root.split(2, 3, Axis::Vertical));
        assert_eq!(root.leaves(), vec![1, 2, 3]);
        assert!(root.remove(2));
        assert_eq!(root.leaves(), vec![1, 3]);
        assert!(root.remove(1));
        assert_eq!(root.leaves(), vec![3]);
        assert!(!root.remove(3));
    }

    #[test]
    fn layout_divides_space() {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Axis::Horizontal);
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        root.layout(Rect::new(0.0, 0.0, 101.0, 50.0), &mut panes, &mut dividers);
        assert_eq!(panes[0].1, Rect::new(0.0, 0.0, 50.0, 50.0));
        assert_eq!(panes[1].1, Rect::new(51.0, 0.0, 50.0, 50.0));
        assert_eq!(dividers.len(), 1);
    }
}
