//! Efekty grupy pikseli: rozmycie, macierze kolorów, cień i tryby mieszania.

use crate::{
    graph::{Graph, Program},
    list::Matrix,
    shape::Rect,
};
use rf_css::{
    Color,
    color::Paint,
    style::{Blend, Filter, List, Shadow},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

/// Piksel ARGB z kolorem przemnożonym przez alfę. Zwykły ma 8 bitów na składową. W filtrach SVG ma ich 16,
/// bo w kolorach proporcjonalnych do światła ośmiu nie starcza na ciemne odcienie.
pub trait Pixel: Copy + Default + PartialEq + Send + Sync {
    const ONE: u32;
    /// Składowe w kolejności RGBA.
    fn split(self) -> [u32; 4];
    fn join(c: [u32; 4]) -> Self;

    fn light(self) -> [f32; 4] {
        self.split().map(|v| v as f32 / Self::ONE as f32)
    }

    fn of(c: [f32; 4]) -> Self {
        Self::join(c.map(|v| (v.clamp(0.0, 1.0) * Self::ONE as f32 + 0.5) as u32))
    }
}

impl Pixel for u32 {
    const ONE: u32 = 255;

    fn split(self) -> [u32; 4] {
        [self >> 16 & 255, self >> 8 & 255, self & 255, self >> 24]
    }

    fn join([r, g, b, a]: [u32; 4]) -> u32 {
        a << 24 | r << 16 | g << 8 | b
    }
}

impl Pixel for u64 {
    const ONE: u32 = 65535;

    fn split(self) -> [u32; 4] {
        [self >> 32, self >> 16, self, self >> 48].map(|v| v as u32 & 65535)
    }

    fn join(c: [u32; 4]) -> u64 {
        let [r, g, b, a] = c.map(u64::from);
        a << 48 | r << 32 | g << 16 | b
    }
}

/// Piksele prostokąta ekranu, którego lewy górny róg leży w (`x`, `y`).
#[derive(Clone, PartialEq)]
pub struct Flat<P = u32> {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub data: Vec<P>,
}

/// Filtr elementu razem z tym, do czego prowadzi jego adres.
#[derive(Clone)]
pub enum Effect {
    Plain(Filter),
    Graph(Program),
}

/// Filtr gotowy do wykonania na pikselach ekranu.
#[derive(PartialEq)]
pub enum Ready {
    /// Filtr z CSS i liczba pikseli ekranu na jednostkę w poziomie i w pionie.
    Plain(Filter, (f32, f32)),
    /// Filtr SVG, jego obrazy i przejście z układu elementu na ekran.
    Graph(Arc<Graph>, Vec<Flat>, Matrix),
}

/// Filtry elementu. `find` szuka filtra SVG, a gdy któregoś nie ma, nie działa żaden. `currentColor` zamienia na `current`.
/// Drugi argument `find` mówi, czy wcześniejsze filtry użyły `currentColor`.
pub fn effects(list: &List<Filter>, current: Color, mut find: impl FnMut(&str, bool) -> Option<Program>) -> Vec<Effect> {
    let mut tainted = false;
    let one = |f: &Filter| {
        Some(match f {
            Filter::Url(u) => {
                let p = find(u, tainted)?;
                tainted = p.tainted;
                Effect::Graph(p)
            }
            Filter::Shadow(s) => {
                tainted |= !matches!(s.color, Paint::Color(_));
                Effect::Plain(Filter::Shadow(Shadow { color: Paint::Color(s.color.resolve(current)), ..s.clone() }))
            }
            f => Effect::Plain(f.clone()),
        })
    };
    list.iter().flat_map(|l| l.iter()).filter(|f| !idle(f)).map(one).collect::<Option<_>>().unwrap_or_default()
}

/// Whether a filter leaves every picture as it is. Players write `opacity(1)` on their films, and transitions start and end like this.
fn idle(f: &Filter) -> bool {
    match f {
        Filter::Tint(t, v) => t.matrix(*v).iter().enumerate().all(|(i, row)| row.iter().enumerate().all(|(j, k)| (k - (i == j) as u8 as f32).abs() < 1e-5)),
        Filter::Blur(s) => *s == 0.0,
        _ => false,
    }
}

/// Co leży poza krawędzią rozmywanego obrazu.
#[derive(Clone, Copy, PartialEq)]
pub enum Edge {
    Clear,
    /// Odbicie, żeby rozmyte tło nie jaśniało przy brzegu.
    Mirror,
}

/// O ile pikseli filtry sięgają poza każdy piksel. `m` to przejście z układu elementu na ekran.
pub fn reach(filters: &[Effect], m: &Matrix) -> f32 {
    let scale = m[0].max(m[3]);
    let one = |f: &Effect| match f {
        Effect::Plain(Filter::Tint(..) | Filter::Url(_)) => 0.0,
        Effect::Plain(Filter::Blur(s)) => s * 3.0 * scale,
        Effect::Plain(Filter::Shadow(s)) => (s.blur * 3.0 + s.x.abs().max(s.y.abs())) * scale,
        Effect::Graph(p) => p.graph.reach((m[0], m[3])),
    };
    filters.iter().map(one).sum::<f32>().ceil()
}

/// The same for filters that are ready, in pixels of the screen. `None` for those which may read or light any place.
pub fn spread(filters: &[Ready]) -> Option<f32> {
    let one = |f: &Ready| match f {
        Ready::Plain(Filter::Blur(s), k) => Some(s * 3.0 * k.0.max(k.1)),
        Ready::Plain(Filter::Shadow(s), k) => Some((s.blur * 3.0 + s.x.abs().max(s.y.abs())) * k.0.max(k.1) + 1.0),
        Ready::Plain(..) => Some(0.0),
        Ready::Graph(..) => None,
    };
    filters.iter().map(one).sum::<Option<f32>>().map(f32::ceil)
}

/// The scale at which a picture under these filters is so smooth that it may be read at any other place and size. It depends only
/// on the filters, so it stays the same while the group moves. `None` when `m` is not much larger than that.
pub fn soft(filters: &[Effect], m: &Matrix) -> Option<f32> {
    /// Between its pixels a picture blurred this much differs from the exact one by less than one level of 255.
    const SMOOTH: f32 = 6.0;
    let mut sigma: f32 = 0.0;
    for f in filters {
        match f {
            Effect::Graph(_) => return None,
            Effect::Plain(Filter::Blur(s)) => sigma = sigma.max(*s),
            Effect::Plain(_) => {}
        }
    }
    let scale = (SMOOTH / sigma).log2().ceil().exp2();
    (sigma > 0.0 && scale * 1.5 <= (m[0] * m[3] - m[1] * m[2]).abs().sqrt()).then_some(scale)
}

/// Makes a picture for each of the places, on as many threads as pay off.
pub fn share(places: Vec<Rect>, make: impl Fn(&Rect) -> Flat + Sync) -> Vec<Flat> {
    let area: f32 = places.iter().map(|r| r.w() * r.h()).sum();
    let threads = if area < 40_000.0 || places.len() < 2 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get()).min(6) };
    let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(r) = places.get(i) else { break };
            let made = make(r);
            done.lock().unwrap().push((i, made));
        }
    };
    std::thread::scope(|s| {
        (1..threads).for_each(|_| drop(s.spawn(work)));
        work();
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

/// Gdzie na ekranie filtry mogą zostawić coś widocznego, gdy treść leży w `content`.
pub fn extent(filters: &[Effect], m: &Matrix, content: Option<Rect>) -> Option<Rect> {
    filters.iter().fold(content, |r, f| match f {
        // Filtr SVG maluje w swoim obszarze także wtedy, gdy element jest pusty. Treść spoza niego jest potrzebna tylko wcześniej.
        Effect::Graph(p) => Some(p.graph.place(&p.graph.region, m)).filter(|r| !r.is_empty()).map(|own| r.map_or(own, |r| r.or(&own))),
        f => r.map(|r| r.grow([reach(std::slice::from_ref(f), m); 4])),
    })
}

/// How many times smaller the image has to be so that the filters touch at most `room` pixels of `bounds`.
/// A smaller radius would change the look. A coarser grid only softens details, and under a big blur there are none.
/// `None` when no scale helps.
pub fn coarse(filters: &[Effect], bounds: &Rect, room: f32) -> Option<f32> {
    let units: f32 = filters.iter().map(|f| if let Effect::Graph(p) = f { p.graph.units() } else { 1.0 }).sum();
    let k = (bounds.w().max(0.0) * bounds.h().max(0.0) * (units / 16.0).max(1.0) / room).sqrt();
    k.is_finite().then_some(k.max(1.0))
}

/// Dzieli wiersze między wątki. Mały obraz przerabia od razu.
pub fn rows<P: Pixel>(data: &mut [P], w: usize, f: impl Fn(usize, &mut [P]) + Sync) {
    let threads = if data.len() < 40_000 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get()).min(6) };
    let part = (data.len() / w.max(1)).div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (i, chunk) in data.chunks_mut((part * w).max(1)).enumerate() {
            let f = &f;
            let mut work = move || chunk.chunks_mut(w).enumerate().for_each(|(j, row)| f(i * part + j, row));
            if threads == 1 { work() } else { drop(s.spawn(work)) }
        }
    });
}

