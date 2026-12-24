//! Layout of a changed page: a new tree takes over from the old one what comes out the same.
//!
//! The boxes are always built anew, so nothing has to say which ones are out of date. A subtree equal to an old one
//! gets its finished layout. The layout then asks every box whether it is to be laid out for the same room as before
//! (`Box::key`), and if so, leaves its content alone. The last pass moves such content to its new place.

use crate::{
    grid::Laid,
    inline::Frag,
    tree::{Box, Id, Kind, Notes, Rule, Tree, Widget},
};
use rf_css::{
    Style,
    style::{Position, Size},
};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

/// Where the content of a taken over box was laid out: the corner of the box on the old page.
/// Boxes laid out in this pass have none, because their content is relative to them.
#[derive(Default)]
pub(crate) struct Origins(Vec<Option<(f32, f32)>>);

impl Origins {
    pub fn get(&self, id: Id) -> Option<(f32, f32)> {
        self.0.get(id).copied().flatten()
    }

    pub fn forget(&mut self, id: Id) {
        if let Some(o) = self.0.get_mut(id) {
            *o = None;
        }
    }

    /// Boxes with content from the old page that the last pass has not moved to its new place.
    pub fn left(self) -> impl Iterator<Item = (Id, (f32, f32))> {
        self.0.into_iter().enumerate().filter_map(|(i, o)| Some((i, o?)))
    }
}

pub(crate) fn hash(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    // Zero stands for no key.
    h.finish().max(1)
}

/// Whether the layout of a box depends on something that its key doesn't tell.
fn elusive(s: &Style) -> bool {
    let percent = |z: &Size| matches!(z, Size::Len(l) if l.has_percent());
    // Whether such a percentage means anything depends on boxes far above. A shape comes from an image.
    s.position == Position::Relative && (percent(&s.top) || percent(&s.bottom)) || s.rare.shape_outside.is_some()
}

/// Whether both boxes, without their children, give the same layout.
fn alike(a: &Box, b: &Box) -> bool {
    let kind = match (&a.kind, &b.kind) {
        // White space in the old text is already collapsed, so its key keeps what it was like before.
        (Kind::Text(_), Kind::Text(_)) => a.key == b.key,
        (x, y) => x == y,
    };
    let widget = match (&a.widget, &b.widget) {
        // The width of a list comes from all its options.
        (Widget::Select, _) => false,
        (Widget::Check { .. }, Widget::Check { .. }) | (Widget::Range { .. }, Widget::Range { .. }) | (Widget::Color(_), Widget::Color(_)) | (Widget::Bar { .. }, Widget::Bar { .. }) => true,
        (x, y) => x == y,
    };
    let (s, t) = (&a.style, &b.style);
    // The table decides about colours of shared borders when it is laid out.
    let shared = || {
        let borders = |s: &Style| {
            let styles = [s.border_top_style, s.border_right_style, s.border_bottom_style, s.border_left_style];
            (styles, [s.border_top_color, s.border_right_color, s.border_bottom_color, s.border_left_color].map(|c| c.resolve(s.color)))
        };
        let table = matches!(b.kind, Kind::Table | Kind::RowGroup | Kind::Row | Kind::Cell { .. } | Kind::Column { .. }) && t.border_collapse;
        !table || borders(s) == borders(t)
    };
    let holds = |s: &Style| (s.anchors(), s.anchors_fixed());
    kind && widget
        && (a.item, a.opened, a.captioned) == (b.item, b.opened, b.captioned)
        && a.natural == b.natural
        && a.marker == b.marker
        && !elusive(t)
        && (Rc::ptr_eq(s, t) || s.same_layout(t) && holds(s) == holds(t) && shared())
}

/// What a box is taken over with.
#[derive(Clone, Copy, Default)]
struct Within {
    /// The columns that divide it.
    columns: bool,
    /// A finished layout, which decided what `line-clamp` and the like hide.
    known: bool,
    /// It was hidden by something that was not taken over.
    shown: bool,
}

