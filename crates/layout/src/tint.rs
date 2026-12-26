//! New colours in a tree that can't be joined with a new one: with vertical text, which the layout rebuilds, or with styles
//! of a first line. A colour under the mouse must not lay such a page out again.

use crate::tree::{Changes, Id, Kind, Tree, with_display};
use rf_css::{
    Cascade, State, Style,
    cascade::blockify,
    selector::Pseudo,
    style::{Content, Display, Image, ListStyle},
};
use rf_dom::{Document, NodeData, NodeId};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

/// Boxes with their new styles.
type Fresh = Vec<(Id, Rc<Style>)>;

/// The boxes of every element: the first one, and for each box the next one. Two arrays, because a page has tens of thousands
/// of them and a change asks about a few.
struct Index {
    first: Vec<u32>,
    next: Vec<u32>,
}

impl Index {
    const NONE: u32 = u32::MAX;

    /// `boxes` from the last to the first.
    fn new(count: usize, boxes: impl Iterator<Item = (NodeId, Id)>) -> Index {
        let mut x = Index { first: Vec::new(), next: vec![Self::NONE; count] };
        for (n, id) in boxes {
            if n.index() >= x.first.len() {
                x.first.resize(n.index() + 1, Self::NONE);
            }
            x.next[id] = std::mem::replace(&mut x.first[n.index()], id as u32);
        }
        x
    }

    fn of(&self, n: NodeId) -> Vec<Id> {
        let some = |i: u32| (i != Self::NONE).then_some(i as Id);
        std::iter::successors(self.first.get(n.index()).copied().and_then(some), |&i| some(self.next[i])).collect()
    }
}

struct Tint<'a> {
    tree: &'a Tree,
    doc: &'a Document,
    cascade: &'a mut Cascade,
    state: &'a State,
    changes: &'a Changes,
    /// The boxes of elements and texts.
    boxes: Index,
    /// The boxes of generated content under its element.
    dressed: Index,
    done: HashSet<NodeId>,
    fresh: Fresh,
}

/// Puts new colours in the boxes of the changed elements and lists them in [`Tree::painted`].
/// `false`: something else has changed too, or it is hard to tell, and the tree is as it was.
pub(crate) fn tint(tree: &mut Tree, doc: &Document, cascade: &mut Cascade, state: &State, changes: &Changes) -> bool {
    let Some((fresh, asked, parents)) = find(tree, doc, cascade, state, changes) else { return false };
    // Styles of a first line follow their elements, unless the line has a colour of its own, which some of them inherit.
    let mut leads: Vec<(Id, usize, Rc<Style>)> = Vec::new();
    let new: HashMap<Id, &Rc<Style>> = fresh.iter().map(|f| (f.0, &f.1)).collect();
    for (&holder, list) in &tree.leads {
        let passed = |s: &Style| (s.color, s.rare.underline_offset.clone());
        let plain = passed(&list[0].1) == passed(&tree.boxes[list[0].0].style);
        // An element can stop inheriting from the line while its own style stays the same.
        if !plain && list.iter().any(|l| tree.boxes[l.0].node.is_some_and(|n| asked.contains(&n))) {
            return false;
        }
        for (at, (id, lead)) in list.iter().enumerate() {
            let Some(new) = new.get(id) else { continue };
            // The block passes the colours of its first line on, and only a new tree knows how.
            if at == 0 || !lead.same_ink(&tree.boxes[*id].style) {
                return false;
            }
            leads.push((holder, at, Rc::new(lead.inked(new))));
        }
    }
    for (holder, at, style) in leads {
        tree.leads.get_mut(&holder).unwrap()[at].1 = style;
    }
    let replace = |(id, style): (Id, Rc<Style>)| {
        std::iter::successors(Some(id), |&i| Some(parents[i]).filter(|&p| p != i)).for_each(|i| tree.unsettle(i));
        let b = &mut tree.boxes[id];
        b.marker.iter_mut().filter(|m| Rc::ptr_eq(&m.style, &b.style)).for_each(|m| m.style = style.clone());
        (id, std::mem::replace(&mut b.style, style))
    };
    let painted = fresh.into_iter().map(replace).collect();
    tree.painted = Some(painted);
    true
}

