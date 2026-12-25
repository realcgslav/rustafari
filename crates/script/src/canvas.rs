//! Rysowanie na `<canvas>`: `CanvasRenderingContext2D`, `Path2D`, gradienty, wzory i `measureText`.
//!
//! Kontekst należy do elementu albo do obiektu z `canvas.js` (`OffscreenCanvas`, `ImageBitmap`) i jest jego częścią
//! o nazwie `context`. Maluje [`Surface`] z `rf-render`, czyli ten sam rasteryzator co stronę.

use crate::{
    call_export, chunks,
    iface::{self, Attr, Method},
    world::{R, as_node, dom_err, part, world},
};
use rf_css::{
    Color, Style, Units,
    style::{Blend, Context as CssContext, LineCap, LineJoin},
    values::Cur,
};
use rf_dom::NodeId;
use rf_js::{Args, HostClass, Marker, RealmId, Value, Vm};
use rf_render::{Brush, IDENTITY, Matrix, Mix, Paint, Path, Pixels, Ramp, RampKind, Region, Shade, Spread, Stroke, Surface, path_data, trace};
use rf_text::{Fonts, Run};
use std::{
    any::Any,
    cell::OnceCell,
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

/// Największa powierzchnia w pikselach i najdłuższy bok, takie jak w Chrome.
const AREA: u64 = 16384 * 16384;
const SIDE: u32 = 65535;

type M = [f64; 6];
const ONE: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn mul(a: &M, b: &M) -> M {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn invert(m: &M) -> Option<M> {
    let det = m[0] * m[3] - m[1] * m[2];
    let [a, b, c, d, e, f] = *m;
    (det != 0.0 && det.is_finite()).then(|| [d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det])
}

fn map(m: &M, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn point(m: &M, x: f64, y: f64) -> (f32, f32) {
    let p = map(m, x, y);
    // Skończona, ale ogromna współrzędna nie może stać się nieskończonością.
    let fit = |v: f64| v.clamp(-1e15, 1e15) as f32;
    (fit(p.0), fit(p.1))
}

fn flat(m: &M) -> Matrix {
    m.map(|v| v as f32)
}

// --- Ścieżka ---

/// Ścieżka w pikselach powierzchni razem z miejscem, w którym jest pióro.
#[derive(Clone, Default)]
struct Trail {
    path: Path,
    start: (f32, f32),
    at: Option<(f32, f32)>,
}

impl Trail {
    fn from(path: Path) -> Trail {
        let pen = path.pen();
        Trail { start: pen.map_or((0.0, 0.0), |p| p.0), at: pen.map(|p| p.1), path }
    }

    fn move_to(&mut self, p: (f32, f32)) {
        self.path.move_to(p);
        (self.start, self.at) = (p, Some(p));
    }

    /// Miejsce pióra. Pusta ścieżka zaczyna się tam, gdzie prowadzi pierwszy odcinek.
    fn pen(&mut self, first: (f32, f32)) -> (f32, f32) {
        if self.at.is_none() {
            self.move_to(first);
        }
        self.at.unwrap()
    }

    fn line_to(&mut self, p: (f32, f32)) {
        self.pen(p);
        self.path.line_to(p);
        self.at = Some(p);
    }

    fn cubic_to(&mut self, a: (f32, f32), b: (f32, f32), p: (f32, f32)) {
        self.pen(a);
        self.path.cubic_to(a, b, p);
        self.at = Some(p);
    }

    fn quad_to(&mut self, c: (f32, f32), p: (f32, f32)) {
        let from = self.pen(c);
        let toward = |a: (f32, f32)| (a.0 + (c.0 - a.0) * 2.0 / 3.0, a.1 + (c.1 - a.1) * 2.0 / 3.0);
        self.cubic_to(toward(from), toward(p), p);
    }

    fn close(&mut self) {
        if self.at.is_some() {
            self.path.close();
            self.at = Some(self.start);
        }
    }

    /// Łuk elipsy: `m` prowadzi z okręgu jednostkowego na powierzchnię.
    fn arc(&mut self, m: &M, start: f64, turn: f64) {
        let start = start.rem_euclid(std::f64::consts::TAU);
        let first = point(m, start.cos(), start.sin());
        if self.at.is_none() { self.move_to(first) } else { self.line_to(first) }
        if turn != 0.0 {
            self.path.arc(&flat(m), start as f32, turn as f32);
            self.at = Some(point(m, (start + turn).cos(), (start + turn).sin()));
        }
    }

    fn rect(&mut self, m: &M, x: f64, y: f64, w: f64, h: f64) {
        self.move_to(point(m, x, y));
        self.line_to(point(m, x + w, y));
        self.line_to(point(m, x + w, y + h));
        self.line_to(point(m, x, y + h));
        self.close();
    }
}

// --- Style ---

#[derive(Clone)]
enum Fill {
    /// Kolor i jego zapis dla strony.
    Color(Color, Rc<str>),
    /// Gradient albo wzór jako obiekt strony.
    Object(Value),
}

struct Gradient {
    /// `None`, gdy gradient nie ma długości i niczego nie maluje.
    kind: Option<Shape>,
    stops: Vec<(f32, Color)>,
    ramp: OnceCell<Arc<Ramp>>,
}

#[derive(Clone, Copy)]
enum Shape {
    Linear([f32; 4]),
    Radial([f32; 6]),
    Conic([f32; 3]),
}

struct Pattern {
    pixels: Arc<Pixels>,
    size: (f32, f32),
    repeat: (bool, bool),
    matrix: M,
    clean: bool,
}

/// Ustawienia tekstu. `extra` to właściwości, które dokłada się do `font`.
#[derive(Clone)]
struct Type {
    base: Rc<Style>,
    style: Rc<Style>,
    text: Rc<str>,
    extra: [Rc<str>; 6],
    lang: Rc<str>,
    align: &'static str,
    baseline: &'static str,
    direction: &'static str,
}

/// Atrybuty kontekstu i odpowiadające im właściwości CSS, w kolejności pola `extra`.
const EXTRA: [&str; 6] = ["letter-spacing", "word-spacing", "font-kerning", "font-stretch", "font-variant-caps", "text-rendering"];

#[derive(Clone)]
struct State {
    m: M,
    fill: Fill,
    stroke: Fill,
    width: f64,
    cap: LineCap,
    join: LineJoin,
    miter: f64,
    dashes: Rc<[f64]>,
    offset: f64,
    alpha: f64,
    mix: usize,
    shade: (Color, Rc<str>),
    blur: f64,
    by: (f64, f64),
    smooth: bool,
    quality: &'static str,
    region: Region,
    font: Type,
}

impl State {
    fn new() -> State {
        let mut style = Style::default();
        let parent = Style::default();
        let _ = rf_css::style::apply(&mut style, "font", "10px sans-serif", &CssContext { units: Units::new(10.0), parent: &parent, step: None });
        let style = Rc::new(style);
        State {
            m: ONE,
            fill: Fill::Color(Color::BLACK, "#000000".into()),
            stroke: Fill::Color(Color::BLACK, "#000000".into()),
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            dashes: Rc::default(),
            offset: 0.0,
            alpha: 1.0,
            mix: 0,
            shade: (Color::TRANSPARENT, "rgba(0, 0, 0, 0)".into()),
            blur: 0.0,
            by: (0.0, 0.0),
            smooth: true,
            quality: "low",
            region: Region::default(),
            font: Type {
                base: style.clone(),
                style,
                text: "10px sans-serif".into(),
                extra: ["0px".into(), "0px".into(), "auto".into(), "normal".into(), "normal".into(), "auto".into()],
                lang: "inherit".into(),
                align: "start",
                baseline: "alphabetic",
                direction: "inherit",
            },
        }
    }
}

/// Nazwy `globalCompositeOperation` w kolejności numerów z pola `mix`.
const MIXES: &[(&str, Mix)] = &[
    ("source-over", Mix::Blend(Blend::Normal)), ("source-in", Mix::In), ("source-out", Mix::Out), ("source-atop", Mix::Atop), ("destination-over", Mix::DstOver), ("destination-in", Mix::DstIn),
    ("destination-out", Mix::DstOut), ("destination-atop", Mix::DstAtop), ("lighter", Mix::Blend(Blend::PlusLighter)), ("copy", Mix::Copy), ("xor", Mix::Xor), ("clear", Mix::Clear), ("multiply", Mix::Blend(Blend::Multiply)),
    ("screen", Mix::Blend(Blend::Screen)), ("overlay", Mix::Blend(Blend::Overlay)), ("darken", Mix::Blend(Blend::Darken)), ("lighten", Mix::Blend(Blend::Lighten)), ("color-dodge", Mix::Blend(Blend::ColorDodge)),
    ("color-burn", Mix::Blend(Blend::ColorBurn)), ("hard-light", Mix::Blend(Blend::HardLight)), ("soft-light", Mix::Blend(Blend::SoftLight)), ("difference", Mix::Blend(Blend::Difference)),
    ("exclusion", Mix::Blend(Blend::Exclusion)), ("hue", Mix::Blend(Blend::Hue)), ("saturation", Mix::Blend(Blend::Saturation)), ("color", Mix::Blend(Blend::Color)), ("luminosity", Mix::Blend(Blend::Luminosity)),
];

// --- Kontekst ---

pub(crate) struct Canvas {
    /// Element albo obiekt, do którego należy kontekst.
    owner: Value,
    node: Option<NodeId>,
    surface: Rc<Surface>,
    alpha: bool,
    /// `desynchronized` i `willReadFrequently`, które strona może tylko odczytać.
    hints: [bool; 2],
    /// Czy nie narysowano niczego z obcego serwera. Inaczej strona nie może odczytać pikseli.
    clean: bool,
    now: State,
    saved: Vec<State>,
    trail: Trail,
    colors: HashMap<Box<str>, (Color, Rc<str>)>,
    fonts: HashMap<Box<str>, (Rc<Style>, Rc<str>)>,
}

/// Obiekty kontekstu, które trzymają wartości strony.
pub(crate) struct Class;

impl HostClass for Class {
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        if let Some(c) = data.downcast_ref::<Canvas>() {
            m.value(c.owner);
            for f in c.saved.iter().chain([&c.now]).flat_map(|s| [&s.fill, &s.stroke]) {
                if let Fill::Object(v) = f {
                    m.value(*v);
                }
            }
        }
    }
}

fn object(vm: &mut Vm, iface: &str, data: Box<dyn Any>) -> Value {
    let proto = iface::proto(vm, iface);
    let class = world(vm).classes.canvas.clone();
    vm.new_host_object(class, proto, data).into()
}

fn surface(w: u32, h: u32, alpha: bool) -> Rc<Surface> {
    let fits = w <= SIDE && h <= SIDE && w as u64 * h as u64 <= AREA;
    Rc::new(if fits { Surface::new(w, h, !alpha) } else { Surface::new(0, 0, !alpha) })
}

fn illegal(vm: &mut Vm) -> rf_js::Throw {
    vm.type_error("Illegal invocation")
}

fn canvas<'a>(vm: &'a mut Vm, a: &Args) -> R<&'a mut Canvas> {
    if vm.host_data::<Canvas>(a.this).is_none() {
        return Err(illegal(vm));
    }
    Ok(vm.host_data_mut(a.this).unwrap())
}

/// Kontekst elementu albo obiektu, jeśli już powstał.
fn context_of(vm: &mut Vm, owner: Value) -> Option<Value> {
    let key = world(vm).keys.parts;
    let parts = vm.hidden(owner.as_obj()?, key).as_obj()?;
    let k = vm.key("context");
    let v = if vm.owns(parts, k) { vm.get(parts, k).ok()? } else { return None };
    vm.host_data::<Canvas>(v).is_some().then_some(v)
}

