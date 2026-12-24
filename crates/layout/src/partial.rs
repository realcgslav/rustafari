//! Zmiany bez układania całej strony: podmiana stylów w miejscu i przeliczanie najmniejszego wystarczającego poddrzewa.

use crate::{
    block::Layout,
    contour::OutlineOf,
    inline::Frag,
    tree::{Box, Id, Kind, NaturalOf, Tree, Widget, collapses, subtree},
};
use rf_css::{
    Cascade, State, Style,
    cascade::blockify,
    motion,
    style::{Display, Position, Size},
};
use rf_dom::{Document, FastMap, NodeId, Quirks};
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
        let moves = a.style.anchors() != b.style.anchors() && self.descendants(old).iter().any(|&c| self.is_out_of_flow(c));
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
    fn repaint(&mut self, old: Id, new: Id) -> bool {
        let (style, widget) = (self.boxes[new].style.clone(), self.boxes[new].widget);
        let b = &mut self.boxes[old];
        let mut changed = b.widget != widget || !Rc::ptr_eq(&b.style, &style) && b.style != style;
        if changed {
            (b.style, b.widget) = (style, widget);
        }
        for i in 0..self.boxes[old].children.len() {
            changed |= self.repaint(self.boxes[old].children[i], self.boxes[new].children[i]);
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
            let light = c.old.same_layout(new) && (c.old.anchors() == new.anchors() || held()) && !(new.border_collapse && c.old.color != new.color);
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
        let style = tree.boxes[find(pair[1]).unwrap()].style.clone();
        let hidden = u.cascade.style(u.doc, pair[0], Some(&style), u.state).display == Display::None;
        return if hidden { Change::None } else { Change::Layout(pair[1]) };
    };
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
            } else if tree.repaint(old, new) {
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

/// Przelicza element `n` i tylko tyle jego otoczenia, ile trzeba. Idzie w górę do pudełka, którego
/// rozmiar mimo zmiany w środku pozostał ten sam, bo wtedy reszta strony się nie rusza.
/// `false` oznacza, że takiego nie ma: drzewo jest wtedy niepełne i trzeba ułożyć całą stronę.
pub fn relayout(tree: &mut Tree, u: &mut Update, n: NodeId) -> bool {
    let Some(mut id) = [n].into_iter().chain(u.doc.flat_ancestors(n)).find_map(|n| tree.box_of(n)) else { return false };
    // Porzucone pudełka zostają w tablicy. Gdy jest ich dużo, taniej ułożyć wszystko od nowa.
    // Położenie kotwic zależy od całej strony, a pierwszy wiersz bierze styl od przodków.
    if !tree.leads.is_empty() || tree.wasted > 1000 + tree.boxes.len() / 4 || tree.boxes.iter().any(|b| b.style.attached() || b.style.rare.anchor_name.is_some()) {
        return false;
    }
    let parents = tree.parents();
    // Każda nieudana próba to praca na darmo. Na dużej stronie razem nie mogą kosztować więcej niż połowę pełnego układu.
    let mut budget = (tree.boxes.len().saturating_sub(tree.wasted) / 2).max(500);
    let mut l = Layout::new(std::mem::take(tree), u.doc, u.fonts, u.outline, u.cascade.viewport);
    let done = loop {
        if id == l.tree.root || parents[id] == id {
            break false;
        }
        if boundary(&l, id) {
            let size = l.tree.descendants(id).len();
            if size > budget {
                break false;
            }
            budget -= size;
            let mut start = l.tree.boxes.len();
            if replace(&mut l, u, id, &parents, &mut start) {
                break true;
            }
            // Po nieudanej próbie nie zostaje ani nowy fragment, ani odnośnik do starego.
            l.tree.boxes.truncate(start);
            l.tree.boxes[parents[id]].children.retain(|&c| c != id);
            // Numery odrzuconych pudełek dostaną następne, więc nic, co o nich zapamiętano, nie może przetrwać.
            l = Layout::new(l.tree, l.doc, l.fonts, l.outline, l.viewport);
        }
        id = parents[id];
    };
    *tree = l.tree;
    done
}

/// Czy wnętrze pudełka nie wpływa na otoczenie inaczej niż przez swój rozmiar.
fn boundary(l: &Layout, id: Id) -> bool {
    let b = &l.tree.boxes[id];
    // Kształt omijany przez tekst obok zależy od obrazu, a nie tylko od rozmiaru.
    let plain = b.style.rare.shape_outside.is_none();
    // Przeciętego pudełka nie da się podmienić bez ponownego dzielenia całej treści kolumn.
    b.node.is_some() && plain && !l.tree.pieces.contains_key(&id) && !b.style.rare.column_span_all && !matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline | Kind::Row | Kind::RowGroup | Kind::Column { .. } | Kind::Cell { .. }) && l.isolates(id)
}

