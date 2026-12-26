//! Layout of a change that can't get out of its element: a letter typed in a field, a menu that opens over the page.
//!
//! Other engines decide by the style where a change stops, and had to take cases back one by one: percentage heights that turn
//! into `auto`, widths that a shrinking ancestor reads from the content, baselines. So only boxes whose room doesn't depend on their
//! content count here ([`Tree::seam`]), and what the surroundings read from them is compared after the layout. When it differs,
//! the page is laid out as after any other change.

use crate::{
    block, reuse, tint,
    tree::{Changes, Id, Kind, Tree, Widget, rebuild},
};
use rf_css::{
    Style,
    selector::Pseudo,
    style::{Display, Float, Position, Size, TextTrim},
};
use rf_dom::{FastMap, NodeId};
use std::{
    collections::HashSet,
    rc::Rc,
};

/// The changes inside one box.
struct Part {
    id: Id,
    node: NodeId,
    changes: Changes,
}

impl Tree {
    /// Whether nothing around the box can tell what is in it, apart from baselines: it is out of the flow, or a text field,
    /// or has a fixed size.
    pub fn seam(&self, id: Id) -> bool {
        let b = &self.boxes[id];
        if b.node.is_none() || !matches!(b.kind, Kind::Block | Kind::Lines | Kind::Flex | Kind::Grid) || b.opened || b.captioned || b.clamped {
            return false;
        }
        // The page takes its background and scrolling from these two, wherever they stand.
        let whole = || id == self.root || self.trunk() == Some(id);
        if self.is_out_of_flow(id) {
            return !whole();
        }
        let s = &b.style;
        let firm = |z: &Size| matches!(z, Size::Len(l) if !l.has_percent());
        let still = [&s.padding_top, &s.padding_right, &s.padding_bottom, &s.padding_left].iter().all(|l| !l.has_percent());
        let limits = [&s.min_width, &s.max_width, &s.min_height, &s.max_height].iter().all(|z| **z == Size::Auto || firm(z));
        let own = b.kind == Kind::Flex || b.kind == Kind::Grid || s.scrolls() || s.float != Float::None || matches!(s.display, Display::FlowRoot | Display::InlineBlock);
        still && match b.widget {
            // Rows don't care whether somebody else has set the height of their box.
            Widget::Field { .. } | Widget::Area { .. } => b.kind == Kind::Lines && b.children.iter().all(|&c| matches!(self.boxes[c].kind, Kind::Text(_))),
            Widget::None => own && !b.item && firm(&s.width) && firm(&s.height) && limits && !s.multicol() && !whole(),
            _ => false,
        }
    }

    /// The boxes from the root down to those of `node`, whose ancestors are `above`, or `None` when they don't lie one inside another.
    fn path(&self, boxes: &FastMap<NodeId, Id>, node: NodeId, above: impl Iterator<Item = NodeId>) -> Option<Vec<Id>> {
        let mut stops: Vec<Id> = std::iter::once(node).chain(above).filter_map(|n| boxes.get(&n).copied()).collect();
        let mut out = vec![stops.pop().filter(|&i| i == self.root)?];
        while let Some(to) = stops.pop() {
            // Between them there can only be boxes without elements.
            let mut trail = vec![(*out.last()?, 0)];
            loop {
                let (at, i) = trail.last_mut()?;
                let Some(&c) = self.boxes[*at].children.get(*i) else {
                    trail.pop();
                    continue;
                };
                *i += 1;
                if c == to {
                    out.extend(trail[1..].iter().map(|t| t.0));
                    out.push(to);
                    break;
                }
                if self.boxes[c].node.is_none() && !self.boxes[c].children.is_empty() {
                    trail.push((c, 0));
                }
            }
        }
        Some(out)
    }
}

/// What the surroundings of a box in the flow read from it, besides its size.
struct Outcome {
    baselines: [Option<f32>; 2],
    /// The height of the text in a field, which an automatic height comes from.
    text: Option<f32>,
}

impl Outcome {
    fn same(&self, o: &Outcome) -> bool {
        // Places on the page are rounded a little differently than places in a box.
        let near = |a: Option<f32>, b: Option<f32>| a.is_some() == b.is_some() && a.zip(b).is_none_or(|(a, b)| (a - b).abs() < 0.02);
        near(self.text, o.text) && self.baselines.iter().zip(o.baselines).all(|(&a, b)| near(a, b))
    }
}

