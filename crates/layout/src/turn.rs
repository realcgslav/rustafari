//! Pismo pionowe.
//!
//! Układ zna tylko wiersze poziome: `x` biegnie wzdłuż wiersza, a `y` w poprzek. Kawałek strony o jednym kierunku pisma
//! (obszar) dostaje więc style z zamienionymi osiami, układa się jak zwykle, a na końcu jego współrzędne wracają na ekran.
//! Element o innym kierunku pisma niż otoczenie dzielimy na dwa pudełka: zewnętrzne (`Kind::Turn`) należy do otoczenia
//! i ma ramki, marginesy i rozmiar, a wewnętrzne układa treść w swoim obszarze.

use crate::{
    block::Layout,
    inline::{Frag, spec},
    tree::{Leads, Box, Edges, Id, Kind, Natural, Tree, Widget},
};
use rf_css::{
    Len, Style,
    style::{Align, Display, FlexDirection, FlexWrap, Float, GridLine, Overflow, Position, Ratio, Size, TextOrientation, VAlign, WritingMode},
};
use rf_text::Stance;
use std::{collections::HashMap, rc::Rc};

/// Zamiana osi, a po niej odbicia.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Turn {
    pub swap: bool,
    flip_x: bool,
    flip_y: bool,
}

impl Turn {
    /// Jak współrzędne obszaru przechodzą na ekran.
    pub(crate) fn of(m: WritingMode) -> Turn {
        let (flip_x, flip_y) = (matches!(m, WritingMode::VerticalRl | WritingMode::SidewaysRl), m == WritingMode::SidewaysLr);
        Turn { swap: m.vertical(), flip_x, flip_y }
    }

    /// Czy oś pozioma albo pionowa otoczenia biegnie w środku w przeciwną stronę.
    pub(crate) fn flips(self, horizontal: bool) -> bool {
        if horizontal { self.flip_x } else { self.flip_y }
    }

    /// Najpierw `self`, a potem `next`.
    pub(crate) fn then(self, next: Turn) -> Turn {
        let (x, y) = if next.swap { (self.flip_y, self.flip_x) } else { (self.flip_x, self.flip_y) };
        Turn { swap: self.swap != next.swap, flip_x: x != next.flip_x, flip_y: y != next.flip_y }
    }

    pub fn inverse(self) -> Turn {
        let (flip_x, flip_y) = if self.swap { (self.flip_y, self.flip_x) } else { (self.flip_x, self.flip_y) };
        Turn { flip_x, flip_y, ..self }
    }

    /// Punkt po obrocie wokół początku układu.
    pub fn point(self, (x, y): (f32, f32)) -> (f32, f32) {
        let (x, y) = if self.swap { (y, x) } else { (x, y) };
        (if self.flip_x { -x } else { x }, if self.flip_y { -y } else { y })
    }

    /// Czy wiersze i kolejne bloki rosną na ekranie w lewo i w górę.
    fn back_from(self, rtl: bool) -> (bool, bool) {
        let (x, y) = self.point((if rtl { -1.0 } else { 1.0 }, 1.0));
        (x < 0.0, y < 0.0)
    }

    /// Prostokąt po obrocie: położenie i rozmiar.
    pub fn rect(self, (x, y, w, h): (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        let (a, b) = (self.point((x, y)), self.point((x + w, y + h)));
        (a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())
    }

    /// Położenie treści w pudełku mierzone wzdłuż i w poprzek wierszy: krawędzie z ekranu wracają do obszaru.
    pub fn back(self, e: Edges) -> Edges {
        self.inverse().edges(e)
    }

    /// Na którą krawędź ekranu trafia krawędź obszaru. Kolejność: góra, prawo, dół, lewo.
    pub fn side(self, i: usize) -> usize {
        match self.point([(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)][i]) {
            (_, y) if y < 0.0 => 0,
            (x, _) if x > 0.0 => 1,
            (_, y) if y > 0.0 => 2,
            _ => 3,
        }
    }

    pub(crate) fn edges(self, e: Edges) -> Edges {
        let from = [e.top, e.right, e.bottom, e.left];
        let mut to = [0.0; 4];
        (0..4).for_each(|i| to[self.side(i)] = from[i]);
        Edges { top: to[0], right: to[1], bottom: to[2], left: to[3] }
    }
}

/// Położenie obszaru: obrót i przesunięcie.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Space {
    pub turn: Turn,
    at: (f32, f32),
}

impl Space {
    /// Obszar, który wypełnia prostokąt `(x, y, w, h)`.
    pub fn filling(turn: Turn, (x, y, w, h): (f32, f32, f32, f32)) -> Space {
        Space { turn, at: (if turn.flip_x { x + w } else { x }, if turn.flip_y { y + h } else { y }) }
    }

    fn then(self, next: Space) -> Space {
        Space { turn: self.turn.then(next.turn), at: next.point(self.at) }
    }

    pub fn inverse(self) -> Space {
        let turn = self.turn.inverse();
        let (x, y) = turn.point(self.at);
        Space { turn, at: (-x, -y) }
    }

