//! SVG: drzewo dokumentu i style zamienione na scenę wektorową.
//!
//! Ta sama droga obsługuje `<svg>` w HTML i pliki użyte jako obraz. Plik czyta parser HTML, a style liczy zwykła kaskada.

mod filter;
mod number;
mod paint;
mod place;
mod text;

use number::{length, points};
pub use place::{Letter, Place};
use rf_css::{
    Cascade, Sheet, State, Style,
    style::{BgBox, Display, Overflow, Size, TransformBox},
};
use rf_dom::{Document, Name, NodeId, Ns, Quirks};
use rf_layout::Natural;
use rf_render::{Defs, Fit, IDENTITY, Matrix, Node, Path, Picture, Ramp, Rect, Scene, about, motion, apply, effects, flat, graph::Program, invert, mul, origin};
use rf_text::Fonts;
use std::{borrow::Cow, cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

/// What may be under the pointer in a drawing, and the area it reaches.
pub type Spots = Vec<(NodeId, Rect)>;
/// Dostęp do obrazów z `<image>`.
pub type Images<'a> = &'a dyn Fn(&str) -> Option<Picture>;
/// Access to the files with shapes for `<use href="icons.svg#name">`.
pub type Sprites<'a> = &'a dyn Fn(&str) -> Option<Rc<Sprite>>;

/// A file whose elements are drawn by `<use>` on a page, each with the styles from its own file and what it inherits from the `<use>`.
pub struct Sprite {
    doc: Document,
    svg: NodeId,
    cascade: RefCell<Cascade>,
}

impl Sprite {
    pub fn new(source: &str) -> Option<Sprite> {
        let (doc, svg) = read(source)?;
        let cascade = RefCell::new(cascade(&doc, svg, (300.0, 150.0)));
        Some(Sprite { doc, svg, cascade })
    }
}

/// Najgłębsze zagnieżdżenie elementów razem z `use`, maskami i wzorami. Chroni stos.
const DEPTH: usize = 96;
/// Łączny koszt sceny w punktach ścieżek. Zagnieżdżone `use` potrafią mnożyć treść wykładniczo.
const BUDGET: usize = 3_000_000;

pub struct Builder<'a> {
    doc: &'a Document,
    cascade: &'a mut Cascade,
    state: &'a State,
    fonts: &'a Fonts,
    images: Images<'a>,
    pub sprites: Sprites<'a>,
    /// Elementy z identyfikatorem. Powstaje przy pierwszym odwołaniu.
    /// Identyfikatory z drzew, które już przejrzeliśmy: dokumentu i korzeni cienia.
    ids: HashMap<NodeId, HashMap<&'a str, NodeId>>,
    scope: NodeId,
    /// Style elementów, do których prowadzą odwołania, i ich przodków.
    styles: HashMap<NodeId, Rc<Style>>,
    ramps: HashMap<NodeId, Option<Arc<Ramp>>>,
    /// Elementy właśnie rozwijane przez odwołania. Powtórzenie oznacza cykl.
    active: Vec<NodeId>,
    depth: usize,
    /// The `zoom` of the page element that uses a clip or a mask.
    zoom: f32,
    budget: usize,
}

/// Otoczenie elementu: przekształcenie do układu sceny i rozmiar, od którego liczą się procenty.
#[derive(Clone, Copy)]
struct Cx {
    matrix: Matrix,
    size: (f32, f32),
    mode: Mode,
}

/// Po co powstają węzły.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Paint,
    /// W `<clipPath>` liczy się sam kształt, bez kolorów i obrysu.
    Clip,
    /// Do zmierzenia elementu potrzebne są też kształty, których nie widać.
    Measure,
    /// Jak `Measure`, ale razem z obrysem.
    Outline,
}

/// `viewBox` elementu. Pusty lub ujemny jest niepoprawny.
fn view_box(doc: &Document, n: NodeId) -> Option<Rect> {
    let v: Vec<f32> = number::Numbers::new(doc.attr(n, "viewBox")?).collect();
    matches!(v.as_slice(), [_, _, w, h] if *w > 0.0 && *h > 0.0).then(|| Rect::new(v[0], v[1], v[2], v[3]))
}

