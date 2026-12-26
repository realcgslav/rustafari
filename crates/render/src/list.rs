//! Lista poleceń malowania w kolejności z CSS 2.1, dodatek E.

use crate::{
    reach::{Reaches, plain},
    Defs, Images, Picture, Replaced,
    effect::{Effect, effects},
    figure::{box_shape, clip_path, clip_shape, margin_shape},
    hit::Target,
    path::Path,
    scroll::{Clip, Follower, Motion, Scroll, Sticky, wide},
    shape::{Rect, Shape},
    space::{self, Plane, Space, css_transform},
};
use rf_css::{
    Color, Len, Style,
    style::{
        self, Attach, BgBox, BgSize, Blend, BorderImage, BorderStyle, ClipPath, Composite, Display, EdgeWidth, Emphasis, Filter, Float, Gradient, Image, ObjectFit, Overflow, Position, Rendering,
        LineStyle, RefBox, Repeat, Shadow, Size, Spread, Thickness, UnderlineAt, decoration,
    },
};
use rf_dom::FastMap;
use rf_layout::{Edges, Emphasized, Frag, Id, Kind, Mark, Natural, Piece, Tree, Turn, Widget, grows_back, scrolls_back, spec, symbol_size};
use rf_text::{Fonts, Run, Spec, Stance};
use std::{
    borrow::Cow,
    collections::HashSet,
    ops::Range,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

/// Przekształcenie afiniczne w kolejności z CSS: a, b, c, d, e, f.
pub type Matrix = [f32; 6];
pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Obrót wierszy jako przekształcenie.
pub(crate) fn matrix(turn: Turn) -> Matrix {
    let (x, y) = (turn.point((1.0, 0.0)), turn.point((0.0, 1.0)));
    [x.0, x.1, y.0, y.1, 0.0, 0.0]
}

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
    /// The box whose style gives this item its colour, or [`NONE`] when the colour comes from elsewhere.
    pub ink: u32,
    pub draw: Draw,
}

pub enum Draw {
    Fill(Shape, Color),
    Border { outer: Shape, widths: [f32; 4], colors: [Color; 4], styles: [BorderStyle; 4] },
    /// Cień zewnętrzny nie maluje pod `hole`, a wewnętrzny maluje tylko w nim.
    Shadow { shape: Shape, hole: Shape, blur: f32, color: Color, inset: bool },
    Gradient { shape: Shape, tile: Rect, tiling: Tiling, gradient: Rc<Gradient>, current: Color },
    Image { shape: Shape, tile: Rect, tiling: Tiling, picture: Picture },
    /// Tekst z układu: pudełko z wierszami, numer wiersza i części. Cień ma przesunięcie i rozmycie.
    Text { owner: Id, line: u32, frag: u32, color: Color, dx: f32, dy: f32, blur: f32 },
    /// Linia pod, nad lub przez część wiersza. `y` to jej góra, a `down` mówi, w którą stronę rośnie linia podwójna.
    /// `exact` to grubość podana przez autora. Domyślną linii ciągłej zaokrąglamy w dół.
    /// `span` to odcinek w poziomie, a `whole` to cała linia w tym wierszu, po której biegnie wzór kropek, kresek i fali.
    Line { owner: Id, line: u32, frag: u32, span: (f32, f32), whole: (f32, f32), y: f32, thick: f32, style: LineStyle, color: Color, down: f32, skip: bool, exact: bool, cast: Cast },
    /// Obrys ścieżki o podanej grubości. Zero oznacza wypełnienie.
    Path { path: Path, color: Color, width: f32 },
    /// Tekst spoza układu. Współrzędne sprzed obrotu wierszy, tak jak w układzie.
    Glyphs { x: f32, y: f32, size: f32, color: Color, runs: Vec<Run>, turn: Turn },
    /// Miejsce na kursor w polu tekstowym `Id`.
    Caret(Id),
    /// Grupa do elementu `end` (bez niego), malowana osobno.
    /// `origin` to róg elementu, którego dotyczy przekształcenie.
    Layer { end: usize, matrix: Plane, origin: (f32, f32), fixed: bool, owner: Option<Id>, fx: Box<Effects> },
}

impl Draw {
    /// Whether what it shows changes without any change of the list.
    fn is_fluid(&self) -> bool {
        matches!(self, Draw::Image { picture: Picture::Frame(_) | Picture::Canvas(_) | Picture::Film(_) | Picture::Controls(_), .. })
    }
}

/// The picture of a replaced element in its content `area`, as `object-fit` and its relatives say.
fn fitted(style: &Style, area: Rect, mut shape: Shape, picture: Picture) -> Draw {
    if matches!(picture, Picture::Wait(_)) {
        return Draw::Image { shape, tile: area, tiling: Tiling::default(), picture };
    }
    let (w, h) = (area.w(), area.h());
    let natural = picture.natural().by(style.rare.zoomed);
    let (pw, ph) = natural.within((w, h));
    let view = natural.w.zip(natural.h).and_then(|size| style.view_box(size));
    let [vx, vy, iw, ih] = view.unwrap_or([0.0, 0.0, pw, ph]);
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
    let tile = Rect::new(area.x0 + px.resolve(w - tw), area.y0 + py.resolve(h - th), tw, th);
    // The rest of the picture stays visible around the chosen part, wherever the box has room for it.
    let (kx, ky) = (tw / iw, th / ih);
    let tile = if (iw, ih) == (pw, ph) { tile } else { Rect::new(tile.x0 - vx * kx, tile.y0 - vy * ky, pw * kx, ph * ky) };
    if matches!(picture, Picture::Photo(_)) && !shape.rounded() {
        shape.rect = shape.rect.and(&tile);
    }
    Draw::Image { shape, tile, tiling: Tiling::of(style), picture }
}

/// Jak powtarza się obraz.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Tiling {
    pub repeat: (bool, bool),
    /// Odstęp między powtórzeniami.
    pub gap: (f32, f32),
    /// Czy obraz stoi w miejscu przy przewijaniu. Kafelek jest wtedy we współrzędnych okna.
    pub fixed: bool,
    /// Rozmiar, w którym układa się rysunek wektorowy, gdy kafelek go rozciąga.
    pub view: Option<(f32, f32)>,
    /// Wycinek obrazu (ułamki szerokości i wysokości), spoza którego nie wolno mieszać kolorów.
    pub part: Option<Rect>,
    /// Powiększony obraz pokazuje kwadratowe piksele zamiast je rozmywać.
    pub near: bool,
}

impl Tiling {
    fn of(s: &Style) -> Tiling {
        Tiling { near: matches!(s.rare.rendering, Rendering::Pixelated | Rendering::Crisp), ..Tiling::default() }
    }

    pub(crate) fn scaled(self, m: &Matrix) -> Tiling {
        Tiling { gap: (self.gap.0 * m[0], self.gap.1 * m[3]), ..self }
    }
}

/// Co dzieje się z gotową grupą, w kolejności ze specyfikacji: filtry, przycięcie, maska, przezroczystość i mieszanie.
pub struct Effects {
    pub filter: Vec<Effect>,
    /// Kształt z `clip-path` i czy obowiązuje reguła parzystości.
    pub clip: Option<(Path, bool)>,
    pub mask: Option<LayerMask>,
    pub opacity: f32,
    pub blend: Blend,
    /// Obszar, w którym filtry działają na to, co leży pod grupą.
    pub backdrop: Option<(Shape, Vec<Effect>)>,
    /// Czy `backdrop-filter` wewnątrz nie widzi tego, co jest pod grupą, choć nie wynika to z innych efektów.
    pub bounded: bool,
}

impl Default for Effects {
    fn default() -> Self {
        Effects { filter: vec![], clip: None, mask: None, opacity: 1.0, blend: Blend::Normal, backdrop: None, bounded: false }
    }
}

/// Maska grupy: elementy listy od `start`, podzielone na warstwy od wierzchniej do spodniej.
pub struct LayerMask {
    pub start: usize,
    /// Koniec warstwy, sposób łączenia z tym, co pod nią, i czy liczy się jasność zamiast alfy.
    pub layers: Vec<(usize, Composite, bool)>,
}

pub struct List {
    pub items: Vec<Item>,
    pub clips: Vec<Clip>,
    pub background: Color,
    /// Czy strona używa `mix-blend-mode`, a sama nie ma koloru tła.
    pub(crate) bare: bool,
    /// Whether there are frames, canvases or films, which change without a change of the list.
    pub(crate) fluid: bool,
    /// Czy kolor tła podała sama strona.
    pub(crate) backed: bool,
    /// Whether something here refers to a clip, mask or filter from the document, which may change
    /// without a trace in any box when styles are computed again. A movement of boxes alone never changes them.
    pub linked: bool,
    /// The box that gives the page its background.
    canvas: Option<Id>,
    /// Inny dla każdej listy i po każdym przewinięciu.
    pub issue: u64,
    /// Grupy zmienione przez `retouch` i numer ostatniej zmiany każdej z nich.
    touched: Vec<(usize, u64)>,
    /// How many times the finished list was changed in place.
    pub stamp: u64,
    /// Rozmiar przewijanej treści.
    pub width: f32,
    pub height: f32,
    /// Czy strona pozwala się przewijać w poziomie i w pionie.
    pub free: [bool; 2],
    /// Lewy górny róg treści. Bywa ujemny w piśmie, które biegnie od prawej albo w górę.
    pub start: (f32, f32),
    /// How many boxes the last plan had to look at.
    pub looked: usize,
    pub(crate) targets: Vec<Target>,
    /// Elementy i teksty leżące w przyklejonych elementach śródliniowych i ich obszary.
    pub stuck: FastMap<Id, u32>,
    pub(crate) plan: Plan,
    filled: bool,
    /// The heights of the page the commands cover.
    zone: (f32, f32),
}

/// Rozmieszczenie obrazów tła albo maski, po jednej wartości na warstwę.
pub struct Tiles<'a> {
    pub position: &'a style::List<(Len, Len)>,
    pub size: &'a style::List<BgSize>,
    pub repeat: &'a style::List<(Repeat, Repeat)>,
    /// Warstwy, które układają się względem okna.
    pub attach: &'a style::List<Attach>,
    /// See [`Tiling::near`].
    pub near: bool,
    /// `zoom` enlarges the natural size of a picture.
    pub zoom: f32,
}

/// Where the only background image of a box lies. It knows nothing about unusual cases, so the result has to be compared
/// with what is in the list.
fn grounds(tree: &Tree, id: Id, s: &Style, draw: &Draw) -> Option<(Rect, Tiling)> {
    let (b, r) = (&tree.boxes[id], &s.rare);
    let natural = if let Draw::Image { picture, .. } = draw { picture.natural() } else { Default::default() };
    let tiles = Tiles { position: &r.bg_position, size: &r.bg_size, repeat: &r.bg_repeat, attach: &None, near: Tiling::of(s).near, zoom: r.zoomed };
    let area = Rect::new(b.x + b.border.left, b.y + b.border.top, b.w - b.border.h(), b.h - b.border.v());
    r.bg_image.as_ref().filter(|l| l.len() == 1).and_then(|_| tiles.place(0, &natural.by(r.zoomed), &area))
}

fn absolute(s: &Style) -> bool {
    matches!(s.position, Position::Absolute | Position::Fixed)
}

/// Obszar z właściwości `clip`. `auto` oznacza krawędź ramki.
fn clip_rect(s: &Style, b: &Rect) -> Option<Rect> {
    let [t, r, bottom, l] = s.clip?;
    let at = |v: Option<f32>, start: f32, auto: f32| v.map_or(auto, |v| start + v);
    Some(Rect { x0: at(l, b.x0, b.x0), y0: at(t, b.y0, b.y0), x1: at(r, b.x0, b.x1), y1: at(bottom, b.y0, b.y1) })
}

/// The shape of `clip-path` or `clip` in page coordinates. `area` gives the boxes of the element.
fn cut(s: &Style, area: impl Fn(RefBox) -> Shape) -> Option<(Path, bool)> {
    if s.rare.clip_path.is_some() {
        return clip_path(s, area);
    }
    clip_rect(s, &area(RefBox::Border).rect).filter(|_| absolute(s)).map(|r| (Shape::from(r).path(), false))
}

impl Tiles<'_> {
    /// Pierwszy kafelek obrazu warstwy `i` w obszarze `area` i sposób powtarzania. `None`, gdy nie ma rozmiaru.
    pub fn place(&self, i: usize, natural: &Natural, area: &Rect) -> Option<(Rect, Tiling)> {
        let (aw, ah) = (area.w(), area.h());
        let (nw, nh) = natural.within((aw, ah));
        // Obraz bez proporcji wypełnia cały obszar.
        let scaled = |k: f32| if natural.ratio.is_some() { (nw * k, nh * k) } else { (aw, ah) };
        let (mut w, mut h) = match nth(self.size, i) {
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
            return None;
        }
        let (rx, ry) = nth(self.repeat, i).unwrap_or((Repeat::Repeat, Repeat::Repeat));
        // `round` dopasowuje rozmiar tak, by zmieściła się całkowita liczba powtórzeń.
        let round = |size: f32, base: f32| base / (base / size).round().max(1.0);
        let auto = |x: bool| match nth(self.size, i) {
            None => true,
            Some(BgSize::Size(w, h)) => if x { w == Size::Auto } else { h == Size::Auto },
            _ => false,
        };
        if rx == Repeat::Round {
            let new = round(w, aw);
            if auto(false) && ry != Repeat::Round {
                h *= new / w;
            }
            w = new;
        }
        if ry == Repeat::Round {
            let new = round(h, ah);
            if auto(true) && rx != Repeat::Round {
                w *= new / h;
            }
            h = new;
        }
        let (px, py) = nth(self.position, i).unwrap_or((Len::ZERO, Len::ZERO));
        // Początek, powtarzanie i odstęp na jednej osi. `space` rozkłada wolne miejsce między powtórzenia.
        let axis = |how: Repeat, at: &Len, size: f32, base: f32| {
            let n = (base / size).floor();
            match how {
                Repeat::Space if n >= 2.0 => (0.0, true, (base - n * size) / (n - 1.0)),
                Repeat::Space | Repeat::No => (at.resolve(base - size), false, 0.0),
                _ => (at.resolve(base - size), true, 0.0),
            }
        };
        let ((x, repeat_x, gap_x), (y, repeat_y, gap_y)) = (axis(rx, &px, w, aw), axis(ry, &py, h, ah));
        let tile = Rect::new(area.x0 + x, area.y0 + y, w, h);
        let tiling = Tiling { repeat: (repeat_x, repeat_y), gap: (gap_x, gap_y), near: self.near, ..Tiling::default() };
        Some((tile, tiling))
    }
}

/// Wartość dla warstwy `i`. Za krótka lista zaczyna się od nowa.
pub fn nth<T: Clone>(l: &style::List<T>, i: usize) -> Option<T> {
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

/// Przesunięcie i rozmycie cienia. Same zera to zwykłe malowanie.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Cast {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
}

/// Grupa w czasie przechodzenia przez jej treść.
#[derive(Clone)]
struct Nest {
    /// Its box.
    id: u32,
    /// Przycinanie wokół grupy.
    clip: u32,
    /// The element has a transform, even one that is still being animated.
    turned: bool,
    plane: Option<Plane>,
    /// Stoi w oknie, niezależnie od przewinięcia strony.
    fixed: bool,
    /// Jej treść nie powiększa niczego na zewnątrz.
    shut: bool,
}

/// Zakresy wierszy z kawałkami elementu śródliniowego i prostokąt, w którym się mieszczą.
#[derive(Default)]
struct Span {
    rows: Vec<(Id, usize, usize)>,
    rect: Option<Rect>,
}

/// The reach of what follows the window, which no clipping of its ancestors changes.
const WHOLE: (f32, f32) = (f32::NEG_INFINITY, f32::INFINITY);
/// The reach of what moves by itself: with a transform or in a scrolled area.
const LOOSE: (f32, f32) = (f32::MIN, f32::MAX);
const NOWHERE: (f32, f32) = (f32::MAX, f32::MIN);

fn both(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    (a.0.min(b.0), a.1.max(b.1))
}

/// Whether the box can paint away from its place in the page. A filter may also throw a shadow at any distance,
/// and an animation may take the box anywhere before the next list.
fn roams(s: &Style) -> bool {
    s.transformed() || s.rare.moves.as_ref().is_some_and(|m| m.animation_name.is_some()) || s.rare.lifted.0 || s.rare.filter.is_some() || s.rare.border_image.is_some()
}

/// How far the shadows and the outline stick out, at most. `box-shadow: 0 0 0 9999px` is a common way to darken a page.
/// Letters and blurs that stick out by less than a window need no care, because commands are made with a much larger margin.
fn swell(s: &Style) -> f32 {
    let shadows = [&s.box_shadow, &s.text_shadow].into_iter().flat_map(|l| l.iter()).flat_map(|l| l.iter());
    shadows.map(|s| s.y.abs() + s.spread.max(0.0) + 2.0 * s.blur).fold((s.outline_width + s.outline_offset).max(0.0), f32::max)
}

/// What one pass over the tree finds out for painting. It stays with the list, which can then be filled again without that pass.
#[derive(Default)]
pub(crate) struct Plan {
    pub(crate) clip_of: Vec<u32>,
    /// The heights each box paints at, together with everything inside it: one of the constants below, when they can change
    /// without a new plan, or nothing at all, when what paints it is another box. They count from the top of the box
    /// ([`Plan::reach_of`]), so they stay true when it moves.
    reach: Vec<(f32, f32)>,
    /// Whether some box has started to move since, so its reach is no longer true.
    whole: bool,
    /// The innermost group around each box, not counting its own, or [`NONE`].
    around: Vec<u32>,
    /// Przycinanie treści kontenerów, które mają linie w odstępach.
    within: FastMap<Id, u32>,
    /// Pudełko, od którego tekst bierze podkreślenie, albo [`NONE`].
    decorated: Vec<u32>,
    /// Następny element na zewnątrz, który też dekoruje ten sam tekst.
    outer_line: FastMap<Id, Id>,
    /// Poziom `z-index` pudełek malowanych poza zwykłą kolejnością.
    level: Vec<Option<i32>>,
    /// Czy wśród potomków są pudełka malowane osobno i pływające. Pozwala pominąć całe gałęzie.
    holds: Vec<(bool, bool)>,
    /// Pozycjonowane części tabel ze wspólnymi krawędziami. Ich tło zakrywa linie, więc trzeba je tam powtórzyć.
    ruled: FastMap<Id, Id>,
    /// Przycinanie pudełek w układzie kolumn, osobne dla każdej części. Klucz to obszar pierwszej.
    sliced: FastMap<u32, Slices>,
    /// Elementy, dla których obszarem odniesienia `position: fixed` jest któryś z przodków.
    anchored: Vec<Id>,
    /// Kolumna każdego pudełka. Puste na stronie bez kolumn.
    ports: Vec<u32>,
    /// Czy na stronie jest `mix-blend-mode`. Wtedy każdy kontekst jest grupą, bo mieszanie nie wychodzi poza niego.
    blends: bool,
    /// Czy cokolwiek na stronie wychodzi z jej płaszczyzny. Bez tego wystarczą macierze 2D.
    deep: bool,
    /// Pudełka nadrzędne, potrzebne tylko w trzech wymiarach.
    above: Vec<Id>,
    /// Element śródliniowy malowany jako osobna grupa, do którego należy pudełko.
    group: FastMap<Id, Id>,
    /// Wiersze i obrys pozycjonowanych elementów śródliniowych. Maluje się je razem z innymi pozycjonowanymi, poza kolejnością wierszy.
    spans: FastMap<Id, Span>,
    /// Elements with a fixed background inside a transformed one, where it scrolls like any other.
    unfixed: HashSet<Id>,
    /// Grupa, w której leży grupa śródliniowa.
    outer: FastMap<Id, Option<Id>>,
    /// The areas of the plan. Filling may add more after them.
    clips: usize,
    /// What the pass knew when it came to the boxes whose content can change alone.
    seams: FastMap<Id, Seam>,
    /// How many areas have been added since the pass.
    added: usize,
    /// Boxes with nothing special in them, which a new plan can pass by when nothing in them has changed.
    easy: FastMap<Id, Easy>,
    /// Whether some box no longer has the style that the plan counted on. Finished commands can still be painted.
    stale: bool,
}