fn size_of(vm: &Vm, n: NodeId) -> (u32, u32) {
    world(vm).doc(|d| size(d, n))
}

/// Rozmiar z atrybutów `width` i `height` elementu `<canvas>`.
pub fn size(d: &rf_dom::Document, n: NodeId) -> (u32, u32) {
    let one = |name: &str, default: u32| {
        let digits: String = d.attr(n, name).unwrap_or_default().trim_start_matches([' ', '\t', '\n', '\r', '\x0C']).trim_start_matches('+').chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<i32>().map_or(default, |v| v as u32)
    };
    (one("width", 300), one("height", 150))
}

/// `$.context2d(właściciel, szerokość, wysokość, alfa)`. Element bierze rozmiar z atrybutów.
pub(crate) fn context(vm: &mut Vm, a: Args) -> R {
    let owner = a.at(vm, 0);
    let (w, h) = (a.at(vm, 1), a.at(vm, 2));
    let (w, h) = (vm.to_number(w)? as u32, vm.to_number(h)? as u32);
    let alpha = a.at(vm, 3);
    let alpha = vm.truthy(alpha);
    let made = part(vm, owner, "context", |vm| {
        let node = as_node(vm, owner);
        let (w, h) = node.map_or((w, h), |n| size_of(vm, n));
        let s = surface(w, h, alpha);
        if let Some(n) = node {
            world(vm).host.borrow_mut().set_surface(n, s.clone());
        }
        let c = Canvas { owner, node, surface: s, alpha, hints: [false; 2], clean: true, now: State::new(), saved: vec![], trail: Trail::default(), colors: HashMap::new(), fonts: HashMap::new() };
        Ok(object(vm, if node.is_some() { "CanvasRenderingContext2D" } else { "OffscreenCanvasRenderingContext2D" }, Box::new(c)))
    })?;
    // Płótno spoza dokumentu ma kontekst od początku, a o przezroczystości strona mówi dopiero potem.
    let hints = [4, 5].map(|i| vm.truthy(a.at(vm, i)));
    let c = vm.host_data_mut::<Canvas>(made).unwrap();
    c.hints = hints;
    if c.alpha != alpha {
        c.alpha = alpha;
        c.surface = surface(c.surface.w, c.surface.h, alpha);
        if let (Some(n), s) = (c.node, c.surface.clone()) {
            world(vm).host.borrow_mut().set_surface(n, s);
        }
    }
    Ok(made)
}

/// `$.contextShow(kontekst, element)` pokazuje płótno spoza dokumentu w elemencie `<canvas>`.
pub(crate) fn context_show(vm: &mut Vm, a: Args) -> R {
    let (ctx, el) = (a.at(vm, 0), a.at(vm, 1));
    if let Some(n) = as_node(vm, el) && let Some(c) = vm.host_data_mut::<Canvas>(ctx) {
        c.node = Some(n);
        let s = c.surface.clone();
        world(vm).host.borrow_mut().set_surface(n, s);
    }
    Ok(Value::UNDEFINED)
}

/// Ustawienie rozmiaru, także na taki sam, czyści płótno i przywraca stan początkowy.
fn resize(vm: &mut Vm, ctx: Value, w: u32, h: u32) {
    let Some(c) = vm.host_data_mut::<Canvas>(ctx) else { return };
    (c.now, c.trail, c.clean) = (State::new(), Trail::default(), true);
    c.saved.clear();
    if (c.surface.w, c.surface.h) == (w, h) {
        c.surface.reset();
        return drawn(vm, ctx);
    }
    c.surface = surface(w, h, c.alpha);
    let (n, s) = (c.node, c.surface.clone());
    if let Some(n) = n {
        world(vm).host.borrow_mut().set_surface(n, s);
    }
}

/// Zmienił się atrybut `width` albo `height` elementu `<canvas>`.
pub(crate) fn resized(vm: &mut Vm, n: NodeId) {
    let Some(o) = world(vm).wrapper(n) else { return };
    if let Some(ctx) = context_of(vm, o.into()) {
        let (w, h) = size_of(vm, n);
        resize(vm, ctx, w, h);
    }
}

/// `$.contextSize(kontekst, szerokość, wysokość)`.
pub(crate) fn context_size(vm: &mut Vm, a: Args) -> R {
    let (c, w, h) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
    let (w, h) = (vm.to_number(w)?, vm.to_number(h)?);
    resize(vm, c, w as u32, h as u32);
    Ok(Value::UNDEFINED)
}

/// `$.contextTake(kontekst źródła, kontekst celu)` przenosi zawartość, a źródło zostaje puste.
pub(crate) fn context_take(vm: &mut Vm, a: Args) -> R {
    let (from, to) = (a.at(vm, 0), a.at(vm, 1));
    let Some(f) = vm.host_data_mut::<Canvas>(from) else { return Ok(Value::UNDEFINED) };
    let (pixels, clean) = (f.surface.pixels(), f.clean);
    f.surface.reset();
    if let Some(t) = vm.host_data_mut::<Canvas>(to) {
        t.clean = clean;
        if let Some(p) = pixels {
            t.surface.replace(p);
        }
    }
    drawn(vm, from);
    drawn(vm, to);
    Ok(Value::UNDEFINED)
}

/// Zawartość płótna albo bitmapy w drodze do innej strony.
pub(crate) struct Moved {
    pixels: Option<Arc<Pixels>>,
    pub size: (u32, u32),
    clean: bool,
    /// Element, w którym widać płótno, i realm jego strony.
    node: Option<(RealmId, NodeId)>,
}

/// Czy obiekt to płótno spoza dokumentu albo bitmapa.
pub(crate) fn loose(vm: &mut Vm, v: Value) -> bool {
    as_node(vm, v).is_none() && context_of(vm, v).is_some()
}

pub(crate) fn lift(vm: &mut Vm, v: Value) -> Option<Moved> {
    let ctx = context_of(vm, v)?;
    let realm = world(vm).realm;
    let c = vm.host_data::<Canvas>(ctx)?;
    Some(Moved { pixels: c.surface.pixels(), size: (c.surface.w, c.surface.h), clean: c.clean, node: c.node.map(|n| (realm, n)) })
}

pub(crate) fn drop_in(vm: &mut Vm, v: Value, m: Moved) {
    let Some(ctx) = context_of(vm, v) else { return };
    let realm = world(vm).realm;
    let Some(c) = vm.host_data_mut::<Canvas>(ctx) else { return };
    let node = m.node.filter(|n| n.0 == realm).map(|n| n.1);
    (c.clean, c.node) = (m.clean, node);
    if let Some(p) = m.pixels {
        c.surface.replace(p);
    }
    let s = c.surface.clone();
    if let Some(n) = node {
        world(vm).host.borrow_mut().set_surface(n, s);
    }
}

/// Mówi stronie, że płótno wygląda inaczej.
fn drawn(vm: &mut Vm, ctx: Value) {
    if let Some(n) = vm.host_data::<Canvas>(ctx).and_then(|c| c.node) {
        world(vm).host.borrow_mut().surface_drawn(n);
    }
}

// --- Argumenty ---

/// Liczby z pierwszych `N` argumentów. `None`, gdy któraś nie jest skończona: takie wywołanie nic nie robi.
fn numbers<const N: usize>(vm: &mut Vm, a: &Args, what: &str) -> R<Option<[f64; N]>> {
    vm.need_args(a, N, what)?;
    let mut out = [0.0; N];
    for (i, o) in out.iter_mut().enumerate() {
        let v = a.at(vm, i);
        *o = vm.to_number(v)?;
    }
    Ok(out.iter().all(|v| v.is_finite()).then_some(out))
}

fn text(vm: &mut Vm, a: &Args, i: usize) -> R<String> {
    let v = a.at(vm, i);
    vm.to_text(v)
}

fn done() -> R {
    Ok(Value::UNDEFINED)
}

/// Ścieżka kontekstu albo `Path2D` i przekształcenie, które do niej prowadzi.
fn trail<'a>(vm: &'a mut Vm, a: &Args) -> R<(&'a mut Trail, M)> {
    if vm.host_data::<Canvas>(a.this).is_some() {
        let c = vm.host_data_mut::<Canvas>(a.this).unwrap();
        return Ok((&mut c.trail, c.now.m));
    }
    if vm.host_data::<Trail>(a.this).is_none() {
        return Err(illegal(vm));
    }
    Ok((vm.host_data_mut::<Trail>(a.this).unwrap(), ONE))
}

fn close_path(vm: &mut Vm, a: Args) -> R {
    trail(vm, &a)?.0.close();
    done()
}
fn move_to(vm: &mut Vm, a: Args) -> R {
    if let Some([x, y]) = numbers(vm, &a, "moveTo")? {
        let (t, m) = trail(vm, &a)?;
        t.move_to(point(&m, x, y));
    }
    done()
}
fn line_to(vm: &mut Vm, a: Args) -> R {
    if let Some([x, y]) = numbers(vm, &a, "lineTo")? {
        let (t, m) = trail(vm, &a)?;
        t.line_to(point(&m, x, y));
    }
    done()
}
fn quadratic(vm: &mut Vm, a: Args) -> R {
    if let Some([cx, cy, x, y]) = numbers(vm, &a, "quadraticCurveTo")? {
        let (t, m) = trail(vm, &a)?;
        t.quad_to(point(&m, cx, cy), point(&m, x, y));
    }
    done()
}
fn bezier(vm: &mut Vm, a: Args) -> R {
    if let Some([ax, ay, bx, by, x, y]) = numbers(vm, &a, "bezierCurveTo")? {
        let (t, m) = trail(vm, &a)?;
        t.cubic_to(point(&m, ax, ay), point(&m, bx, by), point(&m, x, y));
    }
    done()
}
fn rect(vm: &mut Vm, a: Args) -> R {
    if let Some([x, y, w, h]) = numbers(vm, &a, "rect")? {
        let (t, m) = trail(vm, &a)?;
        t.rect(&m, x, y, w, h);
    }
    done()
}

/// Obrót po łuku od `start` do `end`, najwyżej pełny. Cały obrót w drugą stronę też jest pełny, jak w przeglądarkach.
fn turn(start: f64, end: f64, back: bool) -> f64 {
    const FULL: f64 = std::f64::consts::TAU;
    let sweep = if back { start - end } else { end - start };
    let sweep = if sweep >= 0.0 { sweep.min(FULL) } else { FULL - (-sweep) % FULL };
    if back { -sweep } else { sweep }
}

fn negative(vm: &mut Vm, what: &str, name: &str, v: f64) -> rf_js::Throw {
    dom_err(vm, "IndexSizeError", &format!("Failed to execute '{what}' on 'CanvasRenderingContext2D': The {name} provided ({v}) is negative."))
}

fn arc(vm: &mut Vm, a: Args) -> R {
    let Some([x, y, r, start, end]) = numbers(vm, &a, "arc")? else { return done() };
    let back = a.at(vm, 5);
    let back = vm.truthy(back);
    if r < 0.0 {
        return Err(negative(vm, "arc", "radius", r));
    }
    let (t, m) = trail(vm, &a)?;
    t.arc(&mul(&m, &[r, 0.0, 0.0, r, x, y]), start, turn(start, end, back));
    done()
}

fn ellipse(vm: &mut Vm, a: Args) -> R {
    let Some([x, y, rx, ry, angle, start, end]) = numbers(vm, &a, "ellipse")? else { return done() };
    let back = a.at(vm, 7);
    let back = vm.truthy(back);
    for (name, r) in [("major-axis radius", rx), ("minor-axis radius", ry)] {
        if r < 0.0 {
            return Err(negative(vm, "ellipse", name, r));
        }
    }
    let (t, m) = trail(vm, &a)?;
    let (s, c) = angle.sin_cos();
    t.arc(&mul(&m, &[c * rx, s * rx, -s * ry, c * ry, x, y]), start, turn(start, end, back));
    done()
}

