//! Rysowanie na procesorze. Lista zamienia się w polecenia w pikselach ekranu, a pasy obrazu powstają równolegle.

use crate::{
    list::{Draw, IDENTITY, List, Matrix, mul},
    path::{Coverage, Edges, apply},
    photo::Photo,
    scene::{Fill, Node, Picture, Pixels, Scene},
    scroll::Motion,
    shape::{Rect, Shape},
};
use rf_css::{
    Color, Len,
    style::{BorderStyle, Composite, Gradient, GradientKind, RadialSize},
};
use rf_layout::{Frag, Id, Tree, Turn, x_at};
use rf_text::{Bitmap, Fonts, Run};
use std::{
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex, Weak},
};

/// Widoczny fragment strony i to, co zmienia się bez zmiany listy poleceń.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pub scroll: (f32, f32),
    /// Piksele ekranu na piksel CSS.
    pub scale: f32,
    /// Podświetlony tekst, posortowany po `owner`.
    pub marks: &'a [Mark],
    /// Kursor pisania: pole i prostokąt we współrzędnych układu.
    pub caret: Option<(Id, Rect)>,
    /// Czy obrazy, których pikseli jeszcze nie ma, rozkodować na miejscu. Inaczej ta klatka je pomija.
    pub whole: bool,
}

/// Obraz w oknie albo w pobliżu.
pub struct Seen {
    pub photo: Arc<Photo>,
    /// Potrzebne zmniejszenie, jak w `Photo::level`.
    pub level: u32,
    /// Odległość w wielkościach okna: zero to okno, a największa to `ZONES - 1`.
    pub zone: usize,
}

/// Obszary, w których szukamy obrazów: okno i dwa coraz większe wokół niego.
const ZONES: usize = 3;
type Zones = [Rect; ZONES];

/// Tło fragmentu tekstu, np. zaznaczenia. `from` i `to` to bajty tekstu pudełka `owner`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub owner: Id,
    pub from: u32,
    pub to: u32,
    pub color: Color,
}

/// Gotowy obraz w formacie ARGB, takim jakiego oczekuje system okien.
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

/// Obrazy glifów i złożonych rysunków wspólne dla kolejnych klatek.
#[derive(Default)]
pub struct Glyphs {
    /// Klucz: krój, glif, wielkość, przesunięcie z obrotem i kolor tekstu, jeśli obraz od niego zależy.
    index: HashMap<(u32, u16, u32, u8, u32), Option<u32>>,
    list: Vec<Bitmap>,
    /// Fonty ze stron, których glify są w pamięci.
    web: Vec<Weak<dyn AsRef<[u8]> + Send + Sync>>,
    scenes: Vec<Drawn>,
}

/// Rysunek zapisany w pikselach. Znika po pierwszej klatce, w której go nie widać.
struct Drawn {
    scene: Rc<Scene>,
    pixels: Arc<Pixels>,
    used: bool,
}

/// Od tylu punktów ścieżek rysunek opłaca się zapamiętać w pikselach.
const HEAVY: usize = 1500;

const BAND: usize = 64;

// --- Piksele ---

/// Jasny i ciemny odcień wypukłej ramki, dobrane pomiarem do Chrome: najjaśniejsza składowa zmienia się o 84,
/// a proporcje zostają. Prawie czarne kolory najpierw się rozjaśniają, a prawie białych już się nie da.
fn shades(c: u32) -> [u32; 2] {
    let alpha = (c >> 24) as f32;
    let part = |i: u32| (c >> i & 255) as f32;
    let most = part(0).max(part(8)).max(part(16));
    let step = 84.0 * alpha / 255.0;
    let shift = |by: f32| {
        let to = (most + by).clamp(0.0, alpha);
        let one = |i: u32| ((if most > 0.0 { part(i) * to / most } else { to }).round() as u32) << i;
        c & 0xFF00_0000 | one(16) | one(8) | one(0)
    };
    if most < step * 0.4 {
        [shift(step * 2.0), shift(step)]
    } else {
        [if most > step * 2.81 { c } else { shift(step) }, shift(-step)]
    }
}