/// A box with only plain content in the flow: nothing in it makes an area or a group, or is painted out of order.
/// All that the plan says of it depends on this, and all that the boxes around want to know is where the content reaches.
struct Easy {
    clip: u32,
    /// The column that all of it is in.
    port: u32,
    deco: Option<Id>,
    around: u32,
    item: bool,
    /// Relative to the corner of the box.
    land: Rect,
}

/// The least number of boxes inside worth an entry in [`Plan::easy`].
const EASY: usize = 16;

/// Enough to go through one box again.
struct Seam {
    way: Way,
    /// The boxes around it, from the root.
    above: Vec<Id>,
    /// How far the content reached in the scrolled areas around it, and in the page (zero).
    lands: Vec<(u32, Rect)>,
}

/// What is passed down on the way to a box.
#[derive(Clone)]
struct Way {
    /// The areas for boxes in the flow, absolute and fixed ones.
    clips: (u32, u32, u32),
    /// Child of a flexible box or a grid.
    item: bool,
    /// The content of the containing block for `position: sticky`: its place, box and area.
    area: (Rect, Id, u32),
    port: u32,
    held: bool,
    glued: bool,
    loose: bool,
    nest: Vec<Nest>,
}

/// Finds the plan.
struct Planner<'a> {
    tree: &'a Tree,
    list: &'a mut List,
    /// Pudełko, którego `overflow` dotyczy całej strony, a nie jego samego.
    page: Id,
    /// Czy któryś z przodków jest obszarem odniesienia dla `position: fixed`.
    held: bool,
    /// Grupy, w których leży element, od zewnętrznej.
    nest: Vec<Nest>,
    /// Czy element leży w śródliniowym z `position: sticky`.
    glued: bool,
    /// Whether the element is inside something that moves by itself.
    loose: bool,
    /// The boxes around the element, and where the content of those that have a [`Seam`] reaches.
    above: Vec<Id>,
    lands: Vec<Vec<(u32, Rect)>>,
    /// Whether what the last plan says of settled boxes still holds.
    again: bool,
    /// Whether some box has a style that the kind of plan being made doesn't allow for.
    odd: bool,
    /// About the boxes passed since the innermost one that is still open: whether all are [`Easy`], how many there were
    /// and where they reach.
    calm: bool,
    passed: usize,
    land: Rect,
}

/// Paints by the plan.
pub(crate) struct Builder<'a> {
    pub(crate) tree: &'a Tree,
    fonts: &'a Fonts,
    images: Images<'a>,
    replaced: Replaced<'a>,
    defs: &'a mut dyn Defs,
    pub(crate) list: &'a mut List,
    pub(crate) reaches: Reaches,
    page: Id,
    /// Scrolled boxes whose bars wait, each with the element after which its bar is painted.
    late: Vec<(Id, Id)>,
    /// Kolumna, do której ogranicza się malowanie. Każda część przekształconego pudełka ma własną macierz, więc i warstwę.
    only: u32,
    /// Element z `preserve-3d`, którego grupa jest właśnie malowana.
    room: Option<Id>,
}

/// The geometry of the list, still without a single command: where things are clipped and scrolled, and how large the page is.
/// Scripts ask for positions far more often than anybody paints, so [`List::fill`] adds the rest only for a frame.
pub fn arrange(tree: &Tree) -> List {
    let n = tree.boxes.len();
    let deep = tree.boxes.iter().any(|b| b.node.is_some() && space::deep(&b.style));
    let known = Plan {
        clip_of: vec![0; n],
        around: vec![NONE; n],
        reach: vec![NOWHERE; n],
        decorated: vec![NONE; n],
        level: vec![None; n],
        holds: vec![(false, false); n],
        ports: if tree.ports.is_empty() { Vec::new() } else { vec![NONE; n] },
        blends: tree.boxes.iter().any(|b| b.style.rare.blend != Blend::Normal),
        deep,
        above: if deep { tree.parents() } else { Vec::new() },
        ..Plan::default()
    };
    plan(tree, known, false).0
}

/// [`arrange`] after another layout of the same tree. Of the boxes that are as they were for the `old` list, or have only
/// moved as a whole, it looks at the outermost ones.
pub fn rearrange(tree: &Tree, old: Option<List>) -> List {
    let known = old.map(|l| l.plan).filter(|p| tree.has_settled() && !(p.stale || p.whole || p.deep || p.blends));
    let simple = tree.unseen.is_empty() && tree.trimmed.is_empty() && tree.followers.is_empty();
    let Some(p) = known.filter(|_| simple) else { return arrange(tree) };
    let n = tree.boxes.len();
    let sized = |mut v: Vec<u32>, z| {
        v.resize(n, z);
        v
    };
    let (mut reach, mut level, mut holds) = (p.reach, p.level, p.holds);
    reach.resize(n, NOWHERE);
    level.resize(n, None);
    holds.resize(n, (false, false));
    let ports = if tree.ports.is_empty() { Vec::new() } else { sized(p.ports, NONE) };
    let known = Plan { clip_of: sized(p.clip_of, 0), ports, around: sized(p.around, NONE), decorated: sized(p.decorated, NONE), reach, level, holds, outer_line: p.outer_line, easy: p.easy, ..Plan::default() };
    let (list, odd) = plan(tree, known, true);
    if odd { arrange(tree) } else { list }
}

/// Goes through the tree. Also tells whether there is something in it that `known` doesn't allow for.
fn plan(tree: &Tree, known: Plan, again: bool) -> (List, bool) {
    let root = tree.root;
    let mut list = List { items: Vec::new(), clips: vec![Clip::default()], background: Color { r: 255, g: 255, b: 255, a: 255 }, bare: false, fluid: false, backed: false, linked: false, canvas: None, issue: 0, touched: Vec::new(), stamp: 0, width: 0.0, height: 0.0, free: [true; 2], start: (0.0, 0.0), looked: 0, targets: Vec::new(), stuck: FastMap::default(), plan: known, filled: false, zone: WHOLE };
    let mut b = Planner { tree, list: &mut list, page: root, held: false, nest: Vec::new(), glued: false, loose: false, above: Vec::new(), lands: Vec::new(), again, odd: false, calm: true, passed: 0, land: Rect::NOTHING };
    b.rule(tree.rules.keys().copied());
    // Tło strony pochodzi z `<html>`, a gdy go nie ma, z `<body>`.
    let color = |id: Id| tree.boxes[id].style.bg_color.resolve(tree.boxes[id].style.color);
    let source = [root].into_iter().chain(tree.body()).find(|&i| color(i).a > 0 || tree.boxes[i].style.rare.bg_image.iter().flat_map(|l| l.iter()).any(|v| *v != Image::None));
    if let Some(id) = source {
        if !grouped(&tree.boxes[root].style) {
            b.list.background = Some(color(id)).filter(|c| c.a > 0).unwrap_or(b.list.background);
        }
        b.list.canvas = Some(id);
    }
    // A page that asks for dark colours but paints no background gets the one Chrome gives it.
    if tree.boxes[root].style.dark && source.is_none_or(|id| color(id).a == 0) {
        b.list.background = Color::rgb(0x12, 0x12, 0x12);
    }
    b.list.backed = source.is_some_and(|id| color(id).a > 0) && !grouped(&tree.boxes[root].style);
    b.list.bare = b.list.plan.blends && !b.list.backed;
    b.page = tree.page();
    let free = |o: Overflow| !matches!(o, Overflow::Hidden | Overflow::Clip);
    b.list.free = [free(tree.boxes[b.page].style.overflow_x), free(tree.boxes[b.page].style.overflow_y)];
    b.prepare(root, (0, 0, 0), None, false, (Rect::default(), root, 0), NONE);
    b.hold_anchors();
    let odd = b.odd;
    list.plan.clips = list.clips.len();
    list.renew();
    (list, odd)
}

impl List {
    /// Whether the commands are enough to paint `window` and its surroundings.
    pub fn covers(&self, window: &Rect) -> bool {
        let margin = 2.0 * window.h();
        self.filled && (self.zone == WHOLE || self.straight() && self.zone.0 <= window.y0 - margin && self.zone.1 >= window.y1 + margin)
    }

    /// Whether everything in areas that only a script can scroll is where the layout has put it.
    fn straight(&self) -> bool {
        self.clips.iter().all(|c| !matches!(&c.motion, Motion::Scroll(s) if !s.user.1 && s.offset.1 != 0.0))
    }

    /// Whether the commands leave the box out, because it is far from the window.
    fn far(&self, tree: &Tree, id: Id) -> bool {
        let r = self.plan.reach_of(tree, id);
        r.0 <= r.1 && (r.1 < self.zone.0 || r.0 > self.zone.1)
    }

    /// Makes the commands and what the mouse can hit, without what lies more than a few windows away from `window`:
    /// a long page has a hundred windows, and one is seen. The places of areas have to be settled before it and after it.
    pub fn fill(&mut self, tree: &Tree, window: &Rect, fonts: &Fonts, images: Images, replaced: Replaced, defs: &mut dyn Defs) {
        self.empty();
        let margin = 4.0 * window.h();
        let ends = (window.y0 - margin, window.y1 + margin);
        // Nothing can be scrolled to beyond the ends of the page.
        self.zone = match self.plan.whole || !self.straight() {
            true => WHOLE,
            false => (if ends.0 <= self.start.1 { WHOLE.0 } else { ends.0 }, if ends.1 >= self.height { WHOLE.1 } else { ends.1 }),
        };
        Builder { tree, fonts, images, replaced, defs, list: self, reaches: Reaches::default(), page: tree.page(), late: Vec::new(), only: NONE, room: None }.context(tree.root);
        self.items.shrink_to_fit();
        self.filled = true;
    }

    /// Takes the commands out, because something else has to be painted now, though in the same places.
    pub fn empty(&mut self) {
        self.items.clear();
        self.targets.clear();
        self.touched.clear();
        self.clips.truncate(self.plan.clips);
        for c in &mut self.clips {
            if let Motion::Scroll(s) = &mut c.motion {
                s.thumbs = [None; 2];
            }
        }
        (self.fluid, self.linked, self.filled) = (false, false, false);
        self.renew();
    }

    /// Brings the plan up to date after a layout that stayed inside the boxes `anew`, and takes the commands out.
    /// Returns the first of the areas made for it. `None`: the plan has to be made from the beginning.
    pub fn mend(&mut self, tree: &Tree, anew: &[Id]) -> Option<usize> {
        self.empty();
        let first = self.clips.len();
        if self.plan.stale || self.plan.deep || !tree.followers.is_empty() || self.plan.added > 1000 {
            return None;
        }
        // Until it is done, the plan is neither the old one nor the new one.
        self.plan.stale = true;
        anew.iter().try_for_each(|&id| self.mend_one(tree, id))?;
        self.plan.stale = false;
        self.plan.added += self.clips.len() - first;
        self.plan.clips = self.clips.len();
        self.renew();
        Some(first)
    }

    /// Notes that a style changed behind the back of the plan, which tells it where groups begin and what moves them.
    pub fn restyled(&mut self, old: &Style, new: &Style) {
        let part = |s: &Style| (layered(s), grouped(s), clustered(s), roams(s), s.transformed());
        let moves = |s: &Style| (s.transform.clone(), s.translate.clone(), s.rotate.clone(), s.scale.clone());
        self.plan.stale |= part(old) != part(new) || !(old.rare.lifted.0 && new.rare.lifted.0) && moves(old) != moves(new);
    }

    /// Whether new commands need a new plan first.
    pub fn is_stale(&self) -> bool {
        self.plan.stale && !self.filled
    }

    fn mend_one(&mut self, tree: &Tree, id: Id) -> Option<()> {
        let Seam { way, above, lands } = self.plan.seams.remove(&id)?;
        let mut inside = vec![id];
        let mut i = 0;
        while i < inside.len() {
            inside.extend(&tree.boxes[inside[i]].children);
            i += 1;
        }
        let odd = |s: &Style| space::deep(s) || s.rare.blend != Blend::Normal && !self.plan.blends;
        if way.port != NONE || inside.iter().any(|&i| odd(&tree.boxes[i].style)) {
            return None;
        }
        let n = tree.boxes.len();
        let p = &mut self.plan;
        p.clip_of.resize(n, 0);
        p.around.resize(n, NONE);
        p.reach.resize(n, NOWHERE);
        p.decorated.resize(n, NONE);
        p.level.resize(n, None);
        p.holds.resize(n, (false, false));
        p.ports.resize(if p.ports.is_empty() { 0 } else { n }, NONE);
        // The group of a box around goes on for its children.
        let group = p.group.get(&id).copied();
        for &i in &inside {
            (p.level[i], p.holds[i]) = (None, (false, false));
            p.outer_line.remove(&i);
            p.within.remove(&i);
            p.ruled.remove(&i);
            p.spans.remove(&i);
            p.unfixed.remove(&i);
            p.group.remove(&i);
            p.outer.remove(&i);
            p.seams.remove(&i);
            self.stuck.remove(&i);
        }
        p.anchored.retain(|i| !inside.contains(i));
        group.into_iter().for_each(|g| _ = p.group.insert(id, g));
        // Areas of boxes that are gone, or are about to get new ones, stay as places where nothing moves.
        let here: HashSet<Id> = inside.iter().copied().collect();
        for c in &mut self.clips {
            if matches!(&c.motion, Motion::Scroll(s) if here.contains(&s.id) || tree.boxes[s.id].kind == Kind::Break) {
                c.motion = Motion::None;
            }
        }
        let deco = above.last().map(|&a| self.plan.decorated[a]).filter(|&d| d != NONE).map(|d| d as Id);
        let page = tree.page();
        let mut b = Planner { tree, list: &mut *self, page, held: way.held, nest: way.nest, glued: way.glued, loose: way.loose, above, lands: Vec::new(), again: false, odd: false, calm: true, passed: 0, land: Rect::NOTHING };
        b.rule(inside.iter().copied().filter(|i| tree.rules.contains_key(i)));
        b.prepare(id, way.clips, deco, way.item, way.area, way.port);
        let above = b.above;
        let (level, holds, reach) = (self.plan.level[id].is_some(), self.plan.holds[id], self.plan.reach_of(tree, id));
        for &a in &above {
            let h = &mut self.plan.holds[a];
            *h = (h.0 || holds.0 || level, h.1 || holds.1 || tree.is_float(id));
            // More than needed only costs a few commands.
            let all = both(self.plan.reach_of(tree, a), reach);
            self.plan.set_reach(tree, a, all);
        }
        let new = self.plan.seams.get(&id)?.lands.clone();
        for a in &above {
            if let Some(s) = self.plan.seams.get_mut(a) {
                new.iter().for_each(|&(clip, r)| land(&mut s.lands, clip, r));
            }
        }
        // What the old content alone stretched has to shrink, and only a whole pass knows how far.
        let root = &tree.boxes[tree.root];
        let shrinks = lands.iter().any(|(clip, old)| {
            let new = new.iter().find(|l| l.0 == *clip).map(|l| l.1);
            let (now, least) = match &self.clips[*clip as usize].motion {
                Motion::Scroll(s) => {
                    let (r, edge) = (&self.clips[*clip as usize].shape.rect, |back: bool, end: f32, none: f32| if back { none } else { end });
                    let back = |back: bool, end: f32| if back { end } else { f32::MAX };
                    (Rect { x0: back(s.back.0, s.content.0), y0: back(s.back.1, s.content.1), x1: edge(s.back.0, s.content.0, f32::MAX), y1: edge(s.back.1, s.content.1, f32::MAX) }, *r)
                }
                _ => (Rect { x0: self.start.0, y0: self.start.1, x1: self.width, y1: self.height }, Rect { x0: root.x.min(0.0), y0: root.y.min(0.0), x1: root.x + root.w, y1: root.y + root.h }),
            };
            let lost = |old: f32, new: Option<f32>, now: f32, least: f32| old >= now - 0.01 && old > least && new.is_none_or(|n| n < old);
            lost(old.x1, new.map(|r| r.x1), now.x1, least.x1) || lost(old.y1, new.map(|r| r.y1), now.y1, least.y1)
                || lost(-old.x0, new.map(|r| -r.x0), -now.x0, -least.x0) || lost(-old.y0, new.map(|r| -r.y0), -now.y0, -least.y0)
        });
        (!shrinks).then_some(())
    }

    /// The area a box is in, counted inside its innermost group.
    pub fn clip_of(&self, tree: &Tree, id: Id) -> u32 {
        if self.plan.layer(tree, id) { 0 } else { self.plan.clip_of[id] }
    }

    /// The area the rows of a box are in.
    pub fn clip_of_lines(&self, tree: &Tree, id: Id) -> u32 {
        let clip = self.plan.rows(tree, id);
        self.plan.sliced.get(&clip).and_then(|s| s.parts.first()).map_or(clip, |p| p.1)
    }

    /// The groups a box is in, from the innermost. The first may be its own.
    pub(crate) fn groups<'a>(&'a self, tree: &'a Tree, id: Id) -> impl Iterator<Item = Id> + 'a {
        let first = if self.plan.layer(tree, id) { id as u32 } else { self.plan.around[id] };
        let known = |g: u32| (g != NONE).then_some(g as Id);
        std::iter::successors(known(first), move |&g| known(self.plan.around[g])).filter(|&g| g != tree.root)
    }

    /// Whether the group of a box stands still in the window.
    pub(crate) fn still(&self, tree: &Tree, id: Id) -> bool {
        tree.boxes[id].style.position == Position::Fixed && !self.plan.anchored.contains(&id)
    }

    /// The rectangle of a box as the window shows it when the page is scrolled by `scroll`, with everything that has moved it.
    pub fn in_window(&self, tree: &Tree, id: Id, scroll: (f32, f32)) -> Rect {
        let r = area(tree, id);
        self.placed(tree, id, moved_by(tree, id, &r).filter(|_| self.plan.layer(tree, id)).map_or(r, |p| p.bounds(&r)), scroll)
    }

