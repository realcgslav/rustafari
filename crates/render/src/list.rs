//! Lista poleceń malowania w kolejności z CSS 2.1, dodatek E.

use crate::{
    Images, Picture, Replaced,
    hit::Target,
    scroll::{Clip, Motion, Scroll, Sticky, wide},
    shape::{Rect, Shape},
};
use rf_css::{
    Color, Len, Style,
    style::{self, BgBox, BgSize, BorderStyle, Composite, Float, Gradient, Image, ObjectFit, Overflow, Position, Shadow, Size, Transform, contain, decoration},
};
use rf_layout::{Edges, Frag, Id, Kind, Piece, Tree, Turn, Widget, grows_back, spec};
use rf_text::{Fonts, Run};
use std::{borrow::Cow, collections::HashMap, rc::Rc};

/// Przekształcenie afiniczne w kolejności z CSS: a, b, c, d, e, f.
pub type Matrix = [f32; 6];
pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `a` po `b`: najpierw działa `b`.
pub fn mul(a: &Matrix, b: &Matrix) -> Matrix {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

pub struct Item {
    pub clip: u32,
    pub draw: Draw,
}

pub enum Draw {
    Fill(Shape, Color),
    Border { outer: Shape, widths: [f32; 4], colors: [Color; 4], styles: [BorderStyle; 4] },
    /// Cień zewnętrzny nie maluje pod `hole`, a wewnętrzny maluje tylko w nim.
    Shadow { shape: Shape, hole: Shape, blur: f32, color: Color, inset: bool },
    Gradient { shape: Shape, tile: Rect, repeat: (bool, bool), gradient: Rc<Gradient>, current: Color },
    Image { shape: Shape, tile: Rect, repeat: (bool, bool), picture: Picture },
    /// Tekst z układu: pudełko z wierszami, numer wiersza i części.
    Text { owner: Id, line: u32, frag: u32, color: Color, dx: f32, dy: f32 },
    /// Tekst spoza układu. Współrzędne sprzed obrotu wierszy, tak jak w układzie.
    Glyphs { x: f32, y: f32, size: f32, color: Color, runs: Vec<Run>, turn: Turn },
    /// Miejsce na kursor w polu tekstowym `Id`.
    Caret(Id),
    /// Grupa do elementu `end` (bez niego), malowana osobno.
    /// `origin` to róg elementu, którego dotyczy przekształcenie.
    Layer { end: usize, opacity: f32, matrix: Matrix, origin: (f32, f32), fixed: bool, mask: Option<LayerMask> },
}

/// Maska grupy: elementy listy od `start`, podzielone na warstwy od wierzchniej do spodniej.
pub struct LayerMask {
    pub start: usize,
    /// Koniec warstwy i sposób łączenia z tym, co pod nią.
    pub layers: Vec<(usize, Composite)>,
    pub luminance: bool,
}

pub struct List {
    pub items: Vec<Item>,
    pub clips: Vec<Clip>,
    pub background: Color,
    /// Rozmiar przewijanej treści.
    pub width: f32,
    pub height: f32,
    /// Czy strona pozwala się przewijać w poziomie i w pionie.
    pub free: [bool; 2],
    /// Lewy górny róg treści. Bywa ujemny w piśmie, które biegnie od prawej albo w górę.
    pub start: (f32, f32),
    pub(crate) targets: Vec<Target>,
}

/// Rozmieszczenie obrazów tła albo maski, po jednej wartości na warstwę.
struct Tiles<'a> {
    position: &'a style::List<(Len, Len)>,
    size: &'a style::List<BgSize>,
    repeat: &'a style::List<(bool, bool)>,
}

/// Wartość dla warstwy `i`. Za krótka lista zaczyna się od nowa.
fn nth<T: Clone>(l: &style::List<T>, i: usize) -> Option<T> {
    l.as_ref().map(|l| l[i % l.len()].clone())
}

/// Brak kolumny.
const NONE: u32 = u32::MAX;

/// Obszary przycinania części pudełka: numer kolumny i obszar. Poza nimi obowiązuje `outer`.
struct Slices {
    outer: u32,
    parts: Vec<(u32, u32)>,
    /// Przycinanie w kolumnach, do których pudełko nie sięga.
    rest: u32,
}

pub(crate) struct Builder<'a> {
    tree: &'a Tree,
    fonts: &'a Fonts,
    images: Images<'a>,
    replaced: Replaced<'a>,
    pub(crate) list: List,
    clip_of: Vec<u32>,
    /// Pudełko, od którego tekst bierze podkreślenie.
    decorated: Vec<Option<Id>>,
    /// Poziom `z-index` pudełek malowanych poza zwykłą kolejnością.
    level: Vec<Option<i32>>,
    /// Czy wśród potomków są pudełka malowane osobno i pływające. Pozwala pominąć całe gałęzie.
    holds: Vec<(bool, bool)>,
    canvas: Option<Id>,
    /// Pudełko, którego `overflow` dotyczy całej strony, a nie jego samego.
    page: Id,
    /// Pozycjonowane części tabel ze wspólnymi krawędziami. Ich tło zakrywa linie, więc trzeba je tam powtórzyć.
    ruled: HashMap<Id, Id>,
    /// Przewijane pudełka, których suwaki czekają na koniec bieżącego kontekstu.
    late: Vec<Id>,
    /// Przycinanie pudełek w układzie kolumn, osobne dla każdej części. Klucz to obszar pierwszej.
    sliced: HashMap<u32, Slices>,
    /// Czy któryś z przodków jest obszarem odniesienia dla `position: fixed`, i elementy, których to dotyczy.
    held: bool,
    anchored: Vec<Id>,
    /// Kolumna każdego pudełka. Puste na stronie bez kolumn.
    ports: Vec<u32>,
    /// Kolumna, do której ogranicza się malowanie. Każda część przekształconego pudełka ma własną macierz, więc i warstwę.
    only: u32,
}

