//! Układ blokowy, elementy pływające, pozycjonowanie i wymiary wspólne dla wszystkich rodzajów układu.

use crate::{
    attach::{Later, Paths, ScrolledOf, Spot},
    contour::{Contour, OutlineOf},
    flex::{Stand, distribute, shift, stand},
    grid::justified,
    inline::{Frag, Line, Pieces, spec},
    reuse::{Origins, hash},
    size::percent,
    tree::{Edges, Id, Kind, Tree, Widget},
    turn::{Recast, Space, Turn},
};
use rf_css::{
    Style,
    style::{Align, Clear, ContainerType, Display, FlexDirection, FlexWrap, Float, LineHeight, ListStyle, Position, Size, TextAlign},
};
use rf_text::Fonts;
use rf_dom::{Document, FastMap};
use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}, rc::Rc};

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

/// Obszar odniesienia dla `position: relative`: szerokość, wysokość, jeśli ją ustalono, i czy pismo biegnie od prawej.
pub(crate) type Around = (f32, Option<f32>, bool);

pub struct Layout<'a> {
    pub tree: Tree,
    pub fonts: &'a Fonts,
    pub(crate) outline: OutlineOf<'a>,
    pub viewport: (f32, f32),
    pub(crate) pieces: HashMap<Id, Rc<Pieces>>,
    /// Kawałki złożone stylem `::first-line`.
    pub(crate) lead_pieces: HashMap<Id, Rc<Pieces>>,
    pub(crate) doc: &'a Document,
    /// Szerokości liter bez zbliżenia do sąsiada: klucz to krój, rozmiar i numer glifu.
    pub(crate) letters: RefCell<FastMap<u64, f32>>,
    /// Whether a letter and a space may be shaped apart, in texts of the style asked about last.
    pub(crate) gaps: RefCell<(Rc<Style>, FastMap<(char, char), bool>)>,
    /// Połowy wspólnych krawędzi, które przypadają tabeli i komórkom.
    pub(crate) merged: HashMap<Id, Edges>,
    pub(crate) rules: HashMap<Id, crate::table::Rules>,
    pub(crate) flows: crate::fragment::Flows,
    /// Obszar odniesienia dla `position: fixed`, jeśli jest nim któryś z przodków, a nie okno.
    pub(crate) fixed: Option<(f32, f32, f32, f32)>,
    /// Od czego liczą się procenty w `position: relative`.
    pub(crate) around: Around,
    pub(crate) turned: Recast,
    /// Obszar pisma, w którym jest właśnie kończone pudełko. `None` to zwykłe pismo poziome.
    pub(crate) space: Option<Space>,
    pub(crate) grids: crate::grid::Grids,
    pub(crate) scrolled: ScrolledOf<'a>,
    pub(crate) later: Vec<Later>,
    /// Those of them that still wait while the others are laid out.
    pub(crate) waiting: HashSet<Id>,
    pub(crate) paths: Paths,
    pub(crate) heights: crate::size::Heights,
    /// Czy pierwszy wiersz następnego pudełka ma stracić odstęp nad tekstem (`text-box-trim`).
    pub(crate) trim: bool,
    /// Pudełko z wierszami, w którym `<br>` ominął elementy pływające, i dokąd sięgnął.
    pub(crate) broken: (Id, f32),
    /// Czy obszar odniesienia dla `position: absolute` pisze od prawej.
    pub(crate) from_end: bool,
    /// Układamy albo mierzymy wnętrze elastycznego kontenera, siatki lub komórki, więc tabela w środku nie rozpycha się ponad treść.
    pub(crate) packed: bool,
    /// Pierwsze pudełka, które nie zmieściły się obok elementu pływającego albo zeszły pod niego przez `clear`.
    /// Ich górny margines nie należy do rodzica. Wiadomo to dopiero po ułożeniu, więc rodzic układa się wtedy jeszcze raz.
    apart: HashSet<Id>,
    pub(crate) struts: RefCell<Struts>,
    /// Czy od ostatniego sprawdzenia przybyło czegoś w `apart`.
    parted: bool,
    /// Counts how many times `apart` mattered. The key of a box doesn't tell about it.
    parts: usize,
    /// `line-clamp` kontekstu, którego treść właśnie powstaje.
    pub(crate) clamp: Option<crate::clamp::Clamp>,
    pub(crate) memo: Memo,
    pub(crate) origins: Origins,
}

/// Wymiary, dla których układa się element flex, siatki albo tabeli: szerokość i wysokość odniesienia, własna szerokość i narzucona wysokość.
/// The last number packs whatever else around the box changes its layout (see `Layout::trial`).
pub(crate) type Room = [u32; 5];

/// What a parent reads from a box laid out on trial.
#[derive(Clone, Copy)]
pub(crate) struct Known {
    h: f32,
    baseline: Option<f32>,
    /// Whether the layout asked for a percentage height, and whether it got no answer.
    asked: bool,
    missed: bool,
}

/// Rodzic układa dziecko kilka razy: najpierw na próbę, potem ostatecznie. Bez pamięci koszt podwaja się z każdym zagnieżdżeniem.
#[derive(Default)]
pub(crate) struct Memo {
    /// The last baseline from the latest trial.
    pub last: (Id, Option<f32>),
    /// Pudełka z podsiatką w środku.
    bound: Option<HashSet<Id>>,
}

/// Początek i koniec w jednej osi. Brak wartości to krawędź kontenera.
pub(crate) type Side = (Option<f32>, Option<f32>);

/// Co kontener flex albo grid mówi elementowi wyjętemu z przepływu. Współrzędne od rogu kontenera.
#[derive(Clone, Copy)]
pub(crate) struct Anchor {
    pub owner: Id,
    /// Obszar siatki: poziomo i pionowo.
    area: (Side, Side),
    /// Element bez podanych krawędzi: początek i rozmiar pola, w którym stoi, oraz część wolnego miejsca przed nim (osobno, gdy miejsca brakuje).
    content: (f32, f32, f32, f32),
    align: (Stand, Stand),
}

impl Anchor {
    pub fn moved(self, to: &[Option<Id>]) -> Option<Anchor> {
        Some(Anchor { owner: to[self.owner]?, ..self })
    }
}

/// How a box out of flow stands in its static position: the size of that place and the part of its free space
/// before the box. Text written from the right leaves an empty place, before which the whole box stands.
pub(crate) struct Lean {
    room: (f32, f32),
    part: (Stand, Stand),
}

/// W takim pudełku szerokość treści nie może rosnąć bez końca przez procenty kolumn.
pub(crate) fn packs(kind: &Kind) -> bool {
    matches!(kind, Kind::Flex | Kind::Grid | Kind::Cell { .. })
}

impl<'a> Layout<'a> {
    pub(crate) fn new(tree: Tree, doc: &'a Document, fonts: &'a Fonts, outline: OutlineOf<'a>, viewport: (f32, f32)) -> Self {
        Layout { tree, fonts, outline, viewport, pieces: HashMap::new(), lead_pieces: HashMap::new(), doc, letters: RefCell::default(), gaps: RefCell::default(), merged: HashMap::new(), rules: HashMap::new(), flows: Default::default(), fixed: None, around: (viewport.0, Some(viewport.1), false), turned: Recast::default(), space: None, grids: Default::default(), scrolled: &|_| (0.0, 0.0), later: Vec::new(), waiting: HashSet::new(), paths: Paths::default(), heights: Default::default(), trim: false, broken: (Id::MAX, 0.0), from_end: false, packed: false, apart: HashSet::new(), struts: RefCell::default(), parted: false, parts: 0, clamp: None, memo: Memo::default(), origins: Origins::default() }
    }
}

#[derive(Debug)]
struct FloatRect {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    side: Float,
    letter: bool,
    /// Kształt, który omija tekst. Inne pudełka i tak trzymają się prostokąta.
    shape: Option<Contour>,
}

/// Elementy pływające jednego kontekstu blokowego, w jego własnym układzie współrzędnych.
#[derive(Default, Debug)]
pub struct Floats {
    list: Vec<FloatRect>,
    /// The highest place somebody asked about.
    top: Cell<Option<f32>>,
}

/// Najmniejsza różnica położeń, która się liczy: jednostka układu w Chrome. Suma ułamków `f32` potrafi się rozminąć o włos.
const TICK: f32 = 1.0 / 64.0;

impl FloatRect {
    /// Czy zajmuje coś z pasa `y..y + h`.
    fn meets(&self, y: f32, h: f32) -> bool {
        self.top < y + h.max(TICK) && self.bottom > y + TICK && (h <= TICK || self.top < y + h - TICK)
    }
}

impl Floats {
    /// Notes that the layout depends on floats which reach below `y`.
    fn ask(&self, y: f32) {
        self.top.set(Some(self.top.get().map_or(y, |t| t.min(y))));
    }

    /// Everything about the floats reaching below `y` that a layout there depends on, relative to `origin`.
    /// `None` with a shape among them.
    fn around(&self, y: f32, origin: (f32, f32)) -> Option<u64> {
        let unit = |v: f32| (v / TICK).round() as i64;
        let near = self.list.iter().filter(|f| f.bottom > y);
        near.fold(Some(0), |h, f| h.filter(|_| f.shape.is_none()).map(|h| hash((h, unit(f.left - origin.0), unit(f.right - origin.0), unit(f.top - origin.1), unit(f.bottom - origin.1), f.side == Float::Left, f.letter))))
    }

    /// The end of the lowest initial letter on the given side.
    pub(crate) fn under_letters(&self, side: Float) -> f32 {
        self.list.iter().filter(|f| f.letter && f.side == side).map(|f| f.bottom).fold(f32::MIN, f32::max)
    }

    /// Miejsce dla pudełka, które nie może zachodzić na elementy pływające. Te bez szerokości nie zawadzają.
    /// Prawy brzeg leży przed lewym, gdy marginesy nie mieszczą się obok elementu pływającego.
    fn room(&self, y: f32, h: f32, left: f32, right: f32) -> (f32, f32) {
        self.free(|f| f.right > f.left, y, h, left, right)
    }

    /// Wolny pas między elementami pływającymi na wysokości `y..y + h`.
    pub fn band(&self, y: f32, h: f32, left: f32, right: f32) -> (f32, f32) {
        let (left, right) = self.free(|_| true, y, h, left, right);
        (left, right.max(left))
    }

    fn free(&self, counts: impl Fn(&FloatRect) -> bool, y: f32, h: f32, mut left: f32, mut right: f32) -> (f32, f32) {
        self.ask(y);
        for f in self.list.iter().filter(|f| counts(f) && f.meets(y, h)) {
            match f.side {
                Float::Left => left = left.max(f.right),
                _ => right = right.min(f.left),
            }
        }
        (left, right)
    }

