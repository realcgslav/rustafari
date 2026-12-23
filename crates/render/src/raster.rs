//! Rysowanie na procesorze. Lista zamienia się w polecenia w pikselach ekranu, a pasy obrazu powstają równolegle.

use crate::{
    Pixels,
    list::{Draw, List, Matrix, invert, mul},
    shape::{Rect, Shape},
};
use rf_css::{
    Color, Len,
    style::{BorderStyle, Gradient, GradientKind, RadialSize},
};
use rf_layout::{Frag, Id, Tree, x_at};
use rf_text::{Bitmap, Fonts, Run};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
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
}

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

/// Obrazy glifów wspólne dla kolejnych klatek.
#[derive(Default)]
pub struct Glyphs {
    index: HashMap<(u32, u16, u32, u8), Option<u32>>,
    list: Vec<Bitmap>,
}

const BAND: usize = 64;

// --- Piksele ---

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
    Image { shape: Shape, tile: Rect, repeat: (bool, bool), pixels: Arc<Pixels> },
    Glyphs(Vec<(u32, i32, i32)>, u32),
    /// Grupa z przezroczystością lub obrotem. `inverse` prowadzi z ekranu do układu grupy.
    Layer { ops: Vec<Op>, opacity: f32, inverse: Option<Matrix> },
}

struct Ramp {
    kind: RampKind,
    repeating: bool,
    table: Vec<u32>,
}

enum RampKind {
    /// Współczynniki `t = x*a + y*b + c` względem kafelka.
    Linear(f32, f32, f32),
    Radial(f32, f32, f32, f32),
    Conic(f32, f32, f32),
}

impl Ramp {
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
            return Ramp { kind, repeating: false, table: vec![0] };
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
        let stops: Vec<(f32, [f32; 4])> = pos
            .iter()
            .zip(&g.stops)
            .map(|(p, s)| {
                let c = s.0.resolve(current);
                let a = c.a as f32 / 255.0;
                (p.unwrap(), [c.r as f32 * a, c.g as f32 * a, c.b as f32 * a, c.a as f32])
            })
            .collect();
        let (first, last) = (stops[0].0, stops[n - 1].0);
        // Tabela obejmuje zakres od pierwszego do ostatniego punktu, więc ostre przejścia zostają ostre.
        let span = (last - first).max(1e-6);
        const N: usize = 1024;
        let table = (0..N)
            .map(|k| {
                let t = first + span * k as f32 / (N - 1) as f32;
                let j = stops.partition_point(|s| s.0 <= t).clamp(1, n.max(2) - 1);
                let (a, b) = (&stops[j - 1], &stops[j.min(n - 1)]);
                let f = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { 1.0 };
                let c: [u32; 4] = std::array::from_fn(|i| (a.1[i] + (b.1[i] - a.1[i]) * f + 0.5) as u32);
                c[3] << 24 | c[0] << 16 | c[1] << 8 | c[2]
            })
            .collect();
        let norm = |c: f32| c / span;
        let kind = match kind {
            RampKind::Linear(a, b, c) => RampKind::Linear(norm(a), norm(b), norm(c - first)),
            RampKind::Radial(cx, cy, rx, ry) if first == 0.0 => RampKind::Radial(cx, cy, rx * span, ry * span),
            k => k,
        };
        Ramp { kind, repeating: g.repeating, table }
    }

    fn at(&self, x: f32, y: f32) -> u32 {
        let t = match self.kind {
            RampKind::Linear(a, b, c) => x * a + y * b + c,
            RampKind::Radial(cx, cy, rx, ry) => ((x - cx) / rx).hypot((y - cy) / ry),
            RampKind::Conic(cx, cy, from) => ((x - cx).atan2(cy - y) / std::f32::consts::TAU - from).rem_euclid(1.0),
        };
        let t = if self.repeating { t.rem_euclid(1.0) } else { t.clamp(0.0, 1.0) };
        self.table[(t * (self.table.len() - 1) as f32 + 0.5) as usize]
    }
}

struct Lower<'a> {
    list: &'a List,
    tree: &'a Tree,
    fonts: &'a Fonts,
    glyphs: &'a mut Glyphs,
    halves: HashMap<*const Pixels, Vec<Arc<Pixels>>>,
    screen: Matrix,
    view: View<'a>,
}