fn scale_px(c: u32, k: u32) -> u32 {
    let f = |v: u32| {
        let v = v * k + 0x0080_0080;
        ((v + ((v >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF
    };
    f(c & 0x00FF_00FF) | f((c >> 8) & 0x00FF_00FF) << 8
}

fn over(dst: &mut u32, src: u32) {
    *dst = src + scale_px(*dst, 255 - (src >> 24));
}

fn blend(dst: &mut u32, src: u32, coverage: f32) {
    let k = (coverage * 255.0 + 0.5) as u32;
    if k > 0 {
        over(dst, if k >= 255 { src } else { scale_px(src, k) });
    }
}

pub fn pack(c: Color) -> u32 {
    let opaque = 0xFF00_0000 | (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32;
    if c.a == 255 { opaque } else { scale_px(opaque, c.a as u32) }
}

// --- Polecenia w pikselach ekranu ---

struct Op {
    clip: Rect,
    /// Zaokrąglone obszary przycinania.
    rounded: Vec<Shape>,
    bounds: Rect,
    kind: OpKind,
}

enum OpKind {
    Fill(Shape, u32),
    Border { outer: Shape, inner: Shape, widths: [f32; 4], colors: [u32; 4], styles: [BorderStyle; 4] },
    Shadow { shape: Shape, hole: Shape, sigma: f32, color: u32, inset: bool },
    Gradient { shape: Shape, tile: Rect, repeat: (bool, bool), ramp: Box<Ramp> },
    Image { shape: Shape, tile: Rect, repeat: (bool, bool), texture: Texture },
    Glyphs(Vec<(u32, i32, i32)>, u32),
    Path { edges: Vec<[f32; 4]>, even_odd: bool, crisp: bool, ink: Ink },
    /// Grupa z przezroczystością, maską lub obrotem. `inverse` prowadzi z ekranu do układu grupy.
    Layer { ops: Vec<Op>, opacity: f32, inverse: Option<Matrix>, mask: Option<Mask> },
}

enum Texture {
    Ready(Arc<Pixels>),
    /// Rozkoduje go pierwszy wątek, który zacznie go malować.
    Photo(Arc<Photo>, u32),
}

enum Ink {
    Flat(u32),
    /// Gradient, przezroczystość i przejście z ekranu do układu gradientu.
    Ramp(Arc<Ramp>, u32, Matrix),
}

struct Mask {
    /// Od warstwy na wierzchu do spodniej.
    layers: Vec<(Vec<Op>, Composite)>,
    luminance: bool,
}

/// Co gradient maluje poza zakresem od 0 do 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spread {
    Pad,
    Repeat,
    Reflect,
}

pub struct Ramp {
    kind: RampKind,
    spread: Spread,
    table: Vec<u32>,
}

pub enum RampKind {
    /// Współczynniki `t = x*a + y*b + c` względem kafelka.
    Linear(f32, f32, f32),
    Radial(f32, f32, f32, f32),
    Conic(f32, f32, f32),
    /// Od okręgu (środek, promień) do okręgu przesuniętego i większego o podane wartości.
    Cone { from: (f32, f32), r: f32, by: (f32, f32), grow: f32 },
}

/// Kolor z alfą przemnożoną, w skali do 255.
fn premultiplied(c: Color) -> [f32; 4] {
    let a = c.a as f32 / 255.0;
    [c.r as f32 * a, c.g as f32 * a, c.b as f32 * a, c.a as f32]
}

/// Tabela kolorów od pierwszego do ostatniego punktu, więc ostre przejścia zostają ostre.
fn table(stops: &[(f32, [f32; 4])]) -> Vec<u32> {
    let n = stops.len();
    let first = stops[0].0;
    let span = (stops[n - 1].0 - first).max(1e-6);
    const N: usize = 1024;
    (0..N)
        .map(|k| {
            // Przed pierwszym punktem obowiązuje jego kolor, także gdy kilka punktów leży w tym samym miejscu.
            let t = if k == 0 { f32::NEG_INFINITY } else { first + span * k as f32 / (N - 1) as f32 };
            let j = stops.partition_point(|s| s.0 <= t).clamp(1, n.max(2) - 1);
            let (a, b) = (&stops[j - 1], &stops[j.min(n - 1)]);
            let f = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { (t >= a.0) as u32 as f32 };
            let c: [u32; 4] = std::array::from_fn(|i| (a.1[i] + (b.1[i] - a.1[i]) * f + 0.5) as u32);
            c[3] << 24 | c[0] << 16 | c[1] << 8 | c[2]
        })
        .collect()
}

impl Ramp {
    /// Gradient SVG. Punkty mają rosnące położenia od 0 do 1.
    pub fn vector(kind: RampKind, spread: Spread, stops: &[(f32, Color)]) -> Ramp {
        let (Some(&(_, first)), Some(&(_, last))) = (stops.first(), stops.last()) else { return Ramp { kind, spread, table: vec![0] } };
        let mut all = vec![(0.0, premultiplied(first))];
        for (i, &(t, c)) in stops.iter().enumerate() {
            // SVG miesza kolory przed przemnożeniem przez alfę, więc przy zmianie alfy potrzebne są punkty pośrednie.
            if let Some(&(t0, c0)) = i.checked_sub(1).map(|i| &stops[i])
                && c0.a != c.a
            {
                for k in 1..16 {
                    let f = k as f32 / 16.0;
                    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f + 0.5) as u8;
                    all.push((t0 + (t - t0) * f, premultiplied(Color { r: mix(c0.r, c.r), g: mix(c0.g, c.g), b: mix(c0.b, c.b), a: mix(c0.a, c.a) })));
                }
            }
            all.push((t, premultiplied(c)));
        }
        all.push((1.0, premultiplied(last)));
        Ramp { kind, spread, table: table(&all) }
    }

    fn new(g: &Gradient, current: Color, w: f32, h: f32, scale: f32) -> Ramp {
        let at = |p: &(Len, Len)| (p.0.resolve(w / scale) * scale, p.1.resolve(h / scale) * scale);
        let (kind, length) = match &g.kind {
            GradientKind::Linear(_) | GradientKind::Corner(..) => {
                let (dx, dy) = match g.kind {
                    GradientKind::Linear(deg) => (deg.to_radians().sin(), -deg.to_radians().cos()),
                    // Linia środkowa koloru łączy dwa pozostałe narożniki.
                    GradientKind::Corner(x, y) => (x * h / w.hypot(h), y * w / w.hypot(h)),
                    _ => unreachable!(),
                };
                let len = (w * dx).abs() + (h * dy).abs();
                let len = len.max(1e-3);
                (RampKind::Linear(dx / len, dy / len, 0.5 - (w / 2.0 * dx + h / 2.0 * dy) / len), len)
            }
            GradientKind::Radial { circle, size, at: p } => {
                let (cx, cy) = at(p);
                let (l, r, t, b) = (cx.abs(), (w - cx).abs(), cy.abs(), (h - cy).abs());
                let near = (l.min(r), t.min(b));
                let far = (l.max(r), t.max(b));
                // Elipsa do narożnika ma proporcje elipsy do boku.
                let corner = |s: (f32, f32)| (s.0 * 2f32.sqrt(), s.1 * 2f32.sqrt());
                let (rx, ry) = match (size, circle) {
                    (RadialSize::ClosestSide, true) => (near.0.min(near.1), near.0.min(near.1)),
                    (RadialSize::FarthestSide, true) => (far.0.max(far.1), far.0.max(far.1)),
                    (RadialSize::ClosestCorner, true) => (near.0.hypot(near.1), near.0.hypot(near.1)),
                    (RadialSize::FarthestCorner, true) => (far.0.hypot(far.1), far.0.hypot(far.1)),
                    (RadialSize::ClosestSide, false) => near,
                    (RadialSize::FarthestSide, false) => far,
                    (RadialSize::ClosestCorner, false) => corner(near),
                    (RadialSize::FarthestCorner, false) => corner(far),
                    (RadialSize::Len(x, y), _) => (x.resolve(w / scale) * scale, y.resolve(h / scale) * scale),
                };
                (RampKind::Radial(cx, cy, rx.max(1e-3), ry.max(1e-3)), rx)
            }
            GradientKind::Conic { from, at: p } => {
                let (cx, cy) = at(p);
                (RampKind::Conic(cx, cy, from / 360.0), 360.0 * scale)
            }
        };
        // Położenia punktów: brakujące rozkładamy równo między sąsiadami.
        let mut pos: Vec<Option<f32>> = g.stops.iter().map(|s| s.1.as_ref().map(|l| l.resolve(length / scale) * scale / length)).collect();
        let n = pos.len();
        if n == 0 {
            return Ramp { kind, spread: Spread::Pad, table: vec![0] };
        }
        pos[0].get_or_insert(0.0);
        pos[n - 1].get_or_insert(1.0);
        let mut max = f32::MIN;
        for p in pos.iter_mut().flatten() {
            max = max.max(*p);
            *p = max;
        }
        let mut i = 0;
        while i < n {
            if pos[i].is_none() {
                let end = (i..n).find(|&j| pos[j].is_some()).unwrap();
                let (a, b) = (pos[i - 1].unwrap(), pos[end].unwrap());
                let step = (b - a) / (end - i + 1) as f32;
                (i..end).for_each(|j| pos[j] = Some(a + step * (j - i + 1) as f32));
            }
            i += 1;
        }
        let mut stops: Vec<(f32, [f32; 4])> = pos.iter().zip(&g.stops).map(|(p, s)| (p.unwrap(), premultiplied(s.0.resolve(current)))).collect();
        let first = stops[0].0;
        if g.repeating && stops[n - 1].0 - first < 1e-6 {
            // Powtarzany odcinek bez długości ma jeden kolor, ten ostatni.
            stops.drain(..n - 1);
        }
        let span = (stops[stops.len() - 1].0 - first).max(1e-6);
        let norm = |c: f32| c / span;
        let kind = match kind {
            RampKind::Linear(a, b, c) => RampKind::Linear(norm(a), norm(b), norm(c - first)),
            RampKind::Radial(cx, cy, rx, ry) if first == 0.0 => RampKind::Radial(cx, cy, rx * span, ry * span),
            k => k,
        };
        let mut table = table(&stops);
        if g.repeating {
            // Powtarzany odcinek nie ma miejsca „przed pierwszym punktem”.
            table[0] = table[1];
        }
        Ramp { kind, spread: if g.repeating { Spread::Repeat } else { Spread::Pad }, table }
    }

    fn at(&self, x: f32, y: f32) -> u32 {
        let t = match self.kind {
            RampKind::Linear(a, b, c) => x * a + y * b + c,
            RampKind::Radial(cx, cy, rx, ry) => ((x - cx) / rx).hypot((y - cy) / ry),
            RampKind::Conic(cx, cy, from) => ((x - cx).atan2(cy - y) / std::f32::consts::TAU - from).rem_euclid(1.0),
            RampKind::Cone { from, r, by, grow } => {
                // Największe `t`, dla którego punkt leży na okręgu pośrednim.
                let e = (x - from.0, y - from.1);
                let a = by.0 * by.0 + by.1 * by.1 - grow * grow;
                let b = e.0 * by.0 + e.1 * by.1 + r * grow;
                let c = e.0 * e.0 + e.1 * e.1 - r * r;
                if a.abs() < 1e-9 { c / (2.0 * b) } else { (b + a.signum() * (b * b - a * c).max(0.0).sqrt()) / a }
            }
        };
        let t = match self.spread {
            Spread::Pad => t.clamp(0.0, 1.0),
            Spread::Repeat => t.rem_euclid(1.0),
            Spread::Reflect => 1.0 - (t.rem_euclid(2.0) - 1.0).abs(),
        };
        self.table[(t * (self.table.len() - 1) as f32 + 0.5) as usize]
    }
}

struct Lower<'a> {
    list: &'a List,
    tree: &'a Tree,
    fonts: &'a Fonts,
    glyphs: &'a mut Glyphs,
    seen: Vec<Seen>,
    screen: Matrix,
    view: View<'a>,
    /// Liczba pikseli ekranu.
    area: f32,
}

fn moved(m: &Matrix, (x, y): (f32, f32)) -> Matrix {
    let mut m = *m;
    // Przesunięcie o całe piksele, żeby przewijany tekst nie zmieniał kształtu.
    (m[4], m[5]) = (m[4] + (x * m[0]).round(), m[5] + (y * m[3]).round());
    m
}

pub fn invert(m: &Matrix) -> Option<Matrix> {
    let det = m[0] * m[3] - m[1] * m[2];
    (det.abs() > 1e-9).then(|| {
        let [a, b, c, d, e, f] = *m;
        [d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det]
    })
}

fn map_bounds(m: &Matrix, r: &Rect) -> Rect {
    let c = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)].map(|p| apply(m, p));
    let f = |g: fn(f32, f32) -> f32, i: f32| (c.iter().map(|p| p.0).fold(i, g), c.iter().map(|p| p.1).fold(i, g));
    let (lo, hi) = (f(f32::min, f32::MAX), f(f32::max, f32::MIN));
    Rect { x0: lo.0, y0: lo.1, x1: hi.0, y1: hi.1 }
}