/// Blurs a row. A small blur uses the kernel of Gauss, a big one three moving averages, whose time doesn't depend on the radius.
fn blur_row<P: Pixel>(row: &mut [P], sigma: f32, edge: Edge) {
    // A wider window would overflow the sums.
    let sigma = sigma.min(16000.0);
    let small = sigma < 2.0;
    let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize;
    // Przy parzystej szerokości okna dwa przejścia są przesunięte w przeciwne strony, a trzecie jest szersze o jeden.
    let windows = if d % 2 == 1 { [(d / 2, d / 2); 3] } else { [(d / 2, (d / 2).saturating_sub(1)), ((d / 2).saturating_sub(1), d / 2), (d / 2, d / 2)] };
    let r = (sigma * 3.0).ceil() as usize;
    let row = match edge {
        Edge::Mirror => row,
        // Nothing comes out of transparent pixels, so only the surroundings of the others matter.
        Edge::Clear => {
            let ink = |px: &P| *px != P::default();
            let (Some(from), Some(to)) = (row.iter().position(ink), row.iter().rposition(ink)) else { return };
            let far = if small { r } else { 3 * (d / 2) };
            let to = (to + far + 1).min(row.len());
            &mut row[from.saturating_sub(far)..to]
        }
    };
    let n = row.len();
    // The row with what lies beyond its ends.
    let mut wide: Vec<[u32; 4]> = Vec::new();
    let fill = |wide: &mut Vec<[u32; 4]>, row: &[P], before: usize, after: usize| {
        let beyond = |i: isize| match edge {
            Edge::Clear => [0; 4],
            Edge::Mirror => {
                let k = i.rem_euclid(2 * n as isize) as usize;
                row[k.min(2 * n - 1 - k)].split()
            }
        };
        wide.clear();
        wide.reserve(before + n + after);
        wide.extend((-(before as isize)..0).map(beyond));
        wide.extend(row.iter().map(|px| px.split()));
        wide.extend((n as isize..(n + after) as isize).map(beyond));
    };
    if small {
        let weights: Vec<f32> = (0..=2 * r).map(|i| i as f32 - r as f32).map(|i| (-(i * i) / (2.0 * sigma * sigma)).exp()).collect();
        let total: f32 = weights.iter().sum();
        fill(&mut wide, row, r, r);
        for (px, near) in row.iter_mut().zip(wide.windows(2 * r + 1)) {
            let mut sum = [0.0f32; 4];
            for (c, w) in near.iter().zip(&weights) {
                (0..4).for_each(|j| sum[j] += c[j] as f32 * w);
            }
            *px = P::join(sum.map(|v| (v / total + 0.5) as u32));
        }
        return;
    }
    for (before, after) in windows {
        fill(&mut wide, row, before, after + 1);
        let size = before + after + 1;
        // Multiplying is several times faster than dividing, and exact as long as the numbers aren't too long.
        let (size, exact) = (size as u64, P::ONE as u64 * (size * size) as u64 * 2 < 1 << 40);
        let k = (1 << 40) / size + 1;
        let mean = |v: u32| {
            let v = v as u64 + size / 2;
            (if exact { (v * k) >> 40 } else { v / size }) as u32
        };
        let mut sum = [0u32; 4];
        wide[..size as usize].iter().for_each(|c| (0..4).for_each(|j| sum[j] += c[j]));
        for ((px, new), old) in row.iter_mut().zip(&wide[size as usize..]).zip(&wide) {
            *px = P::join(sum.map(mean));
            (0..4).for_each(|j| sum[j] = sum[j] + new[j] - old[j]);
        }
    }
}