    /// Wolny pas dla wiersza, który może wejść na elementy pływające z `shape-outside`.
    pub fn wrap(&self, y: f32, h: f32, left: f32, right: f32) -> (f32, f32) {
        if !self.shaped(y, h) {
            return self.band(y, h, left, right);
        }
        self.ask(y);
        let (mut l, mut r) = (left, right);
        for f in self.list.iter().filter(|f| f.meets(y, h)) {
            let edge = match &f.shape {
                None => Some(if f.side == Float::Left { f.right } else { f.left }),
                Some(s) => s.reach(y, h, f.side).map(|x| x.clamp(f.left, f.right.max(f.left))),
            };
            match (edge, f.side) {
                (None, _) => {}
                (Some(x), Float::Left) => l = l.max(x),
                (Some(x), _) => r = r.min(x),
            }
        }
        (l, r.max(l))
    }

    /// Whether a line at this height stands next to a float with `shape-outside`.
    pub fn shaped(&self, y: f32, h: f32) -> bool {
        self.list.iter().any(|f| f.shape.is_some() && f.meets(y, h))
    }

    /// Następna wysokość, na której wiersz może mieć więcej miejsca. Wzdłuż kształtu schodzi się po pikselu.
    pub fn next_room(&self, y: f32) -> Option<f32> {
        let next = self.next_edge(y)?;
        let shaped = self.list.iter().any(|f| f.shape.is_some() && f.top <= y && f.bottom > y);
        Some(if shaped { next.min(y + 1.0) } else { next })
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Zapomina elementy dodane po pierwszych `n`.
    pub fn truncate(&mut self, n: usize) {
        self.list.truncate(n);
    }

    /// Najbliższy dolny brzeg elementu pływającego poniżej `y`.
    pub fn next_edge(&self, y: f32) -> Option<f32> {
        self.ask(y);
        self.list.iter().map(|f| f.bottom).filter(|b| *b > y + TICK).reduce(f32::min)
    }

    /// The bottom of the floats that `clear` avoids. It matters to what would otherwise stand at `y`.
    pub(crate) fn clear(&self, clear: Clear, y: f32) -> f32 {
        self.ask(y);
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

/// Margins that meet, already worked out for boxes with children. Without this each depth of a page would go through
/// everything under it once more, and thousands of nested boxes would stop the browser.
#[derive(Default)]
pub(crate) struct Struts {
    /// What is above a box, and the width it was worked out for when it depends on that.
    top: FastMap<Id, (Sight, Option<u32>, (Strut, bool))>,
    /// What the children of a laid out box leave under it, and whether they are all flat.
    bottom: FastMap<Id, (Sight, Strut)>,
    flat: FastMap<Id, (u32, bool)>,
    /// The number of the present content of `apart`: 0 when it is empty.
    apart: u32,
    numbers: u32,
    /// Grows when laid out boxes change in another way than by a new layout.
    pub age: u32,
    /// How many boxes were looked at.
    pub steps: Cell<usize>,
}

/// What margins depend on besides the boxes: `apart` or the age, and the elements across all columns.
type Sight = (u32, bool, usize);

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
    distribute(align, free, 1, false).0
}

impl Layout<'_> {
    // --- Układanie ---

    /// Czy pudełko tworzy własny kontekst: nie łączy marginesów i zamyka w sobie elementy pływające.
    pub(crate) fn isolates(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        let s = &b.style;
        !matches!(b.kind, Kind::Block | Kind::Lines)
            || b.item
            || s.scrolls() && id != self.tree.page()
            || s.float != Float::None
            || matches!(s.position, Position::Absolute | Position::Fixed)
            || matches!(s.display, Display::FlowRoot | Display::InlineBlock)
            || s.rare.container_type != ContainerType::Normal
            || b.widget != Widget::None
            || s.align_content != Align::Normal
            || s.rare.contain.layout
            || s.rare.contain.paint
            || s.rare.column_span_all
            || self.is_columns(id)
            || self.clamps(id)
            || id == self.tree.root
    }

    /// Układa pudełko o znanej szerokości. `floats` i `origin` dotyczą zawartości zwykłego przepływu.
    /// A box already laid out for the same room keeps its content.
    pub(crate) fn layout(&mut self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, forced_h: Option<f32>, outer: Option<(&mut Floats, (f32, f32))>) {
        let mut outer = outer.filter(|_| !self.isolates(id));
        let room = self.setting(id, base_w, base_h, w, forced_h, outer.is_some());
        let key = |outer: &Option<(&mut Floats, (f32, f32))>, reach: f32| {
            let around = outer.as_ref().map_or(Some(0), |(f, at)| f.around(at.1 - reach, *at));
            room.zip(around).map_or(0, hash)
        };
        let b = &self.tree.boxes[id];
        if b.key != 0 && b.key == key(&outer, b.reach) {
            let (asked, missed, reach) = (b.asked, b.missed, b.reach);
            self.heights.vague = None;
            self.heights.asked.set(self.heights.asked.get() || asked);
            self.heights.missed.set(self.heights.missed.get() || missed);
            self.set_edges(id, base_w);
            if let Some((floats, at)) = &mut outer {
                floats.ask(at.1 - reach);
                if self.tree.boxes[id].leaks {
                    self.leave_floats(id, floats, *at);
                }
            }
            return;
        }
        let above = (self.heights.asked.replace(false), self.heights.missed.replace(false));
        let (parts, mark) = (self.parts, outer.as_ref().map_or(0, |o| o.0.len()));
        let top = outer.as_ref().and_then(|o| o.0.top.take());
        self.forget_place(id);
        self.lay(id, base_w, base_h, w, forced_h, outer.as_mut().map(|o| (&mut *o.0, o.1)));
        let (mut reach, mut leaks, mut plain) = (0.0, 0, true);
        if let Some((floats, at)) = &outer {
            reach = floats.top.get().map_or(0.0, |t| (at.1 - t).max(0.0));
            top.into_iter().for_each(|t| floats.ask(t));
            leaks = floats.len() - mark;
            // Floats moved after they were placed can't be put back from their boxes.
            plain = leaks == 0 || self.leaked(id).is_some_and(|l| l.len() == leaks);
        }
        // The floats that were there before decide, not those from the inside.
        let around = match &mut outer {
            None => Some(0),
            Some((f, at)) => {
                let inner = f.list.split_off(mark);
                let around = f.around(at.1 - reach, *at);
                f.list.extend(inner);
                around
            }
        };
        let known = room.zip(around).filter(|_| plain && self.parts == parts).map_or(0, hash);
        let b = &mut self.tree.boxes[id];
        (b.key, b.reach, b.leaks) = (known, reach, leaks > 0);
        (b.asked, b.missed) = (self.heights.asked.get(), self.heights.missed.get());
        self.heights.asked.set(above.0 || b.asked);
        self.heights.missed.set(above.1 || b.missed);
    }

    /// Everything around a box that decides about its layout, except floats. `None` when it also depends on something else.
    fn setting(&self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, h: Option<f32>, open: bool) -> Option<(Room, bool, bool)> {
        let b = &self.tree.boxes[id];
        let known = self.trim || self.heights.roof.is_some() || self.heights.known.is_some_and(|k| k.0 == id) || self.clamp.is_some();
        let part = matches!(b.kind, Kind::Cell { .. } | Kind::Replaced) || b.item && b.captioned || self.grids.shares(id);
        let tree = &self.tree;
        let sought = self.flows.cut && b.free && self.origins.get(id).is_some();
        if known || part || sought || tree.vertical || tree.annotated || !tree.leads.is_empty() || self.flows.inside || self.flows.span.is_some() {
            return None;
        }
        Some((self.trial(id, base_w, base_h, w, h), open, self.isolates(id)))
    }

    /// Prepares a taken over box for a new layout. The places it holds are no longer relative to anything.
    fn forget_place(&mut self, id: Id) {
        self.origins.forget(id);
        for i in 0..self.tree.boxes[id].children.len() {
            let c = self.tree.boxes[id].children[i];
            // Not every parent tells all its children where they stand.
            if self.origins.get(c).is_some() {
                self.tree.boxes[c].detach();
                self.tree.trimmed.remove(&c);
                self.tree.notes.anchors.remove(&c);
                self.tree.notes.leans.remove(&c);
            }
            // Nobody lays these out.
            if matches!(self.tree.boxes[c].kind, Kind::Row | Kind::RowGroup | Kind::Column { .. } | Kind::Inline) {
                self.forget_place(c);
            }
        }
    }

    /// Floats that a box leaves to its surroundings. `None` when their boxes don't tell where they were placed.
    fn leaked(&self, id: Id) -> Option<Vec<Id>> {
        let b = &self.tree.boxes[id];
        let mut out = Vec::new();
        let mut stack: Vec<Id> = b.children.iter().rev().copied().collect();
        while let Some(c) = stack.pop() {
            let b = &self.tree.boxes[c];
            if self.tree.is_float(c) && !self.tree.is_out_of_flow(c) {
                if b.style.position != Position::Static || b.style.rare.shape_outside.is_some() {
                    return None;
                }
                out.push(c);
            } else if b.kind == Kind::Inline {
                if b.style.position != Position::Static {
                    return None;
                }
                stack.extend(b.children.iter().rev());
            } else if matches!(b.kind, Kind::Block | Kind::Lines) && !self.tree.is_out_of_flow(c) && !self.isolates(c) {
                if b.style.position != Position::Static {
                    return None;
                }
                stack.extend(b.children.iter().rev());
            }
        }
        Some(out)
    }

    /// Puts back the floats that come out of a box whose content stays. `at` is its corner among the floats.
    fn leave_floats(&self, id: Id, floats: &mut Floats, at: (f32, f32)) {
        for c in self.leaked(id).unwrap_or_default() {
            let place = self.place_in(id, c);
            let b = &self.tree.boxes[c];
            let (left, top) = (at.0 + place.0 - b.margin.left, at.1 + place.1 - b.margin.top);
            floats.list.push(FloatRect { left, right: left + b.w + b.margin.h(), top, bottom: top + b.h + b.margin.v(), side: b.style.float, letter: b.style.rare.letter[1] > 0.0, shape: None });
        }
    }

    /// Where a float from the inside stands relative to the box `id`.
    fn place_in(&self, id: Id, float: Id) -> (f32, f32) {
        if let Some(o) = self.origins.get(id) {
            let b = &self.tree.boxes[float];
            return (b.x - o.0, b.y - o.1);
        }
        fn path(l: &Layout, at: Id, to: Id) -> Option<(f32, f32)> {
            l.tree.boxes[at].children.iter().find_map(|&c| {
                let b = &l.tree.boxes[c];
                if c == to {
                    return Some((b.x, b.y));
                }
                if b.kind == Kind::Inline {
                    return path(l, c, to);
                }
                path(l, c, to)?;
                let p = l.place_in(c, to);
                Some((b.x + p.0, b.y + p.1))
            })
        }
        path(self, id, float).unwrap_or_default()
    }

    fn lay(&mut self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, forced_h: Option<f32>, outer: Option<(&mut Floats, (f32, f32))>) {
        self.tree.laid += 1;
        self.forget_struts(id);
        self.tree.boxes[id].placed = false;
        let trim = std::mem::take(&mut self.trim);
        self.set_edges(id, base_w);
        let b = &self.tree.boxes[id];
        let (border, padding, kind) = (b.border, b.padding, b.kind.clone());
        let extra_v = border.v() + padding.v();
        let base_h = self.turned_base(id, base_h);
        let inner_w = (w - border.h() - padding.h()).max(0.0);
        // Wysokość komórki to tylko minimum dla wiersza, dlatego uwzględnia ją dopiero tabela, a tutaj służy procentom.
        // Treść pisana w innym kierunku dostałaby ją jako miejsce na wiersze.
        let cell = matches!(kind, Kind::Cell { .. });
        let mut h = forced_h.or_else(|| self.specified_height(id, base_h).filter(|_| !cell || self.cell_turn(id).is_none()));
        let mut grows = false;
        let ratio = !matches!(kind, Kind::Replaced | Kind::Cell { .. } | Kind::Row | Kind::RowGroup) && self.tree.boxes[id].style.aspect_ratio.is_some_and(|r| r.value().is_some());
        if h.is_none() && ratio {
            let s = &self.tree.boxes[id].style;
            // Jak w Chrome: wysokość w procentach nieznanego rodzica to wciąż nie `auto`, więc treść jej nie powiększa.
            grows = kind != Kind::Table && !matches!(s.height, Size::Len(_)) && s.min_height == Size::Auto && !s.scrolls();
            h = self.ratio_height(id, w);
        }
        let mut h = h.map(|h| if forced_h.is_some() { h } else { self.clamp_height(id, h, base_h) });
        if let (true, Kind::Turn(Turn { swap: true, .. }), Some(tall)) = (grows, &kind, h) {
            // W poprzek otoczenia wysokość to długość wierszy, więc najmniejszą treść trzeba znać przed układem.
            let inner = self.tree.boxes[id].children[0];
            let least = self.min_content(inner) + extra_v;
            h = Some(tall.max(self.clamp_height(id, least, base_h)));
        }
        let fixed = h.is_some();
        // Pudełko, które tylko grupuje treść, nie jest dla niej punktem odniesienia.
        let page = self.old_page(id);
        // Margines pierwszego dziecka wychodzi z pudełka i też zabiera miejsce w oknie.
        let around = if page { self.top_strut(id, base_w).0.value() + self.tree.boxes[id].margin.bottom } else { 0.0 };
        let inner_h = match h {
            Some(h) => Some((h - extra_v).max(0.0)),
            None if page => base_h.map(|h| (h - around - extra_v).max(0.0)),
            None if self.see_through(id) || self.old_through(id) => base_h,
            None => None,
        };
        // Najpierw widać, ile zajmuje sama treść, a dopiero potem dzieli się wysokość z proporcji.
        let s = &self.tree.boxes[id].style;
        // Kolumna, która się łamie, potrzebuje do tego wysokości od początku.
        let folds = s.flex_wrap != FlexWrap::Nowrap && matches!(s.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse);
        let split = grows && (kind == Kind::Grid || kind == Kind::Flex && !folds);
        let inner_h = inner_h.filter(|_| !split);
        // Siatka bez widocznej treści dzieli na wiersze rozmiar zastępczy.
        let stub = self.tree.boxes[id].style.rare.contain;
        let inner_h = inner_h.or_else(|| if stub.size && kind == Kind::Grid { self.tree.boxes[id].style.rare.contain_height.size } else { None });
        let vague = self.heights.vague.take() == Some(id) && matches!(kind, Kind::Lines | Kind::Block | Kind::Flex) && !self.is_columns(id);
        self.heights.shared = inner_h.filter(|_| vague && kind == Kind::Flex);
        let inner_h = inner_h.filter(|_| !vague);
        self.tree.boxes[id].w = w;
        if kind == Kind::Replaced {
            self.tree.boxes[id].h = if let Some(h) = forced_h { h } else { self.scaled(id, Some(w), Some(base_w), base_h).1 };
            return;
        }
        let isolated = outer.is_none();
        let mut own = Floats::default();
        // Element na wszystkie kolumny musi leżeć w tym samym kontekście co kontener, a całego pudełka nikt nie potnie.
        let above = (self.flows.span, self.flows.inside);
        if isolated || self.tree.boxes[id].style.anchors_fixed() {
            self.flows.span = None;
        }
        self.flows.inside &= !self.solid(id);
        let outside = std::mem::replace(&mut self.heights.base, inner_h);
        let clamp = if isolated { self.clamp.take() } else { None };
        self.heights.outer = base_h;
        // Ramka i nowy kontekst odcinają wolne miejsce, w które mogłyby wejść dopiski ruby.
        let trims = self.trims(id);
        self.trim = trims.0 || trim && border.top + padding.top == 0.0 && matches!(kind, Kind::Lines | Kind::Block);
        self.flows.room = padding.top + if outer.is_some() && border.top == 0.0 { self.flows.room } else { 0.0 };
        let packed = self.packed;
        self.packed |= packs(&kind);
        let within = self.heights.cell;
        self.heights.cell = cell || within && !fixed;
        let content = match kind {
            Kind::Flex => self.layout_flex(id, inner_w, inner_h),
            Kind::Grid => self.layout_grid(id, inner_w, inner_h),
            Kind::Ruby => self.layout_ruby(id, inner_w),
            Kind::Table => self.layout_table(id, inner_w, inner_h),
            Kind::Turn(t) => self.layout_turned(id, t, inner_w, inner_h, base_h),
            Kind::Lines | Kind::Block if self.clamps(id) => {
                let limit = self.heights.roof.take().unwrap_or_else(|| h.unwrap_or_else(|| self.limit_height(id, f32::INFINITY, base_h, None)) - extra_v);
                let lines = kind == Kind::Lines;
                let trim = self.trim;
                let content = self.layout_clamped(id, Some(limit).filter(|l| l.is_finite()), &mut |l| {
                    l.trim = trim;
                    // Elementy pływające nie powiększają takiego pudełka.
                    let floats = &mut Floats::default();
                    let content = if lines { l.layout_lines(id, inner_w, inner_h, floats, (0.0, 0.0)) } else { l.layout_blocks(id, inner_w, inner_h, floats, (0.0, 0.0)) };
                    if trims.1 { content - l.trim_end(id) } else { content }
                });
                if lines {
                    self.shift_lines(id, border.left + padding.left, border.top + padding.top);
                }
                content
            }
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
                let content = if trims.1 { content - self.trim_end(id) } else { content };
                let (rtl, marker) = (self.tree.boxes[id].style.rtl, &mut self.tree.boxes[id].marker);
                if let Some(m) = marker {
                    m.shift = if rtl { origin.0 + inner_w - right } else { left - origin.0 };
                }
                let content = match self.captioned(id).zip(forced_h) {
                    // Podpisy zachowują swoją wysokość, a resztę bierze tabela.
                    Some((t, h)) if h - extra_v > content + 0.01 => {
                        let (more, b) = (h - extra_v - content, &self.tree.boxes[t]);
                        let (y, at) = (b.y, (b.x, b.y));
                        self.layout_forced(t, inner_w, None, self.tree.boxes[t].w, Some(self.tree.boxes[t].h + more));
                        let kids = self.tree.boxes[id].children.clone();
                        for c in kids.into_iter().filter(|&c| c != t) {
                            let b = &mut self.tree.boxes[c];
                            b.y += if b.y > y { more } else { 0.0 };
                        }
                        (self.tree.boxes[t].x, self.tree.boxes[t].y) = at;
                        content + more
                    }
                    _ => content,
                };
                if isolated { content.max(own.bottom()) } else { content }
            }
            _ => 0.0,
        };
        (self.flows.span, self.flows.inside) = above;
        self.packed = packed;
        self.heights.cell = within;
        self.heights.base = outside;
        if isolated {
            self.clamp = clamp;
        }
        self.trim = false;
        self.flows.room = if border.bottom == 0.0 && matches!(kind, Kind::Lines | Kind::Block) { self.flows.room + padding.bottom } else { 0.0 };
        let content = if self.tree.boxes[id].style.rare.contain.size {
            let s = &self.tree.boxes[id].style;
            // Lista rozwijana ma wiersz także bez treści.
            let bare = if self.tree.boxes[id].widget == Widget::Select { s.line_height_px(self.fonts.metrics(&spec(s)).line_height()) } else { 0.0 };
            s.rare.contain_height.size.unwrap_or(bare)
        } else {
            content
        };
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
        // Tabela zawsze mieści swoje wiersze.
        let mut h = h.map(|h| if kind == Kind::Table || self.turned_table(id) { h.max(auto) } else { h });
        // Wysokość z proporcji nie może być mniejsza niż treść, chyba że autor na to pozwoli.
        if grows && let Some(own) = h {
            let tall = if auto > own + 0.01 { self.clamp_height(id, auto, base_h) } else { own };
            // We flex i siatce od wysokości zależy położenie elementów.
            if split {
                return self.lay(id, base_w, base_h, w, Some(tall), None);
            }
            h = Some(tall);
        }
        // `min-height: min-content` and the like are known only now.
        let limits = |s: &Style| matches!(s.height, Size::Len(_)) && [&s.min_height, &s.max_height].iter().any(|z| matches!(z, Size::MinContent | Size::MaxContent | Size::FitContent));
        if let Some(own) = h.filter(|_| forced_h.is_none() && !cell && limits(&self.tree.boxes[id].style)) {
            let tall = self.limit_height(id, self.specified_height(id, base_h).unwrap_or(own), base_h, Some(auto));
            if split && tall != own {
                return self.lay(id, base_w, base_h, w, Some(tall), None);
            }
            h = Some(tall);
        }
        let h = match h {
            _ if cell && forced_h.is_none() => auto,
            Some(h) => h,
            None => {
                let h = self.limit_height(id, auto, base_h, Some(auto));
                match base_h.filter(|_| page) {
                    Some(b) => h.max(b - around),
                    None if kind == Kind::Table => h.max(auto),
                    None => h,
                }
            }
        };
        // Margines ostatniego dziecka wychodzi z pudełka tylko wtedy, gdy o wysokości zdecydowała treść.
        self.tree.boxes[id].closed = fixed || (h - auto).abs() > 0.01;
        self.tree.boxes[id].h = h;
        self.center_control(id, content);
        let align = self.tree.boxes[id].style.align_content;
        if align != Align::Normal && matches!(kind, Kind::Lines | Kind::Block) && !self.is_columns(id) {
            let free = h - extra_v - content;
            let dy = align_block(align, if matches!(align, Align::UnsafeCenter | Align::UnsafeEnd) { free } else { free.max(0.0) });
            if self.flows.inside && dy != 0.0 {
                self.flows.aligned.insert(id, dy);
            }
            self.shift_lines(id, 0.0, dy);
            if kind == Kind::Block {
                self.tree.boxes[id].children.clone().into_iter().for_each(|c| self.tree.boxes[c].y += dy);
            }
        }
        let baseline = self.find_baseline(id);
        if self.is_columns(id) && !self.flows.inside {
            let last = self.last_line(id, true);
            self.tree.notes.bases.insert(id, (baseline, last));
        }
        let b = &mut self.tree.boxes[id];
        // Scrolled away content doesn't take the baseline out of the box.
        b.baseline = if b.style.scrolls() { baseline.map(|v| v.clamp(0.0, b.h.max(0.0))) } else { baseline };
    }