fn arc_to(vm: &mut Vm, a: Args) -> R {
    let Some([x1, y1, x2, y2, r]) = numbers(vm, &a, "arcTo")? else { return done() };
    if r < 0.0 {
        return Err(negative(vm, "arcTo", "radius", r));
    }
    let (t, m) = trail(vm, &a)?;
    let corner = point(&m, x1, y1);
    let at = t.pen(corner);
    let Some(back) = invert(&m) else { return done() };
    let from = map(&back, at.0 as f64, at.1 as f64);
    let (p, q) = ((from.0 - x1, from.1 - y1), (x2 - x1, y2 - y1));
    let (lp, lq) = (p.0.hypot(p.1), q.0.hypot(q.1));
    let cross = p.0 * q.1 - p.1 * q.0;
    // Trzy punkty na jednej prostej albo promień zero dają zwykły odcinek.
    if lp < 1e-6 || lq < 1e-6 || r == 0.0 || (cross / (lp * lq)).abs() < 1e-7 {
        t.line_to(corner);
        return done();
    }
    let (p, q) = ((p.0 / lp, p.1 / lp), (q.0 / lq, q.1 / lq));
    let half = ((p.0 * q.0 + p.1 * q.1).clamp(-1.0, 1.0)).acos() / 2.0;
    let far = r / half.tan();
    let middle = (p.0 + q.0, p.1 + q.1);
    let k = r / half.sin() / middle.0.hypot(middle.1);
    let c = (x1 + middle.0 * k, y1 + middle.1 * k);
    let angle = |v: (f64, f64)| (y1 + v.1 * far - c.1).atan2(x1 + v.0 * far - c.0);
    let (start, end) = (angle(p), angle(q));
    t.arc(&mul(&m, &[r, 0.0, 0.0, r, c.0, c.1]), start, turn(start, end, cross > 0.0));
    done()
}

/// Promień rogu: liczba albo punkt.
fn radius(vm: &mut Vm, v: Value) -> R<(f64, f64)> {
    let Some(o) = v.as_obj() else {
        let r = vm.to_number(v)?;
        return Ok((r, r));
    };
    let mut side = |name: &str| -> R<f64> {
        let k = vm.key(name);
        let v = vm.get(o, k)?;
        if v.is_undefined() { Ok(0.0) } else { vm.to_number(v) }
    };
    Ok((side("x")?, side("y")?))
}

fn round_rect(vm: &mut Vm, a: Args) -> R {
    let all = numbers::<4>(vm, &a, "roundRect")?;
    let given = a.at(vm, 4);
    let listed = given.as_obj().is_some_and(|o| {
        let k = vm.well_known("iterator");
        vm.get(o, k).is_ok_and(|v| !v.is_undefined())
    });
    let list = if given.is_undefined() {
        vec![(0.0, 0.0)]
    } else if listed {
        let items = vm.iterate(given)?;
        items.into_iter().map(|v| radius(vm, v)).collect::<R<Vec<_>>>()?
    } else {
        vec![radius(vm, given)?]
    };
    if list.is_empty() || list.len() > 4 {
        return Err(vm.range_error(&format!("Failed to execute 'roundRect' on 'CanvasRenderingContext2D': {} radii provided. Between one and four radii are necessary.", list.len())));
    }
    let Some([x, y, w, h]) = all else { return done() };
    if !list.iter().all(|r| r.0.is_finite() && r.1.is_finite()) {
        return done();
    }
    if list.iter().any(|r| r.0 < 0.0 || r.1 < 0.0) {
        return Err(vm.range_error("Failed to execute 'roundRect' on 'CanvasRenderingContext2D': Radius value is negative."));
    }
    let mut r = match list[..] {
        [a] => [a; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d, ..] => [a, b, c, d],
        [] => unreachable!(),
    };
    // Ujemny rozmiar odbija prostokąt razem z rogami.
    let (sx, sy) = (if w < 0.0 { -1.0 } else { 1.0 }, if h < 0.0 { -1.0 } else { 1.0 });
    let (w, h) = (w.abs(), h.abs());
    let k = [(w, r[0].0 + r[1].0), (w, r[3].0 + r[2].0), (h, r[0].1 + r[3].1), (h, r[1].1 + r[2].1)].iter().filter(|s| s.1 > s.0).map(|s| s.0 / s.1).fold(1.0, f64::min);
    r.iter_mut().for_each(|r| *r = (r.0 * k, r.1 * k));
    let (t, m) = trail(vm, &a)?;
    let m = mul(&m, &[sx, 0.0, 0.0, sy, x, y]);
    const Q: f64 = std::f64::consts::FRAC_PI_2;
    t.move_to(point(&m, r[0].0, 0.0));
    let corners = [(w - r[1].0, r[1].1, r[1]), (w - r[2].0, h - r[2].1, r[2]), (r[3].0, h - r[3].1, r[3]), (r[0].0, r[0].1, r[0])];
    for (i, (cx, cy, r)) in corners.into_iter().enumerate() {
        let sharp = r.0 == 0.0 || r.1 == 0.0;
        t.arc(&mul(&m, &[r.0, 0.0, 0.0, r.1, cx, cy]), Q * (i as f64 - 1.0), if sharp { 0.0 } else { Q });
    }
    t.close();
    t.move_to(point(&m, 0.0, 0.0));
    done()
}

const SHARED: &[Method] = &[
    ("closePath", 0, close_path), ("moveTo", 2, move_to), ("lineTo", 2, line_to), ("quadraticCurveTo", 4, quadratic), ("bezierCurveTo", 6, bezier), ("arcTo", 5, arc_to), ("rect", 4, rect),
    ("roundRect", 4, round_rect), ("arc", 5, arc), ("ellipse", 7, ellipse),
];

fn new_path(vm: &mut Vm, a: Args) -> R {
    if !a.is_new() {
        return Err(vm.type_error("Failed to construct 'Path2D': Please use the 'new' operator, this DOM object constructor cannot be called as a function."));
    }
    let v = a.at(vm, 0);
    let t = if v.is_undefined() {
        Trail::default()
    } else if let Some(t) = vm.host_data::<Trail>(v) {
        t.clone()
    } else {
        Trail::from(path_data(&vm.to_text(v)?))
    };
    let proto = iface::proto_for(vm, &a, "Path2D")?;
    let class = world(vm).classes.canvas.clone();
    Ok(vm.new_host_object(class, proto, Box::new(t)).into())
}

/// Macierz z obiektu podobnego do `DOMMatrix`.
fn matrix(vm: &mut Vm, v: Value) -> R<M> {
    if v.is_nullish() {
        return Ok(ONE);
    }
    if !v.is_object() {
        return Err(vm.type_error("The provided value is not of type 'DOMMatrixInit'."));
    }
    let mut out = ONE;
    for (i, names) in [["a", "m11"], ["b", "m12"], ["c", "m21"], ["d", "m22"], ["e", "m41"], ["f", "m42"]].into_iter().enumerate() {
        let mut found: Option<f64> = None;
        for name in names {
            let k = vm.key(name);
            let v = vm.get_v(v, k)?;
            if v.is_undefined() {
                continue;
            }
            let n = vm.to_number(v)?;
            if found.is_some_and(|f| f != n && !(f.is_nan() && n.is_nan())) {
                return Err(vm.type_error("Failed to read the matrix: properties have different values."));
            }
            found = Some(n);
        }
        out[i] = found.unwrap_or(out[i]);
    }
    Ok(out)
}

fn add_path(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 1, "addPath' on 'Path2D")?;
    let (from, m) = (a.at(vm, 0), a.at(vm, 1));
    let m = matrix(vm, m)?;
    let Some(from) = vm.host_data::<Trail>(from).cloned() else { return Err(vm.type_error("Failed to execute 'addPath' on 'Path2D': parameter 1 is not of type 'Path2D'.")) };
    if !m.iter().all(|v| v.is_finite()) {
        return done();
    }
    let (t, _) = trail(vm, &a)?;
    t.path.extend(&from.path, &flat(&m));
    let to = |p: (f32, f32)| point(&m, p.0 as f64, p.1 as f64);
    if let Some(at) = from.at {
        (t.start, t.at) = (to(from.start), Some(to(at)));
    }
    done()
}

// --- Stan ---

/// Tyle zapisanych stanów wystarcza każdej stronie, a pętla bez końca nie zajmie całej pamięci.
const DEPTH: usize = 100_000;

fn save(vm: &mut Vm, a: Args) -> R {
    let c = canvas(vm, &a)?;
    if c.saved.len() < DEPTH {
        c.saved.push(c.now.clone());
    }
    done()
}
fn restore(vm: &mut Vm, a: Args) -> R {
    let c = canvas(vm, &a)?;
    if let Some(s) = c.saved.pop() {
        c.now = s;
    }
    done()
}
fn reset(vm: &mut Vm, a: Args) -> R {
    let c = canvas(vm, &a)?;
    let (w, h) = (c.surface.w, c.surface.h);
    resize(vm, a.this, w, h);
    done()
}
fn owner(vm: &mut Vm, a: Args) -> R {
    Ok(canvas(vm, &a)?.owner)
}
fn is_lost(vm: &mut Vm, a: Args) -> R {
    canvas(vm, &a)?;
    Ok(Value::FALSE)
}
fn attributes(vm: &mut Vm, a: Args) -> R {
    let c = canvas(vm, &a)?;
    let (alpha, [quick, reads]) = (c.alpha, c.hints);
    let o = vm.object();
    let space = vm.string("srgb");
    let kind = vm.string("unorm8");
    for (name, v) in [("alpha", alpha.into()), ("colorSpace", space), ("colorType", kind), ("desynchronized", quick.into()), ("willReadFrequently", reads.into())] {
        vm.define_value(o, name, v, true);
    }
    Ok(o.into())
}

fn change(vm: &mut Vm, a: &Args, m: M) -> R {
    let c = canvas(vm, a)?;
    c.now.m = mul(&c.now.m, &m);
    done()
}
fn scale(vm: &mut Vm, a: Args) -> R {
    match numbers(vm, &a, "scale")? {
        Some([x, y]) => change(vm, &a, [x, 0.0, 0.0, y, 0.0, 0.0]),
        None => done(),
    }
}
fn rotate(vm: &mut Vm, a: Args) -> R {
    match numbers(vm, &a, "rotate")? {
        Some([r]) => {
            let (s, c) = r.sin_cos();
            change(vm, &a, [c, s, -s, c, 0.0, 0.0])
        }
        None => done(),
    }
}
fn translate(vm: &mut Vm, a: Args) -> R {
    match numbers(vm, &a, "translate")? {
        Some([x, y]) => change(vm, &a, [1.0, 0.0, 0.0, 1.0, x, y]),
        None => done(),
    }
}
fn transform(vm: &mut Vm, a: Args) -> R {
    match numbers(vm, &a, "transform")? {
        Some(m) => change(vm, &a, m),
        None => done(),
    }
}
fn set_transform(vm: &mut Vm, a: Args) -> R {
    let first = a.at(vm, 0);
    let m = if a.len() <= 1 && (first.is_nullish() || first.is_object()) { Some(matrix(vm, first)?).filter(|m| m.iter().all(|v| v.is_finite())) } else { numbers(vm, &a, "setTransform")? };
    if let Some(m) = m {
        canvas(vm, &a)?.now.m = m;
    }
    done()
}
fn reset_transform(vm: &mut Vm, a: Args) -> R {
    canvas(vm, &a)?.now.m = ONE;
    done()
}
fn get_transform(vm: &mut Vm, a: Args) -> R {
    let m = canvas(vm, &a)?.now.m;
    let list = vm.array(m.iter().map(|&v| Value::num(v)).collect());
    let c = chunks::export(vm, "DOMMatrix")?.as_obj().unwrap();
    vm.construct(c, &[list.into()], c).map(Value::from)
}