impl<P: Pixel> Flat<P> {
    pub fn empty(r: &Rect) -> Flat<P> {
        let (x, y) = (r.x0.floor() as i32, r.y0.floor() as i32);
        let (w, h) = ((r.x1.ceil() as i32 - x).max(0) as usize, (r.y1.ceil() as i32 - y).max(0) as usize);
        Flat { x, y, w, h, data: vec![P::default(); w * h] }
    }

    /// Copies the common area from `from` moved by `by`.
    pub fn copy(&mut self, from: &Flat<P>, by: (i32, i32)) {
        self.patch(from, by, &Rect::ALL);
    }

    /// Copies what lies in `place` from `from` moved by `by`.
    pub fn patch(&mut self, from: &Flat<P>, by: (i32, i32), place: &Rect) {
        let (x, y) = (from.x + by.0, from.y + by.1);
        let r = self.rect().and(&Rect::new(x as f32, y as f32, from.w as f32, from.h as f32)).and(place);
        if r.is_empty() {
            return;
        }
        let n = r.w() as usize;
        for row in r.y0 as i32..r.y1 as i32 {
            let at = |fx: i32, fy: i32, w: usize| (row - fy) as usize * w + (r.x0 as i32 - fx) as usize;
            let (to, src) = (at(self.x, self.y, self.w), at(x, y, from.w));
            self.data[to..to + n].copy_from_slice(&from.data[src..src + n]);
        }
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.x as f32, self.y as f32, self.w as f32, self.h as f32)
    }

    fn turned(&self) -> Flat<P> {
        let mut data = vec![P::default(); self.data.len()];
        rows(&mut data, self.h, |x, row| row.iter_mut().enumerate().for_each(|(y, px)| *px = self.data[y * self.w + x]));
        Flat { x: self.y, y: self.x, w: self.h, h: self.w, data }
    }

    /// Przerabia wszystkie wiersze, a potem kolumny. Pomija kierunek, dla którego `by` jest zerem.
    pub fn both(&mut self, by: (f32, f32), f: impl Fn(&mut [P], f32) + Sync) {
        if self.data.is_empty() || by == (0.0, 0.0) {
            return;
        }
        for by in [by.0, by.1] {
            let w = self.w;
            if by != 0.0 {
                rows(&mut self.data, w, |_, row| f(row, by));
            }
            *self = self.turned();
        }
    }

    pub fn blur(&mut self, sigma: (f32, f32), edge: Edge) {
        // Mniejszego rozmycia nie widać.
        let seen = |s: f32| if s < 0.05 { 0.0 } else { s };
        self.both((seen(sigma.0), seen(sigma.1)), |row, sigma| blur_row(row, sigma, edge));
    }

    /// Zamienia każdy piksel z osobna.
    pub fn recolor(&mut self, f: impl Fn(P) -> P + Sync) {
        rows(&mut self.data, self.w.max(1), |_, row| {
            let mut last = (P::default(), f(P::default()));
            for px in row {
                // Sąsiednie piksele są zwykle takie same.
                if *px != last.0 {
                    last = (*px, f(*px));
                }
                *px = last.1;
            }
        });
    }
}

