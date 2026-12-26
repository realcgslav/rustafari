//! Layout of a changed page: the new tree keeps the old boxes that come out the same.
//!
//! The boxes of changed elements and of everything around them are built anew behind the old ones, so nothing has to say
//! what became of the others. A new subtree equal to an old one gives way to it, with its finished layout. The layout
//! then asks every box whether it is to be laid out for the same room as before (`Box::key`), and if so, leaves its
//! content alone. The last pass moves such content to its new place.

use crate::{
    inline::Frag,
    tree::{Box, Changes, Id, Kind, Notes, Tree, Widget},
};
use rf_css::{
    Style,
    style::{Position, Size},
};
use std::{
    collections::{HashMap, HashSet},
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

/// Whether the layout of a box depends on something that no key tells.
pub(crate) fn elusive(s: &Style) -> bool {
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
        && (Rc::ptr_eq(s, t) || s.same_layout(t) && holds(s) == holds(t) && shared())
}

/// What a box that stays is inside of.
#[derive(Clone, Copy, Default)]
struct Within {
    /// Columns that divide it.
    columns: bool,
    /// A finished layout, which decided what `line-clamp` and the like hide.
    known: bool,
    /// It was hidden by something that is laid out again.
    shown: bool,
}

struct Join<'a> {
    tree: &'a mut Tree,
    /// Elements whose content may have changed in a way that their boxes don't show. `None`: any of them.
    changes: Option<&'a Changes>,
    /// Boxes that got a new look, with their previous styles.
    painted: Vec<(Id, Rc<Style>)>,
}

/// Joins the new boxes, which begin at `start`, with the old tree. The new tree gets the old boxes wherever
/// they are equal, together with their finished layout. The rest of the old ones is thrown away.
/// Returns the boxes that only got a new look, if the whole tree is like that.
pub(crate) fn join(tree: &mut Tree, was: Id, start: Id, changes: Option<&Changes>) -> (Origins, Option<Vec<(Id, Rc<Style>)>>) {
    let origins: Vec<_> = tree.boxes[..start].iter().map(|b| b.placed.then_some((b.x, b.y))).collect();
    let new = tree.root;
    let mut j = Join { tree, changes, painted: Vec::new() };
    let same = j.pair(was, new);
    if same {
        j.adopt(was, new);
        j.tree.root = was;
    }
    let painted = j.painted;
    tree.torn = None;
    // Old boxes right under new ones, and the new ones in use.
    let mut kept = Vec::new();
    let mut fresh = vec![false; tree.boxes.len() - start];
    let mut stack = vec![tree.root];
    while let Some(i) = stack.pop() {
        if i < start {
            kept.push(i);
        } else {
            fresh[i - start] = true;
            stack.extend(&tree.boxes[i].children);
        }
    }
    let mut dead: Vec<Id> = (0..fresh.len()).filter(|&i| !fresh[i]).map(|i| start + i).collect();
    dead.iter().for_each(|&i| tree.boxes[i].children.clear());
    let stays: HashSet<Id> = kept.iter().copied().collect();
    stack.push(was);
    while let Some(i) = stack.pop() {
        if !stays.contains(&i) {
            dead.push(i);
            stack.append(&mut tree.boxes[i].children);
        }
    }
    tree.bury(&dead, start);
    if same {
        return (Origins(origins), Some(painted));
    }
    let special = !tree.ports.is_empty() || tree.boxes[..start].iter().any(|b| b.clamped);
    for &i in &kept {
        if special {
            tree.loosen(i, Within::default());
        }
        let b = &mut tree.boxes[i];
        if matches!(b.kind, Kind::Cell { .. }) {
            // Only the table knows what its shared borders look like.
            (b.merged, b.intrinsic) = (false, None);
        }
        b.detach();
    }
    if tree.odd.elusive {
        let parents = tree.parents();
        for i in 0..start {
            if elusive(&tree.boxes[i].style) {
                let up = |&i: &Id| Some(parents[i]).filter(|&p| p != i);
                std::iter::successors(Some(i), up).for_each(|i| tree.boxes[i].key = 0);
            }
        }
    }
    (Origins(origins), None)
}

/// Numbers the boxes anew when too many have been thrown away.
pub(crate) fn tidy(tree: &mut Tree, origins: Origins) -> Origins {
    if !tree.crowded() {
        return origins;
    }
    Origins(tree.compact().into_iter().map(|i| origins.get(i)).collect())
}