/// Atrybuty liczbowe: odczyt pola i zapis, który pomija złe wartości.
macro_rules! numeric {
    ($($get:ident $set:ident $($field:tt).+, $ok:expr;)*) => { $(
        fn $get(vm: &mut Vm, a: Args) -> R { Ok(Value::num(canvas(vm, &a)?.now.$($field).+)) }
        fn $set(vm: &mut Vm, a: Args) -> R {
            let v = a.at(vm, 0);
            let v = vm.to_number(v)?;
            let ok: fn(f64) -> bool = $ok;
            if v.is_finite() && ok(v) { canvas(vm, &a)?.now.$($field).+ = v; }
            done()
        }
    )* };
}
numeric! {
    line_width set_line_width width, |v| v > 0.0;
    miter set_miter miter, |v| v > 0.0;
    dash_offset set_dash_offset offset, |_| true;
    alpha set_alpha alpha, |v| (0.0..=1.0).contains(&v);
    shadow_blur set_shadow_blur blur, |v| v >= 0.0;
    shadow_x set_shadow_x by.0, |_| true;
    shadow_y set_shadow_y by.1, |_| true;
}

/// Atrybuty, które przyjmują jedną z nazw. Nieznana nic nie zmienia.
macro_rules! named {
    ($($get:ident $set:ident $($field:tt).+, [$($name:literal => $v:expr),+];)*) => { $(
        fn $get(vm: &mut Vm, a: Args) -> R {
            let now = canvas(vm, &a)?.now.$($field).+;
            let name = [$(($name, $v)),+].into_iter().find(|p| p.1 == now).map_or("", |p| p.0);
            Ok(vm.string(name))
        }
        fn $set(vm: &mut Vm, a: Args) -> R {
            let name = text(vm, &a, 0)?;
            if let Some(p) = [$(($name, $v)),+].into_iter().find(|p| p.0 == name) {
                canvas(vm, &a)?.now.$($field).+ = p.1;
            }
            done()
        }
    )* };
}
named! {
    cap set_cap cap, ["butt" => LineCap::Butt, "round" => LineCap::Round, "square" => LineCap::Square];
    join set_join join, ["miter" => LineJoin::Miter, "round" => LineJoin::Round, "bevel" => LineJoin::Bevel];
    quality set_quality quality, ["low" => "low", "medium" => "medium", "high" => "high"];
    align set_align font.align, ["start" => "start", "end" => "end", "left" => "left", "right" => "right", "center" => "center"];
    baseline set_baseline font.baseline, ["top" => "top", "hanging" => "hanging", "middle" => "middle", "alphabetic" => "alphabetic", "ideographic" => "ideographic", "bottom" => "bottom"];
    direction set_direction font.direction, ["ltr" => "ltr", "rtl" => "rtl", "inherit" => "inherit"];
}

fn smooth(vm: &mut Vm, a: Args) -> R {
    Ok(canvas(vm, &a)?.now.smooth.into())
}
fn set_smooth(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let v = vm.truthy(v);
    canvas(vm, &a)?.now.smooth = v;
    done()
}
fn mix(vm: &mut Vm, a: Args) -> R {
    let name = MIXES[canvas(vm, &a)?.now.mix].0;
    Ok(vm.string(name))
}
fn set_mix(vm: &mut Vm, a: Args) -> R {
    let name = text(vm, &a, 0)?;
    if let Some(i) = MIXES.iter().position(|m| m.0 == name) {
        canvas(vm, &a)?.now.mix = i;
    }
    done()
}

fn set_dash(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 1, "setLineDash' on 'CanvasRenderingContext2D")?;
    let list = a.at(vm, 0);
    let items = vm.iterate(list)?;
    let mut out = items.into_iter().map(|v| vm.to_number(v)).collect::<R<Vec<f64>>>()?;
    if out.iter().all(|v| v.is_finite() && *v >= 0.0) {
        if out.len() % 2 == 1 {
            out.extend_from_within(..);
        }
        canvas(vm, &a)?.now.dashes = out.into();
    }
    done()
}
fn get_dash(vm: &mut Vm, a: Args) -> R {
    let list = canvas(vm, &a)?.now.dashes.iter().map(|&v| Value::num(v)).collect();
    Ok(vm.array(list).into())
}

// --- Kolory, gradienty i wzory ---

/// Kolor z napisu CSS i jego zapis. Strony ustawiają w kółko te same, więc kontekst je pamięta.
fn color(vm: &mut Vm, ctx: Value, s: &str) -> Option<(Color, Rc<str>)> {
    if let Some(c) = vm.host_data::<Canvas>(ctx).and_then(|c| c.colors.get(s)) {
        return Some(c.clone());
    }
    let mut units = Units::new(16.0);
    let low = s.to_ascii_lowercase();
    let own = low.contains("currentcolor") || low.contains("light-dark");
    if own && let Some(n) = vm.host_data::<Canvas>(ctx).and_then(|c| c.node).filter(|&n| world(vm).doc(|d| d.is_connected(n))) {
        let style = world(vm).host.borrow_mut().style(n);
        (units.current, units.dark) = style.map_or((Color::BLACK, false), |s| (s.color, s.dark));
    }
    let mut c = Cur::new(s, units);
    let raw = rf_css::color::raw(&mut c).filter(|_| c.done())?;
    let found = (raw.color(), Rc::from(raw.canvas_text()));
    if let Some(k) = vm.host_data_mut::<Canvas>(ctx).filter(|_| !own) {
        if k.colors.len() > 256 {
            k.colors.clear();
        }
        k.colors.insert(s.into(), found.clone());
    }
    Some(found)
}

fn fill_value(vm: &mut Vm, f: Fill) -> R {
    Ok(match f {
        Fill::Color(_, s) => vm.string(&*s),
        Fill::Object(v) => v,
    })
}
/// Nowa wartość `fillStyle` albo `strokeStyle`. `None`, gdy napis nie jest kolorem.
fn new_fill(vm: &mut Vm, a: &Args) -> R<Option<Fill>> {
    let v = a.at(vm, 0);
    if let Some(p) = vm.host_data::<Pattern>(v) {
        if !p.clean {
            canvas(vm, a)?.clean = false;
        }
        return Ok(Some(Fill::Object(v)));
    }
    if vm.host_data::<Gradient>(v).is_some() {
        return Ok(Some(Fill::Object(v)));
    }
    let s = vm.to_text(v)?;
    Ok(color(vm, a.this, &s).map(|(c, s)| Fill::Color(c, s)))
}
fn fill_style(vm: &mut Vm, a: Args) -> R {
    let f = canvas(vm, &a)?.now.fill.clone();
    fill_value(vm, f)
}
fn set_fill_style(vm: &mut Vm, a: Args) -> R {
    if let Some(f) = new_fill(vm, &a)? {
        canvas(vm, &a)?.now.fill = f;
    }
    done()
}
fn stroke_style(vm: &mut Vm, a: Args) -> R {
    let f = canvas(vm, &a)?.now.stroke.clone();
    fill_value(vm, f)
}
fn set_stroke_style(vm: &mut Vm, a: Args) -> R {
    if let Some(f) = new_fill(vm, &a)? {
        canvas(vm, &a)?.now.stroke = f;
    }
    done()
}
fn shadow_color(vm: &mut Vm, a: Args) -> R {
    let s = canvas(vm, &a)?.now.shade.1.clone();
    Ok(vm.string(&*s))
}
fn set_shadow_color(vm: &mut Vm, a: Args) -> R {
    let s = text(vm, &a, 0)?;
    if let Some(c) = color(vm, a.this, &s) {
        canvas(vm, &a)?.now.shade = c;
    }
    done()
}

fn gradient(vm: &mut Vm, a: &Args, kind: Option<Shape>) -> R {
    canvas(vm, a)?;
    Ok(object(vm, "CanvasGradient", Box::new(Gradient { kind, stops: vec![], ramp: OnceCell::new() })))
}
fn finite<const N: usize>(vm: &mut Vm, a: &Args, what: &str) -> R<[f64; N]> {
    match numbers(vm, a, what)? {
        Some(v) => Ok(v),
        None => Err(vm.type_error(&format!("Failed to execute '{what}' on 'CanvasRenderingContext2D': The provided double value is non-finite."))),
    }
}
fn linear_gradient(vm: &mut Vm, a: Args) -> R {
    let v: [f64; 4] = finite(vm, &a, "createLinearGradient")?;
    gradient(vm, &a, ((v[0], v[1]) != (v[2], v[3])).then(|| Shape::Linear(v.map(|v| v as f32))))
}
fn radial_gradient(vm: &mut Vm, a: Args) -> R {
    let v: [f64; 6] = finite(vm, &a, "createRadialGradient")?;
    if v[2] < 0.0 || v[5] < 0.0 {
        return Err(dom_err(vm, "IndexSizeError", "Failed to execute 'createRadialGradient' on 'CanvasRenderingContext2D': The radius provided is less than 0."));
    }
    gradient(vm, &a, ((v[0], v[1], v[2]) != (v[3], v[4], v[5])).then(|| Shape::Radial(v.map(|v| v as f32))))
}
fn conic_gradient(vm: &mut Vm, a: Args) -> R {
    let v: [f64; 3] = finite(vm, &a, "createConicGradient")?;
    gradient(vm, &a, Some(Shape::Conic(v.map(|v| v as f32))))
}
fn add_stop(vm: &mut Vm, a: Args) -> R {
    if vm.host_data::<Gradient>(a.this).is_none() {
        return Err(illegal(vm));
    }
    vm.need_args(&a, 2, "addColorStop' on 'CanvasGradient")?;
    let at = a.at(vm, 0);
    let (at, s) = (vm.to_number(at)?, text(vm, &a, 1)?);
    if !at.is_finite() {
        return Err(vm.type_error("Failed to execute 'addColorStop' on 'CanvasGradient': The provided double value is non-finite."));
    }
    if !(0.0..=1.0).contains(&at) {
        return Err(dom_err(vm, "IndexSizeError", &format!("Failed to execute 'addColorStop' on 'CanvasGradient': The provided value ({at}) is outside the range (0.0, 1.0).")));
    }
    let Some((c, _)) = color(vm, Value::UNDEFINED, &s) else {
        return Err(dom_err(vm, "SyntaxError", &format!("Failed to execute 'addColorStop' on 'CanvasGradient': The value provided ('{s}') could not be parsed as a color.")));
    };
    let g = vm.host_data_mut::<Gradient>(a.this).unwrap();
    let i = g.stops.partition_point(|s| s.0 <= at as f32);
    g.stops.insert(i, (at as f32, c));
    g.ramp = OnceCell::new();
    done()
}

impl Gradient {
    fn ramp(&self) -> Option<Arc<Ramp>> {
        let kind = self.kind.filter(|_| !self.stops.is_empty())?;
        let make = || {
            let kind = match kind {
                Shape::Linear([x0, y0, x1, y1]) => {
                    let (dx, dy) = (x1 - x0, y1 - y0);
                    let len = dx * dx + dy * dy;
                    RampKind::Linear(dx / len, dy / len, -(x0 * dx + y0 * dy) / len)
                }
                Shape::Radial([x0, y0, r0, x1, y1, r1]) => RampKind::Cone { from: (x0, y0), r: r0, by: (x1 - x0, y1 - y0), grow: r1 - r0 },
                Shape::Conic([angle, x, y]) => RampKind::Conic(x, y, angle / std::f32::consts::TAU + 0.25, 0.0, 1.0),
            };
            Arc::new(Ramp::vector(kind, Spread::Pad, &self.stops))
        };
        Some(self.ramp.get_or_init(make).clone())
    }
}