fn fit(doc: &Document, n: NodeId) -> Fit {
    let Some(v) = doc.attr(n, "preserveAspectRatio") else { return Fit::default() };
    let mut words = v.split_ascii_whitespace().skip_while(|w| *w == "defer");
    let word = words.next().unwrap_or_default();
    let at = |axis: &str| {
        let i = word.find(axis)?;
        Some(match word.get(i + 1..i + 4)? {
            "Min" => 0.0,
            "Mid" => 0.5,
            "Max" => 1.0,
            _ => return None,
        })
    };
    let slice = words.next() == Some("slice");
    match (at("x"), at("Y")) {
        (Some(x), Some(y)) => Fit { align: Some((x, y)), slice },
        _ if word == "none" => Fit { align: None, slice: false },
        _ => Fit { slice, ..Fit::default() },
    }
}

/// Naturalny rozmiar rysunku z atrybutów `<svg>`.
pub fn natural(doc: &Document, svg: NodeId) -> Natural {
    let get = |name| doc.attr(svg, name).filter(|v| !v.contains('%')).and_then(|v| length(v, 16.0, 0.0)).filter(|v| *v >= 0.0);
    let (w, h) = (get("width"), get("height"));
    let ratio = match (w, h) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some(w / h),
        _ => view_box(doc, svg).map(|v| v.w() / v.h()),
    };
    Natural { w, h, ratio }
}

/// Czy dane wyglądają na plik SVG.
pub fn detect(data: &[u8]) -> bool {
    let head = &data[..data.len().min(4096)];
    let start = head.iter().position(|b| !b.is_ascii_whitespace() && !matches!(b, 0xEF | 0xBB | 0xBF));
    start.is_some_and(|i| head[i] == b'<') && head.windows(4).any(|w| w == b"<svg")
}

/// Podstawia encje z DOCTYPE. Zapisywał w nich style dawny Illustrator, a parser HTML ich nie zna.
fn entities(source: &str) -> Cow<'_, str> {
    let head = &source[..source.find("<svg").unwrap_or(0)];
    let list: Vec<(&str, &str)> = head
        .split("<!ENTITY")
        .skip(1)
        .filter_map(|e| {
            let (name, rest) = e.trim_start().split_once(|c: char| c.is_ascii_whitespace())?;
            let quote = rest.trim_start().chars().next().filter(|c| matches!(c, '"' | '\''))?;
            Some((name, rest.trim_start()[1..].split(quote).next()?))
        })
        .collect();
    if list.is_empty() {
        return source.into();
    }
    // Wartości nie rozwijamy ponownie, a wynik ma limit, więc encje nie wypełnią pamięci.
    let mut out = String::with_capacity(source.len());
    let mut rest = &source[head.len()..];
    while let Some(i) = rest.find('&').filter(|_| out.len() < 32 << 20) {
        out += &rest[..i];
        rest = &rest[i..];
        let found = list.iter().find(|(name, _)| rest[1..].strip_prefix(name).is_some_and(|r| r.starts_with(';')));
        let (text, used) = found.map_or(("&", 1), |(name, value)| (*value, name.len() + 2));
        out += text;
        rest = &rest[used..];
    }
    (out + rest).into()
}

/// The document of an SVG file and its root.
fn read(source: &str) -> Option<(Document, NodeId)> {
    let mut doc = rf_html::parse(&entities(source));
    doc.quirks = Quirks::No;
    let svg = doc.descendants(NodeId::ROOT).find(|&n| is(&doc, n, "svg"))?;
    // Element `<svg>` ma być korzeniem, bo tak widzą go selektory `:root` i `svg > g`.
    while let Some(c) = doc.first_child(NodeId::ROOT) {
        doc.detach(c);
    }
    doc.append(NodeId::ROOT, svg);
    Some((doc, svg))
}

/// The styles an SVG file carries.
fn cascade(doc: &Document, svg: NodeId, size: (f32, f32)) -> Cascade {
    let sheets = doc.descendants(svg).filter(|&n| is(doc, n, "style")).map(|n| Rc::new(Sheet::parse(doc.text_content(n)))).collect();
    Cascade::new(sheets, size, doc.quirks)
}