impl Flat {
    /// Wykonuje filtry po kolei. Obszar się nie zmienia, więc musi mieć miejsce na to, co z nich wyjdzie.
    pub fn filter(&mut self, filters: &[Ready], edge: Edge) {
        let mut rest = filters;
        while let Some(f) = rest.first() {
            rest = &rest[1..];
            match f {
                Ready::Graph(g, images, m) => *self = g.run(self, images, m, edge),
                Ready::Plain(Filter::Url(_), _) => {}
                Ready::Plain(Filter::Blur(s), k) => self.blur((s * k.0, s * k.1), edge),
                Ready::Plain(Filter::Tint(t, v), _) => {
                    let mut m = t.matrix(*v);
                    // Kolejne zmiany kolorów to jedna macierz, więc piksele przeliczamy tylko raz.
                    while let Some(Ready::Plain(Filter::Tint(t, v), _)) = rest.first() {
                        rest = &rest[1..];
                        let (old, n) = (m, t.matrix(*v));
                        for (i, row) in m.iter_mut().enumerate() {
                            for (j, v) in row.iter_mut().enumerate() {
                                *v = (0..4).map(|k| n[i][k] * old[k][j]).sum::<f32>() + if j == 4 { n[i][4] } else { 0.0 };
                            }
                        }
                    }
                    self.recolor(|px| matrix(&m, px));
                }
                Ready::Plain(Filter::Shadow(s), k) => {
                    let ink = crate::raster::pack(s.color.resolve(Color::BLACK));
                    let (dx, dy) = ((s.x * k.0).round() as i32, (s.y * k.1).round() as i32);
                    let mut shadow = Flat { data: vec![0; self.data.len()], ..*self };
                    for y in 0..self.h as i32 {
                        for x in 0..self.w as i32 {
                            let (a, b) = (x - dx, y - dy);
                            if (0..self.w as i32).contains(&a) && (0..self.h as i32).contains(&b) {
                                let alpha = self.data[b as usize * self.w + a as usize] >> 24;
                                shadow.data[y as usize * self.w + x as usize] = crate::raster::scale_px(ink, alpha);
                            }
                        }
                    }
                    // Inaczej niż w `box-shadow` liczba jest wprost odchyleniem standardowym.
                    shadow.blur((s.blur * k.0, s.blur * k.1), Edge::Clear);
                    self.data.iter_mut().zip(shadow.data).for_each(|(px, below)| {
                        let top = std::mem::replace(px, below);
                        crate::raster::over(px, top);
                    });
                }
            }
        }
    }
}