pub fn build(tree: &Tree, fonts: &Fonts, images: Images, replaced: Replaced) -> List {
    let (n, root) = (tree.boxes.len(), tree.root);
    let mut b = Builder {
        tree,
        fonts,
        images,
        replaced,
        list: List { items: Vec::new(), clips: vec![Clip::default()], background: Color { r: 255, g: 255, b: 255, a: 255 }, width: 0.0, height: 0.0, free: [true; 2], start: (0.0, 0.0), targets: Vec::new() },
        clip_of: vec![0; n],
        decorated: vec![None; n],
        level: vec![None; n],
        holds: vec![(false, false); n],
        canvas: None,
        page: root,
        ruled: HashMap::new(),
        late: Vec::new(),
        sliced: HashMap::new(),
        held: false,
        anchored: Vec::new(),
        ports: if tree.ports.is_empty() { Vec::new() } else { vec![NONE; n] },
        only: NONE,
    };
    for &table in tree.rules.keys().filter(|&&t| tree.boxes[t].kind == Kind::Table) {
        let parts = |ids: &[Id]| ids.iter().flat_map(|&i| tree.boxes[i].children.iter().copied()).collect::<Vec<_>>();
        let groups = parts(&[table]);
        let rows = parts(&groups);
        let cells = parts(&rows);
        let moved = groups.iter().chain(&rows).chain(&cells).filter(|&&i| tree.boxes[i].style.position != Position::Static);
        b.ruled.extend(moved.map(|&i| (i, table)));
    }
    // Tło strony pochodzi z `<html>`, a gdy go nie ma, z `<body>`.
    let color = |id: Id| tree.boxes[id].style.bg_color.resolve(tree.boxes[id].style.color);
    let body = tree.boxes[root].children.iter().copied().find(|&c| tree.boxes[c].node.is_some());
    let source = [root].into_iter().chain(body).find(|&i| color(i).a > 0);
    if let Some(id) = source {
        b.list.background = color(id);
        b.canvas = Some(id);
    }
    // `overflow` strony pochodzi z `<html>`, a gdy ten go nie ustawia, z `<body>`.
    b.page = [root].into_iter().chain(body).find(|&i| tree.boxes[i].style.overflow_hidden()).unwrap_or(root);
    let free = |o: Overflow| !matches!(o, Overflow::Hidden | Overflow::Clip);
    b.list.free = [free(tree.boxes[b.page].style.overflow_x), free(tree.boxes[b.page].style.overflow_y)];
    b.prepare(root, (0, 0, 0), None, false, Rect::default(), NONE);
    b.context(root);
    b.list.items.shrink_to_fit();
    b.list
}

fn tree_pieces(tree: &Tree, id: Id) -> &[Piece] {
    if tree.pieces.is_empty() { &[] } else { tree.pieces.get(&id).map_or(&[], |p| p) }
}

/// Prostokąt jednej części pudełka.
pub(crate) fn part_of(b: &rf_layout::Box, p: &Piece) -> Rect {
    Rect::new(b.x + p.x, b.y + p.y, p.w, p.h)
}

/// Pas, który część pudełka zajmuje w poprzek wierszy. W piśmie pionowym (`across`) jest to pas pionowy.
fn band(b: &rf_layout::Box, p: &Piece, across: bool) -> Rect {
    let r = part_of(b, p);
    if across { Rect { x0: r.x0, x1: r.x1, ..Rect::ALL } } else { Rect { y0: r.y0, y1: r.y1, ..Rect::ALL } }
}

fn layered(s: &Style) -> bool {
    s.opacity < 1.0 || s.transformed() || s.position == Position::Fixed || masked(s)
}

/// Maski z `<mask>` dokumentu (`url(#id)`) działają tylko w SVG.
fn masked(s: &Style) -> bool {
    s.rare.mask_image.iter().flat_map(|l| l.iter()).any(|i| match i {
        Image::None => false,
        Image::Url(u) => !u.starts_with('#'),
        Image::Gradient(_) => true,
    })
}