    /// The same for any rectangle that goes with the box and already has its own transform.
    pub fn placed(&self, tree: &Tree, id: Id, r: Rect, scroll: (f32, f32)) -> Rect {
        let by = |r: Rect, t: (f32, f32)| Rect { x0: r.x0 + t.0, y0: r.y0 + t.1, x1: r.x1 + t.0, y1: r.y1 + t.1 };
        let mut r = by(r, self.clips[self.clip_of(tree, id) as usize].total);
        for g in self.groups(tree, id) {
            let moved = moved_by(tree, g, &area(tree, g)).filter(|_| g != id);
            r = by(moved.map_or(r, |p| p.bounds(&r)), self.clips[self.plan.clip_of[g] as usize].total);
            if self.still(tree, g) {
                return r;
            }
        }
        by(r, (-scroll.0, -scroll.1))
    }

    /// Whether something around the box moves by itself, so that its place in the window says nothing about the next moment.
    pub fn is_carried(&self, tree: &Tree, id: Id) -> bool {
        self.groups(tree, id).any(|g| g != id && lively(&tree.boxes[g].style))
    }

    /// How far the groups around a box have moved it, and whether one of them stands still in the window.
    /// `clip_of` tells only what happens inside the innermost one.
    pub fn carried(&self, tree: &Tree, id: Id) -> ((f32, f32), bool) {
        let mut by = (0.0, 0.0);
        for g in self.groups(tree, id) {
            let t = self.clips[self.plan.clip_of[g] as usize].total;
            by = (by.0 + t.0, by.1 + t.1);
            if self.still(tree, g) {
                return (by, true);
            }
        }
        (by, false)
    }

    /// In which directions a fixed box goes with the page all the same, because it follows an anchor there.
    pub fn follows_page(&self, tree: &Tree, id: Id) -> (bool, bool) {
        let clips = |c: u32| std::iter::successors(Some(c), |&c| (c != 0).then(|| self.clips[c as usize].parent));
        self.groups(tree, id).flat_map(|g| clips(self.plan.clip_of[g])).fold((false, false), |on, c| match &self.clips[c as usize].motion {
            Motion::Follow(f) if f.page > 0.0 => (on.0 || f.follow.x, on.1 || f.follow.y),
            _ => on,
        })
    }

    /// Wpisuje do gotowej listy nowe przekształcenie, przezroczystość i filtry pudełek `ids`.
    /// `false` oznacza, że któreś nie ma własnej grupy i lista musi powstać od nowa.
    pub fn retouch(&mut self, tree: &Tree, ids: &[Id]) -> bool {
        // Obszar filtra SVG zależy od elementu, więc wyznacza go dopiero nowa lista.
        if ids.iter().any(|&i| space::deep(&tree.boxes[i].style) || refers(&tree.boxes[i].style)) {
            return false;
        }
        // A box that starts to move may bring in what has been left out, or carry its ancestors along.
        if ids.iter().any(|&i| roams(&tree.boxes[i].style) && self.plan.reach[i] != LOOSE && self.plan.reach[i] != WHOLE) && self.zone != WHOLE {
            self.plan.whole = true;
            return false;
        }
        let mut found = ids.iter().filter(|&&i| self.far(tree, i)).count();
        self.stamp += 1;
        for (at, item) in self.items.iter_mut().enumerate() {
            let Draw::Layer { owner: Some(id), matrix, fx, .. } = &mut item.draw else { continue };
            if ids.contains(id) {
                let b = &tree.boxes[*id];
                let rect = Rect::new(b.x, b.y, b.w, b.h);
                let new = css_transform(tree, *id, &rect).map_or(Plane::IDENTITY, Plane::from);
                if !b.style.rare.lifted.0 && *matrix != new {
                    // Element, który wyznacza albo zmieni rozmiar strony, wymaga policzenia go od nowa.
                    let (old, now) = (matrix.bounds(&rect), new.bounds(&rect));
                    let edge = |old: f32, now: f32, own: f32, page: f32| now > page || old > own && old >= page;
                    if edge(old.x1, now.x1, rect.x1, self.width) || edge(old.y1, now.y1, rect.y1, self.height) {
                        return false;
                    }
                }
                *matrix = new;
                (fx.opacity, fx.filter) = (b.style.opacity, effects(&b.style.rare.filter, b.style.color, |_, _| None));
                self.touched.retain(|t| t.0 != at);
                self.touched.push((at, self.stamp));
                found += 1;
            }
        }
        found == ids.len()
    }

    /// Gives the finished list the new colours and lines of the boxes in `changes`, which come with their previous styles.
    /// `false` means that something else changed too, or a colour reaches further, and the list has to be built again.
    pub fn recolor(&mut self, tree: &Tree, fonts: &Fonts, changes: &[(Id, Rc<Style>)]) -> bool {
        if !changes.iter().all(|(id, old)| self.only_ink(tree, *id, old)) || self.filled && !self.reline(tree, fonts, changes) {
            return false;
        }
        self.stamp += 1;
        if changes.is_empty() {
            return true;
        }
        // The next commands start from the plan, which knows whose lines belong to which text.
        if changes.iter().any(|(id, old)| old.decoration_line != tree.boxes[*id].style.decoration_line) {
            self.plan.decorate(tree, tree.root, None);
        }
        // The colours of a first line are not in the boxes, and none of them has changed.
        let led: HashSet<u32> = tree.leads.values().flatten().map(|l| l.0 as u32).collect();
        for (at, item) in self.items.iter_mut().enumerate().filter(|i| i.1.ink != NONE) {
            let s = &tree.boxes[item.ink as usize].style;
            let changed = match &mut item.draw {
                Draw::Fill(_, c) => set(c, s.bg_color.resolve(s.color)),
                Draw::Text { .. } | Draw::Line { .. } if led.contains(&item.ink) => false,
                Draw::Text { color, .. } => set(color, s.ink()),
                Draw::Line { color, .. } => set(color, s.decoration_color.resolve(s.color)),
                Draw::Border { colors, .. } => set(colors, s.border_colors()),
                draw @ (Draw::Gradient { .. } | Draw::Image { .. }) => match (grounds(tree, item.ink as usize, s, draw), draw) {
                    (Some(new), Draw::Gradient { tile, tiling, current, .. }) => set(tile, new.0) | set(tiling, new.1) | set(current, s.color),
                    (Some(new), Draw::Image { tile, tiling, .. }) => set(tile, new.0) | set(tiling, new.1),
                    _ => false,
                },
                _ => false,
            };
            if changed {
                self.touched.retain(|t| t.0 != at);
                self.touched.push((at, self.stamp));
            }
        }
        true
    }

    /// Gives the text of inline elements new lines under and over it: links that get an underline under the mouse are everywhere.
    fn reline(&mut self, tree: &Tree, fonts: &Fonts, changes: &[(Id, Rc<Style>)]) -> bool {
        const SIMPLE: u8 = decoration::UNDERLINE | decoration::OVERLINE;
        let mut texts: FastMap<u32, Id> = FastMap::default();
        for (id, old) in changes {
            let b = &tree.boxes[*id];
            if old.same_lines(&b.style) || matches!(b.kind, Kind::Text(_) | Kind::Break) || old.decoration_line | b.style.decoration_line == 0 {
                continue;
            }
            if b.kind != Kind::Inline || (old.decoration_line | b.style.decoration_line) & !SIMPLE != 0 {
                return false;
            }
            let mut inside = b.children.clone();
            while let Some(i) = inside.pop() {
                let c = &tree.boxes[i];
                match c.kind {
                    Kind::Text(_) if c.style.text_shadow.is_none() && c.style.ink().a > 0 => _ = texts.insert(i as u32, *id),
                    Kind::Inline if c.style.decoration_line == 0 => inside.extend(&c.children),
                    Kind::Break => {}
                    _ => return false,
                }
            }
        }
        if texts.is_empty() {
            return true;
        }
        // The old lines to remove, just before their text, and the new ones.
        let mut edits: Vec<(Range<usize>, Vec<Item>)> = Vec::new();
        for (at, item) in self.items.iter().enumerate() {
            let (Draw::Text { owner, line, frag, .. }, Some(&id)) = (&item.draw, texts.get(&item.ink)) else { continue };
            let f = &tree.boxes[*owner].lines[*line as usize].frags[*frag as usize];
            let (s, Frag::Text { y, .. }) = (&*tree.boxes[id].style, f) else { continue };
            let mine = |i: &&Item| i.ink == id as u32 && matches!(&i.draw, Draw::Line { owner: o, line: l, frag: f, .. } if (o, l, f) == (owner, line, frag));
            let from = at - self.items[..at].iter().rev().take_while(mine).count();
            let new = if s.decoration_line == 0 {
                Vec::new()
            } else {
                let Some(span) = plain(tree, s, f) else { return false };
                lines_at(tree, fonts, (id, s), (*owner, *line as usize, *frag as usize), *y, SIMPLE, None, (&[span], span))
            };
            edits.push((from..at, new.into_iter().map(|draw| Item { clip: item.clip, ink: id as u32, draw }).collect()));
            if edits.len() > 32 {
                return false;
            }
        }
        for (old, new) in edits.into_iter().rev() {
            let (end, by) = (old.end, new.len() as isize - old.len() as isize);
            self.items.reserve_exact(new.len());
            self.items.splice(old, new);
            // A place in the list may be the start of an item or the end of a group. No group ends between a line and its text.
            let shift = |i: &mut usize| if *i > end { *i = i.strict_add_signed(by) };
            for item in &mut self.items {
                if let Draw::Layer { end, fx, .. } = &mut item.draw {
                    shift(end);
                    if let Some(m) = &mut fx.mask {
                        shift(&mut m.start);
                        m.layers.iter_mut().for_each(|l| shift(&mut l.0));
                    }
                }
            }
            for t in &mut self.targets {
                if let Target::Layer { item, .. } = t {
                    let mut i = *item as usize;
                    shift(&mut i);
                    *item = i as u32;
                }
            }
            for c in &mut self.clips {
                if let Motion::Scroll(s) = &mut c.motion {
                    s.thumbs.iter_mut().flatten().for_each(shift);
                }
            }
        }
        self.touched.clear();
        self.renew();
        true
    }

    /// Puts a new drawing of the same size in place of the old one.
    pub fn redraw(&mut self, old: &Rc<crate::Scene>, new: &Rc<crate::Scene>) {
        self.stamp += 1;
        for (at, item) in self.items.iter_mut().enumerate() {
            if let Draw::Image { picture: Picture::Scene(s), .. } = &mut item.draw
                && Rc::ptr_eq(s, old)
            {
                *s = new.clone();
                self.touched.retain(|t| t.0 != at);
                self.touched.push((at, self.stamp));
            }
        }
    }

    /// Puts a picture that has just come in the places left for it in these boxes.
    pub fn place(&mut self, tree: &Tree, ids: &HashSet<Id>, picture: &Picture) {
        self.stamp += 1;
        for (at, item) in self.items.iter_mut().enumerate() {
            if let Draw::Image { picture: Picture::Wait(w), .. } = &item.draw
                && ids.contains(&w.0)
            {
                item.draw = fitted(&tree.boxes[w.0].style, w.1, w.2, picture.clone());
                self.touched.push((at, self.stamp));
            }
        }
    }

    /// Whether the change of one box is only in the colours of its marked items.
    fn only_ink(&self, tree: &Tree, id: Id, old: &Rc<Style>) -> bool {
        let b = &tree.boxes[id];
        let new = &b.style;
        // Styles of a first line live outside the boxes, but they have only what concerns the text. A part with visible colour may have no item yet.
        let led = || tree.leads.values().flatten().any(|l| l.0 == id);
        let appears = |old: Color, new: Color| old.a == 0 && new.a > 0;
        let border = || old.border_colors().into_iter().zip(new.border_colors()).any(|(a, b)| appears(a, b));
        let plain = matches!(b.widget, Widget::None | Widget::Button) && !new.native && b.marker.is_none();
        // The background of `<html>` or `<body>` can become that of the page, which has no box of its own.
        let ground = |s: &Style| s.bg_color.resolve(s.color);
        let paper = ground(old) != ground(new) && (id == tree.root || tree.body() == Some(id));
        let ok = plain && !paper && (old.same_but_ground(new) || !led()) && self.canvas != Some(id) && !new.border_collapse && old.same_but_ink(new);
        // Commands that aren't there yet will be made from the new style.
        let unmade = !self.filled || self.far(tree, id);
        // A background that was there before has left its item.
        let grounded = || unmade || !appears(ground(old), ground(new)) || self.items.iter().any(|i| i.ink == id as u32 && matches!(i.draw, Draw::Fill(..)));
        // The background can move when the old style gives exactly the place it has in the list, and the new one some place.
        let moves = || {
            let mut own = self.items.iter().filter(|i| i.ink == id as u32 && matches!(i.draw, Draw::Gradient { .. } | Draw::Image { .. })).map(|i| &i.draw);
            let (Some(draw @ (Draw::Gradient { tile, tiling, .. } | Draw::Image { tile, tiling, .. })), None) = (own.next(), own.next()) else { return false };
            grounds(tree, id, old, draw) == Some((*tile, *tiling)) && grounds(tree, id, new, draw).is_some()
        };
        let same = || old.rare.bg_image.is_none() || old.same_ground(new) && old.color == new.color;
        ok && !border() && grounded() && (unmade || same() || moves()) && !appears(old.ink(), new.ink()) && (old.color == new.color || !spreads(new))
    }

    /// Czy po zmianie numer `stamp` ruszyła się któraś grupa z tego zakresu.
    pub(crate) fn touched_in(&self, items: &Range<usize>, stamp: u64) -> bool {
        self.touched.iter().any(|t| t.1 > stamp && items.contains(&t.0))
    }

    /// Whether one of these items changes without anybody marking it: a frame, a canvas or a film.
    pub(crate) fn lives(&self, items: &Range<usize>) -> bool {
        self.fluid && self.items[items.clone()].iter().any(|i| i.draw.is_fluid())
    }

    /// The end of the part that starts at `from`: one group, or up to 64 items outside groups.
    /// After a change only the parts it touched are prepared for painting again.
    pub(crate) fn part_end(&self, from: usize) -> usize {
        if let Draw::Layer { end, .. } = self.items[from].draw {
            return end;
        }
        let loose = self.items[from..].iter().take(64).take_while(|i| !matches!(i.draw, Draw::Layer { .. })).count();
        from + loose
    }

    pub(crate) fn renew(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.issue = NEXT.fetch_add(1, Ordering::Relaxed);
    }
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
    let r = &s.rare;
    s.transformed() || s.position == Position::Fixed || grouped(s) || r.backdrop.is_some() || r.isolate || r.perspective.is_some() || r.preserve || r.will.0.0 || r.lifted.0 || r.contain.layout || r.contain.paint
}

/// Przekształcenie, które przesuwa treść strony. Trwająca animacja się nie liczy, bo jej klatki nie układają strony od nowa.
fn area(tree: &Tree, id: Id) -> Rect {
    let b = &tree.boxes[id];
    Rect::new(b.x, b.y, b.w, b.h)
}

fn lively(s: &Style) -> bool {
    s.rare.lifted.0 || s.rare.moves.as_ref().is_some_and(|m| m.animation_name.is_some())
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) }
}

