//! Układ blokowy, elementy pływające, pozycjonowanie i wymiary wspólne dla wszystkich rodzajów układu.

use crate::{
    flex::distribute,
    inline::{Frag, Line, Pieces, spec},
    tree::{Edges, Id, Kind, Tree, Widget, date_pattern},
    turn::{Recast, Space, Turn, under_edge},
};
use rf_css::{
    Len, Style,
    style::{Align, Clear, ContainerType, Display, Float, ListStyle, Position, Size, TextAlign},
};
use rf_text::Fonts;
use rf_dom::{Document, FastMap};
use std::{cell::RefCell, collections::{HashMap, HashSet}, rc::Rc};

/// Szerokość elementów pływających stojących obok siebie, z lewej i z prawej.
#[derive(Default)]
pub(crate) struct FloatRow([f32; 2]);

impl FloatRow {
    /// Dokłada element i podaje szerokość całego rzędu. `clear` zaczyna swoją stronę od nowa.
    pub(crate) fn add(&mut self, s: &Style, w: f32) -> f32 {
        if matches!(s.clear, Clear::Left | Clear::Both) {
            self.0[0] = 0.0;
        }
        if matches!(s.clear, Clear::Right | Clear::Both) {
            self.0[1] = 0.0;
        }
        self.0[(s.float == Float::Right) as usize] += w;
        self.0[0] + self.0[1]
    }
}

pub struct Layout<'a> {
    pub tree: Tree,
    pub fonts: &'a Fonts,
    pub viewport: (f32, f32),
    pub(crate) pieces: HashMap<Id, Rc<Pieces>>,
    pub(crate) doc: &'a Document,
    pub(crate) anchors: HashMap<Id, Anchor>,
    /// Elementy wyjęte z przepływu, dla których zapamiętane miejsce to prawa krawędź, bo leżą w piśmie od prawej.
    pub(crate) from_right: HashSet<Id>,
    /// Szerokości liter bez zbliżenia do sąsiada: klucz to krój, rozmiar i numer glifu.
    pub(crate) letters: RefCell<FastMap<u64, f32>>,
    /// Połowy wspólnych krawędzi, które przypadają tabeli i komórkom.
    pub(crate) merged: HashMap<Id, Edges>,
    pub(crate) rules: HashMap<Id, crate::table::Rules>,
    pub(crate) flows: crate::fragment::Flows,
    /// Obszar odniesienia dla `position: fixed`, jeśli jest nim któryś z przodków, a nie okno.
    pub(crate) fixed: Option<(f32, f32, f32, f32)>,
    /// Od czego liczą się procenty w `position: relative`.
    pub(crate) around: (f32, Option<f32>),
    pub(crate) turned: Recast,
    /// Obszar pisma, w którym jest właśnie kończone pudełko. `None` to zwykłe pismo poziome.
    pub(crate) space: Option<Space>,
    pub(crate) grids: crate::grid::Grids,
    pub(crate) memo: Memo,
}

/// Wymiary, dla których układa się element flex, siatki albo tabeli: szerokość i wysokość odniesienia, własna szerokość i narzucona wysokość.
type Room = [u32; 4];

/// Rodzic układa dziecko kilka razy: najpierw na próbę, potem ostatecznie. Bez pamięci koszt podwaja się z każdym zagnieżdżeniem.
#[derive(Default)]
pub(crate) struct Memo {
    /// Dla jakich wymiarów jest teraz ułożone wnętrze pudełka.
    laid: FastMap<Id, Room>,
    /// Wysokość i linia bazowa dla wymiarów, które już były.
    sizes: FastMap<(Id, Room), (f32, Option<f32>)>,
    /// Pudełka z podsiatką w środku.
    bound: Option<HashSet<Id>>,
}

/// Początek i koniec w jednej osi. Brak wartości to krawędź kontenera.
pub(crate) type Side = (Option<f32>, Option<f32>);

/// Co kontener flex albo grid mówi elementowi wyjętemu z przepływu. Współrzędne od rogu kontenera.
#[derive(Clone, Copy)]
pub(crate) struct Anchor {
    owner: Id,
    /// Obszar siatki: poziomo i pionowo.
    area: (Side, Side),
    /// Element bez podanych krawędzi: początek i rozmiar pola, w którym stoi, oraz część wolnego miejsca przed nim.
    content: (f32, f32, f32, f32),
    align: (f32, f32),
}

impl<'a> Layout<'a> {
    pub(crate) fn new(tree: Tree, doc: &'a Document, fonts: &'a Fonts, viewport: (f32, f32)) -> Self {
        Layout { tree, fonts, viewport, pieces: HashMap::new(), doc, anchors: HashMap::new(), from_right: HashSet::new(), letters: RefCell::default(), merged: HashMap::new(), rules: HashMap::new(), flows: Default::default(), fixed: None, around: (viewport.0, Some(viewport.1)), turned: Recast::default(), space: None, grids: Default::default(), memo: Memo::default() }
    }
}

#[derive(Clone, Copy, Debug)]
struct FloatRect {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    side: Float,
}

/// Elementy pływające jednego kontekstu blokowego, w jego własnym układzie współrzędnych.
#[derive(Default, Debug)]
pub struct Floats {
    list: Vec<FloatRect>,
}

impl Floats {
    /// Wolny pas między elementami pływającymi na wysokości `y..y + h`.
    pub fn band(&self, y: f32, h: f32, mut left: f32, mut right: f32) -> (f32, f32) {
        for f in self.list.iter().filter(|f| f.top < y + h.max(0.01) && f.bottom > y) {
            match f.side {
                Float::Left => left = left.max(f.right),
                _ => right = right.min(f.left),
            }
        }
        (left, right.max(left))
    }

    /// Najbliższy dolny brzeg elementu pływającego poniżej `y`.
    pub fn next_edge(&self, y: f32) -> Option<f32> {
        self.list.iter().map(|f| f.bottom).filter(|b| *b > y).reduce(f32::min)
    }

    fn clear(&self, clear: Clear) -> f32 {
        self.list
            .iter()
            .filter(|f| match clear {
                Clear::None => false,
                Clear::Left => f.side == Float::Left,
                Clear::Right => f.side == Float::Right,
                Clear::Both => true,
            })
            .map(|f| f.bottom)
            .fold(f32::NEG_INFINITY, f32::max)
    }

    fn bottom(&self) -> f32 {
        self.list.iter().map(|f| f.bottom).fold(0.0, f32::max)
    }
}

/// Łączące się marginesy: największy dodatni i najmniejszy ujemny.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) struct Strut {
    pos: f32,
    neg: f32,
}

impl Strut {
    fn of(m: f32) -> Self {
        Strut { pos: m.max(0.0), neg: m.min(0.0) }
    }
    fn join(self, o: Strut) -> Self {
        Strut { pos: self.pos.max(o.pos), neg: self.neg.min(o.neg) }
    }
    fn value(self) -> f32 {
        self.pos + self.neg
    }
}

/// Bok punktora, tak jak liczy go Chrome.
pub fn symbol_size(k: ListStyle, font: f32, ascent: f32) -> f32 {
    if matches!(k, ListStyle::Open | ListStyle::Closed) { 0.66 * font } else { (((ascent * 2.0 / 3.0).floor() + 1.0) / 2.0).floor() }
}

pub(crate) fn auto_margins(s: &Style) -> [bool; 4] {
    [&s.margin_top, &s.margin_right, &s.margin_bottom, &s.margin_left].map(|m| *m == Size::Auto)
}

/// O ile `align-content` przesuwa treść bloku lub komórki, gdy zostaje `free` pikseli.
pub(crate) fn align_block(align: Align, free: f32) -> f32 {
    distribute(if align == Align::FlowEnd { Align::End } else { align }, free, 1).0
}