impl Lower<'_> {
    /// Zamienia polecenia `range` na piksele ekranu. `m` zawiera tylko skalę i przesunięcie.
    /// Rysuje to, co leży w pierwszym z obszarów `zones`. W pozostałych tylko zapamiętuje obrazy.
    fn lower(&mut self, range: std::ops::Range<usize>, m: &Matrix, zones: &Zones) -> Vec<Op> {
        let list = self.list;
        let mut out = Vec::new();
        let mut last_clip: Option<(u32, Zones, Vec<Shape>, Matrix)> = None;
        let mut i = range.start;
        while i < range.end {
            let item = &list.items[i];
            let at = i;
            i = if let Draw::Layer { end, .. } = item.draw { end } else { i + 1 };
            if last_clip.as_ref().is_none_or(|c| c.0 != item.clip) {
                let (mut zones, mut rounded, mut c) = (*zones, Vec::new(), item.clip);
                while c != 0 {
                    let clip = &list.clips[c as usize];
                    let s = snap(&clip.shape, &moved(m, list.clips[clip.parent as usize].total));
                    // Przewijany obszar może odsłonić także to, co leży poza nim.
                    let reach = if let Motion::Scroll(_) = clip.motion { 1.0 } else { 0.0 };
                    zones = std::array::from_fn(|i| zones[i].and(&around(&s.rect, i as f32 * reach)));
                    if s.rounded() {
                        rounded.push(s);
                    }
                    c = clip.parent;
                }
                last_clip = Some((item.clip, zones, rounded, moved(m, list.clips[item.clip as usize].total)));
            }
            let (_, zones, rounded, m) = last_clip.as_ref().unwrap();
            let (zones, clip) = (*zones, zones[0]);
            if clip.is_empty() && (zones[ZONES - 1].is_empty() || !matches!(item.draw, Draw::Image { .. } | Draw::Layer { .. })) {
                continue;
            }
            let rounded = rounded.clone();
            let mut add = |bounds: Rect, kind: OpKind| {
                if !bounds.and(&clip).is_empty() {
                    out.push(Op { clip, rounded: rounded.clone(), bounds, kind });
                }
            };
            match &item.draw {
                Draw::Fill(s, c) => {
                    let s = snap(s, m);
                    add(s.rect, OpKind::Fill(s, pack(*c)));
                }
                Draw::Border { outer, widths, colors, styles } => {
                    let outer = snap(outer, m);
                    // Ramka ma pełne piksele i nigdy nie znika.
                    let widths = widths.map(|w| if w > 0.0 { (w * m[0]).floor().max(1.0) } else { 0.0 });
                    let inner = outer.grow(widths.map(|w| -w));
                    add(outer.rect, OpKind::Border { outer, inner, widths, colors: colors.map(pack), styles: *styles });
                }
                Draw::Shadow { shape, hole, blur, color, inset } => {
                    let (shape, hole, sigma) = (snap(shape, m), snap(hole, m), blur * m[0] / 2.0);
                    let bounds = if *inset { hole.rect } else { shape.rect.grow([sigma * 3.0; 4]) };
                    add(bounds, OpKind::Shadow { shape, hole, sigma, color: pack(*color), inset: *inset });
                }
                Draw::Gradient { shape, tile, repeat, gradient, current } => {
                    let (shape, tile) = (snap(shape, m), snap(&(*tile).into(), m).rect);
                    if !shape.rect.and(&clip).is_empty() && !tile.is_empty() {
                        let ramp = Box::new(Ramp::new(gradient, *current, tile.w(), tile.h(), m[0]));
                        add(shape.rect, OpKind::Gradient { shape, tile, repeat: *repeat, ramp });
                    }
                }
                Draw::Image { shape, tile, repeat, picture } => {
                    let size = (tile.w(), tile.h());
                    let (shape, tile) = (snap(shape, m), snap(&(*tile).into(), m).rect);
                    let area = shape.rect.and(&clip);
                    let visible = !area.is_empty() && !tile.is_empty();
                    match picture {
                        Picture::Photo(p) if !tile.is_empty() => {
                            let Some(zone) = zones.iter().position(|z| !shape.rect.and(z).is_empty()) else { continue };
                            let level = p.level(tile.w(), tile.h());
                            self.seen.push(Seen { photo: p.clone(), level, zone });
                            let texture = if self.view.whole { Some(Texture::Photo(p.clone(), level)) } else { p.find(level).or_else(|| p.any()).map(Texture::Ready) };
                            if let Some(texture) = texture {
                                add(shape.rect, OpKind::Image { shape, tile, repeat: *repeat, texture });
                            }
                        }
                        Picture::Scene(s) if s.overflow || visible => {
                            let mut ops = self.picture(s, size, &tile, *repeat, if s.overflow { &clip } else { &area });
                            for op in &mut ops {
                                op.rounded = rounded.clone();
                                op.rounded.extend(Some(shape).filter(Shape::rounded));
                            }
                            out.extend(ops);
                        }
                        _ => {}
                    }
                }
                Draw::Text { owner, line, frag, color, dx, dy } => {
                    let turn = self.tree.turn(*owner);
                    let l = &self.tree.boxes[*owner].lines[*line as usize];
                    let Frag::Text { owner, x, y, w, runs } = &l.frags[*frag as usize] else { continue };
                    if (*dx, *dy) == (0.0, 0.0) {
                        for (rect, color) in self.marked(*owner, *w, runs) {
                            let s = snap(&Rect::from(turn.rect((x + rect.0, l.y, rect.1, l.h))).into(), m);
                            add(s.rect, OpKind::Fill(s, pack(color)));
                        }
                    }
                    let size = self.tree.boxes[*owner].style.font_size;
                    if let Some((bounds, g)) = self.text(runs, (x + dx, y + dy), turn, size, *color, m, &clip) {
                        add(bounds, OpKind::Glyphs(g, pack(*color)));
                    }
                }
                Draw::Caret(id) => {
                    if let Some((_, r)) = self.view.caret.filter(|c| c.0 == *id) {
                        let mut s = snap(&r.into(), m);
                        let thick = m[0].round().max(1.0);
                        // Kursor na samym końcu pola nie może zniknąć za jego krawędzią.
                        if self.tree.turn(*id).swap {
                            s.rect.y0 = s.rect.y0.min(clip.y1 - thick);
                            s.rect.y1 = s.rect.y0 + thick;
                        } else {
                            s.rect.x0 = s.rect.x0.min(clip.x1 - thick);
                            s.rect.x1 = s.rect.x0 + thick;
                        }
                        add(s.rect, OpKind::Fill(s, pack(self.tree.boxes[*id].style.color)));
                    }
                }
                Draw::Glyphs { x, y, size, color, runs, turn } => {
                    if let Some((bounds, g)) = self.text(runs, (*x, *y), *turn, *size, *color, m, &clip) {
                        add(bounds, OpKind::Glyphs(g, pack(*color)));
                    }
                }
                Draw::Layer { end, opacity, matrix, origin, fixed, mask } => {
                    let base = if *fixed { self.screen } else { *m };
                    let full = mul(&base, matrix);
                    let simple = full[1] == 0.0 && full[2] == 0.0 && full[0] > 0.0 && full[0] == full[3];
                    if *opacity <= 0.0 {
                        continue;
                    }
                    // Zawartość i maska korzystają z tego samego układu współrzędnych.
                    let group = |this: &mut Self, m: &Matrix, zones: &Zones| {
                        let mut from = mask.as_ref().map_or(*end, |k| k.start);
                        let ops = this.lower(at + 1..from, m, zones);
                        let mask = mask.as_ref().map(|k| Mask {
                            layers: k.layers.iter().map(|&(end, how)| (this.lower(std::mem::replace(&mut from, end)..end, m, zones), how)).collect(),
                            luminance: k.luminance,
                        });
                        (ops, mask)
                    };
                    if simple {
                        let (ops, mask) = group(self, &full, &zones);
                        if *opacity >= 1.0 && rounded.is_empty() && mask.is_none() {
                            out.extend(ops);
                        } else if let Some(bounds) = union(&ops) {
                            add(bounds, OpKind::Layer { ops, opacity: *opacity, inverse: None, mask });
                        }
                    } else if let Some((flat, inverse)) = flatten(&base, &full, *origin) {
                        // Grupę rysujemy bez obrotu, a potem próbkujemy.
                        let source = zones.map(|z| if z.is_empty() { Rect::default() } else { map_bounds(&inverse, &z) });
                        let (ops, mask) = group(self, &flat, &source);
                        if let Some(b) = union(&ops) {
                            let forward = invert(&inverse).unwrap();
                            add(map_bounds(&forward, &b), OpKind::Layer { ops, opacity: *opacity, inverse: Some(inverse), mask });
                        }
                    }
                }
            }
        }
        out
    }

    /// Podświetlone odcinki części wiersza: początek i szerokość.
    fn marked<'b>(&'b self, owner: Id, w: f32, runs: &'b [Run]) -> impl Iterator<Item = ((f32, f32), Color)> + use<'b> {
        let marks = self.view.marks;
        let first = marks.partition_point(|m| m.owner < owner);
        let clusters = || runs.iter().flat_map(|r| &r.glyphs).map(|g| g.cluster);
        let (start, end) = (clusters().next().unwrap_or(0), clusters().next_back().unwrap_or(0));
        marks[first..].iter().take_while(move |m| m.owner == owner).filter(move |m| m.from <= end && m.to > start).map(move |m| {
            let x0 = x_at(runs, m.from as usize);
            ((x0, if m.to > end { w } else { x_at(runs, m.to as usize) } - x0), m.color)
        })
    }

    /// Rysunek o rozmiarze `size` pikseli CSS w kafelku na ekranie.
    fn picture(&mut self, s: &Rc<Scene>, size: (f32, f32), tile: &Rect, repeat: (bool, bool), area: &Rect) -> Vec<Op> {
        let (w, h) = (tile.w(), tile.h());
        let place = |x: f32, y: f32| mul(&[w / size.0, 0.0, 0.0, h / size.1, x, y], &s.matrix(size.0, size.1));
        let mut out = Vec::new();
        if s.overflow {
            self.nodes(&s.nodes, &place(tile.x0, tile.y0), area, &mut out);
            return out;
        }
        let count = |repeat: bool, from: f32, to: f32, start: f32, size: f32| {
            if repeat { ((from - start) / size).floor() as i32..((to - start) / size).ceil() as i32 } else { 0..1 }
        };
        let (xs, ys) = (count(repeat.0, area.x0, area.x1, tile.x0, w), count(repeat.1, area.y0, area.y1, tile.y0, h));
        // Drobny wzór i złożony rysunek zamieniamy w piksele, a resztę rysujemy wprost na ekran.
        // Limit dotyczy wszystkich rysunków klatki razem, bo rozmiary i ich liczbę wybiera strona.
        let kept: f32 = self.glyphs.scenes.iter().filter(|d| d.used).map(|d| d.pixels.data.len() as f32).sum();
        if (xs.len() * ys.len() > 4 || s.weight >= HEAVY) && w * h + kept <= self.area * 4.0 {
            let (pw, ph) = (w as u32, h as u32);
            let known = self.glyphs.scenes.iter_mut().find(|d| Rc::ptr_eq(&d.scene, s) && (d.pixels.w, d.pixels.h) == (pw, ph));
            let pixels = if let Some(d) = known {
                d.used = true;
                d.pixels.clone()
            } else {
                self.nodes(&s.nodes, &place(0.0, 0.0), &Rect::new(0.0, 0.0, w, h), &mut out);
                let mut data = vec![0; pw as usize * ph as usize];
                paint(&out, &self.glyphs.list, 0, pw as usize, &mut data);
                let pixels = Arc::new(Pixels { w: pw, h: ph, data });
                self.glyphs.scenes.push(Drawn { scene: s.clone(), pixels: pixels.clone(), used: true });
                pixels
            };
            let shape = if repeat == (false, false) { tile.and(area) } else { *area };
            return vec![Op { clip: *area, rounded: vec![], bounds: shape, kind: OpKind::Image { shape: shape.into(), tile: *tile, repeat, texture: Texture::Ready(pixels) } }];
        }
        for (x, y) in ys.flat_map(|y| xs.clone().map(move |x| (x, y))) {
            let own = Rect::new(tile.x0 + x as f32 * w, tile.y0 + y as f32 * h, w, h);
            self.nodes(&s.nodes, &place(own.x0, own.y0), &own.and(area), &mut out);
        }
        out
    }

    fn nodes(&mut self, nodes: &[Node], m: &Matrix, clip: &Rect, out: &mut Vec<Op>) {
        if clip.is_empty() {
            return;
        }
        for n in nodes {
            let mut add = |bounds: Rect, kind: OpKind| {
                if !bounds.and(clip).is_empty() {
                    out.push(Op { clip: *clip, rounded: vec![], bounds, kind });
                }
            };
            match n {
                Node::Path { path, matrix, even_odd, crisp, stroke, fill } => {
                    let full = mul(m, matrix);
                    let mut edges = Edges::new(*clip);
                    match stroke {
                        Some(s) => edges.stroke(path, s, &full),
                        None => edges.fill(path, &full),
                    }
                    let ink = match fill {
                        Fill::Color(c) => Ink::Flat(pack(*c)),
                        Fill::Ramp(ramp, opacity, own) => {
                            let Some(inverse) = invert(&mul(&full, own)) else { continue };
                            Ink::Ramp(ramp.clone(), (opacity * 255.0 + 0.5) as u32, inverse)
                        }
                    };
                    if !edges.list.is_empty() {
                        add(edges.bounds, OpKind::Path { edges: edges.list, even_odd: *even_odd, crisp: *crisp, ink });
                    }
                }
                Node::Image { picture, size: (w, h), matrix } => {
                    let full = mul(m, matrix);
                    let place = map_bounds(&full, &Rect::new(0.0, 0.0, *w, *h));
                    if place.and(clip).is_empty() {
                        continue;
                    }
                    let photo = match picture {
                        Picture::Photo(p) => p,
                        Picture::Scene(s) => {
                            self.nodes(&s.nodes, &mul(&full, &s.matrix(*w, *h)), &place.and(clip), out);
                            continue;
                        }
                    };
                    let straight = full[1] == 0.0 && full[2] == 0.0 && full[0] > 0.0 && full[3] > 0.0;
                    let (sx, sy) = (full[0].hypot(full[1]), full[2].hypot(full[3]));
                    let tile = if straight { snap(&place.into(), &IDENTITY).rect } else { Rect::new(0.0, 0.0, (w * sx).ceil().max(1.0), (h * sy).ceil().max(1.0)) };
                    // Rysunek z obrazami jest rzadki, więc nie powstaje na raty.
                    let texture = Texture::Photo(photo.clone(), photo.level(tile.w(), tile.h()));
                    let image = OpKind::Image { shape: tile.into(), tile, repeat: (false, false), texture };
                    if straight {
                        add(tile, image);
                    } else if let Some(inverse) = invert(&mul(&full, &[w / tile.w(), 0.0, 0.0, h / tile.h(), 0.0, 0.0])) {
                        let ops = vec![Op { clip: tile, rounded: vec![], bounds: tile, kind: image }];
                        add(place, OpKind::Layer { ops, opacity: 1.0, inverse: Some(inverse), mask: None });
                    }
                }
                Node::Group { nodes, opacity, mask } => {
                    let mut ops = Vec::new();
                    self.nodes(nodes, m, clip, &mut ops);
                    let Some(bounds) = union(&ops) else { continue };
                    let mask = mask.as_ref().and_then(|(nodes, luminance)| {
                        let mut ops = Vec::new();
                        self.nodes(nodes, m, clip, &mut ops);
                        (!covers(&ops, &bounds)).then(|| Mask { layers: vec![(ops, Composite::Add)], luminance: *luminance })
                    });
                    if *opacity >= 1.0 && mask.is_none() {
                        out.extend(ops);
                    } else {
                        add(bounds, OpKind::Layer { ops, opacity: *opacity, inverse: None, mask });
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, runs: &[Run], at: (f32, f32), turn: Turn, size: f32, color: Color, m: &Matrix, clip: &Rect) -> Option<(Rect, Vec<(u32, i32, i32)>)> {
        // Obrócony wiersz liczymy przed obrotem, a na ekran przenosimy dopiero gotowe obrazy glifów.
        let (x, y) = turn.point(at);
        let (px, py) = turn.inverse().point((x * m[0] + m[4], y * m[3] + m[5]));
        let (py, size) = (py.round(), size * m[0]);
        if turn == Turn::default() && (py + size * 2.0 < clip.y0 || py - size * 2.0 > clip.y1) {
            return None;
        }
        // Cztery położenia w obrębie piksela wystarczają, by odstępy wyglądały równo.
        let quarter = |x: f32| {
            let q = (x * 4.0).round() as i32;
            (q.div_euclid(4), q.rem_euclid(4) as u8)
        };
        let mut out = Vec::new();
        let mut b = Rect { x0: f32::MAX, y0: f32::MAX, x1: f32::MIN, y1: f32::MIN };
        for r in runs {
            for g in r.glyphs.iter().filter(|g| g.id != u16::MAX) {
                let gx = px + g.x * m[0];
                let (rect, i) = if r.face.upright {
                    // Znak stoi prosto, więc obraca się tylko jego położenie.
                    let (gx, gy) = turn.point((gx, py + g.y * m[0]));
                    let (whole, sub) = quarter(gx);
                    let Some(i) = self.glyphs.get(self.fonts, r, g.id, size, sub, Turn::default(), color) else { continue };
                    let bm = &self.glyphs.list[i as usize];
                    (((whole + bm.left) as f32, gy.round() - bm.top as f32, bm.width as f32, bm.height as f32), i)
                } else {
                    let (whole, sub) = quarter(gx);
                    let Some(i) = self.glyphs.get(self.fonts, r, g.id, size, sub, turn, color) else { continue };
                    let bm = &self.glyphs.list[i as usize];
                    let (w, h) = if turn.swap { (bm.height, bm.width) } else { (bm.width, bm.height) };
                    let gy = py + (g.y * m[0]).round() - bm.top as f32;
                    (turn.rect(((whole + bm.left) as f32, gy, w as f32, h as f32)), i)
                };
                let rect = Rect::from(rect);
                b = Rect { x0: b.x0.min(rect.x0), y0: b.y0.min(rect.y0), x1: b.x1.max(rect.x1), y1: b.y1.max(rect.y1) };
                out.push((i, rect.x0 as i32, rect.y0 as i32));
            }
        }
        (!out.is_empty()).then_some((b, out))
    }
}

/// Czy maska to jeden prostokąt, który zakrywa całe `bounds`. Programy graficzne dodają takie do każdej ikony.
fn covers(mask: &[Op], bounds: &Rect) -> bool {
    let [Op { kind: OpKind::Path { edges, ink: Ink::Flat(0xFFFF_FFFF | 0xFF00_0000), .. }, clip, .. }] = mask else { return false };
    let [a, b] = edges.as_slice() else { return false };
    let b0 = bounds.and(clip);
    let vertical = |e: &[f32; 4]| e[0] == e[2] && e[1].min(e[3]) <= b0.y0 && e[1].max(e[3]) >= b0.y1;
    vertical(a) && vertical(b) && a[0].min(b[0]) <= b0.x0 && a[0].max(b[0]) >= b0.x1
}

fn union(ops: &[Op]) -> Option<Rect> {
    ops.iter().map(|o| o.bounds.and(&o.clip)).reduce(|a, b| Rect { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) })
}

/// Przenosi kształt na ekran i wyrównuje krawędzie do pikseli, żeby były ostre.
/// Układ, w którym maluje się grupę bez obrotu, i przejście do niego z pikseli ekranu. Grupa ma skalę celu,
/// żeby powiększony tekst i krawędzie zostały ostre. `origin` to róg elementu.
fn flatten(base: &Matrix, full: &Matrix, origin: (f32, f32)) -> Option<(Matrix, Matrix)> {
    let turn = mul(full, &invert(base)?);
    // Samo pochylenie nie jest powiększeniem, stąd mniejsza z długości wiersza i kolumny.
    let (a, b) = (turn[0].hypot(turn[1]).min(turn[0].hypot(turn[2])), turn[2].hypot(turn[3]).min(turn[1].hypot(turn[3])));
    // Przy bardzo nierównej skali grupa byłaby wielokrotnie większa niż jej obraz. Pełna krotność nie rusza krawędzi z całych pikseli.
    let k = a.max(b).min(a.min(b) * 4.0);
    let k = if k < 1.2 { 1.0 } else { k.ceil() };
    let flat = mul(&[k, 0.0, 0.0, k, 0.0, 0.0], base);
    // Zarówno w grupie, jak i na ekranie róg elementu trafia na całe piksele, a reszta przesuwa się razem z nim.
    let part = |m: &Matrix| {
        let (x, y) = (m[0] * origin.0 + m[4], m[3] * origin.1 + m[5]);
        (x.round() - x, y.round() - y)
    };
    let (screen, group) = (part(base), part(&flat));
    let m = mul(&mul(&[1.0, 0.0, 0.0, 1.0, screen.0, screen.1], &mul(full, &invert(&flat)?)), &[1.0, 0.0, 0.0, 1.0, -group.0, -group.1]);
    // Błąd zaokrągleń, np. sinusa 180°, rozmyłby krawędzie leżące dokładnie na granicy pikseli.
    let near = |v: f32, by: f32| if (v - v.round()).abs() < by { v.round() } else { v };
    let m = std::array::from_fn(|i| near(m[i], if i < 4 { 1e-6 } else { 2e-3 }));
    Some((flat, invert(&m)?))
}

fn snap(s: &Shape, m: &Matrix) -> Shape {
    let r = &s.rect;
    let edge = |a: f32, b: f32, k: f32, t: f32| {
        let (p, q) = ((a * k + t).round(), (b * k + t).round());
        if b > a && q <= p { (p, p + 1.0) } else { (p, q) }
    };
    let ((x0, x1), (y0, y1)) = (edge(r.x0, r.x1, m[0], m[4]), edge(r.y0, r.y1, m[3], m[5]));
    Shape { rect: Rect { x0, y0, x1, y1 }, radii: s.radii.map(|r| (r.0 * m[0], r.1 * m[3])) }
}

/// Obraz glifu położonego na boku. `left` i `top` zostają sprzed obrotu.
fn rotated(b: Bitmap, turn: Turn) -> Bitmap {
    let (w, h, n) = (b.width as usize, b.height as usize, if b.color { 4 } else { 1 });
    let mut data = Vec::with_capacity(b.data.len());
    for y in 0..w {
        for x in 0..h {
            let (fx, fy) = if turn.side(0) == 1 { (y, h - 1 - x) } else { (w - 1 - y, x) };
            data.extend_from_slice(&b.data[(fy * w + fx) * n..][..n]);
        }
    }
    Bitmap { width: b.height, height: b.width, data, ..b }
}

impl Glyphs {
    fn get(&mut self, fonts: &Fonts, run: &Run, glyph: u16, size: f32, sub: u8, turn: Turn, color: Color) -> Option<u32> {
        let ink = if run.face.tinted { [color.r, color.g, color.b] } else { [0; 3] };
        *self.index.entry((run.face.id, glyph, size.to_bits(), sub | (turn.side(0) as u8) << 2, u32::from_be_bytes([0, ink[0], ink[1], ink[2]]))).or_insert_with(|| {
            let mut b = fonts.rasterize(&run.face, glyph, size, sub as f32 / 4.0, ink).filter(|b| b.width > 0)?;
            if run.face.upright {
                // Położenie znaku w kolumnie to jej góra, a nie linia bazowa.
                b.top -= run.face.standing_base(glyph, size).round() as i32;
            }
            if let Some(d) = run.face.web_data().map(Arc::downgrade)
                && !self.web.iter().any(|w| w.ptr_eq(&d))
            {
                self.web.push(d);
            }
            self.list.push(if turn.swap { rotated(b, turn) } else { b });
            Some(self.list.len() as u32 - 1)
        })
    }

    /// Po zamknięciu strony z własnymi fontami usuwa wszystkie glify. Odtworzenie potrzebnych trwa ułamek klatki.
    fn sweep(&mut self) {
        if self.web.iter().any(|w| w.strong_count() == 0) {
            *self = Glyphs::default();
        }
    }

    pub fn bytes(&self) -> usize {
        self.list.iter().map(|b| b.data.capacity()).sum()
    }
}

// --- Rysowanie ---

/// Prostokątny kawałek obrazu, który wypełnia jeden wątek.
struct Canvas<'a> {
    x: i32,
    y: i32,
    w: usize,
    px: &'a mut [u32],
    coverage: Coverage,
}

fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.47047 * x.abs());
    let v = 1.0 - (0.3480242 * t - 0.0958798 * t * t + 0.7478556 * t * t * t) * (-x * x).exp();
    if x < 0.0 { -v } else { v }
}