impl Join<'_> {
    /// Compares two boxes with everything inside. When they differ, the new one gets the children that are equal.
    fn pair(&mut self, from: Id, to: Id) -> bool {
        if from == to {
            return true;
        }
        let (a, mut b) = (std::mem::take(&mut self.tree.boxes[from].children), std::mem::take(&mut self.tree.boxes[to].children));
        let pairs = self.match_up(&a, &b);
        let equal: Vec<(usize, usize)> = pairs.into_iter().filter(|&(x, y)| self.pair(a[x], b[y])).collect();
        let whole = equal.iter().map(|e| e.0).eq(0..a.len()) && equal.iter().map(|e| e.1).eq(0..b.len());
        let (x, y) = (&self.tree.boxes[from], &self.tree.boxes[to]);
        // The width of a list comes from all its options.
        let list = x.widget == Widget::Select && x.node.is_some_and(|n| self.changes.is_none_or(|c| c.nodes.contains(&n) || c.deep.contains(&n)));
        let same = whole && !list && self.tree.torn != Some(from) && alike(x, y);
        if !same {
            equal.into_iter().for_each(|(x, y)| b[y] = self.keep(a[x], b[y]));
        }
        self.tree.boxes[from].children = a;
        self.tree.boxes[to].children = b;
        same
    }

    /// Pairs the places of children that may be the same: from both ends, and what is left between them by element.
    fn match_up(&self, a: &[Id], b: &[Id]) -> Vec<(usize, usize)> {
        // A box without an element is known by the first thing in it.
        let name = |mut id: Id| {
            let anonymous = self.tree.boxes[id].node.is_none();
            while let (None, Some(&c)) = (self.tree.boxes[id].node, self.tree.boxes[id].children.first()) {
                id = c;
            }
            (self.tree.boxes[id].node, anonymous, matches!(self.tree.boxes[id].kind, Kind::Text(_)))
        };
        let same = |(x, y): &(&Id, &Id)| x == y || name(**x) == name(**y);
        let head = a.iter().zip(b).take_while(same).count();
        let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(same).count();
        let (x, y) = (head..a.len() - tail, head..b.len() - tail);
        let mut out: Vec<(usize, usize)> = (0..head).map(|i| (i, i)).collect();
        if !x.is_empty() && !y.is_empty() {
            let mut known: HashMap<_, usize> = x.clone().map(|i| (name(a[i]), i)).collect();
            out.extend(y.clone().filter_map(|i| Some((known.remove(&name(b[i]))?, i))));
        }
        out.extend((x.end..a.len()).zip(y.end..b.len()));
        out
    }

    /// Picks the box to use of two equal ones inside of something that is not equal.
    fn keep(&mut self, from: Id, to: Id) -> Id {
        match self.tree.boxes[to].kind {
            _ if from == to => to,
            // How much white space of a text stays depends on what else is in its lines.
            Kind::Text(_) | Kind::Break => to,
            // Only the table knows what its rows look like.
            Kind::Inline | Kind::Row | Kind::RowGroup | Kind::Column { .. } => {
                for i in 0..self.tree.boxes[to].children.len() {
                    self.tree.boxes[to].children[i] = self.keep(self.tree.boxes[from].children[i], self.tree.boxes[to].children[i]);
                }
                to
            }
            _ => {
                self.adopt(from, to);
                from
            }
        }
    }

    /// Gives an old box the look of an equal new one. Returns whether anything looks different.
    fn adopt(&mut self, from: Id, to: Id) -> bool {
        if from == to {
            return false;
        }
        let b = &mut self.tree.boxes[to];
        let (style, widget, mut marker, alone) = (b.style.clone(), b.widget, b.marker.take(), b.alone);
        let a = &mut self.tree.boxes[from];
        let mut changed = a.widget != widget || !Rc::ptr_eq(&a.style, &style) && a.style != style;
        if changed || a.kind == Kind::Replaced || a.marker.is_some() {
            self.painted.push((from, a.style.clone()));
        }
        if let (Some(old), Some(new)) = (&a.marker, &mut marker) {
            new.shift = old.shift;
        }
        (a.style, a.widget, a.marker, a.alone) = (style, widget, marker, alone);
        match self.tree.counts.remove(&to) {
            Some(c) => drop(self.tree.counts.insert(from, c)),
            None => drop(self.tree.counts.remove(&from)),
        }
        for i in 0..self.tree.boxes[from].children.len() {
            changed |= self.adopt(self.tree.boxes[from].children[i], self.tree.boxes[to].children[i]);
        }
        if changed {
            self.tree.unsettle(from);
        }
        changed
    }
}

impl Tree {
    /// Takes away from a box what the boxes around it gave it.
    fn loosen(&mut self, id: Id, within: Within) {
        let b = &self.boxes[id];
        let shown = within.shown || b.clamped && !within.known;
        let inside = Within { columns: within.columns || b.is_columns(), known: within.known || b.key != 0, shown };
        for i in 0..self.boxes[id].children.len() {
            self.loosen(self.boxes[id].children[i], inside);
        }
        if !within.columns {
            self.ports.remove(&id);
            self.pieces.remove(&id);
        }
        if shown {
            let b = &mut self.boxes[id];
            (b.clamped, b.key) = (false, 0);
        }
    }