/// Everything that a box with its content can paint in any of the `looks` it goes through. `None`, when that isn't certain.
pub fn roaming(tree: &Tree, id: Id, looks: &[Rc<Style>]) -> Option<Rect> {
    let (own, whole) = (area(tree, id), span(tree, id)?);
    let one = |s: &Rc<Style>| {
        if space::deep(s) || refers(s) || s.rare.border_image.is_some() || !s.same_layout(&tree.boxes[id].style) {
            return None;
        }
        let far = swell(s) + crate::effect::reach(&effects(&s.rare.filter, s.color, |_, _| None), &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let r = whole.grow([far; 4]);
        Some(space::transform_as(tree, id, s, &own).map_or(r, |m| Plane::from(m).bounds(&r)))
    };
    looks.iter().map(one).reduce(|a, b| Some(union(a?, b?)))?
}

/// The place that a box and its content take, without the transform of the box itself.
fn span(tree: &Tree, id: Id) -> Option<Rect> {
    let b = &tree.boxes[id];
    if matches!(b.kind, Kind::Inline | Kind::Turn(_)) || tree.turn(id).swap || !tree_pieces(tree, id).is_empty() || matches!(b.style.position, Position::Fixed | Position::Sticky) {
        return None;
    }
    let mut out = area(tree, id);
    // What an area cuts off doesn't matter, unless it goes past the area to a containing block further up.
    if b.style.overflow_hidden() {
        let holds = b.style.position != Position::Static || b.style.anchors_fixed();
        return holds.then_some(out);
    }
    for f in b.lines.iter().flat_map(|l| l.frags.iter().map(move |f| (l, f))) {
        if let (l, Frag::Text { x, w, .. } | Frag::Box { x, w, .. }) = f {
            out = union(out, Rect::new(*x, l.y, *w, l.h));
        }
    }
    let mut inside: Vec<Id> = b.children.clone();
    while let Some(c) = inside.pop() {
        let k = &tree.boxes[c];
        match k.kind {
            Kind::Text(_) | Kind::Break => {}
            Kind::Inline if !lively(&k.style) => inside.extend(&k.children),
            _ if lively(&k.style) || k.style.rare.filter.is_some() => return None,
            _ => {
                let r = span(tree, c)?.grow([swell(&k.style); 4]);
                out = union(out, moved_by(tree, c, &area(tree, c)).map_or(r, |p| p.bounds(&r)));
            }
        }
    }
    Some(out)
}

fn moved_by(tree: &Tree, id: Id, area: &Rect) -> Option<Plane> {
    css_transform(tree, id, area).filter(|_| !tree.boxes[id].style.rare.lifted.0).map(Plane::from)
}

/// Czy dzieci elementu zostają we wspólnej przestrzeni. Efekty na całym elemencie ją spłaszczają.
fn preserves(s: &Style) -> bool {
    s.rare.preserve && !grouped(s) && !s.overflow_hidden()
}

/// Efekty, które działają na element jako całość, także śródliniowy.
fn grouped(s: &Style) -> bool {
    let r = &s.rare;
    s.opacity < 1.0 || r.filter.is_some() || r.blend != Blend::Normal || masked(s) || r.clip_path.is_some()
}

/// Whether an inline element becomes a group of its own.
fn clustered(s: &Style) -> bool {
    grouped(s) || s.rare.backdrop.is_some()
}

/// Czy element używa filtra SVG.
/// Puts in a new value and tells whether it differs.
pub(crate) fn set<T: PartialEq>(place: &mut T, new: T) -> bool {
    let differs = *place != new;
    *place = new;
    differs
}

/// The lines of the element `id` with the style `s` at a piece of a row with the baseline `y`. `spans` says from where to where they go.
#[allow(clippy::too_many_arguments)]
fn lines_at(tree: &Tree, fonts: &Fonts, (id, s): (Id, &Style), (owner, line, frag): (Id, usize, usize), y: f32, mask: u8, shade: Option<(Color, Cast)>, (spans, whole): (&[(f32, f32)], (f32, f32))) -> Vec<Draw> {
    // The line of a block belongs to the row, so it has the size of the row's type, not of the decorated ancestor's.
    let letters = if tree.boxes[id].kind == Kind::Inline { s } else { tree.line_style((owner, line), owner) };
    let m = fonts.metrics(&spec(letters));
    let l = &tree.boxes[owner].lines[line];
    // The line keeps to the baseline of the decorated element, not of small or raised letters inside.
    let top = tree.turn(owner).side(0);
    let border = [s.border_top_width, s.border_right_width, s.border_bottom_width, s.border_left_width][top];
    let padding = [&s.padding_top, &s.padding_right, &s.padding_bottom, &s.padding_left][top];
    let own = l.frags.iter().find_map(|f| match f {
        Frag::Box { owner: o, y, .. } if *o == id => Some(y + border + padding.resolve(tree.boxes[owner].w) + m.ascent),
        _ => None,
    });
    let y = own.unwrap_or(if tree.boxes[id].kind == Kind::Inline { y } else { l.y + l.base });
    let thick = match s.decoration_thickness {
        Thickness::Auto => letters.font_size / 10.0,
        Thickness::Font => m.underline_size.floor(),
        Thickness::Px(t) => t,
    }
    .max(1.0);
    let r = &s.rare;
    // The baseline of a column is its middle, so the underline runs along the edge.
    let centered = spec(letters).stance != Stance::Along;
    let (at, right) = r.underline_position;
    // In a column the underline may stand on the right, at the top of the letters. In these languages it usually does.
    let far_east = || letters.locale.as_deref().and_then(|l| l.get(..2)).is_some_and(|l| ["ja", "ko", "mn"].iter().any(|n| l.eq_ignore_ascii_case(n)));
    let above = centered && right.unwrap_or_else(far_east);
    let past = r.underline_offset.unwrap_or(0.0);
    let under = match r.underline_offset {
        _ if at == UnderlineAt::Under || centered => m.descent + past,
        _ if at == UnderlineAt::Font => -m.underline_offset + past,
        Some(o) => o.round(),
        None if s.decoration_thickness == Thickness::Font => -m.underline_offset,
        None => (thick.round() / 2.0).ceil().max(1.0),
    };
    let (under, over) = if above { ((y - m.ascent - thick - past, -1.0), (y + m.descent, 1.0)) } else { ((y + under, 1.0), (y - m.ascent - thick, -1.0)) };
    let mut out = Vec::new();
    for (bit, y, down) in [
        (decoration::UNDERLINE, under.0, under.1),
        (decoration::OVERLINE, over.0, over.1),
        (decoration::LINE_THROUGH, y - if centered { 0.0 } else { m.ascent / 3.0 } - thick / 2.0, 0.0),
    ] {
        if s.decoration_line & mask & bit != 0 {
            let (color, cast) = shade.unwrap_or((s.decoration_color.resolve(s.color), Cast::default()));
            let exact = s.decoration_thickness != Thickness::Auto;
            let skip = r.skip_ink && bit != decoration::LINE_THROUGH;
            out.extend(spans.iter().map(|&span| Draw::Line { owner, line: line as u32, frag: frag as u32, span, whole, y, thick, style: s.decoration_style, color, down, skip, exact, cast }));
        }
    }
    out
}

/// Whether `currentColor` may reach items that are not marked with their box.
fn spreads(s: &Style) -> bool {
    let r = &s.rare;
    let drawn = |l: &style::List<Image>| l.iter().flat_map(|l| l.iter()).any(|i| matches!(i, Image::Gradient(_)));
    let outlined = s.outline_width > 0.0 && !matches!(s.outline_style, BorderStyle::None | BorderStyle::Hidden);
    let shaded = s.box_shadow.is_some() || s.text_shadow.is_some() || r.filter.is_some() || r.backdrop.is_some();
    shaded || outlined || drawn(&r.bg_image) || drawn(&r.mask_image) || r.border_image.is_some() || r.mask_border.is_some()
        || r.emphasis != Emphasis::None || r.text_stroke > 0.0 || r.column_rule_width.is_some() || r.row_rule_width.is_some()
}

fn refers(s: &Style) -> bool {
    s.rare.filter.iter().flat_map(|l| l.iter()).any(|f| matches!(f, Filter::Url(_)))
}

fn masked(s: &Style) -> bool {
    s.rare.mask_image.iter().flat_map(|l| l.iter()).any(|i| *i != Image::None) || s.rare.mask_border.as_ref().is_some_and(|b| b.source != Image::None)
}

/// Adds what lies in one area to the rest of it.
fn land(lands: &mut Vec<(u32, Rect)>, clip: u32, r: Rect) {
    match lands.iter_mut().find(|l| l.0 == clip) {
        Some(l) => l.1 = l.1.or(&r),
        None => lands.push((clip, r)),
    }
}

/// Whether a box has no rectangle of its own, only parts in the rows of another one.
fn flat(b: &rf_layout::Box) -> bool {
    matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline)
}

/// The top of a box, or zero when it has no rectangle.
fn top_of(b: &rf_layout::Box) -> f32 {
    if flat(b) { 0.0 } else { b.y }
}

/// Whether a box is an inline element that is painted out of the order of its rows.
fn moved_inline(b: &rf_layout::Box) -> bool {
    b.kind == Kind::Inline && matches!(b.style.position, Position::Relative | Position::Sticky)
}

/// The shape of a box.
fn shape_of(tree: &Tree, id: Id, area: BgBox) -> Shape {
    let b = &tree.boxes[id];
    shape_in(b, area, Rect::new(b.x, b.y, b.w, b.h))
}

/// Kształt pudełka, które zajmuje `rect`.
fn shape_in(b: &rf_layout::Box, area: BgBox, rect: Rect) -> Shape {
    box_shape(&b.style, rect, &b.border, &b.padding, area)
}

/// Pudełko, od którego liczą się wymiary przycięcia i maski.
fn ref_shape(tree: &Tree, id: Id, area: RefBox) -> Shape {
    match area {
        RefBox::Margin => margin_shape(shape_of(tree, id, BgBox::Border), &tree.boxes[id].margin),
        RefBox::Border | RefBox::Stroke | RefBox::View => shape_of(tree, id, BgBox::Border),
        RefBox::Half => shape_of(tree, id, BgBox::Half),
        RefBox::Padding => shape_of(tree, id, BgBox::Padding),
        RefBox::Content | RefBox::Fill => shape_of(tree, id, BgBox::Content),
    }
}

impl Plan {
    /// Czy element maluje się jako osobna grupa.
    fn layer(&self, tree: &Tree, id: Id) -> bool {
        self.layered(tree, id) || self.blends && self.level[id].is_some() && tree.boxes[id].style.z_index.is_some()
    }

    /// Czy element tworzy własny kontekst nakładania i grupę.
    fn layered(&self, tree: &Tree, id: Id) -> bool {
        let s = &tree.boxes[id].style;
        layered(s) || self.deep && s.rare.hide_back && self.shared(tree, id).is_some()
    }

    /// Rodzic, z którym element dzieli przestrzeń trójwymiarową.
    fn shared(&self, tree: &Tree, id: Id) -> Option<Id> {
        self.element_above(tree, id).filter(|&p| preserves(&tree.boxes[p].style))
    }

    fn element_above(&self, tree: &Tree, id: Id) -> Option<Id> {
        std::iter::successors(self.above.get(id).copied(), |&p| (self.above[p] != p).then(|| self.above[p])).find(|&p| tree.boxes[p].node.is_some())
    }

    /// The heights a box paints at on the page.
    fn reach_of(&self, tree: &Tree, id: Id) -> (f32, f32) {
        let (r, top) = (self.reach[id], top_of(&tree.boxes[id]));
        (r.0 + top, r.1 + top)
    }

    fn set_reach(&mut self, tree: &Tree, id: Id, r: (f32, f32)) {
        let top = top_of(&tree.boxes[id]);
        self.reach[id] = (r.0 - top, r.1 - top);
    }

    /// Finds the places of positioned inline elements in the rows of a box.
    fn span(&mut self, tree: &Tree, id: Id) {
        let mut inlines = vec![id];
        let mut some = false;
        while let Some(at) = inlines.pop().filter(|_| !some) {
            let inside = tree.boxes[at].children.iter().copied().filter(|&c| tree.boxes[c].kind == Kind::Inline);
            for c in inside {
                some |= moved_inline(&tree.boxes[c]);
                inlines.push(c);
            }
        }
        if !some {
            return;
        }
        // What each part of the rows is directly in.
        let mut within: FastMap<Id, Id> = FastMap::default();
        let mut stack = vec![id];
        while let Some(at) = stack.pop() {
            for &c in &tree.boxes[at].children {
                within.insert(c, at);
                if tree.boxes[c].kind == Kind::Inline {
                    stack.push(c);
                    if moved_inline(&tree.boxes[c]) {
                        self.spans.insert(c, Span::default());
                    }
                }
            }
        }
        let turn = tree.turn(id);
        for (li, l) in tree.boxes[id].lines.iter().enumerate() {
            for f in &l.frags {
                let (owner, r) = match f {
                    Frag::Box { owner, x, y, w, h, .. } => (*owner, Some((*x, *y, *w, *h))),
                    Frag::Text { owner, x, w, .. } => (*owner, Some((*x, l.y, *w, l.h))),
                    Frag::Atomic(owner) => (*owner, None),
                };
                for at in std::iter::successors(Some(owner), |i| within.get(i).copied()).skip(usize::from(r.is_none())) {
                    let Some(s) = self.spans.get_mut(&at) else { continue };
                    match s.rows.last_mut().filter(|r| r.0 == id) {
                        Some(r) => r.2 = li,
                        None => s.rows.push((id, li, li)),
                    }
                    if let Some(r) = r.filter(|_| at == owner) {
                        let r = Rect::from(turn.rect(r));
                        s.rect = Some(s.rect.map_or(r, |a| a.or(&r)));
                    }
                }
            }
        }
    }

    /// Przycinanie obowiązujące w kolumnie `port`.
    fn slice(&self, tree: &Tree, clip: u32, port: u32) -> u32 {
        if port == NONE {
            // Wnętrze niepodzielnego pudełka zna już przycinanie swojej kolumny.
            return clip;
        }
        let Some(s) = (if self.sliced.is_empty() { None } else { self.sliced.get(&clip) }) else { return clip };
        let own = columns(tree, port).filter_map(|p| s.parts.iter().find(|q| q.0 == p)).next();
        match own {
            Some(q) => q.1,
            None if s.rest != NONE => s.rest,
            None => self.slice(tree, s.outer, port),
        }
    }

    /// The elements that draw lines under, over or through the text of a box, from the nearest one.
    pub(crate) fn lines_of(&self, id: Id) -> impl Iterator<Item = Id> {
        let first = Some(self.decorated[id]).filter(|&d| d != NONE).map(|d| d as Id);
        std::iter::successors(first, |d| self.outer_line.get(d).copied())
    }

    /// Notes down which boxes draw lines at the text of `id` and of what is inside, when the ones around it are `deco`.
    fn decorate(&mut self, tree: &Tree, id: Id, deco: Option<Id>) {
        let deco = self.decorator(tree, id, deco);
        tree.boxes[id].children.iter().for_each(|&c| self.decorate(tree, c, deco));
    }

    fn decorator(&mut self, tree: &Tree, id: Id, deco: Option<Id>) -> Option<Id> {
        let (b, s) = (&tree.boxes[id], &tree.boxes[id].style);
        let plain = matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline);
        let inside = matches!(s.display, Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable);
        let detached = !plain && (inside || s.float != Float::None || matches!(s.position, Position::Absolute | Position::Fixed));
        let mut deco = deco.filter(|_| !detached);
        self.outer_line.remove(&id);
        if s.decoration_line != 0 && !matches!(b.kind, Kind::Text(_)) {
            if let Some(o) = deco.replace(id) {
                self.outer_line.insert(id, o);
            }
        }
        self.decorated[id] = deco.map_or(NONE, |d| d as u32);
        deco
    }

    /// The area of the rows of a box.
    fn rows(&self, tree: &Tree, id: Id) -> u32 {
        tree.boxes[id].children.first().map_or(self.clip_of[id], |&c| self.clip_of[c])
    }
}

/// Kolumna i te, w których leży jej kontener.
fn columns(tree: &Tree, port: u32) -> impl Iterator<Item = u32> {
    std::iter::successors(Some(port), |&p| tree.columns.get(p as usize).copied()).take_while(|&p| p != NONE)
}

impl<'a> Planner<'a> {
    /// Notes down the positioned parts of tables with shared borders. A box out of the flow isn't one, and covers the borders.
    fn rule(&mut self, tables: impl Iterator<Item = Id>) {
        let tree = self.tree;
        for table in tables.filter(|&t| tree.boxes[t].kind == Kind::Table) {
            let parts = |ids: &[Id]| ids.iter().flat_map(|&i| tree.boxes[i].children.iter().copied()).collect::<Vec<_>>();
            let groups = parts(&[table]);
            let rows = parts(&groups);
            let cells = parts(&rows);
            let moved = groups.iter().chain(&rows).chain(&cells).filter(|&&i| tree.boxes[i].style.position != Position::Static && !tree.is_out_of_flow(i));
            self.list.plan.ruled.extend(moved.map(|&i| (i, table)));
        }
    }

    /// Goes through a box, and remembers how it got there when the content of the box can change alone.
    fn prepare(&mut self, id: Id, clips: (u32, u32, u32), deco: Option<Id>, item: bool, area: (Rect, Id, u32), port: u32) {
        let (start, own) = (clips.0, self.tree.ports.get(&id).copied());
        let column = own.unwrap_or(port);
        if self.again && self.pass_by(id, start, deco, item, column) {
            return;
        }
        let way = self.tree.seam(id).then(|| {
            self.lands.push(Vec::new());
            Way { clips, item, area, port, held: self.held, glued: self.glued, loose: self.loose, nest: self.nest.clone() }
        });
        let around = (std::mem::replace(&mut self.calm, way.is_none()), std::mem::take(&mut self.passed), std::mem::replace(&mut self.land, Rect::NOTHING));
        self.above.push(id);
        self.go(id, clips, deco, item, area, port);
        self.above.pop();
        let b = &self.tree.boxes[id];
        let easy = &mut self.list.plan.easy;
        if self.calm && self.passed >= EASY && !flat(b) {
            let around = self.nest.last().map_or(NONE, |n| n.id);
            easy.insert(id, Easy { clip: start, port: column, deco, around, item, land: self.land.moved(-b.x, -b.y) });
        } else if !easy.is_empty() {
            easy.remove(&id);
        }
        (self.calm, self.passed, self.land) = (self.calm && around.0 && own.is_none(), self.passed + around.1 + 1, self.land.or(&around.2));
        if let Some(way) = way {
            let mut lands = self.lands.pop().unwrap_or_default();
            lands.shrink_to_fit();
            self.list.plan.seams.insert(id, Seam { way, above: self.above.clone(), lands });
        }
    }

    /// Leaves a box with everything inside as the last plan has it, if that still holds.
    fn pass_by(&mut self, id: Id, clip: u32, deco: Option<Id>, item: bool, port: u32) -> bool {
        let Some(e) = self.list.plan.easy.get(&id).filter(|_| self.tree.is_settled(id)) else { return false };
        let b = &self.tree.boxes[id];
        let same = (e.clip, e.deco, e.around, e.item, e.port) == (clip, deco, self.nest.last().map_or(NONE, |n| n.id), item, port) && self.list.plan.slice(self.tree, clip, port) == clip;
        // Where all of the content reaches says enough only when nothing cuts or turns single parts of it.
        let mut clips = std::iter::successors(Some(clip), |&c| Some(self.list.clips[c as usize].parent)).take_while(|&c| c != 0).map(|c| &self.list.clips[c as usize].motion);
        let mut whole = || clips.find(|m| matches!(m, Motion::Scroll(_) | Motion::None)).is_none_or(|m| matches!(m, Motion::Scroll(_)));
        if !same || self.loose || self.glued || b.clamped || flat(b) || self.nest.iter().any(|n| n.plane.is_some() || !n.shut && n.clip != 0) || !whole() {
            return false;
        }
        let land = e.land.moved(b.x, b.y);
        self.extend(clip, land);
        self.passed += EASY;
        true
    }

    /// Notes down where the content of the boxes around reaches.
    fn landed(&mut self, clip: u32, r: Rect) {
        self.lands.iter_mut().for_each(|l| land(l, clip, r));
    }