impl<'a> Canvas<'a> {
    fn new(x: i32, y: i32, w: usize, px: &'a mut [u32]) -> Self {
        Canvas { x, y, w, px, coverage: Coverage::default() }
    }

    /// Przechodzi po pikselach obszaru. `f` dostaje środek piksela i cel.
    fn each(&mut self, op: &Op, bounds: &Rect, mut f: impl FnMut(f32, f32, f32, &mut u32)) {
        self.rows(op, bounds, |y, x0, row| {
            for (i, px) in row.iter_mut().enumerate() {
                let (cx, cy) = ((x0 + i as i32) as f32 + 0.5, y as f32 + 0.5);
                let k = op.rounded.iter().fold(1.0, |k, s| k * s.coverage(cx, cy));
                if k > 0.0 {
                    f(cx, cy, k, px);
                }
            }
        });
    }

    fn rows(&mut self, op: &Op, bounds: &Rect, mut f: impl FnMut(i32, i32, &mut [u32])) {
        let b = bounds.and(&op.clip);
        if b.is_empty() || self.w == 0 {
            return;
        }
        let h = (self.px.len() / self.w) as i32;
        let (x0, x1) = ((b.x0.floor() as i32).max(self.x), (b.x1.ceil() as i32).min(self.x + self.w as i32));
        let (y0, y1) = ((b.y0.floor() as i32).max(self.y), (b.y1.ceil() as i32).min(self.y + h));
        if x0 >= x1 {
            return;
        }
        for y in y0..y1 {
            let start = (y - self.y) as usize * self.w;
            f(y, x0, &mut self.px[start + (x0 - self.x) as usize..start + (x1 - self.x) as usize]);
        }
    }