struct Takeover<'a> {
    old: Tree,
    new: &'a mut Tree,
    /// New number of every old box that was taken over.
    to: Vec<Option<Id>>,
    origins: Vec<Option<(f32, f32)>>,
}

/// Gives the boxes of `new` the finished layout of equal boxes from `old`.
pub(crate) fn take_over(old: Tree, new: &mut Tree) -> Origins {
    let plain = |t: &Tree| !t.vertical && !t.annotated && t.leads.is_empty();
    if !plain(&old) || !plain(new) {
        return Origins::default();
    }
    let (to, origins) = (vec![None; old.boxes.len()], vec![None; new.boxes.len()]);
    let (from, root) = (old.root, new.root);
    let mut t = Takeover { old, new, to, origins };
    if t.pair(from, root) {
        t.take(from, root, Within::default());
    }
    let Takeover { old, new, to, origins } = t;
    new.notes = old.notes.moved(&to);
    let at = |id: Id| to[id];
    new.rules = old.rules.into_iter().filter_map(|(k, v)| Some((at(k)?, v))).collect::<HashMap<Id, Vec<Rule>>>();
    new.grids = old.grids.into_iter().filter_map(|(k, v)| Some((at(k)?, v))).collect::<HashMap<Id, Laid>>();
    new.trimmed = old.trimmed.into_iter().filter_map(|(k, v)| Some((at(k)?, at(v)?))).collect();
    if !new.ports.is_empty() {
        new.columns = old.columns;
    }
    Origins(origins)
}