fn moved(m: &Matrix, (x, y): (f32, f32)) -> Matrix {
    let mut m = *m;
    // Przesunięcie o całe piksele, żeby przewijany tekst nie zmieniał kształtu.
    (m[4], m[5]) = (m[4] + (x * m[0]).round(), m[5] + (y * m[3]).round());
    m
}

fn map_bounds(m: &Matrix, r: &Rect) -> Rect {
    let p = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
    let c = [p(r.x0, r.y0), p(r.x1, r.y0), p(r.x0, r.y1), p(r.x1, r.y1)];
    let f = |g: fn(f32, f32) -> f32, i: f32| (c.iter().map(|p| p.0).fold(i, g), c.iter().map(|p| p.1).fold(i, g));
    let (lo, hi) = (f(f32::min, f32::MAX), f(f32::max, f32::MIN));
    Rect { x0: lo.0, y0: lo.1, x1: hi.0, y1: hi.1 }
}

impl Lower<'_> {
    /// Zamienia polecenia `range` na piksele ekranu. `m` zawiera tylko skalę i przesunięcie.
    fn lower(&mut self, range: std::ops::Range<usize>, m: &Matrix, visible: &Rect) -> Vec<Op> {
        let list = self.list;
        let mut out = Vec::new();
        let mut last_clip: Option<(u32, Rect, Vec<Shape>, Matrix)> = None;
        let mut i = range.start;
        while i < range.end {
            let item = &list.items[i];
            let at = i;
            i = if let Draw::Layer { end, .. } = item.draw { end } else { i + 1 };
            if last_clip.as_ref().is_none_or(|c| c.0 != item.clip) {
                let (mut rect, mut rounded, mut c) = (*visible, Vec::new(), item.clip);
                while c != 0 {
                    let clip = &list.clips[c as usize];
                    let s = snap(&clip.shape, &moved(m, list.clips[clip.parent as usize].total));
                    rect = rect.and(&s.rect);
                    if s.rounded() {
                        rounded.push(s);
                    }
                    c = clip.parent;
                }
                last_clip = Some((item.clip, rect, rounded, moved(m, list.clips[item.clip as usize].total)));
            }
            let (_, clip, rounded, m) = last_clip.as_ref().unwrap();
            if clip.is_empty() {
                continue;
            }
            let clip = *clip;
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
                Draw::Image { shape, tile, repeat, pixels } => {
                    let (shape, tile) = (snap(shape, m), snap(&(*tile).into(), m).rect);
                    if !shape.rect.and(&clip).is_empty() && !tile.is_empty() {
                        let pixels = self.fitting(pixels, tile.w(), tile.h());
                        add(shape.rect, OpKind::Image { shape, tile, repeat: *repeat, pixels });
                    }
                }
                Draw::Text { owner, line, frag, color, dx, dy } => {
                    let l = &self.tree.boxes[*owner].lines[*line as usize];
                    let Frag::Text { owner, x, y, w, runs } = &l.frags[*frag as usize] else { continue };
                    if (*dx, *dy) == (0.0, 0.0) {
                        for (rect, color) in self.marked(*owner, *w, runs) {
                            let s = snap(&Rect::new(x + rect.0, l.y, rect.1, l.h).into(), m);
                            add(s.rect, OpKind::Fill(s, pack(color)));
                        }
                    }
                    let size = self.tree.boxes[*owner].style.font_size;
                    if let Some((bounds, g)) = self.text(runs, (x + dx, y + dy), size, m, &clip) {
                        add(bounds, OpKind::Glyphs(g, pack(*color)));
                    }
                }
                Draw::Caret(id) => {
                    if let Some((_, r)) = self.view.caret.filter(|c| c.0 == *id) {
                        let mut s = snap(&r.into(), m);
                        s.rect.x1 = s.rect.x0 + m[0].round().max(1.0);
                        // Kursor na samym końcu pola nie może zniknąć za jego krawędzią.
                        let out = (s.rect.x1 - clip.x1).max(0.0);
                        (s.rect.x0, s.rect.x1) = (s.rect.x0 - out, s.rect.x1 - out);
                        add(s.rect, OpKind::Fill(s, pack(self.tree.boxes[*id].style.color)));
                    }
                }
                Draw::Glyphs { x, y, size, color, runs } => {
                    if let Some((bounds, g)) = self.text(runs, (*x, *y), *size, m, &clip) {
                        add(bounds, OpKind::Glyphs(g, pack(*color)));
                    }
                }
                Draw::Layer { end, opacity, matrix, fixed } => {
                    let base = if *fixed { self.screen } else { *m };
                    let full = mul(&base, matrix);
                    let simple = full[1] == 0.0 && full[2] == 0.0 && full[0] > 0.0 && full[0] == full[3];
                    if *opacity <= 0.0 {
                        continue;
                    }
                    if simple {
                        let ops = self.lower(at + 1..*end, &full, &clip);
                        if *opacity >= 1.0 && rounded.is_empty() {
                            out.extend(ops);
                        } else if let Some(bounds) = union(&ops) {
                            add(bounds, OpKind::Layer { ops, opacity: *opacity, inverse: None });
                        }
                    } else if let Some(inverse) = invert(&mul(&full, &invert(&base).unwrap_or(crate::list::IDENTITY))) {
                        // Grupę rysujemy bez obrotu, a potem próbkujemy.
                        let source = map_bounds(&inverse, &clip);
                        let ops = self.lower(at + 1..*end, &base, &source);
                        if let Some(b) = union(&ops) {
                            let forward = invert(&inverse).unwrap();
                            add(map_bounds(&forward, &b), OpKind::Layer { ops, opacity: *opacity, inverse: Some(inverse) });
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

    fn text(&mut self, runs: &[Run], (x, y): (f32, f32), size: f32, m: &Matrix, clip: &Rect) -> Option<(Rect, Vec<(u32, i32, i32)>)> {
        let (px, py, size) = (x * m[0] + m[4], (y * m[3] + m[5]).round(), size * m[0]);
        if py + size * 2.0 < clip.y0 || py - size * 2.0 > clip.y1 {
            return None;
        }
        let mut out = Vec::new();
        let mut b = Rect { x0: f32::MAX, y0: f32::MAX, x1: f32::MIN, y1: f32::MIN };
        for r in runs {
            for g in r.glyphs.iter().filter(|g| g.id != u16::MAX) {
                let gx = px + g.x * m[0];
                // Cztery położenia w obrębie piksela wystarczają, by odstępy wyglądały równo.
                let q = (gx * 4.0).round() as i32;
                let (whole, sub) = (q.div_euclid(4), q.rem_euclid(4) as u8);
                let Some(i) = self.glyphs.get(self.fonts, r, g.id, size, sub) else { continue };
                let bm = &self.glyphs.list[i as usize];
                let (gx, gy) = (whole + bm.left, py as i32 - (g.y * m[0]).round() as i32 - bm.top);
                b = Rect { x0: b.x0.min(gx as f32), y0: b.y0.min(gy as f32), x1: b.x1.max((gx + bm.width as i32) as f32), y1: b.y1.max((gy + bm.height as i32) as f32) };
                out.push((i, gx, gy));
            }
        }
        (!out.is_empty()).then_some((b, out))
    }

    /// Obraz zmniejszony potęgą dwójki, żeby mocne pomniejszenie nie gubiło szczegółów.
    fn fitting(&mut self, p: &Arc<Pixels>, w: f32, h: f32) -> Arc<Pixels> {
        let levels = self.halves.entry(Arc::as_ptr(p)).or_insert_with(|| vec![p.clone()]);
        let mut i = 0;
        while levels[i].w as f32 >= w * 2.0 && levels[i].h as f32 >= h * 2.0 && levels[i].w > 1 && levels[i].h > 1 {
            if i + 1 == levels.len() {
                let next = Arc::new(half(&levels[i]));
                levels.push(next);
            }
            i += 1;
        }
        levels[i].clone()
    }
}

fn half(p: &Pixels) -> Pixels {
    let (w, h) = (p.w / 2, p.h / 2);
    let at = |x: u32, y: u32| p.data[(y * p.w + x) as usize];
    let data = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x * 2, y * 2)))
        .map(|(x, y)| {
            let q = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
            [0, 8, 16, 24].iter().map(|s| ((q.iter().map(|c| c >> s & 255).sum::<u32>() + 2) / 4) << s).sum()
        })
        .collect();
    Pixels { w, h, data }
}

fn union(ops: &[Op]) -> Option<Rect> {
    ops.iter().map(|o| o.bounds.and(&o.clip)).reduce(|a, b| Rect { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) })
}