/// Everything that decides whether two styles of a box out of the flow mean the same to its parent.
fn same_outside(old: &Style, new: &Style) -> bool {
    let fitted = Style {
        top: old.top.clone(), right: old.right.clone(), bottom: old.bottom.clone(), left: old.left.clone(),
        width: old.width.clone(), height: old.height.clone(), min_width: old.min_width.clone(), min_height: old.min_height.clone(),
        max_width: old.max_width.clone(), max_height: old.max_height.clone(),
        ..new.clone()
    };
    fitted.same_layout(old) && (old.anchors(), old.anchors_fixed()) == (new.anchors(), new.anchors_fixed())
}

/// Lays out only the boxes that the changes can't get out of. `false`: some change needs the whole page. The tree is then still
/// a finished layout of the old document, or partly of the new one, and can be joined with a new tree.
pub(crate) fn patch(tree: &mut Tree, ask: &mut crate::Ask, changes: &Changes) -> bool {
    let far = tree.annotated || tree.vertical || !tree.leads.is_empty() || !tree.given.is_empty() || !tree.followers.is_empty() || !tree.unseen.is_empty() || !tree.trimmed.is_empty();
    if far || tree.crowded() || changes.nodes.len() + changes.deep.len() > 200 {
        return false;
    }
    let Some((parts, rest)) = divide(tree, ask, changes) else { return false };
    let mut painted = Vec::new();
    if !rest.nodes.is_empty() || !rest.deep.is_empty() {
        if !rest.looks || !tint::tint(tree, ask.doc, ask.cascade, ask.state, &rest) {
            return false;
        }
        painted = tree.painted.take().unwrap_or_default();
    }
    let mut anew = Vec::new();
    for p in parts {
        match relay(tree, ask, &p) {
            None => {
                if !painted.is_empty() || !anew.is_empty() {
                    // Part of the changes is already in the tree, so equal to the new one it is still not what was painted.
                    tree.torn = tree.torn.or(Some(tree.root));
                }
                return false;
            }
            // Only colours can be changed in the finished commands.
            Some(Some(list)) if list.iter().all(|(id, old)| old.same_but_ink(&tree.boxes[*id].style)) => painted.extend(list),
            Some(Some(_)) => anew.push(p.id),
            Some(None) => anew.push(p.id),
        }
    }
    (tree.painted, tree.anew) = (Some(painted), anew);
    true
}

/// Finds the box for every change, and the changes that have none.
fn divide(tree: &Tree, ask: &mut crate::Ask, changes: &Changes) -> Option<(Vec<Part>, Changes)> {
    let doc = ask.doc;
    let mut open: FastMap<NodeId, Id> = FastMap::default();
    // For what has left the document, the place it left is among the changes. In the same order every time, or a fault would come and go.
    let mut paths: Vec<(NodeId, bool, Vec<NodeId>)> = changes.nodes.iter().map(|&n| (n, false)).chain(changes.deep.iter().map(|&n| (n, true))).filter(|c| doc.is_connected(c.0)).map(|(n, deep)| (n, deep, std::iter::once(n).chain(doc.flat_ancestors(n)).collect())).collect();
    paths.sort_unstable_by_key(|p| p.0.index());
    let wanted: HashSet<NodeId> = paths.iter().flat_map(|p| &p.2).copied().collect();
    for (i, b) in tree.boxes.iter().enumerate() {
        if let Some(n) = b.node.filter(|n| !matches!(b.kind, Kind::Text(_)) && wanted.contains(n)) {
            open.insert(n, i);
        }
    }
    let mut found: Vec<(Id, NodeId)> = Vec::new();
    let mut places: Vec<(NodeId, bool, Option<NodeId>)> = Vec::new();
    for (n, deep, path) in &paths {
        // An element that had no box and gets none doesn't matter, whatever is in it. Only controls read what has no boxes.
        let bare = path.iter().rposition(|n| doc.element_name(*n).is_some() && !open.contains_key(n));
        if let Some(i) = bare.filter(|&i| !tree.boxless.contains(&path[i]) && path.iter().all(|&n| doc.control(n).is_none())) {
            let style = ask.style(tree, &open, path[i])?;
            if style.display == Display::None {
                continue;
            }
        }
        let seam = path.iter().rev().find_map(|n| open.get(n).copied().filter(|&i| tree.boxes[i].alone && tree.seam(i)).map(|i| (i, *n)));
        if let Some(s) = seam
            && !found.contains(&s)
        {
            found.push(s);
        }
        places.push((*n, *deep, seam.map(|s| s.1)));
    }
    let mut parts: Vec<Part> = found.into_iter().map(|(id, node)| Part { id, node, changes: Changes { looks: changes.looks, ..Changes::default() } }).collect();
    let mut rest = Changes { looks: changes.looks, ..Changes::default() };
    for (n, deep, seam) in places {
        let to = match seam {
            Some(s) => &mut parts.iter_mut().find(|p| p.node == s)?.changes,
            None => &mut rest,
        };
        if deep { to.deep.insert(n) } else { to.nodes.insert(n) };
    }
    Some((parts, rest))
}