/// Kolor bez przemnożenia przez alfę.
pub fn bare(c: [f32; 4]) -> [f32; 4] {
    let one = |v: f32| if c[3] > 0.0 { v / c[3] } else { 0.0 };
    [one(c[0]), one(c[1]), one(c[2]), c[3]]
}

/// Odwrotność [`bare`]. Najpierw sprowadza składowe do zakresu od 0 do 1.
pub fn laden(c: [f32; 4]) -> [f32; 4] {
    let [r, g, b, a] = c.map(|v| v.clamp(0.0, 1.0));
    [r * a, g * a, b * a, a]
}

pub fn matrix<P: Pixel>(m: &[[f32; 5]; 4], px: P) -> P {
    let c = bare(px.light());
    P::of(laden(m.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2] + r[3] * c[3] + r[4])))
}

/// Sposób łączenia tego, co się maluje, z tym, co już jest.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mix {
    Blend(Blend),
    In,
    Out,
    Atop,
    DstOver,
    DstIn,
    DstOut,
    DstAtop,
    Xor,
    Copy,
    Clear,
}

impl Mix {
    /// Czy zmienia też miejsca, w których nic się nie maluje.
    pub fn clears(self) -> bool {
        matches!(self, Mix::In | Mix::Out | Mix::DstIn | Mix::DstAtop | Mix::Copy | Mix::Clear)
    }