    pub fn point(self, p: (f32, f32)) -> (f32, f32) {
        let (x, y) = self.turn.point(p);
        (x + self.at.0, y + self.at.1)
    }

    pub fn rect(self, r: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        let (x, y, w, h) = self.turn.rect(r);
        (x + self.at.0, y + self.at.1, w, h)
    }
}

/// Obrót, który przenosi wiersze na ekran: pismo leży na prawym boku, a w `sideways-lr` na lewym.
/// W gotowym układzie współrzędne wierszy są zapisane przed tym obrotem, więc tekst zawsze biegnie w prawo, a litery stoją w górę.
fn rotation(m: WritingMode) -> Turn {
    Turn::of(if m == WritingMode::SidewaysLr { m } else { WritingMode::VerticalRl })
}

/// Umowna linia bazowa pudełka bez wierszy, które stoi w kontenerze o stylu `s`: dolna krawędź liter kontenera albo oś jego kolumny.
/// `across` mówi, czy chodzi o oś w poprzek wierszy, a `size` to rozmiar pudełka w tej osi.
pub(crate) fn under_edge(s: &Style, across: bool, size: f32) -> f32 {
    match (s.writing_mode, across) {
        _ if spec(s).stance != Stance::Along => size / 2.0,
        (WritingMode::VerticalLr, true) | (WritingMode::Horizontal | WritingMode::SidewaysLr, false) => 0.0,
        _ => size,
    }
}

/// Po której stronie pudełka przybywa treści, która się w nim nie mieści: czy w lewo i czy w górę.
pub fn grows_back(s: &Style) -> (bool, bool) {
    let m = s.writing_mode;
    let upright = s.rare.text_orientation == TextOrientation::Upright && matches!(m, WritingMode::VerticalRl | WritingMode::VerticalLr);
    Turn::of(m).back_from(s.rtl && !upright)
}

/// Po której stronie pudełka jego własna treść wystaje poza początek przewijania.
/// Odwrócone osie elastycznego kontenera odwracają też stronę, w którą można go przewinąć.
pub fn scrolls_back(s: &Style) -> (bool, bool) {
    let (x, y) = grows_back(s);
    let flex = matches!(s.display, Display::Flex | Display::InlineFlex);
    let main = flex && matches!(s.flex_direction, FlexDirection::RowReverse | FlexDirection::ColumnReverse);
    let cross = flex && s.flex_wrap == FlexWrap::WrapReverse;
    let row = matches!(s.flex_direction, FlexDirection::Row | FlexDirection::RowReverse);
    let (along, across) = if row { (main, cross) } else { (cross, main) };
    let (flip_x, flip_y) = if s.writing_mode.vertical() { (across, along) } else { (along, across) };
    (x != flip_x, y != flip_y)
}

impl Tree {
    /// Jak wiersze pudełka przechodzą na ekran. W piśmie poziomym nic nie zmienia.
    pub fn turn(&self, id: Id) -> Turn {
        let m = if self.vertical { self.boxes[id].style.writing_mode } else { WritingMode::Horizontal };
        if m.vertical() { rotation(m) } else { Turn::default() }
    }

    /// Jak kierunek wzdłuż wiersza i w poprzek niego przechodzi na ekran w tym pudełku.
    pub fn flow_of(&self, id: Id) -> Turn {
        Turn::of(self.boxes[id].style.writing_mode)
    }

    /// Kierunek pisma całej strony pochodzi z `<body>`, a gdy go nie ma, z `<html>`.
    pub(crate) fn principal(&self, body: impl Fn(&Box) -> bool) -> (WritingMode, bool) {
        let root = &self.boxes[self.root];
        // Odizolowany element zachowuje swój kierunek dla siebie.
        let open = |b: &&Box| !b.style.rare.contain.any;
        let body = root.children.iter().map(|&c| &self.boxes[c]).find(|b| body(b));
        let source = body.filter(open).filter(|_| open(&root)).unwrap_or(root);
        (source.style.writing_mode, source.style.rtl)
    }