/// Lays out one box again in its old place. `Some(Some(…))`: only the look of these boxes has changed.
fn relay(tree: &mut Tree, ask: &mut crate::Ask, part: &Part) -> Option<Option<Vec<(Id, Rc<Style>)>>> {
    let (id, doc) = (part.id, ask.doc);
    let mut boxes: FastMap<NodeId, Id> = FastMap::default();
    let above: HashSet<NodeId> = doc.flat_ancestors(part.node).chain([part.node]).collect();
    for (i, b) in tree.boxes.iter().enumerate() {
        if let Some(n) = b.node.filter(|n| !matches!(b.kind, Kind::Text(_)) && above.contains(n)) {
            boxes.insert(n, i);
        }
    }
    let path = tree.path(&boxes, part.node, doc.flat_ancestors(part.node))?;
    let free = tree.is_out_of_flow(id);
    let outside = &path[..path.len() - 1];
    // Columns divide what is in them, and an element inside a line can be a containing block that is not a rectangle.
    let odd = |&i: &Id| {
        let b = &tree.boxes[i];
        b.is_columns() || b.kind == Kind::Inline && b.style.position != Position::Static || matches!(b.kind, Kind::Turn(_) | Kind::Ruby) || !b.placed && b.kind != Kind::Inline
            // Such a block cuts the first and the last line even when they are deep in it.
            || !free && b.style.rare.text_trim != TextTrim::None
    };
    // The first letter of a block around may be in here.
    let lettered = !free && tree.boxes[id].widget == Widget::None && ask.cascade.knows(Pseudo::FirstLetter);
    if lettered || outside.iter().any(odd) || free && !tree.notes.still.contains_key(&id) {
        return None;
    }
    let start = tree.boxes.len();
    let parent = ask.parent_style(tree, &boxes, part.node);
    let new = rebuild(tree, ask, &part.changes, part.node, parent.as_ref(), id);
    let mut l = block::Layout::new(std::mem::take(tree), doc, ask.fonts, ask.outline, ask.cascade.viewport);
    l.scrolled = ask.scrolled;
    l.keep_line_heights(start);
    let fits = new.filter(|&n| {
        let (a, b) = (&l.tree.boxes[id], &l.tree.boxes[n]);
        let quiet = !l.tree.annotated && !l.tree.vertical && l.tree.leads.is_empty();
        // It was built as if outside of any quotation, and only quotation marks that were there before tell whether it is.
        let whole = b.alone && (a.quoted || !b.quoted) && (b.item, b.opened, b.captioned) == (a.item, a.opened, a.captioned) && l.tree.counts.get(&n) == l.tree.counts.get(&id);
        let same = Rc::ptr_eq(&a.style, &b.style) || if free { same_outside(&a.style, &b.style) } else { a.style.same_layout(&b.style) };
        let special = l.tree.boxes[start..].iter().any(|b| b.is_columns() || b.style.rare.column_span_all || b.style.attached());
        quiet && whole && same && b.kind == a.kind && !special && l.tree.seam(n) && !l.waits(n) && !l.waits(id)
    });
    let Some(new) = fits else {
        *tree = l.tree;
        tree.boxes.truncate(start);
        tree.counts.retain(|&i, _| i < start);
        (tree.annotated, tree.vertical) = (false, false);
        tree.leads.clear();
        return None;
    };
    let root = std::mem::replace(&mut l.tree.root, new);
    let outcome = |l: &block::Layout, top: Option<f32>| {
        let b = &l.tree.boxes[id];
        let field = matches!(b.widget, Widget::Field { .. });
        let text = field.then(|| b.lines.iter().map(|l| l.h).sum());
        Outcome { baselines: [b.baseline, l.last_line_from(id, false, top)], text }
    };
    let b = &l.tree.boxes[id];
    let (x, y, w, h, margin) = (b.x, b.y, b.w, b.h, b.margin);
    let before = outcome(&l, Some(y));
    let (origins, painted) = reuse::join(&mut l.tree, id, start, Some(&part.changes));
    l.origins = origins;
    if painted.is_some() {
        l.tree.root = root;
        *tree = l.tree;
        return Some(painted);
    }
    l.tree.root = root;
    // The new box takes the number of the old one, so nothing around it has to change.
    l.tree.renumber(new, id);
    l.origins.forget(id);
    l.merge_borders(0);
    let last = *outside.last()?;
    let place = l.surroundings(&path);
    let holder = outside.iter().rev().copied().find(|&i| l.tree.boxes[i].kind != Kind::Inline).unwrap_or(last);
    let corner = (l.tree.boxes[holder].x, l.tree.boxes[holder].y);
    if free {
        let still = l.tree.notes.still[&id];
        (l.tree.boxes[id].x, l.tree.boxes[id].y) = still;
        l.finish_all(id, corner, place.0, place.1);
    } else {
        l.layout(id, w, None, w, Some(h), None);
        let b = &mut l.tree.boxes[id];
        // It was laid out for a room that its parent knows better.
        (b.key, b.x, b.y, b.margin) = (0, x, y, margin);
        let after = outcome(&l, None);
        l.finish_placed(id, place.0);
        l.finish_waiting();
        if !after.same(&before) {
            l.tree.torn = Some(id);
        }
    }
    l.settle_left();
    let inside = l.tree.boxes[id].free || free;
    outside.iter().for_each(|&i| l.tree.boxes[i].free |= inside);
    *tree = l.tree;
    tree.torn.is_none().then_some(None)
}

