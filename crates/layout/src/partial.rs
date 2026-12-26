//! Styles changed in place, for animations that don't touch the layout.

use crate::{
    size::percent,
    tree::{Box, Id, Kind, Tree},
};
use rf_css::{
    Style, motion,
    style::{Display, Size},
};
use rf_dom::{FastMap, NodeId};
use std::rc::Rc;

fn is_text(b: &Box) -> bool {
    matches!(b.kind, Kind::Text(_))
}

impl Tree {
    /// The handle of a slider that the page has styled: slider, row, track, handle.
    pub fn slider_thumb(&self, id: Id) -> Option<Id> {
        let inside = |id: Id| self.boxes[id].children.first().copied();
        matches!(self.boxes[id].widget, crate::Widget::Range { .. }).then(|| inside(id).and_then(inside).and_then(inside)).flatten()
    }

    /// Pudełko elementu. Tekst w polu formularza ma ten sam węzeł, ale jest treścią, a nie pudełkiem elementu.
    /// The last one counts, because boxes worked out later than the rest go to the end. But the container of a split inline
    /// element may stay from the old tree while its parts are new.
    pub fn box_of(&self, n: NodeId) -> Option<Id> {
        let own = self.boxes.iter().enumerate().filter(|(_, b)| b.node == Some(n) && !is_text(b));
        own.max_by_key(|(i, b)| (b.opened, *i)).map(|(i, _)| i)
    }

    /// Whether the layout could look different if the file shown by this element had another width of its own, and the
    /// same proportions.
    pub fn minds_width(&self, n: NodeId) -> bool {
        let Some(id) = self.box_of(n) else { return false };
        let width = &self.boxes[id].style.width;
        if !percent(width) {
            return !matches!(width, Size::Len(_));
        }
        // A part of what is around: only a container that was asked how wide its content is has looked at the file.
        let parents = self.parents();
        let mut up = parents[id];
        while self.boxes[up].kind == Kind::Inline && parents[up] != up {
            up = parents[up];
        }
        matches!(self.boxes[up].style.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid) || self.boxes[up].intrinsic.is_some()
    }

    /// Rodzic każdego pudełka. Korzeń i pudełka odcięte od drzewa wskazują na siebie.
    pub fn parents(&self) -> Vec<Id> {
        let mut out: Vec<Id> = (0..self.boxes.len()).collect();
        for (i, b) in self.boxes.iter().enumerate() {
            b.children.iter().for_each(|&c| out[c] = i);
        }
        out
    }

    pub fn descendants(&self, id: Id) -> Vec<Id> {
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            out.extend(&self.boxes[out[i]].children);
            i += 1;
        }
        out
    }
}

/// The boxes of whatever moves. They stay the same for as long as the tree does.
pub type Moving = FastMap<motion::Place, Vec<Id>>;

/// Exchanges the styles that time alone has changed. Returns the elements for which that isn't enough, because the change
/// touches the layout or what children inherit, and the numbers of the other changes with their boxes.
pub fn swap(tree: &mut Tree, changes: &[motion::Change], known: &mut Moving) -> (Vec<NodeId>, Vec<(usize, Id)>) {
    if changes.iter().any(|c| !known.contains_key(&c.place)) {
        find(tree, changes, known);
    }
    let (mut left, mut done) = (Vec::new(), Vec::new());
    for (at, c) in changes.iter().enumerate() {
        let ids = &known[&c.place];
        let fits = |new: &Rc<Style>| {
            let held = || !ids.iter().any(|&i| tree.descendants(i).iter().any(|&d| tree.is_out_of_flow(d)));
            let light = c.old.same_layout(new) && (holds(&c.old) == holds(new) || held()) && !(new.border_collapse && c.old.color != new.color);
            // Only children see an inherited change, and text has the same style as the element.
            let leaf = || ids.iter().all(|&i| tree.boxes[i].children.iter().all(|c| ids.contains(c)));
            light && !tree.vertical && !ids.is_empty() && (c.old.passes_same(new) || leaf())
        };
        let Some(new) = c.new.as_ref().filter(|n| fits(n)) else {
            left.push(c.place.0);
            continue;
        };
        for &i in ids {
            let b = &mut tree.boxes[i];
            if !is_text(b) {
                done.push((at, i));
            }
            b.style = if b.style.display == new.display { new.clone() } else { Rc::new(Style { display: b.style.display, ..(**new).clone() }) };
        }
    }
    (left, done)
}

/// Walks the whole tree, so once for each thing that moves and not once a frame.
fn find(tree: &Tree, changes: &[motion::Change], known: &mut Moving) {
    let mut found: Vec<Vec<Id>> = vec![Vec::new(); changes.len()];
    let mut places: FastMap<NodeId, Vec<usize>> = FastMap::default();
    changes.iter().enumerate().for_each(|(i, c)| places.entry(c.place.0).or_default().push(i));
    let element = |b: &Box| b.node.filter(|_| !is_text(b));
    let mut rest = Vec::new();
    let olds: FastMap<*const Style, ()> = changes.iter().map(|c| (Rc::as_ptr(&c.old), ())).collect();
    for (i, b) in tree.boxes.iter().enumerate() {
        match element(b) {
            Some(n) => places.get(&n).into_iter().flatten().filter(|&&c| changes[c].place.1.is_none()).for_each(|&c| found[c].push(i)),
            None if olds.contains_key(&Rc::as_ptr(&b.style)) => rest.push(i),
            None => {}
        }
    }
    // Text shares the style of its element, and what is generated has one of its own. Elements that look alike may share a style
    // too, so the box around tells whose it is. Only an element without a box, as with `display: contents`, is known by the style alone.
    if !rest.is_empty() {
        let parents = tree.parents();
        let boxes: FastMap<NodeId, ()> = tree.boxes.iter().filter_map(element).filter(|n| places.contains_key(n)).map(|n| (n, ())).collect();
        for i in rest {
            let up = std::iter::successors(Some(i), |&i| Some(parents[i]).filter(|&p| p != i));
            let owner = up.into_iter().find_map(|i| element(&tree.boxes[i]));
            let same = |c: &usize| Rc::ptr_eq(&changes[*c].old, &tree.boxes[i].style);
            let own = owner.and_then(|n| places.get(&n)?.iter().copied().find(same));
            if let Some(c) = own.or_else(|| (0..changes.len()).find(|c| same(c) && !boxes.contains_key(&changes[*c].place.0))) {
                found[c].push(i);
            }
        }
        found.iter_mut().for_each(|f| f.sort_unstable());
    }
    known.extend(changes.iter().map(|c| c.place).zip(found));
}

/// Which descendants out of the flow refer to an element with this style: absolute and fixed ones.
fn holds(s: &Style) -> (bool, bool) {
    (s.anchors(), s.anchors_fixed())
}