    /// Dzieli na dwa pudełka każdy element, który pisze w innym kierunku niż obszar `mode`, w którym leży.
    pub(crate) fn split(&mut self, id: Id, mode: WritingMode) {
        let own = self.boxes[id].style.writing_mode;
        let mut inside = mode;
        if own != mode && id != self.root {
            let turn = Turn::of(own).then(Turn::of(mode).inverse());
            match self.boxes[id].kind {
                Kind::Block | Kind::Lines | Kind::Flex | Kind::Grid => {
                    let kind = std::mem::replace(&mut self.boxes[id].kind, Kind::Turn(turn));
                    let style = Rc::new(contents(&self.boxes[id].style, &kind));
                    let children = std::mem::take(&mut self.boxes[id].children);
                    let marker = self.boxes[id].marker.take();
                    let inner = self.add(style, kind, children);
                    if let Some(mut lead) = self.leads.remove(&id) {
                        lead[0].0 = inner;
                        self.leads.insert(inner, lead);
                    }
                    // Kontrolkę maluje pudełko zewnętrzne, ale jej wymiary liczą się wzdłuż własnych wierszy.
                    (self.boxes[inner].marker, self.boxes[inner].widget) = (marker, if self.boxes[id].widget == Widget::Select { Widget::Button } else { self.boxes[id].widget });
                    self.boxes[id].children = vec![inner];
                    return self.split(inner, own);
                }
                Kind::Table => {
                    let style = self.boxes[id].style.clone();
                    let (outer, inner) = table(&style);
                    self.boxes[id].kind = Kind::Turn(turn);
                    self.boxes[id].style = Rc::new(outer);
                    let children = std::mem::take(&mut self.boxes[id].children);
                    let inner = self.add(Rc::new(inner), Kind::Table, children);
                    self.boxes[inner].node = self.boxes[id].node;
                    self.boxes[id].children = vec![inner];
                    return self.split(inner, own);
                }
                Kind::Cell { .. } if !self.boxes[id].children.is_empty() => {
                    // Komórka należy do tabeli, więc obraca się tylko jej treść.
                    let style = Rc::new(Style::anonymous(&self.boxes[id].style, Display::FlowRoot));
                    let children = std::mem::take(&mut self.boxes[id].children);
                    let inner = self.add(style.clone(), Kind::Block, children);
                    let outer = self.add(style, Kind::Turn(turn), vec![inner]);
                    self.boxes[id].children = vec![outer];
                    return self.split(inner, own);
                }
                // Pudełko w obszarze korzenia, który przejął kierunek od `<body>`, albo część tabeli.
                _ => {}
            }
        }
        if let Kind::Turn(_) = self.boxes[id].kind {
            inside = own;
        }
        for i in 0..self.boxes[id].children.len() {
            self.split(self.boxes[id].children[i], inside);
        }
    }
}

/// Styl wewnętrznego pudełka: to, co wpływa na układ treści, bez ramek, rozmiaru i położenia.
fn contents(s: &Style, kind: &Kind) -> Style {
    let display = match kind {
        Kind::Flex => Display::Flex,
        Kind::Grid if matches!(s.display, Display::GridLanes | Display::InlineGridLanes) => Display::GridLanes,
        Kind::Grid => Display::Grid,
        _ => Display::FlowRoot,
    };
    let mut base = Style::anonymous(s, display);
    if s.multicol() {
        let (r, own) = (Rc::make_mut(&mut base.rare), &s.rare);
        (r.column_count, r.column_width, r.column_height, r.column_wrap, r.column_fill_auto) = (own.column_count, own.column_width, own.column_height, own.column_wrap, own.column_fill_auto);
    }
    if s.rare.carry != rf_css::style::Continue::Normal {
        let r = Rc::make_mut(&mut base.rare);
        (r.max_lines, r.carry) = (s.rare.max_lines, s.rare.carry);
    }
    if s.rare.contain.size {
        let r = Rc::make_mut(&mut base.rare);
        (r.contain.size, r.contain_width, r.contain_height) = (true, s.rare.contain_width, s.rare.contain_height);
    }
    if s.rare.old_box {
        Rc::make_mut(&mut base.rare).old_box = true;
    }
    if s.rare.text_trim != base.rare.text_trim {
        Rc::make_mut(&mut base.rare).text_trim = s.rare.text_trim;
    }
    if s.rare.ruled() {
        Rc::make_mut(&mut base.rare).copy_rules(&s.rare);
    }
    // Wielokropek działa tylko w pudełku, które przycina treść.
    let cut = s.overflow_hidden() && s.ellipsis.is_some();
    macro_rules! keep {
        ($($f:ident)*) => { Style { $($f: s.$f.clone(),)* overflow_x: if cut { Overflow::Clip } else { Overflow::Visible }, overflow_y: Overflow::Visible, ..base } };
    }
    keep!(ellipsis flex_direction flex_wrap justify_content justify_items align_content align_items row_gap column_gap
        grid_columns grid_rows grid_areas grid_auto_columns grid_auto_rows grid_flow grid_lanes fit_tolerance lanes_dense)
}

