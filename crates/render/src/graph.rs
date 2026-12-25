//! Filtry SVG: kroki, z których każdy czyta obraz elementu albo wyniki wcześniejszych kroków.

use crate::{
    effect::{Edge, Flat, Pixel, bare, blended, laden, matrix, rows},
    list::Matrix,
    raster::invert,
    path::apply,
    scene::Node,
    shape::Rect,
};
use rf_css::{
    Color,
    color::{to_gamma, to_linear},
    style::Blend,
};
use std::{
    rc::Rc,
    sync::{Arc, LazyLock},
};

type Rgba = [f32; 4];
type Deep = Flat<u64>;

/// Filtr razem z obrazami z `<feImage>`, które zamieniają się w piksele dopiero w skali ekranu.
#[derive(Clone)]
pub struct Program {
    pub graph: Arc<Graph>,
    pub images: Rc<[Vec<Node>]>,
    /// Czy z wyniku da się odczytać coś, co ma zostać ukryte przed stroną, np. kolor odwiedzonego odnośnika.
    pub tainted: bool,
}

/// Miary są w układzie elementu, którego dotyczy filtr.
#[derive(PartialEq, Debug)]
pub struct Graph {
    pub region: Rect,
    /// Wynikiem filtra jest ostatni krok.
    pub steps: Vec<Step>,
}