fn create_pattern(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 2, "createPattern' on 'CanvasRenderingContext2D")?;
    canvas(vm, &a)?;
    let v = a.at(vm, 0);
    let how = a.at(vm, 1);
    let how = if how.is_null() { String::new() } else { vm.to_text(how)? };
    let repeat = match &*how {
        "" | "repeat" => (true, true),
        "repeat-x" => (true, false),
        "repeat-y" => (false, true),
        "no-repeat" => (false, false),
        _ => return Err(dom_err(vm, "SyntaxError", &format!("Failed to execute 'createPattern' on 'CanvasRenderingContext2D': The provided type ('{how}') is not one of 'repeat', 'no-repeat', 'repeat-x', or 'repeat-y'."))),
    };
    let Some(s) = source(vm, v, "createPattern", None)? else { return Ok(Value::NULL) };
    Ok(object(vm, "CanvasPattern", Box::new(Pattern { pixels: s.pixels, size: s.size, repeat, matrix: ONE, clean: s.clean })))
}
fn pattern_transform(vm: &mut Vm, a: Args) -> R {
    if vm.host_data::<Pattern>(a.this).is_none() {
        return Err(illegal(vm));
    }
    let m = a.at(vm, 0);
    let m = matrix(vm, m)?;
    if m.iter().all(|v| v.is_finite()) {
        vm.host_data_mut::<Pattern>(a.this).unwrap().matrix = m;
    }
    done()
}

// --- Malowanie ---

/// Czym maluje `f` w bieżącym układzie. `None`, gdy nic nie zostawi śladu.
fn paint_of(vm: &Vm, c: &Canvas, f: &Fill) -> Paint {
    let v = match f {
        Fill::Color(c, _) => return Paint::Color(*c),
        Fill::Object(v) => *v,
    };
    if let Some(g) = vm.host_data::<Gradient>(v) {
        return g.ramp().map_or(Paint::Color(Color::TRANSPARENT), |r| Paint::Ramp(r, flat(&c.now.m)));
    }
    let Some(p) = vm.host_data::<Pattern>(v) else { return Paint::Color(Color::TRANSPARENT) };
    let (w, h) = (p.pixels.w as f32, p.pixels.h as f32);
    let m = mul(&mul(&c.now.m, &p.matrix), &[(p.size.0 / w) as f64, 0.0, 0.0, (p.size.1 / h) as f64, 0.0, 0.0]);
    Paint::Image { pixels: p.pixels.clone(), area: rf_render::Rect::new(0.0, 0.0, w, h), repeat: Some(p.repeat), smooth: c.now.smooth, matrix: flat(&m) }
}

impl Canvas {
    fn brush(&self) -> Brush<'_> {
        let s = &self.now;
        let shade = (s.shade.0.a > 0).then(|| Shade { color: s.shade.0, sigma: (s.blur / 2.0) as f32, by: (s.by.0 as f32, s.by.1 as f32) });
        Brush { region: &s.region, mix: MIXES[s.mix].1, alpha: s.alpha as f32, shade }
    }

    fn pen(&self) -> Stroke {
        let s = &self.now;
        let sum: f64 = s.dashes.iter().sum();
        let dashes = if sum > 0.0 && sum.is_finite() { s.dashes.iter().map(|&d| d as f32).collect() } else { vec![] };
        Stroke { width: s.width as f32, cap: s.cap, join: s.join, miter: s.miter as f32, dashes, offset: s.offset as f32, dots: false }
    }
}

/// Maluje ścieżkę podaną w pikselach powierzchni (`own` równe `ONE`) albo w układzie `own`.
fn draw(vm: &mut Vm, ctx: Value, path: &Path, own: &M, even_odd: bool, stroke: bool) {
    let Some(c) = vm.host_data::<Canvas>(ctx) else { return };
    let paint = paint_of(vm, c, if stroke { &c.now.stroke } else { &c.now.fill });
    if !stroke {
        c.surface.paint(path, &flat(own), even_odd, None, &paint, &c.brush());
    } else {
        // Grubość linii liczy się w bieżącym układzie, więc ścieżka wraca do niego na czas obrysu.
        let Some(back) = invert(&c.now.m) else { return };
        let mut local = Path::default();
        local.extend(path, &flat(&mul(&back, own)));
        c.surface.paint(&local, &flat(&c.now.m), false, Some(&c.pen()), &paint, &c.brush());
    }
    drawn(vm, ctx);
}

/// Ścieżka z argumentu albo bieżąca, jej układ i numer następnego argumentu.
fn chosen(vm: &mut Vm, a: &Args) -> R<(Path, M, usize)> {
    let first = a.at(vm, 0);
    let c = canvas(vm, a)?;
    let own = (c.trail.path.clone(), ONE);
    let m = c.now.m;
    let (path, m, next) = match vm.host_data::<Trail>(first) {
        Some(t) => (t.path.clone(), m, 1),
        None if first.is_object() => return Err(vm.type_error("parameter 1 is not of type 'Path2D'.")),
        None => (own.0, own.1, 0),
    };
    Ok((path, m, next))
}
fn rule(vm: &mut Vm, a: &Args, i: usize) -> R<bool> {
    let v = a.at(vm, i);
    if v.is_undefined() {
        return Ok(false);
    }
    match &*vm.to_text(v)? {
        "nonzero" => Ok(false),
        "evenodd" => Ok(true),
        s => Err(vm.type_error(&format!("The provided value '{s}' is not a valid enum value of type CanvasFillRule."))),
    }
}

fn begin_path(vm: &mut Vm, a: Args) -> R {
    canvas(vm, &a)?.trail = Trail::default();
    done()
}
fn fill(vm: &mut Vm, a: Args) -> R {
    let (path, m, next) = chosen(vm, &a)?;
    let even_odd = rule(vm, &a, next)?;
    draw(vm, a.this, &path, &m, even_odd, false);
    done()
}
fn stroke(vm: &mut Vm, a: Args) -> R {
    let first = a.at(vm, 0);
    if a.len() > 0 && vm.host_data::<Trail>(first).is_none() {
        return Err(vm.type_error("Failed to execute 'stroke' on 'CanvasRenderingContext2D': parameter 1 is not of type 'Path2D'."));
    }
    let (path, m, _) = chosen(vm, &a)?;
    draw(vm, a.this, &path, &m, false, true);
    done()
}
/// Obwódka fokusu wokół ścieżki, gdy fokus ma podany element z wnętrza płótna.
fn focus_ring(vm: &mut Vm, a: Args) -> R {
    let (first, m) = (a.at(vm, 0), canvas(vm, &a)?.now.m);
    let given = vm.host_data::<Trail>(first).map(|t| t.path.clone());
    let el = if given.is_some() { a.at(vm, 1) } else { first };
    let Some(n) = as_node(vm, el) else { return Err(vm.type_error("Failed to execute 'drawFocusIfNeeded' on 'CanvasRenderingContext2D': parameter 1 is not of type 'Element'.")) };
    let w = world(vm);
    let c = canvas(vm, &a)?;
    if w.host.borrow().focus() != Some(n) || !c.node.is_some_and(|c| w.doc(|d| d.ancestors(n).any(|p| p == c))) {
        return done();
    }
    let (path, own) = given.map_or((c.trail.path.clone(), ONE), |p| (p, m));
    let pen = Stroke { width: 3.0, cap: LineCap::Butt, join: LineJoin::Round, miter: 10.0, dashes: vec![], offset: 0.0, dots: false };
    let brush = Brush { region: &c.now.region, mix: Mix::Blend(Blend::Normal), alpha: 1.0, shade: None };
    c.surface.paint(&path, &flat(&own), false, Some(&pen), &Paint::Color(rf_layout::ACCENT), &brush);
    drawn(vm, a.this);
    done()
}
fn clip(vm: &mut Vm, a: Args) -> R {
    let (path, m, next) = chosen(vm, &a)?;
    let even_odd = rule(vm, &a, next)?;
    let c = canvas(vm, &a)?;
    c.now.region.and(&path, &flat(&m), even_odd, (c.surface.w, c.surface.h));
    done()
}
/// Prostokąt, także o ujemnych bokach.
fn boxed(x: f64, y: f64, w: f64, h: f64) -> Path {
    Path::rect(x.min(x + w) as f32, y.min(y + h) as f32, w.abs() as f32, h.abs() as f32, 0.0, 0.0)
}
fn fill_rect(vm: &mut Vm, a: Args) -> R {
    if let Some([x, y, w, h]) = numbers(vm, &a, "fillRect")? {
        let m = canvas(vm, &a)?.now.m;
        if w != 0.0 && h != 0.0 {
            draw(vm, a.this, &boxed(x, y, w, h), &m, false, false);
        }
    }
    done()
}
fn stroke_rect(vm: &mut Vm, a: Args) -> R {
    if let Some([x, y, w, h]) = numbers(vm, &a, "strokeRect")? {
        let m = canvas(vm, &a)?.now.m;
        let mut t = Trail::default();
        match (w == 0.0, h == 0.0) {
            (true, true) => return done(),
            (false, false) => t.rect(&ONE, x, y, w, h),
            _ => {
                t.move_to(point(&ONE, x, y));
                t.line_to(point(&ONE, x + w, y + h));
                t.close();
            }
        }
        draw(vm, a.this, &t.path, &m, false, true);
    }
    done()
}
fn clear_rect(vm: &mut Vm, a: Args) -> R {
    if let Some([x, y, w, h]) = numbers(vm, &a, "clearRect")? {
        let c = canvas(vm, &a)?;
        if w != 0.0 && h != 0.0 {
            c.surface.clear(&boxed(x, y, w, h), &flat(&c.now.m), &c.now.region);
            drawn(vm, a.this);
        }
    }
    done()
}

fn in_path(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 2, "isPointInPath' on 'CanvasRenderingContext2D")?;
    let (path, m, i) = chosen(vm, &a)?;
    let (x, y) = (a.at(vm, i), a.at(vm, i + 1));
    let (x, y) = (vm.to_number(x)?, vm.to_number(y)?);
    let even_odd = rule(vm, &a, i + 2)?;
    Ok((x.is_finite() && y.is_finite() && path.holds(&flat(&m), (x as f32, y as f32), even_odd)).into())
}
fn in_stroke(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 2, "isPointInStroke' on 'CanvasRenderingContext2D")?;
    let (path, m, i) = chosen(vm, &a)?;
    let (x, y) = (a.at(vm, i), a.at(vm, i + 1));
    let (x, y) = (vm.to_number(x)?, vm.to_number(y)?);
    let c = canvas(vm, &a)?;
    let Some(back) = invert(&c.now.m).filter(|_| x.is_finite() && y.is_finite()) else { return Ok(Value::FALSE) };
    let mut local = Path::default();
    local.extend(&path, &flat(&mul(&back, &m)));
    Ok(local.stroke_holds(&c.pen(), &flat(&c.now.m), (x as f32, y as f32)).into())
}

// --- Obrazy ---

struct Source {
    pixels: Arc<Pixels>,
    /// Rozmiar w jednostkach, w których strona podaje wycinek.
    size: (f32, f32),
    clean: bool,
}