/// Tabela sama maluje swoje ramki, bo mogą być wspólne z komórkami. Zewnętrzne pudełko przejmuje tylko położenie i rozmiar.
fn table(s: &Style) -> (Style, Style) {
    let zero = Size::Len(Len::ZERO);
    let display = if s.display == Display::InlineTable { Display::InlineBlock } else { Display::FlowRoot };
    let mut outer = Style::anonymous(s, display);
    let mut inner = s.clone();
    macro_rules! take {
        ($($f:ident = $v:expr),*) => { $(outer.$f = std::mem::replace(&mut inner.$f, $v);)* };
    }
    take!(
        position = Position::Static, float = Float::None, clear = rf_css::style::Clear::None, z_index = None, order = 0,
        top = Size::Auto, right = Size::Auto, bottom = Size::Auto, left = Size::Auto,
        margin_top = zero.clone(), margin_right = zero.clone(), margin_bottom = zero.clone(), margin_left = zero,
        width = Size::Auto, height = Size::Auto, min_width = Size::Auto, min_height = Size::Auto, max_width = Size::Auto, max_height = Size::Auto,
        flex_grow = 0.0, flex_shrink = 1.0, flex_basis = Size::Auto,
        grid_row_start = GridLine::Auto, grid_row_end = GridLine::Auto, grid_column_start = GridLine::Auto, grid_column_end = GridLine::Auto,
        align_self = Align::Auto, justify_self = Align::Auto, vertical_align = rf_css::style::VAlign::Baseline
    );
    outer.border_box = true;
    if !s.border_box {
        // Rozmiar tabeli liczony bez ramek trzeba o nie powiększyć.
        let h = Len::px(s.border_left_width + s.border_right_width).add(s.padding_left.clone()).add(s.padding_right.clone());
        let v = Len::px(s.border_top_width + s.border_bottom_width).add(s.padding_top.clone()).add(s.padding_bottom.clone());
        for (z, extra) in [(&mut outer.width, &h), (&mut outer.min_width, &h), (&mut outer.max_width, &h), (&mut outer.height, &v), (&mut outer.min_height, &v), (&mut outer.max_height, &v)] {
            if let Size::Len(l) = &mut *z {
                *z = Size::Len(l.clone().add(extra.clone()));
            }
        }
    }
    (outer, inner)
}

/// Styl z osiami obszaru, w którym leży pudełko.
pub(crate) fn recast(s: &Style, mode: WritingMode) -> Style {
    let t = Turn::of(mode);
    let mut out = s.clone();
    out.writing_mode = mode;
    if s.rare.text_orientation == TextOrientation::Upright && matches!(mode, WritingMode::VerticalRl | WritingMode::VerticalLr) {
        // Znaki stojące prosto zawsze idą z góry na dół.
        out.rtl = false;
    }
    if !t.swap {
        return out;
    }
    macro_rules! sides {
        ($($top:ident $right:ident $bottom:ident $left:ident)*) => { $(
            let from = [&s.$top, &s.$right, &s.$bottom, &s.$left];
            (out.$top, out.$right, out.$bottom, out.$left) = (from[t.side(0)].clone(), from[t.side(1)].clone(), from[t.side(2)].clone(), from[t.side(3)].clone());
        )* };
    }
    sides!(
        top right bottom left margin_top margin_right margin_bottom margin_left padding_top padding_right padding_bottom padding_left
        border_top_width border_right_width border_bottom_width border_left_width
        border_top_style border_right_style border_bottom_style border_left_style
        border_top_color border_right_color border_bottom_color border_left_color
    );
    (out.width, out.height) = (s.height.clone(), s.width.clone());
    (out.min_width, out.min_height) = (s.min_height.clone(), s.min_width.clone());
    (out.max_width, out.max_height) = (s.max_height.clone(), s.max_width.clone());
    (out.overflow_x, out.overflow_y) = (s.overflow_y, s.overflow_x);
    out.aspect_ratio = s.aspect_ratio.map(|r| Ratio { size: (r.size.1, r.size.0), ..r });
    if s.rare.contain_width != s.rare.contain_height {
        let r = Rc::make_mut(&mut out.rare);
        (r.contain_width, r.contain_height) = (s.rare.contain_height, s.rare.contain_width);
    }
    out
}

/// Style sprzed zamiany osi. Po ułożeniu strony wracają do pudełek, bo malowanie potrzebuje prawdziwych.
#[derive(Default)]
pub(crate) struct Recast {
    pub original: HashMap<Id, Rc<Style>>,
    pub leads: Leads,
    /// Zamienione style, wspólne dla pudełek, które dzieliły też oryginał.
    done: HashMap<(*const Style, WritingMode), Rc<Style>>,
    /// Miejsce wzdłuż wiersza dla elementu, który pisze w poprzek otoczenia, gdy otoczenie nie ma ustalonej wysokości.
    room: HashMap<Id, f32>,
    /// Pudełko zewnętrzne każdej siatki, która pisze inaczej niż otoczenie.
    outer: HashMap<Id, (Id, Turn)>,
    /// Ostatnie zlecenie dla wnętrza: długość wiersza i narzucona wysokość.
    laid: HashMap<Id, (f32, Option<f32>)>,
    /// Wnętrze elementu z `position`, które jest właśnie kończone. Obszary siatki odnoszą się wtedy do tego elementu.
    pub inner: Option<Id>,
}