#[derive(PartialEq, Debug)]
pub struct Step {
    pub kind: Kind,
    pub inputs: Vec<Input>,
    /// Poza tym obszarem wynik jest przezroczysty.
    pub area: Rect,
    /// Czy kolory są proporcjonalne do światła, a nie zapisane w sRGB.
    pub linear: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Input {
    Source,
    /// Sam kształt elementu, w czerni.
    Alpha,
    Step(usize),
}

#[derive(PartialEq, Debug)]
pub enum Kind {
    Flood(Color),
    /// Kolejne wejścia, jedno na drugim.
    Merge,
    Blend(Blend),
    Composite(Compose),
    Matrix([[f32; 5]; 4]),
    Transfer([Curve; 4]),
    Blur(f32, f32),
    Offset(f32, f32),
    Morphology { x: f32, y: f32, dilate: bool },
    Convolve(Box<Kernel>),
    /// Przesunięcie w poziomie i w pionie bierze z podanych składowych drugiego wejścia.
    Displace { scale: f32, by: [usize; 2] },
    Light(Box<Lamp>),
    Noise(Box<Noise>),
    Tile,
    Image(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Compose {
    Over,
    In,
    Out,
    Atop,
    Xor,
    Lighter,
    Arithmetic(f32, f32, f32, f32),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Curve {
    Same,
    /// Łamana przez punkty rozłożone równo od 0 do 1.
    Table(Vec<f32>),
    Steps(Vec<f32>),
    Linear(f32, f32),
    /// Mnożnik, wykładnik i wyraz wolny.
    Gamma(f32, f32, f32),
}

#[derive(PartialEq, Debug)]
pub struct Kernel {
    pub size: (usize, usize),
    /// Współczynniki po podzieleniu, w kolejności z atrybutu.
    pub values: Vec<f32>,
    pub target: (usize, usize),
    pub bias: f32,
    pub border: Border,
    /// Czy zmienia same kolory.
    pub keep_alpha: bool,
}

/// Co leży poza krawędzią obrazu w `<feConvolveMatrix>`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Border {
    Duplicate,
    Wrap,
    None,
}

#[derive(PartialEq, Debug)]
pub struct Lamp {
    pub color: Color,
    /// Wysokość, na którą wznosi się nieprzezroczysty piksel.
    pub height: f32,
    pub strength: f32,
    /// Wykładnik połysku. Bez niego światło jest rozproszone.
    pub shine: Option<f32>,
    pub source: Source,
}

type Point = [f32; 3];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    /// Kierunek do światła.
    Distant(Point),
    Point(Point),
    /// Położenie, cel, wykładnik skupienia i cosinus kąta stożka.
    Spot { at: Point, to: Point, focus: f32, cone: f32 },
}

#[derive(PartialEq, Debug)]
pub struct Noise {
    pub frequency: (f32, f32),
    pub octaves: u32,
    pub seed: i32,
    pub fractal: bool,
    pub stitch: bool,
}

impl Compose {
    fn mix(self, s: Rgba, d: Rgba) -> Rgba {
        let part = |fs: f32, fd: f32| std::array::from_fn(|i| s[i] * fs + d[i] * fd);
        match self {
            Compose::Over => part(1.0, 1.0 - s[3]),
            Compose::In => part(d[3], 0.0),
            Compose::Out => part(1.0 - d[3], 0.0),
            Compose::Atop => part(d[3], 1.0 - s[3]),
            Compose::Xor => part(1.0 - d[3], 1.0 - s[3]),
            Compose::Lighter => part(1.0, 1.0),
            Compose::Arithmetic(a, b, c, e) => {
                let [r, g, bl, alpha] = std::array::from_fn(|i| (a * s[i] * d[i] + b * s[i] + c * d[i] + e).clamp(0.0, 1.0));
                // Kolor przemnożony przez alfę nie może być od niej jaśniejszy.
                [r.min(alpha), g.min(alpha), bl.min(alpha), alpha]
            }
        }
    }
}

impl Curve {
    fn at(&self, v: f32) -> f32 {
        match self {
            Curve::Same => v,
            Curve::Table(t) => {
                let x = v * (t.len() - 1) as f32;
                let i = (x as usize).min(t.len() - 1);
                let next = t[(i + 1).min(t.len() - 1)];
                t[i] + (next - t[i]) * (x - i as f32)
            }
            Curve::Steps(t) => t[((v * t.len() as f32) as usize).min(t.len() - 1)],
            Curve::Linear(a, b) => a * v + b,
            Curve::Gamma(a, e, b) => a * v.powf(*e) + b,
        }
    }
}

// --- Kolory ---

/// Składowa sRGB na 16-bitową proporcjonalną do światła.
static LINEAR: LazyLock<Vec<u16>> = LazyLock::new(|| (0..256).map(|v| (to_linear(v as f32 / 255.0) * 65535.0 + 0.5) as u16).collect());

/// Odwrotność [`LINEAR`]. Tyle wpisów daje błąd mniejszy niż ćwierć odcienia.
const FINE: u32 = 16383;
static ENCODED: LazyLock<Vec<u8>> = LazyLock::new(|| (0..=FINE).map(|v| (to_gamma(v as f32 / FINE as f32) * 255.0 + 0.5) as u8).collect());

fn deepen(px: u32, linear: bool) -> u64 {
    let [r, g, b, a] = px.split();
    if a == 0 {
        return 0;
    }
    let one = |c: u32| {
        let c = ((c * 255 + a / 2) / a).min(255);
        (if linear { LINEAR[c as usize] as u32 } else { c * 257 }) * a / 255
    };
    u64::join([one(r), one(g), one(b), a * 257])
}

fn flatten(px: u64, linear: bool) -> u32 {
    let [r, g, b, a] = px.split();
    let alpha = (a + 128) / 257;
    if alpha == 0 {
        return 0;
    }
    let one = |c: u32| {
        let c = if linear {
            ENCODED[((c * FINE + a / 2) / a).min(FINE) as usize] as u32
        } else {
            ((c as u64 * 255 + a as u64 / 2) / a as u64).min(255) as u32
        };
        (c * alpha + 127) / 255
    };
    u32::join([one(r), one(g), one(b), alpha])
}

fn convert(px: u64, linear: bool) -> u64 {
    let [r, g, b, a] = bare(px.light());
    let f = if linear { to_linear } else { to_gamma };
    u64::of([f(r) * a, f(g) * a, f(b) * a, a])
}

// --- Wykonanie ---

struct Plane {
    flat: Arc<Deep>,
    linear: bool,
}

fn whole(r: Rect) -> Rect {
    Rect { x0: r.x0.round(), y0: r.y0.round(), x1: r.x1.round(), y1: r.y1.round() }
}

impl Deep {
    fn at(&self, x: i32, y: i32) -> u64 {
        let (x, y) = ((x - self.x) as usize, (y - self.y) as usize);
        // Ujemne współrzędne stają się tu bardzo duże.
        if x < self.w && y < self.h { self.data[y * self.w + x] } else { 0 }
    }