/// Obraz z pliku SVG. Nie wykonuje skryptów i niczego nie pobiera: `images` dostaje tylko adresy `data:`.
/// `fragment` to część adresu po `#`: element w stanie `:target` albo `<view>`, który wyznacza widoczny wycinek.
pub fn image(source: &str, fragment: Option<&str>, fonts: &Fonts, images: Images) -> Option<Scene> {
    let (mut doc, svg) = read(source)?;
    let target = fragment.and_then(|f| doc.descendants(svg).find(|&n| doc.attr_named(n, Name::ID) == Some(f)));
    if let Some(v) = target.filter(|&n| is(&doc, n, "view")) {
        // The attributes of a `<view>` replace those of the root.
        for name in ["viewBox", "preserveAspectRatio"] {
            if let Some(value) = doc.attr(v, name).map(str::to_owned) {
                doc.set_attr(svg, name, &value);
            }
        }
    }
    let natural = natural(&doc, svg);
    let size = natural.within((300.0, 150.0));
    let mut cascade = cascade(&doc, svg, size);
    let state = State { target, ..State::default() };
    let local = |url: &str| if url.trim_start().starts_with("data:") { images(url) } else { None };
    let style = cascade.style(&doc, svg, None, &state);
    let mut builder = Builder::new(&doc, &mut cascade, &state, fonts, &local);
    let mut scene = builder.scene(svg, &style, size);
    let area = Rect::new(0.0, 0.0, size.0, size.1);
    let effects = effects(&style.rare.filter, style.color, |u, tainted| builder.program_for(u, &area, size, tainted));
    if let Some(matrix) = invert(&scene.matrix(size.0, size.1)).filter(|_| !effects.is_empty()) {
        scene.nodes = vec![Node::Filter { nodes: std::mem::take(&mut scene.nodes), effects, matrix }];
    }
    if scene.view.is_none() {
        // Bez `viewBox` obraz rozciąga się jak zwykłe piksele, bez zachowania proporcji.
        scene.view = Some(area).filter(|v| !v.is_empty());
        scene.fit.align = None;
    }
    scene.overflow = false;
    scene.back = Some(style.bg_color.resolve(style.color)).filter(|c| c.a > 0);
    Some(scene)
}

fn is(doc: &Document, n: NodeId, tag: &str) -> bool {
    doc.ns(n) == Some(Ns::Svg) && doc.tag(n) == Some(tag)
}

/// Czy rysunek może wyjść poza swoje pudełko. Dokąd, wyznacza dopiero przycięcie na stronie.
fn spills(s: &Style) -> bool {
    s.overflow_x == Overflow::Visible || s.overflow_y == Overflow::Visible || s.rare.clip_margin != (BgBox::Content, 0.0)
}

impl<'a> Builder<'a> {
    pub fn new(doc: &'a Document, cascade: &'a mut Cascade, state: &'a State, fonts: &'a Fonts, images: Images<'a>) -> Self {
        Builder { doc, cascade, state, fonts, images, sprites: &|_| None, ids: HashMap::new(), scope: NodeId::ROOT, styles: HashMap::new(), ramps: HashMap::new(), active: vec![], depth: 0, zoom: 1.0, budget: BUDGET }
    }