    /// A list has room for its longest option, so choosing doesn't change its size.
    pub(crate) fn select_width(&self, id: Id) -> f32 {
        let (b, doc, fonts) = (&self.tree.boxes[id], self.doc, self.fonts);
        // Element, który pisze inaczej niż otoczenie, ma swój kierunek pisma dopiero w środku.
        let style = b.children.first().filter(|_| matches!(b.kind, Kind::Turn(_))).map_or(&b.style, |&c| &self.tree.boxes[c].style);
        let widths = b.node.into_iter().filter(|_| !style.rare.contain.size).flat_map(|n| doc.options(n)).map(|o| fonts.width(&doc.label(o), &spec(style)));
        widths.fold(0.0, f32::max).ceil()
    }

    /// Wiersz pola tekstowego nie jest niższy niż `normal`, a systemowa lista rozwijana zawsze ma taki.
    pub(crate) fn keep_line_heights(&mut self, from: Id) {
        (from..self.tree.boxes.len()).filter(|&i| matches!(self.tree.boxes[i].widget, Widget::Field { .. } | Widget::Select)).collect::<Vec<_>>().into_iter().for_each(|i| self.keep_line_height(i));
    }

    fn keep_line_height(&mut self, id: Id) {
        let b = &self.tree.boxes[id];
        let (field, list) = (matches!(b.widget, Widget::Field { .. }), b.widget == Widget::Select && b.style.native);
        if !(field || list) || b.style.line_height == LineHeight::Normal {
            return;
        }
        let normal = self.fonts.metrics(&spec(&b.style)).line_height();
        if list || b.style.line_height_px(normal) < normal {
            Rc::make_mut(&mut self.tree.boxes[id].style).line_height = LineHeight::Normal;
        }
    }