    pub fn apply(self, dst: &mut u32, src: u32) {
        let (s, d) = (src >> 24, *dst >> 24);
        // Ułamki źródła i tła według Portera i Duffa.
        let (fs, fd) = match self {
            Mix::Blend(b) => return mix(dst, src, b),
            Mix::In => (d, 0),
            Mix::Out => (255 - d, 0),
            Mix::Atop => (d, 255 - s),
            Mix::DstOver => (255 - d, 255),
            Mix::DstIn => (0, s),
            Mix::DstOut => (0, 255 - s),
            Mix::DstAtop => (255 - d, s),
            Mix::Xor => (255 - d, 255 - s),
            Mix::Copy => (255, 0),
            Mix::Clear => (0, 0),
        };
        *dst = u32::join(std::array::from_fn(|i| ((src.split()[i] * fs + dst.split()[i] * fd + 127) / 255).min(255)));
    }
}

/// Kładzie `src` na `dst` w trybie mieszania. Oba kolory są przemnożone przez alfę.
fn mix(dst: &mut u32, src: u32, mode: Blend) {
    if src >> 24 > 0 {
        *dst = u32::of(blended(dst.light(), src.light(), mode));
    }
}

/// Kolor `s` położony na `d` w trybie mieszania. Wszystkie są przemnożone przez alfę.
pub fn blended(d: [f32; 4], s: [f32; 4], mode: Blend) -> [f32; 4] {
    let (sa, da) = (s[3], d[3]);
    if mode == Blend::PlusLighter {
        return std::array::from_fn(|i| (s[i] + d[i]).min(1.0));
    }
    let color = |c: [f32; 4]| {
        let [r, g, b, _] = bare(c);
        [r, g, b]
    };
    let mixed = combine(mode, color(d), color(s));
    let c = |i: usize| s[i] * (1.0 - da) + d[i] * (1.0 - sa) + sa * da * mixed[i];
    [c(0), c(1), c(2), sa + da - sa * da]
}

/// Wzory ze specyfikacji Compositing: `b` to tło, `s` to źródło.
fn combine(mode: Blend, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let hard = |b: f32, s: f32| if s <= 0.5 { b * 2.0 * s } else { b + (2.0 * s - 1.0) - b * (2.0 * s - 1.0) };
    let each = |f: &dyn Fn(f32, f32) -> f32| std::array::from_fn(|i| f(b[i], s[i]));
    match mode {
        Blend::Normal | Blend::PlusLighter => s,
        Blend::Multiply => each(&|b, s| b * s),
        Blend::Screen => each(&|b, s| b + s - b * s),
        Blend::Overlay => each(&|b, s| hard(s, b)),
        Blend::Darken => each(&|b, s| b.min(s)),
        Blend::Lighten => each(&|b, s| b.max(s)),
        Blend::ColorDodge => each(&|b, s| if b == 0.0 { 0.0 } else if s >= 1.0 { 1.0 } else { (b / (1.0 - s)).min(1.0) }),
        Blend::ColorBurn => each(&|b, s| if b >= 1.0 { 1.0 } else if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - b) / s).min(1.0) }),
        Blend::HardLight => each(&hard),
        Blend::SoftLight => each(&|b, s| {
            if s <= 0.5 {
                return b - (1.0 - 2.0 * s) * b * (1.0 - b);
            }
            let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
            b + (2.0 * s - 1.0) * (d - b)
        }),
        Blend::Difference => each(&|b, s| (b - s).abs()),
        Blend::Exclusion => each(&|b, s| b + s - 2.0 * b * s),
        Blend::Hue => with_light(with_saturation(s, saturation(b)), light(b)),
        Blend::Saturation => with_light(with_saturation(b, saturation(s)), light(b)),
        Blend::Color => with_light(s, light(b)),
        Blend::Luminosity => with_light(b, light(s)),
    }
}