impl Layout<'_> {
    /// Obramowanie, dopełnienie i margines. Procenty odnoszą się do szerokości kontenera.
    pub fn edges(&self, id: Id, base: f32) -> (Edges, Edges, Edges) {
        let b = &self.tree.boxes[id];
        if matches!(b.kind, Kind::Text(_) | Kind::Break) {
            return Default::default();
        }
        let s = &b.style;
        let border = if b.merged {
            // Pudełko ułożone wcześniej ma już rozstrzygniętą krawędź u siebie.
            self.merged.get(&id).copied().unwrap_or(b.border)
        } else {
            Edges { top: s.border_top_width, right: s.border_right_width, bottom: s.border_bottom_width, left: s.border_left_width }
        };
        // Tabela ze scalonymi krawędziami nie ma dopełnienia.
        let merged = b.kind == Kind::Table && s.border_collapse;
        let p = |l: &Len| if merged { 0.0 } else { l.resolve(base).max(0.0) };
        let padding = Edges { top: p(&s.padding_top), right: p(&s.padding_right), bottom: p(&s.padding_bottom), left: p(&s.padding_left) };
        let m = |l: &Size| if let Size::Len(l) = l { l.resolve(base) } else { 0.0 };
        let margin = Edges { top: m(&s.margin_top), right: m(&s.margin_right), bottom: m(&s.margin_bottom), left: m(&s.margin_left) };
        (border, padding, if matches!(self.tree.boxes[id].kind, Kind::Row | Kind::RowGroup | Kind::Column { .. }) { Edges::default() } else { margin })
    }

    pub(crate) fn set_edges(&mut self, id: Id, base: f32) {
        let (border, padding, margin) = self.edges(id, base);
        let b = &mut self.tree.boxes[id];
        (b.border, b.padding, b.margin) = (border, padding, margin);
    }

    /// Zamienia wartość `width` lub `height` na wymiar całego obramowania.
    fn border_size(&self, id: Id, size: &Size, base: Option<f32>, extra: f32) -> Option<f32> {
        let Size::Len(l) = size else { return None };
        let v = l.resolve_opt(base)?;
        Some(if self.tree.boxes[id].style.border_box { v.max(extra) } else { v.max(0.0) + extra })
    }

    fn width_keyword(&mut self, id: Id, size: &Size, avail: f32) -> Option<f32> {
        let (min, max) = match size {
            Size::MinContent | Size::MaxContent | Size::FitContent => self.intrinsic(id),
            _ => return None,
        };
        Some(match size {
            Size::MinContent => min,
            Size::MaxContent => max,
            _ => max.min(avail.max(min)),
        })
    }

    /// Stosuje `min-width` i `max-width`.
    pub(crate) fn clamp_width(&mut self, id: Id, w: f32, base: f32) -> f32 {
        let s = self.tree.boxes[id].style.clone();
        let b = &self.tree.boxes[id];
        let extra = b.border.h() + b.padding.h();
        let mut w = w;
        if let Some(max) = self.border_size(id, &s.max_width, Some(base), extra).or_else(|| self.width_keyword(id, &s.max_width, base)) {
            w = w.min(max);
        }
        if let Some(min) = self.border_size(id, &s.min_width, Some(base), extra).or_else(|| self.width_keyword(id, &s.min_width, base)) {
            w = w.max(min);
        }
        // Tabela nigdy nie jest węższa niż jej treść.
        let table = self.tree.boxes[id].kind == Kind::Table || self.turned_table(id);
        if table && !(s.table_fixed && s.width != Size::Auto) {
            w = w.max(self.min_content(id));
        }
        w.max(extra)
    }

    pub(crate) fn clamp_height(&self, id: Id, h: f32, base: Option<f32>) -> f32 {
        let b = &self.tree.boxes[id];
        let extra = b.border.v() + b.padding.v();
        let mut h = h;
        if let Some(max) = self.border_size(id, &b.style.max_height, base, extra) {
            h = h.min(max);
        }
        if let Some(min) = self.border_size(id, &b.style.min_height, base, extra) {
            h = h.max(min);
        }
        h.max(extra)
    }

    /// Szerokość z CSS albo `None` dla `auto`.
    pub(crate) fn specified_width(&mut self, id: Id, base: f32) -> Option<f32> {
        let s = self.tree.boxes[id].style.clone();
        let b = &self.tree.boxes[id];
        let (extra, margin) = (b.border.h() + b.padding.h(), b.margin.h());
        self.border_size(id, &s.width, Some(base), extra).or_else(|| self.width_keyword(id, &s.width, base - margin))
    }

    pub(crate) fn specified_height(&self, id: Id, base: Option<f32>) -> Option<f32> {
        let b = &self.tree.boxes[id];
        self.border_size(id, &b.style.height, base, b.border.v() + b.padding.v())
    }

    /// Szerokość ze znanej wysokości i `aspect-ratio`. Obrazy liczy osobno `replaced_size`.
    pub(crate) fn width_from_ratio(&self, id: Id, base_h: Option<f32>) -> Option<f32> {
        let b = &self.tree.boxes[id];
        b.style.aspect_ratio.filter(|_| b.kind != Kind::Replaced)?;
        let (border, padding, _) = self.edges(id, 0.0);
        self.ratio_width(id, self.border_size(id, &b.style.height, base_h, border.v() + padding.v())?)
    }

    /// Szerokość, którą `aspect-ratio` daje pudełku o wysokości `h`.
    pub(crate) fn ratio_width(&self, id: Id, h: f32) -> Option<f32> {
        let b = &self.tree.boxes[id];
        let r = b.style.aspect_ratio?;
        let (border, padding, _) = self.edges(id, 0.0);
        let tall = border.v() + padding.v();
        Some(if b.style.border_box { h * r } else { (h - tall) * r + border.h() + padding.h() })
    }

    // --- Szerokości wynikające z treści ---

    /// Najmniejsza i największa szerokość obramowania z pominięciem `width`.
    pub(crate) fn intrinsic(&mut self, id: Id) -> (f32, f32) {
        if let Some(i) = self.tree.boxes[id].intrinsic {
            return i;
        }
        if let Kind::Turn(t) = self.tree.boxes[id].kind
            && t.swap
        {
            self.set_edges(id, 0.0);
            return self.measure_turned(id, None);
        }
        // Liczenie szerokości siatki układa jej elementy na próbę.
        self.memo.laid.remove(&id);
        let (border, padding, _) = self.edges(id, 0.0);
        let extra = border.h() + padding.h();
        let control = self.control_size(id).map(|c| c.0).filter(|w| *w > 0.0);
        // Elementy na wszystkie kolumny nie mnożą się przez ich liczbę.
        let columns = self.is_columns(id);
        let above = self.flows.spanning;
        if columns || self.isolates(id) || self.tree.boxes[id].style.anchors_fixed() {
            self.flows.spanning = columns.then_some((0.0, 0.0));
        }
        let (min, max) = match self.tree.boxes[id].kind.clone() {
            Kind::Replaced => {
                let w = self.replaced_size(id, None, None).0 - extra;
                (w, w)
            }
            // Rozmiar kontenera nie może zależeć od treści, bo treść zależy od niego.
            _ if self.tree.boxes[id].style.rare.container_type != ContainerType::Normal => (0.0, 0.0),
            _ if control.is_some() => (control.unwrap(), control.unwrap()),
            Kind::Lines if self.tree.boxes[id].widget == Widget::Select => {
                let w = self.select_width(id);
                (w, w)
            }
            Kind::Lines => self.lines_intrinsic(id),
            Kind::Flex => self.flex_intrinsic(id),
            Kind::Grid => self.grid_intrinsic(id),
            Kind::Table => self.table_intrinsic(id),
            _ => {
                let (mut min, mut max, mut floats) = (0.0f32, 0.0f32, FloatRow::default());
                for c in self.tree.boxes[id].children.clone() {
                    if self.tree.is_out_of_flow(c) {
                        continue;
                    }
                    let (a, b) = self.outer_intrinsic(c);
                    if self.tree.boxes[c].style.rare.column_span_all
                        && let Some(s) = &mut self.flows.spanning
                    {
                        *s = (s.0.max(a), s.1.max(b));
                        continue;
                    }
                    min = min.max(a);
                    if self.tree.is_float(c) {
                        max = max.max(floats.add(&self.tree.boxes[c].style, b));
                    } else {
                        floats = FloatRow::default();
                        max = max.max(b);
                    }
                }
                // Pary z ruby nie łamiemy.
                (if self.tree.boxes[id].kind == Kind::Ruby { max } else { min }, max)
            }
        };
        let spanning = self.flows.spanning.unwrap_or_default();
        if columns || self.flows.spanning.is_none() {
            self.flows.spanning = above;
        }
        let contain = self.tree.boxes[id].style.rare.contain;
        let (min, max) = match () {
            _ if (contain.size || contain.inline) && self.tree.boxes[id].kind != Kind::Replaced => (0.0, 0.0),
            _ if columns => {
                let (min, max) = self.columns_intrinsic(id, (min, max));
                (min.max(spanning.0), max.max(spanning.1))
            }
            _ => (min, max),
        };
        let r = (min + extra, max.max(min) + extra);
        self.tree.boxes[id].intrinsic = Some(r);
        r
    }

    /// Wkład pudełka w szerokość rodzica, z jego `width`, ograniczeniami i marginesem.
    pub(crate) fn outer_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let (border, padding, margin) = self.edges(id, 0.0);
        let extra = border.h() + padding.h();
        let s = self.tree.boxes[id].style.clone();
        let fixed = |this: &Self, size: &Size| if let Size::Len(l) = size { if l.has_percent() { None } else { this.border_size(id, size, None, extra) } } else { None };
        let (mut min, mut max) = match fixed(self, &s.width) {
            Some(w) => (w, w),
            None => {
                let (a, b) = self.intrinsic(id);
                match (&s.width, self.width_from_ratio(id, None)) {
                    (Size::MinContent, _) => (a, a),
                    (Size::MaxContent, _) => (b, b),
                    (Size::Auto, Some(w)) => (w, w),
                    _ => (a, b),
                }
            }
        };
        // Procent szerokości nie może wymusić minimum dla obrazów i pól, które da się ścisnąć.
        let percent = |z: &Size| matches!(z, Size::Len(l) if l.has_percent());
        let b = &self.tree.boxes[id];
        if (b.kind == Kind::Replaced || matches!(b.widget, Widget::Field { .. } | Widget::Area { .. })) && (percent(&s.width) || percent(&s.max_width)) {
            min = 0.0;
        }
        if let Some(m) = fixed(self, &s.max_width) {
            (min, max) = (min.min(m), max.min(m));
        }
        if let Some(m) = fixed(self, &s.min_width) {
            (min, max) = (min.max(m), max.max(m));
        }
        (min + margin.h(), max + margin.h())
    }

    /// Szerokość dopasowana do treści, ale nie większa niż dostępne miejsce.
    pub(crate) fn fit_content(&mut self, id: Id, avail: f32) -> f32 {
        let (min, max) = self.intrinsic(id);
        max.min(avail.max(min))
    }

    pub(crate) fn min_content(&mut self, id: Id) -> f32 {
        self.intrinsic(id).0
    }

    pub(crate) fn max_content(&mut self, id: Id) -> f32 {
        self.intrinsic(id).1
    }

    /// Rozmiar obrazu z zachowaniem proporcji. Podstawy procentów mogą być nieznane.
    pub(crate) fn replaced_size(&mut self, id: Id, base_w: Option<f32>, base_h: Option<f32>) -> (f32, f32) {
        self.set_edges(id, base_w.unwrap_or(0.0));
        let b = &self.tree.boxes[id];
        let (ew, eh) = (b.border.h() + b.padding.h(), b.border.v() + b.padding.v());
        let (nw, nh) = match b.widget {
            Widget::Symbol(k) => {
                let m = self.fonts.metrics(&spec(&b.style));
                (symbol_size(k, b.style.font_size, m.ascent), m.ascent)
            }
            _ => b.natural.unwrap_or((0.0, 0.0)),
        };
        let ratio = b.style.aspect_ratio.or((nw > 0.0 && nh > 0.0).then(|| nw / nh));
        let s = b.style.clone();
        let inner_w = |this: &Self, z: &Size| this.border_size(id, z, base_w, ew).map(|v| v - ew);
        let inner_h = |this: &Self, z: &Size| this.border_size(id, z, base_h, eh).map(|v| v - eh);
        let (w, h) = (inner_w(self, &s.width), inner_h(self, &s.height));
        let (mut rw, mut rh) = match (w, h) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, ratio.map_or(nh, |r| w / r)),
            (None, Some(h)) => (ratio.map_or(nw, |r| h * r), h),
            (None, None) if nw == 0.0 && nh == 0.0 && ratio.is_some() => {
                let w = base_w.map_or(0.0, |b| (b - ew - self.tree.boxes[id].margin.h()).max(0.0));
                (w, w / ratio.unwrap())
            }
            (None, None) => (nw, if s.aspect_ratio.is_some() { nw / ratio.unwrap() } else { nh }),
        };
        // Ograniczenie jednego wymiaru zmienia drugi, jeśli autor go nie ustalił.
        let (min_w, max_w) = (inner_w(self, &s.min_width).unwrap_or(0.0), inner_w(self, &s.max_width).unwrap_or(f32::MAX));
        let (min_h, max_h) = (inner_h(self, &s.min_height).unwrap_or(0.0), inner_h(self, &s.max_height).unwrap_or(f32::MAX));
        let cw = rw.min(max_w).max(min_w);
        if cw != rw {
            rw = cw;
            if let (None, Some(r)) = (h, ratio) {
                rh = rw / r;
            }
        }
        let ch = rh.min(max_h).max(min_h);
        if ch != rh {
            rh = ch;
            if let (None, Some(r)) = (w, ratio) {
                rw = (rh * r).min(max_w).max(min_w);
            }
        }
        (rw + ew, rh + eh)
    }

    // --- Układanie ---

    /// Czy pudełko tworzy własny kontekst: nie łączy marginesów i zamyka w sobie elementy pływające.
    pub(crate) fn isolates(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        let s = &b.style;
        !matches!(b.kind, Kind::Block | Kind::Lines)
            || b.item
            || s.overflow_hidden()
            || s.float != Float::None
            || matches!(s.position, Position::Absolute | Position::Fixed)
            || matches!(s.display, Display::FlowRoot | Display::InlineBlock)
            || s.rare.container_type != ContainerType::Normal
            || matches!(b.widget, Widget::Fieldset | Widget::Legend)
            || s.align_content != Align::Normal
            || s.rare.contain.layout
            || s.rare.contain.paint
            || s.rare.column_span_all
            || self.is_columns(id)
            || id == self.tree.root
    }

    /// Układa pudełko o znanej szerokości. `floats` i `origin` dotyczą zawartości zwykłego przepływu.
    pub(crate) fn layout(&mut self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, forced_h: Option<f32>, outer: Option<(&mut Floats, (f32, f32))>) {
        self.memo.laid.remove(&id);
        self.set_edges(id, base_w);
        let b = &self.tree.boxes[id];
        let (border, padding, kind) = (b.border, b.padding, b.kind.clone());
        let extra_v = border.v() + padding.v();
        let base_h = if let Kind::Turn(Turn { swap: true, .. }) = kind { Some(self.turned_room(id, base_h)) } else { base_h };
        let inner_w = (w - border.h() - padding.h()).max(0.0);
        // Wysokość komórki to tylko minimum dla wiersza, dlatego uwzględnia ją dopiero tabela, a tutaj służy procentom.
        // Treść pisana w innym kierunku dostałaby ją jako miejsce na wiersze.
        let cell = matches!(kind, Kind::Cell { .. });
        let mut h = forced_h.or_else(|| self.specified_height(id, base_h).filter(|_| !cell || self.cell_turn(id).is_none()));
        let mut grows = false;
        if h.is_none()
            && let Some(r) = self.tree.boxes[id].style.aspect_ratio
            && kind != Kind::Replaced
        {
            let s = &self.tree.boxes[id].style;
            grows = s.min_height == Size::Auto && !s.overflow_hidden();
            h = Some(if self.tree.boxes[id].style.border_box { w / r } else { inner_w / r + extra_v });
        }
        let h = h.map(|h| if forced_h.is_some() { h } else { self.clamp_height(id, h, base_h) });
        let mut h = h;
        if let (true, Kind::Turn(Turn { swap: true, .. }), Some(tall)) = (grows, &kind, h) {
            // W poprzek otoczenia wysokość to długość wierszy, więc najmniejszą treść trzeba znać przed układem.
            let inner = self.tree.boxes[id].children[0];
            let least = self.min_content(inner) + extra_v;
            h = Some(tall.max(self.clamp_height(id, least, base_h)));
        }
        let inner_h = h.map(|h| (h - extra_v).max(0.0));
        self.tree.boxes[id].w = w;
        let isolated = outer.is_none() || self.isolates(id);
        let mut own = Floats::default();
        // Element na wszystkie kolumny musi leżeć w tym samym kontekście co kontener, a całego pudełka nikt nie potnie.
        let above = (self.flows.span, self.flows.inside);
        if isolated || self.tree.boxes[id].style.anchors_fixed() {
            self.flows.span = None;
        }
        self.flows.inside &= !self.solid(id);
        // Ramka i nowy kontekst odcinają wolne miejsce, w które mogłyby wejść dopiski ruby.
        self.flows.room = padding.top + if outer.is_some() && border.top == 0.0 { self.flows.room } else { 0.0 };
        let content = match kind {
            Kind::Replaced => {
                let (_, rh) = self.replaced_size(id, Some(base_w), base_h);
                self.tree.boxes[id].h = h.unwrap_or(rh);
                return;
            }
            Kind::Flex => self.layout_flex(id, inner_w, inner_h),
            Kind::Grid => self.layout_grid(id, inner_w, inner_h),
            Kind::Ruby => self.layout_ruby(id, inner_w),
            Kind::Table => self.layout_table(id, inner_w, inner_h),
            Kind::Turn(t) => self.layout_turned(id, t, inner_w, inner_h, base_h),
            Kind::Lines | Kind::Block | Kind::Cell { .. } | Kind::Inline => {
                let (floats, origin) = match outer {
                    Some((f, (x, y))) if !isolated => (f, (x + border.left + padding.left, y + border.top + padding.top)),
                    _ => (&mut own, (0.0, 0.0)),
                };
                // Znacznik ustępuje elementom pływającym sprzed punktu listy, ale nie tym z jego treści.
                let (left, right) = floats.band(origin.1, 1.0, origin.0, origin.0 + inner_w);
                let content = if self.is_columns(id) {
                    self.layout_columns(id, inner_w, inner_h)
                } else if kind == Kind::Lines {
                    let c = self.layout_lines(id, inner_w, inner_h, floats, origin);
                    self.shift_lines(id, border.left + padding.left, border.top + padding.top);
                    c
                } else {
                    self.layout_blocks(id, inner_w, inner_h, floats, origin)
                };
                let (rtl, marker) = (self.tree.boxes[id].style.rtl, &mut self.tree.boxes[id].marker);
                if let Some(m) = marker {
                    m.shift = if rtl { origin.0 + inner_w - right } else { left - origin.0 };
                }
                if isolated { content.max(own.bottom()) } else { content }
            }
            _ => 0.0,
        };
        (self.flows.span, self.flows.inside) = above;
        self.flows.room = if border.bottom == 0.0 && matches!(kind, Kind::Lines | Kind::Block) { self.flows.room + padding.bottom } else { 0.0 };
        let content = if self.tree.boxes[id].style.rare.contain.size { 0.0 } else { content };
        // Punktor zajmuje wiersz także obok pustej treści.
        let marked = |b: &crate::tree::Box| b.marker.is_some() && b.lines.is_empty() && b.children.iter().all(|&c| self.tree.is_out_of_flow(c));
        let content = if content == 0.0 && marked(&self.tree.boxes[id]) {
            let s = &self.tree.boxes[id].style;
            s.line_height_px(self.fonts.metrics(&spec(s)).line_height())
        } else {
            content
        };
        // Wysokość pola wielowierszowego i listy nie zależy od treści: nadmiar się przewija.
        let content = if self.tree.boxes[id].style.rare.container_type == ContainerType::Size { 0.0 } else { content };
        let auto = self.control_size(id).map(|c| c.1).filter(|h| *h > 0.0).unwrap_or(content) + extra_v;
        // Wysokość komórki to tylko minimum dla wiersza, dlatego uwzględnia ją dopiero tabela. Tu liczą się od niej procenty.
        let cell = matches!(kind, Kind::Cell { .. });
        let mut h = h.map(|h| if self.turned_table(id) { h.max(auto) } else { h });
        // Wysokość z proporcji nie może być mniejsza niż treść, chyba że autor na to pozwoli.
        if grows && h.is_some_and(|h| auto > h + 0.01) {
            let tall = self.clamp_height(id, auto, base_h);
            // We flex i siatce od wysokości zależy położenie elementów.
            if matches!(kind, Kind::Flex | Kind::Grid) && h.is_some_and(|h| tall > h + 0.01) {
                return self.layout(id, base_w, base_h, w, Some(tall), None);
            }
            h = Some(tall);
        }
        let h = match h {
            _ if cell && forced_h.is_none() => auto,
            Some(h) => h,
            None => self.clamp_height(id, auto, base_h),
        };
        self.tree.boxes[id].h = h;
        self.center_control(id, content);
        let align = self.tree.boxes[id].style.align_content;
        if align != Align::Normal && matches!(kind, Kind::Lines | Kind::Block) && !self.is_columns(id) {
            let free = h - extra_v - content;
            let dy = align_block(align, if self.tree.boxes[id].style.overflow_hidden() { free.max(0.0) } else { free });
            if self.flows.inside && dy != 0.0 {
                self.flows.aligned.insert(id, dy);
            }
            self.shift_lines(id, 0.0, dy);
            if kind == Kind::Block {
                self.tree.boxes[id].children.clone().into_iter().for_each(|c| self.tree.boxes[c].y += dy);
            }
        }
        self.tree.boxes[id].baseline = self.find_baseline(id);
    }

    /// Lista mieści swoją najdłuższą pozycję i strzałkę, więc wybór nie zmienia jej rozmiaru.
    pub(crate) fn select_width(&self, id: Id) -> f32 {
        let (b, doc, fonts) = (&self.tree.boxes[id], self.doc, self.fonts);
        // Element, który pisze inaczej niż otoczenie, ma swój kierunek pisma dopiero w środku.
        let style = b.children.first().filter(|_| matches!(b.kind, Kind::Turn(_))).map_or(&b.style, |&c| &self.tree.boxes[c].style);
        let widths = b.node.into_iter().flat_map(|n| doc.options(n)).map(|o| fonts.width(&doc.label(o), &spec(style)));
        widths.fold(0.0, f32::max).ceil() + if b.style.native { 12.0 } else { 0.0 }
    }

    /// Szerokość i wysokość treści kontrolki. Zero znaczy, że zwykły układ policzy ją lepiej.
    fn control_size(&self, id: Id) -> Option<(f32, f32)> {
        let b = &self.tree.boxes[id];
        if matches!(b.widget, Widget::None | Widget::Button | Widget::Select | Widget::Fieldset | Widget::Legend) || matches!(b.kind, Kind::Turn(_)) {
            return None;
        }
        let spec = spec(&b.style);
        let line = || b.style.line_height_px(self.fonts.metrics(&spec).line_height());
        Some(match b.widget {
            // Pole mieści podaną liczbę średnich znaków i jeden największy zamiast ostatniego.
            // W polu daty mieści się jej zapis i miejsce, na którym Chrome ma ikonę kalendarza.
            Widget::Field { size: 0.0 } => {
                let pattern = b.node.and_then(|n| date_pattern(self.doc, n)).unwrap_or_default();
                let width = |s: &str| self.fonts.width(s, &spec);
                let digits: String = pattern.chars().map(|c| if c.is_alphabetic() { '0' } else { c }).collect();
                (width(pattern).max(width(&digits)) + b.style.font_size + 25.0, 0.0)
            }
            Widget::Field { size } => {
                let (average, widest) = self.fonts.typical_width(&spec);
                ((size * average + (widest - average).max(0.0)).ceil(), 0.0)
            }
            // 15 px to miejsce na suwak.
            Widget::Area { cols, rows } => ((cols * self.fonts.typical_width(&spec).0).ceil() + 15.0, rows * line()),
            Widget::File => ((34.0 * self.fonts.advance('0', &spec).unwrap_or(b.style.font_size / 2.0)).ceil(), 0.0),
            // Odpowiada `min-height` i dolnemu dopełnieniu pozycji z arkusza przeglądarki.
            Widget::List { rows } => (0.0, rows * (line().max(1.2 * b.style.font_size) + 1.0)),
            Widget::Range { .. } => (129.0, 16.0),
            // 13 px razem z ramką, tak jak w arkuszu przeglądarki.
            Widget::Check { .. } => ((13.0 - b.border.h() - b.padding.h()).max(0.0), (13.0 - b.border.v() - b.padding.v()).max(0.0)),
            _ => return None,
        })
    }

    /// Przycisk i pole tekstowe trzymają treść w pionie pośrodku.
    fn center_control(&mut self, id: Id, content: f32) {
        let b = &self.tree.boxes[id];
        let centered = matches!(b.widget, Widget::Field { .. } | Widget::File | Widget::Button | Widget::Select);
        let free = b.h - b.border.v() - b.padding.v() - content;
        if centered && free > 0.0 && b.kind == Kind::Lines {
            self.shift_lines(id, 0.0, free / 2.0);
        }
    }

    /// Linia bazowa pierwszego albo ostatniego (`last`) wiersza w każdej z kolumn, do których sięga pudełko `id`.
    fn column_baselines(&self, id: Id, (port, dy): (u32, f32), last: bool, out: &mut HashMap<u32, f32>) {
        let b = &self.tree.boxes[id];
        let mut add = |port: u32, y: Option<f32>| {
            if let Some(y) = y {
                out.entry(port).and_modify(|v| if last { *v = v.max(y + dy) }).or_insert(y + dy);
            }
        };
        if !b.lines.is_empty() {
            let mut lines = |port: u32, lines: &[Line]| {
                let line = if last { lines.last() } else { lines.first() };
                add(port, line.and_then(|l| l.frags.iter().find_map(|f| if let Frag::Text { y, .. } = f { Some(*y) } else { None })));
            };
            match self.tree.pieces.get(&id) {
                Some(pieces) => pieces.iter().for_each(|p| lines(p.port, &b.lines[p.lines.0 as usize..p.lines.1 as usize])),
                None => lines(port, &b.lines),
            }
            return;
        }
        for &c in b.children.iter().filter(|&&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c)) {
            let own = &self.tree.boxes[c];
            match self.tree.ports.get(&c) {
                Some(&port) => self.column_baselines(c, (port, dy + own.y), last, out),
                None => {
                    let y = if last { self.last_line(c) } else { own.baseline };
                    y.map(|v| out.entry(port).and_modify(|o| if last { *o = o.max(v + dy + own.y) }).or_insert(v + dy + own.y));
                }
            }
        }
    }

    /// Linia bazowa ostatniego wiersza: na niej stoi `inline-block`.
    pub(crate) fn last_line(&self, id: Id) -> Option<f32> {
        let b = &self.tree.boxes[id];
        if b.style.rare.contain.layout {
            return None;
        }
        if let Some(l) = b.lines.last() {
            return l.baseline();
        }
        match b.kind {
            Kind::Turn(t) => self.turned_baseline(b, t, self.last_line(b.children[0])),
            _ if self.is_columns(id) => {
                let mut found = HashMap::new();
                self.column_baselines(id, (0, 0.0), true, &mut found);
                found.into_values().max_by(f32::total_cmp)
            }
            // Jak w Chrome: tabela w środku się nie liczy.
            Kind::Table => None,
            Kind::Block | Kind::Lines => {
                let flow = b.children.iter().rev().filter(|&&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c));
                flow.map(|&c| (c, self.last_line(c))).find_map(|(c, v)| v.map(|v| v + self.tree.boxes[c].y))
            }
            _ => b.baseline,
        }
    }

    fn find_baseline(&self, id: Id) -> Option<f32> {
        let b = &self.tree.boxes[id];
        if b.style.rare.contain.layout {
            return None;
        }
        if self.is_columns(id) {
            let mut found = HashMap::new();
            self.column_baselines(id, (0, 0.0), false, &mut found);
            return found.into_values().min_by(f32::total_cmp);
        }
        match b.widget {
            Widget::Check { .. } | Widget::Range { .. } => return Some(b.h),
            // Tyle od dołu ma w Chrome próbka koloru.
            Widget::Color(_) => return Some(b.h - 6.0),
            _ => {}
        }
        if let Some(l) = b.lines.first() {
            return l.baseline();
        }
        if let Kind::Turn(t) = b.kind {
            return self.turned_baseline(b, t, self.tree.boxes[b.children[0]].baseline);
        }
        let mut flow = b.children.iter().filter(|&&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c));
        if b.kind == Kind::Flex {
            return flow.next().map(|&c| &self.tree.boxes[c]).map(|c| c.y + c.baseline.unwrap_or_else(|| under_edge(&b.style, true, c.h)));
        }
        if b.kind == Kind::Table {
            return self.table_baseline(id);
        }
        if b.kind == Kind::Grid {
            return self.grids.baselines.get(&id).copied();
        }
        // Pusty przycisk stoi na linii bazowej dołem swojego wnętrza.
        let button = || b.node.is_some_and(|n| self.doc.is_html(n, "button")).then(|| b.h - b.border.bottom - b.padding.bottom);
        flow.find_map(|&c| self.tree.boxes[c].baseline.map(|v| v + self.tree.boxes[c].y)).or_else(button)
    }

    pub(crate) fn shift_lines(&mut self, id: Id, dx: f32, dy: f32) {
        let mut lines = std::mem::take(&mut self.tree.boxes[id].lines);
        lines.iter_mut().for_each(|l| l.shift(&mut self.tree.boxes, dx, dy));
        self.tree.boxes[id].lines = lines;
        // Elementy pływające i absolutne nie są częściami wierszy, więc przesuwamy je osobno.
        if dx != 0.0 || dy != 0.0 {
            for c in self.loose_children(id) {
                let c = &mut self.tree.boxes[c];
                (c.x, c.y) = (c.x + dx, c.y + dy);
            }
        }
    }

    /// Elementy wyjęte z wierszy, także z wnętrza elementów śródliniowych.
    pub(crate) fn loose_children(&self, id: Id) -> Vec<Id> {
        let mut out = Vec::new();
        let mut stack = self.tree.boxes[id].children.clone();
        while let Some(c) = stack.pop() {
            if self.tree.is_out_of_flow(c) || self.tree.is_float(c) {
                out.push(c);
            } else if self.tree.boxes[c].kind == Kind::Inline {
                stack.extend(&self.tree.boxes[c].children);
            }
        }
        out
    }

    /// Margines górny pudełka połączony z marginesem pierwszego dziecka.
    pub(crate) fn top_strut(&self, id: Id, base: f32) -> Strut {
        let (border, padding, margin) = self.edges(id, base);
        let own = Strut::of(margin.top);
        if border.top + padding.top > 0.0 || self.isolates(id) || self.tree.boxes[id].kind != Kind::Block {
            return own;
        }
        let spanner = |c: Id| self.spanner(c) && !self.tree.boxes[id].style.anchors_fixed();
        match self.first_in_flow(id) {
            Some(c) if self.tree.boxes[c].style.clear == Clear::None && !spanner(c) => own.join(self.top_strut(c, base)),
            _ => own,
        }
    }

    /// Margines nad pudełkiem, które zaczyna nową kolumnę, i pod ostatnim pudełkiem kontenera.
    pub(crate) fn margin_above(&self, id: Id, base: f32) -> f32 {
        self.top_strut(id, base).value()
    }

    pub(crate) fn margin_below(&self, id: Id) -> f32 {
        self.bottom_strut(id).value()
    }

    fn first_in_flow(&self, id: Id) -> Option<Id> {
        self.tree.boxes[id].children.iter().copied().find(|&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c))
    }

    pub(crate) fn bottom_strut(&self, id: Id) -> Strut {
        let b = &self.tree.boxes[id];
        let own = Strut::of(b.margin.bottom);
        if b.border.bottom + b.padding.bottom > 0.0 || self.isolates(id) || b.kind != Kind::Block || b.style.height != Size::Auto {
            return own;
        }
        let last = b.children.iter().rev().copied().find(|&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c));
        last.filter(|&c| !self.spanner(c) || b.style.anchors_fixed()).map_or(own, |c| own.join(self.bottom_strut(c)))
    }

    /// Układa dzieci blokowe jedno pod drugim. Zwraca wysokość treści.
    pub(crate) fn layout_blocks(&mut self, id: Id, width: f32, height: Option<f32>, floats: &mut Floats, origin: (f32, f32)) -> f32 {
        let b = &self.tree.boxes[id];
        let (off_x, off_y) = (b.border.left + b.padding.left, b.border.top + b.padding.top);
        let top_collapses = off_y == 0.0 && !self.isolates(id) && b.kind == Kind::Block;
        let (center, rtl) = (b.style.text_align == TextAlign::WebkitCenter, b.style.rtl);
        let mut y = 0.0f32;
        let mut pending = Strut::default();
        let mut first = true;
        let mut room = self.flows.room;
        let legend = self.tree.legend(id);
        if let Some(l) = legend {
            // Legenda leży na górnej ramce, a treść zaczyna się pod nią.
            self.set_edges(l, width);
            let w = self.specified_width(l, width).map(|w| self.clamp_width(l, w, width));
            let w = w.unwrap_or_else(|| {
                let room = width - self.tree.boxes[l].margin.h();
                self.fit_content(l, room)
            });
            self.layout(l, width, height, w, None, None);
            let rim = self.tree.boxes[id].border.top;
            let b = &mut self.tree.boxes[l];
            let tall = b.h + b.margin.v();
            (b.x, b.y) = (off_x + b.margin.left, b.margin.top + ((rim - tall) / 2.0).max(0.0));
            y = (tall - rim).max(0.0);
        }
        for c in self.tree.boxes[id].children.clone() {
            if legend == Some(c) {
                continue;
            }
            if self.tree.is_out_of_flow(c) {
                let b = &mut self.tree.boxes[c];
                (b.x, b.y) = (off_x + if rtl { width } else { 0.0 }, off_y + y + pending.value());
                if rtl {
                    self.from_right.insert(c);
                }
                continue;
            }
            if self.tree.is_float(c) {
                self.layout_atomic(c, width, height);
                let top = y + if first && top_collapses { 0.0 } else { pending.value() };
                self.place_float(c, floats, origin, width, origin.1 + top);
                let b = &mut self.tree.boxes[c];
                (b.x, b.y) = (b.x + off_x, b.y + off_y);
                continue;
            }
            if self.spans(c) {
                y += self.layout_spanner(c, height, off_y + y);
                (pending, first) = (Strut::default(), false);
                continue;
            }
            self.set_edges(c, width);
            let strut = pending.join(self.top_strut(c, width));
            let mut top = y + if first && top_collapses { 0.0 } else { strut.value() };
            let natural = top;
            let clear = floats.clear(self.tree.boxes[c].style.clear) - origin.1;
            let cleared = clear > top;
            top = top.max(clear);

            let auto = auto_margins(&self.tree.boxes[c].style);
            let margin = self.tree.boxes[c].margin;
            let isolated = self.isolates(c);
            // Szerokość tych pudełek wynika z treści, a nie z wolnego miejsca.
            let table = matches!(self.tree.boxes[c].kind, Kind::Table | Kind::Turn(Turn { swap: true, .. }));
            self.measure_turned(c, height);
            // Szerokość, która nie zależy od wolnego miejsca.
            let fixed = if self.tree.boxes[c].kind == Kind::Replaced {
                Some(self.replaced_size(c, Some(width), height).0)
            } else {
                self.specified_width(c, width).map(|w| self.clamp_width(c, w, width))
            };
            let (mut left, mut avail) = (0.0, width);
            if isolated && !floats.list.is_empty() {
                // Pudełko z własnym kontekstem nie zachodzi na elementy pływające, tylko staje obok nich.
                // Tabelę treść może rozepchnąć ponad podaną szerokość.
                let least = if table { self.min_content(c) } else { 0.0 };
                let need = fixed.unwrap_or_else(|| self.clamp_width(c, 0.0, width)).max(least);
                loop {
                    let (l, r) = floats.band(origin.1 + top, 1.0, origin.0, origin.0 + width);
                    (left, avail) = (l - origin.0, r - l);
                    if need + margin.h() <= avail + 0.01 || avail >= width {
                        break;
                    }
                    match floats.next_edge(origin.1 + top) {
                        Some(e) => top = e - origin.1,
                        None => break,
                    }
                }
            }
            if self.flows.inside && top > natural {
                self.flows.pushed.insert(c, off_y + natural);
            }
            let w = fixed.unwrap_or_else(|| {
                let room = avail - margin.h();
                let w = if table { self.fit_content(c, room) } else { room };
                self.clamp_width(c, w, width)
            });
            let free = avail - w - margin.h();
            let x = left
                + match (auto[3], auto[1]) {
                    (true, true) => free.max(0.0) / 2.0,
                    (true, false) => free.max(0.0),
                    (false, false) if center && free > 0.0 => margin.left + free / 2.0,
                    (false, false) if rtl => margin.left + free,
                    _ => margin.left,
                };
            self.flows.room = room + top - y;
            self.layout(c, width, height, w, None, Some((floats, (origin.0 + x, origin.1 + top))));
            let bottom = self.bottom_strut(c);
            let b = &mut self.tree.boxes[c];
            (b.x, b.y) = (off_x + x, off_y + top);
            let empty = b.h == 0.0 && !isolated && b.lines.is_empty() && !cleared;
            if empty {
                // Puste pudełko: jego marginesy łączą się ze sobą i z sąsiadami.
                pending = strut.join(bottom);
                if !(first && top_collapses) {
                    first = false;
                }
                continue;
            }
            y = top + b.h;
            pending = bottom;
            room = self.flows.room;
            first = false;
        }
        let b = &self.tree.boxes[id];
        let bottom_collapses = b.border.bottom + b.padding.bottom == 0.0 && !self.isolates(id) && b.kind == Kind::Block && b.style.height == Size::Auto;
        let gap = if bottom_collapses || first && top_collapses { 0.0 } else { pending.value() };
        self.flows.room = room + gap;
        if gap == 0.0 { y } else { (y + gap).max(0.0) }
    }

    /// Układa pudełko o szerokości dopasowanej do treści: `inline-block` lub element pływający.
    pub(crate) fn layout_atomic(&mut self, id: Id, base_w: f32, base_h: Option<f32>) {
        self.set_edges(id, base_w);
        self.measure_turned(id, base_h);
        let w = if self.tree.boxes[id].kind == Kind::Replaced {
            self.replaced_size(id, Some(base_w), base_h).0
        } else {
            let margin = self.tree.boxes[id].margin.h();
            let ratio = self.width_from_ratio(id, base_h);
            let w = self.specified_width(id, base_w).or(ratio).unwrap_or_else(|| self.fit_content(id, base_w - margin));
            self.clamp_width(id, w, base_w)
        };
        self.layout(id, base_w, base_h, w, None, None);
    }

    /// Ustawia element pływający najwyżej, jak się da, nie wyżej niż `top` (we współrzędnych kontekstu).
    pub(crate) fn place_float(&mut self, id: Id, floats: &mut Floats, origin: (f32, f32), width: f32, top: f32) {
        let b = &self.tree.boxes[id];
        let (w, h, side) = (b.w + b.margin.h(), b.h + b.margin.v(), b.style.float);
        let mut y = top.max(floats.clear(b.style.clear)).max(floats.list.iter().map(|f| f.top).fold(f32::MIN, f32::max));
        let (left, right) = loop {
            let band = floats.band(y, h, origin.0, origin.0 + width);
            if w <= band.1 - band.0 + 0.01 {
                break band;
            }
            match floats.next_edge(y) {
                Some(e) => y = e,
                None => break band,
            }
        };
        let x = if side == Float::Left { left } else { right - w };
        floats.list.push(FloatRect { left: x, right: x + w, top: y, bottom: y + h, side });
        let b = &mut self.tree.boxes[id];
        (b.x, b.y) = (x - origin.0 + b.margin.left, y - origin.1 + b.margin.top);
        if self.flows.inside && y > top {
            self.flows.pushed.insert(id, top - origin.1);
        }
    }

    /// Układa pudełko w narzuconym miejscu. Używają tego flex, grid i tabele.
    pub(crate) fn layout_forced(&mut self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, h: Option<f32>) {
        self.recall(id, base_w, base_h, w, h, true);
    }

    /// Ustala samą wysokość i linię bazową. Wnętrze może zostać ułożone dla innych wymiarów, więc na koniec trzeba wywołać `layout_forced`.
    /// `true` oznacza, że wnętrze jest już ułożone właśnie dla tych.
    pub(crate) fn measure_forced(&mut self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, h: Option<f32>) -> bool {
        self.recall(id, base_w, base_h, w, h, false)
    }

    /// Czy układ pudełka zależy od czegoś więcej niż wymiary: od podziału na kolumny albo od ścieżek siatki wyżej.
    /// Wnętrze komórki tabela przesuwa jeszcze po ułożeniu.
    fn varies(&mut self, id: Id) -> bool {
        if self.tree.vertical || self.flows.inside || self.flows.span.is_some() || matches!(self.tree.boxes[id].kind, Kind::Cell { .. }) {
            return true;
        }
        let tree = &self.tree;
        let bound = self.memo.bound.get_or_insert_with(|| {
            let subgrids: Vec<Id> = (0..tree.boxes.len()).filter(|&i| tree.boxes[i].style.grid_columns.subgrid || tree.boxes[i].style.grid_rows.subgrid).collect();
            let parents = if subgrids.is_empty() { Vec::new() } else { tree.parents() };
            let mut bound = HashSet::new();
            for mut i in subgrids {
                while bound.insert(i) {
                    i = parents[i];
                }
            }
            bound
        });
        bound.contains(&id)
    }

    fn recall(&mut self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, h: Option<f32>, inside: bool) -> bool {
        if self.varies(id) {
            self.layout(id, base_w, base_h, w, h, None);
            return true;
        }
        let bits = |v: Option<f32>| v.map_or(u32::MAX, f32::to_bits);
        let room = [base_w.to_bits(), bits(base_h), w.to_bits(), bits(h)];
        if let Some(&(h, baseline)) = self.memo.sizes.get(&(id, room))
            && let laid = self.memo.laid.get(&id) == Some(&room)
            && (laid || !inside)
        {
            self.set_edges(id, base_w);
            let b = &mut self.tree.boxes[id];
            (b.w, b.h, b.baseline) = (w, h, baseline);
            return laid;
        }
        self.layout(id, base_w, base_h, w, h, None);
        let b = &self.tree.boxes[id];
        self.memo.sizes.insert((id, room), (b.h, b.baseline));
        self.memo.laid.insert(id, room);
        true
    }

    // --- Ostatni przebieg: współrzędne strony i elementy pozycjonowane ---

    /// Zamienia położenia względne na bezwzględne. `cb` to obszar odniesienia dla `position: absolute`.
    /// Zapamiętuje położenie elementu wyjętego z przepływu w polu treści kontenera flex albo grid.
    pub(crate) fn anchor(&mut self, owner: Id, id: Id, area: (Side, Side), content: (f32, f32, f32, f32), (ax, ay): (Align, Align)) {
        let part = |a: Align| match a {
            Align::Center | Align::SafeCenter | Align::Around | Align::Evenly => 0.5,
            Align::End | Align::FlexEnd | Align::SelfEnd | Align::Right | Align::LastBaseline | Align::SafeEnd | Align::FlowEnd => 1.0,
            _ => 0.0,
        };
        self.anchors.insert(id, Anchor { owner, area, content, align: (part(ax), part(ay)) });
    }

    pub(crate) fn finish(&mut self, id: Id, parent: (f32, f32), cb: (f32, f32, f32, f32), positioned: bool) {
        // Element, którego obszar odniesienia leży w kolumnach, ułożyło już dzielenie.
        if self.tree.is_out_of_flow(id) && !self.flows.settled.contains_key(&id) {
            let area = if self.tree.boxes[id].style.position == Position::Fixed { self.fixed.unwrap_or_else(|| self.window()) } else { cb };
            self.layout_out_of_flow(id, parent, area, positioned);
            let b = &mut self.tree.boxes[id];
            (b.x, b.y) = (b.x - parent.0, b.y - parent.1);
        }
        let b = &mut self.tree.boxes[id];
        (b.x, b.y) = (b.x + parent.0, b.y + parent.1);
        let s = b.style.clone();
        let shift = self.relative_shift(id, self.around);
        let b = &mut self.tree.boxes[id];
        (b.x, b.y) = (b.x + shift.0, b.y + shift.1);
        let (x, y) = (b.x, b.y);
        let mut lines = std::mem::take(&mut b.lines);
        let outer = self.around;
        let (mut moved, mut holders) = (HashMap::new(), HashMap::new());
        if b.kind == Kind::Lines {
            self.around = self.relative_base(id, id, outer);
            self.inline_shifts(id, (0.0, 0.0), None, &mut moved, &mut holders);
        }
        for l in &mut lines {
            l.y += y;
            for f in &mut l.frags {
                if let Frag::Text { x: fx, y: fy, owner, .. } | Frag::Box { x: fx, y: fy, owner, .. } = f {
                    let (dx, dy) = moved.get(owner).copied().unwrap_or_default();
                    (*fx, *fy) = (*fx + x + dx, *fy + y + dy);
                }
            }
        }
        let b = &mut self.tree.boxes[id];
        b.lines = lines;
        let positioned = s.anchors();
        let own = (x + b.border.left, y + b.border.top, b.w - b.border.h(), b.h - b.border.v());
        let cb = if positioned { own } else { cb };
        let fixed = self.fixed;
        if s.anchors_fixed() {
            self.fixed = Some(own);
        }
        if b.kind == Kind::Lines {
            let mut kids = self.loose_children(id);
            kids.extend(self.tree.boxes[id].lines.iter().flat_map(|l| &l.frags).filter_map(|f| if let Frag::Atomic(a) = f { Some(*a) } else { None }));
            for c in kids {
                // Element śródliniowy z `position: relative` też bywa punktem odniesienia.
                let area = holders.get(&c).and_then(|&h| self.inline_area(id, h)).map_or(cb, |[(_, x0, y0), (_, x1, y1)]| (x0, y0, x1 - x0, y1 - y0));
                let (dx, dy) = moved.get(&c).copied().unwrap_or_default();
                self.finish(c, (x + dx, y + dy), area, false);
            }
        } else if let Kind::Turn(t) = b.kind {
            self.finish_turned(id, t, cb, positioned);
        } else {
            let positioned = positioned || self.turned.inner == Some(id);
            for c in self.tree.boxes[id].children.clone() {
                self.around = self.relative_base(id, c, outer);
                self.finish(c, (x, y), cb, positioned);
            }
        }
        (self.fixed, self.around) = (fixed, outer);
        if let Some(space) = self.space {
            self.settle(id, space);
        }
    }

    /// Układa element z `position: absolute` albo `fixed` względem obszaru `area`. Położenie wpisuje w tym samym
    /// układzie współrzędnych, w którym podano obszar i róg rodzica.
    pub(crate) fn layout_out_of_flow(&mut self, id: Id, parent: (f32, f32), area: (f32, f32, f32, f32), positioned: bool) {
        // Obszar siatki liczy się tylko wtedy, gdy to jej kontener jest punktem odniesienia.
        let anchor = self.anchors.get(&id).filter(|_| positioned).map(|a| (a.area, parent));
        let anchor = anchor.or_else(|| self.grids.areas.get(&id).map(|a| (*a, (area.0, area.1))));
        let (in_cols, in_rows) = anchor.map_or((false, false), |(((l, r), (t, b)), _)| (l.or(r).is_some(), t.or(b).is_some()));
        let area = anchor.map_or(area, |(((l, r), (t, b)), at)| {
            let (x0, y0) = (l.map_or(area.0, |v| at.0 + v), t.map_or(area.1, |v| at.1 + v));
            let (x1, y1) = (r.map_or(area.0 + area.2, |v| at.0 + v), b.map_or(area.1 + area.3, |v| at.1 + v));
            (x0, y0, x1 - x0, y1 - y0)
        });
        let pieces = self.anchors.get(&id).and_then(|a| self.tree.pieces.get(&a.owner)).filter(|_| !self.flows.inside).cloned().unwrap_or_default();
        self.layout_absolute(id, area, |a: Option<&Anchor>, own, size, margin| {
            let Some(a) = a else { return (parent.0 + own.0, parent.1 + own.1) };
            let (x, y, w, h) = (parent.0 + a.content.0, parent.1 + a.content.1, a.content.2, a.content.3);
            let (x, w) = if in_cols { (area.0, area.2) } else { (x, w) };
            let (y, h) = if in_rows { (area.1, area.3) } else { (y, h) };
            let at = (x + a.align.0 * (w - size.0 - margin.0), y + a.align.1 * (h - size.1 - margin.1));
            // Kontener przecięty między kolumny: miejsce w nim wskazuje też kolumnę.
            let deep = at.1 - parent.1;
            let piece = pieces.iter().rev().find(|p| p.skip.1 <= deep + 0.5 && !in_rows);
            piece.map_or(at, |p| (at.0 + p.x, parent.1 + p.y + deep - p.skip.1))
        });
    }

    /// Zbiera przesunięcia wszystkiego, co leży w elementach śródliniowych z `position: relative`, i najbliższy taki element.
    fn inline_shifts(&self, id: Id, by: (f32, f32), holder: Option<Id>, out: &mut HashMap<Id, (f32, f32)>, holders: &mut HashMap<Id, Id>) {
        for &c in &self.tree.boxes[id].children {
            let mut by = by;
            let inline = self.tree.boxes[c].kind == Kind::Inline;
            if inline {
                let own = self.relative_shift(c, self.around);
                by = (by.0 + own.0, by.1 + own.1);
            }
            if by != (0.0, 0.0) {
                out.insert(c, by);
            }
            if inline {
                let own = Some(c).filter(|_| self.tree.boxes[c].style.position != Position::Static);
                self.inline_shifts(c, by, own.or(holder), out, holders);
            } else if let Some(h) = holder {
                holders.insert(c, h);
            }
        }
    }

    /// Od czego liczą się procenty przesunięcia dziecka `c` pudełka `id`: szerokość i wysokość, jeśli ją ustalono.
    /// `outer` to ta sama para dla samego pudełka.
    pub(crate) fn relative_base(&self, id: Id, c: Id, outer: (f32, Option<f32>)) -> (f32, Option<f32>) {
        let b = &self.tree.boxes[id];
        match b.kind {
            // Pudełka bez własnego elementu i części tabeli nie są obszarem odniesienia.
            Kind::Row | Kind::RowGroup | Kind::Inline => outer,
            Kind::Block | Kind::Lines if b.node.is_none() || b.opened => outer,
            // Element siatki odnosi się do swojego obszaru, który zwykle wypełnia.
            Kind::Grid => {
                let c = &self.tree.boxes[c];
                (c.w + c.margin.h(), Some(c.h + c.margin.v()))
            }
            _ => {
                let s = &b.style;
                let known = match &s.height {
                    Size::Len(l) => !l.has_percent() || outer.1.is_some(),
                    _ if b.item => true,
                    _ => self.tree.is_out_of_flow(id) && matches!((&s.top, &s.bottom), (Size::Len(_), Size::Len(_))),
                };
                (b.w - b.border.h() - b.padding.h(), known.then(|| b.h - b.border.v() - b.padding.v()))
            }
        }
    }

    /// Przesunięcie elementu z `position: relative`. Procent od nieustalonej wysokości nic nie znaczy.
    pub(crate) fn relative_shift(&self, id: Id, (w, h): (f32, Option<f32>)) -> (f32, f32) {
        let s = &self.tree.boxes[id].style;
        if s.position != Position::Relative {
            return (0.0, 0.0);
        }
        let get = |z: &Size, base: Option<f32>| if let Size::Len(l) = z { l.resolve_opt(base) } else { None };
        let axis = |start, end, base| get(start, base).or_else(|| get(end, base).map(|v| -v)).unwrap_or(0.0);
        // Gdy podano obie krawędzie, wygrywa ta, od której zaczyna się pismo.
        let x = if s.rtl { -axis(&s.right, &s.left, Some(w)) } else { axis(&s.left, &s.right, Some(w)) };
        (x, axis(&s.top, &s.bottom, h))
    }

    /// Element śródliniowy pudełka `container`, który jest obszarem odniesienia dla `target`.
    pub(crate) fn inline_holder(&self, container: Id, target: Id) -> Option<Id> {
        if self.tree.boxes[target].style.position != Position::Absolute {
            return None;
        }
        fn path(t: &Tree, from: Id, to: Id) -> Option<Vec<Id>> {
            if from == to {
                return Some(vec![]);
            }
            let kids = if t.boxes[from].kind == Kind::Inline { &t.boxes[from].children[..] } else { &[] };
            kids.iter().find_map(|&c| path(t, c, to)).map(|mut p| {
                p.push(from);
                p
            })
        }
        let inner = self.tree.boxes[container].children.iter().find_map(|&c| path(&self.tree, c, target))?;
        inner.into_iter().find(|&b| self.tree.boxes[b].style.position != Position::Static)
    }

    /// Początek i koniec elementu śródliniowego bez ramek: numer wiersza i róg pierwszego albo ostatniego kawałka.
    pub(crate) fn inline_area(&self, container: Id, owner: Id) -> Option<[(usize, f32, f32); 2]> {
        let b = &self.tree.boxes[owner].border;
        let mut parts = self.tree.boxes[container].lines.iter().enumerate().flat_map(|(i, l)| l.frags.iter().map(move |f| (i, f))).filter_map(|(i, f)| match f {
            Frag::Box { owner: o, x, y, w, h, .. } if *o == owner => Some((i, *x, *y, x + w, y + h)),
            _ => None,
        });
        let first = parts.next()?;
        let last = parts.last().unwrap_or(first);
        Some([(first.0, first.1 + b.left, first.2 + b.top), (last.0, last.3 - b.right, last.4 - b.bottom)])
    }

    /// `flow` podaje położenie na wypadek braku krawędzi: z kotwicy, własnego położenia, rozmiaru i marginesów.
    fn layout_absolute(&mut self, id: Id, (cx, cy, cw, ch): (f32, f32, f32, f32), flow: impl Fn(Option<&Anchor>, (f32, f32), (f32, f32), (f32, f32)) -> (f32, f32)) {
        self.set_edges(id, cw);
        self.measure_turned(id, Some(ch));
        let s = self.tree.boxes[id].style.clone();
        let get = |z: &Size, base: f32| if let Size::Len(l) = z { Some(l.resolve(base)) } else { None };
        let (left, right, top, bottom) = (get(&s.left, cw), get(&s.right, cw), get(&s.top, ch), get(&s.bottom, ch));
        let margin = self.tree.boxes[id].margin;
        let auto = auto_margins(&s);
        let replaced = self.tree.boxes[id].kind == Kind::Replaced;
        // Krawędzie rozciągają najpierw oś wierszy elementu, a drugą wyznaczają jego proporcje.
        let across = matches!(self.tree.boxes[id].kind, Kind::Turn(Turn { swap: true, .. }));
        let tall = match (top, bottom) {
            (Some(t), Some(b)) if s.aspect_ratio.is_some() && !replaced && s.width == Size::Auto && s.height == Size::Auto && (across || left.is_none() || right.is_none()) => {
                Some(self.clamp_height(id, ch - t - b - margin.v(), Some(ch)))
            }
            _ => None,
        };
        let ratio = tall.and_then(|h| self.ratio_width(id, h)).or_else(|| self.width_from_ratio(id, Some(ch)));
        let w = match (self.specified_width(id, cw).or(ratio), left, right) {
            _ if replaced => self.replaced_size(id, Some(cw), Some(ch)).0,
            (Some(w), ..) => w,
            // Tabela zawsze kurczy się do treści.
            (None, Some(l), Some(r)) if self.tree.boxes[id].kind != Kind::Table => cw - l - r - margin.h(),
            _ => self.fit_content(id, cw - left.unwrap_or(0.0) - right.unwrap_or(0.0) - margin.h()),
        };
        let w = if replaced { w } else { self.clamp_width(id, w, cw) };
        let h = match (self.specified_height(id, Some(ch)), top, bottom) {
            _ if replaced => None,
            _ if tall.is_some() => tall,
            (None, Some(t), Some(b)) if s.aspect_ratio.is_none() => Some(self.clamp_height(id, ch - t - b - margin.v(), Some(ch))),
            _ => None,
        };
        self.layout(id, cw, Some(ch), w, h, None);
        let b = &mut self.tree.boxes[id];
        // Bez podanych krawędzi element zostaje tam, gdzie wypadłby w zwykłym przepływie.
        let place = |start: Option<f32>, end: Option<f32>, origin: f32, area: f32, size: f32, m: (f32, f32), auto: (bool, bool), fallback: f32| match (start, end) {
            (Some(s), Some(e)) if auto.0 || auto.1 => {
                let free = area - s - e - size - m.0 - m.1;
                origin + s + m.0 + if auto.0 && auto.1 { free / 2.0 } else if auto.0 { free } else { 0.0 }
            }
            (Some(s), _) => origin + s + m.0,
            (None, Some(e)) => origin + area - e - size - m.1,
            (None, None) => fallback + m.0,
        };
        // Gdy obie krawędzie są ustalone, w piśmie od prawej ustępuje lewa.
        let left = left.filter(|_| !(s.rtl && right.is_some() && s.width != Size::Auto && !auto[1] && !auto[3]));
        let flow = flow(self.anchors.get(&id), (b.x, b.y), (b.w, b.h), (margin.h(), margin.v()));
        let flow = (flow.0 - if self.from_right.contains(&id) { b.w + margin.h() } else { 0.0 }, flow.1);
        let x = place(left, right, cx, cw, b.w, (margin.left, margin.right), (auto[3], auto[1]), flow.0);
        let y = place(top, bottom, cy, ch, b.h, (margin.top, margin.bottom), (auto[0], auto[2]), flow.1);
        (b.x, b.y) = (x, y);
    }
}