    /// Jedno przejście, które wyznacza przycinanie, podkreślenia i pudełka malowane osobno.
    fn go(&mut self, id: Id, (flow, abs, fixed): (u32, u32, u32), deco: Option<Id>, item: bool, area: (Rect, Id, u32), port: u32) {
        self.list.looked += 1;
        self.list.plan.around[id] = self.nest.last().map_or(NONE, |n| n.id);
        (self.list.plan.level[id], self.list.plan.holds[id]) = (None, (false, false));
        let b = &self.tree.boxes[id];
        let s = &b.style;
        let plain = flat(b);
        let start = flow;
        self.odd |= self.again && (s.rare.blend != Blend::Normal || b.node.is_some() && space::deep(s));
        if b.kind == Kind::Lines {
            self.list.plan.span(self.tree, id);
        } else if moved_inline(b) {
            self.list.plan.spans.entry(id).or_default();
        }
        let pieces = tree_pieces(self.tree, id);
        let own = if self.tree.ports.is_empty() { None } else { self.tree.ports.get(&id).copied() };
        let port = own.unwrap_or(port);
        if let Some(p) = self.list.plan.ports.get_mut(id) {
            *p = port;
        }
        // Poddrzewo bez własnej kolumny leży w całości w kolumnie przodka, więc przycinanie jest już znane.
        let flow = if plain || own.is_some() { flow } else { self.list.plan.slice(self.tree, flow, port) };
        let clip = match s.position {
            Position::Sticky if self.list.plan.spans.contains_key(&id) => self.sticky(id, flow, area),
            _ if plain => flow,
            Position::Fixed => fixed,
            Position::Absolute => abs,
            Position::Sticky => self.sticky(id, flow, area),
            _ => flow,
        };
        let clip = if self.tree.unseen.contains(&id) { self.list.clip(Rect::NONE.into(), clip, Motion::None) } else { clip };
        let clip = match self.tree.followers.get(&id) {
            Some(f) if f.visible && !self.tree.boxes[f.anchor].seen() => self.list.clip(Rect::NONE.into(), clip, Motion::None),
            Some(&follow) => {
                let follower = Follower { id, follow, with: vec![], own: vec![clip], page: 0.0 };
                self.list.clip(Rect::ALL.into(), clip, Motion::Follow(Box::new(follower)))
            }
            None => clip,
        };
        let loose = self.loose;
        self.loose |= roams(s) || matches!(s.position, Position::Fixed | Position::Sticky) || self.tree.followers.contains_key(&id);
        // Element z własną grupą przycina się razem z nią, bo grupa może być przekształcona.
        let clip = match clip_rect(s, &Rect::new(b.x, b.y, b.w, b.h)).filter(|_| !plain && absolute(s) && !self.list.plan.layer(self.tree, id)) {
            Some(rect) => self.list.clip(rect.into(), clip, Motion::None),
            None => clip,
        };
        let clip = match self.tree.trimmed.get(&id) {
            Some(&c) => {
                let area = shape_of(self.tree, c, BgBox::Content).rect;
                let rect = match self.tree.flow_of(c) {
                    t if !t.swap => Rect { y1: area.y1, ..Rect::ALL },
                    _ if grows_back(&self.tree.boxes[c].style).0 => Rect { x0: area.x0, ..Rect::ALL },
                    _ => Rect { x1: area.x1, ..Rect::ALL },
                };
                self.list.clip(rect.into(), clip, Motion::None)
            }
            None => clip,
        };
        self.list.plan.clip_of[id] = if plain || !pieces.is_empty() { clip } else { self.list.plan.slice(self.tree, clip, port) };
        if s.position != Position::Fixed && !b.clamped && !matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline) {
            let rect = Rect::new(b.x, b.y, b.w, b.h);
            let plane = moved_by(self.tree, id, &rect);
            let seen = |r: Rect| plane.as_ref().map_or(r, |p| p.bounds(&r));
            if pieces.is_empty() {
                self.extend(clip, seen(rect));
            }
            for p in pieces {
                self.extend(clip, seen(part_of(b, p)));
            }
        }
        let positioned = s.position != Position::Static;
        if !plain && (positioned || self.list.plan.layered(self.tree, id) || item && s.z_index.is_some()) {
            self.list.plan.level[id] = Some(s.z_index.unwrap_or(0));
        }
        let layer = if plain { b.kind == Kind::Inline && clustered(s) } else { self.list.plan.layer(self.tree, id) };
        // Pozycjonowany element śródliniowy wychodzi z kolejności wierszy, o ile nie leży w grupie z własnym efektem.
        let free = |b: &Self| std::iter::successors(b.list.plan.group.get(&id).copied(), |g| b.list.plan.outer.get(g).copied().flatten()).all(|g| b.list.plan.spans.contains_key(&g) && !clustered(&b.tree.boxes[g].style));
        let apart = self.list.plan.spans.contains_key(&id) && free(self);
        if apart {
            self.list.plan.level[id] = Some(s.z_index.unwrap_or(0));
        }
        let glued = self.glued;
        self.glued = plain && (glued || apart && s.position == Position::Sticky);
        if self.glued {
            self.list.stuck.insert(id, clip);
        }
        if plain && (layer || apart) {
            let outer = self.list.plan.group.insert(id, id);
            self.list.plan.outer.insert(id, outer);
        }
        let mut inner = if layer { 0 } else { clip };
        if layer {
            let fixed = !plain && s.position == Position::Fixed && !self.held;
            self.nest.push(Nest { id: id as u32, clip, turned: s.transformed(), plane: moved_by(self.tree, id, &Rect::new(b.x, b.y, b.w, b.h)), fixed, shut: fixed || !plain && s.rare.contain.layout });
        }
        let field = matches!(b.widget, Widget::Field { .. }) && b.node.is_some();
        // The chosen option doesn't leave its list either, but nothing scrolls there.
        let list = b.widget == Widget::Select;
        if !plain && (s.overflow_hidden() || field || list || s.rare.contain.paint) && id != self.page && b.kind != Kind::Replaced {
            let mut shape = shape_of(self.tree, id, BgBox::Padding);
            let (end, back) = ((shape.rect.x1 - b.padding.right, shape.rect.y1 - b.padding.bottom), scrolls_back(s));
            if field || list {
                // Tekst pola nie wchodzi na jego boczne dopełnienie, bo tam bywają ikony.
                (shape.rect.x0, shape.rect.x1) = (shape.rect.x0 + b.padding.left, end.0);
            }
            // Ukryte i ściśnięte pudełko nie ma suwaków, choć jego treść się nie mieści.
            let usable = b.seen() && !field && shape.rect.w() > 16.0 && shape.rect.h() > 16.0;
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
            let fixed = matches!(motion, Motion::None);
            if fixed && !list {
                shape = clip_shape(s, |which| shape_of(self.tree, id, which));
            }
            inner = self.list.clip(shape, self.list.plan.slice(self.tree, parent, port), motion);
            if own.is_some() && fixed {
                self.list.clips[inner as usize].sliced = true;
                let across = self.tree.flow_of(id).swap;
                let mut list = Vec::new();
                if pieces.is_empty() {
                    list.push((port, self.list.clip(shape, self.list.plan.slice(self.tree, parent, port), Motion::None)));
                }
                for p in pieces {
                    // Przycina całe pudełko przesunięte do tej części, ograniczone do jej wysokości.
                    let (dx, dy) = (p.x - p.skip.0, p.y - p.skip.1);
                    let moved = Shape { rect: Rect { x0: shape.rect.x0 + dx, x1: shape.rect.x1 + dx, y0: shape.rect.y0 + dy, y1: shape.rect.y1 + dy }, ..shape };
                    let whole = if (if across { s.overflow_x } else { s.overflow_y }) == Overflow::Visible { Rect::ALL } else { band(b, p, across) };
                    let mut parent = self.list.plan.slice(self.tree, parent, p.port);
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
                self.list.plan.sliced.insert(inner, Slices { outer: parent, parts: list, rest });
            }
        }
        let attached = |to| s.rare.bg_attach.iter().flat_map(|l| l.iter()).any(|a| *a == to);
        if attached(Attach::Fixed) && self.nest.iter().any(|n| n.turned) {
            self.list.plan.unfixed.insert(id);
        }
        if b.kind != Kind::Table && inner != clip && (attached(Attach::Local) || self.tree.rules.contains_key(&id) || !b.lines.is_empty()) {
            self.list.plan.within.insert(id, inner);
        }
        // Do przewijanej treści należy też dopełnienie za ostatnim dzieckiem.
        let scrolls = inner != clip && matches!(self.list.clips[inner as usize].motion, Motion::Scroll(_));
        let pad = if scrolls { b.padding } else { Edges::default() };
        let out = |e: Edges| [e.top, e.right, e.bottom, e.left];
        let turn = self.tree.turn(id);
        let more = out(if field { Edges::default() } else { pad });
        for l in b.lines.iter().filter(|_| !b.clamped) {
            for f in &l.frags {
                if let Frag::Text { x, w, .. } = f {
                    let r = Rect::from(turn.rect((*x, l.y, *w, l.h)));
                    self.extend(inner, r.grow(more));
                }
            }
        }
        if let Some(l) = b.lines.last().filter(|_| !b.clamped) {
            let r = Rect::from(turn.rect((0.0, l.y, 0.0, l.h)));
            // Długość wiersza tu nie obowiązuje, bo liczy się tylko jego tekst.
            let none = Rect::NOTHING;
            let r = r.grow(more);
            self.extend(inner, if turn.swap { Rect { x0: r.x0, x1: r.x1, ..none } } else { Rect { y0: r.y0, y1: r.y1, ..none } });
        }
        if scrolls {
            let holder = if let Kind::Turn(_) = b.kind { b.children[0] } else { id };
            if let Some((x, y, w, h)) = self.tree.grids.get(&holder).and_then(|g| g.reach) {
                let g = &self.tree.boxes[holder];
                self.extend(inner, Rect::new(g.x + x, g.y + y, w, h).grow(out(b.padding)));
            }
            // Treść pisana w innym kierunku leży w osobnym pudełku wewnętrznym.
            let b = if let Kind::Turn(_) = b.kind { &self.tree.boxes[b.children[0]] } else { b };
            let get = |z: &Size, base: f32| if let Size::Len(l) = z { Some(l.resolve(base)) } else { None };
            let axis = |start: &Size, end: &Size, base: f32| get(start, base).or_else(|| get(end, base).map(|v| -v)).unwrap_or(0.0);
            // Tekst i elementy śródliniowe nie mają własnych prostokątów, a ich wiersze są już policzone.
            for c in b.children.iter().map(|&c| &self.tree.boxes[c]).filter(|c| !c.clamped && !matches!(c.kind, Kind::Text(_) | Kind::Break | Kind::Inline)) {
                // Liczy się miejsce w przepływie, bez przesunięcia z `position: relative`.
                let (dx, dy) = match c.style.position {
                    Position::Absolute | Position::Fixed => continue,
                    Position::Relative => (axis(&c.style.left, &c.style.right, b.w), axis(&c.style.top, &c.style.bottom, b.h)),
                    _ => (0.0, 0.0),
                };
                // W zwykłym bloku prawy margines bywa pomijany, bo szerokość jest już wyznaczona.
                let right = if matches!(b.kind, Kind::Flex | Kind::Grid) || c.style.width != Size::Auto { c.margin.right } else { 0.0 };
                let left = if right != 0.0 { c.margin.left } else { 0.0 };
                let r = Rect::new(c.x - dx, c.y - dy, c.w, c.h);
                self.extend(inner, r.grow([c.margin.top + pad.top, right + pad.right, c.margin.bottom + pad.bottom, left + pad.left]));
            }
        }
        // Whatever has its own place in some table of the plan needs a look every time.
        self.calm &= !(positioned || layer || self.glued || self.loose || b.clamped || attached(Attach::Fixed)) && (clip, inner) == (start, start) && pieces.is_empty() && (plain || self.list.plan.clip_of[id] == start) && self.list.plan.level[id].is_none();
        let mut reach = self.reach(id, plain, s.position == Position::Fixed && !self.held);
        let scroller = matches!(&self.list.clips[inner as usize].motion, Motion::Scroll(p) if p.id == id);
        self.loose |= matches!(&self.list.clips[inner as usize].motion, Motion::Scroll(p) if p.id == id && p.user.1);
        let holds = !plain && s.anchors_fixed();
        let abs = match () {
            _ if positioned && !matches!(b.kind, Kind::Text(_) | Kind::Break) || holds => inner,
            // Grupa nie jest blokiem zawierającym, więc jej własne przycinanie tu nie sięga.
            _ if layer => 0,
            _ => abs,
        };
        let fixed = if holds { inner } else { fixed };
        if s.position == Position::Fixed && self.held {
            self.list.plan.anchored.push(id);
        }
        let held = self.held;
        self.held |= holds;
        let deco = self.list.plan.decorator(self.tree, id, deco);
        let item = matches!(b.kind, Kind::Flex | Kind::Grid);
        // Dla komórek tabeli obszarem odniesienia jest cała tabela, a pudełka bez własnego elementu się nie liczą.
        // The same goes for an inline element broken up by a block, as in `<app-root><header>`: it is no containing block.
        let area = if plain || matches!(b.kind, Kind::Row | Kind::RowGroup) || b.opened || b.node.is_none() && s.content.is_none() { area } else { (shape_of(self.tree, id, BgBox::Content).rect, id, inner) };
        for &c in &self.tree.boxes[id].children {
            if plain && let Some(&g) = self.list.plan.group.get(&id) {
                self.list.plan.group.insert(c, g);
            }
            self.prepare(c, (inner, abs, fixed), deco, item, area, port);
            let (below, own) = (self.list.plan.holds[c], &mut self.list.plan.holds[id]);
            own.0 |= below.0 || self.list.plan.level[c].is_some();
            own.1 |= below.1 || self.tree.is_float(c);
            let inside = self.list.plan.reach_of(self.tree, c);
            // Only an area that is also the containing block holds everything inside it.
            let shut = scroller && (positioned || holds) && inside.0 != WHOLE.0;
            reach = both(reach, if shut { (b.y, b.y + b.h) } else { inside });
        }
        self.list.plan.set_reach(self.tree, id, reach);
        (self.held, self.glued, self.loose) = (held, glued, loose);
        if layer {
            self.nest.pop();
        }
    }

    /// The heights a box itself paints at.
    fn reach(&self, id: Id, plain: bool, fixed: bool) -> (f32, f32) {
        let (tree, b) = (self.tree, &self.tree.boxes[id]);
        let more = swell(&b.style);
        if fixed {
            return WHOLE;
        }
        if self.loose || !tree_pieces(tree, id).is_empty() || plain && more > 1000.0 {
            return LOOSE;
        }
        let rows = |id: Id, from: usize, to: usize| {
            let turn = tree.turn(id);
            if turn.swap {
                return LOOSE;
            }
            let rows = tree.boxes[id].lines.iter().take(to).skip(from).map(|l| Rect::from(turn.rect((0.0, l.y, 0.0, l.h))));
            rows.fold(NOWHERE, |a, r| both(a, (r.y0, r.y1)))
        };
        if plain {
            // The rows it is in belong to another box, which paints them, unless it leaves their order.
            let spans = self.list.plan.spans.get(&id);
            return spans.into_iter().flat_map(|s| &s.rows).fold(NOWHERE, |a, &(i, from, to)| both(a, rows(i, from, to + 1)));
        }
        both((b.y - more, b.y + b.h + more), rows(id, 0, usize::MAX))
    }

    /// Powiększa przewijaną treść o prostokąt `r`, który leży w `clip`, także przez granice grup.
    fn extend(&mut self, mut clip: u32, mut r: Rect) {
        self.land = self.land.or(&r);
        for i in (0..=self.nest.len()).rev() {
            match self.list.extend(clip, r) {
                Ok(left) => r = left,
                Err(end) => return end.into_iter().for_each(|(clip, r)| self.landed(clip, r)),
            }
            if i == 0 {
                break;
            }
            let g = &self.nest[i - 1];
            if g.shut {
                return;
            }
            if let Some(p) = &g.plane {
                if r.x0 > r.x1 || r.y0 > r.y1 {
                    return;
                }
                r = p.bounds(&r);
            }
            clip = g.clip;
        }
        self.landed(0, r);
        self.list.widen(&r);
    }

    /// Wpisuje obszary, które przesuwają kotwice. Są znane dopiero po przejściu całego drzewa.
    fn hold_anchors(&mut self) {
        if self.tree.followers.is_empty() {
            return;
        }
        let parents = self.tree.parents();
        let above = |id: Id| std::iter::successors(Some(id), |&i| Some(parents[i]).filter(|&p| p != i));
        let layers = |b: &Self, id: Id| above(id).skip(1).filter(|&p| p != b.tree.root && b.list.plan.layer(b.tree, p)).map(|p| b.list.plan.clip_of[p]).collect::<Vec<_>>();
        // Czy element stoi w oknie i nie rusza się razem ze stroną.
        let pinned = |b: &Self, id: Id| above(id).any(|p| b.tree.boxes[p].style.position == Position::Fixed && !b.list.plan.anchored.contains(&p));
        for i in 1..self.list.clips.len() {
            let Motion::Follow(f) = &self.list.clips[i].motion else { continue };
            let (id, anchor, own) = (f.id, f.follow.anchor, f.own[0]);
            let with: Vec<u32> = [self.list.plan.clip_of[anchor]].into_iter().chain(layers(self, anchor)).collect();
            let own: Vec<u32> = [own].into_iter().chain(layers(self, id)).collect();
            let page = f32::from(u8::from(pinned(self, id))) - f32::from(u8::from(pinned(self, anchor)));
            let Motion::Follow(f) = &mut self.list.clips[i].motion else { continue };
            (f.with, f.own, f.page) = (with, own, page);
        }
    }

    /// Element z `position: sticky` dostaje własne przesunięcie, które zależy od przewinięcia.
    fn sticky(&mut self, id: Id, flow: u32, (area, holder, base): (Rect, Id, u32)) -> u32 {
        let b = &self.tree.boxes[id];
        let s = &b.style;
        let mut port = self.list.scroller(flow);
        // Przewijany obszar może leżeć na zewnątrz grupy, a te zaczynają liczyć przesunięcia od zera.
        let mut via = Vec::new();
        let mut nest = self.nest.iter().rev();
        while port == 0 && let Some(g) = nest.next() {
            if g.fixed {
                break;
            }
            via.push(g.clip);
            port = self.list.scroller(g.clip);
        }
        let pinned = port == 0 && self.nest.iter().any(|g| g.fixed);
        let size = if port == 0 { (0.0, 0.0) } else { (self.list.clips[port as usize].shape.rect.w(), self.list.clips[port as usize].shape.rect.h()) };
        let get = |z: &Size, base: f32| if let Size::Len(l) = z { Some(l.resolve(base)) } else { None };
        let inset = [get(&s.top, size.1), get(&s.right, size.0), get(&s.bottom, size.1), get(&s.left, size.0)];
        let span = self.list.plan.spans.get(&id);
        let m = &if span.is_some() { Edges::default() } else { b.margin };
        // Wprost w przewijanym pudełku element może iść aż do końca jego treści.
        let whole = match &self.list.clips[port as usize].motion {
            Motion::Scroll(p) if p.id == holder => {
                let r = &self.list.clips[port as usize].shape.rect;
                Some([area.y0 - r.y0 + m.top, r.x1 - area.x1 + m.right, r.y1 - area.y1 + m.bottom, area.x0 - r.x0 + m.left])
            }
            _ => None,
        };
        let area = area.grow([-m.top, -m.right, -m.bottom, -m.left]);
        self.list.clip(Rect::ALL.into(), flow, Motion::Sticky(Box::new(Sticky { rect: span.and_then(|s| s.rect).unwrap_or(Rect::new(b.x, b.y, b.w, b.h)), area, inset, port, base, via, pinned, whole })))
    }
}

impl<'a> Builder<'a> {
    fn layer(&self, id: Id) -> bool {
        self.list.plan.layer(self.tree, id)
    }

    fn slice(&self, clip: u32, port: u32) -> u32 {
        self.list.plan.slice(self.tree, clip, port)
    }

    /// Czy treść z kolumny `port` należy do malowanej właśnie części.
    fn shown(&self, port: u32) -> bool {
        self.only == NONE || columns(self.tree, port).any(|p| p == self.only)
    }

    /// Kolumna wiersza.
    fn port_of(&self, id: Id, line: usize) -> u32 {
        let own = || self.list.plan.ports.get(id).copied().unwrap_or(NONE);
        tree_pieces(self.tree, id).iter().find(|p| line < p.lines.1 as usize).map_or_else(own, |p| p.port)
    }

    pub(crate) fn push(&mut self, clip: u32, draw: Draw) {
        self.list.fluid |= draw.is_fluid();
        self.list.items.push(Item { clip, ink: NONE, draw });
    }

    /// An item that [`List::recolor`] can give a new colour from the style of `id`.
    fn push_inked(&mut self, clip: u32, id: Id, draw: Draw) {
        self.push(clip, draw);
        self.list.items.last_mut().unwrap().ink = id as u32;
    }

