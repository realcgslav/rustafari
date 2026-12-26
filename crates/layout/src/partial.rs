//! Styles changed in place, for animations that don't touch the layout.

use crate::tree::{Box, Id, Kind, Tree};
use rf_css::{Style, motion};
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

    /// Rodzic każdego pudełka. Korzeń i pudełka odcięte od drzewa wskazują na siebie.
    pub fn parents(&self) -> Vec<Id> {
        let mut out: Vec<Id> = (0..self.boxes.len()).collect();
        for (i, b) in self.boxes.iter().enumerate() {
            b.children.iter().for_each(|&c| out[c] = i);
        }
        out
    }

    pub(crate) fn descendants(&self, id: Id) -> Vec<Id> {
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
    let olds: FastMap<*const Style, usize> = changes.iter().enumerate().map(|(i, c)| (Rc::as_ptr(&c.old), i)).collect();
    let nodes: FastMap<NodeId, usize> = changes.iter().enumerate().filter(|(_, c)| c.place.1.is_none()).map(|(i, c)| (c.place.0, i)).collect();
    // Text shares the style of its parent, and a child of a flex box has a corrected copy of its own.
    let mut found: Vec<Vec<Id>> = vec![Vec::new(); changes.len()];
    for (i, b) in tree.boxes.iter().enumerate() {
        let own = b.node.filter(|_| !is_text(b)).and_then(|n| nodes.get(&n));
        if let Some(&c) = olds.get(&Rc::as_ptr(&b.style)).or(own) {
            found[c].push(i);
        }
    }
    known.extend(changes.iter().map(|c| c.place).zip(found));
}

/// Which descendants out of the flow refer to an element with this style: absolute and fixed ones.
fn holds(s: &Style) -> (bool, bool) {
    (s.anchors(), s.anchors_fixed())
}
