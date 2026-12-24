//! Zmiany bez układania całej strony: podmiana stylów w miejscu i przeliczanie najmniejszego wystarczającego poddrzewa.

use crate::{
    contour::OutlineOf,
    tree::{Box, Id, Kind, NaturalOf, Tree, collapses, subtree},
};
use rf_css::{
    Cascade, State, Style,
    cascade::blockify,
    motion,
    style::Display,
};
use rf_dom::{Document, FastMap, NodeId};
use rf_text::Fonts;
use std::{collections::HashMap, rc::Rc};

/// Wszystko, czego potrzeba do policzenia kawałka strony.
pub struct Update<'a> {
    pub doc: &'a Document,
    pub cascade: &'a mut Cascade,
    pub state: &'a State,
    pub fonts: &'a Fonts,
    pub natural: NaturalOf<'a>,
    pub outline: OutlineOf<'a>,
    /// Boxes that `restyle` changed in place, with their previous styles.
    pub painted: Vec<(Id, Rc<Style>)>,
}

/// Skutek nowych reguł dla elementu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    None,
    /// Style są już podmienione, wystarczy przemalować.
    Paint,
    /// Trzeba przeliczyć układ, najlepiej przez `relayout` podanego elementu.
    Layout(NodeId),
}

fn is_text(b: &Box) -> bool {
    matches!(b.kind, Kind::Text(_))
}