/// Piksele obrazu, płótna albo bitmapy. `None`, gdy obraz jeszcze nie przyszedł. `on` to rozmiar na powierzchni,
/// więc duże zdjęcie rysowane w miniaturze nie musi powstać w całości.
fn source(vm: &mut Vm, v: Value, what: &str, on: Option<(f32, f32)>) -> R<Option<Source>> {
    if let Some(ctx) = context_of(vm, v) {
        let c = vm.host_data::<Canvas>(ctx).unwrap();
        let (s, clean) = (c.surface.clone(), c.clean);
        if s.w == 0 || s.h == 0 {
            return Err(dom_err(vm, "InvalidStateError", &format!("Failed to execute '{what}' on 'CanvasRenderingContext2D': The image argument is a canvas element with a width or height of 0.")));
        }
        let pixels = s.pixels().unwrap_or_else(|| Arc::new(Pixels { w: 1, h: 1, data: vec![0] }));
        return Ok(Some(Source { pixels, size: (s.w as f32, s.h as f32), clean }));
    }
    let tag = as_node(vm, v).and_then(|n| world(vm).doc(|d| d.tag(n).map(|t| (n, t.to_owned()))));
    match tag.as_ref().map(|(n, t)| (*n, &**t)) {
        Some((n, "canvas")) => {
            let (w, h) = size_of(vm, n);
            if w == 0 || h == 0 {
                return Err(dom_err(vm, "InvalidStateError", &format!("Failed to execute '{what}' on 'CanvasRenderingContext2D': The image argument is a canvas element with a width or height of 0.")));
            }
            Ok(Some(Source { pixels: Arc::new(Pixels { w: 1, h: 1, data: vec![0] }), size: (w as f32, h as f32), clean: true }))
        }
        Some((n, "video")) => Ok(world(vm).host.borrow_mut().film_picture(n, on).map(|(pixels, size, clean)| Source { pixels, size, clean })),
        Some((n, "img" | "image")) => {
            let w = world(vm);
            let found = w.host.borrow_mut().picture(n);
            let Some((picture, clean)) = found else {
                let broken = w.host.borrow().image(n).is_some_and(|s| s == (0.0, 0.0));
                return if broken { Err(dom_err(vm, "InvalidStateError", &format!("Failed to execute '{what}' on 'CanvasRenderingContext2D': The HTMLImageElement provided is in the 'broken' state."))) } else { Ok(None) };
            };
            let natural = picture.natural();
            let size = natural.within((300.0, 150.0));
            if size.0 <= 0.0 || size.1 <= 0.0 {
                return Ok(None);
            }
            let pixels = match &picture {
                rf_render::Picture::Photo(p) => p.get(on.map_or(0, |(w, h)| p.level(w, h))),
                rf_render::Picture::Scene(s) => {
                    // Rysunek powstaje od razu w rozmiarze, w jakim go widać.
                    let (w, h) = on.unwrap_or(size);
                    trace(s, (w.ceil().clamp(1.0, 4096.0) as u32, h.ceil().clamp(1.0, 4096.0) as u32), size)
                }
                _ => return Ok(None),
            };
            Ok(Some(Source { pixels, size, clean }))
        }
        _ => Err(vm.type_error(&format!("Failed to execute '{what}' on 'CanvasRenderingContext2D': The provided value is not of type '(CSSImageValue or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or OffscreenCanvas or SVGImageElement or VideoFrame)'."))),
    }
}

fn draw_image(vm: &mut Vm, a: Args) -> R {
    let n = a.len();
    vm.need_args(&a, 3, "drawImage' on 'CanvasRenderingContext2D")?;
    let v = a.at(vm, 0);
    let mut nums = [0.0; 8];
    let used = if n >= 9 { 8 } else if n >= 5 { 4 } else { 2 };
    if !matches!(n, 3 | 5) && n < 9 {
        return Err(vm.type_error(&format!("Failed to execute 'drawImage' on 'CanvasRenderingContext2D': Valid arities are: [3, 5, 9], but {n} arguments provided.")));
    }
    for (i, o) in nums.iter_mut().enumerate().take(used) {
        let v = a.at(vm, i + 1);
        *o = vm.to_number(v)?;
    }
    let m = canvas(vm, &a)?.now.m;
    let zoom = |w: f64, h: f64| ((w * m[0].hypot(m[1])).abs() as f32, (h * m[2].hypot(m[3])).abs() as f32);
    // Wycinek dużego obrazu potrzebuje pełnej dokładności, a cały tylko tylu pikseli, ile zajmie.
    let on = match used {
        4 => Some(zoom(nums[2], nums[3])),
        _ => None,
    };
    let Some(s) = source(vm, v, "drawImage", on)? else { return done() };
    if !nums.iter().all(|v| v.is_finite()) {
        return done();
    }
    let (iw, ih) = (s.size.0 as f64, s.size.1 as f64);
    let (src, dst) = match used {
        2 => ([0.0, 0.0, iw, ih], [nums[0], nums[1], iw, ih]),
        4 => ([0.0, 0.0, iw, ih], [nums[0], nums[1], nums[2], nums[3]]),
        _ => ([nums[0], nums[1], nums[2], nums[3]], [nums[4], nums[5], nums[6], nums[7]]),
    };
    // Ujemny rozmiar oznacza ten sam prostokąt liczony od drugiego rogu.
    let whole = |r: [f64; 4]| [r[0].min(r[0] + r[2]), r[1].min(r[1] + r[3]), r[2].abs(), r[3].abs()];
    let (src, dst) = (whole(src), whole(dst));
    if src[2] == 0.0 || src[3] == 0.0 {
        return done();
    }
    let k = (dst[2] / src[2], dst[3] / src[3]);
    // Wycinek poza obrazem nic nie wnosi, więc cel maleje razem z nim.
    let (x0, y0) = (src[0].max(0.0), src[1].max(0.0));
    let (x1, y1) = ((src[0] + src[2]).min(iw), (src[1] + src[3]).min(ih));
    if x0 >= x1 || y0 >= y1 || dst[2] == 0.0 || dst[3] == 0.0 {
        return done();
    }
    let place = [dst[0] + (x0 - src[0]) * k.0, dst[1] + (y0 - src[1]) * k.1, (x1 - x0) * k.0, (y1 - y0) * k.1];
    let dense = (s.pixels.w as f64 / iw, s.pixels.h as f64 / ih);
    let c = canvas(vm, &a)?;
    c.clean &= s.clean;
    let own = mul(&m, &[k.0 / dense.0, 0.0, 0.0, k.1 / dense.1, dst[0] - src[0] * k.0, dst[1] - src[1] * k.1]);
    let area = rf_render::Rect::new((x0 * dense.0) as f32, (y0 * dense.1) as f32, ((x1 - x0) * dense.0) as f32, ((y1 - y0) * dense.1) as f32);
    let paint = Paint::Image { pixels: s.pixels, area, repeat: None, smooth: c.now.smooth, matrix: flat(&own) };
    let path = Path::rect(place[0] as f32, place[1] as f32, place[2] as f32, place[3] as f32, 0.0, 0.0);
    c.surface.paint(&path, &flat(&m), false, None, &paint, &c.brush());
    drawn(vm, a.this);
    done()
}

/// `$.openImage(kontekst, bajty)` zastępuje zawartość kontekstu obrazem z pliku i podaje jego rozmiar.
pub(crate) fn open(vm: &mut Vm, a: Args) -> R {
    let (ctx, bytes) = (a.at(vm, 0), a.at(vm, 1));
    let bytes = bytes.as_obj().and_then(|b| vm.bytes(b)).unwrap_or_default().to_vec();
    let found = world(vm).host.borrow().open(bytes);
    let Some(rf_render::Picture::Photo(p)) = found.filter(|p| matches!(p, rf_render::Picture::Photo(p) if p.w as u64 * p.h as u64 <= AREA)) else { return Ok(Value::NULL) };
    resize(vm, ctx, p.w, p.h);
    let pixels = p.get(0);
    if let Some(c) = vm.host_data::<Canvas>(ctx).filter(|c| (c.surface.w, c.surface.h) == (pixels.w, pixels.h)) {
        c.surface.replace(pixels);
    }
    Ok(vm.array(vec![Value::num(p.w as f64), Value::num(p.h as f64)]).into())
}

// --- Piksele ---

fn pixel_numbers<const N: usize>(vm: &mut Vm, a: &Args, from: usize, what: &str) -> R<[i64; N]> {
    let mut out = [0; N];
    for (i, o) in out.iter_mut().enumerate() {
        let v = a.at(vm, from + i);
        let v = vm.to_number(v)?;
        if !v.is_finite() || v.abs() > i32::MAX as f64 {
            return Err(vm.type_error(&format!("Failed to execute '{what}' on 'CanvasRenderingContext2D': Value is outside the 'long' value range.")));
        }
        *o = v as i64;
    }
    Ok(out)
}

fn image_data(vm: &mut Vm, data: Vec<u8>, w: i64, h: i64) -> R {
    let data = vm.array_buffer(data);
    call_export(vm, "imageData", &[data.into(), Value::num(w as f64), Value::num(h as f64)])
}

fn create_image_data(vm: &mut Vm, a: Args) -> R {
    canvas(vm, &a)?;
    vm.need_args(&a, 1, "createImageData' on 'CanvasRenderingContext2D")?;
    let first = a.at(vm, 0);
    let (w, h) = if let Some(o) = first.as_obj().filter(|_| a.len() == 1) {
        let mut side = |name: &str| -> R<i64> {
            let k = vm.key(name);
            let v = vm.get(o, k)?;
            Ok(vm.to_number(v)? as i64)
        };
        (side("width")?, side("height")?)
    } else {
        vm.need_args(&a, 2, "createImageData' on 'CanvasRenderingContext2D")?;
        let [w, h] = pixel_numbers(vm, &a, 0, "createImageData")?;
        (w.abs(), h.abs())
    };
    if w == 0 || h == 0 {
        return Err(if first.is_object() { vm.type_error("Failed to execute 'createImageData' on 'CanvasRenderingContext2D': parameter 1 is not of type 'ImageData'.") } else { dom_err(vm, "IndexSizeError", "Failed to execute 'createImageData' on 'CanvasRenderingContext2D': The source width or height is 0.") });
    }
    check_size(vm, w, h)?;
    image_data(vm, vec![0; (w * h * 4) as usize], w, h)
}

fn check_size(vm: &mut Vm, w: i64, h: i64) -> R<()> {
    if w * h > AREA as i64 { Err(vm.range_error("Out of memory at ImageData creation.")) } else { Ok(()) }
}

fn get_image_data(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 4, "getImageData' on 'CanvasRenderingContext2D")?;
    let [x, y, w, h] = pixel_numbers(vm, &a, 0, "getImageData")?;
    if w == 0 || h == 0 {
        return Err(dom_err(vm, "IndexSizeError", "Failed to execute 'getImageData' on 'CanvasRenderingContext2D': The source width or height is 0."));
    }
    let c = canvas(vm, &a)?;
    if !c.clean {
        return Err(dom_err(vm, "SecurityError", "Failed to execute 'getImageData' on 'CanvasRenderingContext2D': The canvas has been tainted by cross-origin data."));
    }
    let s = c.surface.clone();
    let (x, y, w, h) = (x.min(x + w), y.min(y + h), w.abs(), h.abs());
    check_size(vm, w, h)?;
    image_data(vm, s.read(x as i32, y as i32, w as u32, h as u32), w, h)
}