/// `start` to miejsce, od którego leżą w tablicy pudełka nowego fragmentu.
fn replace(l: &mut Layout, u: &mut Update, id: Id, parents: &[Id], start: &mut Id) -> bool {
    let up = |id: Id| std::iter::successors(Some(id), |&i| (parents[i] != i).then(|| parents[i])).skip(1);
    let b = &l.tree.boxes[id];
    let n = b.node.unwrap();
    if b.clamped {
        return false;
    }
    let old = Box { style: b.style.clone(), kind: b.kind.clone(), children: Vec::new(), lines: Vec::new(), marker: None, ..*b };
    let absolute = l.tree.is_out_of_flow(id);
    // W środku pisma pionowego położenia są już przeliczone na ekran i nie da się od nich zacząć.
    if l.tree.vertical && up(id).any(|p| l.tree.boxes[p].style.writing_mode.vertical()) {
        return false;
    }
    let owner = u.doc.flat_parent(n);
    let Some(inherit) = up(id).find(|&p| l.tree.boxes[p].node == owner).map(|p| l.tree.boxes[p].style.clone()) else { return false };
    let Some(container) = up(id).find(|&p| l.tree.boxes[p].kind != Kind::Inline) else { return false };
    let around = {
        let p = &l.tree.boxes[container];
        p.w - p.border.h() - p.padding.h()
    };
    if b.style.grid_columns.subgrid || b.style.grid_rows.subgrid {
        // Ścieżki podsiatki zna tylko układ jej rodzica.
        return false;
    }
    // Bez podanych krawędzi położenie w takim kontenerze wyznacza jego układ, a zależy ono od rozmiaru elementu.
    let set = |a: &Size, b: &Size| *a != Size::Auto || *b != Size::Auto;
    let aligned = absolute && matches!(l.tree.boxes[parents[id]].kind, Kind::Flex | Kind::Grid) && !(set(&b.style.top, &b.style.bottom) && set(&b.style.left, &b.style.right));
    let fixed = b.style.position == Position::Fixed;
    let area = containing_block(l, up(id), fixed);

    // Kawałek przeliczany raz za razem, np. pole, w którym się pisze, leży na końcu tablicy i nie zostawia śmieci.
    let own = l.tree.descendants(id);
    remember(&l.tree, u, &own);
    let anchored = |&i: &Id| {
        let s = &l.tree.boxes[i].style;
        s.position == Position::Absolute && crate::grid::in_grid(s)
    };
    // Zwinięta kolumna zabrała tabeli szerokość, której nie da się już odczytać z pudełka.
    let shrunk = |&i: &Id| matches!(l.tree.boxes[i].kind, Kind::Column { .. }) && l.tree.boxes[i].style.folded;
    if own.iter().any(|i| anchored(i) || shrunk(i)) {
        // Linie siatki zna tylko układ jej kontenera.
        return false;
    }
    let first = *own.iter().min().unwrap();
    own.iter().for_each(|i| {
        l.tree.rules.remove(i);
        l.tree.grids.remove(i);
        l.tree.pieces.remove(i);
        l.tree.ports.remove(i);
    });
    let tail = first + own.len() == l.tree.boxes.len();
    if tail && !up(id).any(|p| p >= first) {
        l.tree.boxes.truncate(first);
    } else {
        l.tree.wasted += own.len();
        // Odcięte pudełko nie może udawać, że element nadal jest na stronie.
        for &i in &own {
            let b = &mut l.tree.boxes[i];
            (b.node, b.children, b.lines, b.kind) = (None, Vec::new(), Vec::new(), Kind::Break);
        }
    }
    *start = l.tree.boxes.len();
    let Some(new) = subtree(&mut l.tree, u.doc, u.cascade, u.state, u.natural, n, Some(&inherit)) else { return false };
    let kind = l.tree.boxes[parents[id]].kind.clone();
    l.tree.fit(new, &kind);
    let style = if l.tree.vertical { l.turn_part(new) } else { l.tree.boxes[new].style.clone() };
    l.merge_borders(*start);
    let b = &l.tree.boxes[new];
    if b.node != Some(n) || matches!(b.kind, Kind::Inline | Kind::Break) || absolute != l.tree.is_out_of_flow(new) {
        return false;
    }
    if absolute && old.style.was_block != style.was_block {
        // Bez podanych krawędzi zależy od tego położenie, a zna je dopiero układ rodzica.
        return false;
    }
    if absolute {
        l.set_edges(new, area.2);
        let b = &mut l.tree.boxes[new];
        (b.x, b.y) = (old.x - b.margin.left, old.y - b.margin.top);
    } else {
        if !old.style.same_layout(&style) {
            return false;
        }
        if kind == Kind::Flex && style.height != Size::Auto && style.min_height == Size::Auto {
            // Najmniejszą wysokością elementu kolumny jest jego treść, choćby `height` było mniejsze.
            return false;
        }
        if l.tree.boxes[new].kind == Kind::Replaced && (l.replaced_size(new, Some(around), None).0 - old.w).abs() > 0.05 {
            return false;
        }
        // Rozmiar pola formularza nie zależy od tego, co w nim wpisano.
        let control = u.doc.control(n).is_some_and(|_| !matches!(old.widget, Widget::None | Widget::Button));
        if let (Some(a), false) = (old.intrinsic, control) {
            let b = l.content_widths(new);
            if (a.0 - b.0).abs() > 0.05 || (a.1 - b.1).abs() > 0.05 {
                return false;
            }
        }
        l.layout_forced(new, around, None, old.w, control.then_some(old.h));
        if u.doc.quirks == Quirks::Full && l.heights.missed.get() {
            // Procenty wysokości mogą tam sięgać aż do okna.
            return false;
        }
        let b = &mut l.tree.boxes[new];
        // Wiersz ustawia pudełko z `overflow` według jego dolnej krawędzi.
        let loose = b.style.scrolls() && !matches!(kind, Kind::Flex | Kind::Grid);
        let base = |v: Option<f32>| v.filter(|_| !loose).unwrap_or(-1.0);
        if (b.h - old.h).abs() > 0.05 || (base(b.baseline) - base(old.baseline)).abs() > 0.05 || (b.padding, b.border) != (old.padding, old.border) {
            return false;
        }
        (b.margin, b.intrinsic) = (old.margin, old.intrinsic);
        let chain: Vec<Id> = up(id).collect();
        let base = chain.windows(2).rev().fold((l.viewport.0, Some(l.viewport.1), false), |base, w| l.relative_base(w[1], w[0], base));
        l.around = chain.first().map_or(base, |&p| l.relative_base(p, new, base));
        let shift = l.relative_shift(new, l.around);
        let b = &mut l.tree.boxes[new];
        (b.x, b.y) = (old.x - shift.0, old.y - shift.1);
    }
    // Elementy `fixed` w środku odnoszą się do tego samego przodka co przedtem.
    l.fixed = up(id).find(|&p| l.tree.boxes[p].style.anchors_fixed()).map(|p| padding_box(&l.tree.boxes[p]));
    l.from_end = l.tree.boxes[up(id).find(|&p| l.tree.boxes[p].style.anchors()).unwrap_or(l.tree.root)].style.rtl;
    l.finish_all(new, (0.0, 0.0), area);
    l.restore();
    let b = &l.tree.boxes[new];
    if aligned && ((b.w - old.w).abs() > 0.05 || (b.h - old.h).abs() > 0.05 || !old.style.same_layout(&style)) {
        return false;
    }
    for c in l.tree.boxes[parents[id]].children.iter_mut().filter(|c| **c == id) {
        *c = new;
    }
    for f in l.tree.boxes[container].lines.iter_mut().flat_map(|l| &mut l.frags) {
        if let Frag::Atomic(a) = f
            && *a == id
        {
            *a = new;
        }
    }
    true
}