/// Przenosi kształt na ekran i wyrównuje krawędzie do pikseli, żeby były ostre.
fn snap(s: &Shape, m: &Matrix) -> Shape {
    let r = &s.rect;
    let edge = |a: f32, b: f32, k: f32, t: f32| {
        let (p, q) = ((a * k + t).round(), (b * k + t).round());
        if b > a && q <= p { (p, p + 1.0) } else { (p, q) }
    };
    let ((x0, x1), (y0, y1)) = (edge(r.x0, r.x1, m[0], m[4]), edge(r.y0, r.y1, m[3], m[5]));
    Shape { rect: Rect { x0, y0, x1, y1 }, radii: s.radii.map(|r| (r.0 * m[0], r.1 * m[3])) }
}

impl Glyphs {
    fn get(&mut self, fonts: &Fonts, run: &Run, glyph: u16, size: f32, sub: u8) -> Option<u32> {
        *self.index.entry((run.face.id, glyph, size.to_bits(), sub)).or_insert_with(|| {
            let b = fonts.rasterize(&run.face, glyph, size, sub as f32 / 4.0).filter(|b| b.width > 0)?;
            self.list.push(b);
            Some(self.list.len() as u32 - 1)
        })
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
}

fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.47047 * x.abs());
    let v = 1.0 - (0.3480242 * t - 0.0958798 * t * t + 0.7478556 * t * t * t) * (-x * x).exp();
    if x < 0.0 { -v } else { v }
}