fn light(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn saturation(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn with_light(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - light(c);
    let c = c.map(|v| v + d);
    let (l, lo, hi) = (light(c), c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    let c = if lo < 0.0 { c.map(|v| l + (v - l) * l / (l - lo)) } else { c };
    if hi > 1.0 { c.map(|v| l + (v - l) * (1.0 - l) / (hi - l)) } else { c }
}

fn with_saturation(c: [f32; 3], s: f32) -> [f32; 3] {
    let (lo, range) = (c[0].min(c[1]).min(c[2]), saturation(c));
    if range > 0.0 { c.map(|v| (v - lo) * s / range) } else { [0.0; 3] }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The quick way of blurring a row gives what the definition of three averages says.
    #[test]
    fn a_row_is_blurred_exactly() {
        let mut seed = 7u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed >> 8
        };
        for round in 0..400 {
            let (n, sigma) = (1 + next() as usize % 90, 2.0 + (next() % 200) as f32 / 10.0);
            let few = next() % 12;
            let row: Vec<u32> = (0..n).map(|_| if next() % 12 < few { crate::raster::scale_px(0xFF00_0000 | next(), next() % 256) } else { 0 }).collect();
            let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as i32;
            let windows = if d % 2 == 1 { [(d / 2, d / 2); 3] } else { [(d / 2, d / 2 - 1), (d / 2 - 1, d / 2), (d / 2, d / 2)] };
            for edge in [Edge::Clear, Edge::Mirror] {
                let mut want = row.clone();
                for (before, after) in windows {
                    let src = want.clone();
                    let at = |i: i32| match edge {
                        _ if (0..n as i32).contains(&i) => src[i as usize].split(),
                        Edge::Clear => [0; 4],
                        Edge::Mirror => {
                            let k = i.rem_euclid(2 * n as i32);
                            src[k.min(2 * n as i32 - 1 - k) as usize].split()
                        }
                    };
                    let size = (before + after + 1) as u32;
                    let mean = |x: i32| std::array::from_fn(|j| ((x - before..=x + after).map(|i| at(i)[j]).sum::<u32>() + size / 2) / size);
                    want = (0..n as i32).map(|x| u32::join(mean(x))).collect();
                }
                let mut quick = row.clone();
                blur_row(&mut quick, sigma, edge);
                assert!(quick == want, "round {round}: {n} pixels, {sigma}");
            }
        }
    }

    #[test]
    fn rozmycie_zachowuje_sume_i_srodek() {
        for sigma in [0.8, 1.9, 2.0, 3.0, 7.5] {
            let mut f: Flat = Flat { x: 0, y: 0, w: 101, h: 101, data: vec![0; 101 * 101] };
            (40..61).for_each(|y| f.data[y * 101 + 40..y * 101 + 61].fill(0xFFFF_FFFF));
            f.blur((sigma, sigma), Edge::Clear);
            let alpha = |x: usize, y: usize| (f.data[y * 101 + x] >> 24) as i32;
            let sum: i32 = (0..101 * 101).map(|i| (f.data[i] >> 24) as i32).sum();
            assert!((sum - 21 * 21 * 255).abs() < 21 * 21 * 6, "{sigma}: {sum}");
            assert!((alpha(30, 50) - alpha(70, 50)).abs() <= 1 && (alpha(50, 30) - alpha(30, 50)).abs() <= 1, "{sigma}: niesymetryczne");
        }
    }

    #[test]
    fn odbicie_na_krawedzi_nie_zmienia_jednolitego_tla() {
        let mut f: Flat = Flat { x: 0, y: 0, w: 9, h: 5, data: vec![0xFF20_4060; 45] };
        f.blur((6.0, 6.0), Edge::Mirror);
        assert!(f.data.iter().all(|&p| p == 0xFF20_4060));
    }

    #[test]
    fn tryby_mieszania() {
        let case = |mode, dst: u32, src: u32| {
            let mut d = dst;
            mix(&mut d, src, mode);
            d
        };
        assert_eq!(case(Blend::Multiply, 0xFFFF_8000, 0xFF80_8080), 0xFF80_4000);
        assert_eq!(case(Blend::Difference, 0xFFFF_FFFF, 0xFFFF_FFFF), 0xFF00_0000);
        assert_eq!(case(Blend::Screen, 0xFF00_0000, 0xFF12_3456), 0xFF12_3456);
        // Bez tła zostaje samo źródło.
        assert_eq!(case(Blend::Multiply, 0, 0x8040_2010), 0x8040_2010);
        assert_eq!(case(Blend::Luminosity, 0xFFFF_0000, 0xFF80_8080) >> 24, 255);
    }
}