    /// Suwaki przewijanego pudełka, malowane po jego treści. Ich położenie ustala `List::settle`.
    fn thumbs(&mut self, id: Id) {
        let clip = if self.layer(id) && id != self.tree.root { 0 } else { self.list.plan.clip_of[id] };
        let found = self.list.clips.iter().position(|c| matches!(&c.motion, Motion::Scroll(s) if s.id == id));
        let Some(i) = found.filter(|_| !self.tree.boxes[id].style.rare.scrollbar_none) else { return };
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
        for &c in self.kids(id).iter().filter(|&&c| !self.list.far(self.tree, c)) {
            if let Some(z) = self.list.plan.level[c] {
                out.push((z, c));
                let s = &self.tree.boxes[c].style;
                if s.z_index.is_some() || self.list.plan.layered(self.tree, c) {
                    continue;
                }
            }
            if self.list.plan.holds[c].0 {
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
        let root = id == self.tree.root;
        let layer = if root { grouped(&self.tree.boxes[id].style) } else { self.layer(id) };
        // Element z `preserve-3d` nie przekształca grupy, tylko własną treść. Dzieci mają w tej przestrzeni swoje położenie.
        let room = layer && self.list.plan.deep && preserves(&self.tree.boxes[id].style);
        let plane = if layer && !room && !root { self.plane(id) } else { Some(Plane::IDENTITY) };
        let Some(plane) = plane else { return };
        let outer = self.room;
        if layer {
            self.room = None;
        }
        let mut above = Vec::new();
        self.collect(id, &mut above);
        above.sort_by_key(|c| c.0);
        let (start, first, late) = (self.list.items.len(), self.list.targets.len(), self.late.len());
        let s = self.tree.boxes[id].style.clone();
        if layer {
            let area = self.area(id);
            let whole = shape_of(self.tree, id, BgBox::Border);
            let owner = (!self.bound(id, outer)).then_some(id);
            self.enter(id);
            let backdrop = Some(self.filters(&s.rare.backdrop, s.color, &whole.rect, &whole.rect)).filter(|b| !b.is_empty()).map(|b| (whole, b));
            let reach = if refers(&s) { self.descendants(id).map_or(whole.rect, |d| d.or(&whole.rect)) } else { whole.rect };
            let fx = Effects { backdrop, clip: cut(&s, |a| ref_shape(self.tree, id, a)), ..self.effects(&s, &whole.rect, &reach) };
            let draw = Draw::Layer { end: 0, matrix: plane, origin: (area.x0, area.y0), fixed: s.position == Position::Fixed && !self.list.plan.anchored.contains(&id), owner, fx: fx.into() };
            self.push(self.slice(self.list.plan.clip_of[id], self.only), draw);
            self.list.targets.push(Target::Layer { end: 0, item: start as u32 });
        }
        if room {
            self.room(id, outer, above, late);
        } else {
            self.paint_box(id, if layer { 0 } else { self.list.plan.clip_of[id] });
            let split = above.partition_point(|c| c.0 < 0);
            for &(_, c) in &above[..split] {
                self.stacked(c);
            }
            self.flow(id);
            for &(_, c) in &above[split..] {
                self.stacked(c);
                while let Some(i) = self.late[late..].iter().position(|l| l.0 == c) {
                    let (_, bars) = self.late.remove(late + i);
                    self.thumbs(bars);
                }
            }
            for (_, c) in self.late.split_off(late) {
                self.thumbs(c);
            }
        }
        if layer {
            let whole = shape_of(self.tree, id, BgBox::Border).rect;
            self.enter(id);
            let new = self.paint_mask(&s, &whole, self.tree.boxes[id].border, |b, which| vec![(ref_shape(b.tree, id, which), None)]);
            self.finish(start, first, new);
        }
        self.room = outer;
    }

    /// Prostokąt otaczający ustawione albo przekształcone elementy wewnątrz `id`, w jego układzie.
    fn descendants(&self, id: Id) -> Option<Rect> {
        let one = |&c: &Id| {
            let s = &self.tree.boxes[c].style;
            let own = (layered(s) || s.position != Position::Static).then(|| shape_of(self.tree, c, BgBox::Border).rect);
            let all = own.into_iter().chain(self.descendants(c)).reduce(|a, b| a.or(&b))?;
            Some(css_transform(self.tree, c, &self.area(c)).map_or(all, |m| Plane::from(m).bounds(&all)))
        };
        self.tree.boxes[id].children.iter().filter(|&&c| self.tree.boxes[c].style.position != Position::Fixed).filter_map(one).reduce(|a, b| a.or(&b))
    }

    /// Zamyka grupę razem z jej wpisem do trafiania myszą.
    fn finish(&mut self, start: usize, first: usize, new: Option<LayerMask>) {
        self.close(start, new);
        self.list.targets[first] = Target::Layer { end: self.list.targets.len() as u32, item: start as u32 };
    }

    /// Treść elementu z `preserve-3d`. O kolejności decyduje najpierw odległość od obserwatora, a dopiero potem `z-index`.
    fn room(&mut self, id: Id, outer: Option<Id>, above: Vec<(i32, Id)>, late: usize) {
        self.room = outer;
        let (own, plane) = (self.space(id), self.plane(id));
        self.room = Some(id);
        let depth = |c: Id| {
            let b = &self.tree.boxes[c];
            let at = (b.x + b.w / 2.0, b.y + b.h / 2.0);
            let space = if self.list.plan.shared(self.tree, c) == Some(id) { self.space(c) } else { own };
            // Setne części piksela, żeby błąd zaokrąglenia nie zmieniał kolejności.
            ((space::depth(&space, at) - space::depth(&own, at)) * 100.0).round() as i64
        };
        let mut list: Vec<(i64, i32, Id)> = above.into_iter().map(|(z, c)| (depth(c), z, c)).collect();
        list.sort_by_key(|k| (k.0, k.1));
        let (behind, under) = (list.partition_point(|k| k.0 < 0), list.partition_point(|k| (k.0, k.1) < (0, 0)));
        let some = |b: &mut Self, list: &[(i64, i32, Id)]| {
            for &(.., c) in list {
                if b.layer(c) { b.stacked(c) } else { b.turned(plane, |b| b.stacked(c)) }
            }
        };
        some(self, &list[..behind]);
        self.turned(plane, |b| b.paint_box(id, 0));
        some(self, &list[behind..under]);
        self.turned(plane, |b| b.flow(id));
        some(self, &list[under..]);
        let late = self.late.split_off(late);
        self.turned(plane, |b| late.into_iter().for_each(|c| b.thumbs(c.1)));
    }

    /// Maluje na podanej płaszczyźnie. `None` oznacza zasłonięty tył.
    fn turned(&mut self, plane: Option<Plane>, f: impl FnOnce(&mut Self)) {
        let Some(matrix) = plane else { return };
        let room = self.room.take();
        let (start, first) = (self.list.items.len(), self.list.targets.len());
        self.push(0, Draw::Layer { end: 0, matrix, origin: (0.0, 0.0), fixed: false, owner: None, fx: Box::default() });
        self.list.targets.push(Target::Layer { end: 0, item: start as u32 });
        f(self);
        if self.list.items.len() == start + 1 && self.list.targets.len() == first + 1 {
            self.list.items.pop();
            self.list.targets.pop();
        } else {
            self.finish(start, first, None);
        }
        self.room = room;
    }

    fn stacked(&mut self, id: Id) {
        let s = &self.tree.boxes[id].style;
        if let Some(rows) = self.list.plan.spans.get(&id).map(|s| s.rows.clone()) {
            // Własny kontekst sam maluje pozycjonowanych potomków. Bez niego zebrał ich już kontekst przodka.
            let mut above = Vec::new();
            if s.z_index.is_some() || self.list.plan.layered(self.tree, id) {
                self.collect(id, &mut above);
                above.sort_by_key(|c| c.0);
            }
            let mut below: Vec<_> = above.extract_if(.., |c| c.0 < 0).collect();
            self.floats(id);
            let last = rows.len().saturating_sub(1);
            for (i, (b, ..)) in rows.into_iter().enumerate() {
                let above = if i == last { std::mem::take(&mut above) } else { Vec::new() };
                self.cluster(b, id, (std::mem::take(&mut below), above));
            }
            // Element bez ani jednego kawałka w wierszach też może mieć takich potomków.
            below.into_iter().chain(above).for_each(|c| self.stacked(c.1));
        } else if s.z_index.is_some() || self.list.plan.layered(self.tree, id) {
            self.context(id)
        } else {
            self.atomic(id)
        }
    }

    fn atomic(&mut self, id: Id) {
        self.paint_box(id, self.list.plan.clip_of[id]);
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
        // The elements inside that are painted later would cover the bar, so it waits for the last of them, as in Chrome.
        // What lies over the whole box, such as an open menu, covers the bar too.
        let mut inside = Vec::new();
        if self.list.plan.holds[id].0 {
            self.collect(id, &mut inside);
        }
        match inside.into_iter().filter(|c| c.0 >= 0).max_by_key(|c| c.0) {
            Some((_, last)) => self.late.push((last, id)),
            None => self.thumbs(id),
        }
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
            if self.list.far(tree, c) {
                continue;
            }
            if self.list.plan.level[c].is_none() && !tree.is_float(c) && !tree.is_inline_level(c) {
                self.paint_box(c, self.list.plan.clip_of[c]);
                self.blocks(c);
            }
        }
        if ruled && tree.boxes[id].kind == Kind::Table {
            self.paint_rules(id, None);
        } else if let Some(&table) = self.list.plan.ruled.get(&id) {
            self.paint_rules(table, Some(id));
        }
    }

    /// Wspólne krawędzie tabeli, nad tłem komórek i pod ich treścią. `part` ogranicza je do okolicy jednej części.
    fn paint_rules(&mut self, id: Id, part: Option<Id>) {
        let tree = self.tree;
        let b = &tree.boxes[id];
        let Some(rules) = tree.rules.get(&id).filter(|_| b.seen()) else { return };
        // Linie w odstępach przewijają się razem z treścią.
        let clip = self.list.plan.within.get(&id).copied().unwrap_or(self.list.plan.clip_of[id]);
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
            self.push(clip, Draw::Border { outer: outer.into(), widths, colors: [r.color; 4], styles: [style; 4] });
        }
    }