    /// Wypełnia kształt kolorem z `color`. Wnętrze idzie szybką drogą bez liczenia pokrycia.
    fn fill(&mut self, op: &Op, shape: &Shape, color: impl Fn(f32, f32) -> u32, flat: Option<u32>) {
        self.rows(op, &shape.rect, |y, x0, row| {
            let cy = y as f32 + 0.5;
            let end = x0 + row.len() as i32;
            let (mut a, mut b) = shape.solid(cy);
            for r in &op.rounded {
                let s = r.solid(cy);
                (a, b) = (a.max(s.0), b.min(s.1));
            }
            let (a, b) = (a.clamp(x0, end), b.clamp(x0, end));
            let (a, b) = if a < b { (a, b) } else { (x0, x0) };
            let edge = |x: i32, px: &mut u32| {
                let cx = x as f32 + 0.5;
                let k = op.rounded.iter().fold(shape.coverage(cx, cy), |k, s| k * s.coverage(cx, cy));
                if k > 0.0 {
                    blend(px, color(cx, cy), k);
                }
            };
            for x in (x0..a).chain(b..end) {
                edge(x, &mut row[(x - x0) as usize]);
            }
            let inside = &mut row[(a - x0) as usize..(b - x0) as usize];
            match flat {
                Some(c) if c >> 24 == 255 => inside.fill(c),
                Some(c) => inside.iter_mut().for_each(|px| over(px, c)),
                None => inside.iter_mut().enumerate().for_each(|(i, px)| over(px, color((a + i as i32) as f32 + 0.5, cy))),
            }
        });
    }