impl Layout<'_> {
    /// Zamienia osie w stylach poddrzewa `id`, które leży w obszarze `mode`. `port` to rozmiar okna albo najbliższego
    /// przewijanego przodka o znanym rozmiarze, a `room` uwzględnia też ograniczenia samego rodzica. Oba w osiach ekranu.
    pub(crate) fn recast(&mut self, id: Id, mode: WritingMode, port: (f32, f32), room: (f32, f32)) {
        let style = self.tree.boxes[id].style.clone();
        let new = self.turned.done.entry((Rc::as_ptr(&style), mode)).or_insert_with(|| if mode == style.writing_mode && !mode.vertical() { style.clone() } else { Rc::new(recast(&style, mode)) }).clone();
        let b = &mut self.tree.boxes[id];
        b.style = new;
        if mode.vertical() {
            b.natural = b.natural.map(Natural::turned);
        }
        if let Some(lead) = self.tree.leads.get_mut(&id) {
            self.turned.leads.insert(id, lead.clone());
            lead.iter_mut().for_each(|s| s.1 = Rc::new(recast(&s.1, mode)));
        }
        let (mut port, mut next) = (port, room);
        if b.node.is_some() && !matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline) {
            let fixed = |z: &Size| if let Size::Len(l) = z { l.resolve_opt(None) } else { None };
            let limit = |size: &Size, max: &Size, min: &Size, port: f32| fixed(size).or(fixed(max)).map_or(port, |v| v.max(fixed(min).unwrap_or(0.0)).min(port));
            let scrolls = style.scrolls();
            if scrolls {
                // Liczy się tylko najbliższy przewijany przodek, a gdy nie ma ustalonego rozmiaru, to okno.
                port = self.viewport;
            }
            next = (limit(&style.width, &style.max_width, &style.min_width, port.0), limit(&style.height, &style.max_height, &style.min_height, port.1));
            if scrolls {
                port = next;
            }
        }
        let mut inside = mode;
        if let Kind::Turn(t) = b.kind {
            let inner = b.children[0];
            inside = self.tree.boxes[inner].style.writing_mode;
            if self.tree.boxes[inner].kind == Kind::Grid {
                self.turned.outer.insert(inner, (id, t));
            }
            if t.swap {
                self.turned.room.insert(id, if inside.vertical() { room.1 } else { room.0 });
            }
        }
        self.turned.original.insert(id, style);
        for i in 0..self.tree.boxes[id].children.len() {
            let c = self.tree.boxes[id].children[i];
            self.recast(c, inside, port, next);
            if let Kind::Turn(t) = self.tree.boxes[c].kind {
                self.align_self(id, c, t);
            }
        }
    }

    /// `self-start` i `self-end` liczą się od kierunku pisma elementu, a kontener zna tylko swój.
    fn align_self(&mut self, parent: Id, id: Id, turn: Turn) {
        let (s, p) = (&self.tree.boxes[id].style, &self.tree.boxes[parent].style);
        let find = |own: Align, items: Align, horizontal: bool| {
            // Wzdłuż wierszy elementu i kontenera decyduje też `direction`.
            let back = turn.flips(horizontal) != ((s.rtl && turn.swap != horizontal) != (p.rtl && horizontal));
            match if own == Align::Auto { items } else { own } {
                Align::SelfStart => Some(if back { Align::End } else { Align::Start }),
                Align::SelfEnd => Some(if back { Align::Start } else { Align::End }),
                _ => None,
            }
        };
        let (justify, align) = (find(s.justify_self, p.justify_items, true), find(s.align_self, p.align_items, false));
        if justify.is_some() || align.is_some() {
            let mut new = (**s).clone();
            (new.justify_self, new.align_self) = (justify.unwrap_or(s.justify_self), align.unwrap_or(s.align_self));
            self.tree.boxes[id].style = Rc::new(new);
        }
    }

    /// Oddaje pudełkom style w osiach ekranu.
    pub(crate) fn restore(&mut self) {
        self.tree.leads.extend(self.turned.leads.drain());
        for (id, style) in std::mem::take(&mut self.turned.original) {
            let b = &mut self.tree.boxes[id];
            let mode = std::mem::replace(&mut b.style, style).writing_mode;
            if !b.lines.is_empty() && b.style.writing_mode != mode {
                // Wiersze `<html>` biegną tak, jak chce `<body>`.
                Rc::make_mut(&mut b.style).writing_mode = mode;
            }
        }
    }

    /// Przygotowuje całą stronę: dzieli pudełka, zamienia osie i podaje kierunek pisma strony.
    pub(crate) fn turn_page(&mut self) -> Turn {
        let (root, doc) = (self.tree.root, self.doc);
        let (mode, rtl) = self.tree.principal(|b| b.node.is_some_and(|n| doc.is_html(n, "body")));
        self.tree.flow = Turn::of(mode);
        self.tree.back = self.tree.flow.back_from(rtl);
        if !self.tree.vertical {
            return Turn::default();
        }
        // Wartość z `<body>` przejmują też wiersze samego `<html>`.
        let own = self.tree.boxes[root].style.writing_mode;
        let mut inherit = self.tree.boxes[root].children.clone();
        while let Some(id) = inherit.pop().filter(|_| own != mode) {
            let b = &mut self.tree.boxes[id];
            if b.node.is_none() && b.style.writing_mode == own && (b.style.content.is_none() || b.style.display == Display::Inline) {
                Rc::make_mut(&mut b.style).writing_mode = mode;
                inherit.extend(&b.children);
            }
        }
        self.tree.split(root, mode);
        self.recast(root, mode, self.viewport, self.viewport);
        Rc::make_mut(&mut self.tree.boxes[root].style).rtl = rtl;
        let turn = self.tree.flow;
        if turn.swap {
            self.space = Some(Space::filling(turn, (0.0, 0.0, self.viewport.0, self.viewport.1)));
        }
        turn
    }

    /// Przygotowuje przeliczany kawałek strony, który leży w piśmie poziomym. Zwraca jego styl sprzed zamiany osi.
    pub(crate) fn turn_part(&mut self, id: Id) -> Rc<Style> {
        self.tree.split(id, WritingMode::Horizontal);
        let style = self.tree.boxes[id].style.clone();
        self.recast(id, WritingMode::Horizontal, self.viewport, self.viewport);
        style
    }

    /// Długość wiersza w elemencie, który pisze w poprzek otoczenia i nie ma podanej wysokości: tyle, ile zajmuje treść,
    /// ale nie więcej niż `room`, czyli miejsce w kontenerze.
    fn turned_line(&mut self, id: Id, room: f32, base_h: Option<f32>) -> f32 {
        let b = &self.tree.boxes[id];
        let (inner, extra, margin) = (b.children[0], b.border.v() + b.padding.v(), b.margin.v());
        let get = |z: &Size| if let Size::Len(l) = z { l.resolve(room) } else { 0.0 };
        let inset = if self.tree.is_out_of_flow(id) { get(&b.style.top) + get(&b.style.bottom) } else { 0.0 };
        let line = if b.widget == Widget::Select { self.select_width(id) } else { self.fit_content(inner, (room - inset - margin - extra).max(0.0)) };
        self.clamp_height(id, line + extra, base_h) - extra
    }

    /// Najmniejsza i największa długość wierszy w pudełku wewnętrznym. Ograniczenia zapisane są w zewnętrznym.
    pub(crate) fn turned_limits(&self, inner: Id, along: bool) -> Option<(f32, f32)> {
        let &(id, turn) = self.turned.outer.get(&inner)?;
        let b = &self.tree.boxes[id];
        let limit = |v: f32| self.clamp_height(id, v, self.turned_base(id, None)) - b.border.v() - b.padding.v();
        (turn.swap && along).then(|| (limit(0.0), limit(f32::INFINITY)))
    }

    /// Podstawa procentów wysokości. Pudełko w poprzek otoczenia liczy je od miejsca na wiersze, ale wysokość wiersza siatki
    /// wynika dopiero z jej elementów, więc im trzeba ją podać.
    pub(crate) fn turned_base(&self, id: Id, base_h: Option<f32>) -> Option<f32> {
        let b = &self.tree.boxes[id];
        if matches!(b.kind, Kind::Turn(Turn { swap: true, .. })) && !b.item { Some(self.turned_room(id, base_h)) } else { base_h }
    }

    /// Miejsce na wiersze. Gdy kontener nie ma ustalonej wysokości, zastępuje ją okno.
    pub(crate) fn turned_room(&self, id: Id, base_h: Option<f32>) -> f32 {
        base_h.or_else(|| self.turned.room.get(&id).copied()).unwrap_or(self.viewport.1)
    }

    /// Tabela w środku nie da się ścisnąć poniżej swojej treści.
    pub(crate) fn turned_table(&self, id: Id) -> bool {
        matches!(self.tree.boxes[id].kind, Kind::Turn(_)) && self.tree.boxes[self.tree.boxes[id].children[0]].kind == Kind::Table
    }

    /// Układa wnętrze elementu, który pisze w poprzek otoczenia. Powtórzone zlecenie nic nie kosztuje,
    /// bo inaczej każde zagnieżdżenie podwajałoby pracę.
    fn lay_inner(&mut self, id: Id, line: f32, height: Option<f32>) {
        let inner = self.tree.boxes[id].children[0];
        // `max-width` elementu to miejsce na wiersze jego wnętrza.
        let limits = self.clamps(inner) && height.is_none();
        let roof = if limits { self.border_size(id, &self.tree.boxes[id].style.max_width, None, false).map(|w| w - self.extra(id).0) } else { None };
        if self.turned.laid.insert(inner, (line, height)) != Some((line, height)) {
            self.heights.roof = roof;
            self.layout_forced(inner, line, None, line, height);
        }
    }

    /// Wnętrze elementu dostało inne ścieżki siatki, więc poprzedni wynik jest nieaktualny.
    pub(crate) fn forget_turned(&mut self, id: Id) {
        let inner = self.tree.boxes[id].children[0];
        self.turned.laid.remove(&inner);
        (self.tree.boxes[id].intrinsic, self.tree.boxes[inner].intrinsic) = (None, None);
    }

    /// Układa treść elementu `Kind::Turn` w podanym miejscu i zwraca jej wysokość w osiach otoczenia.
    pub(crate) fn layout_turned(&mut self, id: Id, turn: Turn, width: f32, height: Option<f32>, base_h: Option<f32>) -> f32 {
        let inner = self.tree.boxes[id].children[0];
        if !turn.swap {
            self.layout_forced(inner, width, height, width, height);
            return self.tree.boxes[inner].h;
        }
        let room = self.turned_room(id, base_h);
        let mut line = height.unwrap_or_else(|| self.turned_line(id, room, base_h));
        if self.turned_table(id) {
            line = line.max(self.min_content(inner));
        }
        // Szerokość wynikająca z treści nie jest podstawą procentów w jej środku.
        let b = &self.tree.boxes[id];
        if b.style.width != Size::Auto || b.item || self.tree.is_out_of_flow(id) {
            self.lay_inner(id, line, Some(width));
        } else {
            self.lay_inner(id, line, None);
            let b = &self.tree.boxes[inner];
            if !matches!(b.kind, Kind::Block | Kind::Lines) && (b.h - width).abs() > 0.01 {
                self.lay_inner(id, line, Some(width));
            }
        }
        line
    }

    /// Szerokość elementu, który pisze w poprzek otoczenia, wynika z ułożenia jego wierszy. Zapamiętuje ją dla zwykłych funkcji
    /// mierzących. Wołać po `set_edges`, a przed ustaleniem szerokości.
    pub(crate) fn measure_turned(&mut self, id: Id, base_h: Option<f32>) -> (f32, f32) {
        let Kind::Turn(Turn { swap: true, .. }) = self.tree.boxes[id].kind else { return (0.0, 0.0) };
        let room = self.turned_room(id, base_h);
        let base_h = self.turned_base(id, base_h);
        let b = &self.tree.boxes[id];
        let (inner, extra) = (b.children[0], b.border.v() + b.padding.v());
        let between = match (&b.style.top, &b.style.bottom, room) {
            (Size::Len(t), Size::Len(e), h) if self.tree.is_out_of_flow(id) => Some(h - t.resolve(h) - e.resolve(h) - b.margin.v()),
            _ => None,
        };
        let height = self.specified_height(id, base_h).or(between).map(|h| self.clamp_height(id, h, base_h) - extra);
        let mut line = height.unwrap_or_else(|| self.turned_line(id, room, base_h));
        if self.turned_table(id) {
            line = line.max(self.min_content(inner));
        }
        self.lay_inner(id, line, None);
        let b = &self.tree.boxes[id];
        let w = self.tree.boxes[inner].h + b.border.h() + b.padding.h();
        self.tree.boxes[id].intrinsic = Some((w, w));
        (w, w)
    }

    /// Treść komórki, która pisze w innym kierunku niż tabela.
    pub(crate) fn cell_turn(&self, cell: Id) -> Option<(Id, Turn)> {
        let &[id] = &self.tree.boxes[cell].children[..] else { return None };
        let k = &self.tree.boxes[id];
        // Własny element strony, który pisze inaczej niż komórka, wyrównuje się razem z resztą treści.
        let whole = k.node.is_none() && k.style.content.is_none();
        if let Kind::Turn(t) = k.kind { whole.then_some((id, t)) } else { None }
    }

    /// Komórka wyrównuje treść w kierunku swojego pisma, a nie pisma tabeli. `h` to ostateczna wysokość komórki w osiach tabeli.
    pub(crate) fn align_turned(&mut self, cell: Id, h: f32) -> bool {
        let Some((id, turn)) = self.cell_turn(cell) else { return false };
        let b = &self.tree.boxes[cell];
        let part = match b.style.vertical_align {
            VAlign::Middle => 0.5,
            VAlign::Bottom => 1.0,
            _ => 0.0,
        };
        let room = h - b.border.v() - b.padding.v();
        let b_left = b.border.left + b.padding.left;
        let w = b.w - b.border.h() - b.padding.h();
        if turn.swap {
            self.layout_forced(id, w, None, w, Some(room));
            let inner = self.tree.boxes[id].children[0];
            let b = &mut self.tree.boxes[inner];
            b.y = ((w - b.h) * part).max(0.0);
            self.tree.boxes[id].x = b_left;
        } else {
            let b = &mut self.tree.boxes[id];
            b.y += (room - b.h).max(0.0) * if turn.flip_y { 1.0 - part } else { part };
        }
        true
    }

    /// Linia bazowa elementu, którego treść pisze równolegle do otoczenia.
    pub(crate) fn turned_baseline(&self, b: &Box, turn: Turn, inner: Option<f32>) -> Option<f32> {
        let v = inner.filter(|_| !turn.swap)?;
        Some(if turn.flip_y { b.h - b.border.bottom - b.padding.bottom - v } else { b.border.top + b.padding.top + v })
    }

    /// Obszar w układzie współrzędnych obszaru, który jest właśnie kończony.
    pub(crate) fn window(&self) -> (f32, f32, f32, f32) {
        let window = (0.0, 0.0, self.viewport.0, self.viewport.1);
        self.space.map_or(window, |s| s.inverse().rect(window))
    }

    /// Kończy układ treści elementu `Kind::Turn`, którego położenie jest już znane. `cb` to obszar odniesienia w osiach otoczenia.
    pub(crate) fn finish_turned(&mut self, id: Id, turn: Turn, cb: (f32, f32, f32, f32), positioned: bool) {
        let b = &self.tree.boxes[id];
        let inner = b.children[0];
        let (x, y) = (b.x + b.border.left + b.padding.left, b.y + b.border.top + b.padding.top);
        let (w, h) = (b.w - b.border.h() - b.padding.h(), b.h - b.border.v() - b.padding.v());
        let local = Space::filling(turn, (x, y, w, h));
        let (outer, fixed, around) = (self.space, self.fixed, self.around);
        self.space = Some(outer.map_or(local, |o| local.then(o)));
        let own = &self.tree.boxes[inner];
        self.around = (own.w, Some(own.h), own.style.rtl);
        self.fixed = fixed.map(|f| local.inverse().rect(f));
        self.turned.inner = positioned.then_some(inner);
        self.finish(inner, (0.0, 0.0), local.inverse().rect(cb), false);
        (self.space, self.fixed, self.around) = (outer, fixed, around);
    }

    /// Przenosi gotowe pudełko z jego obszaru na ekran. Wiersze zostają przed obrotem opisanym przy `rotation`.
    pub(crate) fn settle(&mut self, id: Id, space: Space) {
        let b = &mut self.tree.boxes[id];
        let turn = space.turn;
        let logical = (b.w, b.h);
        (b.x, b.y, b.w, b.h) = space.rect((b.x, b.y, b.w, b.h));
        (b.border, b.padding, b.margin) = (turn.edges(b.border), turn.edges(b.padding), turn.edges(b.margin));
        if turn.swap {
            b.natural = b.natural.map(Natural::turned);
        }
        let mode = b.style.writing_mode;
        let back = if mode.vertical() { rotation(mode).inverse() } else { Turn::default() };
        let rows = space.then(Space { turn: back, at: (0.0, 0.0) });
        // W `vertical-lr` wiersze idą w prawo, a litery stoją górą w prawo, więc góra i dół wiersza są zamienione.
        let flipped = rows.turn.flip_y;
        for l in &mut b.lines {
            l.y = rows.rect((0.0, l.y, 0.0, l.h)).1;
            if flipped {
                l.base = l.h - l.base;
            }
            for f in &mut l.frags {
                match f {
                    Frag::Text { x, y, .. } => (*x, *y) = rows.point((*x, *y)),
                    Frag::Box { x, y, w, h, .. } => (*x, *y, *w, *h) = rows.rect((*x, *y, *w, *h)),
                    Frag::Atomic(_) => {}
                }
            }
        }
        if let Some(pieces) = self.tree.pieces.get_mut(&id) {
            let corner = Space::filling(turn, (0.0, 0.0, b.w, b.h));
            for p in pieces {
                let whole = corner.rect((p.x - p.skip.0, p.y - p.skip.1, logical.0, logical.1));
                (p.x, p.y, p.w, p.h) = corner.rect((p.x, p.y, p.w, p.h));
                p.skip = (p.x - whole.0, p.y - whole.1);
            }
        }
        if flipped {
            b.baseline = b.baseline.map(|v| logical.1 - v);
        }
        if let Some(r) = self.tree.grids.get_mut(&id).and_then(|g| g.reach.as_mut()) {
            *r = Space::filling(turn, (0.0, 0.0, b.w, b.h)).rect(*r);
        }
        if let Some(rules) = self.tree.rules.get_mut(&id) {
            let corner = Space::filling(turn, (0.0, 0.0, b.w, b.h));
            for r in rules {
                (r.x, r.y, r.w, r.h) = corner.rect((r.x, r.y, r.w, r.h));
                r.horizontal ^= turn.swap;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WritingMode::*;

    #[test]
    fn obroty() {
        let all = [Horizontal, VerticalRl, VerticalLr, SidewaysRl, SidewaysLr].map(Turn::of);
        let p = (3.0, 5.0);
        assert_eq!(all.map(|t| t.point(p)), [(3.0, 5.0), (-5.0, 3.0), (5.0, 3.0), (-5.0, 3.0), (5.0, -3.0)]);
        for a in all {
            assert_eq!(a.then(a.inverse()), Turn::default());
            for b in all {
                assert_eq!(a.then(b).point(p), b.point(a.point(p)));
            }
        }
        // Początek wiersza jest u góry, a pierwszy wiersz z prawej.
        assert_eq!((Turn::of(VerticalRl).side(3), Turn::of(VerticalRl).side(0)), (0, 1));
        assert_eq!((Turn::of(SidewaysLr).side(3), Turn::of(SidewaysLr).side(0)), (2, 3));
    }

    #[test]
    fn obszar() {
        let s = Space::filling(Turn::of(VerticalRl), (10.0, 20.0, 100.0, 50.0));
        // Prawy górny róg prostokąta to początek pierwszego wiersza.
        assert_eq!(s.point((0.0, 0.0)), (110.0, 20.0));
        assert_eq!(s.rect((0.0, 0.0, 50.0, 100.0)), (10.0, 20.0, 100.0, 50.0));
        assert_eq!(s.inverse().rect((10.0, 20.0, 100.0, 50.0)), (0.0, 0.0, 50.0, 100.0));
        let inner = Space::filling(Turn::of(SidewaysLr), (1.0, 2.0, 30.0, 40.0));
        assert_eq!(inner.then(s).point((7.0, 8.0)), s.point(inner.point((7.0, 8.0))));
    }
}