impl block::Layout<'_> {
    /// Forgets the layout of old boxes that this pass was going to need and in the end didn't.
    pub(crate) fn settle_left(&mut self) {
        for (id, place) in std::mem::take(&mut self.origins).left() {
            let b = &mut self.tree.boxes[id];
            if (b.x, b.y) != place {
                (b.key, b.placed) = (0, false);
            }
        }
    }

    /// What the last pass knows when it comes from the root to the last box of `path`: the containing block, and whether the parent
    /// is positioned. The rest is set in the layout.
    fn surroundings(&mut self, path: &[Id]) -> ((f32, f32, f32, f32), bool) {
        let window = (0.0, 0.0, self.viewport.0, self.viewport.1);
        (self.around, self.fixed, self.from_end) = ((self.viewport.0, Some(self.viewport.1), false), None, self.tree.boxes[self.tree.root].style.rtl);
        let (mut cb, mut positioned) = (window, false);
        for (i, &id) in path[..path.len() - 1].iter().enumerate() {
            let b = &self.tree.boxes[id];
            if b.kind == Kind::Inline {
                continue;
            }
            let s = &b.style;
            let own = (b.x + b.border.left, b.y + b.border.top, b.w - b.border.h(), b.h - b.border.v());
            if s.anchors() {
                (cb, self.from_end) = (own, s.rtl);
            }
            positioned = s.anchors() && b.kind != Kind::Lines;
            if s.anchors_fixed() {
                self.fixed = Some(own);
            }
            let c = if b.kind == Kind::Lines { id } else { path[i + 1] };
            self.around = self.relative_base(id, c, self.around);
        }
        (cb, positioned)
    }
}

impl crate::Ask<'_> {
    /// The style of an element that is about to be laid out again.
    fn style(&mut self, tree: &Tree, boxes: &FastMap<NodeId, Id>, n: NodeId) -> Option<Rc<Style>> {
        let parent = self.parent_style(tree, boxes, n);
        Some(self.cascade.style(self.doc, n, parent.as_ref(), self.state))
    }

    fn parent_style(&mut self, tree: &Tree, boxes: &FastMap<NodeId, Id>, n: NodeId) -> Option<Rc<Style>> {
        let mut path: Vec<NodeId> = self.doc.flat_ancestors(n).filter(|&p| self.doc.element_name(p).is_some()).collect();
        path.reverse();
        let mut parent = None;
        for p in path {
            if let (Some(m), Some(&id)) = (&self.cascade.motion, boxes.get(&p)) {
                // Transitions begin from the style on the screen.
                m.borrow_mut().remember(p, &tree.boxes[id].style, false);
            }
            parent = Some(self.cascade.style(self.doc, p, parent.as_ref(), self.state));
        }
        parent
    }
}