fn put_image_data(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 3, "putImageData' on 'CanvasRenderingContext2D")?;
    let v = a.at(vm, 0);
    let [x, y] = pixel_numbers(vm, &a, 1, "putImageData")?;
    let Some(o) = v.as_obj().filter(|&o| iface_name(vm, o)) else { return Err(vm.type_error("Failed to execute 'putImageData' on 'CanvasRenderingContext2D': parameter 1 is not of type 'ImageData'.")) };
    let mut get = |name: &str| {
        let k = vm.key(name);
        vm.get(o, k)
    };
    let (data, w, h) = (get("data")?, get("width")?, get("height")?);
    let (w, h) = (vm.to_number(w)? as i64, vm.to_number(h)? as i64);
    let mut part = [0, 0, w, h];
    if a.len() > 3 {
        let [mut dx, mut dy, mut dw, mut dh] = pixel_numbers(vm, &a, 3, "putImageData")?;
        if dw < 0 {
            (dx, dw) = (dx + dw, -dw);
        }
        if dh < 0 {
            (dy, dh) = (dy + dh, -dh);
        }
        part = [dx.max(0), dy.max(0), (dx + dw).min(w), (dy + dh).min(h)];
    }
    let Some(bytes) = data.as_obj().and_then(|d| vm.bytes(d)).filter(|b| b.len() as i64 >= w * h * 4) else {
        return Err(dom_err(vm, "InvalidStateError", "Failed to execute 'putImageData' on 'CanvasRenderingContext2D': The source data has been detached."));
    };
    let Some(c) = vm.host_data::<Canvas>(a.this) else { return Err(illegal(vm)) };
    if c.surface.w > 0 && c.surface.h > 0 {
        c.surface.write(bytes, w as u32, (x as i32, y as i32), part.map(|v| v as i32));
    }
    drawn(vm, a.this);
    done()
}

/// Czy obiekt jest `ImageData`.
fn iface_name(vm: &mut Vm, o: rf_js::ObjId) -> bool {
    let k = vm.well_known("toStringTag");
    vm.get(o, k).ok().and_then(|v| vm.to_text(v).ok()).is_some_and(|s| s == "ImageData")
}

/// `$.canvasBytes(element albo kontekst, typ, jakość)` koduje obraz. `null`, gdy nie ma czego kodować.
pub(crate) fn encode(vm: &mut Vm, a: Args) -> R {
    let owner = a.at(vm, 0);
    let kind = text(vm, &a, 1)?;
    let quality = a.at(vm, 2);
    let quality = if quality.is_number() { Some(vm.to_number(quality)? as f32).filter(|q| (0.0..=1.0).contains(q)) } else { None };
    let (w, h, data) = match context_of(vm, owner) {
        Some(ctx) => {
            let c = vm.host_data::<Canvas>(ctx).unwrap();
            if !c.clean {
                return Err(dom_err(vm, "SecurityError", "Tainted canvases may not be exported."));
            }
            (c.surface.w, c.surface.h, c.surface.read(0, 0, c.surface.w, c.surface.h))
        }
        None => {
            let (w, h) = as_node(vm, owner).map_or((0, 0), |n| size_of(vm, n));
            let (w, h) = if w as u64 * h as u64 > AREA { (0, 0) } else { (w, h) };
            (w, h, vec![0; w as usize * h as usize * 4])
        }
    };
    if w == 0 || h == 0 {
        return Ok(Value::NULL);
    }
    let made = world(vm).host.borrow().encode(&kind, quality, (w, h), data);
    let Some((kind, bytes)) = made else { return Ok(Value::NULL) };
    let (bytes, kind) = (vm.uint8_array(bytes), vm.string(kind));
    Ok(vm.array(vec![bytes.into(), kind]).into())
}

// --- Tekst ---

impl Type {
    /// Styl z `font` i dodatkowych atrybutów razem.
    fn rebuild(&mut self) {
        let mut s = (*self.base).clone();
        let units = Units::new(s.font_size);
        let parent = Style::default();
        // Wartości początkowe zostawiają to, co ustawił sam skrót `font`.
        for (name, v) in EXTRA.iter().zip(&self.extra).filter(|e| !matches!(&**e.1, "0px" | "auto" | "normal")) {
            let _ = rf_css::style::apply(&mut s, name, &v.to_ascii_lowercase(), &CssContext { units, parent: &parent, step: None });
        }
        s.collect_features(&[], &[]);
        if &*self.lang != "inherit" {
            s.locale = Some(self.lang.clone());
        }
        self.style = Rc::new(s);
    }
}

fn font(vm: &mut Vm, a: Args) -> R {
    let s = canvas(vm, &a)?.now.font.text.to_string();
    Ok(vm.string(s))
}
fn set_font(vm: &mut Vm, a: Args) -> R {
    let s = text(vm, &a, 0)?;
    let c = canvas(vm, &a)?;
    let known = c.fonts.get(&*s).cloned();
    let (node, fresh) = (c.node, known.is_none());
    let found = match known {
        Some(f) => f,
        None => {
            let Some((style, name, fixed)) = parse_font(vm, node, &s) else { return done() };
            let f = (Rc::new(style), Rc::from(name));
            let c = canvas(vm, &a)?;
            if fixed {
                if c.fonts.len() > 64 {
                    c.fonts.clear();
                }
                c.fonts.insert(s.into(), f.clone());
            }
            f
        }
    };
    let t = &mut canvas(vm, &a)?.now.font;
    if !Rc::ptr_eq(&t.base, &found.0) {
        (t.base, t.text) = found;
        t.rebuild();
        if fresh {
            // Font ze strony zaczyna się pobierać od razu, a nie dopiero przy rysowaniu.
            let style = t.style.clone();
            let w = world(vm);
            let mut host = w.host.borrow_mut();
            if let Some(f) = host.fonts() {
                f.metrics(&rf_layout::spec(&style));
                host.want_fonts();
            }
        }
    }
    done()
}

/// Krój z zapisu skrótu `font`, jego zapis wzorcowy i to, czy nie zależy od elementu.
fn parse_font(vm: &mut Vm, node: Option<NodeId>, s: &str) -> Option<(Style, String, bool)> {
    let low = s.trim().to_ascii_lowercase();
    if low.is_empty() || ["inherit", "initial", "unset", "revert", "revert-layer"].contains(&&*low) || ["var(", "if(", "{", ";"].iter().any(|b| low.contains(b)) {
        return None;
    }
    let relative = ["em", "ex", "ch", "ic", "cap", "lh", "%", "larger", "smaller", "vw", "vh", "vmin", "vmax", "bolder", "lighter"].iter().any(|u| low.contains(u));
    let mut parent = Style { font_size: 10.0, ..Style::default() };
    let mut units = Units::new(10.0);
    if relative {
        let w = world(vm);
        let (on, root) = w.doc(|d| (node.filter(|&n| d.is_connected(n)), d.children(NodeId::ROOT).find(|&n| d.element_name(n).is_some())));
        let mut host = w.host.borrow_mut();
        if let Some(own) = on.and_then(|n| host.style(n)) {
            parent = (*own).clone();
        }
        units = Units::new(parent.font_size);
        units.viewport = host.viewport();
        units.rem = root.and_then(|n| host.style(n)).map_or(16.0, |s| s.font_size);
        units.font = host.fonts().map(|f| rf_layout::font_units(&f, &parent));
    }
    let mut style = Style { font_size: parent.font_size, ..Style::default() };
    rf_css::style::apply(&mut style, "font", s, &CssContext { units, parent: &parent, step: None })?;
    let mut name = String::new();
    if style.italic {
        name += "italic ";
    }
    if low.contains("small-caps") {
        name += "small-caps ";
    }
    match style.font_weight {
        400 => {}
        700 => name += "bold ",
        w => name += &format!("{w} "),
    }
    if let Some(word) = low.split_ascii_whitespace().find(|w| w.ends_with("condensed") || w.ends_with("expanded")) {
        name += &format!("{word} ");
    }
    name += &rf_css::px(style.font_size);
    let families = style.css("font-family").unwrap_or_else(|| "sans-serif".into());
    Some((style, format!("{name} {families}"), !relative))
}

macro_rules! extras {
    ($($get:ident $set:ident $i:literal, $names:expr;)*) => { $(
        fn $get(vm: &mut Vm, a: Args) -> R {
            let s = canvas(vm, &a)?.now.font.extra[$i].to_string();
            Ok(vm.string(s))
        }
        fn $set(vm: &mut Vm, a: Args) -> R {
            let s = text(vm, &a, 0)?;
            let names: &[&str] = $names;
            // Odstępy to długości CSS, a reszta ma ustalone nazwy.
            let good = if names.is_empty() {
                let mut c = Cur::new(&s, Units::new(16.0));
                c.px().is_some() && c.done()
            } else {
                names.contains(&&*s)
            };
            if good {
                let t = &mut canvas(vm, &a)?.now.font;
                t.extra[$i] = if names.is_empty() { s.trim().to_ascii_lowercase().into() } else { s.into() };
                t.rebuild();
            }
            done()
        }
    )* };
}
extras! {
    letter set_letter 0, &[];
    word set_word 1, &[];
    kerning set_kerning 2, &["auto", "normal", "none"];
    stretch set_stretch 3, &["ultra-condensed", "extra-condensed", "condensed", "semi-condensed", "normal", "semi-expanded", "expanded", "extra-expanded", "ultra-expanded"];
    caps set_caps 4, &["normal", "small-caps", "all-small-caps", "petite-caps", "all-petite-caps", "unicase", "titling-caps"];
    rendering set_rendering 5, &["auto", "optimizeSpeed", "optimizeLegibility", "geometricPrecision"];
}

fn lang(vm: &mut Vm, a: Args) -> R {
    let s = canvas(vm, &a)?.now.font.lang.clone();
    Ok(vm.string(&*s))
}
fn set_lang(vm: &mut Vm, a: Args) -> R {
    let s = text(vm, &a, 0)?;
    let t = &mut canvas(vm, &a)?.now.font;
    t.lang = s.into();
    t.rebuild();
    done()
}

/// Napis złożony w całość: glify z odstępami, szerokość i przesunięcie, które daje wyrównanie.
struct Written {
    runs: Vec<Run>,
    width: f32,
    /// Początek tekstu względem punktu z argumentów, w poziomie i w pionie.
    at: (f32, f32),
    size: f32,
    ascent: f32,
    descent: f32,
    em: (f32, f32),
}

fn write_text(vm: &mut Vm, ctx: Value, text: &str) -> Option<(Rc<Fonts>, Written)> {
    let c = vm.host_data::<Canvas>(ctx)?;
    let (t, node) = (c.now.font.clone(), c.node);
    let w = world(vm);
    let fonts = w.host.borrow_mut().fonts()?;
    let rtl = match t.direction {
        "inherit" => node.is_some_and(|n| w.doc(|d| std::iter::once(n).chain(d.ancestors(n)).find_map(|n| d.attr(n, "dir")).is_some_and(|v| v.eq_ignore_ascii_case("rtl")))),
        d => d == "rtl",
    };
    let text = text.replace(['\t', '\n', '\r', '\x0C', '\x0B'], " ");
    // Bez własnego języka tekst ma język elementu.
    let inherited = if &*t.lang == "inherit" { node.and_then(|n| w.doc(|d| std::iter::once(n).chain(d.ancestors(n)).find_map(|n| d.attr(n, "lang").map(str::to_owned)))) } else { None };
    let spec = rf_layout::spec(&t.style);
    let spec = rf_text::Spec { rtl, lang: inherited.as_deref().unwrap_or(spec.lang), ..spec };
    let mut runs = if text.is_empty() { vec![] } else { fonts.shape(&text, &spec) };
    w.host.borrow_mut().want_fonts();
    let (mut extra, mut width) = (0.0, 0.0);
    for g in runs.iter_mut().flat_map(|r| &mut r.glyphs) {
        g.x += extra;
        let space = text.as_bytes().get(g.cluster as usize) == Some(&b' ');
        extra += t.style.letter_gap() + if space { t.style.word_gap() } else { 0.0 };
        width += g.advance;
    }
    width += extra;
    let m = fonts.metrics(&spec);
    let (size, all) = (t.style.font_size, (m.ascent + m.descent).max(1e-6));
    let em = (m.ascent * size / all, m.descent * size / all);
    let y = match t.baseline {
        "top" => em.0,
        "hanging" => m.ascent * 0.8,
        "middle" => (em.0 - em.1) / 2.0,
        "ideographic" => -m.descent,
        "bottom" => -em.1,
        _ => 0.0,
    };
    let x = match (t.align, rtl) {
        ("center", _) => -width / 2.0,
        ("right", _) | ("end", false) | ("start", true) => -width,
        _ => 0.0,
    };
    Some((fonts, Written { runs, width, at: (x, y), size, ascent: m.ascent, descent: m.descent, em }))
}