/// The new styles of boxes, all elements that were looked at, and the box around each box.
fn find(tree: &Tree, doc: &Document, cascade: &mut Cascade, state: &State, changes: &Changes) -> Option<(Fresh, HashSet<NodeId>, Vec<Id>)> {
    let parents = tree.parents();
    let all = || tree.boxes.iter().enumerate().rev();
    let boxes = Index::new(tree.boxes.len(), all().filter_map(|(i, b)| Some((b.node?, i))));
    let dressed = all().filter(|(_, b)| b.node.is_none() && b.style.content.is_some()).filter_map(|(i, _)| {
        let mut above = std::iter::successors(Some(i), |&i| Some(parents[i]).filter(|&p| p != i));
        Some((above.find_map(|i| tree.boxes[i].node)?, i))
    });
    let dressed = Index::new(tree.boxes.len(), dressed);
    let mut t = Tint { tree, doc, cascade, state, changes, boxes, dressed, done: HashSet::new(), fresh: Vec::new() };
    // An outer element first, because the ones inside may inherit from it.
    let mut all: Vec<(usize, NodeId)> = changes.nodes.iter().chain(&changes.deep).map(|&n| (doc.flat_ancestors(n).count(), n)).collect();
    all.sort_by_key(|a| a.0);
    for (_, n) in all {
        let mut path: Vec<NodeId> = doc.flat_ancestors(n).filter(|&p| doc.element_name(p).is_some()).collect();
        path.reverse();
        let mut parent = None;
        for p in path {
            parent = Some(t.cascade.style(doc, p, parent.as_ref(), state));
        }
        t.element(n, parent.as_ref(), changes.deep.contains(&n))?;
    }
    Some((t.fresh, t.done, parents))
}