    /// Obraz obszaru `area`, w którym `f` liczy każdy piksel.
    fn make(area: &Rect, f: impl Fn(i32, i32) -> Rgba + Sync) -> Deep {
        let mut out = Deep::empty(area);
        let (x0, y0) = (out.x, out.y);
        rows(&mut out.data, out.w.max(1), |y, row| row.iter_mut().enumerate().for_each(|(x, px)| *px = u64::of(f(x0 + x as i32, y0 + y as i32))));
        out
    }

    fn window(&self, area: &Rect) -> Deep {
        let mut out = Deep::empty(area);
        out.copy(self, (0, 0));
        out
    }
}

impl Graph {
    /// Obszar w pikselach ekranu.
    pub fn place(&self, r: &Rect, m: &Matrix) -> Rect {
        let far = |v: f32| v.clamp(-1e9, 1e9);
        whole(Rect { x0: far(r.x0 * m[0] + m[4]), y0: far(r.y0 * m[3] + m[5]), x1: far(r.x1 * m[0] + m[4]), y1: far(r.y1 * m[3] + m[5]) })
    }

    /// Jak daleko od piksela wyniku leżą piksele, od których zależy.
    pub fn reach(&self, (sx, sy): (f32, f32)) -> f32 {
        let mut far: Vec<f32> = Vec::with_capacity(self.steps.len());
        for s in &self.steps {
            let own = match &s.kind {
                Kind::Blur(x, y) => (x * sx).max(y * sy) * 3.0 + 2.0,
                Kind::Offset(x, y) => (x * sx).abs().max((y * sy).abs()).ceil(),
                Kind::Morphology { x, y, .. } => (x * sx).max(y * sy).ceil(),
                Kind::Convolve(k) => k.size.0.max(k.size.1) as f32,
                Kind::Displace { scale, .. } => (scale * sx.max(sy)).abs() / 2.0 + 1.0,
                Kind::Light(_) => 1.0,
                // Kafelek może leżeć daleko od miejsca, w którym się powtarza.
                Kind::Tile => 4096.0 * sx.max(sy),
                _ => 0.0,
            };
            let before = s.inputs.iter().map(|i| if let Input::Step(i) = i { far[*i] } else { 0.0 }).fold(0.0, f32::max);
            far.push(own + before);
        }
        far.last().copied().unwrap_or(0.0)
    }

    /// Work and live memory per pixel, counted in ordinary steps.
    pub fn units(&self) -> f32 {
        let one = |s: &Step| {
            let taps = if let Kind::Convolve(k) = &s.kind { k.values.iter().filter(|v| **v != 0.0).count() } else { 0 };
            1.0 + s.inputs.len() as f32 + taps as f32 / 4.0
        };
        self.steps.iter().map(one).sum()
    }