    fn run(&mut self, ops: &[Op], glyphs: &[Bitmap]) {
        let h = (self.px.len() / self.w.max(1)) as f32;
        let own = Rect::new(self.x as f32, self.y as f32, self.w as f32, h);
        for op in ops {
            if op.bounds.and(&op.clip).and(&own).is_empty() {
                continue;
            }
            match &op.kind {
                OpKind::Fill(s, c) => self.fill(op, s, |_, _| *c, Some(*c)),
                OpKind::Gradient { shape, tile, repeat, ramp } => {
                    let color = |x: f32, y: f32| wrap(x - tile.x0, y - tile.y0, tile, *repeat).map_or(0, |(x, y)| ramp.at(x, y));
                    self.fill(op, shape, color, None);
                }
                OpKind::Image { shape, tile, repeat, texture } => {
                    let pixels = match texture {
                        Texture::Ready(p) => p.clone(),
                        Texture::Photo(p, level) => p.get(*level),
                    };
                    let (kx, ky) = (pixels.w as f32 / tile.w(), pixels.h as f32 / tile.h());
                    let exact = (kx - 1.0).abs() < 1e-4 && (ky - 1.0).abs() < 1e-4;
                    let r = shape.rect.and(&op.clip);
                    let whole = r.and(tile) == r && [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.fract() == 0.0);
                    if exact && whole && op.rounded.is_empty() && !shape.rounded() {
                        // Piksel w piksel: kopiujemy całe wiersze.
                        self.rows(op, &r, |y, x0, row| {
                            let start = (y - tile.y0 as i32) as usize * pixels.w as usize + (x0 - tile.x0 as i32) as usize;
                            row.iter_mut().zip(&pixels.data[start..]).for_each(|(px, &c)| over(px, c));
                        });
                        continue;
                    }
                    let color = |x: f32, y: f32| {
                        let Some((x, y)) = wrap(x - tile.x0, y - tile.y0, tile, *repeat) else { return 0 };
                        if exact {
                            return pixels.data[(y as u32).min(pixels.h - 1) as usize * pixels.w as usize + (x as u32).min(pixels.w - 1) as usize];
                        }
                        sample(&pixels.data, pixels.w as i32, pixels.h as i32, x * kx, y * ky, true)
                    };
                    self.fill(op, shape, color, None);
                }
                OpKind::Border { outer, inner, widths, colors, styles } => self.border(op, outer, inner, widths, colors, styles),
                OpKind::Shadow { shape, hole, sigma, color, inset } => {
                    let r = shape.rect;
                    let radius = shape.radii.iter().map(|r| r.0.max(r.1)).fold(0.0, f32::max);
                    let mix = (radius / (2.0 * sigma)).clamp(0.0, 1.0);
                    let k = 1.0 / (sigma * std::f32::consts::SQRT_2);
                    let cov = |x: f32, y: f32| {
                        if *sigma < 0.3 {
                            return shape.coverage(x, y);
                        }
                        let soft = |c: f32, a: f32, b: f32| (erf((c - a) * k) - erf((c - b) * k)) / 2.0;
                        let square = if mix < 1.0 { soft(x, r.x0, r.x1) * soft(y, r.y0, r.y1) } else { 0.0 };
                        let round = if mix > 0.0 { 0.5 - 0.5 * erf(shape.distance(x, y) * k) } else { 0.0 };
                        square + (round - square) * mix
                    };
                    self.each(op, &op.bounds, |x, y, clip, px| {
                        let h = hole.coverage(x, y);
                        let a = if *inset { h * (1.0 - cov(x, y)) } else if h < 1.0 { (1.0 - h) * cov(x, y) } else { 0.0 };
                        blend(px, *color, a * clip);
                    });
                }
                OpKind::Glyphs(list, color) => {
                    for (i, gx, gy) in list {
                        let b = &glyphs[*i as usize];
                        let area = Rect::new(*gx as f32, *gy as f32, b.width as f32, b.height as f32);
                        self.rows(op, &area, |y, x0, row| {
                            let start = (y - gy) as usize * b.width as usize + (x0 - gx) as usize;
                            for (j, px) in row.iter_mut().enumerate() {
                                let k = op.rounded.iter().fold(1.0, |k, s| k * s.coverage((x0 + j as i32) as f32 + 0.5, y as f32 + 0.5));
                                if b.color {
                                    let c = &b.data[(start + j) * 4..][..4];
                                    let c = Color { r: c[0], g: c[1], b: c[2], a: c[3] };
                                    blend(px, scale_px(pack(c), color >> 24), k);
                                } else {
                                    let a = b.data[start + j] as u32;
                                    if a > 0 {
                                        blend(px, scale_px(*color, a), k);
                                    }
                                }
                            }
                        });
                    }
                }
                OpKind::Path { edges, even_odd, crisp, ink } => self.path(op, edges, *even_odd, *crisp, ink),
                OpKind::Layer { ops, opacity, inverse, mask } => {
                    let area = op.bounds.and(&op.clip).and(&own);
                    let source = inverse.map_or(area, |m| map_bounds(&m, &area).grow([1.0; 4]).and(&union(ops).unwrap_or_default().grow([1.0; 4])));
                    if source.is_empty() {
                        continue;
                    }
                    let (x, y) = (source.x0.floor() as i32, source.y0.floor() as i32);
                    let (w, h) = ((source.x1.ceil() as i32 - x) as usize, (source.y1.ceil() as i32 - y) as usize);
                    let mut data = vec![0u32; w * h];
                    Canvas::new(x, y, w, &mut data).run(ops, glyphs);
                    if let Some(mask) = mask {
                        let mask = mask.alpha(x, y, w, h, glyphs);
                        data.iter_mut().zip(mask).for_each(|(px, a)| *px = scale_px(*px, a));
                    }
                    self.each(op, &area, |cx, cy, clip, px| {
                        let c = match inverse {
                            None => data[(cy as i32 - y) as usize * w + (cx as i32 - x) as usize],
                            Some(m) => sample(&data, w as i32, h as i32, m[0] * cx + m[2] * cy + m[4] - x as f32, m[1] * cx + m[3] * cy + m[5] - y as f32, false),
                        };
                        blend(px, c, clip * opacity);
                    });
                }
            }
        }
    }