impl Canvas<'_> {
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

    fn run(&mut self, ops: &[Op], glyphs: &Glyphs) {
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
                OpKind::Image { shape, tile, repeat, pixels } => {
                    let (kx, ky) = (pixels.w as f32 / tile.w(), pixels.h as f32 / tile.h());
                    let exact = (kx - 1.0).abs() < 1e-4 && (ky - 1.0).abs() < 1e-4;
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
                        let b = &glyphs.list[*i as usize];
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
                OpKind::Layer { ops, opacity, inverse } => {
                    let area = op.bounds.and(&op.clip).and(&own);
                    let source = inverse.map_or(area, |m| map_bounds(&m, &area).grow([1.0; 4]).and(&union(ops).unwrap_or_default().grow([1.0; 4])));
                    if source.is_empty() {
                        continue;
                    }
                    let (x, y) = (source.x0.floor() as i32, source.y0.floor() as i32);
                    let (w, h) = ((source.x1.ceil() as i32 - x) as usize, (source.y1.ceil() as i32 - y) as usize);
                    let mut data = vec![0u32; w * h];
                    Canvas { x, y, w, px: &mut data }.run(ops, glyphs);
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

    fn border(&mut self, op: &Op, outer: &Shape, inner: &Shape, w: &[f32; 4], colors: &[u32; 4], styles: &[BorderStyle; 4]) {
        let r = outer.rect;
        let shade = |c: u32, dark: bool| if dark { scale_px(c, 170) & 0x00FF_FFFF | c & 0xFF00_0000 } else { c };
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
                BorderStyle::Inset => shade(c, side == 0 || side == 3),
                BorderStyle::Outset => shade(c, side == 1 || side == 2),
                BorderStyle::Groove => shade(c, (side == 0 || side == 3) == (depth < 0.5)),
                BorderStyle::Ridge => shade(c, (side == 0 || side == 3) != (depth < 0.5)),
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

/// Rysuje widoczną część strony do `frame`.
pub fn render(list: &List, tree: &Tree, fonts: &Fonts, glyphs: &mut Glyphs, view: View, frame: &mut Frame) {
    let k = view.scale;
    let screen = [k, 0.0, 0.0, k, 0.0, 0.0];
    let page = [k, 0.0, 0.0, k, -(view.scroll.0 * k).round(), -(view.scroll.1 * k).round()];
    let visible = Rect::new(0.0, 0.0, frame.w as f32, frame.h as f32);
    let mut l = Lower { list, tree, fonts, glyphs, halves: HashMap::new(), screen, view };
    let ops = l.lower(0..list.items.len(), &page, &visible);
    let glyphs = &*glyphs;
    frame.px.resize(frame.w * frame.h, 0);
    let background = pack(list.background);
    let w = frame.w;
    let bands = Mutex::new(frame.px.chunks_mut((w * BAND).max(1)).enumerate());
    let work = || {
        loop {
            let Some((i, px)) = bands.lock().unwrap().next() else { break };
            px.fill(background);
            Canvas { x: 0, y: (i * BAND) as i32, w, px }.run(&ops, glyphs);
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(6);
    std::thread::scope(|s| {
        (1..threads).for_each(|_| drop(s.spawn(work)));
        work();
    });
}