    /// Wykonuje filtr na obrazie elementu. Wynik zajmuje ten sam obszar. `images` to obrazy dla [`Kind::Image`].
    pub fn run(&self, source: &Flat, images: &[Flat], m: &Matrix, edge: Edge) -> Flat {
        let region = self.place(&self.region, m).and(&source.rect());
        let mut out = Flat { data: vec![0; source.data.len()], ..*source };
        if region.is_empty() || self.steps.is_empty() {
            return out;
        }
        // Ile razy przyda się wynik każdego kroku. Zero oznacza, że nie trzeba go liczyć.
        let mut uses = vec![0; self.steps.len()];
        uses[self.steps.len() - 1] = 1;
        for (i, s) in self.steps.iter().enumerate().rev() {
            if uses[i] > 0 {
                s.inputs.iter().for_each(|i| if let Input::Step(i) = i { uses[*i] += 1 });
            }
        }
        let mut done: Vec<Option<Plane>> = Vec::with_capacity(self.steps.len());
        for (i, s) in self.steps.iter().enumerate() {
            if uses[i] == 0 {
                done.push(None);
                continue;
            }
            let mut inputs: Vec<Arc<Deep>> = Vec::with_capacity(s.inputs.len());
            for input in &s.inputs {
                let Input::Step(i) = *input else {
                    let mut flat = Deep::empty(&region);
                    let (dx, dy) = ((flat.x - source.x) as usize, (flat.y - source.y) as usize);
                    let alpha = *input == Input::Alpha;
                    rows(&mut flat.data, flat.w, |y, row| {
                        let mut last = (0, 0);
                        for (px, &c) in row.iter_mut().zip(&source.data[(y + dy) * source.w + dx..]) {
                            if c != last.0 {
                                last = (c, deepen(if alpha { c & 0xFF00_0000 } else { c }, s.linear));
                            }
                            *px = last.1;
                        }
                    });
                    inputs.push(flat.into());
                    continue;
                };
                uses[i] -= 1;
                let (flat, linear) = if uses[i] == 0 { done[i].take().map(|p| (p.flat, p.linear)) } else { done[i].as_ref().map(|p| (p.flat.clone(), p.linear)) }.unwrap();
                inputs.push(if linear == s.linear {
                    flat
                } else {
                    let mut own = Arc::unwrap_or_clone(flat);
                    own.recolor(|px| convert(px, s.linear));
                    own.into()
                });
            }
            let area = self.place(&s.area, m).and(&region);
            let flat = if area.is_empty() { Deep::empty(&Rect::default()) } else { self.step(s, inputs, images, &area, &region, m, edge) };
            done.push(Some(Plane { flat: flat.into(), linear: s.linear }));
        }
        let Some(Plane { flat, linear }) = done.pop().flatten() else { return out };
        if flat.data.is_empty() {
            return out;
        }
        let (dx, dy) = ((flat.x - out.x) as usize, (flat.y - out.y) as usize);
        let w = out.w;
        rows(&mut out.data, w, |y, row| {
            let Some(from) = y.checked_sub(dy).and_then(|y| flat.data.get(y * flat.w..(y + 1) * flat.w)) else { return };
            let mut last = (0, 0);
            for (px, &c) in row[dx..].iter_mut().zip(from) {
                if c != last.0 {
                    last = (c, flatten(c, linear));
                }
                *px = last.1;
            }
        });
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn step(&self, s: &Step, mut inputs: Vec<Arc<Deep>>, images: &[Flat], area: &Rect, region: &Rect, m: &Matrix, edge: Edge) -> Deep {
        let (sx, sy) = (m[0], m[3]);
        // Wejście z marginesem, z którego krok czyta, i miejscem na wynik.
        let wide = |input: Arc<Deep>, x: f32, y: f32| {
            let r = area.or(&input.rect().and(&area.grow([y, x, y, x])));
            if r == input.rect() { Arc::unwrap_or_clone(input) } else { input.window(&r) }
        };
        let cut = |f: Deep| if f.rect() == *area { f } else { f.window(area) };
        let ink = |c: Color| {
            let light = |v: u8| if s.linear { to_linear(v as f32 / 255.0) } else { v as f32 / 255.0 };
            [light(c.r), light(c.g), light(c.b), c.a as f32 / 255.0]
        };
        match &s.kind {
            Kind::Flood(c) => {
                let mut out = Deep::empty(area);
                out.data.fill(u64::of(laden(ink(*c))));
                out
            }
            Kind::Merge => match inputs.as_slice() {
                [_] => cut(Arc::unwrap_or_clone(inputs.remove(0))),
                all => Deep::make(area, |x, y| all.iter().fold([0.0; 4], |d, f| Compose::Over.mix(f.at(x, y).light(), d))),
            },
            Kind::Blend(mode) => Deep::make(area, |x, y| blended(inputs[1].at(x, y).light(), inputs[0].at(x, y).light(), *mode)),
            Kind::Composite(how) => Deep::make(area, |x, y| how.mix(inputs[0].at(x, y).light(), inputs[1].at(x, y).light())),
            Kind::Matrix(k) => {
                let mut f = cut(Arc::unwrap_or_clone(inputs.remove(0)));
                f.recolor(|px| matrix(k, px));
                f
            }
            Kind::Transfer(curves) => {
                let mut f = cut(Arc::unwrap_or_clone(inputs.remove(0)));
                f.recolor(|px| {
                    let c = bare(px.light());
                    u64::of(laden(std::array::from_fn(|i| curves[i].at(c[i].min(1.0)))))
                });
                f
            }
            Kind::Blur(x, y) => {
                let (x, y) = (x * sx, y * sy);
                let mut f = wide(inputs.remove(0), x * 3.0 + 2.0, y * 3.0 + 2.0);
                f.blur((x, y), edge);
                cut(f)
            }
            Kind::Offset(x, y) => {
                let (dx, dy) = ((x * sx).round() as i32, (y * sy).round() as i32);
                let mut f = Arc::unwrap_or_clone(inputs.remove(0));
                (f.x, f.y) = (f.x.saturating_add(dx), f.y.saturating_add(dy));
                cut(f)
            }
            Kind::Morphology { x, y, dilate } => {
                let (x, y) = ((x * sx).round(), (y * sy).round());
                let mut f = wide(inputs.remove(0), x, y);
                f.both((x, y), |row, r| spread(row, r as usize, *dilate));
                cut(f)
            }
            Kind::Convolve(k) => k.apply(&wide(inputs.remove(0), 0.0, 0.0).window(area), area),
            Kind::Displace { scale, by } => {
                let (kx, ky) = (scale * sx, scale * sy);
                Deep::make(area, |x, y| {
                    let c = bare(inputs[1].at(x, y).light());
                    let to = |v: i32, k: f32, i: usize| (v as f32 + 0.5 + k * (c[i] - 0.5)).floor() as i32;
                    inputs[0].at(to(x, kx, by[0]), to(y, ky, by[1])).light()
                })
            }
            Kind::Light(lamp) => lamp.shine_on(&inputs[0], area, m, ink(lamp.color)),
            Kind::Noise(n) => n.draw(area, m, &s.area),
            Kind::Tile => {
                let from = match s.inputs[0] {
                    Input::Step(i) => self.place(&self.steps[i].area, m).and(&self.place(&self.region, m)),
                    _ => *region,
                };
                if from.is_empty() {
                    return Deep::empty(area);
                }
                let at = |v: i32, a: f32, size: f32| a as i32 + (v - a as i32).rem_euclid(size as i32);
                Deep::make(area, |x, y| inputs[0].at(at(x, from.x0, from.w()), at(y, from.y0, from.h())).light())
            }
            Kind::Image(i) => {
                let from = &images[*i];
                let mut out = Deep::empty(area);
                let r = out.rect().and(&from.rect());
                if !r.is_empty() {
                    for y in r.y0 as i32..r.y1 as i32 {
                        let start = |fy: i32, fx: i32, w: usize| (y - fy) as usize * w + (r.x0 as i32 - fx) as usize;
                        let (to, src) = (start(out.y, out.x, out.w), start(from.y, from.x, from.w));
                        out.data[to..].iter_mut().zip(&from.data[src..src + r.w() as usize]).for_each(|(px, &c)| *px = deepen(c, s.linear));
                    }
                }
                out
            }
        }
    }
}

/// Największa albo najmniejsza wartość każdej składowej w oknie o promieniu `r`. Poza wierszem jest pustka.
/// Wiersz dzielimy na bloki długości okna: każde okno to koniec jednego bloku i początek następnego.
fn spread(row: &mut [u64], r: usize, most: bool) {
    let n = row.len();
    let r = r.min(n);
    let size = 2 * r + 1;
    let pick = |a: [u32; 4], b: [u32; 4]| -> [u32; 4] { std::array::from_fn(|i| if most { a[i].max(b[i]) } else { a[i].min(b[i]) }) };
    let all: Vec<[u32; 4]> = std::iter::repeat_n(0, r).chain(row.iter().copied()).chain(std::iter::repeat_n(0, r)).map(u64::split).collect();
    let (mut ahead, mut back) = (all.clone(), all);
    for i in 1..ahead.len() {
        if i % size != 0 {
            ahead[i] = pick(ahead[i], ahead[i - 1]);
        }
        let j = back.len() - 1 - i;
        if (j + 1) % size != 0 {
            back[j] = pick(back[j], back[j + 1]);
        }
    }
    row.iter_mut().enumerate().for_each(|(i, px)| *px = u64::join(pick(back[i], ahead[i + size - 1])));
}

impl Kernel {
    fn apply(&self, input: &Deep, area: &Rect) -> Deep {
        let (w, h) = (input.w as i32, input.h as i32);
        // Every pixel is read once per kernel cell, so it is unpacked only once.
        let data: Vec<Rgba> = input.data.iter().map(|px| if self.keep_alpha { bare(px.light()) } else { px.light() }).collect();
        let turned: Vec<f32> = self.values.iter().rev().copied().collect();
        let at = |x: i32, y: i32| {
            let (x, y) = (x - input.x, y - input.y);
            let (x, y) = match self.border {
                Border::None if !(0..w).contains(&x) || !(0..h).contains(&y) => return [0.0; 4],
                Border::None => (x, y),
                Border::Duplicate => (x.clamp(0, w - 1), y.clamp(0, h - 1)),
                Border::Wrap => (x.rem_euclid(w), y.rem_euclid(h)),
            };
            data[(y * w + x) as usize]
        };
        if input.data.is_empty() {
            return Deep::empty(area);
        }
        Deep::make(area, |x, y| {
            let mut sum = [self.bias; 4];
            // Jądro jest obrócone o pół obrotu, jak w definicji splotu.
            let (x0, y0) = (x - self.target.0 as i32, y - self.target.1 as i32);
            let (left, right) = (x0 - input.x, x0 - input.x + self.size.0 as i32);
            for (row, weights) in turned.chunks(self.size.0).enumerate() {
                let y = y0 + row as i32;
                let mut add = |c: &Rgba, k: f32| (0..4).for_each(|j| sum[j] += c[j] * k);
                if left >= 0 && right <= w && (0..h).contains(&(y - input.y)) {
                    // Away from the edges the row can be read straight through.
                    let start = ((y - input.y) * w) as usize;
                    data[start + left as usize..start + right as usize].iter().zip(weights).for_each(|(c, k)| add(c, *k));
                } else {
                    weights.iter().enumerate().for_each(|(i, k)| add(&at(x0 + i as i32, y), *k));
                }
            }
            if self.keep_alpha {
                return laden([sum[0], sum[1], sum[2], input.at(x, y).light()[3]]);
            }
            let [r, g, b, a] = sum.map(|v| v.clamp(0.0, 1.0));
            [r.min(a), g.min(a), b.min(a), a]
        })
    }
}

fn unit(v: Point) -> Point {
    let len = dot(v, v).sqrt();
    if len > 0.0 { v.map(|c| c / len) } else { v }
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

impl Lamp {
    fn shine_on(&self, input: &Deep, area: &Rect, m: &Matrix, color: Rgba) -> Deep {
        let depth = (m[0] * m[3]).sqrt();
        let place = |p: Point| {
            let (x, y) = apply(m, (p[0], p[1]));
            [x, y, p[2] * depth]
        };
        let height = self.height * depth;
        let source = match self.source {
            Source::Distant(d) => Source::Distant(d),
            Source::Point(p) => Source::Point(place(p)),
            Source::Spot { at, to, focus, cone } => Source::Spot { at: place(at), to: place(to), focus, cone },
        };
        let (x0, x1, y0, y1) = (input.x, input.x + input.w as i32 - 1, input.y, input.y + input.h as i32 - 1);
        let alpha = |x: i32, y: i32| (input.at(x, y) >> 48) as f32 / 65535.0;
        Deep::make(area, |x, y| {
            // Nachylenie z sąsiednich pikseli. Na krawędzi liczy się tylko jej wewnętrzna strona.
            let (l, r) = ((x - 1).max(x0), (x + 1).min(x1));
            let (t, b) = ((y - 1).max(y0), (y + 1).min(y1));
            let slope = |a: i32, b: i32, side: (i32, i32), at: i32, f: &dyn Fn(i32, i32) -> f32| {
                let (mut sum, mut weight) = (0.0, 0.0);
                for j in side.0..=side.1 {
                    let w = if j == at { 2.0 } else { 1.0 };
                    (sum, weight) = (sum + w * (f(b, j) - f(a, j)), weight + w);
                }
                if b > a { -height * sum * 2.0 / (weight * (b - a) as f32) } else { 0.0 }
            };
            let normal = unit([slope(l, r, (t, b), y, &|i, j| alpha(i, j)), slope(t, b, (l, r), x, &|i, j| alpha(j, i)), 1.0]);
            let here = [x as f32 + 0.5, y as f32 + 0.5, height * alpha(x, y)];
            let (to, power) = match source {
                Source::Distant(d) => (d, 1.0),
                Source::Point(p) => (unit(minus(p, here)), 1.0),
                Source::Spot { at, to, focus, cone } => {
                    let ray = unit(minus(at, here));
                    let along = -dot(ray, unit(minus(to, at)));
                    // Krawędź stożka jest lekko wygładzona.
                    let edge = ((along - cone) / 0.016).clamp(0.0, 1.0);
                    (ray, if along > 0.0 { along.powf(focus) * edge } else { 0.0 })
                }
            };
            match self.shine {
                None => {
                    let k = self.strength * dot(normal, to).max(0.0) * power;
                    [color[0] * k, color[1] * k, color[2] * k, 1.0]
                }
                Some(e) => {
                    let half = unit([to[0], to[1], to[2] + 1.0]);
                    let k = self.strength * dot(normal, half).max(0.0).powf(e) * power;
                    let [r, g, b] = [color[0] * k, color[1] * k, color[2] * k].map(|v| v.min(1.0));
                    [r, g, b, r.max(g).max(b)]
                }
            }
        })
    }
}

/// Tablice szumu Perlina z kodu wzorcowego ze specyfikacji. Kierunki czterech składowych leżą obok siebie.
struct Lattice {
    order: Vec<usize>,
    slopes: Vec<[Rgba; 2]>,
}

const CELLS: usize = 256;

impl Lattice {
    fn new(seed: i32) -> Lattice {
        const M: i32 = 2_147_483_647;
        let mut seed = if seed <= 0 { -(seed % (M - 1)) + 1 } else { seed.min(M - 1) };
        let mut random = || {
            let v = 16807 * (seed % 127_773) - 2836 * (seed / 127_773);
            seed = if v <= 0 { v + M } else { v };
            seed
        };
        let mut slopes = vec![[[0.0; 4]; 2]; CELLS];
        for k in 0..4 {
            for s in &mut slopes {
                let [x, y] = [random(), random()].map(|v| (v % (2 * CELLS as i32) - CELLS as i32) as f32 / CELLS as f32);
                let len = x.hypot(y);
                (s[0][k], s[1][k]) = if len > 0.0 { (x / len, y / len) } else { (0.0, 0.0) };
            }
        }
        let mut order: Vec<usize> = (0..CELLS).collect();
        for i in (1..CELLS).rev() {
            order.swap(i, random() as usize % CELLS);
        }
        Lattice { order, slopes }
    }

    /// Szum w punkcie, osobny dla każdej składowej. `wrap` to rozmiar i koniec powtarzanego obszaru.
    fn noise(&self, x: f32, y: f32, wrap: Option<[(i32, i32); 2]>) -> Rgba {
        let split = |v: f32, axis: usize| {
            let i = v.floor();
            let (t, i) = (v - i, i as i32 + 4096);
            let fold = |i: i32| wrap.map(|w| w[axis]).map_or(i, |(size, end)| if i >= end { i - size } else { i }) as usize & (CELLS - 1);
            (t, fold(i), fold(i + 1))
        };
        let ((tx, x0, x1), (ty, y0, y1)) = (split(x, 0), split(y, 1));
        let (i, j) = (self.order[x0], self.order[x1]);
        let cell = |k: usize, y: usize| &self.slopes[self.order[(k + y) & (CELLS - 1)]];
        let (a, b, c, d) = (cell(i, y0), cell(j, y0), cell(i, y1), cell(j, y1));
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let (ex, ey) = (ease(tx), ease(ty));
        std::array::from_fn(|k| {
            let one = |s: &[Rgba; 2], x: f32, y: f32| s[0][k] * x + s[1][k] * y;
            let (u, v) = (one(a, tx, ty), one(b, tx - 1.0, ty));
            let (p, q) = (one(c, tx, ty - 1.0), one(d, tx - 1.0, ty - 1.0));
            let (top, bottom) = (u + ex * (v - u), p + ex * (q - p));
            top + ey * (bottom - top)
        })
    }
}

impl Noise {
    fn draw(&self, area: &Rect, m: &Matrix, own: &Rect) -> Deep {
        let Some(back) = invert(m) else { return Deep::empty(area) };
        let lattice = Lattice::new(self.seed);
        let mut frequency = self.frequency;
        let mut wrap = None;
        if self.stitch {
            // Częstotliwość dopasowuje się tak, żeby na szerokości obszaru zmieściła się pełna liczba komórek.
            let fit = |f: f32, size: f32| {
                let (low, high) = ((size * f).floor() / size, (size * f).ceil() / size);
                if f <= 0.0 || size <= 0.0 { f } else if low > 0.0 && f / low < high / f { low } else { high }
            };
            frequency = (fit(frequency.0, own.w()), fit(frequency.1, own.h()));
            let one = |f: f32, start: f32, size: f32| {
                let n = (size * f + 0.5) as i32;
                (n, (start * f) as i32 + 4096 + n)
            };
            wrap = Some([one(frequency.0, own.x0, own.w()), one(frequency.1, own.y0, own.h())]);
        }
        Deep::make(area, |x, y| {
            let (px, py) = apply(&back, (x as f32, y as f32));
            let (mut x, mut y) = (px * frequency.0, py * frequency.1);
            let (mut sum, mut ratio, mut wrap) = ([0.0; 4], 1.0, wrap);
            for _ in 0..self.octaves {
                let n = lattice.noise(x, y, wrap);
                (0..4).for_each(|k| sum[k] += if self.fractal { n[k] } else { n[k].abs() } / ratio);
                (x, y, ratio) = (x * 2.0, y * 2.0, ratio * 2.0);
                wrap = wrap.map(|w| w.map(|(n, end)| (n * 2, end * 2 - 4096)));
            }
            laden(if self.fractal { sum.map(|v| (v + 1.0) / 2.0) } else { sum })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::IDENTITY;

    const RED: u32 = 0xFFFF_0000;

    /// Wynik filtra na czerwonym kwadracie 4 na 4 pośrodku obrazu 12 na 12.
    fn run(steps: Vec<Step>) -> Flat {
        let mut source = Flat::empty(&Rect::new(0.0, 0.0, 12.0, 12.0));
        (0..16).for_each(|i| source.data[(4 + i / 4) * 12 + 4 + i % 4] = RED);
        Graph { region: Rect::new(0.0, 0.0, 12.0, 12.0), steps }.run(&source, &[], &IDENTITY, Edge::Clear)
    }

    fn step(kind: Kind, inputs: Vec<Input>) -> Step {
        Step { kind, inputs, area: Rect::new(0.0, 0.0, 12.0, 12.0), linear: false }
    }

    fn filled(f: &Flat) -> usize {
        f.data.iter().filter(|p| **p >> 24 != 0).count()
    }

    #[test]
    fn kroki_filtra() {
        let grown = run(vec![step(Kind::Morphology { x: 1.0, y: 2.0, dilate: true }, vec![Input::Source])]);
        assert_eq!((filled(&grown), grown.data[2 * 12 + 3], grown.data[2 * 12 + 2]), (6 * 8, RED, 0));
        assert_eq!(filled(&run(vec![step(Kind::Morphology { x: 1.0, y: 1.0, dilate: false }, vec![Input::Source])])), 4);
        let moved = run(vec![step(Kind::Offset(2.0, -1.0), vec![Input::Alpha])]);
        assert_eq!((filled(&moved), moved.data[3 * 12 + 6]), (16, 0xFF00_0000));
        // Wycięcie elementu z tła.
        let cut = run(vec![step(Kind::Flood(Color::WHITE), vec![]), step(Kind::Composite(Compose::Out), vec![Input::Step(0), Input::Source])]);
        assert_eq!((filled(&cut), cut.data[0], cut.data[4 * 12 + 4]), (144 - 16, u32::MAX, 0));
        // Kafelek powtarza się w całym obszarze.
        let mut tile = step(Kind::Offset(0.0, 0.0), vec![Input::Source]);
        tile.area = Rect::new(4.0, 4.0, 4.0, 4.0);
        assert_eq!(filled(&run(vec![tile, step(Kind::Tile, vec![Input::Step(0)])])), 144);
    }

    #[test]
    fn kolory_przechodza_tam_i_z_powrotem() {
        for linear in [false, true] {
            for v in 0..=255u32 {
                let px = 0xFF00_0000 | v * 0x01_0101;
                assert_eq!(flatten(deepen(px, linear), linear), px);
            }
        }
    }
}