impl<'a> Builder<'a> {
    /// Jedno przejście, które wyznacza przycinanie, podkreślenia i pudełka malowane osobno.
    fn prepare(&mut self, id: Id, (flow, abs, fixed): (u32, u32, u32), deco: Option<Id>, item: bool, area: Rect, port: u32) {
        let b = &self.tree.boxes[id];
        let s = &b.style;
        let plain = matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline);
        let pieces = tree_pieces(self.tree, id);
        let own = if self.tree.ports.is_empty() { None } else { self.tree.ports.get(&id).copied() };
        let port = own.unwrap_or(port);
        if let Some(p) = self.ports.get_mut(id) {
            *p = port;
        }
        // Poddrzewo bez własnej kolumny leży w całości w kolumnie przodka, więc przycinanie jest już znane.
        let flow = if plain || own.is_some() { flow } else { self.slice(flow, port) };
        let clip = match s.position {
            _ if plain => flow,
            Position::Fixed => fixed,
            Position::Absolute => abs,
            Position::Sticky => self.sticky(id, flow, area),
            _ => flow,
        };
        let clip = match s.clip.filter(|_| !plain && matches!(s.position, Position::Absolute | Position::Fixed)) {
            Some([t, r, bottom, l]) => {
                let rect = Rect { x0: b.x + l.unwrap_or(-1e6), y0: b.y + t.unwrap_or(-1e6), x1: b.x + r.unwrap_or(1e6), y1: b.y + bottom.unwrap_or(1e6) };
                self.list.clip(rect.into(), clip, Motion::None)
            }
            None => clip,
        };
        self.clip_of[id] = if plain || !pieces.is_empty() { clip } else { self.slice(clip, port) };
        if s.position != Position::Fixed && !matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline) {
            if pieces.is_empty() {
                self.list.extend(clip, Rect::new(b.x, b.y, b.w, b.h));
            }
            for p in pieces {
                self.list.extend(clip, part_of(b, p));
            }
        }
        let positioned = s.position != Position::Static;
        if !plain && (positioned || layered(s) || item && s.z_index.is_some()) {
            self.level[id] = Some(s.z_index.unwrap_or(0));
        }
        let layer = !plain && layered(s);
        let mut inner = if layer { 0 } else { clip };
        let field = matches!(b.widget, Widget::Field { .. }) && b.node.is_some();
        if !plain && (s.overflow_hidden() || field || s.rare.contain & contain::PAINT != 0) && id != self.page {
            let mut shape = self.shape(id, BgBox::Padding);
            let (end, back) = ((shape.rect.x1 - b.padding.right, shape.rect.y1 - b.padding.bottom), grows_back(s));
            if field {
                // Tekst pola nie wchodzi na jego boczne dopełnienie, bo tam bywają ikony.
                (shape.rect.x0, shape.rect.x1) = (shape.rect.x0 + b.padding.left, end.0);
            }
            // Ukryte i ściśnięte pudełko nie ma suwaków, choć jego treść się nie mieści.
            let usable = s.visible && !field && shape.rect.w() > 16.0 && shape.rect.h() > 16.0;
            let moves = |o: Overflow| usable && matches!(o, Overflow::Auto | Overflow::Scroll);
            let motion = if matches!(s.overflow_x, Overflow::Clip | Overflow::Visible) && !field {
                Motion::None
            } else {
                let pick = |back: bool, a: f32, b: f32| if back { a } else { b };
                let content = if field { (shape.rect.x1, shape.rect.y1) } else { end };
                let content = (pick(back.0, shape.rect.x0, content.0), pick(back.1, shape.rect.y0, content.1));
                Motion::Scroll(Scroll { id, user: (moves(s.overflow_x), moves(s.overflow_y)), back, offset: (0.0, 0.0), content, thumbs: [None; 2] })
            };
            let parent = inner;
            // `clip` przycina tylko w swojej osi.
            if s.overflow_x == Overflow::Visible && s.rare.contain & contain::PAINT == 0 {
                (shape.rect.x0, shape.rect.x1) = (Rect::ALL.x0, Rect::ALL.x1);
            }
            if s.overflow_y == Overflow::Visible && s.rare.contain & contain::PAINT == 0 {
                (shape.rect.y0, shape.rect.y1) = (Rect::ALL.y0, Rect::ALL.y1);
            }
            let fixed = matches!(motion, Motion::None);
            inner = self.list.clip(shape, self.slice(parent, port), motion);
            if own.is_some() && fixed {
                let across = self.tree.flow_of(id).swap;
                let mut list = Vec::new();
                if pieces.is_empty() {
                    list.push((port, self.list.clip(shape, self.slice(parent, port), Motion::None)));
                }
                for p in pieces {
                    // Przycina całe pudełko przesunięte do tej części, ograniczone do jej wysokości.
                    let (dx, dy) = (p.x - p.skip.0, p.y - p.skip.1);
                    let moved = Shape { rect: Rect { x0: shape.rect.x0 + dx, x1: shape.rect.x1 + dx, y0: shape.rect.y0 + dy, y1: shape.rect.y1 + dy }, ..shape };
                    let whole = if (if across { s.overflow_x } else { s.overflow_y }) == Overflow::Visible { Rect::ALL } else { band(b, p, across) };
                    let mut parent = self.slice(parent, p.port);
                    let rect = moved.rect.and(&whole);
                    if moved.rounded() && rect != moved.rect {
                        // Zaokrąglone są rogi całego pudełka, a nie miejsca cięcia.
                        parent = self.list.clip(moved, parent, Motion::None);
                    }
                    let shape = if rect == moved.rect { moved } else { rect.into() };
                    list.push((p.port, self.list.clip(shape, parent, Motion::None)));
                }
                // Za końcem pudełka nie widać już niczego. Przycinanie samych boków tam nie sięga.
                let rest = if (if across { shape.rect.x0 } else { shape.rect.y0 }) > Rect::ALL.y0 { self.list.clip(Rect { x0: 0.0, y0: 0.0, x1: 0.0, y1: 0.0 }.into(), 0, Motion::None) } else { NONE };
                self.sliced.insert(inner, Slices { outer: parent, parts: list, rest });
            }
        }
        // Do przewijanej treści należy też dopełnienie za ostatnim dzieckiem.
        let pad = if inner != clip { b.padding } else { Edges::default() };
        let out = |e: Edges| [e.top, e.right, e.bottom, e.left];
        let turn = self.tree.turn(id);
        let more = out(if field { Edges::default() } else { pad });
        for l in &b.lines {
            for f in &l.frags {
                if let Frag::Text { x, w, .. } = f {
                    let r = Rect::from(turn.rect((*x, l.y, *w, l.h)));
                    self.list.extend(inner, r.grow(more));
                }
            }
        }
        if let Some(l) = b.lines.last() {
            let r = Rect::from(turn.rect((0.0, l.y, 0.0, l.h)));
            // Długość wiersza tu nie obowiązuje, bo liczy się tylko jego tekst.
            let none = Rect { x0: f32::MAX, y0: f32::MAX, x1: f32::MIN, y1: f32::MIN };
            let r = r.grow(more);
            self.list.extend(inner, if turn.swap { Rect { x0: r.x0, x1: r.x1, ..none } } else { Rect { y0: r.y0, y1: r.y1, ..none } });
        }
        if pad != Edges::default() {
            let get = |z: &Size, base: f32| if let Size::Len(l) = z { Some(l.resolve(base)) } else { None };
            let axis = |start: &Size, end: &Size, base: f32| get(start, base).or_else(|| get(end, base).map(|v| -v)).unwrap_or(0.0);
            for c in b.children.iter().map(|&c| &self.tree.boxes[c]) {
                // Liczy się miejsce w przepływie, bez przesunięcia z `position: relative`.
                let (dx, dy) = match c.style.position {
                    Position::Absolute | Position::Fixed => continue,
                    Position::Relative => (axis(&c.style.left, &c.style.right, b.w), axis(&c.style.top, &c.style.bottom, b.h)),
                    _ => (0.0, 0.0),
                };
                // W zwykłym bloku prawy margines bywa pomijany, bo szerokość jest już wyznaczona.
                let right = if matches!(b.kind, Kind::Flex | Kind::Grid) { c.margin.right } else { 0.0 };
                let left = if right != 0.0 { c.margin.left } else { 0.0 };
                let r = Rect::new(c.x - dx, c.y - dy, c.w, c.h);
                self.list.extend(inner, r.grow([c.margin.top + pad.top, right + pad.right, c.margin.bottom + pad.bottom, left + pad.left]));
            }
        }
        let holds = !plain && s.holds_fixed();
        let abs = if positioned && !plain || layer || holds { inner } else { abs };
        let fixed = if holds { inner } else { fixed };
        if s.position == Position::Fixed && self.held {
            self.anchored.push(id);
        }
        let held = self.held;
        self.held |= holds;
        let detached = s.float != Float::None || matches!(s.position, Position::Absolute | Position::Fixed);
        let deco = if s.decoration_line != 0 { Some(id) } else if detached && !plain { None } else { deco };
        self.decorated[id] = deco;
        let item = matches!(b.kind, Kind::Flex | Kind::Grid);
        // Dla komórek tabeli obszarem odniesienia jest cała tabela.
        let area = if plain || matches!(b.kind, Kind::Row | Kind::RowGroup) { area } else { self.shape(id, BgBox::Content).rect };
        for &c in &self.tree.boxes[id].children {
            self.prepare(c, (inner, abs, fixed), deco, item, area, port);
            let (below, own) = (self.holds[c], &mut self.holds[id]);
            own.0 |= below.0 || self.level[c].is_some();
            own.1 |= below.1 || self.tree.is_float(c);
        }
        self.held = held;
    }

    /// Element z `position: sticky` dostaje własne przesunięcie, które zależy od przewinięcia.
    fn sticky(&mut self, id: Id, flow: u32, area: Rect) -> u32 {
        let b = &self.tree.boxes[id];
        let s = &b.style;
        let port = self.list.scroller(flow);
        let size = if port == 0 { (0.0, 0.0) } else { (self.list.clips[port as usize].shape.rect.w(), self.list.clips[port as usize].shape.rect.h()) };
        let get = |z: &Size, base: f32| if let Size::Len(l) = z { Some(l.resolve(base)) } else { None };
        let inset = [get(&s.top, size.1), get(&s.right, size.0), get(&s.bottom, size.1), get(&s.left, size.0)];
        let m = &b.margin;
        let area = area.grow([-m.top, -m.right, -m.bottom, -m.left]);
        self.list.clip(Rect::ALL.into(), flow, Motion::Sticky(Box::new(Sticky { rect: Rect::new(b.x, b.y, b.w, b.h), area, inset, port })))
    }

    /// Kolumna i te, w których leży jej kontener.
    fn columns(&self, port: u32) -> impl Iterator<Item = u32> {
        std::iter::successors(Some(port), |&p| self.tree.columns.get(p as usize).copied()).take_while(|&p| p != NONE)
    }

    /// Czy treść z kolumny `port` należy do malowanej właśnie części.
    fn shown(&self, port: u32) -> bool {
        self.only == NONE || self.columns(port).any(|p| p == self.only)
    }

    /// Przycinanie obowiązujące w kolumnie `port`.
    fn slice(&self, clip: u32, port: u32) -> u32 {
        if port == NONE {
            // Wnętrze niepodzielnego pudełka zna już przycinanie swojej kolumny.
            return clip;
        }
        let Some(s) = (if self.sliced.is_empty() { None } else { self.sliced.get(&clip) }) else { return clip };
        let own = self.columns(port).filter_map(|p| s.parts.iter().find(|q| q.0 == p)).next();
        match own {
            Some(q) => q.1,
            None if s.rest != NONE => s.rest,
            None => self.slice(s.outer, port),
        }
    }

    /// Kolumna wiersza.
    fn port_of(&self, id: Id, line: usize) -> u32 {
        let own = || self.ports.get(id).copied().unwrap_or(NONE);
        tree_pieces(self.tree, id).iter().find(|p| line < p.lines.1 as usize).map_or_else(own, |p| p.port)
    }

    fn shape(&self, id: Id, area: BgBox) -> Shape {
        let b = &self.tree.boxes[id];
        self.shape_in(id, area, Rect::new(b.x, b.y, b.w, b.h))
    }

    /// Kształt pudełka, które zajmuje `rect`.
    fn shape_in(&self, id: Id, area: BgBox, rect: Rect) -> Shape {
        let b = &self.tree.boxes[id];
        let s = &b.style;
        let r = |(x, y): &(Len, Len)| (x.resolve(rect.w()).max(0.0), y.resolve(rect.h()).max(0.0));
        let outer = Shape { rect, radii: [r(&s.radius_tl), r(&s.radius_tr), r(&s.radius_br), r(&s.radius_bl)] }.normalize();
        let less = |s: Shape, e: &Edges| s.grow([-e.top, -e.right, -e.bottom, -e.left]);
        match area {
            BgBox::Border => outer,
            BgBox::Padding => less(outer, &b.border),
            BgBox::Content | BgBox::Text => less(less(outer, &b.border), &b.padding),
        }
    }

    pub(crate) fn push(&mut self, clip: u32, draw: Draw) {
        self.list.items.push(Item { clip, draw });
    }

    /// Suwaki przewijanego pudełka, malowane po jego treści. Ich położenie ustala `List::settle`.
    fn thumbs(&mut self, id: Id) {
        let s = &self.tree.boxes[id].style;
        let clip = if layered(s) && id != self.tree.root { 0 } else { self.clip_of[id] };
        let found = self.list.clips.iter().position(|c| matches!(&c.motion, Motion::Scroll(s) if s.id == id));
        let Some(i) = found else { return };
        for axis in 0..2 {
            let Motion::Scroll(s) = &self.list.clips[i].motion else { return };
            if [s.user.0, s.user.1][axis] && wide(self.list.room(i)[axis]) {
                let at = self.list.items.len();
                self.push(clip, Draw::Fill(Shape::default(), Color { r: 110, g: 110, b: 110, a: 150 }));
                if let Motion::Scroll(s) = &mut self.list.clips[i].motion {
                    s.thumbs[axis] = Some(at);
                }
            }
        }
    }

    // --- Kolejność ---

    /// Potomkowie malowani osobno, należący do tego samego kontekstu.
    fn collect(&self, id: Id, out: &mut Vec<(i32, Id)>) {
        for &c in self.kids(id).iter() {
            if let Some(z) = self.level[c] {
                out.push((z, c));
                let s = &self.tree.boxes[c].style;
                if s.z_index.is_some() || layered(s) {
                    continue;
                }
            }
            if self.holds[c].0 {
                self.collect(c, out);
            }
        }
    }

    /// Dzieci w kolejności malowania: we flex i siatce ustala ją `order`.
    fn kids(&self, id: Id) -> Cow<'a, [Id]> {
        let (tree, b) = (self.tree, &self.tree.boxes[id]);
        // Elementów wyjętych z przepływu `order` nie dotyczy.
        let order = |c: &Id| if tree.is_out_of_flow(*c) { 0 } else { tree.boxes[*c].style.order };
        if !self.hosts(id) || b.children.iter().all(|c| order(c) == 0) {
            return Cow::Borrowed(&b.children);
        }
        let mut out = b.children.clone();
        out.sort_by_key(order);
        Cow::Owned(out)
    }

    /// Elementy flex i siatki malują się w całości jeden po drugim, jak `inline-block`.
    fn hosts(&self, id: Id) -> bool {
        matches!(self.tree.boxes[id].kind, Kind::Flex | Kind::Grid)
    }

    fn context(&mut self, id: Id) {
        let pieces = tree_pieces(self.tree, id);
        if pieces.is_empty() || !self.tree.boxes[id].style.transformed() {
            return self.context_in(id);
        }
        let outer = self.only;
        for p in pieces {
            self.only = outer;
            if self.shown(p.port) {
                self.only = p.port;
                self.context_in(id);
            }
        }
        self.only = outer;
    }

    fn context_in(&mut self, id: Id) {
        let mut above = Vec::new();
        self.collect(id, &mut above);
        above.sort_by_key(|c| c.0);
        let (start, first, late) = (self.list.items.len(), self.list.targets.len(), self.late.len());
        let s = self.tree.boxes[id].style.clone();
        let layer = layered(&s) && id != self.tree.root;
        if layer {
            let area = self.area(id);
            let draw = Draw::Layer { end: 0, opacity: s.opacity, matrix: css_transform(&s, &area).unwrap_or(IDENTITY), origin: (area.x0, area.y0), fixed: s.position == Position::Fixed && !self.anchored.contains(&id), mask: None };
            self.push(self.slice(self.clip_of[id], self.only), draw);
            self.list.targets.push(Target::Layer { end: 0, item: start as u32 });
        }
        let clip = if layer { 0 } else { self.clip_of[id] };
        self.paint_box(id, clip);
        let split = above.partition_point(|c| c.0 < 0);
        for &(_, c) in &above[..split] {
            self.stacked(c);
        }
        self.flow(id);
        for &(_, c) in &above[split..] {
            self.stacked(c);
        }
        for c in self.late.split_off(late) {
            self.thumbs(c);
        }
        if layer {
            let new = masked(&s).then(|| self.paint_mask(id, &s));
            let last = self.list.items.len();
            if let Draw::Layer { end, mask, .. } = &mut self.list.items[start].draw {
                (*end, *mask) = (last, new);
            }
            self.list.targets[first] = Target::Layer { end: self.list.targets.len() as u32, item: start as u32 };
        }
    }

    fn stacked(&mut self, id: Id) {
        let s = &self.tree.boxes[id].style;
        if s.z_index.is_some() || layered(s) { self.context(id) } else { self.atomic(id) }
    }

    fn atomic(&mut self, id: Id) {
        self.paint_box(id, self.clip_of[id]);
        self.flow(id);
    }

    fn flow(&mut self, id: Id) {
        self.blocks(id);
        self.floats(id);
        self.inlines(id);
    }

    fn inlines(&mut self, id: Id) {
        self.contents(id);
        let s = &self.tree.boxes[id].style;
        let scrolls = |o: Overflow| matches!(o, Overflow::Auto | Overflow::Scroll);
        if id == self.page || !(scrolls(s.overflow_x) || scrolls(s.overflow_y)) {
            return;
        }
        // Elementy malowane osobno zakryłyby suwak, więc czeka on wtedy na koniec kontekstu.
        if self.holds[id].0 { self.late.push(id) } else { self.thumbs(id) }
    }

    fn blocks(&mut self, id: Id) {
        let tree = self.tree;
        // Kreski między kolumnami leżą tuż nad tłem kontenera.
        let ruled = tree.rules.contains_key(&id);
        if ruled && tree.boxes[id].kind != Kind::Table {
            self.paint_rules(id, None);
        }
        let kids = if self.hosts(id) { &[][..] } else { &tree.boxes[id].children };
        for &c in kids {
            if self.level[c].is_none() && !tree.is_float(c) && !tree.is_inline_level(c) {
                self.paint_box(c, self.clip_of[c]);
                self.blocks(c);
            }
        }
        if ruled && tree.boxes[id].kind == Kind::Table {
            self.paint_rules(id, None);
        } else if let Some(&table) = self.ruled.get(&id) {
            self.paint_rules(table, Some(id));
        }
    }

    /// Wspólne krawędzie tabeli, nad tłem komórek i pod ich treścią. `part` ogranicza je do okolicy jednej części.
    fn paint_rules(&mut self, id: Id, part: Option<Id>) {
        let tree = self.tree;
        let b = &tree.boxes[id];
        let Some(rules) = tree.rules.get(&id).filter(|_| b.style.visible) else { return };
        for r in rules.iter().filter(|r| r.color.a > 0) {
            let widths = if r.horizontal { [r.h, 0.0, 0.0, 0.0] } else { [0.0, 0.0, 0.0, r.w] };
            // We wspólnych krawędziach `inset` wygląda jak `ridge`, a `outset` jak `groove`.
            let style = match r.style {
                BorderStyle::Inset => BorderStyle::Ridge,
                BorderStyle::Outset => BorderStyle::Groove,
                s => s,
            };
            let mut outer = Rect::new(b.x + r.x, b.y + r.y, r.w, r.h);
            if let Some(p) = part.map(|p| &tree.boxes[p]) {
                let (x, y) = if r.horizontal { (r.h, r.h / 2.0) } else { (r.w / 2.0, r.w) };
                outer = outer.and(&Rect::new(p.x, p.y, p.w, p.h).grow([y, x, y, x]));
                if outer.is_empty() {
                    continue;
                }
            }
            self.push(self.clip_of[id], Draw::Border { outer: outer.into(), widths, colors: [r.color; 4], styles: [style; 4] });
        }
    }

    fn floats(&mut self, id: Id) {
        let tree = self.tree;
        if self.hosts(id) {
            return;
        }
        for &c in &tree.boxes[id].children {
            if self.level[c].is_some() {
                continue;
            }
            if tree.is_float(c) {
                self.atomic(c);
            } else if self.holds[c].1 && (tree.boxes[c].kind == Kind::Inline || !tree.is_inline_level(c)) {
                self.floats(c);
            }
        }
    }

    fn contents(&mut self, id: Id) {
        let tree = self.tree;
        let b = &tree.boxes[id];
        self.paint_marker(id);
        if b.kind != Kind::Lines {
            let whole = self.hosts(id);
            for &c in self.kids(id).iter() {
                if self.level[c].is_some() {
                    continue;
                }
                if whole {
                    self.atomic(c);
                } else if !tree.is_float(c) {
                    self.inlines(c);
                }
            }
            return;
        }
        if !b.lines.is_empty() {
            let clip = b.children.first().map_or(self.clip_of[id], |&c| self.clip_of[c]);
            match self.sliced.get(&clip) {
                Some(s) => {
                    let parts: Vec<_> = s.parts.iter().filter(|p| self.shown(p.0)).map(|p| Target::Lines { id: id as u32, clip: p.1 }).collect();
                    self.list.targets.extend(parts);
                }
                None => self.list.targets.push(Target::Lines { id: id as u32, clip }),
            }
            if matches!(b.widget, Widget::Field { .. } | Widget::Area { .. }) {
                self.push(clip, Draw::Caret(id));
            }
        }
        let turn = tree.turn(id);
        // Krawędzie ekranu, na których wiersz się zaczyna i kończy.
        let (start, stop) = (turn.side(3), turn.side(1));
        for (li, l) in b.lines.iter().enumerate() {
            if !self.shown(self.port_of(id, li)) {
                continue;
            }
            for (fi, f) in l.frags.iter().enumerate() {
                match f {
                    Frag::Atomic(c) if self.level[*c].is_none() => self.atomic(*c),
                    Frag::Atomic(_) => {}
                    Frag::Box { owner, x, y, w, h, first, last } => {
                        let mut shape = self.shape(*owner, BgBox::Border);
                        let s = &tree.boxes[*owner].style;
                        shape.rect = turn.rect((*x, *y, *w, *h)).into();
                        // Ramka boczna i zaokrąglenia są tylko na początku i na końcu elementu.
                        let mut on = [true; 4];
                        (on[start], on[stop]) = (*first, *last);
                        let r = |(a, b): &(Len, Len), on: bool| if on { (a.resolve(shape.rect.w()).max(0.0), b.resolve(shape.rect.h()).max(0.0)) } else { (0.0, 0.0) };
                        shape.radii = [r(&s.radius_tl, on[0] && on[3]), r(&s.radius_tr, on[0] && on[1]), r(&s.radius_br, on[2] && on[1]), r(&s.radius_bl, on[2] && on[3])];
                        let width = |w: f32, i: usize| if on[i] { w } else { 0.0 };
                        let edges = Edges { top: width(s.border_top_width, 0), right: width(s.border_right_width, 1), bottom: width(s.border_bottom_width, 2), left: width(s.border_left_width, 3) };
                        // Tło układa się na całym elemencie, jakby jego kawałki z kolejnych wierszy leżały obok siebie.
                        let whole = (s.bg_image.is_some() && !(*first && *last)).then(|| {
                            let parts = b.lines.iter().enumerate().flat_map(|(i, l)| l.frags.iter().map(move |f| (i, f)));
                            let parts = parts.filter_map(|(i, f)| if let Frag::Box { owner: o, w, .. } = f { (o == owner).then_some((i, *w)) } else { None });
                            let (before, total) = parts.fold((0.0, 0.0), |(b, t), (i, w)| (if i < li { b + w } else { b }, t + w));
                            turn.rect((x - before, *y, total, *h)).into()
                        });
                        let clip = self.slice(self.clip_of[*owner], self.port_of(id, li));
                        self.decorate(s, shape.normalize(), [edges, Edges::default()], clip, false, whole);
                        self.frame(s, shape.normalize(), edges, clip);
                    }
                    Frag::Text { owner, x, y, w, .. } => self.paint_text(id, li, fi, *owner, (*x, *y, *w)),
                }
            }
        }
    }

    // --- Malowanie ---

    fn paint_text(&mut self, line_box: Id, line: usize, frag: usize, owner: Id, (x, y, w): (f32, f32, f32)) {
        let s = &*self.tree.boxes[owner].style;
        if !s.visible {
            return;
        }
        let clip = self.slice(self.clip_of[owner], self.port_of(line_box, line));
        let text = |color: Color, dx: f32, dy: f32| Draw::Text { owner: line_box, line: line as u32, frag: frag as u32, color, dx, dy };
        // Rozmyty cień tekstu przybliżamy tylko wtedy, gdy rozmycie jest małe.
        let turn = self.tree.turn(line_box);
        for sh in s.text_shadow.iter().flat_map(|l| l.iter()).rev().filter(|sh| sh.blur <= 1.0) {
            let (dx, dy) = turn.inverse().point((sh.x, sh.y));
            self.push(clip, text(sh.color.resolve(s.color), dx, dy));
        }
        let deco = self.decorated[owner].map(|d| self.tree.boxes[d].style.clone());
        if let Some(d) = &deco {
            self.paint_decoration(d, (x, y, w), turn, clip, decoration::UNDERLINE | decoration::OVERLINE);
        }
        if s.color.a > 0 {
            self.push(clip, text(s.color, 0.0, 0.0));
        }
        if let Some(d) = &deco {
            self.paint_decoration(d, (x, y, w), turn, clip, decoration::LINE_THROUGH);
        }
    }

    fn paint_decoration(&mut self, s: &Style, (x, y, w): (f32, f32, f32), turn: Turn, clip: u32, mask: u8) {
        let m = self.fonts.metrics(&spec(s));
        let t = s.decoration_thickness.unwrap_or(m.underline_size).max(1.0);
        for (bit, top) in [
            (decoration::UNDERLINE, y - m.underline_offset - t / 2.0),
            (decoration::OVERLINE, y - m.ascent),
            (decoration::LINE_THROUGH, y - m.x_height * 0.6 - t / 2.0),
        ] {
            if s.decoration_line & mask & bit == 0 {
                continue;
            }
            let color = s.decoration_color.resolve(s.color);
            let rect = Rect::from(turn.rect((x, top, w, t)));
            if matches!(s.decoration_style, BorderStyle::Dashed | BorderStyle::Dotted) {
                let widths = if turn.swap { [0.0, 0.0, 0.0, t] } else { [t, 0.0, 0.0, 0.0] };
                self.push(clip, Draw::Border { outer: rect.into(), widths, colors: [color; 4], styles: [s.decoration_style; 4] });
            } else {
                self.push(clip, Draw::Fill(rect.into(), color));
            }
        }
    }

    /// Kolumna i linia bazowa pierwszego wiersza w podzielonym pudełku.
    fn first_line(&self, id: Id, port: u32) -> Option<(u32, f32)> {
        let b = &self.tree.boxes[id];
        if let Some(l) = b.lines.first() {
            let y = l.frags.iter().find_map(|f| if let Frag::Text { y, .. } = f { Some(*y) } else { None })?;
            return Some((tree_pieces(self.tree, id).iter().find(|p| p.lines.1 > 0).map_or(port, |p| p.port), y));
        }
        let flow = b.children.iter().filter(|&&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c));
        flow.into_iter().find_map(|&c| self.first_line(c, self.tree.ports.get(&c).copied().unwrap_or(port)))
    }

    fn paint_marker(&mut self, id: Id) {
        let b = &self.tree.boxes[id];
        let (Some(m), true) = (&b.marker, b.style.visible) else { return };
        let mut own = self.ports.get(id).copied().unwrap_or(NONE);
        let sp = spec(&b.style);
        let runs = self.fonts.shape(m, &sp);
        let w: f32 = runs.iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum();
        let metrics = self.fonts.metrics(&sp);
        let turn = self.tree.turn(id);
        let line = |r: Rect| turn.inverse().rect((r.x0, r.y0, r.w(), r.h()));
        let (mut x, y, ..) = line(Rect::new(b.x, b.y, b.w, b.h));
        let (border, padding) = (turn.back(b.border), turn.back(b.padding));
        let mut base = b.baseline.unwrap_or(metrics.ascent) + y;
        let mut clip = self.clip_of[id];
        let pieces = tree_pieces(self.tree, id);
        if !pieces.is_empty()
            && let Some((port, y)) = self.first_line(id, pieces[0].port)
        {
            // Punktor idzie za pierwszym wierszem do jego kolumny.
            (base, clip, own) = (y, self.slice(clip, port), port);
            x = pieces.iter().find(|p| p.port == port).map_or(x, |p| line(part_of(b, p)).0);
        }
        if !self.shown(own) {
            return;
        }
        self.push(clip, Draw::Glyphs { x: x + border.left + padding.left - w, y: base, size: b.style.font_size, color: b.style.color, runs, turn });
    }

    fn paint_box(&mut self, id: Id, clip: u32) {
        let b = &self.tree.boxes[id];
        if matches!(b.kind, Kind::Inline | Kind::Text(_) | Kind::Break) || !b.style.visible {
            return;
        }
        let pieces = tree_pieces(self.tree, id);
        if pieces.is_empty() && self.only != NONE && !self.shown(self.ports[id]) {
            return;
        }
        if b.node.is_some() {
            self.list.targets.push(Target::Box { id: id as u32, clip });
        }
        if pieces.is_empty() {
            return self.paint_part(id, clip, Rect::new(b.x, b.y, b.w, b.h));
        }
        for p in pieces.iter().filter(|p| p.w > 0.0 && p.h > 0.0) {
            if !self.shown(p.port) {
                continue;
            }
            let part = part_of(b, p);
            let clip = self.slice(clip, p.port);
            if b.style.rare.decoration_clone {
                self.paint_part(id, clip, part);
                continue;
            }
            // Każda część pokazuje swój pas pudełka, które malujemy tak, jakby nikt go nie przeciął.
            let whole = Rect::new(part.x0 - p.skip.0, part.y0 - p.skip.1, b.w, b.h);
            let cut = |a: f32, b: f32, free: f32| if (a - b).abs() < 0.01 { free } else { a };
            let all = Rect::ALL;
            let band = Rect { x0: cut(part.x0, whole.x0, all.x0), y0: cut(part.y0, whole.y0, all.y0), x1: cut(part.x1, whole.x1, all.x1), y1: cut(part.y1, whole.y1, all.y1) };
            let clip = self.list.clip(band.into(), clip, Motion::None);
            self.paint_part(id, clip, whole);
        }
    }

    /// Maluje pudełko, jakby zajmowało `rect`.
    fn paint_part(&mut self, id: Id, clip: u32, rect: Rect) {
        let b = &self.tree.boxes[id];
        let (mut shape, style) = (self.shape_in(id, BgBox::Border, rect), b.style.clone());
        // Ramka zestawu pól biegnie przez środek legendy i przerywa się pod nią.
        let legend = self.tree.legend(id).map(|l| &self.tree.boxes[l]);
        if let Some(l) = legend {
            shape.rect.y0 += ((l.h + l.margin.v() - b.border.top) / 2.0).max(0.0);
        }
        self.decorate(&style, shape, [b.border, b.padding], clip, self.canvas == Some(id), None);
        // Wspólne krawędzie maluje raz cała tabela.
        let border = if b.merged { Edges::default() } else { b.border };
        if let Some(l) = legend {
            let r = shape.rect;
            let below = Rect::new(l.x, r.y0 + border.top, l.w, r.h());
            for part in [Rect { x1: l.x, ..r }, Rect { x0: l.x + l.w, ..r }, below] {
                let clip = self.list.clip(part.into(), clip, Motion::None);
                self.frame(&style, shape, border, clip);
            }
        } else {
            self.frame(&style, shape, border, clip);
        }
        // Wnętrze kontrolki, która pisze inaczej niż otoczenie, zna jej rodzaj tylko ze względu na wymiary.
        if b.node.is_some() {
            self.paint_widget(b.widget, shape, clip, &style);
        }
        if b.kind == Kind::Replaced
            && let Some(picture) = (self.replaced)(id)
        {
            let area = self.shape_in(id, BgBox::Content, rect);
            let (w, h) = (area.rect.w(), area.rect.h());
            let (iw, ih) = picture.natural().within((w, h));
            let (sx, sy) = (w / iw, h / ih);
            let k = match style.object_fit {
                ObjectFit::Fill => None,
                ObjectFit::Contain => Some(sx.min(sy)),
                ObjectFit::Cover => Some(sx.max(sy)),
                ObjectFit::None => Some(1.0),
                ObjectFit::ScaleDown => Some(sx.min(sy).min(1.0)),
            };
            let (tw, th) = k.map_or((w, h), |k| (iw * k, ih * k));
            let (px, py) = &style.object_position;
            let tile = Rect::new(area.rect.x0 + px.resolve(w - tw), area.rect.y0 + py.resolve(h - th), tw, th);
            self.push(clip, Draw::Image { shape: area, tile, repeat: (false, false), picture });
        }
    }

    /// Cienie i tło. `whole` to obszar, na którym układa się obraz tła, gdy pudełko jest tylko kawałkiem elementu.
    fn decorate(&mut self, s: &Style, outer: Shape, [border, padding]: [Edges; 2], clip: u32, canvas: bool, whole: Option<Rect>) {
        // Fragmenty śródliniowe nie mają własnej grupy, więc lepiej pominąć ikonę niż pokazać pełny prostokąt.
        if !s.visible || s.display == style::Display::Inline && masked(s) {
            return;
        }
        let less = |s: &Shape, e: &Edges| s.grow([-e.top, -e.right, -e.bottom, -e.left]);
        let inner = less(&outer, &border);
        let content = less(&inner, &padding);
        let shadows: &[Shadow] = s.box_shadow.as_deref().unwrap_or_default();
        for sh in shadows.iter().rev().filter(|sh| !sh.inset) {
            let mut shape = outer.grow([sh.spread; 4]);
            shape.rect = Rect { x0: shape.rect.x0 + sh.x, x1: shape.rect.x1 + sh.x, y0: shape.rect.y0 + sh.y, y1: shape.rect.y1 + sh.y };
            self.push(clip, Draw::Shadow { shape, hole: outer, blur: sh.blur, color: sh.color.resolve(s.color), inset: false });
        }
        let area = |b: BgBox| match b {
            BgBox::Border => outer,
            BgBox::Padding => inner,
            _ => content,
        };
        if s.bg_clip != BgBox::Text {
            let shape = area(s.bg_clip);
            let color = s.bg_color.resolve(s.color);
            if color.a > 0 && !canvas {
                self.push(clip, Draw::Fill(shape, color));
            }
            for (i, image) in s.bg_image.as_deref().unwrap_or_default().iter().enumerate().rev() {
                let tiles = Tiles { position: &s.bg_position, size: &s.bg_size, repeat: &s.bg_repeat };
                self.paint_tiles(&tiles, i, image, shape, whole.unwrap_or(area(s.bg_origin).rect), s.color, clip);
            }
        }
        for sh in shadows.iter().filter(|sh| sh.inset) {
            let mut shape = inner.grow([-sh.spread; 4]);
            shape.rect = Rect { x0: shape.rect.x0 + sh.x, x1: shape.rect.x1 + sh.x, y0: shape.rect.y0 + sh.y, y1: shape.rect.y1 + sh.y };
            self.push(clip, Draw::Shadow { shape, hole: inner, blur: sh.blur, color: sh.color.resolve(s.color), inset: true });
        }
    }

    /// Ramka i obrys.
    fn frame(&mut self, s: &Style, outer: Shape, border: Edges, clip: u32) {
        if !s.visible {
            return;
        }
        let widths = [border.top, border.right, border.bottom, border.left];
        let colors = [s.border_top_color, s.border_right_color, s.border_bottom_color, s.border_left_color].map(|c| c.resolve(s.color));
        if (0..4).any(|i| widths[i] > 0.0 && colors[i].a > 0) {
            let styles = [s.border_top_style, s.border_right_style, s.border_bottom_style, s.border_left_style];
            self.push(clip, Draw::Border { outer, widths, colors, styles });
        }
        if s.outline_width > 0.0 {
            let shape = outer.grow([s.outline_offset + s.outline_width; 4]);
            self.push(clip, Draw::Border { outer: shape, widths: [s.outline_width; 4], colors: [s.outline_color.resolve(s.color); 4], styles: [s.outline_style; 4] });
        }
    }

    /// Dokłada na koniec listy warstwy maski elementu.
    fn paint_mask(&mut self, id: Id, s: &Style) -> LayerMask {
        let r = &s.rare;
        let tiles = Tiles { position: &r.mask_position, size: &r.mask_size, repeat: &r.mask_repeat };
        let start = self.list.items.len();
        let layers = r.mask_image.iter().flat_map(|l| l.iter()).enumerate().map(|(i, image)| {
            let area = |l| self.shape(id, nth(l, i).unwrap_or(BgBox::Border));
            let (shape, origin) = (area(&r.mask_clip), area(&r.mask_origin).rect);
            // Obraz, którego nie ma, zakrywa cały element, tak jak w specyfikacji.
            self.paint_tiles(&tiles, i, image, shape, origin, s.color, 0);
            (self.list.items.len(), nth(&r.mask_composite, i).unwrap_or(Composite::Add))
        });
        LayerMask { start, layers: layers.collect(), luminance: r.mask_luminance.unwrap_or(false) }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_tiles(&mut self, tiles: &Tiles, i: usize, image: &Image, shape: Shape, area: Rect, current: Color, clip: u32) {
        let picture = match image {
            Image::None => return,
            Image::Url(u) => match (self.images)(u) {
                Some(p) => Some(p),
                None => return,
            },
            Image::Gradient(_) => None,
        };
        let (aw, ah) = (area.w(), area.h());
        let natural = picture.as_ref().map(Picture::natural).unwrap_or_default();
        let (nw, nh) = natural.within((aw, ah));
        let scaled = |k: f32| (nw * k, nh * k);
        let (w, h) = match nth(tiles.size, i) {
            None => (nw, nh),
            Some(BgSize::Cover) => scaled((aw / nw).max(ah / nh)),
            Some(BgSize::Contain) => scaled((aw / nw).min(ah / nh)),
            Some(BgSize::Size(w, h)) => {
                let get = |z: &Size, base: f32| if let Size::Len(l) = z { Some(l.resolve(base)) } else { None };
                match (get(&w, aw), get(&h, ah)) {
                    (Some(w), Some(h)) => (w, h),
                    (Some(w), None) => (w, natural.ratio.map_or(nh, |r| w / r)),
                    (None, Some(h)) => (natural.ratio.map_or(nw, |r| h * r), h),
                    (None, None) => (nw, nh),
                }
            }
        };
        if !(w > 0.0 && h > 0.0) {
            return;
        }
        let (px, py) = nth(tiles.position, i).unwrap_or((Len::ZERO, Len::ZERO));
        let tile = Rect::new(area.x0 + px.resolve(aw - w), area.y0 + py.resolve(ah - h), w, h);
        let repeat = nth(tiles.repeat, i).unwrap_or((true, true));
        let draw = match (picture, image) {
            (Some(picture), _) => Draw::Image { shape, tile, repeat, picture },
            (None, Image::Gradient(g)) => Draw::Gradient { shape, tile, repeat, gradient: g.clone(), current },
            _ => return,
        };
        self.push(clip, draw);
    }

    /// Miejsce pudełka, a przy malowaniu kolumna po kolumnie jego części.
    fn area(&self, id: Id) -> Rect {
        let b = &self.tree.boxes[id];
        let part = tree_pieces(self.tree, id).iter().find(|p| p.port == self.only);
        part.map_or(Rect::new(b.x, b.y, b.w, b.h), |p| part_of(b, p))
    }
}