    fn path(&mut self, op: &Op, edges: &[[f32; 4]], even_odd: bool, crisp: bool, ink: &Ink) {
        let mut coverage = std::mem::take(&mut self.coverage);
        let mut top = None;
        let area = op.bounds.and(&op.clip);
        let bottom = (self.y as f32 + (self.px.len() / self.w.max(1)) as f32).min(area.y1.ceil());
        self.rows(op, &area, |y, x0, row| {
            // Pokrycie liczymy przy pierwszym wierszu, bo dopiero on zna widoczny obszar.
            let first = *top.get_or_insert_with(|| {
                coverage.draw(edges, (x0, y), row.len(), (bottom as i32 - y).max(1) as usize);
                y
            });
            coverage.row((y - first) as usize, even_odd, crisp, |range, k| {
                let start = x0 + range.start as i32;
                let color = |i: usize| match ink {
                    Ink::Flat(c) => *c,
                    Ink::Ramp(ramp, opacity, m) => {
                        let (x, y) = apply(m, ((start + i as i32) as f32 + 0.5, y as f32 + 0.5));
                        scale_px(ramp.at(x, y), *opacity)
                    }
                };
                let px = &mut row[range];
                match ink {
                    Ink::Flat(c) if op.rounded.is_empty() => {
                        let c = scale_px(*c, k);
                        if c >> 24 == 255 { px.fill(c) } else { px.iter_mut().for_each(|px| over(px, c)) }
                    }
                    _ if op.rounded.is_empty() => px.iter_mut().enumerate().for_each(|(i, px)| over(px, scale_px(color(i), k))),
                    _ => px.iter_mut().enumerate().for_each(|(i, px)| {
                        let (cx, cy) = ((start + i as i32) as f32 + 0.5, y as f32 + 0.5);
                        blend(px, color(i), op.rounded.iter().fold(k as f32 / 255.0, |k, s| k * s.coverage(cx, cy)));
                    }),
                }
            });
        });
        self.coverage = coverage;
    }