    fn floats(&mut self, id: Id) {
        let tree = self.tree;
        if self.hosts(id) {
            return;
        }
        for &c in &tree.boxes[id].children {
            if self.list.plan.level[c].is_some() || self.list.far(tree, c) {
                continue;
            }
            if tree.is_float(c) {
                self.atomic(c);
            } else if self.list.plan.holds[c].1 && (tree.boxes[c].kind == Kind::Inline || !tree.is_inline_level(c)) {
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
                if self.list.plan.level[c].is_some() || self.list.far(tree, c) {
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
            let clip = self.list.plan.rows(tree, id);
            match self.list.plan.sliced.get(&clip) {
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
        self.lines(id, None);
    }

    /// Części wierszy należące do grupy `group`, a po nich grupy, które się w niej mieszczą.
    fn lines(&mut self, id: Id, group: Option<Id>) {
        let tree = self.tree;
        let b = &tree.boxes[id];
        let mut inner: Vec<Id> = Vec::new();
        let turn = tree.turn(id);
        // Krawędzie ekranu, na których wiersz się zaczyna i kończy.
        let (start, stop) = (turn.side(3), turn.side(1));
        let known = group.and_then(|g| self.list.plan.spans.get(&g)?.rows.iter().find(|r| r.0 == id));
        let (from, to) = known.map_or((0, b.lines.len()), |r| (r.1, r.2 + 1));
        for (li, l) in b.lines.iter().enumerate().take(to).skip(from) {
            if !self.shown(self.port_of(id, li)) {
                continue;
            }
            for (fi, f) in l.frags.iter().enumerate() {
                let (Frag::Box { owner, .. } | Frag::Text { owner, .. } | Frag::Atomic(owner)) = f;
                let own = if self.list.plan.group.is_empty() { None } else { self.list.plan.group.get(owner).copied() };
                if own != group {
                    // Grupa zagnieżdżona głębiej czeka na swoją grupę nadrzędną.
                    let above = |g: Id| self.list.plan.outer.get(&g).copied().flatten();
                    let direct = std::iter::successors(own, |&g| above(g)).find(|&g| above(g) == group);
                    inner.extend(direct.filter(|g| self.list.plan.level[*g].is_none() && !inner.contains(g)));
                    continue;
                }
                match f {
                    Frag::Atomic(c) if self.list.plan.level[*c].is_none() => self.atomic(*c),
                    Frag::Atomic(_) => {}
                    Frag::Box { owner, x, y, w, h, first, last } => {
                        let mut shape = shape_of(self.tree, *owner, BgBox::Border);
                        let s = tree.line_style((id, li), *owner);
                        shape.rect = turn.rect((*x, *y, *w, *h)).into();
                        // Ramka boczna i zaokrąglenia są tylko na początku i na końcu elementu.
                        let mut on = [true; 4];
                        (on[start], on[stop]) = (*first, *last);
                        let r = |(a, b): &(Len, Len), on: bool| if on { (a.resolve(shape.rect.w()).max(0.0), b.resolve(shape.rect.h()).max(0.0)) } else { (0.0, 0.0) };
                        shape.radii = [r(&s.radius_tl, on[0] && on[3]), r(&s.radius_tr, on[0] && on[1]), r(&s.radius_br, on[2] && on[1]), r(&s.radius_bl, on[2] && on[3])];
                        let width = |w: f32, i: usize| if on[i] { w } else { 0.0 };
                        let edges = Edges { top: width(s.border_top_width, 0), right: width(s.border_right_width, 1), bottom: width(s.border_bottom_width, 2), left: width(s.border_left_width, 3) };
                        // Tło układa się na całym elemencie, jakby jego kawałki z kolejnych wierszy leżały obok siebie.
                        let clip = if group == Some(*owner) && grouped(&tree.boxes[*owner].style) { 0 } else { self.list.plan.clip_of[*owner] };
                        let clip = self.list.plan.within.get(owner).copied().filter(|_| *owner == id).unwrap_or(clip);
                        let whole = (s.rare.bg_image.is_some() && !(*first && *last)).then(|| {
                            let parts = b.lines.iter().enumerate().flat_map(|(i, l)| l.frags.iter().map(move |f| (i, f)));
                            let parts = parts.filter_map(|(i, f)| if let Frag::Box { owner: o, w, .. } = f { (o == owner).then_some((i, *w)) } else { None });
                            let (before, total) = parts.fold((0.0, 0.0), |(b, t), (i, w)| (if i < li { b + w } else { b }, t + w));
                            turn.rect((x - before, *y, total, *h)).into()
                        });
                        let clip = self.slice(clip, self.port_of(id, li));
                        self.decorate(s, shape.normalize(), [edges, Edges::default()], clip, false, whole, (*owner, Some(id)));
                        self.frame(*owner, s, shape.normalize(), edges, clip);
                    }
                    Frag::Text { owner, y, .. } => self.paint_text(id, li, fi, *owner, *y),
                }
            }
        }
        for g in inner {
            self.cluster(id, g, Default::default());
        }
    }

    /// Kawałki elementu śródliniowego `g` w wierszach pudełka `id`, a pod nimi i nad nimi jego pozycjonowani potomkowie.
    fn cluster(&mut self, id: Id, g: Id, (below, above): (Vec<(i32, Id)>, Vec<(i32, Id)>)) {
        let tree = self.tree;
        let (b, turn, s) = (&tree.boxes[id], tree.turn(id), tree.boxes[g].style.clone());
        if self.list.stuck.contains_key(&g) {
            self.list.targets.push(Target::Lines { id: id as u32, clip: self.list.plan.clip_of[g] });
        }
        let content = |b: &mut Self| {
            below.iter().for_each(|c| b.stacked(c.1));
            b.lines(id, Some(g));
            above.iter().for_each(|c| b.stacked(c.1));
        };
        if !clustered(&s) {
            return content(self);
        }
        let start = self.list.items.len();
        // Części elementu z kolejnych wierszy i to, ile miejsca wzdłuż wiersza zajęły poprzednie.
        let (mut parts, mut before) = (Vec::new(), 0.0);
        for f in b.lines.iter().flat_map(|l| &l.frags) {
            if let Frag::Box { owner, x, y, w, h, .. } = f && *owner == g {
                parts.push(((*x, *y, *w, *h), before));
                before += w;
            }
        }
        let side = |v: [f32; 4]| Edges { top: v[0], right: v[1], bottom: v[2], left: v[3] };
        let border = [s.border_top_width, s.border_right_width, s.border_bottom_width, s.border_left_width];
        let padding = [&s.padding_top, &s.padding_right, &s.padding_bottom, &s.padding_left].map(|l| l.resolve(0.0));
        let margin = [&s.margin_top, &s.margin_right, &s.margin_bottom, &s.margin_left].map(|m| if let Size::Len(l) = m { l.resolve(0.0) } else { 0.0 });
        let boxed = |r: Rect, which| {
            let r = Shape::from(r);
            match which {
                RefBox::Border | RefBox::Stroke | RefBox::View => r,
                RefBox::Padding => r.grow(border.map(|v| -v)),
                RefBox::Half => r.grow(border.map(|v| -v / 2.0)),
                RefBox::Content | RefBox::Fill => r.grow(std::array::from_fn(|i| -border[i] - padding[i])),
                RefBox::Margin => margin_shape(r, &side(margin)),
            }
        };
        let whole = parts.iter().map(|p| Rect::from(turn.rect(p.0))).reduce(|a, b| a.or(&b)).unwrap_or_default();
        let clip = cut(&s, |which| boxed(whole, which));
        self.enter(g);
        let backdrop = Some(self.filters(&s.rare.backdrop, s.color, &whole, &whole)).filter(|b| !b.is_empty()).map(|b| (whole.into(), b));
        let fx = Effects { clip, backdrop, ..self.effects(&s, &whole, &whole) };
        self.push(self.list.plan.clip_of[g], Draw::Layer { end: 0, matrix: Plane::IDENTITY, origin: (whole.x0, whole.y0), fixed: false, owner: None, fx: fx.into() });
        content(self);
        // Obraz maski, tak jak tło, układa się na częściach ułożonych jedna za drugą.
        self.enter(g);
        let mask = self.paint_mask(&s, &whole, self.tree.boxes[g].border, |_, which| {
            let strip = |&((x, y, _, h), past): &((f32, f32, f32, f32), f32)| boxed(turn.rect((x - past, y, before, h)).into(), which).rect;
            parts.iter().map(|p| (boxed(turn.rect(p.0).into(), which), Some(strip(p)))).collect()
        });
        self.close(start, mask);
    }

    fn enter(&mut self, id: Id) {
        let b = &self.tree.boxes[id];
        if let Some(n) = b.node {
            self.defs.enter(n, b.style.rare.zoomed);
        }
    }

    fn filters(&mut self, list: &style::List<Filter>, current: Color, area: &Rect, reach: &Rect) -> Vec<Effect> {
        let reach = Rect::new(reach.x0 - area.x0, reach.y0 - area.y0, reach.w(), reach.h());
        effects(list, current, |u, tainted| {
            self.list.linked = true;
            self.defs.filter(u, area, &reach, tainted)
        })
    }

    /// Efekty ze stylu elementu, którego pudełko zajmuje `area`.
    fn effects(&mut self, s: &Style, area: &Rect, reach: &Rect) -> Effects {
        Effects { filter: self.filters(&s.rare.filter, s.color, area, reach), opacity: s.opacity, blend: s.rare.blend, bounded: s.rare.filter.is_some() || s.rare.backdrop.is_some() || s.rare.will.1 || s.rare.lifted.0 && !s.rare.lifted.1, ..Effects::default() }
    }

    /// Kończy grupę zaczętą w `start`.
    fn close(&mut self, start: usize, new: Option<LayerMask>) {
        let last = self.list.items.len();
        if let Draw::Layer { end, fx, .. } = &mut self.list.items[start].draw {
            (*end, fx.mask) = (last, new);
        }
    }

    /// Fragmenty tekstu elementu. Dla śródliniowego `lines` wskazuje pudełko z wierszami.
    fn texts(&self, id: Id, lines: Option<Id>) -> Vec<(Id, u32, u32)> {
        let mut own = vec![id];
        let mut i = 0;
        while let Some(&b) = own.get(i) {
            own.extend(&self.tree.boxes[b].children);
            i += 1;
        }
        let mut out = Vec::new();
        for &b in lines.as_ref().map_or(own.as_slice(), std::slice::from_ref) {
            for (i, l) in self.tree.boxes[b].lines.iter().enumerate() {
                let text = |(k, f): (usize, &Frag)| if let Frag::Text { owner, .. } = f { own.contains(owner).then_some((b, i as u32, k as u32)) } else { None };
                out.extend(l.frags.iter().enumerate().filter_map(text));
            }
        }
        out
    }

    // --- Malowanie ---

    fn paint_text(&mut self, line_box: Id, line: usize, frag: usize, owner: Id, y: f32) {
        let row = (line_box, line);
        let s = &**self.tree.text_style(row, owner);
        if !self.tree.boxes[owner].seen() {
            return;
        }
        // Wielokropek należy wprost do pudełka z wierszami, ale przycina się jak jego treść.
        let own = self.list.plan.within.get(&owner).copied().filter(|_| owner == line_box).unwrap_or(self.list.plan.clip_of[owner]);
        let clip = self.slice(own, self.port_of(line_box, line));
        let text = |color: Color, dx: f32, dy: f32, blur: f32| Draw::Text { owner: line_box, line: line as u32, frag: frag as u32, color, dx, dy, blur };
        let turn = self.tree.turn(line_box);
        let mut lines: Vec<(Id, &Style)> = self.list.plan.lines_of(owner).map(|d| {
            // Linie samego bloku, a osobno linie z `::first-line`.
            (d, &**if d == line_box { &self.tree.boxes[d].style } else { self.tree.line_style(row, d) })
        }).collect();
        let lead = self.tree.line_style(row, line_box);
        if owner != line_box && !Rc::ptr_eq(lead, &self.tree.boxes[line_box].style) {
            let at = lines.iter().position(|d| self.tree.boxes[d.0].kind != Kind::Inline).unwrap_or(lines.len());
            lines.insert(at, (line_box, lead));
        }
        for sh in s.text_shadow.iter().flat_map(|l| l.iter()).rev() {
            let color = sh.color.resolve(s.color);
            if color.a > 0 {
                let (dx, dy) = turn.inverse().point((sh.x, sh.y));
                for &d in &lines {
                    self.paint_decoration(d, (line_box, line, frag), clip, y, u8::MAX, Some((color, Cast { dx, dy, blur: sh.blur })));
                }
                self.push(clip, text(color, dx, dy, sh.blur));
            }
        }
        let ink = s.ink();
        // Najpierw linie elementów zewnętrznych.
        lines.reverse();
        for &d in &lines {
            self.paint_decoration(d, (line_box, line, frag), clip, y, decoration::UNDERLINE | decoration::OVERLINE, None);
        }
        if ink.a > 0 || s.selectable {
            self.push_inked(clip, owner, text(ink, 0.0, 0.0, 0.0));
        }
        if s.rare.text_stroke > 0.0 {
            self.stroke_text(s, (line_box, line, frag), clip);
        }
        if s.rare.emphasis != Emphasis::None {
            self.paint_emphasis(owner, (line_box, line, frag), clip);
        }
        for d in lines {
            self.paint_decoration(d, (line_box, line, frag), clip, y, decoration::LINE_THROUGH, None);
        }
    }

    /// Znaki z `text-emphasis`, po jednym na środku każdej litery.
    fn paint_emphasis(&mut self, id: Id, (owner, line, frag): (Id, usize, usize), clip: u32) {
        let (b, holder) = (&self.tree.boxes[id], &self.tree.boxes[owner]);
        let (Kind::Text(src), Frag::Text { x, y, w, runs, .. }) = (&b.kind, &holder.lines[line].frags[frag]) else { return };
        let s = &b.style;
        let Some(mark) = Emphasized::new(self.fonts, s) else { return };
        let spec = spec(s);
        let (up, down) = self.fonts.em_box(&spec);
        // Dopisek ruby po tej samej stronie stoi bliżej tekstu.
        let past = self.tree.noted.get(&owner).filter(|n| n.1 != mark.over).map_or(0.0, |n| n.0);
        let y = if mark.over { y - up - past - mark.em.1 } else { y + down + past + mark.em.0 };
        let mut centers = Vec::new();
        if s.rare.text_combine > 0 && spec.stance != Stance::Along {
            centers.push(x + w / 2.0);
        } else {
            for r in runs {
                for g in r.glyphs.chunk_by(|a, b| a.cluster == b.cluster) {
                    if src[g[0].cluster as usize..].chars().next().is_some_and(Emphasized::covers) {
                        centers.push(x + g[0].x + (g.iter().map(|g| g.advance).sum::<f32>() - s.letter_gap()) / 2.0);
                    }
                }
            }
        }
        let color = s.rare.emphasis_color.resolve(s.color);
        let turn = self.tree.turn(owner);
        for c in centers {
            self.push(clip, Draw::Glyphs { x: c - mark.width / 2.0, y, size: mark.size, color, runs: mark.runs.clone(), turn });
        }
    }

    /// Obrys liter z `-webkit-text-stroke`.
    fn stroke_text(&mut self, s: &Style, (owner, line, frag): (Id, usize, usize), clip: u32) {
        let Frag::Text { x, y, runs, .. } = &self.tree.boxes[owner].lines[line].frags[frag] else { return };
        let turn = self.tree.turn(owner);
        let mut letters = Path::default();
        for r in runs {
            for g in r.glyphs.iter().filter(|g| g.id != u16::MAX) {
                let mut one = Path::default();
                one.glyph(&self.fonts.outline(&r.face, g.id, s.font_size), (0.0, 0.0));
                let (x, y) = turn.point((x + g.x, y + g.y));
                let [a, b, c, d, ..] = if r.face.upright { IDENTITY } else { matrix(turn) };
                letters.extend(&one, &[a, b, c, d, x, y]);
            }
        }
        let (width, color) = (s.rare.text_stroke, s.rare.text_stroke_color.resolve(s.color));
        self.push(clip, Draw::Path { path: letters, color, width });
    }

    /// The lines of the element `id` at a piece of a row. `shade` is the colour and the shift of a shadow from `text-shadow`.
    fn paint_decoration(&mut self, (id, s): (Id, &Style), at: (Id, usize, usize), clip: u32, y: f32, mask: u8, shade: Option<(Color, Cast)>) {
        if s.decoration_line & mask == 0 {
            return;
        }
        let (spans, whole) = self.strokes(id, at);
        for draw in lines_at(self.tree, self.fonts, (id, s), at, y, mask, shade, (&spans, whole)) {
            self.push(clip, draw);
            if shade.is_none() {
                self.list.items.last_mut().unwrap().ink = id as u32;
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
        let (Some(m), true) = (&b.marker, b.seen()) else { return };
        let upright = spec(&b.style).stance == Stance::Upright;
        let rtl = b.style.rtl && !upright;
        let (mut clip, mut own) = (self.list.plan.clip_of[id], self.list.plan.ports.get(id).copied().unwrap_or(NONE));
        let sp = Spec { rtl, ..spec(&m.style) };
        let metrics = self.fonts.metrics(&sp);
        let turn = self.tree.turn(id);
        let line = |r: Rect| turn.inverse().rect((r.x0, r.y0, r.w(), r.h()));
        let (mut x, y, w, _) = line(Rect::new(b.x, b.y, b.w, b.h));
        let (border, padding) = (turn.back(b.border), turn.back(b.padding));
        let mut base = b.baseline.unwrap_or(metrics.ascent) + y;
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
        if b.style.overflow_hidden() || b.style.rare.contain.paint {
            // Punktor stoi poza pudełkiem, które przycina swoją treść. Bez treści nie widać go wcale.
            let Some(&c) = b.children.first().filter(|_| pieces.is_empty()) else { return };
            clip = self.list.plan.clip_of[c];
        }
        // Krawędź treści i początek znacznika o długości `w`, który stoi w odległości `gap`.
        // Przy bloku na początku punktu Chrome liczy odległość od ramki, a nie od treści.
        let block = b.kind == Kind::Block && b.children.first().is_some_and(|&c| self.tree.boxes[c].node.is_some());
        let (left, right) = if block { (0.0, 0.0) } else { (border.left + padding.left, border.right + padding.right) };
        let edge = if rtl { x + w - right - m.shift } else { x + left + m.shift };
        let at = |w: f32, gap: f32| if rtl { edge + gap } else { edge - w - gap };
        match &m.mark {
            Mark::Text(t) => {
                let parts: Vec<_> = rf_layout::bidi::pieces(t, rtl).into_iter().map(|(t, rtl)| self.fonts.shape(t, &Spec { rtl, ..sp.clone() })).collect();
                let long = |runs: &[Run]| runs.iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum::<f32>();
                let mut x = at(parts.iter().map(|p| long(p)).sum(), 0.0);
                let color = m.style.rare.text_fill.map_or(m.style.color, |c| c.resolve(m.style.color));
                for runs in parts {
                    let w = long(&runs);
                    self.push(clip, Draw::Glyphs { x, y: base, size: m.style.font_size, color, runs, turn });
                    x += w;
                }
            }
            Mark::Symbol(k) => {
                // W kolumnie punktor leży na boku tak jak łacińskie litery.
                let along = self.fonts.metrics(&Spec { stance: Stance::Along, ..sp });
                let base = base + if sp.stance == Stance::Along { 0.0 } else { (along.ascent - along.descent) / 2.0 };
                let size = symbol_size(*k, m.style.font_size, along.ascent);
                let gap = (along.ascent * 2.0 / 3.0).floor() + 7.0 - size;
                self.symbol(*k, (at(size, gap), base), turn, along.ascent, clip, &m.style);
            }
            Mark::Gradient(g) => {
                let size = b.style.font_size;
                let shape = Shape::from(Rect::from(turn.rect((at(size, 7.0), base - size, size, size))));
                self.push(clip, Draw::Gradient { shape, tile: shape.rect, tiling: Tiling::default(), gradient: g.clone(), current: m.style.color });
            }
            Mark::Image(u, (w, h)) => {
                let Some(picture) = (self.images)(u) else { return };
                let (along, across) = if turn.swap { (*h, *w) } else { (*w, *h) };
                let shape = Shape::from(Rect::from(turn.rect((at(along, m.gap()), base - across, along, across))));
                self.push(clip, Draw::Image { shape, tile: shape.rect, tiling: Tiling::of(&m.style), picture });
            }
        }
    }

    fn paint_box(&mut self, id: Id, clip: u32) {
        let b = &self.tree.boxes[id];
        if matches!(b.kind, Kind::Inline | Kind::Text(_) | Kind::Break) {
            return;
        }
        let pieces = tree_pieces(self.tree, id);
        if pieces.is_empty() && self.only != NONE && !self.shown(self.list.plan.ports[id]) {
            return;
        }
        // Nobody hits a hidden box, but a script may ask where it is.
        if b.node.is_some() {
            self.list.targets.push(Target::Box { id: id as u32, clip });
        }
        if !b.seen() {
            return;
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

    /// Komórki, w których widać tło części tabeli. `None`, gdy razem i tak ją wypełniają albo nie ma czego malować.
    fn under_cells(&self, id: Id, s: &Style) -> Option<Vec<Id>> {
        let b = &self.tree.boxes[id];
        if !matches!(b.kind, Kind::Row | Kind::RowGroup | Kind::Column { .. }) || s.box_shadow.is_some() || s.bg_color.resolve(s.color).a == 0 && s.rare.bg_image.is_none() {
            return None;
        }
        let tree = self.tree;
        let kids = |ids: Vec<Id>| ids.iter().flat_map(|&i| tree.boxes[i].children.iter().copied()).collect::<Vec<_>>();
        let mut cells = match b.kind {
            Kind::Row => b.children.clone(),
            Kind::RowGroup => kids(b.children.clone()),
            _ => {
                let has = |t: &rf_layout::Box| t.kind == Kind::Table && t.children.iter().any(|&c| c == id || tree.boxes[c].children.contains(&id));
                let table = tree.boxes.iter().find(|t| has(t))?;
                // Komórka należy do kolumny, w której się zaczyna.
                let mode = table.style.writing_mode;
                let back = table.style.rtl != (mode == style::WritingMode::SidewaysLr);
                let along = |c: &rf_layout::Box| if mode.vertical() { (c.y, c.h) } else { (c.x, c.w) };
                let from = |(at, size): (f32, f32)| if back { at + size - 0.5 } else { at + 0.5 };
                let (start, size) = along(b);
                kids(kids(table.children.clone())).into_iter().filter(|&c| (start..start + size).contains(&from(along(&tree.boxes[c])))).collect()
            }
        };
        cells.retain(|&c| matches!(tree.boxes[c].kind, Kind::Cell { .. }) && !tree.boxes[c].clamped);
        let inside = |c: &rf_layout::Box| c.x >= b.x - 0.1 && c.y >= b.y - 0.1 && c.x + c.w <= b.x + b.w + 0.1 && c.y + c.h <= b.y + b.h + 0.1;
        let area: f32 = cells.iter().map(|&c| tree.boxes[c].w * tree.boxes[c].h).sum();
        let full = cells.iter().all(|&c| inside(&tree.boxes[c])) && area >= b.w * b.h * 0.999;
        (!full).then_some(cells)
    }

    /// Maluje pudełko, jakby zajmowało `rect`.
    fn paint_part(&mut self, id: Id, clip: u32, rect: Rect) {
        let b = &self.tree.boxes[id];
        let (mut shape, style) = (shape_in(&self.tree.boxes[id], BgBox::Border, rect), b.style.clone());
        // Ramka zestawu pól biegnie przez środek legendy i przerywa się pod nią.
        let legend = self.tree.legend(id).map(|l| &self.tree.boxes[l]);
        if let Some(l) = legend {
            shape.rect.y0 += ((l.h + l.margin.v() - b.border.top) / 2.0).max(0.0);
        }
        // Tło strony leży pod wszystkim, więc także tło wzięte z `<body>` maluje korzeń.
        if let Some(c) = self.list.canvas.filter(|_| id == self.tree.root) {
            let mut s = Style { box_shadow: None, ..(*self.tree.boxes[c].style).clone() };
            Rc::make_mut(&mut s.rare).bg_clip = None;
            self.decorate(&s, shape, [b.border, b.padding], clip, true, None, (id, None));
        }
        if self.list.canvas == Some(id) {
            let mut s = Style { bg_color: rf_css::color::Paint::Color(Color::TRANSPARENT), ..(*style).clone() };
            Rc::make_mut(&mut s.rare).bg_image = None;
            self.decorate(&s, shape, [b.border, b.padding], clip, false, None, (id, None));
        } else if let Some(cells) = self.under_cells(id, &style) {
            // Tło części tabeli widać tylko w jej komórkach, ale układa się na niej całej.
            for c in cells {
                let part = shape_of(self.tree, c, BgBox::Border).rect;
                self.decorate(&style, part.into(), Default::default(), clip, false, Some(shape.rect), (id, None));
            }
        } else {
            self.decorate(&style, shape, [b.border, b.padding], clip, false, None, (id, None));
        }
        // Wspólne krawędzie maluje raz cała tabela.
        let border = if b.merged { Edges::default() } else { b.border };
        if let Some(l) = legend {
            let r = shape.rect;
            let below = Rect::new(l.x, r.y0 + border.top, l.w, r.h());
            for part in [Rect { x1: l.x, ..r }, Rect { x0: l.x + l.w, ..r }, below] {
                let clip = self.list.clip(part.into(), clip, Motion::None);
                self.frame(id, &style, shape, border, clip);
            }
        } else {
            self.frame(id, &style, shape, border, clip);
        }
        // Wnętrze kontrolki, która pisze inaczej niż otoczenie, zna jej rodzaj tylko ze względu na wymiary.
        if let Widget::Symbol(k) = b.widget {
            let turn = self.tree.turn(id);
            let (x, y, _, h) = turn.inverse().rect((shape.rect.x0, shape.rect.y0, shape.rect.w(), shape.rect.h()));
            self.symbol(k, (x, y + h), turn, h, clip, &style);
        } else if b.node.is_some() {
            self.paint_widget(id, b.widget, shape, clip, &style);
        }
        let picture = if b.kind == Kind::Replaced && !style.rare.contain.skip { Some((self.replaced)(id)) } else { None };
        if let Some(picture) = picture {
            let area = shape_in(&self.tree.boxes[id], BgBox::Content, rect).rect;
            let shape = clip_shape(&style, |which| shape_in(&self.tree.boxes[id], which, rect));
            let film = if let Some(Picture::Film(f)) = &picture { Some(f.clone()) } else { None };
            let picture = film.as_ref().and_then(|f| f.poster.clone()).or(picture);
            self.push(clip, fitted(&style, area, shape, picture.unwrap_or_else(|| Picture::Wait(Rc::new((id, area, shape))))));
            if let Some(f) = film {
                self.push(clip, Draw::Image { shape, tile: area, tiling: Tiling::default(), picture: Picture::Controls(f) });
            }
        }
    }

    /// Cienie i tło. `whole` to obszar, na którym układa się obraz tła, gdy pudełko jest tylko kawałkiem elementu.
    /// `owner` to element i pudełko z jego wierszami, jeśli jest śródliniowy.
    #[allow(clippy::too_many_arguments)]
    fn decorate(&mut self, s: &Style, outer: Shape, [border, padding]: [Edges; 2], clip: u32, canvas: bool, whole: Option<Rect>, owner: (Id, Option<Id>)) {
        if !s.visible {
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
            BgBox::Border | BgBox::Area | BgBox::AreaText => outer,
            BgBox::Padding => inner,
            _ => content,
        };
        let r = &*s.rare;
        let images = r.bg_image.as_deref().unwrap_or_default();
        let mixed = r.bg_blend.iter().flat_map(|l| l.iter()).any(|b| *b != Blend::Normal);
        let start = self.list.items.len();
        let mut clip = clip;
        if mixed {
            // Warstwy tła mieszają się tylko ze sobą.
            self.push(clip, Draw::Layer { end: 0, matrix: Plane::IDENTITY, origin: (0.0, 0.0), fixed: false, owner: None, fx: Box::default() });
            clip = 0;
        }
        // Tło strony wypełnia całe okno, ale układa się na pudełku korzenia.
        let area = |b: BgBox| if canvas { Rect::ALL.into() } else { area(b) };
        // Tło z `local` leży na całej przewijanej treści i przewija się razem z nią.
        let port = self.list.plan.within.get(&owner.0).copied().filter(|_| owner.1.is_none() && !canvas && !mixed);
        let port = port.and_then(|c| if let Motion::Scroll(m) = &self.list.clips[c as usize].motion { Some((c, m.back, m.content)) } else { None });
        let local = |i: usize, which: BgBox| {
            let (clip, back, end) = port.filter(|_| nth(&r.bg_attach, i) == Some(Attach::Local) && matches!(which, BgBox::Border | BgBox::Padding | BgBox::Content))?;
            let p = inner.rect;
            let mut whole = Rect { x0: if back.0 { end.0.min(p.x0) } else { p.x0 }, y0: if back.1 { end.1.min(p.y0) } else { p.y0 }, x1: if back.0 { p.x1 } else { end.0.max(p.x1) }, y1: if back.1 { p.y1 } else { end.1.max(p.y1) } };
            let sides = |e: &Edges, k: f32| [e.top * k, e.right * k, e.bottom * k, e.left * k];
            match which {
                BgBox::Border => whole = whole.grow(sides(&border, 1.0)),
                BgBox::Content => whole = whole.grow(sides(&padding, -1.0)),
                _ => {}
            }
            Some((clip, whole))
        };
        let edge = (s, outer, border);
        let color = s.bg_color.resolve(s.color);
        // Kolor strony maluje rasteryzator, chyba że działają na niego efekty z `<html>`.
        if color.a > 0 && (!canvas || grouped(&self.tree.boxes[self.tree.root].style)) {
            // Kolor leży pod ostatnią warstwą i ma jej przycięcie.
            let last = images.len().max(1) - 1;
            let which = nth(&r.bg_clip, last).unwrap_or(BgBox::Border);
            let (clip, shape) = local(last, which).map_or((clip, area(which)), |(clip, rect)| (clip, rect.into()));
            self.inked(clip, which, owner, edge, |b, clip| b.push_inked(clip, owner.0, Draw::Fill(shape, color)));
        }
        let tiles = Tiles { position: &r.bg_position, size: &r.bg_size, repeat: &r.bg_repeat, attach: &r.bg_attach, near: Tiling::of(s).near, zoom: r.zoomed };
        let (loose, unfixed) = (Tiles { attach: &None, ..tiles }, self.list.plan.unfixed.contains(&owner.0));
        for (i, image) in images.iter().enumerate().rev() {
            let which = nth(&r.bg_clip, i).unwrap_or(BgBox::Border);
            let place = match nth(&r.bg_origin, i).unwrap_or(BgBox::Padding) {
                _ if canvas => shape_of(self.tree, self.tree.root, BgBox::Padding).rect,
                b => whole.unwrap_or(area(b).rect),
            };
            let moved = local(i, which);
            let place = local(i, nth(&r.bg_origin, i).unwrap_or(BgBox::Padding)).map_or(place, |l| l.1);
            let (clip, shape) = moved.map_or((clip, area(which)), |(clip, rect)| (clip, rect.into()));
            let blend = nth(&r.bg_blend, i).unwrap_or(Blend::Normal);
            self.inked(clip, which, owner, edge, |b, mut clip| {
                let start = b.list.items.len();
                if blend != Blend::Normal {
                    b.push(clip, Draw::Layer { end: 0, matrix: Plane::IDENTITY, origin: (0.0, 0.0), fixed: false, owner: None, fx: Effects { blend, ..Effects::default() }.into() });
                    clip = 0;
                }
                let before = b.list.items.len();
                b.paint_tiles(if unfixed { &loose } else { &tiles }, i, image, shape, place, s.color, clip);
                b.list.items[before..].iter_mut().for_each(|i| i.ink = owner.0 as u32);
                if blend != Blend::Normal {
                    b.close(start, None);
                }
            });
        }
        if mixed {
            self.close(start, None);
        }
        let clip = self.list.items.get(start).filter(|_| mixed).map_or(clip, |i| i.clip);
        for sh in shadows.iter().filter(|sh| sh.inset) {
            let mut shape = inner.grow([-sh.spread; 4]);
            shape.rect = Rect { x0: shape.rect.x0 + sh.x, x1: shape.rect.x1 + sh.x, y0: shape.rect.y0 + sh.y, y1: shape.rect.y1 + sh.y };
            self.push(clip, Draw::Shadow { shape, hole: inner, blur: sh.blur, color: sh.color.resolve(s.color), inset: true });
        }
    }

    /// Maluje `f` wprost albo, dla `background-clip: text` i `border-area`, tylko w miejscu liter elementu `owner` i jego ramki.
    fn inked(&mut self, clip: u32, which: BgBox, owner: (Id, Option<Id>), (s, outer, border): (&Style, Shape, Edges), f: impl FnOnce(&mut Self, u32)) {
        let (text, area) = (matches!(which, BgBox::Text | BgBox::AreaText), matches!(which, BgBox::Area | BgBox::AreaText));
        if !text && !area {
            return f(self, clip);
        }
        let start = self.list.items.len();
        self.push(clip, Draw::Layer { end: 0, matrix: Plane::IDENTITY, origin: (0.0, 0.0), fixed: false, owner: None, fx: Box::default() });
        f(self, 0);
        let from = self.list.items.len();
        if area {
            // Liczy się miejsce ramki, a nie jej kolor.
            let styles = [s.border_top_style, s.border_right_style, s.border_bottom_style, s.border_left_style];
            self.push(0, Draw::Border { outer, widths: [border.top, border.right, border.bottom, border.left], colors: [Color::BLACK; 4], styles });
        }
        for (owner, line, frag) in text.then(|| self.texts(owner.0, owner.1)).into_iter().flatten() {
            self.push(0, Draw::Text { owner, line, frag, color: Color::BLACK, dx: 0.0, dy: 0.0, blur: 0.0 });
        }
        let last = self.list.items.len();
        self.close(start, Some(LayerMask { start: from, layers: vec![(last, Composite::Add, false)] }));
    }

    /// Obraz rozpięty na ramce. `false`, gdy go nie ma i trzeba namalować zwykłą ramkę.
    fn border_image(&mut self, v: &BorderImage, outer: Rect, border: &Edges, s: &Style, clip: u32) -> bool {
        let (current, look) = (s.color, Tiling::of(s));
        let picture = match &v.source {
            Image::None => return false,
            Image::Url(u) => match (self.images)(u) {
                Some(p) => Some(p),
                None => return false,
            },
            Image::Gradient(_) => None,
        };
        let edges = [border.top, border.right, border.bottom, border.left];
        let outset: [f32; 4] = std::array::from_fn(|i| match &v.outset[i] {
            EdgeWidth::Times(n) => n * edges[i],
            EdgeWidth::Len(l) => l.resolve(0.0),
            EdgeWidth::Auto => 0.0,
        });
        let area = outer.grow(outset);
        let size = [area.h(), area.w(), area.h(), area.w()];
        let (iw, ih) = picture.as_ref().map(Picture::natural).unwrap_or_default().within((area.w(), area.h()));
        let whole = [ih, iw, ih, iw];
        let slice: [f32; 4] = std::array::from_fn(|i| v.slice[i].resolve(whole[i]).clamp(0.0, whole[i]));
        let mut width: [f32; 4] = std::array::from_fn(|i| match &v.width[i] {
            EdgeWidth::Times(n) => n * edges[i],
            EdgeWidth::Len(l) => l.resolve(size[i]),
            EdgeWidth::Auto => slice[i],
        });
        // Za szerokie boki zmniejszają się razem, żeby na siebie nie zachodziły.
        let k = (area.w() / (width[1] + width[3])).min(area.h() / (width[0] + width[2])).min(1.0);
        width = width.map(|w| w * k);
        // Trzy odcinki obrazu i trzy odcinki ramki w poziomie i w pionie: początek i długość.
        let cut = |a: f32, b: f32, all: f32| [(0.0, a), (a, (all - a - b).max(0.0)), (all - b, b)];
        let (sx, sy) = (cut(slice[3], slice[1], iw), cut(slice[0], slice[2], ih));
        let (dx, dy) = (cut(width[3], width[1], area.w()), cut(width[0], width[2], area.h()));
        // Kafelki wzdłuż jednej osi: początek i skala.
        let along = |s: (f32, f32), d: (f32, f32), natural: f32, how: Spread| -> Vec<(f32, f32)> {
            let tile = s.1 * natural;
            if how == Spread::Stretch || tile <= 0.0 || d.1 / tile > 500.0 {
                return vec![(d.0, d.1 / s.1)];
            }
            match how {
                Spread::Round => {
                    let n = (d.1 / tile).round().max(1.0);
                    (0..n as i32).map(|i| (d.0 + d.1 / n * i as f32, d.1 / n / s.1)).collect()
                }
                Spread::Space => {
                    let n = (d.1 / tile).floor();
                    let gap = (d.1 - n * tile) / (n + 1.0);
                    (0..n as i32).map(|i| (d.0 + gap + (tile + gap) * i as f32, natural)).collect()
                }
                _ => {
                    // Jeden kafelek leży na środku, a reszta po obu stronach.
                    let first = (d.1 - tile) / 2.0;
                    let n = (first / tile).ceil().max(0.0);
                    (0..n as i32 * 2 + 1).map(|i| (d.0 + first + tile * (i as f32 - n), natural)).collect()
                }
            }
        };
        let ratio = |w: f32, s: f32| if s > 0.0 && w > 0.0 { w / s } else { 1.0 };
        for row in 0..3 {
            for col in 0..3 {
                let (s, d) = ((sx[col], sy[row]), (dx[col], dy[row]));
                if row == 1 && col == 1 && !v.fill || s.0.1 <= 0.0 || s.1.1 <= 0.0 || d.0.1 <= 0.0 || d.1.1 <= 0.0 {
                    continue;
                }
                let up = if row == 2 { ratio(width[2], slice[2]) } else { ratio(width[0], slice[0]) };
                let side = if col == 2 { ratio(width[1], slice[1]) } else { ratio(width[3], slice[3]) };
                let xs = if col == 1 { along(s.0, d.0, up, v.repeat.0) } else { vec![(d.0.0, d.0.1 / s.0.1)] };
                let ys = if row == 1 { along(s.1, d.1, side, v.repeat.1) } else { vec![(d.1.0, d.1.1 / s.1.1)] };
                let part = Rect::new(area.x0 + d.0.0, area.y0 + d.1.0, d.0.1, d.1.1);
                for &(y, ky) in &ys {
                    for &(x, kx) in &xs {
                        let shape = Rect::new(area.x0 + x, area.y0 + y, s.0.1 * kx, s.1.1 * ky).and(&part).into();
                        let tile = Rect::new(area.x0 + x - s.0.0 * kx, area.y0 + y - s.1.0 * ky, iw * kx, ih * ky);
                        let source = Rect::new(s.0.0 / iw, s.1.0 / ih, s.0.1 / iw, s.1.1 / ih);
                        let tiling = Tiling { view: Some((iw, ih)), part: Some(source), ..look };
                        self.push(clip, match (&picture, &v.source) {
                            (None, Image::Gradient(g)) => Draw::Gradient { shape, tile, tiling, gradient: g.clone(), current },
                            (Some(p), _) => Draw::Image { shape, tile, tiling, picture: p.clone() },
                            _ => return false,
                        });
                    }
                }
            }
        }
        true
    }

    /// Ramka i obrys.
    fn frame(&mut self, id: Id, s: &Style, outer: Shape, border: Edges, clip: u32) {
        if !s.visible {
            return;
        }
        let widths = [border.top, border.right, border.bottom, border.left];
        let replaced = s.rare.border_image.as_ref().is_some_and(|v| self.border_image(v, outer.rect, &border, s, clip));
        let colors = s.border_colors();
        if !replaced && (0..4).any(|i| widths[i] > 0.0 && colors[i].a > 0) {
            let styles = [s.border_top_style, s.border_right_style, s.border_bottom_style, s.border_left_style];
            self.push_inked(clip, id, Draw::Border { outer, widths, colors, styles });
        }
        if s.outline_width > 0.0 && !matches!(s.outline_style, BorderStyle::None | BorderStyle::Hidden) {
            // Ujemny odstęp najwyżej ściska obrys do środka pudełka.
            let by = |size: f32| (s.outline_offset + s.outline_width).max(s.outline_width - size / 2.0);
            let (x, y) = (by(outer.rect.w()), by(outer.rect.h()));
            let shape = outer.grow([y, x, y, x]);
            self.push(clip, Draw::Border { outer: shape, widths: [s.outline_width; 4], colors: [s.outline_color.resolve(s.color); 4], styles: [s.outline_style; 4] });
        }
    }

    /// Dokłada na koniec listy warstwy maski elementu, którego pudełko zajmuje `whole`. `parts` podaje jego części
    /// i obszary, na których układa się obraz, jeśli są inne niż same części.
    fn paint_mask(&mut self, s: &Style, whole: &Rect, border: Edges, parts: impl Fn(&Self, RefBox) -> Vec<(Shape, Option<Rect>)>) -> Option<LayerMask> {
        let r = &s.rare;
        let cut = match r.clip_path.as_deref() {
            Some(ClipPath::Url(u)) => {
                self.list.linked = true;
                self.defs.clip(u, whole)
            }
            _ => None,
        };
        if cut.is_none() && !masked(s) {
            return None;
        }
        let tiles = Tiles { position: &r.mask_position, size: &r.mask_size, repeat: &r.mask_repeat, attach: &None, near: Tiling::of(s).near, zoom: r.zoomed };
        let (start, mut layers) = (self.list.items.len(), Vec::new());
        // Rysunek z dokumentu zaczyna się w rogu pudełka, a jego miary są w pikselach CSS.
        let drawing = |b: &mut Self, picture| b.push(0, Draw::Image { shape: (*whole).into(), tile: *whole, tiling: Tiling::default(), picture });
        // Kształt przycinania to jeszcze jedna warstwa maski, wspólna część z resztą.
        if let Some(picture) = cut {
            drawing(self, picture);
            layers.push((self.list.items.len(), Composite::Intersect, false));
        }
        if let Some(v) = r.mask_border.as_ref().filter(|v| v.source != Image::None) {
            self.border_image(v, *whole, &border, s, 0);
            layers.push((self.list.items.len(), Composite::Add, r.mask_border_luminance));
        }
        for (i, image) in r.mask_image.iter().filter(|l| l.iter().any(|i| *i != Image::None)).flat_map(|l| l.iter()).enumerate() {
            let mode = nth(&r.mask_mode, i).flatten();
            let mut luminance = mode.unwrap_or(false);
            let found = if let Image::Url(u) = image { self.defs.mask(u, whole) } else { None };
            // An icon from a file changes only with the file.
            self.list.linked |= found.is_some() || matches!(image, Image::Url(u) if u.starts_with('#'));
            if let Some((picture, own)) = found {
                luminance = mode.unwrap_or(own);
                drawing(self, picture);
            } else if !matches!(image, Image::Url(u) if u.starts_with('#')) {
                // Obraz, którego nie ma, zakrywa cały element, tak jak w specyfikacji.
                let clip = nth(&r.mask_clip, i).unwrap_or(Some(RefBox::Border));
                let clips = parts(self, clip.unwrap_or(RefBox::Border));
                let areas = parts(self, nth(&r.mask_origin, i).unwrap_or(RefBox::Border));
                for ((shape, _), (own, strip)) in clips.into_iter().zip(areas) {
                    let shape = if clip.is_none() { Rect::ALL.into() } else { shape };
                    self.paint_tiles(&tiles, i, image, shape, strip.unwrap_or(own.rect), s.color, 0);
                }
            }
            layers.push((self.list.items.len(), nth(&r.mask_composite, i).unwrap_or(Composite::Add), luminance));
        }
        Some(LayerMask { start, layers })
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
        let fixed = nth(tiles.attach, i) == Some(Attach::Fixed);
        let area = if fixed { Rect::new(0.0, 0.0, self.tree.viewport.0, self.tree.viewport.1) } else { area };
        let natural = picture.as_ref().map(Picture::natural).unwrap_or_default().by(tiles.zoom);
        let Some((tile, tiling)) = tiles.place(i, &natural, &area) else { return };
        let tiling = Tiling { fixed, ..tiling };
        let draw = match (picture, image) {
            (Some(picture), _) => Draw::Image { shape, tile, tiling, picture },
            (None, Image::Gradient(g)) => Draw::Gradient { shape, tile, tiling, gradient: g.clone(), current },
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

    /// Przekształcenie grupy względem grupy, w której leży. `None`, gdy widać tylko jej ukryty tył.
    fn plane(&self, id: Id) -> Option<Plane> {
        let b = &self.tree.boxes[id];
        if !self.list.plan.deep {
            return Some(css_transform(self.tree, id, &self.area(id)).map_or(Plane::IDENTITY, Plane::from));
        }
        let own = self.space(id);
        if b.style.rare.hide_back && space::is_back(&own) || space::is_flat(&own) {
            return None;
        }
        let own = Plane::of(&own);
        // Dalszy potomek leży na płaszczyźnie elementu, który tworzy przestrzeń.
        Some(match self.room.filter(|_| self.list.plan.shared(self.tree, id).is_none()) {
            Some(p) => Plane::of(&self.space(p)).after(&own),
            None => own,
        })
    }

    /// Whether the matrix of the group comes from more than the element's own style: from a column in which the element
    /// lies or from the space of its parents. `room` is the space around it.
    fn bound(&self, id: Id, room: Option<Id>) -> bool {
        let spatial = |p: Id| self.tree.boxes[p].style.rare.perspective.is_some() || preserves(&self.tree.boxes[p].style);
        let deep = || room.is_some() || spatial(id) || self.tree.boxes[id].style.rare.hide_back || self.list.plan.element_above(self.tree, id).is_some_and(spatial);
        self.only != NONE || !tree_pieces(self.tree, id).is_empty() || self.list.plan.deep && deep()
    }

    /// Przekształcenie względem płaszczyzny, na której leży cała wspólna przestrzeń.
    fn space(&self, id: Id) -> Space {
        let at = |id: Id| {
            (&self.tree.boxes[id].style, self.area(id))
        };
        let (s, r) = at(id);
        let r = space::reference(&self.tree.boxes[id], &r);
        let mut out = space::space(s, &r, crate::offset::of_box(self.tree, id, &r));
        if let Some(p) = self.list.plan.element_above(self.tree, id) {
            let (s, r) = at(p);
            if let Some(eye) = space::perspective(s, &r) {
                out = space::product(&eye, &out);
            }
            if preserves(s) {
                out = space::product(&self.space(p), &out);
            }
        }
        out
    }

    }