impl Tree {
    /// Pudełko elementu. Tekst w polu formularza ma ten sam węzeł, ale jest treścią, a nie pudełkiem elementu.
    /// Szukamy od końca, bo tam trafiają pudełka przeliczone później niż reszta.
    pub fn box_of(&self, n: NodeId) -> Option<Id> {
        self.boxes.iter().rposition(|b| b.node == Some(n) && !is_text(b))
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

    /// Dopasowuje świeże pudełko do kontenera, tak jak robi to budowa całego drzewa.
    fn fit(&mut self, id: Id, parent: &Kind) {
        let b = &mut self.boxes[id];
        if matches!(parent, Kind::Flex | Kind::Grid) {
            let display = blockify(b.style.display);
            if display != b.style.display {
                b.style = Rc::new(Style { display, ..(*b.style).clone() });
            }
            if b.kind == Kind::Inline {
                b.kind = Kind::Lines;
            }
            b.item = true;
        }
    }

    /// Czy oba poddrzewa dadzą ten sam układ.
    fn alike(&self, old: Id, new: Id) -> bool {
        let (a, b) = (&self.boxes[old], &self.boxes[new]);
        let kind = match (&a.kind, &b.kind) {
            // W starym pudełku białe znaki są już złączone, więc dla węzła tekstowego wystarczy ten sam węzeł.
            (Kind::Text(x), Kind::Text(y)) => a.node == b.node && (x == y || a.node.is_some() && collapses(a.style.white_space)),
            (x, y) => x == y,
        };
        let moves = holds(&a.style) != holds(&b.style) && self.descendants(old).iter().any(|&c| self.is_out_of_flow(c) || self.boxes[c].style.rare.column_span_all);
        // Kolory wspólnych krawędzi rozstrzyga układ całej tabeli.
        let table = matches!(b.kind, Kind::Table | Kind::RowGroup | Kind::Row | Kind::Cell { .. } | Kind::Column { .. }) && b.style.border_collapse;
        let borders = |s: &Style| {
            let styles = [s.border_top_style, s.border_right_style, s.border_bottom_style, s.border_left_style];
            (styles, [s.border_top_color, s.border_right_color, s.border_bottom_color, s.border_left_color].map(|c| c.resolve(s.color)))
        };
        kind && !moves
            && (!table || borders(&a.style) == borders(&b.style))
            && a.children.len() == b.children.len()
            && a.natural == b.natural
            && a.marker == b.marker
            && std::mem::discriminant(&a.widget) == std::mem::discriminant(&b.widget)
            && (Rc::ptr_eq(&a.style, &b.style) || a.style.same_layout(&b.style))
            && a.children.iter().zip(&b.children).all(|(&x, &y)| self.alike(x, y))
    }

    /// Przenosi wygląd z nowego poddrzewa do starego. Zwraca, czy coś się zmieniło.
    /// `painted` collects the boxes to look at, along with those whose content is not in the style.
    fn repaint(&mut self, old: Id, new: Id, painted: &mut Vec<(Id, Rc<Style>)>) -> bool {
        let (style, widget) = (self.boxes[new].style.clone(), self.boxes[new].widget);
        let b = &mut self.boxes[old];
        let mut changed = b.widget != widget || !Rc::ptr_eq(&b.style, &style) && b.style != style;
        if changed || b.kind == Kind::Replaced || b.marker.is_some() {
            painted.push((old, b.style.clone()));
        }
        if changed {
            (b.style, b.widget) = (style, widget);
        }
        for i in 0..self.boxes[old].children.len() {
            changed |= self.repaint(self.boxes[old].children[i], self.boxes[new].children[i], painted);
        }
        changed
    }
}

/// Podmienia style, które zmienił sam upływ czasu. Zwraca elementy, dla których to nie wystarczy, bo zmiana rusza układ
/// albo to, co dziedziczą dzieci, oraz numery pozostałych zmian razem z ich pudełkami.
pub fn swap(tree: &mut Tree, changes: &[motion::Change]) -> (Vec<NodeId>, Vec<(usize, Id)>) {
    let olds: FastMap<*const Style, usize> = changes.iter().enumerate().map(|(i, c)| (Rc::as_ptr(&c.old), i)).collect();
    let nodes: FastMap<NodeId, usize> = changes.iter().enumerate().filter(|(_, c)| c.place.1.is_none()).map(|(i, c)| (c.place.0, i)).collect();
    // Pudełka każdej zmiany. Tekst dzieli styl z rodzicem, a dziecko elastycznego pudełka ma jego poprawioną kopię.
    let mut found: Vec<Vec<Id>> = vec![Vec::new(); changes.len()];
    for (i, b) in tree.boxes.iter().enumerate() {
        let own = b.node.filter(|_| !is_text(b)).and_then(|n| nodes.get(&n));
        if let Some(&c) = olds.get(&Rc::as_ptr(&b.style)).or(own) {
            found[c].push(i);
        }
    }
    let (mut left, mut done) = (Vec::new(), Vec::new());
    for (at, (c, ids)) in changes.iter().zip(found).enumerate() {
        let fits = |new: &Rc<Style>| {
            let held = || !ids.iter().any(|&i| tree.descendants(i).iter().any(|&d| tree.is_out_of_flow(d)));
            let light = c.old.same_layout(new) && (holds(&c.old) == holds(new) || held()) && !(new.border_collapse && c.old.color != new.color);
            // Zmianę dziedziczoną widzą tylko dzieci, a tekst ma ten sam styl co element.
            let leaf = || ids.iter().all(|&i| tree.boxes[i].children.iter().all(|c| ids.contains(c)));
            light && !tree.vertical && !ids.is_empty() && (c.old.passes_same(new) || leaf())
        };
        let Some(new) = c.new.as_ref().filter(|n| fits(n)) else {
            left.push(c.place.0);
            continue;
        };
        for i in ids {
            let b = &mut tree.boxes[i];
            if !is_text(b) {
                done.push((at, i));
            }
            b.style = if b.style.display == new.display { new.clone() } else { Rc::new(Style { display: b.style.display, ..(**new).clone() }) };
        }
    }
    (left, done)
}

/// Liczy od nowa style elementów `nodes` z potomkami. Gdy układ się nie zmienia, podmienia je w miejscu.
pub fn restyle(tree: &mut Tree, u: &mut Update, nodes: &[NodeId]) -> Vec<Change> {
    let mut ids: HashMap<NodeId, Option<Id>> = nodes.iter().flat_map(|&n| [n].into_iter().chain(u.doc.flat_ancestors(n))).map(|n| (n, None)).collect();
    for (i, b) in tree.boxes.iter().enumerate().filter(|b| !is_text(b.1)) {
        if let Some(id) = b.node.and_then(|n| ids.get_mut(&n)) {
            *id = Some(i);
        }
    }
    nodes.iter().map(|&n| restyle_one(tree, u, n, &|n| ids.get(&n).copied().flatten())).collect()
}

/// Zapamiętuje style z ekranu, od których mogą zacząć się przejścia.
fn remember(tree: &Tree, u: &Update, ids: &[Id]) {
    let Some(m) = &u.cascade.motion else { return };
    let mut m = m.borrow_mut();
    for b in ids.iter().map(|&i| &tree.boxes[i]).filter(|b| !is_text(b)) {
        b.node.into_iter().for_each(|n| m.remember(n, &b.style, false));
    }
}

fn restyle_one(tree: &mut Tree, u: &mut Update, n: NodeId, find: &dyn Fn(NodeId) -> Option<Id>) -> Change {
    let parent = u.doc.flat_parent(n).and_then(find);
    let (Some(old), Some(parent)) = (find(n), parent) else {
        // Element bez pudełka mógł się właśnie pojawić. Decyduje najwyższy ukryty przodek.
        if find(n).is_some() {
            return Change::Layout(n);
        }
        let path: Vec<NodeId> = [n].into_iter().chain(u.doc.flat_ancestors(n)).collect();
        let Some(pair) = path.windows(2).find(|w| find(w[1]).is_some()) else { return Change::None };
        let above = &tree.boxes[find(pair[1]).unwrap()];
        if above.opened {
            return Change::Layout(pair[1]);
        }
        let style = above.style.clone();
        let hidden = u.cascade.style(u.doc, pair[0], Some(&style), u.state).display == Display::None;
        return if hidden { Change::None } else { Change::Layout(pair[1]) };
    };
    if tree.boxes[parent].opened {
        return Change::Layout(u.doc.flat_parent(n).unwrap_or(n));
    }
    let (kind, style, end) = (tree.boxes[parent].kind.clone(), tree.boxes[parent].style.clone(), tree.boxes.len());
    remember(tree, u, &tree.descendants(old));
    let new = subtree(tree, u.doc, u.cascade, u.state, u.natural, n, Some(&style));
    let change = match new {
        None => Change::Layout(u.doc.flat_parent(n).unwrap_or(n)),
        Some(new) => {
            tree.fit(new, &kind);
            if tree.vertical {
                tree.split(new, style.writing_mode);
            }
            if !tree.alike(old, new) {
                Change::Layout(n)
            } else if !tree.leads.is_empty() {
                // Style pierwszego wiersza zna tylko świeże drzewo.
                Change::Layout(n)
            } else if tree.repaint(old, new, &mut u.painted) {
                Change::Paint
            } else {
                Change::None
            }
        }
    };
    tree.boxes.truncate(end);
    tree.leads.retain(|&id, _| id < end);
    change
}

/// Which descendants out of the flow refer to an element with this style: absolute and fixed ones.
fn holds(s: &Style) -> (bool, bool) {
    (s.anchors(), s.anchors_fixed())
}