    /// Szerokość i wysokość treści kontrolki. Zero znaczy, że zwykły układ policzy ją lepiej.
    pub(crate) fn control_size(&self, id: Id) -> Option<(f32, f32)> {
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
                let pattern = b.node.and_then(|n| self.doc.date_pattern(n)).unwrap_or_default();
                let width = |s: &str| self.fonts.width(s, &spec);
                let digits: String = pattern.chars().map(|c| if c.is_alphabetic() { '0' } else { c }).collect();
                (width(pattern).max(width(&digits)) + b.style.font_size + 25.0 * b.style.rare.zoomed, 0.0)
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
            // The parts that the page has styled give the height themselves.
            Widget::Range { .. } if self.tree.slider_thumb(id).is_some() => (129.0 * b.style.rare.zoomed, 0.0),
            Widget::Range { .. } => (129.0 * b.style.rare.zoomed, 16.0 * b.style.rare.zoomed),
            // 13 px razem z ramką, tak jak w arkuszu przeglądarki.
            Widget::Check { .. } => {
                let side = 13.0 * b.style.rare.zoomed;
                ((side - b.border.h() - b.padding.h()).max(0.0), (side - b.border.v() - b.padding.v()).max(0.0))
            }
            _ => return None,
        })
    }

    /// Przycisk i pole tekstowe trzymają treść w pionie pośrodku.
    fn center_control(&mut self, id: Id, content: f32) {
        let b = &self.tree.boxes[id];
        let centered = matches!(b.widget, Widget::Field { .. } | Widget::File | Widget::Button | Widget::Select);
        let free = b.h - b.border.v() - b.padding.v() - content;
        // A line taller than its text field sticks out evenly at both ends, so that the text stays in the middle.
        if !centered || free <= 0.0 && !matches!(b.widget, Widget::Field { .. }) {
            return;
        }
        match b.kind {
            Kind::Lines => self.shift_lines(id, 0.0, free / 2.0),
            Kind::Block => {
                if self.flows.inside {
                    self.flows.aligned.insert(id, free / 2.0);
                }
                let inside: Vec<Id> = b.children.iter().copied().filter(|&c| !self.tree.is_out_of_flow(c)).collect();
                inside.into_iter().for_each(|c| self.tree.boxes[c].y += free / 2.0);
            }
            _ => {}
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
                    let y = if last { self.last_line(c, true) } else { own.baseline };
                    y.map(|v| out.entry(port).and_modify(|o| if last { *o = o.max(v + dy + own.y) }).or_insert(v + dy + own.y));
                }
            }
        }
    }

    /// Linia bazowa ostatniego wiersza: na niej stoi `inline-block`. Taki element (`inline`) bierze z flexa i siatki
    /// pierwszą linię, a wyrównanie `last baseline` ostatnią.
    pub(crate) fn last_line(&self, id: Id, inline: bool) -> Option<f32> {
        self.last_line_from(id, inline, self.origins.get(id).map(|o| o.1))
    }

    /// `top` is where the box stood on the page if its content still has places from there.
    pub(crate) fn last_line_from(&self, id: Id, inline: bool, top: Option<f32>) -> Option<f32> {
        let b = &self.tree.boxes[id];
        if b.style.rare.contain.layout {
            return None;
        }
        if let Some(l) = b.lines.last() {
            return l.baseline().map(|v| v - top.unwrap_or(0.0));
        }
        if b.clamped {
            return None;
        }
        match b.kind {
            Kind::Turn(t) => self.turned_baseline(b, t, self.last_line(b.children[0], inline)),
            _ if self.is_columns(id) => {
                if top.is_some() {
                    return self.tree.notes.bases.get(&id).and_then(|b| b.1);
                }
                let mut found = HashMap::new();
                self.column_baselines(id, (0, 0.0), true, &mut found);
                found.into_values().max_by(f32::total_cmp)
            }
            Kind::Grid | Kind::Flex if !inline => self.tree.notes.bases.get(&id).and_then(|b| b.1),
            // Jak w Chrome: tabela w środku się nie liczy.
            Kind::Table => None,
            Kind::Block | Kind::Lines => {
                let flow = b.children.iter().rev().filter(|&&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c));
                let line = |c: Id| {
                    let b = &self.tree.boxes[c];
                    // A block with its own scrolling counts as one piece, down to its margin.
                    let piece = inline && matches!(b.kind, Kind::Block | Kind::Lines) && b.style.scrolls();
                    // The old place includes the shift of `position: relative`, which moves no baselines.
                    let shift = || self.tree.notes.shifts.get(&c).copied().unwrap_or_else(|| self.relative_shift(c, (0.0, None, false)).1);
                    let at = top.map_or(b.y, |t| b.y - t - shift());
                    let v = if piece { Some(b.h + b.margin.bottom) } else { self.last_line_from(c, inline, top.map_or_else(|| self.origins.get(c).map(|o| o.1), |_| Some(b.y))) };
                    v.map(|v| v + at)
                };
                flow.copied().find_map(line)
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
        if b.kind == Kind::Table {
            return self.table_baseline(id);
        }
        if matches!(b.kind, Kind::Grid | Kind::Flex) {
            return self.tree.notes.bases.get(&id).and_then(|b| b.0);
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

    /// The margins that join the top margin of a box, and whether the box is empty, so that it lets them through downwards.
    /// The bottom margin of an empty box itself is not in it.
    pub(crate) fn top_strut(&self, id: Id, base: f32) -> (Strut, bool) {
        self.strut_above(id, base).0
    }

    /// `top_strut`, and whether it depends on `base`.
    fn strut_above(&self, id: Id, base: f32) -> ((Strut, bool), bool) {
        let sight = {
            let known = self.struts.borrow();
            known.steps.set(known.steps.get() + 1);
            let sight = self.sight(known.apart);
            if let Some(&(_, room, got)) = known.top.get(&id).filter(|k| k.0 == sight && k.1.is_none_or(|w| w == base.to_bits())) {
                return (got, room.is_some());
            }
            sight
        };
        let (border, padding, margin) = self.edges(id, base);
        let mut strut = Strut::of(margin.top);
        let b = &self.tree.boxes[id];
        let s = &b.style;
        let mut scaled = percent(&s.margin_top) || s.padding_top.has_percent();
        if border.top + padding.top > 0.0 || self.isolates(id) {
            return ((strut, false), scaled);
        }
        scaled |= s.padding_bottom.has_percent();
        let spanner = |c: Id| self.spanner(c) && !s.anchors_fixed();
        // Percentages in the margins of children count from the width of this box, worked out as the layout will do it.
        let sides = border.h() + padding.h();
        let given = |z: &Size| if let Size::Len(l) = z { l.resolve_opt(Some(base)).map(|v| if s.border_box { v - sides } else { v }) } else { None };
        let room = given(&s.width).unwrap_or_else(|| (base - margin.h()).max(0.0) - border.h() - padding.h());
        let room = given(&s.max_width).map_or(room, |max| room.min(max));
        let room = given(&s.min_width).map_or(room, |min| room.max(min)).max(0.0);
        let mut inside = None;
        for &c in b.children.iter().filter(|_| b.kind == Kind::Block) {
            if self.tree.is_out_of_flow(c) || self.tree.is_float(c) {
                continue;
            }
            if self.apart.contains(&c) || spanner(c) {
                inside = Some(false);
                break;
            }
            let ((inner, empty), deep) = self.strut_above(c, room);
            strut = strut.join(inner);
            scaled |= deep;
            inside = Some(empty);
            if !empty {
                break;
            }
            scaled |= percent(&self.tree.boxes[c].style.margin_bottom);
            strut = strut.join(Strut::of(self.edges(c, room).2.bottom));
        }
        let flat = |s: &Size| matches!(s, Size::Auto) || *s == Size::Len(rf_css::Len::ZERO);
        let empty = || border.bottom + padding.bottom == 0.0 && b.marker.is_none() && flat(&s.height) && flat(&s.min_height) && s.aspect_ratio.is_none();
        let got = (strut, inside != Some(false) && empty() && (b.kind == Kind::Block || self.hollow(id)));
        if inside.is_some() {
            self.struts.borrow_mut().top.insert(id, (sight, scaled.then_some(base.to_bits()), got));
        }
        (got, scaled)
    }

    fn sight(&self, number: u32) -> Sight {
        (number, self.flows.span.is_some(), self.flows.spanners.len())
    }

    /// The content of a box is about to change, so what its children leave under it no longer holds.
    pub(crate) fn forget_struts(&mut self, id: Id) {
        let known = self.struts.get_mut();
        known.bottom.remove(&id);
        known.flat.remove(&id);
    }

    /// Czy treść śródliniowa nie utworzy żadnego wiersza.
    fn hollow(&self, id: Id) -> bool {
        self.tree.boxes[id].children.iter().all(|&c| {
            let b = &self.tree.boxes[c];
            self.tree.is_out_of_flow(c)
                || self.tree.is_float(c)
                || match &b.kind {
                    Kind::Text(t) => t.is_empty() || self.tree.is_blank_text(c),
                    Kind::Inline => {
                        let e = self.edges(c, 0.0);
                        [e.0, e.1, e.2].iter().all(|e| e.left == 0.0 && e.right == 0.0) && self.hollow(c)
                    }
                    _ => false,
                }
        })
    }

    /// Margines nad pudełkiem, które zaczyna nową kolumnę, i pod ostatnim pudełkiem kontenera.
    pub(crate) fn margin_above(&self, id: Id, base: f32) -> f32 {
        self.top_strut(id, base).0.value()
    }

    pub(crate) fn margin_below(&self, id: Id) -> f32 {
        self.bottom_strut(id).value()
    }

    /// Whether a laid out box is empty, so its margins join each other and those next to it.
    fn flat(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        if b.h != 0.0 || self.isolates(id) || !b.lines.is_empty() || b.kind != Kind::Block || b.children.is_empty() {
            return b.h == 0.0 && !self.isolates(id) && b.lines.is_empty();
        }
        let age = {
            let known = self.struts.borrow();
            known.steps.set(known.steps.get() + 1);
            if let Some(k) = known.flat.get(&id).filter(|k| k.0 == known.age) {
                return k.1;
            }
            known.age
        };
        // A low box can have a line in it, or a context of its own, which only stick out of it.
        let inner = |&&c: &&Id| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c) && !self.tree.boxes[c].clamped;
        let flat = b.children.iter().filter(inner).all(|&c| self.flat(c));
        self.struts.borrow_mut().flat.insert(id, (age, flat));
        flat
    }

    /// Pierwsze pudełko `id` ma mieć margines osobny od marginesu rodzica.
    fn part(&mut self, id: Id) {
        if self.apart.insert(id) {
            self.parted = true;
            let known = self.struts.get_mut();
            known.numbers += 1;
            known.apart = known.numbers;
        }
        self.parts += 1;
    }

    /// The margins that join the bottom margin of a laid out box.
    pub(crate) fn bottom_strut(&self, id: Id) -> Strut {
        let b = &self.tree.boxes[id];
        let own = Strut::of(b.margin.bottom);
        if b.border.bottom + b.padding.bottom > 0.0 || self.isolates(id) || b.kind != Kind::Block || b.closed || b.children.is_empty() {
            return own;
        }
        let sight = {
            let known = self.struts.borrow();
            known.steps.set(known.steps.get() + 1);
            let sight = self.sight(known.age);
            if let Some(k) = known.bottom.get(&id).filter(|k| k.0 == sight) {
                return own.join(k.1);
            }
            sight
        };
        let mut strut = Strut::default();
        for &c in b.children.iter().rev() {
            if self.tree.is_out_of_flow(c) || self.tree.is_float(c) || self.tree.boxes[c].clamped {
                continue;
            }
            if self.spanner(c) && !b.style.anchors_fixed() {
                break;
            }
            let empty = self.flat(c);
            if empty && self.tree.boxes[c].cleared {
                strut = Strut::default();
                break;
            }
            strut = strut.join(self.bottom_strut(c));
            if !empty {
                break;
            }
            strut = strut.join(Strut::of(self.tree.boxes[c].margin.top));
        }
        self.struts.borrow_mut().bottom.insert(id, (sight, strut));
        own.join(strut)
    }

    /// Układa dzieci blokowe jedno pod drugim. Zwraca wysokość treści.
    pub(crate) fn layout_blocks(&mut self, id: Id, width: f32, height: Option<f32>, floats: &mut Floats, origin: (f32, f32)) -> f32 {
        let b = &self.tree.boxes[id];
        let (off_x, off_y) = (b.border.left + b.padding.left, b.border.top + b.padding.top);
        let top_collapses = off_y == 0.0 && !self.isolates(id) && b.kind == Kind::Block;
        let (text_align, rtl) = (b.style.text_align, b.style.rtl);
        let center = text_align == TextAlign::WebkitCenter;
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
        let children = self.tree.boxes[id].children.clone();
        let mut trim = std::mem::take(&mut self.trim);
        // Punkty ucięcia leżą między kolejnymi pudełkami w przepływie, przed tym, co wyjęte z przepływu.
        let last = if self.clamp.is_some() { children.iter().rposition(|&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c)) } else { None };
        let mut follows = false;
        // Stan sprzed ukrytych pudełek: liczymy dalej tylko ich położenie.
        let mut kept = None;
        // Puste pudełko odsunięte przez `clear` trzyma marginesy pod sobą wewnątrz rodzica.
        let mut held = false;
        for (i, c) in children.into_iter().enumerate() {
            if legend == Some(c) {
                continue;
            }
            if self.clamp.is_some() {
                if std::mem::take(&mut follows) && last.is_some_and(|l| i <= l) {
                    self.clamp_point();
                }
                if self.clamped() {
                    kept.get_or_insert((y, pending, first, room));
                    if !self.tree.is_out_of_flow(c) {
                        self.suppress(c);
                    }
                }
            }
            if self.tree.is_out_of_flow(c) {
                let b = &mut self.tree.boxes[c];
                (b.x, b.y) = (off_x + if rtl { width } else { 0.0 }, off_y + y + if first && top_collapses { 0.0 } else { pending.value() });
                if !b.style.was_block {
                    // Element śródliniowy stoi tam, gdzie zaczynałby się jego wiersz.
                    let (l, r) = floats.band(origin.1 + y + pending.value(), 1.0, origin.0, origin.0 + width);
                    let at = match text_align {
                        TextAlign::Center | TextAlign::WebkitCenter => 0.5,
                        TextAlign::Right => 1.0,
                        TextAlign::Left => 0.0,
                        TextAlign::End => if rtl { 0.0 } else { 1.0 },
                        _ => if rtl { 1.0 } else { 0.0 },
                    };
                    self.tree.boxes[c].x = off_x + l - origin.0 + (r - l) * at;
                }
                let level = !self.tree.boxes[c].style.was_block;
                if self.lean(id, c, if level { None } else { Some((width, 0.0)) }, rtl) {
                    self.tree.boxes[c].x = off_x;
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
            let clear = floats.clear(self.tree.boxes[c].style.clear, f32::INFINITY) - origin.1;
            let auto = auto_margins(&self.tree.boxes[c].style);
            let margin = self.tree.boxes[c].margin;
            let isolated = self.isolates(c);
            // Szerokość tych pudełek wynika z treści, a nie z wolnego miejsca.
            let table = matches!(self.tree.boxes[c].kind, Kind::Table | Kind::Turn(Turn { swap: true, .. }));
            // Marginesy pudełka mogą zachodzić na element pływający, a ono samo nie. Tabelę treść może rozepchnąć ponad podaną szerokość.
            let from = origin.1 + y + pending.value().min(0.0) + margin.top.min(0.0);
            let beside = isolated && floats.list.iter().any(|f| f.bottom > from);
            self.measure_turned(c, height);
            // `justify-self` also aligns blocks. Such a block hugs its content, unless it is to be stretched.
            let justify = match self.tree.boxes[c].node {
                Some(_) => crate::grid::justified(&self.tree.boxes[c].style, &self.tree.boxes[id].style),
                None => Align::Normal,
            };
            let placed = !matches!(justify, Align::Auto | Align::Normal | Align::Stretch);
            // Szerokość, która nie zależy od wolnego miejsca.
            let fixed = if self.tree.boxes[c].kind == Kind::Replaced {
                Some(self.replaced_size(c, Some(width), height).0)
            } else {
                let own = if beside && self.tree.boxes[c].style.width == Size::Stretch { None } else { self.specified_width(c, width) };
                // Kontrolka z `width: auto` obejmuje swoją treść także jako blok.
                let hugs = (placed || self.squeezes(c) && justify != Align::Stretch) && self.tree.boxes[c].style.width == Size::Auto;
                own.or_else(|| self.width_from_ratio(c, height)).or_else(|| hugs.then(|| self.fit_content(c, width - margin.h()))).map(|w| self.clamp_width(c, w, width))
            };
            let least = if table && beside { self.min_content(c) } else { 0.0 };
            let need = fixed.unwrap_or_else(|| self.clamp_width(c, 0.0, width)).max(least);
            // Ujemny margines to najmniejsza szerokość pudełka z `width: auto`, a miejsce na nią liczy się w samym rodzicu.
            let pulled = if fixed.is_none() { -margin.h() } else { 0.0 };
            let sides = (origin.0 + margin.left, origin.0 + width - margin.right);
            let mark = floats.len();
            // Ustalenia z poprzedniego układu, np. przy innej szerokości, już nie obowiązują.
            let known = if first && top_collapses { None } else { Some((std::mem::take(&mut self.apart), self.parts, std::mem::take(&mut self.struts.get_mut().apart))) };
            let mut strut = pending.join(self.top_strut(c, width).0);
            // Miejsce i wysokość, na której musi się zmieścić, ustalone w poprzedniej próbie.
            let (mut from, mut tall) = (f32::NEG_INFINITY, 1.0f32);
            let (top, joined) = loop {
                if first && top_collapses && clear > y {
                    self.part(c);
                }
                let joined = first && top_collapses && !self.apart.contains(&c);
                self.parts += usize::from(first && top_collapses && !joined);
                // Margines albo odsunął już rodzica, albo przepadł, bo pudełko ma leżeć zaraz pod elementem pływającym.
                let natural = y + if first && top_collapses { 0.0 } else { strut.value() };
                if self.tree.boxes[c].style.clear != Clear::None {
                    floats.ask(origin.1 + natural);
                }
                self.tree.boxes[c].cleared = clear > natural;
                let mut top = natural.max(clear).max(from);
                let (mut left, mut avail) = (margin.left, width - margin.h());
                while beside {
                    let (mut l, mut r) = floats.room(origin.1 + top, tall, sides.0, sides.1);
                    if fixed.is_some() && need > r - l {
                        // Margines po stronie końca wiersza może się nie zmieścić.
                        let wide = if rtl { (sides.0.min(origin.0), sides.1) } else { (sides.0, sides.1.max(origin.0 + width)) };
                        (l, r) = floats.room(origin.1 + top, tall, wide.0, wide.1);
                    }
                    (left, avail) = (l - origin.0, r - l);
                    let inner = l.max(origin.0)..r.min(origin.0 + width);
                    let fits = need <= avail + 0.01 && (pulled <= 0.0 || pulled <= inner.end - inner.start + 0.01);
                    if fits || avail >= width - margin.h() {
                        break;
                    }
                    let Some(e) = floats.next_edge(origin.1 + top) else { break };
                    (top, tall) = (e - origin.1, 1.0);
                }
                if joined && top > natural {
                    self.part(c);
                    continue;
                }
                if self.flows.inside && top > natural {
                    self.flows.pushed.insert(c, off_y + natural);
                }
                let w = fixed.unwrap_or_else(|| {
                    let w = if table { self.fit_content(c, avail) } else { avail.max(0.0) };
                    self.clamp_width(c, w, width)
                });
                let free = avail - w;
                let x = left
                    + match (auto[3], auto[1]) {
                        (true, true) => free.max(0.0) / 2.0,
                        (true, false) => free.max(0.0),
                        (false, false) if placed => crate::flex::shift(crate::flex::stand(justify, rtl, false), 0.0, free, w, (-left, width)),
                        (false, false) if center && free > 0.0 => free / 2.0,
                        (false, false) if rtl => free,
                        _ => 0.0,
                    };
                self.flows.room = room + top - y;
                let lines = self.clamp.as_ref().map_or(0, |c| c.lines);
                self.trim = trim;
                let outside = std::mem::take(&mut self.parted);
                self.layout(c, width, height, w, None, Some((floats, (origin.0 + x, origin.1 + top))));
                let inside = std::mem::replace(&mut self.parted, outside);
                if joined {
                    self.parted |= inside;
                } else if inside {
                    let less = pending.join(self.top_strut(c, width).0);
                    if less != strut {
                        strut = less;
                        floats.truncate(mark);
                        continue;
                    }
                }
                let b = &mut self.tree.boxes[c];
                (b.x, b.y) = (off_x + x, off_y + top);
                if beside && b.h > tall {
                    // Niżej może być ciaśniej: pudełko musi się zmieścić na całej swojej wysokości.
                    let (l, r) = floats.room(origin.1 + top, b.h, sides.0, sides.1);
                    if r - l < avail - 0.01 && (fixed.is_none() || need > r - l || l > origin.0 + left + 0.01) {
                        (from, tall) = (top, b.h);
                        continue;
                    }
                }
                if let Some(l) = &mut self.clamp {
                    l.after &= !isolated && l.lines > lines;
                    follows = true;
                }
                break (top, joined);
            };
            if let Some(known) = known {
                (self.apart, self.parts, self.struts.get_mut().apart) = known;
            }
            let bottom = self.bottom_strut(c);
            if self.flat(c) {
                trim &= self.blank(c);
                held |= self.tree.boxes[c].cleared;
                if held {
                    y = top - strut.value();
                }
                first &= joined && !held;
                pending = strut.join(bottom);
                continue;
            }
            trim = false;
            held = false;
            y = top + self.tree.boxes[c].h;
            pending = bottom;
            room = self.flows.room;
            first = false;
        }
        (y, pending, first, room) = kept.unwrap_or((y, pending, first, room));
        let b = &self.tree.boxes[id];
        let bottom_collapses = !held && b.border.bottom + b.padding.bottom == 0.0 && !self.isolates(id) && b.kind == Kind::Block;
        let gap = if bottom_collapses || first && top_collapses { 0.0 } else { pending.value() };
        self.flows.room = room + gap;
        if gap == 0.0 { y } else { (y + gap).max(0.0) }
    }

    /// Notes how the box out of flow stands in its static position. `room` is the size of that place, unless the box
    /// can't be aligned there, and `rtl` tells whether it begins on the right. Returns whether it is aligned along lines.
    pub(crate) fn lean(&mut self, holder: Id, id: Id, room: Option<(f32, f32)>, rtl: bool) -> bool {
        let (own, outer) = (&self.tree.boxes[id].style, &self.tree.boxes[holder].style);
        let set = |a: Align| room.is_some() && !matches!(a, Align::Auto | Align::Normal | Align::Stretch);
        let (justify, align) = (justified(own, outer), own.align_self);
        let aligned = set(justify);
        let mirrored = rtl && !(aligned && matches!(justify, Align::Left | Align::Right));
        if aligned || mirrored || set(align) {
            let across = if aligned { stand(justify, false, mirrored) } else { stand(Align::Start, false, mirrored) };
            let down = if set(align) { stand(align, false, false) } else { (0.0, 0.0) };
            let (w, h) = room.unwrap_or_default();
            self.tree.notes.leans.insert(id, Lean { room: (if aligned { w } else { 0.0 }, h), part: (across, down) });
        }
        aligned
    }

    /// Układa pudełko o szerokości dopasowanej do treści: `inline-block` lub element pływający.
    pub(crate) fn layout_atomic(&mut self, id: Id, base_w: f32, base_h: Option<f32>) {
        self.set_edges(id, base_w);
        self.measure_turned(id, base_h);
        let w = self.within_height(base_h, |l| {
            if l.tree.boxes[id].kind == Kind::Replaced {
                return l.replaced_size(id, Some(base_w), base_h).0;
            }
            let margin = l.tree.boxes[id].margin.h();
            let w = l.specified_width(id, base_w).unwrap_or_else(|| l.fit_content(id, base_w - margin));
            l.clamp_width(id, w, base_w)
        });
        self.layout(id, base_w, base_h, w, None, None);
    }

    /// Ustawia element pływający najwyżej, jak się da, nie wyżej niż `top` (we współrzędnych kontekstu).
    pub(crate) fn place_float(&mut self, id: Id, floats: &mut Floats, origin: (f32, f32), width: f32, top: f32) {
        let b = &self.tree.boxes[id];
        let (w, h, side) = (b.w + b.margin.h(), b.h + b.margin.v(), b.style.float);
        let letter = b.style.rare.letter[1] > 0.0;
        // Floats stand under an initial letter, and the letter beside earlier floats, always at the first line.
        let least = if letter { f32::MIN } else { floats.list.iter().map(|f| f.top).fold(floats.under_letters(side), f32::max) };
        let mut y = top.max(floats.clear(b.style.clear, top)).max(least);
        let (left, right) = loop {
            let band = floats.band(y, h, origin.0, origin.0 + width);
            // Za szeroki dla całego rodzica trafia obok, o ile po tej stronie nic mu nie zabiera miejsca.
            let clear = |out: (f32, f32)| if side == Float::Left { band.0 == origin.0 && band.0 + w <= out.1 } else { band.1 == origin.0 + width && band.1 - w >= out.0 };
            if w <= band.1 - band.0 + 0.01 || clear(floats.band(y, h, f32::NEG_INFINITY, f32::INFINITY)) {
                break band;
            }
            match floats.next_edge(y) {
                Some(e) => y = e,
                None => break band,
            }
        };
        let x = if side == Float::Left { left } else { right - w };
        let shape = self.contour(id, (x, y), width);
        if let Some(c) = &self.clamp {
            self.tree.trimmed.insert(id, c.owner);
        }
        floats.list.push(FloatRect { left: x, right: x + w, top: y, bottom: y + h, side, letter, shape });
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

    /// Czy układ pudełka zależy od czegoś więcej niż wymiary: od podziału na kolumny albo od ścieżek siatki wyżej.
    /// Wnętrze komórki tabela przesuwa jeszcze po ułożeniu.
    fn varies(&mut self, id: Id) -> bool {
        // A height only the parent knows, or a captioned table, which the parent also measures inside.
        let known = self.trim || self.heights.roof.is_some() || self.heights.known.is_some_and(|k| k.0 == id) || self.captioned(id).is_some();
        if known || self.tree.vertical || self.flows.inside || self.flows.span.is_some() || matches!(self.tree.boxes[id].kind, Kind::Cell { .. }) {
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

    /// The key under which trial layouts are remembered.
    fn trial(&self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, h: Option<f32>) -> Room {
        let bits = |v: Option<f32>| v.map_or(u32::MAX, f32::to_bits);
        // A flex column measures the content of an item as if it had no `height`.
        let free = self.tree.boxes[id].style.height == Size::Auto;
        let around = [self.heights.vague == Some(id), self.heights.cell, self.packed, free];
        [base_w.to_bits(), bits(base_h), w.to_bits(), bits(h), around.iter().fold(0, |n, &b| n << 1 | u32::from(b))]
    }

    /// `recall` for a parent who also reads the last baseline.
    pub(crate) fn recall_last(&mut self, id: Id, base_w: f32, w: f32) {
        let key = (id, self.trial(id, base_w, None, w, None));
        let known = self.tree.notes.lasts.get(&key).copied().filter(|_| !self.varies(id));
        self.recall(id, base_w, None, w, None, known.is_none());
        let last = known.unwrap_or_else(|| self.last_line(id, false));
        self.tree.notes.lasts.insert(key, last);
        self.memo.last = (id, last);
    }

    /// Lays the box out or recalls the result. With `inside` the content is guaranteed to be laid out for this room.
    pub(crate) fn recall(&mut self, id: Id, base_w: f32, base_h: Option<f32>, w: f32, h: Option<f32>, inside: bool) -> bool {
        if self.varies(id) {
            self.layout(id, base_w, base_h, w, h, None);
            return true;
        }
        let room = self.trial(id, base_w, base_h, w, h);
        let laid = self.setting(id, base_w, base_h, w, h, false).is_some_and(|r| self.tree.boxes[id].key == hash((r, 0u64)));
        let known = self.tree.notes.sizes.get(&(id, room)).copied().filter(|_| laid || !inside);
        let laid = laid || known.is_none();
        let known = known.unwrap_or_else(|| {
            // An earlier trial has overwritten the size of the box.
            self.tree.boxes[id].key = 0;
            let above = (self.heights.asked.replace(false), self.heights.missed.replace(false));
            self.layout(id, base_w, base_h, w, h, None);
            let b = &self.tree.boxes[id];
            let known = Known { h: b.h, baseline: b.baseline, asked: self.heights.asked.replace(above.0), missed: self.heights.missed.replace(above.1) };
            self.tree.notes.sizes.insert((id, room), known);
            known
        });
        self.heights.vague = None;
        self.heights.asked.set(self.heights.asked.get() || known.asked);
        self.heights.missed.set(self.heights.missed.get() || known.missed);
        self.set_edges(id, base_w);
        let b = &mut self.tree.boxes[id];
        (b.w, b.h, b.baseline) = (w, known.h, known.baseline);
        laid
    }

    // --- Ostatni przebieg: współrzędne strony i elementy pozycjonowane ---

    /// Zapamiętuje położenie elementu wyjętego z przepływu w polu treści kontenera flex albo grid.
    pub(crate) fn anchor(&mut self, owner: Id, id: Id, area: (Side, Side), content: (f32, f32, f32, f32), align: (Stand, Stand)) {
        self.tree.notes.anchors.insert(id, Anchor { owner, area, content, align });
    }

    /// Zamienia położenia względne na bezwzględne. `cb` to obszar odniesienia dla `position: absolute`.
    pub(crate) fn finish(&mut self, id: Id, parent: (f32, f32), cb: (f32, f32, f32, f32), positioned: bool) {
        // Element, którego obszar odniesienia leży w kolumnach, ułożyło już dzielenie.
        self.tree.notes.still.remove(&id);
        if self.tree.is_out_of_flow(id) && !self.flows.settled.contains_key(&id) {
            let b = &self.tree.boxes[id];
            self.tree.notes.still.insert(id, (b.x, b.y));
            let area = if self.tree.boxes[id].style.position == Position::Fixed { self.fixed.unwrap_or_else(|| self.window()) } else { cb };
            if self.waits(id) {
                return self.postpone(id, parent, area, cb, positioned);
            }
            self.layout_out_of_flow(id, parent, area, positioned);
        } else {
            let b = &mut self.tree.boxes[id];
            (b.x, b.y) = (b.x + parent.0, b.y + parent.1);
        }
        let shift = self.relative_shift(id, self.around);
        let s = &self.tree.boxes[id].style;
        if s.position == Position::Relative && [&s.top, &s.bottom].iter().any(|z| matches!(z, Size::Len(l) if l.has_percent())) {
            self.tree.notes.shifts.insert(id, shift.1);
        } else if !self.tree.notes.shifts.is_empty() {
            self.tree.notes.shifts.remove(&id);
        }
        let b = &mut self.tree.boxes[id];
        (b.x, b.y) = (b.x + shift.0, b.y + shift.1);
        self.finish_placed(id, cb);
    }

    /// Reszta przebiegu dla pudełka, którego róg ma już ostateczne współrzędne strony.
    pub(crate) fn finish_placed(&mut self, id: Id, cb: (f32, f32, f32, f32)) {
        let s = self.tree.boxes[id].style.clone();
        // Content that stayed as it was moves along with the box. Its places already include every shift inside.
        let kept = self.origins.get(id);
        self.origins.forget(id);
        let b = &mut self.tree.boxes[id];
        b.placed = true;
        let (x, y) = (b.x, b.y);
        let by = kept.map_or((x, y), |o| (x - o.0, y - o.1));
        let still = kept.is_some() && !b.free;
        if still && by == (0.0, 0.0) {
            return;
        }
        let mut lines = std::mem::take(&mut b.lines);
        let outer = self.around;
        let (mut moved, mut holders) = (HashMap::new(), HashMap::new());
        if b.kind == Kind::Lines && !still {
            self.around = self.relative_base(id, id, outer);
            self.inline_shifts(id, (0.0, 0.0), None, &mut moved, &mut holders);
        }
        for l in &mut lines {
            l.y += by.1;
            for f in &mut l.frags {
                if let Frag::Text { x: fx, y: fy, owner, .. } | Frag::Box { x: fx, y: fy, owner, .. } = f {
                    let (dx, dy) = moved.get(owner).copied().filter(|_| kept.is_none()).unwrap_or_default();
                    (*fx, *fy) = (*fx + by.0 + dx, *fy + by.1 + dy);
                }
            }
        }
        let b = &mut self.tree.boxes[id];
        b.lines = lines;
        let positioned = s.anchors();
        let own = (x + b.border.left, y + b.border.top, b.w - b.border.h(), b.h - b.border.v());
        let cb = if positioned { own } else { cb };
        let (fixed, from_end) = (self.fixed, self.from_end);
        if positioned {
            self.from_end = s.rtl;
        }
        if s.anchors_fixed() {
            self.fixed = Some(own);
        }
        let mut free = false;
        if b.kind == Kind::Lines {
            let mut kids = self.loose_children(id);
            kids.extend(self.tree.boxes[id].lines.iter().flat_map(|l| &l.frags).filter_map(|f| if let Frag::Atomic(a) = f { Some(*a) } else { None }));
            for c in kids {
                free |= self.tree.is_out_of_flow(c);
                let carried = kept.is_some() && self.carry(c, by);
                let (dx, dy) = moved.get(&c).copied().unwrap_or_default();
                // Element śródliniowy z `position: relative` też bywa punktem odniesienia. Pusty leży tam, gdzie jego dziecko.
                let area = holders.get(&c).map_or(cb, |&h| match self.inline_area(id, h) {
                    Some([(_, x0, y0), (_, x1, y1)]) => (x0, y0, x1 - x0, y1 - y0),
                    None if carried => (self.tree.boxes[c].x, self.tree.boxes[c].y, 0.0, 0.0),
                    None => (x + dx + self.tree.boxes[c].x, y + dy + self.tree.boxes[c].y, 0.0, 0.0),
                });
                if carried {
                    self.finish_placed(c, area);
                } else {
                    self.finish(c, (x + dx, y + dy), area, false);
                }
                free |= self.tree.boxes[c].free;
            }
        } else if let Kind::Turn(t) = b.kind {
            self.finish_turned(id, t, cb, positioned);
        } else {
            let positioned = positioned || self.turned.inner == Some(id);
            for c in self.tree.boxes[id].children.clone() {
                self.around = self.relative_base(id, c, outer);
                if kept.is_some() && self.carry(c, by) {
                    self.finish_placed(c, cb);
                } else {
                    self.finish(c, (x, y), cb, positioned);
                }
                free |= self.tree.boxes[c].free || self.tree.is_out_of_flow(c);
            }
        }
        self.tree.boxes[id].free = free;
        (self.fixed, self.around, self.from_end) = (fixed, outer, from_end);
        if let Some(space) = self.space {
            self.settle(id, space);
        }
    }

    /// Moves a box together with the content it belongs to. A box out of flow gets back its place in the flow instead,
    /// because what it refers to may lie further up. Tells whether the box is in place.
    fn carry(&mut self, id: Id, by: (f32, f32)) -> bool {
        if self.flows.settled.contains_key(&id) {
            return false;
        }
        let still = self.tree.notes.still.get(&id).filter(|_| self.tree.is_out_of_flow(id));
        let b = &mut self.tree.boxes[id];
        (b.x, b.y) = still.copied().unwrap_or((b.x + by.0, b.y + by.1));
        still.is_none()
    }

    /// Układa element z `position: absolute` albo `fixed` względem obszaru `area`. Położenie wpisuje w tym samym
    /// układzie współrzędnych, w którym podano obszar i róg rodzica.
    pub(crate) fn layout_out_of_flow(&mut self, id: Id, parent: (f32, f32), area: (f32, f32, f32, f32), positioned: bool) {
        // Obszar siatki liczy się tylko wtedy, gdy to jej kontener jest punktem odniesienia.
        let own = self.tree.notes.anchors.get(&id).filter(|a| {
            let (s, holder) = (&self.tree.boxes[id].style, &self.tree.boxes[a.owner]);
            holder.kind == Kind::Grid && if s.position == Position::Fixed { holder.style.anchors_fixed() } else { positioned }
        });
        let gridded = own.is_some();
        let anchor = own.map(|a| (a.area, parent));
        let anchor = anchor.or_else(|| self.tree.notes.areas.get(&id).map(|a| (a.1, (area.0, area.1))));
        let (in_cols, in_rows) = anchor.map_or((false, false), |(((l, r), (t, b)), _)| (gridded || l.or(r).is_some(), gridded || t.or(b).is_some()));
        let bounds = area;
        let area = anchor.map_or(area, |(((l, r), (t, b)), at)| {
            let (x0, y0) = (l.map_or(area.0, |v| at.0 + v), t.map_or(area.1, |v| at.1 + v));
            let (x1, y1) = (r.map_or(area.0 + area.2, |v| at.0 + v), b.map_or(area.1 + area.3, |v| at.1 + v));
            (x0, y0, x1 - x0, y1 - y0)
        });
        let pieces = self.tree.notes.anchors.get(&id).and_then(|a| self.tree.pieces.get(&a.owner)).filter(|_| !self.flows.inside).cloned().unwrap_or_default();
        let flow = move |a: Option<&Anchor>, own: (f32, f32), size: (f32, f32), margin: (f32, f32)| {
            let Some(a) = a else { return (parent.0 + own.0, parent.1 + own.1) };
            let (x, y, w, h) = (parent.0 + a.content.0, parent.1 + a.content.1, a.content.2, a.content.3);
            let (x, w) = if in_cols { (area.0, area.2) } else { (x, w) };
            let (y, h) = if in_rows { (area.1, area.3) } else { (y, h) };
            let outer = (size.0 + margin.0, size.1 + margin.1);
            let at = (shift(a.align.0, x, w - outer.0, outer.0, (area.0, area.2)), shift(a.align.1, y, h - outer.1, outer.1, (area.1, area.3)));
            // Kontener przecięty między kolumny: miejsce w nim wskazuje też kolumnę.
            let deep = at.1 - parent.1;
            let piece = pieces.iter().rev().find(|p| p.skip.1 <= deep + 0.5 && !in_rows);
            piece.map_or(at, |p| (at.0 + p.x, parent.1 + p.y + deep - p.skip.1))
        };
        if self.waits(id) {
            self.attach(id, area, bounds, &flow);
        } else {
            self.layout_absolute(id, area, area, [None; 2], &flow);
        }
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
    /// `outer` to to samo dla samego pudełka.
    pub(crate) fn relative_base(&self, id: Id, c: Id, outer: Around) -> Around {
        let b = &self.tree.boxes[id];
        match b.kind {
            // Pudełka bez własnego elementu i części tabeli nie są obszarem odniesienia.
            Kind::Row | Kind::RowGroup | Kind::Inline => outer,
            Kind::Block | Kind::Lines if b.node.is_none() && b.style.content.is_none() || b.opened => outer,
            // Element siatki odnosi się do swojego obszaru, który zwykle wypełnia.
            Kind::Grid => {
                let c = &self.tree.boxes[c];
                (c.w + c.margin.h(), Some(c.h + c.margin.v()), b.style.rtl)
            }
            _ => {
                let s = &b.style;
                let known = match &s.height {
                    Size::Len(l) => !l.has_percent() || outer.1.is_some(),
                    _ if b.item => true,
                    _ => self.tree.is_out_of_flow(id) && matches!((&s.top, &s.bottom), (Size::Len(_), Size::Len(_))),
                };
                // Tabela rośnie ponad podaną wysokość, ale procenty liczą się od podanej.
                let tall = self.specified_height(id, outer.1).filter(|_| b.kind == Kind::Table).unwrap_or(b.h);
                (b.w - b.border.h() - b.padding.h(), known.then(|| tall - b.border.v() - b.padding.v()), b.style.rtl)
            }
        }
    }

    /// Przesunięcie elementu z `position: relative`. Procent od nieustalonej wysokości nic nie znaczy.
    pub(crate) fn relative_shift(&self, id: Id, (w, h, rtl): Around) -> (f32, f32) {
        let s = &self.tree.boxes[id].style;
        if s.position != Position::Relative {
            return (0.0, 0.0);
        }
        let get = |z: &Size, base: Option<f32>| if let Size::Len(l) = z { l.resolve_opt(base) } else { None };
        let axis = |start, end, base| get(start, base).or_else(|| get(end, base).map(|v| -v)).unwrap_or(0.0);
        // Gdy podano obie krawędzie, wygrywa ta, od której zaczyna się pismo w obszarze odniesienia.
        let x = if rtl { -axis(&s.right, &s.left, Some(w)) } else { axis(&s.left, &s.right, Some(w)) };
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
        if self.tree.boxes[container].style.rtl {
            // W piśmie od prawej element zaczyna się na prawym brzegu pierwszego kawałka.
            return Some([(first.0, last.1 + b.left, first.2 + b.top), (last.0, first.3 - b.right, last.4 - b.bottom)]);
        }
        Some([(first.0, first.1 + b.left, first.2 + b.top), (last.0, last.3 - b.right, last.4 - b.bottom)])
    }

    /// `flow` podaje położenie na wypadek braku krawędzi: z kotwicy, własnego położenia, rozmiaru i marginesów.
    /// `spots` to wyrównanie w obu osiach, a `bounds` granice, w których trzyma się wtedy element. Zwraca, czy się zmieścił.
    pub(crate) fn layout_absolute(&mut self, id: Id, (cx, cy, cw, ch): (f32, f32, f32, f32), bounds: (f32, f32, f32, f32), spots: [Option<Spot>; 2], flow: &dyn Fn(Option<&Anchor>, (f32, f32), (f32, f32), (f32, f32)) -> (f32, f32)) -> bool {
        self.set_edges(id, cw);
        self.measure_turned(id, Some(ch));
        let s = self.tree.boxes[id].style.clone();
        let get = |z: &Size, base: f32| if let Size::Len(l) = z { Some(l.resolve(base)) } else { None };
        let (left, right, top, bottom) = (get(&s.left, cw), get(&s.right, cw), get(&s.top, ch), get(&s.bottom, ch));
        let margin = self.tree.boxes[id].margin;
        let auto = auto_margins(&s);
        let replaced = self.tree.boxes[id].kind == Kind::Replaced;
        // Tabela zawsze kurczy się do treści.
        let table = self.tree.boxes[id].kind == Kind::Table;
        // Krawędzie rozciągają najpierw oś wierszy elementu, a drugą wyznaczają jego proporcje.
        let across = self.across(id);
        // An element of the top layer has left its parent, so it stands at the start of the window.
        let lifted = |n| ["data-rf-modal", "data-rf-popover-open"].iter().any(|a| self.doc.attr(n, a).is_some());
        let lifted = (left.or(right).is_none() || top.or(bottom).is_none()) && self.tree.boxes[id].node.is_some_and(lifted);
        let from_end = self.from_end;
        let still = |b: &crate::tree::Box, leans: &HashMap<Id, Lean>, anchors: &HashMap<Id, Anchor>, (w, h): (f32, f32), margin: (f32, f32)| {
            let whole = (w + margin.0, h + margin.1);
            if lifted {
                return (if from_end { cx + cw - whole.0 } else { cx }, cy);
            }
            let at = flow(anchors.get(&id), (b.x, b.y), (w, h), margin);
            leans.get(&id).map_or(at, |l| {
                (shift(l.part.0, at.0, l.room.0 - whole.0, whole.0, (cx, cw)), shift(l.part.1, at.1, l.room.1 - whole.1, whole.1, (cy, ch)))
            })
        };
        // A box without edges has only the room between its static position and the edge of the containing block it grows towards.
        let reach = |at: f32, part: f32, (from, room): (f32, f32)| {
            let (before, after) = (at - from, from + room - at);
            if part == 0.0 { after } else if part == 1.0 { before } else { 2.0 * before.min(after) }
        };
        let beside = {
            let part = self.tree.notes.leans.get(&id).map(|l| l.part).or(self.tree.notes.anchors.get(&id).map(|a| a.align)).filter(|_| !lifted);
            let part = part.map_or((if lifted && from_end { 1.0 } else { 0.0 }, 0.0), |p| (p.0.0, p.1.0));
            let at = still(&self.tree.boxes[id], &self.tree.notes.leans, &self.tree.notes.anchors, (0.0, 0.0), (0.0, 0.0));
            (reach(at.0, part.0, (cx, cw)), reach(at.1, part.1, (cy, ch)))
        };
        let deep = if top.or(bottom).is_none() { beside.1 } else { ch - top.unwrap_or(0.0) - bottom.unwrap_or(0.0) };
        let tall = match (top, bottom) {
            (Some(t), Some(b)) if !replaced && !table && spots[1].is_none() && s.height == Size::Auto => Some(self.clamp_height(id, ch - t - b - margin.v(), Some(ch))),
            _ if s.height == Size::Stretch => Some(self.clamp_height(id, deep - margin.v(), Some(ch))),
            _ => None,
        };
        let tall = tall.filter(|_| s.aspect_ratio.is_none() || s.width == Size::Auto && (across || left.is_none() || right.is_none()));
        let wide = if left.or(right).is_none() { beside.0 } else { cw - left.unwrap_or(0.0) - right.unwrap_or(0.0) };
        // A table isn't wider than the containing block even when it begins before it.
        let room = if table { wide.min(cw) } else { wide } - margin.h();
        let fills = left.is_some() && right.is_some() && !table && spots[0].is_none();
        let w = self.within_height(Some(ch), |l| {
            l.with_height(id, tall, |l| {
                let w = match &s.width {
                    Size::Stretch => room,
                    _ if replaced => return l.replaced_size(id, Some(cw), Some(ch)).0,
                    Size::Auto => l.width_from_ratio(id, Some(ch)).unwrap_or_else(|| if fills { room } else { l.fit_content(id, room) }),
                    Size::Len(_) => l.specified_width(id, cw).unwrap(),
                    Size::MinContent => l.min_content(id),
                    Size::MaxContent => l.max_content(id),
                    _ => l.fit_content(id, room),
                };
                l.clamp_width(id, w, cw)
            })
        });
        let h = tall;
        self.layout(id, cw, Some(ch), w, h, None);
        let b = &mut self.tree.boxes[id];
        // Bez podanych krawędzi element zostaje tam, gdzie wypadłby w zwykłym przepływie.
        let place = |across: bool, start: Option<f32>, end: Option<f32>, origin: f32, area: f32, size: f32, m: (f32, f32), auto: (bool, bool), fallback: f32| match (start, end) {
            (Some(s), Some(e)) if auto.0 || auto.1 => {
                let free = area - s - e - size - m.0 - m.1;
                // Za duży element zaczyna się tam, gdzie pismo, a nie wystaje w obie strony.
                let half = if free >= 0.0 || !across { free / 2.0 } else if from_end { free } else { 0.0 };
                origin + s + m.0 + if auto.0 && auto.1 { half } else if auto.0 { free } else { 0.0 }
            }
            (Some(s), _) => origin + s + m.0,
            (None, Some(e)) => origin + area - e - size - m.1,
            (None, None) => fallback + m.0,
        };
        let edges = (left.unwrap_or(0.0), right.unwrap_or(0.0));
        // Gdy obie krawędzie są ustalone, w piśmie od prawej ustępuje lewa.
        let left = left.filter(|_| !(from_end && right.is_some() && (replaced || s.width != Size::Auto) && !auto[1] && !auto[3]));
        let flow = still(b, &self.tree.notes.leans, &self.tree.notes.anchors, (b.w, b.h), (margin.h(), margin.v()));
        let (whole_w, whole_h) = (b.w + margin.h(), b.h + margin.v());
        let (x_room, y_room) = ((cx + edges.0, cx + cw - edges.1), (cy + top.unwrap_or(0.0), cy + ch - bottom.unwrap_or(0.0)));
        let x = match spots[0] {
            Some(s) => s.place(whole_w, x_room, (bounds.0, bounds.0 + bounds.2)) + margin.left,
            None => place(true, left, right, cx, cw, b.w, (margin.left, margin.right), (auto[3], auto[1]), flow.0),
        };
        let y = match spots[1] {
            Some(s) => s.place(whole_h, y_room, (bounds.1, bounds.1 + bounds.3)) + margin.top,
            None => place(false, top, bottom, cy, ch, b.h, (margin.top, margin.bottom), (auto[0], auto[2]), flow.1),
        };
        (b.x, b.y) = (x, y);
        let holds = |at: f32, size: f32, room: (f32, f32)| at >= room.0 - crate::attach::SLACK && at + size <= room.1 + crate::attach::SLACK;
        holds(x - margin.left, whole_w, x_room) && holds(y - margin.top, whole_h, y_room)
    }
}