impl Tint<'_> {
    fn element(&mut self, n: NodeId, parent: Option<&Rc<Style>>, deep: bool) -> Option<()> {
        let (tree, doc) = (self.tree, self.doc);
        if !self.done.insert(n) {
            return Some(());
        }
        let ids = self.boxes.of(n);
        if let (Some(m), Some(&id)) = (&self.cascade.motion, ids.first()) {
            // Transitions begin from the style on the screen.
            m.borrow_mut().remember(n, &tree.boxes[id].style, false);
        }
        let new = self.cascade.style(doc, n, parent, self.state);
        if ids.is_empty() {
            return ((new.display == Display::None || doc.is_folded(n)) && !tree.boxless.contains(&n)).then_some(());
        }
        // Attributes of controls, pictures and the like decide about more than the style.
        let own = self.changes.nodes.contains(&n) || self.changes.deep.contains(&n);
        let special = doc.control(n).is_some() || doc.is_html(n, "details") || own && ids.iter().any(|&i| tree.boxes[i].kind == Kind::Replaced);
        if special || [Pseudo::Marker, Pseudo::FirstLetter, Pseudo::FirstLine].into_iter().any(|p| self.cascade.pseudo(doc, n, p, &new, self.state).is_some()) {
            return None;
        }
        // A lost first letter leaves no trace in the new style.
        if own && self.cascade.knows(Pseudo::FirstLetter) {
            return None;
        }
        self.generated(n, &new)?;
        let mut passes = true;
        let before = self.fresh.len();
        for &i in &ids {
            passes &= self.change(i, self.boxed(i, &new)?)?;
        }
        // A marker outside the text can share the style of its item. Any other is made anew.
        let follows = |i: &Id| match &tree.boxes[*i].marker {
            Some(m) => Rc::ptr_eq(&m.style, &tree.boxes[*i].style),
            None => new.list_style_type == ListStyle::None && new.rare.list_image == Image::None,
        };
        if new.display == Display::ListItem && self.fresh.len() > before && !ids.iter().all(follows) {
            return None;
        }
        // A text has the style of its element.
        for c in doc.flat_children(n).filter(|&c| matches!(doc.data(c), NodeData::Text(_))) {
            for i in self.boxes.of(c) {
                self.change(i, new.clone())?;
            }
        }
        if passes && !deep || ids.iter().any(|&i| tree.boxes[i].kind == Kind::Replaced) {
            return Some(());
        }
        if new.display == Display::ListItem {
            return None;
        }
        for c in doc.flat_children(n).filter(|&c| matches!(doc.data(c), NodeData::Element { .. })) {
            self.element(c, Some(&new), deep)?;
        }
        // Boxes that the layout has put between the element and its content.
        let mut between: Vec<Id> = ids.iter().flat_map(|&i| &tree.boxes[i].children).copied().collect();
        while let Some(i) = between.pop() {
            let b = &tree.boxes[i];
            if b.node.is_none() && b.style.content.is_none() {
                self.change(i, Rc::new(Style { color: new.color, ..(*b.style).clone() }))?;
                between.extend(&b.children);
            }
        }
        Some(())
    }

    /// `::before` and `::after`. Their boxes don't tell which of the two they come from, so when there are both, neither may change.
    fn generated(&mut self, n: NodeId, own: &Rc<Style>) -> Option<()> {
        let ids = self.dressed.of(n);
        let mut new = Vec::new();
        for which in [Pseudo::Before, Pseudo::After] {
            let style = self.cascade.pseudo(self.doc, n, which, own, self.state);
            new.extend(style.filter(|s| s.display != Display::None && s.content.as_deref().is_some_and(|c| *c != [Content::None])));
        }
        let fits = |s: &Rc<Style>, i: Id| self.boxed(i, s).is_some_and(|s| *s == *self.tree.boxes[i].style);
        // The text of an attribute isn't in the style.
        if new.iter().any(|s| s.content.iter().flat_map(|c| c.iter()).any(|c| matches!(c, Content::Attr(_)))) {
            return None;
        }
        // What a child without a box generates lies here too, and could pass for that of the element.
        if (!ids.is_empty() || !new.is_empty()) && self.doc.flat_children(n).any(|c| self.tree.boxless.contains(&c)) {
            return None;
        }
        match &new[..] {
            [one] if !ids.is_empty() => ids.into_iter().try_for_each(|i| self.change(i, self.boxed(i, one)?).map(|_| ())),
            all => (all.iter().all(|s| ids.iter().any(|&i| fits(s, i))) && ids.iter().all(|&i| all.iter().any(|s| fits(s, i)))).then_some(()),
        }
    }

    /// The style as the box would have it: the builder makes blocks of flex and grid items. `None`: the box would be of another kind,
    /// or there would be none.
    fn boxed(&self, id: Id, new: &Rc<Style>) -> Option<Rc<Style>> {
        let b = &self.tree.boxes[id];
        let display = if b.item { blockify(new.display) } else { new.display };
        (display == b.style.display && new.display != Display::None).then(|| with_display(new, display))
    }

    /// Notes down the new style of a box. Returns whether what is inside inherits the same as before.
    fn change(&mut self, id: Id, new: Rc<Style>) -> Option<bool> {
        let old = &self.tree.boxes[id].style;
        if Rc::ptr_eq(old, &new) || *old == new {
            return Some(true);
        }
        // Shared borders of tables are painted by the table, and the layout gives lines between columns their colour.
        if !old.same_but_ink(&new) || new.border_collapse || self.tree.rules.contains_key(&id) {
            return None;
        }
        let same = old.passes_same(&new);
        self.fresh.push((id, new));
        Some(same)
    }
}