fn padding_box(b: &Box) -> (f32, f32, f32, f32) {
    (b.x + b.border.left, b.y + b.border.top, b.w - b.border.h(), b.h - b.border.v())
}

/// Obszar, do którego odnoszą się `top` i `left` elementu o podanych przodkach.
fn containing_block(l: &Layout, mut up: impl Iterator<Item = Id> + Clone, fixed: bool) -> (f32, f32, f32, f32) {
    let mut rest = up.clone();
    let positioned = up.find(|&p| {
        rest.next();
        let s = &l.tree.boxes[p].style;
        s.anchors() && !fixed || s.anchors_fixed()
    });
    let Some(p) = positioned else { return (0.0, 0.0, l.viewport.0, l.viewport.1) };
    let b = &l.tree.boxes[p];
    if b.kind != Kind::Inline {
        return padding_box(b);
    }
    let lines = rest.find(|&p| l.tree.boxes[p].kind == Kind::Lines).map(|c| &l.tree.boxes[c].lines);
    let found = lines.into_iter().flatten().flat_map(|l| &l.frags).find_map(|f| match f {
        Frag::Box { owner, x, y, w, h, .. } if *owner == p => Some((*x, *y, *w, *h)),
        _ => None,
    });
    found.unwrap_or((b.x, b.y, 0.0, 0.0))
}