    /// Throws boxes away. Their numbers stay taken, apart from those from `start` on, which no layout has seen.
    fn bury(&mut self, dead: &[Id], start: Id) {
        if dead.is_empty() {
            return;
        }
        let blank = Rc::new(Style::default());
        for &i in dead {
            self.boxes[i] = Box::new(None, blank.clone(), Kind::Break, Vec::new());
        }
        let gone: HashSet<Id> = dead.iter().copied().collect();
        macro_rules! drop_from {
            ($($map:expr),*) => { $(if !$map.is_empty() { $map.retain(|k, _| !gone.contains(k)); })* };
        }
        drop_from!(self.rules, self.grids, self.pieces, self.ports, self.counts);
        self.trimmed.retain(|k, by| !gone.contains(k) && !gone.contains(by));
        self.notes.areas.retain(|_, (grid, _)| !gone.contains(grid));
        self.notes.anchors.retain(|_, a| !gone.contains(&a.owner));
        self.wasted += dead.len();
        dead.iter().for_each(|&i| self.unsettle(i));
        while self.boxes.len() > start && gone.contains(&(self.boxes.len() - 1)) {
            self.boxes.pop();
            self.wasted -= 1;
        }
        self.settled.truncate(self.boxes.len());
        if self.boxes.capacity() > self.boxes.len() + self.boxes.len() / 4 + 64 {
            self.boxes.shrink_to(self.boxes.len() + self.boxes.len() / 8);
        }
    }

    /// Whether boxes left behind take up so much that it is time to number the others anew.
    pub(crate) fn crowded(&self) -> bool {
        self.wasted > 1000 + self.boxes.len() / 4
    }

    /// Gives the box `from` the number of `to`, which has been thrown away.
    pub(crate) fn renumber(&mut self, from: Id, to: Id) {
        self.boxes.swap(from, to);
        self.unsettle(to);
        if let Some(c) = self.counts.remove(&from) {
            self.counts.insert(to, c);
        }
        if from + 1 == self.boxes.len() {
            self.boxes.pop();
            self.wasted -= 1;
        }
    }

    /// Numbers the boxes anew, in the order of the page, without the ones thrown away. Returns their old numbers.
    fn compact(&mut self) -> Vec<Id> {
        let mut order = Vec::with_capacity(self.boxes.len() - self.wasted);
        let mut to = vec![None; self.boxes.len()];
        let mut stack = vec![self.root];
        while let Some(i) = stack.pop() {
            to[i] = Some(order.len());
            order.push(i);
            stack.extend(self.boxes[i].children.iter().rev());
        }
        let blank = Rc::new(Style::default());
        let at = |i: Id| to[i].expect("a box in use");
        let mut boxes = Vec::with_capacity(order.len());
        for &i in &order {
            let mut b = std::mem::replace(&mut self.boxes[i], Box::new(None, blank.clone(), Kind::Break, Vec::new()));
            b.children.iter_mut().for_each(|c| *c = at(*c));
            for f in b.lines.iter_mut().flat_map(|l| &mut l.frags) {
                let (Frag::Text { owner, .. } | Frag::Box { owner, .. } | Frag::Atomic(owner)) = f;
                // Lines of a box that is to be laid out again may hold boxes that are gone.
                *owner = to[*owner].unwrap_or(0);
            }
            boxes.push(b);
        }
        fn keys<V>(map: &mut HashMap<Id, V>, to: &[Option<Id>]) {
            *map = std::mem::take(map).into_iter().filter_map(|(k, v)| Some((to[k]?, v))).collect();
        }
        (self.boxes, self.root, self.wasted) = (boxes, 0, 0);
        self.settled.clear();
        keys(&mut self.rules, &to);
        keys(&mut self.grids, &to);
        keys(&mut self.pieces, &to);
        keys(&mut self.ports, &to);
        keys(&mut self.counts, &to);
        self.trimmed = self.trimmed.drain().filter_map(|(k, v)| Some((to[k]?, to[v]?))).collect();
        self.notes = std::mem::take(&mut self.notes).moved(&to);
        order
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
            shifts: keys(self.shifts, to).collect(),
            areas: keys(self.areas, to).filter_map(|(k, (grid, a))| Some((k, (to[grid]?, a)))).collect(),
            still: keys(self.still, to).collect(),
            measured: keys(self.measured, to).collect(),
            sizes: self.sizes.into_iter().filter_map(|((k, r), v)| Some(((to[k]?, r), v))).collect(),
            lasts: self.lasts.into_iter().filter_map(|((k, r), v)| Some(((to[k]?, r), v))).collect(),
        }
    }
}