impl Written {
    /// Kontury liter w układzie, w którym zero to punkt z argumentów.
    fn path(&self, fonts: &Fonts) -> Path {
        let mut path = Path::default();
        for r in &self.runs {
            for g in r.glyphs.iter().filter(|g| g.id != u16::MAX) {
                path.glyph(&fonts.outline(&r.face, g.id, self.size), (self.at.0 + g.x, self.at.1 + g.y));
            }
        }
        path
    }
}

fn paint_text(vm: &mut Vm, a: Args, what: &str, stroke: bool) -> R {
    vm.need_args(&a, 3, what)?;
    let s = text(vm, &a, 0)?;
    let (x, y, most) = (a.at(vm, 1), a.at(vm, 2), a.at(vm, 3));
    let (x, y) = (vm.to_number(x)?, vm.to_number(y)?);
    let most = if a.len() > 3 && !most.is_undefined() { Some(vm.to_number(most)?) } else { None };
    if !x.is_finite() || !y.is_finite() || most.is_some_and(|m| !m.is_finite() || m <= 0.0) {
        return done();
    }
    canvas(vm, &a)?;
    let Some((fonts, w)) = write_text(vm, a.this, &s) else { return done() };
    let squeeze = most.map_or(1.0, |m| (m / w.width as f64).min(1.0));
    let own = [squeeze, 0.0, 0.0, 1.0, x, y];
    let m = mul(&canvas(vm, &a)?.now.m, &own);
    let path = w.path(&fonts);
    if !path.is_empty() || MIXES[canvas(vm, &a)?.now.mix].1.clears() {
        draw(vm, a.this, &path, &m, false, stroke);
    }
    if stroke {
        return done();
    }
    // Znaki z obrazków, np. emoji, nie mają konturów.
    let zoom = m[2].hypot(m[3]).clamp(0.01, 100.0) as f32;
    for r in &w.runs {
        for g in r.glyphs.iter().filter(|g| g.id != u16::MAX) {
            if !fonts.outline(&r.face, g.id, w.size).is_empty() {
                continue;
            }
            let Some(b) = fonts.rasterize(&r.face, g.id, w.size * zoom, 0.0, [0; 3]).filter(|b| b.color && b.width > 0) else { continue };
            let pixels = Arc::new(Pixels { w: b.width, h: b.height, data: b.data.chunks_exact(4).map(rf_render::packed).collect() });
            let area = rf_render::Rect::new(0.0, 0.0, b.width as f32, b.height as f32);
            let place = mul(&m, &[1.0 / zoom as f64, 0.0, 0.0, 1.0 / zoom as f64, (w.at.0 + g.x + b.left as f32 / zoom) as f64, (w.at.1 + g.y - b.top as f32 / zoom) as f64]);
            let c = canvas(vm, &a)?;
            c.surface.paint(&Path::rect(0.0, 0.0, area.x1, area.y1, 0.0, 0.0), &flat(&place), false, None, &Paint::Image { pixels, area, repeat: None, smooth: true, matrix: flat(&place) }, &c.brush());
        }
    }
    drawn(vm, a.this);
    done()
}
fn fill_text(vm: &mut Vm, a: Args) -> R {
    paint_text(vm, a, "fillText' on 'CanvasRenderingContext2D", false)
}
fn stroke_text(vm: &mut Vm, a: Args) -> R {
    paint_text(vm, a, "strokeText' on 'CanvasRenderingContext2D", true)
}

/// `$.fontsReady(krój, tekst)` zamawia fonty, których potrzebuje tekst, i mówi, czy wszystkie zamówione już są.
/// Bez kroju pyta o fonty całej strony. Dla niepoprawnego kroju zwraca `null`.
pub(crate) fn fonts_ready(vm: &mut Vm, a: Args) -> R {
    let font = a.at(vm, 0);
    if !font.is_undefined() {
        let (font, sample) = (vm.to_text(font)?, text(vm, &a, 1)?);
        let Some((style, ..)) = parse_font(vm, None, &font) else { return Ok(Value::NULL) };
        let fonts = world(vm).host.borrow_mut().fonts();
        if let Some(f) = fonts {
            f.shape(&sample, &rf_layout::spec(&style));
        }
    }
    let w = world(vm);
    let mut host = w.host.borrow_mut();
    let fonts = host.fonts();
    host.want_fonts();
    Ok((!fonts.is_some_and(|f| f.waiting())).into())
}

struct Measured([f32; 12]);

fn measure_text(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 1, "measureText' on 'CanvasRenderingContext2D")?;
    canvas(vm, &a)?;
    let s = text(vm, &a, 0)?;
    let mut out = [0.0; 12];
    if let Some((fonts, w)) = write_text(vm, a.this, &s) {
        let b = w.path(&fonts).bounds(&IDENTITY).unwrap_or_default();
        let base = w.at.1;
        out = [w.width, -b.x0, b.x1, w.ascent - base, w.descent + base, -b.y0, b.y1, w.em.0 - base, w.em.1 + base, w.ascent * 0.8 - base, -base, -w.descent - base];
    }
    Ok(object(vm, "TextMetrics", Box::new(Measured(out))))
}
macro_rules! measured {
    ($($name:ident $i:literal)*) => { $(
        fn $name(vm: &mut Vm, a: Args) -> R {
            match vm.host_data::<Measured>(a.this) {
                // Minus zero nie ma tu sensu, a widać go w skrypcie.
                Some(m) => Ok(Value::num(m.0[$i] as f64 + 0.0)),
                None => Err(illegal(vm)),
            }
        }
    )* };
}
measured! { m0 0 m1 1 m2 2 m3 3 m4 4 m5 5 m6 6 m7 7 m8 8 m9 9 m10 10 m11 11 }

// --- Tabele ---

const CONTEXT: &[Attr] = &[
    ("canvas", owner, None), ("globalAlpha", alpha, Some(set_alpha)), ("globalCompositeOperation", mix, Some(set_mix)), ("strokeStyle", stroke_style, Some(set_stroke_style)), ("fillStyle", fill_style, Some(set_fill_style)),
    ("shadowOffsetX", shadow_x, Some(set_shadow_x)), ("shadowOffsetY", shadow_y, Some(set_shadow_y)), ("shadowBlur", shadow_blur, Some(set_shadow_blur)), ("shadowColor", shadow_color, Some(set_shadow_color)),
    ("lineWidth", line_width, Some(set_line_width)), ("lineCap", cap, Some(set_cap)), ("lineJoin", join, Some(set_join)), ("miterLimit", miter, Some(set_miter)), ("lineDashOffset", dash_offset, Some(set_dash_offset)),
    ("font", font, Some(set_font)), ("textAlign", align, Some(set_align)), ("textBaseline", baseline, Some(set_baseline)), ("direction", direction, Some(set_direction)), ("lang", lang, Some(set_lang)), ("letterSpacing", letter, Some(set_letter)),
    ("wordSpacing", word, Some(set_word)), ("fontKerning", kerning, Some(set_kerning)), ("fontStretch", stretch, Some(set_stretch)), ("fontVariantCaps", caps, Some(set_caps)), ("textRendering", rendering, Some(set_rendering)),
    ("imageSmoothingEnabled", smooth, Some(set_smooth)), ("imageSmoothingQuality", quality, Some(set_quality)),
];
const METHODS: &[Method] = &[
    ("save", 0, save), ("restore", 0, restore), ("reset", 0, reset), ("isContextLost", 0, is_lost), ("getContextAttributes", 0, attributes), ("scale", 2, scale), ("rotate", 1, rotate), ("translate", 2, translate), ("transform", 6, transform),
    ("setTransform", 0, set_transform), ("resetTransform", 0, reset_transform), ("getTransform", 0, get_transform), ("createLinearGradient", 4, linear_gradient), ("createRadialGradient", 6, radial_gradient),
    ("createConicGradient", 3, conic_gradient), ("createPattern", 2, create_pattern), ("clearRect", 4, clear_rect), ("fillRect", 4, fill_rect), ("strokeRect", 4, stroke_rect), ("beginPath", 0, begin_path), ("fill", 0, fill),
    ("stroke", 0, stroke), ("clip", 0, clip), ("isPointInPath", 2, in_path), ("isPointInStroke", 2, in_stroke), ("fillText", 3, fill_text), ("strokeText", 3, stroke_text), ("measureText", 1, measure_text),
    ("drawImage", 3, draw_image), ("createImageData", 1, create_image_data), ("getImageData", 4, get_image_data), ("putImageData", 3, put_image_data), ("setLineDash", 1, set_dash), ("getLineDash", 0, get_dash),
];
const ELEMENT_ONLY: &[Method] = &[("drawFocusIfNeeded", 1, focus_ring)];

pub(crate) static INTERFACES: &[iface::Iface] = &[
    iface::Iface { name: "CanvasRenderingContext2D", attrs: &[CONTEXT], methods: &[METHODS, SHARED, ELEMENT_ONLY], ..iface::BASE },
    iface::Iface { name: "OffscreenCanvasRenderingContext2D", attrs: &[CONTEXT], methods: &[METHODS, SHARED], ..iface::BASE },
    iface::Iface { name: "Path2D", ctor: (0, new_path), methods: &[&[("addPath", 1, add_path)], SHARED], ..iface::BASE },
    iface::Iface { name: "CanvasGradient", methods: &[&[("addColorStop", 2, add_stop)]], ..iface::BASE },
    iface::Iface { name: "CanvasPattern", methods: &[&[("setTransform", 0, pattern_transform)]], ..iface::BASE },
    iface::Iface {
        name: "TextMetrics",
        attrs: &[&[
            ("width", m0, None), ("actualBoundingBoxLeft", m1, None), ("actualBoundingBoxRight", m2, None), ("fontBoundingBoxAscent", m3, None), ("fontBoundingBoxDescent", m4, None), ("actualBoundingBoxAscent", m5, None),
            ("actualBoundingBoxDescent", m6, None), ("emHeightAscent", m7, None), ("emHeightDescent", m8, None), ("hangingBaseline", m9, None), ("alphabeticBaseline", m10, None), ("ideographicBaseline", m11, None),
        ]],
        ..iface::BASE
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use rf_render::apply;

    #[test]
    fn obrot_po_luku() {
        use std::f64::consts::{PI, TAU};
        assert_eq!(turn(0.0, 10.0, false), TAU);
        assert_eq!(turn(0.0, TAU, true), -TAU);
        assert_eq!(turn(0.0, -10.0, true), -TAU);
        assert!((turn(0.0, PI, true) + PI).abs() < 1e-9);
        assert!((turn(PI, 0.0, false) - PI).abs() < 1e-9);
        assert_eq!(turn(1.0, 1.0, false), 0.0);
    }

    #[test]
    fn macierze() {
        let m = [2.0, 0.0, 0.0, 4.0, 10.0, 20.0];
        assert_eq!(mul(&m, &invert(&m).unwrap()), ONE);
        assert!(invert(&[0.0; 6]).is_none());
        assert_eq!(apply(&flat(&m), (1.0, 1.0)), (12.0, 24.0));
    }
}