impl Takeover<'_> {
    /// Compares two boxes with everything inside. When they differ, equal children are taken over at once.
    fn pair(&mut self, from: Id, to: Id) -> bool {
        let (a, b) = (std::mem::take(&mut self.old.boxes[from].children), std::mem::take(&mut self.new.boxes[to].children));
        let pairs = self.match_up(&a, &b);
        let equal: Vec<(Id, Id)> = pairs.iter().copied().filter(|&(x, y)| self.pair(x, y)).collect();
        let whole = equal.iter().map(|e| e.0).eq(a.iter().copied()) && equal.iter().map(|e| e.1).eq(b.iter().copied());
        let same = whole && alike(&self.old.boxes[from], &self.new.boxes[to]);
        if !same {
            equal.into_iter().for_each(|(x, y)| self.take_child(x, y));
        }
        self.old.boxes[from].children = a;
        self.new.boxes[to].children = b;
        same
    }

    /// Pairs children that may be the same: from both ends, and what is left between them by element.
    fn match_up(&self, a: &[Id], b: &[Id]) -> Vec<(Id, Id)> {
        // A box without an element is known by the first thing in it.
        fn name(t: &Tree, mut id: Id) -> (Option<rf_dom::NodeId>, bool, bool) {
            let anonymous = t.boxes[id].node.is_none();
            while let (None, Some(&c)) = (t.boxes[id].node, t.boxes[id].children.first()) {
                id = c;
            }
            (t.boxes[id].node, anonymous, matches!(t.boxes[id].kind, Kind::Text(_)))
        }
        let same = |(x, y): &(&Id, &Id)| name(&self.old, **x) == name(self.new, **y);
        let head = a.iter().zip(b).take_while(same).count();
        let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(same).count();
        let mut out: Vec<(Id, Id)> = a[..head].iter().copied().zip(b[..head].iter().copied()).collect();
        let (x, y) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
        if !x.is_empty() && !y.is_empty() {
            let mut known: HashMap<_, Id> = x.iter().map(|&i| (name(&self.old, i), i)).collect();
            out.extend(y.iter().filter_map(|&i| Some((known.remove(&name(self.new, i))?, i))));
        }
        out.extend(a[a.len() - tail..].iter().copied().zip(b[b.len() - tail..].iter().copied()));
        out
    }

    /// Takes over what lies in a box that is not the same.
    fn take_child(&mut self, from: Id, to: Id) {
        match self.new.boxes[to].kind {
            // How much white space of a text stays depends on what else is in its lines.
            Kind::Text(_) | Kind::Break => {}
            // Only the table knows what its rows look like.
            Kind::Inline | Kind::Row | Kind::RowGroup | Kind::Column { .. } => {
                for i in 0..self.new.boxes[to].children.len() {
                    self.take_child(self.old.boxes[from].children[i], self.new.boxes[to].children[i]);
                }
            }
            _ => {
                self.take(from, to, Within::default());
                let b = &mut self.new.boxes[to];
                if matches!(b.kind, Kind::Cell { .. }) {
                    // So do shared borders.
                    (b.merged, b.intrinsic) = (false, None);
                }
                b.detach();
            }
        }
    }

    /// Moves the layout of an equal subtree. Tells whether something in it may span columns.
    fn take(&mut self, from: Id, to: Id, within: Within) -> bool {
        self.to[from] = Some(to);
        let own = std::mem::take(&mut self.old.boxes[from].children);
        let b = &self.old.boxes[from];
        let shown = within.shown || b.clamped && !within.known;
        let inside = Within { columns: within.columns || b.is_columns(), known: within.known || b.key != 0, shown };
        let mut spans = b.style.rare.column_span_all;
        for (i, c) in own.into_iter().enumerate() {
            spans |= self.take(c, self.new.boxes[to].children[i], inside);
        }
        if within.columns {
            self.old.ports.remove(&from).map(|p| self.new.ports.insert(to, p));
            self.old.pieces.remove(&from).map(|p| self.new.pieces.insert(to, p));
        }
        let (a, b) = (&mut self.old.boxes[from], &mut self.new.boxes[to]);
        let mut lines = std::mem::take(&mut a.lines);
        for f in lines.iter_mut().flat_map(|l| &mut l.frags) {
            let (Frag::Text { owner, .. } | Frag::Box { owner, .. } | Frag::Atomic(owner)) = f;
            *owner = self.to[*owner].expect("a line holds only what is in its box");
        }
        self.origins[to] = a.placed.then_some((a.x, a.y));
        if let (Some(a), Some(b)) = (&a.marker, &mut b.marker) {
            b.shift = a.shift;
        }
        // The old box ends up with the new look and the new one with the old layout.
        let done = std::mem::replace(a, Box::new(None, b.style.clone(), Kind::Break, Vec::new()));
        *b = Box {
            node: b.node,
            style: b.style.clone(),
            children: std::mem::take(&mut b.children),
            marker: b.marker.take(),
            widget: b.widget,
            lines,
            // The width of a box that spans columns goes to the container of the columns.
            intrinsic: done.intrinsic.filter(|_| !spans),
            clamped: done.clamped && !shown,
            key: if shown { 0 } else { done.key },
            ..done
        };
        spans
    }
}

impl Notes {
    /// The notes about boxes that have a new number.
    fn moved(self, to: &[Option<Id>]) -> Notes {
        fn keys<V>(map: impl IntoIterator<Item = (Id, V)>, to: &[Option<Id>]) -> impl Iterator<Item = (Id, V)> {
            map.into_iter().filter_map(|(k, v)| Some((to[k]?, v)))
        }
        Notes {
            anchors: keys(self.anchors, to).filter_map(|(k, a)| Some((k, a.moved(to)?))).collect(),
            leans: keys(self.leans, to).collect(),
            bases: keys(self.bases, to).collect(),
            areas: keys(self.areas, to).filter_map(|(k, (grid, a))| Some((k, (to[grid]?, a)))).collect(),
            still: keys(self.still, to).collect(),
            measured: keys(self.measured, to).collect(),
            sizes: self.sizes.into_iter().filter_map(|((k, r), v)| Some(((to[k]?, r), v))).collect(),
            lasts: self.lasts.into_iter().filter_map(|((k, r), v)| Some(((to[k]?, r), v))).collect(),
        }
    }
}