/// Przekształcenie z CSS dla elementu o podanym pudełku.
pub fn css_transform(s: &Style, b: &Rect) -> Option<Matrix> {
    if !s.transformed() {
        return None;
    }
    let (w, h) = (b.w(), b.h());
    let (ox, oy) = (b.x0 + s.transform_origin.0.resolve(w), b.y0 + s.transform_origin.1.resolve(h));
    let rotate = |deg: f32| {
        let (sin, cos) = deg.to_radians().sin_cos();
        [cos, sin, -sin, cos, 0.0, 0.0]
    };
    let mut m = [1.0, 0.0, 0.0, 1.0, ox, oy];
    if let Some((x, y)) = &s.translate {
        m = mul(&m, &[1.0, 0.0, 0.0, 1.0, x.resolve(w), y.resolve(h)]);
    }
    m = mul(&mul(&m, &rotate(s.rotate)), &[s.scale.0, 0.0, 0.0, s.scale.1, 0.0, 0.0]);
    for t in s.transform.iter().flat_map(|l| l.iter()) {
        let step = match t {
            Transform::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, x.resolve(w), y.resolve(h)],
            Transform::Scale(x, y) => [*x, 0.0, 0.0, *y, 0.0, 0.0],
            Transform::Rotate(d) => rotate(*d),
            Transform::Skew(x, y) => [1.0, y.to_radians().tan(), x.to_radians().tan(), 1.0, 0.0, 0.0],
            Transform::Matrix(m) => *m,
        };
        m = mul(&m, &step);
    }
    Some(mul(&m, &[1.0, 0.0, 0.0, 1.0, -ox, -oy]))
}