    /// Rysunek z elementu `<svg>` o znanym stylu i rozmiarze pudełka w pikselach CSS.
    pub fn scene(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32)) -> Scene {
        self.scope = self.doc.scope(svg);
        let k = style.rare.zoomed;
        let (plain, size) = unzoomed(style, size);
        let style = &plain;
        let mut view = view_box(self.doc, svg);
        let (mut nodes, before) = (Vec::new(), self.budget);
        if self.doc.attr(svg, "viewBox").is_none() || view.is_some() {
            self.children(svg, style, &within(view, size, IDENTITY, Mode::Paint), &mut nodes);
        }
        let mut fit = fit(self.doc, svg);
        if view.is_none() && k != 1.0 {
            view = Some(Rect::new(0.0, 0.0, size.0, size.1)).filter(|v| !v.is_empty());
            fit.align = None;
        }
        Scene { nodes, natural: natural(self.doc, svg), view, fit, overflow: spills(style), back: None, weight: before - self.budget }
    }

    /// Rysunek dla elementu strony, którego pudełko zajmuje `area`. Układ współrzędnych zaczyna się w rogu pudełka.
    fn overlay(&mut self, n: NodeId, area: &Rect, f: impl FnOnce(&mut Self, &Rect, &Cx, &mut Vec<Node>)) -> Picture {
        let k = self.zoom;
        let size = (area.w() / k, area.h() / k);
        let (mut nodes, before) = (Vec::new(), self.budget);
        self.guarded(n, |this| f(this, &Rect::new(0.0, 0.0, size.0, size.1), &Cx { matrix: [k, 0.0, 0.0, k, 0.0, 0.0], size, mode: Mode::Paint }, &mut nodes));
        Picture::Scene(Rc::new(Scene { nodes, overflow: true, weight: before - self.budget, ..Scene::default() }))
    }

    fn attr(&self, n: NodeId, name: &str) -> Option<&'a str> {
        self.doc.attr(n, name)
    }

    /// Długość z atrybutu. `axis` wybiera podstawę procentów: 0 to szerokość, 1 wysokość, 2 przekątna.
    fn length(&self, n: NodeId, name: &str, s: &Style, cx: &Cx, axis: usize) -> Option<f32> {
        length(self.attr(n, name)?, s.font_size, percent_base(cx.size, axis))
    }

    fn style(&mut self, n: NodeId, parent: &Rc<Style>) -> Rc<Style> {
        self.cascade.style(self.doc, n, Some(parent), self.state)
    }

    /// Styl elementu w jego własnym miejscu dokumentu, np. gradientu w `<defs>`.
    fn own_style(&mut self, n: NodeId) -> Rc<Style> {
        if let Some(s) = self.styles.get(&n) {
            return s.clone();
        }
        let mut chain = vec![n];
        let mut known = None;
        while let Some(p) = self.doc.parent(chain[chain.len() - 1]).filter(|&p| p != NodeId::ROOT) {
            known = self.styles.get(&p).cloned();
            if known.is_some() {
                break;
            }
            chain.push(p);
        }
        for n in chain.into_iter().rev() {
            let s = self.cascade.style(self.doc, n, known.as_ref(), self.state);
            self.styles.insert(n, s.clone());
            known = Some(s);
        }
        known.unwrap()
    }

    /// Element wskazany przez `#id`, najpierw w tym samym drzewie, a potem w dokumencie.
    fn by_id(&mut self, id: &str) -> Option<NodeId> {
        let doc = self.doc;
        let mut find = |scope: NodeId| {
            let ids = self.ids.entry(scope).or_insert_with(|| {
                let mut ids = HashMap::new();
                for n in doc.descendants(scope) {
                    if let Some(id) = doc.attr_named(n, Name::ID) {
                        ids.entry(id).or_insert(n);
                    }
                }
                ids
            });
            ids.get(id).copied()
        };
        find(self.scope).or_else(|| find(NodeId::ROOT))
    }

    /// Element SVG o podanym znaczniku wskazany przez `#id` albo samo `id`.
    fn target(&mut self, id: &str, tag: &str) -> Option<NodeId> {
        self.by_id(id.strip_prefix('#').unwrap_or(id)).filter(|&n| is(self.doc, n, tag))
    }

    fn href(&self, n: NodeId) -> Option<&'a str> {
        self.attr(n, "href").or_else(|| self.attr(n, "xlink:href")).map(str::trim).filter(|h| !h.is_empty())
    }

    fn linked(&mut self, n: NodeId) -> Option<NodeId> {
        let id = self.href(n)?.strip_prefix('#')?;
        self.by_id(id)
    }

    /// Wykonuje `f`, jeśli `n` nie jest właśnie rozwijany.
    fn guarded<T>(&mut self, n: NodeId, f: impl FnOnce(&mut Self) -> T) -> Option<T> {
        if self.active.contains(&n) || self.active.len() >= DEPTH / 4 {
            return None;
        }
        self.active.push(n);
        let r = f(self);
        self.active.pop();
        Some(r)
    }

    fn children(&mut self, n: NodeId, style: &Rc<Style>, cx: &Cx, out: &mut Vec<Node>) {
        for c in self.doc.children(n) {
            self.element(c, style, cx, out);
        }
    }

    fn element(&mut self, n: NodeId, parent: &Rc<Style>, cx: &Cx, out: &mut Vec<Node>) {
        if self.doc.ns(n) != Some(Ns::Svg) || self.depth >= DEPTH || self.budget == 0 {
            return;
        }
        let doc = self.doc;
        let tag = doc.tag(n).unwrap_or_default();
        if !place::drawn(tag) {
            return;
        }
        self.budget = self.budget.saturating_sub(8);
        self.depth += 1;
        let style = self.style(n, parent);
        if style.display != Display::None {
            self.render(n, tag, &style, cx, out);
        }
        self.depth -= 1;
    }

    fn render(&mut self, n: NodeId, tag: &str, style: &Rc<Style>, cx: &Cx, out: &mut Vec<Node>) {
        let own = self.own_transform(n, tag, style, cx);
        let cx = &Cx { matrix: own.map_or(cx.matrix, |m| mul(&cx.matrix, &m)), ..*cx };
        if !cx.matrix.iter().all(|v| v.is_finite()) {
            return;
        }
        let mut nodes = Vec::new();
        self.content(n, tag, style, cx, &mut nodes);
        self.effects(Some((n, tag)), style, cx, nodes, out);
    }

    /// Przekształcenie z CSS albo z atrybutu. Punkt odniesienia to początek układu, o ile autor nie podał innego.
    pub(crate) fn own_transform(&mut self, n: NodeId, tag: &str, style: &Rc<Style>, cx: &Cx) -> Option<Matrix> {
        let attr = self.attr(n, "transform");
        if !style.transformed() && attr.is_none() {
            return None;
        }
        let mut area = Rect::new(0.0, 0.0, cx.size.0, cx.size.1);
        if style.rare.transform_box != TransformBox::View {
            let outer = matches!(style.rare.transform_box, TransformBox::Stroke | TransformBox::Border);
            area = self.measure(n, tag, style, cx, outer).unwrap_or_default();
        }
        // The attribute stands in for the `transform` property, after `translate`, `rotate` and `scale`.
        let own = attr.filter(|_| style.transform.is_none()).map_or(IDENTITY, number::transform);
        let pivot = origin(style, &area).unwrap_or((area.x0, area.y0));
        let motion = motion(style, &area, pivot, (0.0, 0.0), &|_| Rect::new(0.0, 0.0, cx.size.0, cx.size.1).into());
        let m = mul(&flat(style, &area, motion), &own);
        Some(about(pivot, &m))
    }

    /// Prostokąt otaczający element w jego własnym układzie, z obrysem albo bez niego. `None`, gdy nie ma w nim żadnego kształtu.
    pub(crate) fn measure(&mut self, n: NodeId, tag: &str, style: &Rc<Style>, cx: &Cx, outer: bool) -> Option<Rect> {
        let mut nodes = Vec::new();
        let mode = if outer { Mode::Outline } else { Mode::Measure };
        self.content(n, tag, style, &Cx { matrix: IDENTITY, mode, ..*cx }, &mut nodes);
        paint::bounds(&nodes, &IDENTITY)
    }

    fn content(&mut self, n: NodeId, tag: &str, style: &Rc<Style>, cx: &Cx, nodes: &mut Vec<Node>) {
        match tag {
            "g" | "a" => self.children(n, style, cx, nodes),
            "switch" => {
                if let Some(c) = self.chosen(n) {
                    self.element(c, style, cx, nodes);
                }
            }
            "svg" => {
                let (at, size) = self.frame(n, style, cx);
                self.viewport(n, style, at, size, cx, nodes);
            }
            "use" => {
                let get = |name, axis| self.geometry(n, name, style, cx, axis);
                let at = (get("x", 0).unwrap_or(0.0), get("y", 1).unwrap_or(0.0));
                let (w, h) = (get("width", 0), get("height", 1));
                if let Some(t) = self.linked(n) {
                    self.guarded(t, |this| this.reuse(t, style, at, (w, h), cx, nodes));
                } else if let Some((file, sprite)) = self.href(n).filter(|h| !h.starts_with('#')).and_then(|h| Some((h, (self.sprites)(h)?))) {
                    let state = State::default();
                    let mut cascade = sprite.cascade.borrow_mut();
                    let mut there = Builder::new(&sprite.doc, &mut cascade, &state, self.fonts, &|_| None);
                    (there.depth, there.budget) = (self.depth, self.budget);
                    let t = file.split_once('#').map_or(Some(sprite.svg), |(_, id)| there.by_id(id));
                    if let Some(t) = t {
                        there.guarded(t, |there| there.reuse(t, style, at, (w, h), cx, nodes));
                    }
                    self.budget = there.budget;
                }
            }
            "text" => self.text(n, style, cx, nodes),
            "image" => self.image(n, style, cx, nodes),
            _ => {
                if let Some(path) = self.shape(n, tag, style, cx) {
                    let mut above = Vec::new();
                    if matches!(tag, "path" | "line" | "polyline" | "polygon") {
                        self.markers(&path, style, cx, &mut above);
                    }
                    let total = self.attr(n, "pathLength").and_then(|v| v.trim().parse().ok());
                    self.paint(path, style, cx, total, None, nodes);
                    nodes.extend(above);
                }
            }
        }
    }

    /// Treść `<use>`: symbol dostaje własny obszar, a inne elementy tylko przesunięcie.
    fn reuse(&mut self, t: NodeId, style: &Rc<Style>, at: (f32, f32), size: (Option<f32>, Option<f32>), cx: &Cx, out: &mut Vec<Node>) {
        let nested = is(self.doc, t, "svg");
        if !nested && !is(self.doc, t, "symbol") {
            let cx = Cx { matrix: mul(&cx.matrix, &[1.0, 0.0, 0.0, 1.0, at.0, at.1]), ..*cx };
            return self.element(t, style, &cx, out);
        }
        let inner = self.style(t, style);
        if self.depth >= DEPTH || inner.display == Display::None {
            return;
        }
        self.depth += 1;
        let own = |name, axis| self.length(t, name, &inner, cx, axis).filter(|_| nested);
        let size = (size.0.or(own("width", 0)).unwrap_or(cx.size.0), size.1.or(own("height", 1)).unwrap_or(cx.size.1));
        self.viewport(t, &inner, at, size, cx, out);
        self.depth -= 1;
    }

    /// Zagnieżdżony obszar rysowania: `<svg>` w `<svg>` albo `<symbol>`.
    fn viewport(&mut self, n: NodeId, style: &Rc<Style>, at: (f32, f32), (w, h): (f32, f32), cx: &Cx, out: &mut Vec<Node>) {
        if !(w > 0.0 && h > 0.0) {
            return;
        }
        let (place, inner) = self.inner(n, at, (w, h), cx);
        let mut nodes = Vec::new();
        self.children(n, style, &inner, &mut nodes);
        clip_to(nodes, (w, h), place, style.overflow_x != Overflow::Visible, out);
    }

    /// Where a nested drawing area starts, and what surrounds its content.
    fn inner(&self, n: NodeId, at: (f32, f32), (w, h): (f32, f32), cx: &Cx) -> (Matrix, Cx) {
        let place = mul(&cx.matrix, &[1.0, 0.0, 0.0, 1.0, at.0, at.1]);
        let view = view_box(self.doc, n);
        let matrix = view.map_or(place, |v| mul(&place, &fit(self.doc, n).matrix(&v, w, h)));
        (place, within(view, (w, h), matrix, cx.mode))
    }

    /// The corner and the size of a nested `<svg>`.
    fn frame(&self, n: NodeId, style: &Style, cx: &Cx) -> ((f32, f32), (f32, f32)) {
        let get = |name, axis| self.geometry(n, name, style, cx, axis);
        ((get("x", 0).unwrap_or(0.0), get("y", 1).unwrap_or(0.0)), (get("width", 0).unwrap_or(cx.size.0), get("height", 1).unwrap_or(cx.size.1)))
    }

    /// The one child of a `<switch>` that shows: the first we can draw. Those for a language are left out.
    fn chosen(&self, n: NodeId) -> Option<NodeId> {
        let doc = self.doc;
        doc.children(n).find(|&c| doc.ns(c) == Some(Ns::Svg) && doc.tag(c) != Some("foreignObject") && doc.attr(c, "systemLanguage").is_none())
    }

    fn image(&mut self, n: NodeId, style: &Rc<Style>, cx: &Cx, out: &mut Vec<Node>) {
        if cx.mode == Mode::Clip || cx.mode == Mode::Paint && !style.visible {
            return;
        }
        let Some(picture) = self.href(n).and_then(self.images) else { return };
        let get = |name, axis| self.geometry(n, name, style, cx, axis);
        let natural = picture.natural();
        let size = Natural { w: get("width", 0), h: get("height", 1), ratio: natural.ratio };
        let (w, h) = if size.w.is_none() && size.h.is_none() { natural.within((300.0, 150.0)) } else { size.within(cx.size) };
        self.fitted(n, picture, &Rect::new(get("x", 0).unwrap_or(0.0), get("y", 1).unwrap_or(0.0), w, h), cx, out);
    }

    /// Wpasowuje obraz w `area` tak, jak każe `preserveAspectRatio` elementu `n`.
    pub(crate) fn fitted(&mut self, n: NodeId, picture: Picture, area: &Rect, cx: &Cx, out: &mut Vec<Node>) {
        let (w, h) = (area.w(), area.h());
        let own = picture.natural().within((w, h));
        if !(w > 0.0 && h > 0.0 && own.0 > 0.0 && own.1 > 0.0) {
            return;
        }
        let place = mul(&cx.matrix, &[1.0, 0.0, 0.0, 1.0, area.x0, area.y0]);
        let fit = fit(self.doc, n);
        let matrix = mul(&place, &fit.matrix(&Rect::new(0.0, 0.0, own.0, own.1), w, h));
        clip_to(vec![Node::Image { picture, size: own, matrix }], (w, h), place, fit.slice, out);
    }

    /// Miara kształtu. Wartość z arkusza ma pierwszeństwo przed atrybutem.
    fn geometry(&self, n: NodeId, name: &str, s: &Style, cx: &Cx, axis: usize) -> Option<f32> {
        let r = &s.rare;
        let own = match name {
            "width" => if let Size::Len(l) = &s.width { Some(l) } else { None },
            "height" => if let Size::Len(l) = &s.height { Some(l) } else { None },
            "x" => r.svg_x.as_ref(),
            "y" => r.svg_y.as_ref(),
            "cx" => r.svg_cx.as_ref(),
            "cy" => r.svg_cy.as_ref(),
            "r" => r.svg_r.as_ref(),
            "rx" => r.svg_rx.as_ref(),
            "ry" => r.svg_ry.as_ref(),
            _ => None,
        };
        own.map(|l| l.resolve(percent_base(cx.size, axis))).or_else(|| self.length(n, name, s, cx, axis))
    }

    /// The radii of a circle or an ellipse. A radius that is missing or below zero is that of the other axis.
    pub(crate) fn radii(&self, n: NodeId, tag: &str, s: &Style, cx: &Cx) -> (f32, f32) {
        let get = |name, axis| self.geometry(n, name, s, cx, axis).filter(|v| *v >= 0.0);
        let (rx, ry) = if tag == "circle" { (get("r", 2), None) } else { (get("rx", 0), get("ry", 1)) };
        (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0))
    }

    /// A basic shape as a path.
    fn shape(&mut self, n: NodeId, tag: &str, s: &Style, cx: &Cx) -> Option<Path> {
        let get = |name, axis| self.geometry(n, name, s, cx, axis);
        let or0 = |name, axis| get(name, axis).unwrap_or(0.0);
        let path = match tag {
            "path" => number::path(self.attr(n, "d")?),
            "polyline" | "polygon" => points(self.attr(n, "points")?, tag == "polygon"),
            "line" => {
                let mut p = Path::default();
                p.move_to((or0("x1", 0), or0("y1", 1)));
                p.line_to((or0("x2", 0), or0("y2", 1)));
                p
            }
            "rect" => {
                let (w, h) = (get("width", 0).filter(|v| *v > 0.0)?, get("height", 1).filter(|v| *v > 0.0)?);
                let (rx, ry) = (get("rx", 0).filter(|v| *v >= 0.0), get("ry", 1).filter(|v| *v >= 0.0));
                Path::rect(or0("x", 0), or0("y", 1), w, h, rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0))
            }
            _ => {
                let (rx, ry) = self.radii(n, tag, s, cx);
                (rx > 0.0 && ry > 0.0).then(|| Path::ellipse(or0("cx", 0), or0("cy", 1), rx, ry))?
            }
        };
        self.budget = self.budget.saturating_sub(path.len());
        (!path.is_empty()).then_some(path)
    }

    /// Znaczniki, np. groty strzałek, w wierzchołkach ścieżki.
    fn markers(&mut self, path: &Path, style: &Rc<Style>, cx: &Cx, out: &mut Vec<Node>) {
        let r = &style.rare;
        let kinds = [&r.marker_start, &r.marker_mid, &r.marker_end];
        if cx.mode != Mode::Paint || !style.visible || kinds.iter().all(|k| k.is_none()) {
            return;
        }
        let vertices = path.vertices();
        let targets = kinds.map(|k| k.as_ref().and_then(|id| self.target(id, "marker")));
        let width = r.stroke_width.resolve(percent_base(cx.size, 2));
        for (i, &(at, along)) in vertices.iter().enumerate() {
            // Na jednym punkcie mogą leżeć i początek, i koniec.
            let which = [i == 0, i > 0 && i + 1 < vertices.len(), i + 1 == vertices.len()];
            for (k, _) in which.iter().enumerate().filter(|w| *w.1) {
                if let Some(m) = targets[k].filter(|_| self.budget > 0) {
                    self.guarded(m, |this| this.marker(m, at, along, k == 0, width, cx, out));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn marker(&mut self, m: NodeId, at: (f32, f32), along: (f32, f32), start: bool, stroke: f32, cx: &Cx, out: &mut Vec<Node>) {
        let s = self.own_style(m);
        let get = |name, axis| self.length(m, name, &s, cx, axis);
        let (w, h) = (get("markerWidth", 0).unwrap_or(3.0), get("markerHeight", 1).unwrap_or(3.0));
        if !(w > 0.0 && h > 0.0) {
            return;
        }
        let angle = match self.attr(m, "orient").unwrap_or("0").trim() {
            "auto" => along.1.atan2(along.0),
            "auto-start-reverse" => along.1.atan2(along.0) + if start { std::f32::consts::PI } else { 0.0 },
            v => v.trim_end_matches("deg").parse::<f32>().unwrap_or(0.0).to_radians(),
        };
        let k = if self.attr(m, "markerUnits") == Some("userSpaceOnUse") { 1.0 } else { stroke };
        let view = view_box(self.doc, m);
        let content = view.map_or(IDENTITY, |v| fit(self.doc, m).matrix(&v, w, h));
        let anchor = apply(&content, (get("refX", 0).unwrap_or(0.0), get("refY", 1).unwrap_or(0.0)));
        let (sin, cos) = angle.sin_cos();
        let turned = mul(&cx.matrix, &[cos * k, sin * k, -sin * k, cos * k, at.0, at.1]);
        let place = mul(&turned, &[1.0, 0.0, 0.0, 1.0, -anchor.0, -anchor.1]);
        let mut nodes = Vec::new();
        self.children(m, &s, &Cx { matrix: mul(&place, &content), size: view.map_or((w, h), |v| (v.w(), v.h())), mode: Mode::Paint }, &mut nodes);
        clip_to(nodes, (w, h), place, s.overflow_x != Overflow::Visible, out);
    }
}

impl Defs for Builder<'_> {
    fn enter(&mut self, n: NodeId, zoom: f32) {
        self.zoom = zoom;
        self.scope = self.doc.scope(n);
    }

    fn clip(&mut self, url: &str, area: &Rect) -> Option<Picture> {
        let c = self.target(url, "clipPath")?;
        Some(self.overlay(c, area, |this, area, cx, out| this.clip_shapes(c, area, cx, out)))
    }

    fn mask(&mut self, url: &str, area: &Rect) -> Option<(Picture, bool)> {
        let m = self.target(url, "mask")?;
        let luminance = !self.own_style(m).rare.mask_alpha;
        Some((self.overlay(m, area, |this, area, cx, out| this.mask_content(m, area, cx, out)), luminance))
    }

    fn filter(&mut self, url: &str, area: &Rect, reach: &Rect, tainted: bool) -> Option<Program> {
        self.program_for(url, reach, (area.w(), area.h()), tainted)
    }
}

/// Inside, one unit is one CSS pixel. `zoom` enlarges the finished drawing.
fn unzoomed(style: &Rc<Style>, size: (f32, f32)) -> (Rc<Style>, (f32, f32)) {
    let k = style.rare.zoomed;
    if k == 1.0 { (style.clone(), size) } else { (Rc::new(style.magnified(1.0 / k)), (size.0 / k, size.1 / k)) }
}

/// Whether the nodes, or the shapes of a mask, cover a point.
fn covers(nodes: &[Node], at: (f32, f32)) -> bool {
    nodes.iter().any(|n| match n {
        Node::Path { path, matrix, stroke: Some(s), .. } => path.stroke_holds(s, matrix, at),
        Node::Path { path, matrix, even_odd, .. } => path.holds(matrix, at, *even_odd),
        Node::Image { size, matrix, .. } => invert(matrix).is_some_and(|m| Rect::new(0.0, 0.0, size.0, size.1).holds(apply(&m, at))),
        Node::Group { nodes, mask, .. } => covers(nodes, at) && mask.as_ref().is_none_or(|m| covers(&m.0, at)),
        Node::Filter { nodes, .. } => covers(nodes, at),
    })
}

/// What surrounds the content of a drawing area of this size.
fn within(view: Option<Rect>, size: (f32, f32), matrix: Matrix, mode: Mode) -> Cx {
    Cx { matrix, size: view.map_or(size, |v| (v.w(), v.h())), mode }
}

fn percent_base((w, h): (f32, f32), axis: usize) -> f32 {
    [w, h, w.hypot(h) / std::f32::consts::SQRT_2][axis]
}

/// Dokłada węzły przycięte do prostokąta od zera w układzie `matrix`.
fn clip_to(nodes: Vec<Node>, (w, h): (f32, f32), matrix: Matrix, on: bool, out: &mut Vec<Node>) {
    if !on {
        out.extend(nodes);
    } else if !nodes.is_empty() {
        let mask = paint::white(Path::rect(0.0, 0.0, w, h, 0.0, 0.0), matrix, false);
        out.push(Node::Group { nodes, opacity: 1.0, mask: Some((vec![mask], false)) });
    }
}