    fn border(&mut self, op: &Op, outer: &Shape, inner: &Shape, w: &[f32; 4], colors: &[u32; 4], styles: &[BorderStyle; 4]) {
        let r = outer.rect;
        let raised = colors.map(shades);
        let color = |x: f32, y: f32| {
            // Strona, do której należy piksel. Rogi dzieli przekątna.
            let d = [y - r.y0, r.x1 - x, r.y1 - y, x - r.x0];
            let side = (0..4).filter(|&i| w[i] > 0.0).min_by(|&a, &b| (d[a] / w[a]).total_cmp(&(d[b] / w[b]))).unwrap_or(0);
            let (c, width) = (colors[side], w[side]);
            let depth = d[side] / width;
            let (along, length) = if side % 2 == 0 { (x - r.x0, r.w()) } else { (y - r.y0, r.h()) };
            match styles[side] {
                BorderStyle::Dashed | BorderStyle::Dotted => {
                    let dotted = styles[side] == BorderStyle::Dotted;
                    let dash = if dotted { width } else if width >= 3.0 { width * 2.0 } else { width * 3.0 };
                    let gap = if dotted || width < 3.0 { dash } else { width };
                    // Odstępy dopasowujemy tak, by na obu końcach była kreska.
                    let n = ((length - dash) / (dash + gap)).round().max(1.0);
                    let period = (length - dash) / n;
                    let at = along.rem_euclid(period);
                    if dotted && width >= 3.0 {
                        let k = (0.5 - ((at - width / 2.0).hypot(d[side] - width / 2.0) - width / 2.0)).clamp(0.0, 1.0);
                        scale_px(c, (k * 255.0) as u32)
                    } else if at < dash { c } else { 0 }
                }
                BorderStyle::Double if width >= 3.0 && (1.0 / 3.0..2.0 / 3.0).contains(&depth) => 0,
                BorderStyle::Inset => raised[side][(side == 0 || side == 3) as usize],
                BorderStyle::Outset => raised[side][(side == 1 || side == 2) as usize],
                BorderStyle::Groove => raised[side][((side == 0 || side == 3) == (depth < 0.5)) as usize],
                BorderStyle::Ridge => raised[side][((side == 0 || side == 3) != (depth < 0.5)) as usize],
                _ => c,
            }
        };
        let mut ring = |bounds: Rect| {
            self.each(op, &bounds, |x, y, clip, px| {
                let k = outer.coverage(x, y) * (1.0 - inner.coverage(x, y));
                if k > 0.0 {
                    blend(px, color(x, y), k * clip);
                }
            });
        };
        // Tylko cztery pasy przy krawędziach, bez pustego środka.
        let q = &outer.radii;
        let i = inner.rect;
        let top = i.y0.max(r.y0 + q[0].1.max(q[1].1)).ceil().min(r.y1);
        let bottom = i.y1.min(r.y1 - q[2].1.max(q[3].1)).floor().max(top);
        ring(Rect { y1: top, ..r });
        ring(Rect { y0: bottom, ..r });
        ring(Rect { x1: i.x0, y0: top, y1: bottom, ..r });
        ring(Rect { x0: i.x1.max(i.x0), y0: top, y1: bottom, ..r });
    }
}

impl Mask {
    /// Przezroczystość maski w obszarze, w skali do 255.
    fn alpha(&self, x: i32, y: i32, w: usize, h: usize, glyphs: &[Bitmap]) -> Vec<u32> {
        let mut total: Option<Vec<u32>> = None;
        for (ops, how) in self.layers.iter().rev() {
            let mut data = vec![0u32; w * h];
            Canvas::new(x, y, w, &mut data).run(ops, glyphs);
            for px in &mut data {
                let c = *px;
                // Kolor jest już przemnożony przez alfę, więc jasność także.
                *px = if self.luminance { ((c >> 16 & 255) * 54 + (c >> 8 & 255) * 183 + (c & 255) * 19 + 128) >> 8 } else { c >> 24 };
            }
            if let Some(below) = &total {
                let part = |a: u32, b: u32| (a * b + 127) / 255;
                for (a, &b) in data.iter_mut().zip(below) {
                    *a = match how {
                        Composite::Add => *a + part(b, 255 - *a),
                        Composite::Subtract => part(*a, 255 - b),
                        Composite::Intersect => part(*a, b),
                        Composite::Exclude => part(*a, 255 - b) + part(b, 255 - *a),
                    };
                }
            }
            total = Some(data);
        }
        total.unwrap_or_else(|| vec![0; w * h])
    }
}

/// Położenie w kafelku albo `None` poza niepowtarzanym obrazem.
fn wrap(x: f32, y: f32, tile: &Rect, repeat: (bool, bool)) -> Option<(f32, f32)> {
    let one = |v: f32, size: f32, repeat: bool| if (0.0..size).contains(&v) { Some(v) } else { repeat.then(|| v.rem_euclid(size)) };
    Some((one(x, tile.w(), repeat.0)?, one(y, tile.h(), repeat.1)?))
}

/// Próbkowanie dwuliniowe. Poza obrazem jest kolor brzegu albo przezroczystość.
fn sample(data: &[u32], w: i32, h: i32, x: f32, y: f32, extend: bool) -> u32 {
    let (x, y) = (x - 0.5, y - 0.5);
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (((x - ix as f32) * 255.0) as u32, ((y - iy as f32) * 255.0) as u32);
    let at = |x: i32, y: i32| {
        if extend || (0..w).contains(&x) && (0..h).contains(&y) { data[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize] } else { 0 }
    };
    let lerp = |a: u32, b: u32, t: u32| scale_px(a, 255 - t) + scale_px(b, t);
    lerp(lerp(at(ix, iy), at(ix + 1, iy), fx), lerp(at(ix, iy + 1), at(ix + 1, iy + 1), fx), fy)
}

/// Prostokąt powiększony z każdej strony o `k` swoich rozmiarów.
fn around(r: &Rect, k: f32) -> Rect {
    if k == 0.0 { *r } else { r.grow([k * r.h(), k * r.w(), k * r.h(), k * r.w()]) }
}

/// Rysuje widoczną część strony do `frame`. Oddaje obrazy z okna i jego okolicy.
pub fn render(list: &List, tree: &Tree, fonts: &Fonts, glyphs: &mut Glyphs, view: View, frame: &mut Frame) -> Vec<Seen> {
    glyphs.sweep();
    let k = view.scale;
    let screen = [k, 0.0, 0.0, k, 0.0, 0.0];
    let page = [k, 0.0, 0.0, k, -(view.scroll.0 * k).round(), -(view.scroll.1 * k).round()];
    let visible = Rect::new(0.0, 0.0, frame.w as f32, frame.h as f32);
    let area = visible.w() * visible.h();
    glyphs.scenes.iter_mut().for_each(|d| d.used = false);
    let mut lower = Lower { list, tree, fonts, glyphs, seen: Vec::new(), screen, view, area };
    let ops = lower.lower(0..list.items.len(), &page, &std::array::from_fn(|i| around(&visible, i as f32)));
    let seen = lower.seen;
    glyphs.scenes.retain(|d| d.used);
    frame.px.resize(frame.w * frame.h, 0);
    paint(&ops, &glyphs.list, pack(list.background), frame.w, &mut frame.px);
    seen
}

/// Wypełnia obraz o szerokości `w` poleceniami. Pasy powstają równolegle.
fn paint(ops: &[Op], glyphs: &[Bitmap], background: u32, w: usize, px: &mut [u32]) {
    let bands = Mutex::new(px.chunks_mut((w * BAND).max(1)).enumerate());
    let work = || {
        loop {
            let Some((i, px)) = bands.lock().unwrap().next() else { break };
            px.fill(background);
            Canvas::new(0, (i * BAND) as i32, w, px).run(ops, glyphs);
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(6);
    std::thread::scope(|s| {
        (1..threads).for_each(|_| drop(s.spawn(work)));
        work();
    });
}
