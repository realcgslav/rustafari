//! Rysowanie na procesorze. Lista zamienia się w polecenia w pikselach ekranu, a pasy obrazu powstają równolegle.

use crate::{
    crew::work_together,
    Images,
    damage::{self, Key, Last, Patch},
    effect::{self, Edge, Effect, Flat, Mix, Ready},
    film::{self, Still},
    haze::{Haze, Hazes, Side},
    list::{Draw, IDENTITY, List, Matrix, Tiling, matrix, mul},
    path::{Coverage, Edges, Path, Stroke, apply},
    photo::Photo,
    scene::{Fill, Node, Picture, Pixels, Scene},
    scroll::Motion,
    shape::{Rect, Shape},
    space::Plane,
};
mod surface;
pub use surface::{Brush, Paint, Region, Shade, Surface, packed, plain, trace};
use surface::{Sheet, Stamp};

use rf_css::{
    Color, Len,
    style::{Blend, BorderStyle, Composite, Gradient, GradientKind, Image, LineCap, LineJoin, LineStyle, RadialSize},
};
use rf_layout::{Frag, Id, Tree, Turn, spec, stretch};
use rf_text::{Bitmap, Fonts, Run};
use std::{
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

/// Widoczny fragment strony i to, co zmienia się bez zmiany listy poleceń.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub scroll: (f32, f32),
    /// Piksele ekranu na piksel CSS.
    pub scale: f32,
    /// Podświetlony tekst, posortowany po `owner`.
    pub marks: &'a [Mark],
    /// Kursor pisania: pole i prostokąt we współrzędnych układu.
    pub caret: Option<(Id, Rect)>,
    /// Pictures without pixels are decoded for this frame as long as they have at most this many of them together. The frame
    /// does without the rest.
    pub decode: u64,
    /// Suwaki okna w pikselach CSS okna.
    pub bars: [Option<Rect>; 2],
    /// Oddaje stronę z ramki o podanym numerze.
    pub inner: Option<Inside<'a>>,
}

pub type Inside<'a> = &'a dyn Fn(u64, &mut dyn FnMut(Inner));

/// Strona osadzona w innej. Maluje się tym samym przebiegiem, więc nie potrzebuje własnego obrazu.
pub struct Inner<'a> {
    pub list: &'a List,
    pub tree: &'a Tree,
    pub fonts: &'a Fonts,
    pub view: View<'a>,
    /// Czy dokument ma inne pochodzenie niż ten, w którym leży.
    pub foreign: bool,
}

/// Obraz w oknie albo w pobliżu.
#[derive(Clone)]
pub struct Seen {
    pub photo: Arc<Photo>,
    /// Potrzebne zmniejszenie, jak w `Photo::level`.
    pub level: u32,
    /// Odległość w wielkościach okna: zero to okno, a największa to `ZONES - 1`.
    pub zone: usize,
    /// Ramka, do której należy obraz. Zero to strona główna.
    pub frame: u64,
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
    /// The colour of the text itself, when it changes too.
    pub ink: Option<Color>,
    /// Whether the background takes the whole height of the row, not only of the letters.
    pub tall: bool,
}

/// How the system can show a film by itself, above the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Direct {
    /// Films begin and end on whole multiples of this.
    pub unit: f32,
    /// The part of the frame where they may be.
    pub area: Rect,
    /// What the window lays over the frame. A film under it has to be painted.
    pub covered: Vec<Rect>,
}

/// A film left out of the picture.
pub struct Spared {
    pub still: Arc<Still>,
    tile: Rect,
    /// What the system shows by itself. `None` when nothing lies on the film and whoever shows the frame copies its pixels.
    pub direct: Option<Shown>,
}

pub struct Shown {
    /// The part of the frame that the film covers.
    pub place: Rect,
    /// Which part of the film is there, from 0 to 1.
    pub part: Rect,
    /// What lies on it.
    pub lids: Vec<Lid>,
}

/// Something on top of a film that the system shows: controls, or what is around a round corner.
#[derive(Clone)]
pub struct Lid {
    /// Its place in the frame.
    pub place: Patch,
    /// Pixels with premultiplied transparency.
    pub px: Arc<Vec<u32>>,
}

/// The most lids for one film. Each is a surface of its own.
const LIDS: usize = 8;

/// Gotowy obraz w formacie ARGB, takim jakiego oczekuje system okien.
#[derive(Default)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
    /// Co zmieniło ostatnie malowanie. `None` oznacza cały obraz.
    pub fresh: Option<Vec<Patch>>,
    last: Option<Last>,
    /// Whether a film with nothing above it may stay out of `px`.
    lends: bool,
    /// Such a film.
    film: Option<Spared>,
    /// Whether the page has a film, so it is worth asking what the system can do with it.
    pub has_film: bool,
    /// Set when the system can show films by itself.
    pub direct: Option<Direct>,
    /// Groups with filters, valid for this issue of the memory of glyphs.
    filtered: (u64, Vec<Arc<Filtered>>),
}

impl Frame {
    pub fn new(w: usize, h: usize) -> Frame {
        Frame { w, h, ..Frame::default() }
    }

    /// One without the films that nothing lies on. They come straight from the decoder, so its rows have to be taken with `row`.
    pub fn lending() -> Frame {
        Frame { lends: true, ..Frame::default() }
    }

    /// Czyści obraz do bieli.
    pub fn blank(&mut self) {
        (self.fresh, self.last, self.film) = (None, None, None);
        self.px.clear();
        self.px.resize(self.w * self.h, 0xFFFF_FFFF);
    }

    /// Whether more ready pixels are kept for the next frame than a page at rest is worth.
    pub fn heavy(&self) -> bool {
        self.filtered.1.iter().map(|f| f.flat().data.len()).sum::<usize>() + self.last.as_ref().map_or(0, |l| l.ops.iter().map(Op::pixels).sum()) > SPARE
    }

    /// Forgets what would only make the next frame faster.
    pub fn rest(&mut self) {
        (self.last, self.filtered.1) = (None, vec![]);
    }

    /// The film that the system has to show, above this frame.
    pub fn film(&self) -> Option<(&Arc<Still>, &Shown)> {
        let f = self.film.as_ref()?;
        Some((&f.still, f.direct.as_ref()?))
    }

    /// Copies a part of row `y` that begins at `x`.
    pub fn row(&self, x: usize, y: usize, out: &mut [u32]) {
        let own = &self.px[y * self.w + x..][..out.len()];
        let film = self.film.as_ref().filter(|f| f.direct.is_none()).map(|f| (f.tile.x0 as usize, f.tile.y0 as usize, &f.still)).filter(|(_, y0, f)| (*y0..y0 + f.h as usize).contains(&y));
        let Some((x0, y0, film)) = film else { return out.copy_from_slice(own) };
        let a = x0.clamp(x, x + own.len());
        let b = (x0 + film.w as usize).clamp(a, x + own.len());
        out[..a - x].copy_from_slice(&own[..a - x]);
        out[b - x..].copy_from_slice(&own[b - x..]);
        if a < b {
            film.rows().row(a - x0, y - y0, &mut out[a - x..b - x]);
        }
    }

    /// The film that can stay out of the picture: the system shows it, or all of it is visible, in its own size, and nothing is
    /// painted above it.
    fn spared(&self, ops: &[Op], visible: &Rect, bare: bool) -> Option<Spared> {
        let i = ops.iter().rposition(|o| matches!(o.kind, OpKind::Image { texture: Texture::Film(_), .. })).filter(|_| self.lends)?;
        let OpKind::Image { tile, tiling, texture: Texture::Film(f), .. } = &ops[i].kind else { return None };
        if (tile.w(), tile.h()) != (f.w as f32, f.h as f32) || tiling.part.is_some() {
            return None;
        }
        let shown = self.direct.as_ref().filter(|_| !bare).and_then(|d| ops[i].apart(&ops[i + 1..], d));
        f.set_direct(shown.is_some());
        // The first pictures come as pixels, before the decoder has heard of it.
        let direct = shown.filter(|_| f.source().is_some());
        let plain = || tile.and(visible) == *tile && ops[i].hides(tile) && ops[i + 1..].iter().all(|o| o.bounds.and(&o.clip).and(tile).is_empty());
        (direct.is_some() || plain()).then(|| Spared { still: f.clone(), tile: *tile, direct })
    }

    /// Moves the picture by whole pixels, right and down when positive. What comes in at the edges is left as it was.
    fn carry(&mut self, dx: isize, dy: isize) {
        let (w, h) = (self.w, self.h);
        let long = w - dx.unsigned_abs();
        let row = |y: usize| {
            let from = y.checked_add_signed(-dy).filter(|y| *y < h)?;
            Some((from * w + (-dx).max(0) as usize, y * w + dx.max(0) as usize))
        };
        let mut one = |y: usize| {
            if let Some((from, to)) = row(y) {
                self.px.copy_within(from..from + long, to);
            }
        };
        if dy > 0 { (0..h).rev().for_each(&mut one) } else { (0..h).for_each(&mut one) }
    }

    /// Puts a place of `part` in.
    fn put(&mut self, part: &Flat, [x, y, w, h]: Patch) {
        for y in y..y + h {
            let from = (y - part.y as usize) * part.w + x - part.x as usize;
            self.px[y * self.w + x..][..w].copy_from_slice(&part.data[from..from + w]);
        }
    }
}

/// Obrazy glifów i złożonych rysunków wspólne dla kolejnych klatek.
pub struct Glyphs {
    /// Inny po każdym wyczyszczeniu pamięci.
    issue: u64,
    /// Klucz: krój, glif, wielkość, przesunięcie z obrotem i kolor tekstu, jeśli obraz od niego zależy.
    index: HashMap<(u32, u16, u32, u8, u32), Option<u32>>,
    list: Vec<Bitmap>,
    /// Fonty ze stron, których glify są w pamięci.
    web: Vec<Weak<dyn AsRef<[u8]> + Send + Sync>>,
    scenes: Vec<Drawn>,
    /// Blurred shadows of text. Blurring costs far more than laying the result down, and a shadow that only moves stays the same.
    shades: HashMap<Shadow, Arc<Pixels>>,
    hazes: Hazes,
}

/// What a blurred shadow is made from: its size, glyphs placed from its corner, colour and blur.
type Shadow = ((u32, u32), Vec<(u32, i32, i32)>, u32, u32);

impl Default for Glyphs {
    fn default() -> Glyphs {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Glyphs { issue: NEXT.fetch_add(1, Ordering::Relaxed), index: HashMap::new(), list: vec![], web: vec![], scenes: vec![], shades: HashMap::new(), hazes: Hazes::default() }
    }
}

/// Rysunek zapisany w pikselach. Znika po pierwszej klatce, w której go nie widać.
struct Drawn {
    scene: Rc<Scene>,
    pixels: Arc<Pixels>,
    used: bool,
}

/// Od tylu punktów ścieżek rysunek opłaca się zapamiętać w pikselach.
pub const HEAVY: usize = 1500;

const BAND: usize = 64;
/// How many ready pixels a page at rest may keep between frames.
const SPARE: usize = 256 << 10;
/// Suwak: półprzezroczysta szarość czytelna na jasnym i ciemnym tle.
const BAR: u32 = 0x8040_4040;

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

pub(crate) fn scale_px(c: u32, k: u32) -> u32 {
    let f = |v: u32| {
        let v = v * k + 0x0080_0080;
        ((v + ((v >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF
    };
    f(c & 0x00FF_00FF) | f((c >> 8) & 0x00FF_00FF) << 8
}

pub(crate) fn over(dst: &mut u32, src: u32) {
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

#[derive(PartialEq)]
pub(crate) struct Op {
    pub(crate) clip: Rect,
    /// Zaokrąglone obszary przycinania.
    rounded: Vec<Shape>,
    pub(crate) bounds: Rect,
    pub(crate) kind: OpKind,
}

impl Op {
    /// The number of ready pixels kept inside.
    fn pixels(&self) -> usize {
        let OpKind::Layer { content, .. } = &self.kind else { return 0 };
        let all = |ops: &[Op]| ops.iter().map(Op::pixels).sum::<usize>();
        match content {
            Content::Ops(ops) => all(ops),
            Content::Flat(f) => f.data.len(),
            Content::Kept(ops, f) => all(ops) + f.data.len(),
            Content::Filtered(f, _) => all(&f.ops) + f.flat().data.len(),
            Content::Over(o) => all(&o.ops),
        }
    }

    /// Moves the command by whole pixels. `false` when it can't be done simply, so the command has to be painted anew.
    pub(crate) fn shift(&mut self, by: (f32, f32)) -> bool {
        let rect = |r: &mut Rect| *r = slid(r, by);
        rect(&mut self.clip);
        rect(&mut self.bounds);
        self.rounded.iter_mut().for_each(|s| rect(&mut s.rect));
        match &mut self.kind {
            OpKind::Fill(s, _) => rect(&mut s.rect),
            OpKind::Border { outer: a, inner: b, .. } | OpKind::Shadow { shape: a, hole: b, .. } => [a, b].into_iter().for_each(|s| rect(&mut s.rect)),
            OpKind::Gradient { shape, tile, .. } | OpKind::Image { shape, tile, .. } => [&mut shape.rect, tile].into_iter().for_each(rect),
            OpKind::Glyphs(all, _) => all.iter_mut().for_each(|g| (g.1, g.2) = (g.1 + by.0 as i32, g.2 + by.1 as i32)),
            OpKind::Path { edges, ink: Ink::Flat(_), .. } => edges.iter_mut().for_each(|e| *e = [e[0] + by.0, e[1] + by.1, e[2] + by.0, e[3] + by.1]),
            OpKind::Layer { content: Content::Ops(ops), inverse: None, mask: None, .. } => return ops.iter_mut().fold(true, |all, o| o.shift(by) && all),
            OpKind::Layer { content: Content::Filtered(_, to), inverse: None, mask: None, .. } => *to = (to.0 + by.0, to.1 + by.1),
            _ => return false,
        }
        true
    }

    /// Whether both commands paint the same within `area`.
    pub(crate) fn paints_like(&self, o: &Op, area: &Rect) -> bool {
        let seen = |o: &Op| o.bounds.and(&o.clip).and(area);
        if seen(self) != seen(o) || self.rounded != o.rounded {
            return false;
        }
        match (&self.kind, &o.kind) {
            (
                OpKind::Layer { content: Content::Ops(a), opacity, inverse: None, mask: None, blend },
                OpKind::Layer { content: Content::Ops(b), opacity: p, inverse: None, mask: None, blend: c },
            ) => {
                let mut b = b.iter().filter(|o| !seen(o).is_empty());
                (opacity, blend) == (p, c) && a.iter().filter(|o| !seen(o).is_empty()).all(|a| b.next().is_some_and(|b| a.paints_like(b, area))) && b.next().is_none()
            }
            (a, b) => a == b,
        }
    }

    /// Whether nothing under the command can be seen anywhere in `area`, given in whole pixels.
    fn hides(&self, area: &Rect) -> bool {
        let over = |r: &Rect| r.and(area) == *area;
        let whole = |s: &Shape| over(&s.straight());
        self.rounded.iter().all(whole)
            && over(&self.clip)
            && match &self.kind {
                OpKind::Fill(s, c) => c >> 24 == 255 && whole(s),
                OpKind::Image { shape, tile, tiling, texture: Texture::Film(_) } => whole(shape) && over(tile) && tiling.part.is_none(),
                _ => false,
            }
    }

    /// Where the system can show this film by itself, and the places that something in `above` covers. Their pixels come later.
    fn apart(&self, above: &[Op], d: &Direct) -> Option<Shown> {
        let OpKind::Image { shape, tile, .. } = &self.kind else { return None };
        let round = || self.rounded.iter().chain([shape]);
        let place = round().fold(tile.and(&self.clip).and(&d.area), |r, s| r.and(&damage::pixels(&s.rect)));
        let whole = [place.x0, place.y0, place.x1, place.y1].iter().all(|v| (v / d.unit).fract() == 0.0);
        let on: Vec<Rect> = above.iter().map(|o| o.bounds.and(&o.clip).and(&place)).filter(|r| !r.is_empty()).collect();
        let covered = d.covered.iter().any(|r| !r.and(&place).is_empty());
        // Something that reads the film needs its pixels.
        if place.is_empty() || !whole || covered || above.iter().any(|o| waits(o) && !o.bounds.and(&o.clip).and(&place).is_empty()) {
            return None;
        }
        let corners = round().flat_map(|s| {
            let (r, [a, b, c, e]) = (s.rect, s.radii);
            let corners = [(r.x0, r.y0, a), (r.x1 - b.0, r.y0, b), (r.x1 - c.0, r.y1 - c.1, c), (r.x0, r.y1 - e.1, e)].map(|(x, y, (w, h))| Rect::new(x, y, w, h));
            // An edge between two pixels leaves something of what is under it.
            let inner = Rect { x0: r.x0.ceil(), y0: r.y0.ceil(), x1: r.x1.floor(), y1: r.y1.floor() };
            place.without(&inner).chain(corners)
        });
        let grid = |r: Rect| {
            let (low, high) = (|v: f32| (v / d.unit).floor() * d.unit, |v: f32| (v / d.unit).ceil() * d.unit);
            Rect { x0: low(r.x0), y0: low(r.y0), x1: high(r.x1), y1: high(r.y1) }.and(&place)
        };
        let mut lids: Vec<Rect> = corners.chain(on).map(grid).filter(|r| !r.is_empty()).collect();
        damage::merge(&mut lids, LIDS);
        let lids = lids.iter().map(|r| Lid { place: [r.x0 as usize, r.y0 as usize, r.w() as usize, r.h() as usize], px: Arc::default() }).collect();
        let (x, y) = (|v: f32| (v - tile.x0) / tile.w(), |v: f32| (v - tile.y0) / tile.h());
        Some(Shown { place, part: Rect { x0: x(place.x0), y0: y(place.y0), x1: x(place.x1), y1: y(place.y1) }, lids })
    }

    /// The part of `area` where a film hides everything under it, when it is worth painting on its own and isn't all of it.
    fn shuts(&self, area: &Rect) -> Option<Rect> {
        let OpKind::Image { shape, tile, texture: Texture::Film(_), .. } = &self.kind else { return None };
        let r = self.rounded.iter().fold(shape.straight(), |r, s| r.and(&s.straight())).and(tile).and(&self.clip).and(area);
        let r = Rect { x0: r.x0.ceil(), y0: r.y0.ceil(), x1: r.x1.floor(), y1: r.y1.floor() };
        (r.w() >= 64.0 && r.h() >= 1.0 && r != *area && self.hides(&r)).then_some(r)
    }

    /// The places in which the command differs from `old`, when it is known to be the same everywhere else.
    pub(crate) fn changes(&self, old: &Op) -> Option<Vec<Rect>> {
        if self.bounds != old.bounds {
            return None;
        }
        match (&self.kind, &old.kind) {
            (OpKind::Layer { content: Content::Filtered(a, (0.0, 0.0)), inverse: None, .. }, OpKind::Layer { content: Content::Filtered(b, (0.0, 0.0)), inverse: None, .. }) => {
                a.from.as_ref().filter(|f| f.0 == b.id && self.wraps_like(old)).map(|f| f.1.clone())
            }
            // The system shows the film, so its next picture changes nothing here.
            (OpKind::Image { shape, tile, tiling, texture: Texture::Film(_) }, OpKind::Image { shape: s, tile: t, tiling: g, texture: Texture::Film(b) }) => {
                let same = (self.clip, &self.rounded, shape, tile, tiling) == (old.clip, &old.rounded, s, t, g);
                (same && b.aside.load(Ordering::Relaxed) == film::APART).then(Vec::new)
            }
            (OpKind::Image { shape, tile, tiling, texture: Texture::Canvas(a) }, OpKind::Image { shape: s, tile: t, tiling: g, texture: Texture::Canvas(b) }) => {
                let same = a.from == b.id && (self.clip, &self.rounded, shape, tile, tiling) == (old.clip, &old.rounded, s, t, g);
                // Smoothing reads one more pixel on each side.
                let (kx, ky) = (tile.w() / a.size.0 as f32, tile.h() / a.size.1 as f32);
                let place = |r: &Rect| Rect { x0: tile.x0 + (r.x0 - 1.0) * kx, y0: tile.y0 + (r.y0 - 1.0) * ky, x1: tile.x0 + (r.x1 + 1.0) * kx, y1: tile.y0 + (r.y1 + 1.0) * ky };
                (same && tiling.repeat == (false, false) && tiling.part.is_none()).then(|| a.changed.iter().map(place).collect())
            }
            _ => None,
        }
    }

    /// Czy obie grupy różnią się tylko zawartością.
    pub(crate) fn wraps_like(&self, o: &Op) -> bool {
        let (OpKind::Layer { opacity, mask, blend, .. }, OpKind::Layer { opacity: p, mask: n, blend: c, .. }) = (&self.kind, &o.kind) else { return false };
        (self.clip, &self.rounded, opacity, mask, blend) == (o.clip, &o.rounded, p, n, c)
    }
}

#[derive(PartialEq)]
pub(crate) enum OpKind {
    Fill(Shape, u32),
    Border { outer: Shape, inner: Shape, widths: [f32; 4], colors: [u32; 4], styles: [BorderStyle; 4] },
    Shadow { shape: Shape, hole: Shape, haze: Arc<Haze>, color: u32 },
    Gradient { shape: Shape, tile: Rect, tiling: Tiling, ramp: Box<Ramp> },
    Image { shape: Shape, tile: Rect, tiling: Tiling, texture: Texture },
    Glyphs(Vec<(u32, i32, i32)>, u32),
    Path { edges: Vec<[f32; 4]>, even_odd: bool, crisp: bool, ink: Ink },
    /// Grupa z przezroczystością, maską lub obrotem. `inverse` prowadzi z ekranu do układu grupy.
    Layer { content: Content, opacity: f32, inverse: Option<Plane>, mask: Option<Mask>, blend: Mix },
}

/// Zawartość grupy: polecenia albo gotowe piksele, gdy potrzebny był cały jej obraz naraz.
#[derive(PartialEq)]
pub(crate) enum Content {
    Ops(Vec<Op>),
    Flat(Flat),
    /// Polecenia, które nie zmieniają się od klatki do klatki, razem z gotowymi pikselami.
    Kept(Vec<Op>, Arc<Flat>),
    /// A group with filters, and how far it has moved since its pixels were made.
    Filtered(Arc<Filtered>, (f32, f32)),
    Over(Box<Over>),
}

/// The ready pixels of a group with filters, kept for the next frames together with what they were made from.
pub(crate) struct Filtered {
    id: u64,
    ops: Vec<Op>,
    filters: Vec<Ready>,
    /// The next version of the group takes the pixels over when only a part of them changes.
    flat: Mutex<Arc<Flat>>,
    bounds: Rect,
    /// Where the pixels are right. Near an edge cut off by the window they lack what lies behind it.
    valid: Rect,
    /// The version this one was made from, and the places that differ.
    from: Option<(u64, Vec<Rect>)>,
}

impl PartialEq for Filtered {
    fn eq(&self, o: &Filtered) -> bool {
        self.id == o.id
    }
}

impl Filtered {
    fn flat(&self) -> Arc<Flat> {
        self.flat.lock().unwrap().clone()
    }
}

/// Treść elementu z `backdrop-filter`. Leży na przefiltrowanym obrazie tego, co pod nią, a on może sięgać
/// poza jeden pas ekranu, więc całość składa dopiero `paint`.
#[derive(PartialEq)]
pub(crate) struct Over {
    ops: Vec<Op>,
    shape: Shape,
    behind: Vec<Ready>,
    /// Filtry samego elementu.
    effects: Vec<Ready>,
    /// Obszar całej grupy i ta część kształtu, z której czyta tło.
    area: Rect,
    seen: Rect,
    /// Przejście z układu grupy na ekran, gdy jest inne niż przesunięcie.
    forward: Option<Plane>,
}

fn slid(r: &Rect, by: (f32, f32)) -> Rect {
    Rect { x0: r.x0 + by.0, y0: r.y0 + by.1, x1: r.x1 + by.0, y1: r.y1 + by.1 }
}

impl Content {
    fn bounds(&self) -> Option<Rect> {
        match self {
            Content::Ops(ops) | Content::Kept(ops, _) => union(ops),
            Content::Flat(f) => Some(f.rect()),
            Content::Filtered(f, by) => Some(slid(&f.bounds, *by)),
            Content::Over(o) => Some(o.area),
        }
    }
}

pub(crate) enum Texture {
    Ready(Arc<Pixels>),
    /// A picture of a film, which nothing shines through.
    Film(Arc<Still>),
    /// Rozkoduje go pierwszy wątek, który zacznie go malować.
    Photo(Arc<Photo>, u32),
    Canvas(Sheet),
}

impl PartialEq for Texture {
    fn eq(&self, o: &Texture) -> bool {
        match (self, o) {
            (Texture::Ready(a), Texture::Ready(b)) => Arc::ptr_eq(a, b),
            (Texture::Film(a), Texture::Film(b)) => Arc::ptr_eq(a, b),
            (Texture::Photo(a, k), Texture::Photo(b, l)) => k == l && Arc::ptr_eq(a, b),
            (Texture::Canvas(a), Texture::Canvas(b)) => a.id == b.id,
            _ => false,
        }
    }
}

#[derive(PartialEq)]
pub(crate) enum Ink {
    Flat(u32),
    /// Gradient, przezroczystość i przejście z ekranu do układu gradientu.
    Ramp(Arc<Ramp>, u32, Matrix),
    Stamp(Box<Stamp>),
    /// Wymazuje to, co jest pod spodem.
    Erase,
}

#[derive(PartialEq)]
pub(crate) struct Mask {
    /// Od warstwy na wierzchu do spodniej: polecenia, sposób łączenia i czy liczy się jasność zamiast alfy.
    layers: Vec<(Vec<Op>, Composite, bool)>,
}

/// Co gradient maluje poza zakresem od 0 do 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spread {
    Pad,
    Repeat,
    Reflect,
}

#[derive(PartialEq)]
pub struct Ramp {
    kind: RampKind,
    spread: Spread,
    table: Vec<u32>,
}

#[derive(PartialEq)]
pub enum RampKind {
    /// Współczynniki `t = x*a + y*b + c` względem kafelka.
    Linear(f32, f32, f32),
    /// Środek, promienie i początek kolorów.
    Radial(f32, f32, f32, f32, f32),
    /// Środek, kąt początkowy oraz początek i długość kolorów jako ułamki obrotu.
    Conic(f32, f32, f32, f32, f32),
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
            let t = first + span * k as f32 / (N - 1) as f32;
            // Pierwszy wpis to kolor przed początkiem, także gdy kilka punktów leży w tym samym miejscu.
            let j = if k == 0 { 0 } else { stops.partition_point(|s| s.0 <= t) }.clamp(1, n.max(2) - 1);
            let (a, b) = (&stops[j - 1], &stops[j.min(n - 1)]);
            let f = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { (k > 0) as u8 as f32 };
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

    /// Gradient CSS dla kafelka o podanym rozmiarze.
    pub fn new(g: &Gradient, current: Color, w: f32, h: f32, scale: f32) -> Ramp {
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
                (RampKind::Radial(cx, cy, rx.max(1e-3), ry.max(1e-3), 0.0), rx)
            }
            GradientKind::Conic { from, at: p } => {
                let (cx, cy) = at(p);
                (RampKind::Conic(cx, cy, from / 360.0, 0.0, 1.0), 360.0 * scale)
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
            // Położenie z dzielenia przez zero jest po prostu bardzo daleko.
            max = max.max(p.clamp(-1e6, 1e6));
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
        let color = |i: usize| g.stops[i].0.map_or([0.0; 4], |c| premultiplied(c.resolve(current)));
        let mut stops: Vec<(f32, [f32; 4])> = Vec::with_capacity(n);
        for i in 0..n {
            let at = pos[i].unwrap();
            if g.stops[i].0.is_some() {
                stops.push((at, color(i)));
                continue;
            }
            // Podpowiedź to miejsce, w którym kolory mieszają się po połowie. Przejście wygina się tak, by przez nie przejść.
            let (a, b) = (pos[i - 1].unwrap(), pos[i + 1].unwrap());
            let middle = ((at - a) / (b - a).max(1e-6)).clamp(0.0, 1.0);
            let (from, to) = (color(i - 1), color(i + 1));
            for k in 1..16 {
                let t = k as f32 / 16.0;
                let f = if middle <= 0.0 { 1.0 } else if middle >= 1.0 { 0.0 } else { t.powf(0.5f32.ln() / middle.ln()) };
                stops.push((a + (b - a) * t, std::array::from_fn(|c| from[c] + (to[c] - from[c]) * f)));
            }
        }
        let n = stops.len();
        let first = stops[0].0;
        if g.repeating && stops[n - 1].0 - first < 1e-6 {
            // Powtarzany odcinek bez długości ma jeden kolor, ten ostatni.
            stops.drain(..n - 1);
        }
        let span = (stops[stops.len() - 1].0 - first).max(1e-6);
        let norm = |c: f32| c / span;
        let kind = match kind {
            RampKind::Linear(a, b, c) => RampKind::Linear(norm(a), norm(b), norm(c - first)),
            RampKind::Radial(cx, cy, rx, ry, _) => RampKind::Radial(cx, cy, rx * span, ry * span, first / span),
            RampKind::Conic(cx, cy, from, ..) => RampKind::Conic(cx, cy, from, first, span),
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
            RampKind::Radial(cx, cy, rx, ry, start) => ((x - cx) / rx).hypot((y - cy) / ry) - start,
            RampKind::Conic(cx, cy, from, start, span) => (((x - cx).atan2(cy - y) / std::f32::consts::TAU - from).rem_euclid(1.0) - start) / span,
            RampKind::Cone { from, r, by, grow } => {
                // Największe `t`, dla którego punkt leży na okręgu pośrednim.
                let e = (x - from.0, y - from.1);
                let a = by.0 * by.0 + by.1 * by.1 - grow * grow;
                let b = e.0 * by.0 + e.1 * by.1 + r * grow;
                let c = e.0 * e.0 + e.1 * e.1 - r * r;
                let real = |t: &f32| r + grow * t >= 0.0;
                let d = b * b - a * c;
                let found = if a.abs() < 1e-6 {
                    Some(c / (2.0 * b)).filter(real)
                } else {
                    let root = d.max(0.0).sqrt() * a.signum();
                    [(b + root) / a, (b - root) / a].into_iter().find(real).filter(|_| a < 0.0 || d >= 0.0)
                };
                // Okręgi, które nie leżą jeden w drugim, zostawiają na zewnątrz stożka pustkę.
                let Some(t) = found else { return 0 };
                t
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
    frame: u64,
    part: Part,
    /// The limit from [`room`] for the group being drawn.
    room: f32,
    /// Only the bounds of the commands matter now, so no pixels are produced.
    probe: bool,
    /// Filtered groups of the last frame that this one hasn't used yet, and those of this frame.
    old: Vec<Arc<Filtered>>,
    made: Vec<Arc<Filtered>>,
    /// Whether other commands of the last frame stay, so its groups can't give their pixels away.
    held: bool,
}

/// The most pixels a single filtered image may have on a target of `area` pixels. Filters that need more work on a coarser grid.
fn room(area: f32) -> f32 {
    (area * 4.0).max(1e6)
}

/// The limit for groups seen in perspective and everything inside them.
const DEEP: f32 = 32e6;

/// Larger text shadows are too faint to see and would only take memory.
const FAINT: f32 = 256.0;

/// Filtry SVG nie działają na ramki z obcych stron, bo czas ich liczenia zdradza kolory. Taką grupę dzielimy na dwie.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    All,
    /// Bez obcych ramek.
    Own,
    Foreign,
}

/// Czy jest tu ramka z obcej strony, także wewnątrz innej ramki.
fn foreign(items: &[crate::Item], inner: Inside) -> bool {
    items.iter().any(|i| {
        let mut found = false;
        if let Draw::Image { picture: Picture::Frame(key), .. } = &i.draw {
            inner(*key, &mut |p| found = p.foreign || p.view.inner.is_some_and(|f| foreign(&p.list.items, f)));
        }
        found
    })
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
        // The piece of a line whose selected part has its background already.
        let mut under = None;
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
            if self.part == Part::Foreign && !matches!(item.draw, Draw::Layer { .. } | Draw::Image { picture: Picture::Frame(_), .. }) {
                continue;
            }
            let rounded = rounded.clone();
            let mut add = |bounds: Rect, kind: OpKind| {
                if !bounds.and(&clip).is_empty() {
                    out.push(Op { clip: tight(&clip, &bounds), rounded: rounded.clone(), bounds, kind });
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
                    add(bounds, OpKind::Shadow { shape, hole, haze: self.glyphs.hazes.get(&shape, sigma, *inset), color: pack(*color) });
                }
                Draw::Gradient { shape, tile, tiling, gradient, current } => {
                    let (shape, tile) = (snap(shape, m), snap(&(*tile).into(), if tiling.fixed { &self.screen } else { m }).rect);
                    if !shape.rect.and(&clip).is_empty() && !tile.is_empty() {
                        let ramp = Box::new(Ramp::new(gradient, *current, tile.w(), tile.h(), m[0]));
                        add(shape.rect, OpKind::Gradient { shape, tile, tiling: tiling.scaled(m), ramp });
                    }
                }
                Draw::Image { shape, tile, tiling, picture } => {
                    let size = tiling.view.unwrap_or((tile.w(), tile.h()));
                    let (shape, tile) = (snap(shape, m), snap(&(*tile).into(), if tiling.fixed { &self.screen } else { m }).rect);
                    let tiling = tiling.scaled(m);
                    let area = shape.rect.and(&clip);
                    let visible = !area.is_empty() && !tile.is_empty();
                    match picture {
                        Picture::Photo(p) if !tile.is_empty() => {
                            let Some(zone) = zones.iter().position(|z| !shape.rect.and(z).is_empty()) else { continue };
                            let level = p.level(tile.w(), tile.h());
                            self.seen.push(Seen { photo: p.clone(), level, zone, frame: self.frame });
                            // Ready pixels look the same whether the page is still loading or not, so they are the same command.
                            let ready = p.find(level).is_some() || p.quick(self.view.decode) && {
                                if visible && self.view.decode != u64::MAX {
                                    self.view.decode -= p.w as u64 * p.h as u64;
                                }
                                true
                            };
                            let texture = if ready { Some(Texture::Photo(p.clone(), level)) } else { p.any().map(Texture::Ready) };
                            if let Some(texture) = texture {
                                add(shape.rect, OpKind::Image { shape, tile, tiling, texture });
                            }
                        }
                        Picture::Scene(s) if s.overflow && !area.is_empty() || visible => {
                            let mut ops = self.picture(s, size, &tile, tiling, &area);
                            for op in &mut ops {
                                op.rounded = rounded.clone();
                                op.rounded.extend(Some(shape).filter(Shape::rounded));
                            }
                            out.extend(ops);
                        }
                        Picture::Canvas(c) if visible => {
                            let scale = (tile.w() / c.w as f32).max(tile.h() / c.h as f32);
                            let texture = if scale < 0.5 { c.pixels().map(|p| Texture::Ready(surface::shrunk(&p, Rect::ALL, scale).0)) } else { c.sheet().map(Texture::Canvas) };
                            if let Some(texture) = texture {
                                add(shape.rect, OpKind::Image { shape, tile, tiling, texture });
                            }
                        }
                        Picture::Film(f) if visible => {
                            if let Some(still) = f.film.paint(tile.w(), tile.h()) {
                                let scale = (tile.w() / still.w as f32).max(tile.h() / still.h as f32);
                                let texture = if scale < 0.5 { Texture::Ready(surface::shrunk(&still.pixels(), Rect::ALL, scale).0) } else { Texture::Film(still) };
                                add(shape.rect, OpKind::Image { shape, tile, tiling, texture });
                            }
                        }
                        Picture::Controls(f) if visible => {
                            if let Some(s) = &*f.controls.borrow() {
                                let mut ops = self.picture(s, size, &tile, tiling, &area);
                                ops.iter_mut().for_each(|op| op.rounded = rounded.clone());
                                out.extend(ops);
                            }
                        }
                        Picture::Frame(key) if !tile.is_empty() => {
                            let (ops, bare) = self.inside(*key, &tile, m, &zones.map(|z| z.and(&shape.rect)));
                            let mut ops = if bare && let Some(bounds) = union(&ops) {
                                // Mieszanie kolorów w ramce nie sięga strony, w której leży.
                                vec![Op { clip, rounded: vec![], bounds, kind: OpKind::Layer { content: Content::Ops(ops), opacity: 1.0, inverse: None, mask: None, blend: Mix::Blend(Blend::Normal) } }]
                            } else {
                                ops
                            };
                            for op in &mut ops {
                                op.rounded.extend(rounded.iter().chain(Some(&shape).filter(|s| s.rounded())));
                            }
                            out.extend(ops);
                        }
                        _ => {}
                    }
                }
                Draw::Text { owner, line, frag, color, dx, dy, blur } => {
                    let turn = self.tree.turn(*owner);
                    let row = (*owner, *line as usize);
                    let l = &self.tree.boxes[*owner].lines[row.1];
                    let Frag::Text { owner, x, y, runs, .. } = &l.frags[*frag as usize] else { continue };
                    let plain = (*dx, *dy, *blur) == (0.0, 0.0, 0.0);
                    let marks = if plain { self.marks_on(row, *frag, m) } else { vec![] };
                    if plain && under != Some((row, *frag)) {
                        marks.iter().for_each(|k| add(k.back.rect, OpKind::Fill(k.back.clone(), pack(k.color))));
                    }
                    // Letters that nobody sees can still be marked.
                    if color.a == 0 && marks.iter().all(|k| k.ink.is_none_or(|i| i.1.a == 0)) {
                        continue;
                    }
                    let size = self.tree.text_style(row, *owner).font_size;
                    let sigma = (blur * m[0] / 2.0).min(FAINT);
                    let far = [(sigma * 3.0).ceil(); 4];
                    let Some((bounds, g)) = self.text(runs, (x + dx, y + dy), turn, size, *color, m, &clip.grow(far)) else { continue };
                    if *blur <= 0.0 {
                        recolored(bounds, *color, &marks).into_iter().for_each(|(r, c)| add(r, OpKind::Glyphs(g.clone(), pack(c))));
                        continue;
                    }
                    let all = bounds.grow(far);
                    if all.and(&clip).is_empty() {
                        continue;
                    }
                    // The whole shadow is good for every next frame. Only a huge one is cut to what can be seen.
                    let bounds = if all.w() * all.h() <= self.area { all } else { damage::pixels(&all.and(&clip.grow(far))) };
                    let pixels = self.shade(g, bounds, pack(*color), sigma);
                    add(bounds, OpKind::Image { shape: bounds.into(), tile: bounds, tiling: Tiling::default(), texture: Texture::Ready(pixels) });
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
                        add(s.rect, OpKind::Fill(s, { let st = &self.tree.boxes[*id].style; pack(st.rare.caret_color.resolve(st.color)) }));
                    }
                }
                Draw::Path { path, color, width } => {
                    let mut edges = Edges::new(clip);
                    if *width > 0.0 { edges.stroke(path, &pen(*width), m) } else { edges.fill(path, m) }
                    add(edges.bounds, OpKind::Path { edges: edges.list, even_odd: false, crisp: false, ink: Ink::Flat(pack(*color)) });
                }
                Draw::Line { owner, line, frag, span, whole, y, thick, style, color, down, skip, exact, cast } => {
                    let l = &self.tree.boxes[*owner].lines[*line as usize];
                    let Frag::Text { owner: text, x, y: base, runs, .. } = &l.frags[*frag as usize] else { continue };
                    let marks = if *cast == Default::default() { self.marks_on((*owner, *line as usize), *frag, m) } else { vec![] };
                    // The background of selected text lies under its lines too, so the first of them paints it.
                    if !marks.is_empty() && under.replace(((*owner, *line as usize), *frag)) != Some(((*owner, *line as usize), *frag)) {
                        marks.iter().for_each(|k| add(k.back.rect, OpKind::Fill(k.back.clone(), pack(k.color))));
                    }
                    // Linię liczymy w pikselach, ale przed obrotem wiersza, a na końcu przenosi ją na ekran `to`.
                    let sigma = (cast.blur * m[0] / 2.0).min(FAINT);
                    let far = [(sigma * 3.0).ceil(); 4];
                    let (turn, screen) = (self.tree.turn(*owner), &clip.grow(far));
                    let (back, to) = (turn.inverse(), matrix(turn));
                    let (tx, ty) = back.point((m[4], m[5]));
                    let m = &[m[0], 0.0, 0.0, m[3], tx + cast.dx * m[0], ty + cast.dy * m[3]];
                    let clip = Rect::from(back.rect((screen.x0, screen.y0, screen.w(), screen.h())));
                    let place = |x: f32| (x * m[0] + m[4]).round();
                    let (x0, x1) = (place(span.0), place(span.1));
                    let thick = thick * m[0];
                    let (top, thick) = ((y * m[3] + m[5]).round(), if *exact || !matches!(style, LineStyle::Solid | LineStyle::Double) { thick.round() } else { thick.floor() }.max(1.0));
                    let reach = if matches!(style, LineStyle::Double | LineStyle::Wavy) { thick * 3.0 + 1.0 } else { 0.0 };
                    if x1 <= x0 || top - reach > clip.y1 || top + thick + reach < clip.y0 {
                        continue;
                    }
                    // Druga linia podwójnej leży dalej od liter, o grubość i piksel przerwy.
                    let next = if *down < 0.0 { -thick - 1.0 } else { thick + 1.0 };
                    let mut spans = vec![(x0, x1)];
                    if *skip {
                        let size = self.tree.text_style((*owner, *line as usize), *text).font_size;
                        let (a, b) = if *style == LineStyle::Wavy {
                            // Fala wychyla się o niecałe trzecie swojej wysokości sterującej.
                            let middle = top + thick / 2.0 + next;
                            (middle - thick * 1.5, middle + thick * 1.5)
                        } else if reach > 0.0 { (top.min(top + next), top.max(top + next) + thick) } else { (top, top + thick) };
                        if let Some((_, glyphs)) = self.text(runs, (*x, *base), Turn::default(), size, *color, m, &clip) {
                            // Szersza przerwa przy bardzo grubej linii odsłaniałaby za dużo.
                            self.cut_ink(&glyphs, (a as i32, b as i32), thick.min(13.0), &mut spans);
                        }
                    }
                    let mut path = Path::default();
                    let bar = |path: &mut Path, x: f32, y: f32, w: f32| path.extend(&Path::rect(x, y, w, thick, 0.0, 0.0), &IDENTITY);
                    let mut edges = Edges::new(*screen);
                    let (start, end) = (place(whole.0), place(whole.1));
                    // Grubość wzoru nad i pod linią, w której go przycinamy.
                    let mut over = 0.0;
                    match style {
                        LineStyle::Solid | LineStyle::Double => {
                            for &(a, b) in &spans {
                                bar(&mut path, a, top, b - a);
                                if *style == LineStyle::Double {
                                    bar(&mut path, a, top + next, b - a);
                                }
                            }
                            edges.fill(&path, &to);
                        }
                        LineStyle::Dashed | LineStyle::Dotted => {
                            let (dash, gap) = match style {
                                LineStyle::Dotted => (thick, thick),
                                _ if thick >= 3.0 => (thick * 2.0, thick),
                                _ => (thick * 3.0, thick * 2.0),
                            };
                            // Przerwa dopasowuje się tak, żeby linia kończyła się pełną kreską.
                            let long = end - start;
                            let n = ((long + gap) / (dash + gap)).floor().max(1.0);
                            let fit = |n: f32| if n > 1.0 { (long - n * dash) / (n - 1.0) } else { 0.0 };
                            let n = if fit(n + 1.0) > 0.0 && (fit(n + 1.0) - gap).abs() < (fit(n) - gap).abs() { n + 1.0 } else { n };
                            let step = dash + fit(n);
                            let first = ((x0 - start) / step).floor().max(0.0);
                            for i in first as i32..(((x1 - start) / step).ceil().min(n) as i32).max(first as i32) {
                                let x = start + step * i as f32;
                                if *style == LineStyle::Dotted && thick > 3.0 {
                                    path.extend(&Path::ellipse(x + thick / 2.0, top + thick / 2.0, thick / 2.0, thick / 2.0), &IDENTITY);
                                } else {
                                    bar(&mut path, x, top, dash.min(end - x));
                                }
                            }
                            edges.fill(&path, &to);
                        }
                        LineStyle::Wavy => {
                            // Rozmiar fali jak w Chromium.
                            let (step, high) = ((2.0 * thick + 0.5).round() + 0.5, (3.0 * thick + 0.5).round() + 0.5);
                            let middle = top + thick / 2.0 + if *down == 0.0 { 0.0 } else { next };
                            let mut x = start + ((x0 - start) / (2.0 * step)).floor() * 2.0 * step;
                            path.move_to((x, middle));
                            while x < x1 {
                                path.cubic_to((x + step, middle + high), (x + step, middle - high), (x + 2.0 * step, middle));
                                x += 2.0 * step;
                            }
                            edges.stroke(&path, &pen(thick), &to);
                            over = high + 2.0 * thick;
                        }
                    }
                    let ink = |edges, color| OpKind::Path { edges, even_odd: false, crisp: false, ink: Ink::Flat(pack(color)) };
                    // Wzór jest wspólny dla całej linii, więc każdy odcinek pokazuje tylko swoją część.
                    let parts = if matches!(style, LineStyle::Solid | LineStyle::Double) {
                        vec![edges.bounds]
                    } else {
                        let part = |&(a, b): &(f32, f32)| edges.bounds.and(&turn.rect((a, top - over, b - a, thick + 2.0 * over)).into());
                        spans.iter().map(part).collect()
                    };
                    if sigma <= 0.0 {
                        parts.iter().flat_map(|r| recolored(*r, *color, &marks)).for_each(|(r, c)| add(r, ink(edges.list.clone(), c)));
                        continue;
                    }
                    let ops: Vec<Op> = parts.into_iter().map(|bounds| Op { clip: bounds, rounded: vec![], bounds, kind: ink(edges.list.clone(), *color) }).collect();
                    if let Some(bounds) = union(&ops).map(|b| b.grow(far).and(screen)).filter(|b| !b.is_empty()) {
                        let mut flat = self.flatten(&ops, &bounds);
                        flat.blur((sigma, sigma), Edge::Clear);
                        add(bounds, OpKind::Layer { content: Content::Flat(flat), opacity: 1.0, inverse: None, mask: None, blend: Mix::Blend(Blend::Normal) });
                    }
                }
                Draw::Glyphs { x, y, size, color, runs, turn } => {
                    if let Some((bounds, g)) = self.text(runs, (*x, *y), *turn, *size, *color, m, &clip) {
                        add(bounds, OpKind::Glyphs(g, pack(*color)));
                    }
                }
                Draw::Layer { end, matrix, origin, fixed, fx, .. } => {
                    let base = if *fixed { moved(&self.screen, list.clips[item.clip as usize].total) } else { *m };
                    let full = mul(&base, &matrix.m);
                    let simple = matrix.flat() && full[1] == 0.0 && full[2] == 0.0 && full[0] > 0.0 && full[0] == full[3];
                    if fx.opacity <= 0.0 {
                        continue;
                    }
                    // Maska z obrazów i kształt z `clip-path`. `None`, gdy kształt nie zostawia nic widocznego.
                    let masked = |this: &mut Self, m: &Matrix, zones: &Zones| -> Option<(Option<Mask>, Option<Rect>)> {
                        let mut from = fx.mask.as_ref().map_or(*end, |k| k.start);
                        let mut mask = fx.mask.as_ref().map(|k| Mask {
                            layers: k.layers.iter().map(|&(end, how, luminance)| (this.lower(std::mem::replace(&mut from, end)..end, m, zones), how, luminance)).collect(),
                        });
                        let Some((path, even_odd)) = &fx.clip else { return Some((mask, None)) };
                        let visible = zones[0];
                        let mut edges = Edges::new(visible);
                        match path.as_rect().filter(|_| m[1] == 0.0 && m[2] == 0.0) {
                            // Prostokąt trafia w te same piksele co tło elementu, więc nie zostawia szarych brzegów.
                            Some(r) => edges.fill(&snap(&r.into(), m).path(), &IDENTITY),
                            None => edges.fill(path, m),
                        }
                        if edges.list.is_empty() {
                            return None;
                        }
                        let bounds = edges.bounds;
                        let kind = OpKind::Path { edges: edges.list, even_odd: *even_odd, crisp: false, ink: Ink::Flat(u32::MAX) };
                        let shape = vec![Op { clip: visible, rounded: vec![], bounds, kind }];
                        mask.get_or_insert_with(|| Mask { layers: vec![] }).layers.insert(0, (shape, Composite::Intersect, false));
                        Some((mask, Some(bounds)))
                    };
                    let (opacity, blend) = (fx.opacity, fx.blend);
                    let blended = |ops: &[Op]| ops.iter().any(|o| matches!(o.kind, OpKind::Layer { blend, .. } if blend != Mix::Blend(Blend::Normal)));
                    // Zawartość i maska korzystają z tego samego układu współrzędnych.
                    let group = |this: &mut Self, m: &Matrix, zones: &Zones, forward: Option<Plane>| -> Option<(Content, Option<Mask>, Rect)> {
                        let from = fx.mask.as_ref().map_or(*end, |k| k.start);
                        let own = cornered(m, *origin);
                        let far = [effect::reach(&fx.filter, &own); 4];
                        let wide = zones.map(|z| if z.is_empty() { z } else { z.grow(far) });
                        let graph = |list: &[Effect]| list.iter().any(|e| matches!(e, Effect::Graph(_)));
                        let split = this.part == Part::All && graph(&fx.filter) && this.view.inner.is_some_and(|f| foreign(&this.list.items[at + 1..from], f));
                        if split {
                            this.part = Part::Own;
                        }
                        let ops = this.lower(at + 1..from, m, &wide);
                        let above = split.then(|| {
                            this.part = Part::Foreign;
                            let ops = this.lower(at + 1..from, m, zones);
                            this.part = Part::All;
                            ops
                        });
                        let (mask, cut) = masked(this, m, zones)?;
                        let visible = &zones[0];
                        let secret = this.part == Part::Foreign;
                        let filter = if secret && graph(&fx.filter) { &[][..] } else { &fx.filter[..] };
                        let behind = fx.backdrop.as_ref().filter(|b| !secret && !(graph(&b.1) && this.view.inner.is_some_and(|f| foreign(&this.list.items[..at], f)))).map(|(shape, filters)| (snap(shape, m), filters));
                        let shapes = union(&ops).into_iter().chain(behind.as_ref().map(|b| b.0.rect)).reduce(|a, b| a.or(&b));
                        let mut bounds = effect::extent(filter, &own, shapes).into_iter().chain(above.as_deref().and_then(union)).reduce(|a, b| a.or(&b))?.and(&visible.grow(far));
                        if bounds.is_empty() {
                            return None;
                        }
                        // Tło elementu z `backdrop-filter` nie sięga poza grupę z efektami. Zwykła grupa go nie ogranicza.
                        let bounded = forward.is_some() || fx.bounded || mask.is_some() || opacity < 1.0 || blend != Blend::Normal || blended(&ops);
                        if this.probe {
                            return Some((Content::Ops(ops), mask, bounds));
                        }
                        let content = if let Some((shape, filters)) = behind {
                            let seen = shape.rect.and(&visible.grow([effect::reach(filters, &own); 4]));
                            let behind = ready(filters, &own, &seen, this.room());
                            Content::Over(Over { ops, shape, behind, effects: ready(filter, &own, &bounds, this.room()), area: bounds, seen, forward }.into())
                        } else if !filter.is_empty() || bounded && ops.iter().any(waits) {
                            // Filtry potrzebują sąsiednich pikseli, więc grupa powstaje w całości.
                            if let Some(above) = above {
                                let mut flat = this.flatten(&ops, &bounds);
                                flat.filter(&ready(filter, &own, &bounds, this.room()), Edge::Clear);
                                lay(&above, &this.glyphs.list, None, (flat.x, flat.y), flat.w, &mut flat.data);
                                Content::Flat(flat)
                            } else {
                                // A group little bigger than the window is made whole, so that it can be scrolled.
                                let all = effect::extent(filter, &own, shapes).unwrap_or_default();
                                if all.w() * all.h() <= this.area * 1.5 {
                                    bounds = all;
                                }
                                let side = |cut: bool, near: f32, far: f32| if cut { near } else { far };
                                let (all, seen, no) = (damage::pixels(&all), damage::pixels(&bounds), Rect::ALL);
                                let valid = Rect { x0: side(all.x0 < seen.x0, visible.x0, no.x0), y0: side(all.y0 < seen.y0, visible.y0, no.y0), x1: side(all.x1 > seen.x1, visible.x1, no.x1), y1: side(all.y1 > seen.y1, visible.y1, no.y1) };
                                let filters = ready(filter, &own, &bounds, this.room());
                                this.filtered(ops, filters, bounds, visible, valid)
                            }
                        } else {
                            Content::Ops(ops)
                        };
                        if let Some(cut) = cut {
                            bounds = bounds.and(&cut);
                        }
                        Some((content, mask, bounds))
                    };
                    // How much coarser the filters have to work. `bounds` is what the group covers, when it is known.
                    let scale = |this: &Self, m: &Matrix, visible: &Rect, bounds: Option<Rect>, forward: Option<Plane>| -> Option<f32> {
                        let room = this.room();
                        let own = cornered(m, *origin);
                        let near = |list: &[Effect]| visible.grow([effect::reach(list, &own); 4]);
                        let mut k: f32 = 1.0;
                        if !fx.filter.is_empty() {
                            k = effect::coarse(&fx.filter, &bounds.unwrap_or_else(|| near(&fx.filter)), room)?;
                        }
                        // Without a turn only the pixels of the screen are read.
                        if let Some((shape, list)) = fx.backdrop.as_ref().filter(|_| forward.is_some()) {
                            k = k.max(effect::coarse(list, &snap(shape, m).rect.and(&near(list)), room)?);
                        }
                        Some(k)
                    };
                    let bounded = |this: &mut Self, m: &Matrix, zones: &Zones, forward: Option<Plane>| -> Option<(Content, Option<Mask>, Rect, Option<Plane>)> {
                        let mut to = (*m, *zones, forward);
                        if !this.probe && scale(this, m, &zones[0], None, forward)? > 1.0 {
                            // The visible area alone is too big, but the group may still be small.
                            let seen = this.seen.len();
                            this.probe = true;
                            let found = group(this, m, zones, forward);
                            this.probe = false;
                            this.seen.truncate(seen);
                            let k = scale(this, m, &zones[0], Some(found?.2), forward)?;
                            if k > 1.0 {
                                // The grid starts at the corner of the element, so scrolling does not make it shimmer.
                                let [.., x, y] = cornered(m, *origin);
                                let small = [1.0 / k, 0.0, 0.0, 1.0 / k, -x / k, -y / k];
                                let big = Plane::from([k, 0.0, 0.0, k, x, y]);
                                to = (mul(&small, m), zones.map(|z| if z.is_empty() { z } else { map_bounds(&small, &z) }), Some(forward.unwrap_or(Plane::IDENTITY).after(&big)));
                            }
                        }
                        group(this, &to.0, &to.1, to.2).map(|(content, mask, bounds)| (content, mask, bounds, to.2))
                    };
                    // Under a wide blur nothing small is left, so the group is made on a coarse grid of its own. While it moves or grows,
                    // it is only read at another place or size.
                    let lens = if fx.mask.is_none() && fx.clip.is_none() && fx.backdrop.is_none() && matrix.flat() { effect::soft(&fx.filter, &full) } else { None };
                    let lens = lens.and_then(|g| {
                        let to = Plane::from(full).after(&Plane::from([1.0 / g, 0.0, 0.0, 1.0 / g, origin.0, origin.1]));
                        Some(([g, 0.0, 0.0, g, -origin.0 * g, -origin.1 * g], to, to.invert()?))
                    });
                    let found = if let Some((grid, forward, inverse)) = lens {
                        let source = zones.map(|z| if z.is_empty() { Rect::default() } else { inverse.bounds(&z) });
                        bounded(self, &grid, &source, Some(forward))
                    } else if simple {
                        bounded(self, &full, &zones, None)
                    } else if let Some((flat, forward)) = flattened(&base, matrix, &full, *origin)
                        && let Some(inverse) = forward.invert()
                    {
                        // Grupę rysujemy bez obrotu, a potem próbkujemy.
                        // Płaszczyzna widziana prawie z boku sięga nieskończenie daleko, a tam i tak nic nie widać.
                        // The limit lies around the point that is seen in the middle, which may be far from where it is on the screen.
                        let limit = |z: &Rect| {
                            let (x, y) = ((z.x0 + z.x1) / 2.0, (z.y0 + z.y1) / 2.0);
                            let (u, v) = inverse.apply((x, y)).filter(|_| forward.flat()).map_or((0.0, 0.0), |p| (p.0 - x, p.1 - y));
                            Rect { x0: z.x0 + u, y0: z.y0 + v, x1: z.x1 + u, y1: z.y1 + v }.grow([z.w().max(z.h()) * 4.0; 4])
                        };
                        let source = zones.map(|z| if z.is_empty() { Rect::default() } else { inverse.bounds(&z).and(&limit(&z)) });
                        // Perspective packs a big plane into a few pixels while its near end stays large, so it needs a finer grid.
                        let room = self.room;
                        if !forward.flat() {
                            self.room = room.max(DEEP);
                        }
                        let found = bounded(self, &flat, &source, Some(forward));
                        self.room = room;
                        found
                    } else {
                        continue;
                    };
                    let Some((content, mask, bounds, forward)) = found else { continue };
                    if let Some(forward) = forward {
                        let Some(inverse) = forward.invert() else { continue };
                        add(forward.bounds(&bounds), OpKind::Layer { content, opacity, inverse: Some(inverse), mask, blend: Mix::Blend(blend) });
                    } else {
                        match content {
                            Content::Ops(mut ops) if opacity >= 1.0 && mask.is_none() && blend == Blend::Normal && !blended(&ops) && !(fx.bounded && ops.iter().any(waits)) && (rounded.is_empty() || ops.iter().any(waits)) => {
                                ops.iter_mut().for_each(|o| o.rounded.extend(rounded.iter().cloned()));
                                out.extend(ops);
                            }
                            content => add(bounds, OpKind::Layer { content, opacity, inverse: None, mask, blend: Mix::Blend(blend) }),
                        }
                    }
                }
            }
        }
        out
    }

    /// Strona z ramki `key` w prostokącie `tile`. Zwraca też, czy jej kolory mieszają się tylko między sobą.
    fn inside(&mut self, key: u64, tile: &Rect, m: &Matrix, zones: &Zones) -> (Vec<Op>, bool) {
        let mut out = (Vec::new(), false);
        let Some(inner) = self.view.inner else { return out };
        inner(key, &mut |p| {
            // Obca ramka należy cała do jednej części, a z własnej bierzemy to samo co ze strony.
            let part = match self.part {
                Part::Own if p.foreign => return,
                Part::Foreign if p.foreign => Part::All,
                part => part,
            };
            let k = m[0];
            let screen = [k, 0.0, 0.0, k, tile.x0, tile.y0];
            let page = [k, 0.0, 0.0, k, tile.x0 - (p.view.scroll.0 * k).round(), tile.y0 - (p.view.scroll.1 * k).round()];
            let mut own = Lower { list: p.list, tree: p.tree, fonts: p.fonts, glyphs: self.glyphs, seen: std::mem::take(&mut self.seen), screen, view: p.view, area: self.area, frame: key, part, room: self.room, probe: self.probe, old: std::mem::take(&mut self.old), made: std::mem::take(&mut self.made), held: self.held };
            let mut ops = Vec::new();
            let fill = |r: Rect, color: u32| Op { clip: zones[0], rounded: vec![], bounds: r, kind: OpKind::Fill(r.into(), color) };
            // Ramka bez własnego tła jest przezroczysta.
            if p.list.backed && part != Part::Foreign && !tile.and(&zones[0]).is_empty() {
                ops.push(fill(*tile, pack(p.list.background)));
            }
            ops.extend(own.lower(0..p.list.items.len(), &page, zones));
            (self.seen, self.old, self.made) = (own.seen, own.old, own.made);
            for r in p.view.bars.into_iter().flatten() {
                ops.push(fill(snap(&r.into(), &screen).rect, BAR));
            }
            out = (ops, p.list.bare);
        });
        out
    }

    fn room(&self) -> f32 {
        if self.probe { 0.0 } else { self.room }
    }

    /// Maluje polecenia do osobnego obrazu obszaru `bounds`.
    fn flatten(&self, ops: &[Op], bounds: &Rect) -> Flat {
        let mut flat = Flat::empty(&if self.probe { Rect::default() } else { *bounds });
        paint(ops, &self.glyphs.list, 0, (flat.x, flat.y), flat.w, &mut flat.data);
        flat
    }

    /// Runs the filters on the painted `ops`. What an earlier frame has ready is used again: all of it when the group is the same or
    /// has only moved, otherwise everything but the places that differ.
    fn filtered(&mut self, mut ops: Vec<Op>, filters: Vec<Ready>, bounds: Rect, visible: &Rect, valid: Rect) -> Content {
        let new = |ops, filters, flat: Arc<Flat>, from| {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            Filtered { id: NEXT.fetch_add(1, Ordering::Relaxed), ops, filters, flat: Mutex::new(flat), bounds, valid, from }
        };
        let need = bounds.and(visible);
        let whole = |v: f32| v.fract() == 0.0;
        for i in 0..self.old.len() {
            let f = &self.old[i];
            if f.ops.len() != ops.len() || f.filters != filters {
                continue;
            }
            let by = f.ops.first().zip(ops.first()).map_or((0.0, 0.0), |(a, b)| (b.bounds.x0 - a.bounds.x0, b.bounds.y0 - a.bounds.y0));
            // A filter with a place of its own, such as a light, doesn't move along.
            if !(whole(by.0) && whole(by.1)) || by != (0.0, 0.0) && effect::spread(&filters).is_none() {
                continue;
            }
            let right = slid(&f.valid, by);
            if right.and(&need) != need {
                continue;
            }
            let back = (-by.0, -by.1);
            let same = f.ops == ops || by != (0.0, 0.0) && ops.iter_mut().fold(true, |all, o| o.shift(back) && all) && f.ops == ops;
            if same {
                let f = self.old.remove(i);
                self.made.push(f.clone());
                return Content::Filtered(f, by);
            }
            if by != (0.0, 0.0) {
                ops.iter_mut().for_each(|o| _ = o.shift(by));
            }
        }
        // The version with the least to repair.
        let far = effect::spread(&filters).filter(|_| !ops.iter().any(waits));
        let broken = |f: &Filtered| {
            let mut found = Vec::new();
            damage::changed(&f.ops, &ops, &bounds, &mut found);
            let far = far.filter(|_| f.bounds == bounds && f.filters == filters)?;
            damage::spread(found, far, &bounds, ops.len())
        };
        let best = self.old.iter().enumerate().filter_map(|(i, f)| Some((i, broken(f)?))).min_by(|a, b| damage::total(&a.1).total_cmp(&damage::total(&b.1)));
        let made = if let Some((i, places)) = best {
            let old = self.old.remove(i);
            // Without `held` only this memory and the last frame have it, and that one won't be painted any more.
            let mut flat = if !self.held && Arc::strong_count(&old) <= 2 { std::mem::replace(&mut *old.flat.lock().unwrap(), Flat::empty(&Rect::default()).into()) } else { old.flat() };
            let own = Arc::make_mut(&mut flat);
            let (glyphs, reach) = (&self.glyphs.list, [far.unwrap_or_default(); 4]);
            let parts = effect::share(places.iter().map(|r| r.grow(reach).and(&bounds)).collect(), |r| {
                let mut part = Flat::empty(r);
                Canvas::new(part.x, part.y, part.w, &mut part.data).run(&ops, glyphs);
                part.filter(&filters, Edge::Clear);
                part
            });
            places.iter().zip(&parts).for_each(|(r, part)| own.patch(part, (0, 0), r));
            new(ops, filters, flat, Some((old.id, places)))
        } else {
            let mut flat = self.flatten(&ops, &bounds);
            flat.filter(&filters, Edge::Clear);
            new(ops, filters, flat.into(), None)
        };
        let made = Arc::new(made);
        self.made.push(made.clone());
        Content::Filtered(made, (0.0, 0.0))
    }

    /// The blurred picture of glyphs, taken from an earlier frame when there is one.
    fn shade(&mut self, mut g: Vec<(u32, i32, i32)>, bounds: Rect, color: u32, sigma: f32) -> Arc<Pixels> {
        let at = (bounds.x0 as i32, bounds.y0 as i32);
        g.iter_mut().for_each(|g| (g.1, g.2) = (g.1 - at.0, g.2 - at.1));
        let key = ((bounds.w() as u32, bounds.h() as u32), g, color, sigma.to_bits());
        if let Some(p) = self.glyphs.shades.get(&key) {
            return p.clone();
        }
        let own = Rect::new(0.0, 0.0, bounds.w(), bounds.h());
        let mut flat = self.flatten(&[Op { clip: own, rounded: vec![], bounds: own, kind: OpKind::Glyphs(key.1.clone(), color) }], &own);
        flat.blur((sigma, sigma), Edge::Clear);
        let pixels = Arc::new(Pixels { w: flat.w as u32, h: flat.h as u32, data: flat.data });
        if !self.probe {
            self.glyphs.shades.insert(key, pixels.clone());
        }
        pixels
    }

    /// Grupa, która się rusza, ale w środku jest taka sama jak w poprzedniej klatce, maluje swoją treść tylko raz.
    fn keep(&self, old: &[Op], new: &mut [Op]) {
        for (a, b) in old.iter().zip(new) {
            let (OpKind::Layer { content: was, .. }, OpKind::Layer { content: now @ Content::Ops(_), .. }) = (&a.kind, &mut b.kind) else { continue };
            let Content::Ops(ops) = now else { continue };
            let flat = match was {
                Content::Kept(o, flat) if o == ops => flat.clone(),
                Content::Ops(o) if o == ops => match union(ops) {
                    Some(r) if r.w() * r.h() <= self.area => self.flatten(ops, &r).into(),
                    _ => continue,
                },
                _ => continue,
            };
            *now = Content::Kept(std::mem::take(ops), flat);
        }
    }

    /// The marked stretches of a piece of a line, on the screen.
    fn marks_on(&self, row: (Id, usize), frag: u32, m: &Matrix) -> Vec<Marked> {
        let l = &self.tree.boxes[row.0].lines[row.1];
        let Frag::Text { owner, x, y, w, runs } = &l.frags[frag as usize] else { return vec![] };
        let (owner, w, turn) = (*owner, *w, self.tree.turn(row.0));
        let marks = self.view.marks;
        let marks = marks[marks.partition_point(|k| k.owner < owner)..].iter().take_while(|k| k.owner == owner);
        if marks.clone().next().is_none() {
            return vec![];
        }
        let k = self.fonts.metrics(&spec(self.tree.text_style(row, owner)));
        let (top, bottom) = (y - k.ascent, y + k.descent);
        marks.filter_map(|k| Some((k, stretch(runs, w, k.from as usize, k.to as usize)?))).map(|(k, (x0, x1))| {
            // Selected rows meet each other, however far apart they are.
            let (top, bottom) = if k.tall { (top.min(l.y), bottom.max(l.y + l.h)) } else { (top, bottom) };
            let place = |x0: f32, x1: f32, over: f32| snap(&Rect::from(turn.rect((x + x0, top - over, x1 - x0, bottom - top + 2.0 * over))).into(), m);
            // Letters reach out of their row, and the first and the last one also to the sides.
            let far = 4.0 * l.h;
            let ink = place(if x0 <= 0.5 { -far } else { x0 }, if x1 >= w - 0.5 { w + far } else { x1 }, far);
            Marked { back: place(x0, x1, 0.0), ink: k.ink.map(|c| (ink.rect, c)), color: k.color }
        }).collect()
    }

    /// Rysunek o rozmiarze `size` pikseli CSS w kafelku na ekranie.
    fn picture(&mut self, s: &Rc<Scene>, size: (f32, f32), tile: &Rect, tiling: Tiling, area: &Rect) -> Vec<Op> {
        let repeat = tiling.repeat;
        let step = (tile.w() + tiling.gap.0, tile.h() + tiling.gap.1);
        let (w, h) = (tile.w(), tile.h());
        // Rysunek, który wychodzi poza pudełko, nie znika razem z nim.
        let ratio = |a: f32, b: f32| if b > 0.0 { a / b } else { self.view.scale };
        let place = |x: f32, y: f32| mul(&[ratio(w, size.0), 0.0, 0.0, ratio(h, size.1), x, y], &s.matrix(size.0, size.1));
        let mut out = Vec::new();
        if s.overflow {
            nodes(&s.nodes, &place(tile.x0, tile.y0), area, self.room(), &mut out);
            return out;
        }
        if self.probe {
            return vec![Op { clip: *area, rounded: vec![], bounds: if repeat == (false, false) { *tile } else { *area }, kind: OpKind::Fill((*tile).into(), 0) }];
        }
        let count = |repeat: bool, from: f32, to: f32, start: f32, size: f32| {
            if repeat { ((from - start) / size).floor() as i32..((to - start) / size).ceil() as i32 } else { 0..1 }
        };
        let (xs, ys) = (count(repeat.0, area.x0, area.x1, tile.x0, step.0), count(repeat.1, area.y0, area.y1, tile.y0, step.1));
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
                scene(s, &place(0.0, 0.0), &Rect::new(0.0, 0.0, w, h), &Rect::new(0.0, 0.0, w, h), self.room(), &mut out);
                let mut data = vec![0; pw as usize * ph as usize];
                paint(&out, &self.glyphs.list, 0, (0, 0), pw as usize, &mut data);
                let pixels = Arc::new(Pixels { w: pw, h: ph, data });
                self.glyphs.scenes.push(Drawn { scene: s.clone(), pixels: pixels.clone(), used: true });
                pixels
            };
            let shape = if repeat == (false, false) { tile.and(area) } else { *area };
            return vec![Op { clip: *area, rounded: vec![], bounds: shape, kind: OpKind::Image { shape: shape.into(), tile: *tile, tiling, texture: Texture::Ready(pixels) } }];
        }
        for (x, y) in ys.flat_map(|y| xs.clone().map(move |x| (x, y))) {
            let own = Rect::new(tile.x0 + x as f32 * step.0, tile.y0 + y as f32 * step.1, w, h);
            scene(s, &place(own.x0, own.y0), &own, area, self.room(), &mut out);
        }
        out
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

    /// Usuwa z linii miejsca, w których przecinają ją litery. Zamiast liczyć kontury, patrzymy na gotowe obrazki glifów.
    fn cut_ink(&self, glyphs: &[(u32, i32, i32)], (top, bottom): (i32, i32), gap: f32, spans: &mut Vec<(f32, f32)>) {
        for &(i, gx, gy) in glyphs {
            let g = &self.glyphs.list[i as usize];
            let (w, step) = (g.width as usize, if g.color { 4 } else { 1 });
            let rows = (top - gy).clamp(0, g.height as i32) as usize..(bottom - gy).clamp(0, g.height as i32) as usize;
            let inked = |x: usize| rows.clone().any(|y| g.data[(y * w + x) * step + step - 1] > 96);
            let Some(first) = (0..w).find(|&x| inked(x)) else { continue };
            let last = (0..w).rfind(|&x| inked(x)).unwrap_or(first);
            let (a, b) = ((gx + first as i32) as f32 - gap, (gx + last as i32 + 1) as f32 + gap);
            *spans = spans.iter().flat_map(|&(x0, x1)| [(x0, x1.min(a)), (x0.max(b), x1)]).filter(|s| s.1 > s.0).collect();
        }
    }
}

/// Rysunek z tłem w prostokącie `own`.
fn scene(s: &Scene, m: &Matrix, own: &Rect, area: &Rect, room: f32, out: &mut Vec<Op>) {
    let clip = own.and(area);
    if let Some(c) = s.back.filter(|_| !clip.is_empty()) {
        out.push(Op { clip, rounded: vec![], bounds: *own, kind: OpKind::Fill((*own).into(), pack(c)) });
    }
    nodes(&s.nodes, m, &clip, room, out);
}

/// Zamienia rysunek wektorowy na polecenia. `room` is the limit from [`room`], zero when only
/// the bounds matter.
fn nodes(list: &[Node], m: &Matrix, clip: &Rect, room: f32, out: &mut Vec<Op>) {
    if clip.is_empty() {
        return;
    }
    for n in list {
        let mut add = |bounds: Rect, kind: OpKind| {
            if !bounds.and(clip).is_empty() {
                out.push(Op { clip: tight(clip, &bounds), rounded: vec![], bounds, kind });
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
                        nodes(&s.nodes, &mul(&full, &s.matrix(*w, *h)), &place.and(clip), room, out);
                        continue;
                    }
                    _ => continue,
                };
                let straight = full[1] == 0.0 && full[2] == 0.0 && full[0] > 0.0 && full[3] > 0.0;
                let (sx, sy) = (full[0].hypot(full[1]), full[2].hypot(full[3]));
                let tile = if straight { snap(&place.into(), &IDENTITY).rect } else { Rect::new(0.0, 0.0, (w * sx).ceil().max(1.0), (h * sy).ceil().max(1.0)) };
                // Rysunek z obrazami jest rzadki, więc nie powstaje na raty.
                let texture = Texture::Photo(photo.clone(), photo.level(tile.w(), tile.h()));
                let image = OpKind::Image { shape: tile.into(), tile, tiling: Tiling::default(), texture };
                if straight {
                    add(tile, image);
                } else if let Some(inverse) = invert(&mul(&full, &[w / tile.w(), 0.0, 0.0, h / tile.h(), 0.0, 0.0])) {
                    let ops = vec![Op { clip: tile, rounded: vec![], bounds: tile, kind: image }];
                    add(place, OpKind::Layer { content: Content::Ops(ops), opacity: 1.0, inverse: Some(inverse.into()), mask: None, blend: Mix::Blend(Blend::Normal) });
                }
            }
            Node::Filter { nodes: list, effects, matrix } => {
                let full = mul(m, matrix);
                // Miary filtrów są w układzie elementu, więc obróconą grupę filtrujemy przed obrotem.
                let straight = full[1] == 0.0 && full[2] == 0.0 && full[0] > 0.0 && full[3] > 0.0;
                let plain = if straight { full } else { [full[0].hypot(full[1]), 0.0, 0.0, full[2].hypot(full[3]), 0.0, 0.0] };
                // Matrices of the element and of its way to the screen, then the space and the area to draw in, on a grid `k` times coarser.
                let grid = |k: f32| {
                    let own = if k > 1.0 { [plain[0] / k, 0.0, 0.0, plain[3] / k, 0.0, 0.0] } else { plain };
                    let turn = mul(&full, &invert(&own)?);
                    let inverse = if straight && k <= 1.0 { None } else { Some(invert(&turn)?) };
                    let (inner, area) = inverse.map_or((*m, *clip), |i| (mul(&i, m), map_bounds(&i, clip)));
                    Some((own, turn, inverse, inner, area.grow([effect::reach(effects, &own); 4])))
                };
                let draw = |own: &Matrix, inner: &Matrix, area: &Rect, room: f32| {
                    let mut ops = Vec::new();
                    nodes(list, inner, area, room, &mut ops);
                    let bounds = effect::extent(effects, own, union(&ops)).map(|b| b.and(area)).filter(|b| !b.is_empty())?;
                    Some((ops, bounds))
                };
                let result = || {
                    let mut at = grid(1.0)?;
                    if room > 0.0 && effect::coarse(effects, &at.4, room)? > 1.0 {
                        let k = effect::coarse(effects, &draw(&at.0, &at.3, &at.4, 0.0)?.1, room)?;
                        if k > 1.0 {
                            at = grid(k)?;
                        }
                    }
                    let (own, turn, inverse, inner, area) = at;
                    let (ops, bounds) = draw(&own, &inner, &area, room)?;
                    let content = if room > 0.0 {
                        let mut flat = painted(&ops, &bounds);
                        flat.filter(&ready(effects, &own, &bounds, room), Edge::Clear);
                        Content::Flat(flat)
                    } else {
                        Content::Ops(ops)
                    };
                    let place = if inverse.is_some() { map_bounds(&turn, &bounds) } else { bounds };
                    Some((place, OpKind::Layer { content, opacity: 1.0, inverse: inverse.map(Plane::from), mask: None, blend: Mix::Blend(Blend::Normal) }))
                };
                if let Some((place, kind)) = result() {
                    add(place, kind);
                }
            }
            Node::Group { nodes: inner, opacity, mask } => {
                let mut ops = Vec::new();
                nodes(inner, m, clip, room, &mut ops);
                let Some(bounds) = union(&ops) else { continue };
                let mask = mask.as_ref().and_then(|(shape, luminance)| {
                    let mut ops = Vec::new();
                    nodes(shape, m, clip, room, &mut ops);
                    (!covers(&ops, &bounds.and(clip))).then(|| Mask { layers: vec![(ops, Composite::Add, *luminance)] })
                });
                if *opacity >= 1.0 && mask.is_none() {
                    out.extend(ops);
                } else {
                    add(bounds, OpKind::Layer { content: Content::Ops(ops), opacity: *opacity, inverse: None, mask, blend: Mix::Blend(Blend::Normal) });
                }
            }
        }
    }
}

/// Obraz obszaru `bounds` z poleceń rysunku. W rysunkach nie ma glifów, bo tekst jest w nich ścieżką.
fn painted(ops: &[Op], bounds: &Rect) -> Flat {
    let mut flat = Flat::empty(bounds);
    paint(ops, &[], 0, (flat.x, flat.y), flat.w, &mut flat.data);
    flat
}

/// Układ elementu, którego róg leży w `origin`. Na ekranie róg trafia na pełny piksel, tak jak krawędzie pudełek.
fn cornered(m: &Matrix, (x, y): (f32, f32)) -> Matrix {
    [m[0], 0.0, 0.0, m[3], (x * m[0] + m[4]).round(), (y * m[3] + m[5]).round()]
}

/// Filtry gotowe do wykonania w obszarze `area`. `m` to przejście z układu elementu na ekran.
fn ready(effects: &[Effect], m: &Matrix, area: &Rect, room: f32) -> Vec<Ready> {
    let picture = |list: &Vec<Node>| {
        let mut ops = Vec::new();
        nodes(list, m, area, room, &mut ops);
        painted(&ops, &union(&ops).unwrap_or_default())
    };
    let one = |e: &Effect| match e {
        Effect::Plain(f) => Ready::Plain(f.clone(), (m[0], m[3])),
        Effect::Graph(p) => Ready::Graph(p.graph.clone(), p.images.iter().map(picture).collect(), *m),
    };
    effects.iter().map(one).collect()
}

/// Obraz rozciągnięty na `w` na `h` pikseli: wiersze pikseli, z których liczy się tylko alfa.
pub(crate) fn stretched(image: &Image, picture: Images, (w, h): (usize, usize)) -> Option<Vec<u32>> {
    let mut out = vec![0; w * h];
    match image {
        Image::Gradient(g) => {
            let ramp = Ramp::new(g, Color::BLACK, w as f32, h as f32, 1.0);
            out.iter_mut().enumerate().for_each(|(i, px)| *px = ramp.at((i % w) as f32 + 0.5, (i / w) as f32 + 0.5));
        }
        Image::Url(u) => match picture(u)? {
            Picture::Photo(p) => {
                let p = p.get(0);
                let (pw, ph) = (p.w as usize, p.h as usize);
                out.iter_mut().enumerate().for_each(|(i, px)| *px = p.data[(i / w * 2 + 1) * ph / (h * 2) * pw + (i % w * 2 + 1) * pw / (w * 2)]);
            }
            Picture::Scene(s) => {
                let mut ops = Vec::new();
                nodes(&s.nodes, &s.matrix(w as f32, h as f32), &Rect::new(0.0, 0.0, w as f32, h as f32), room((w * h) as f32), &mut ops);
                paint(&ops, &[], 0, (0, 0), w, &mut out);
            }
            _ => return None,
        },
        _ => return None,
    }
    Some(out)
}

/// Zwykły obrys o ostrych złączach.
fn pen(width: f32) -> Stroke {
    Stroke { width, cap: LineCap::Butt, join: LineJoin::Miter, miter: 4.0, dashes: vec![], offset: 0.0, dots: true }
}

/// Czy maska to jeden prostokąt, który zakrywa cały obszar `b0`. Programy graficzne dodają takie do każdej ikony.
fn covers(mask: &[Op], b0: &Rect) -> bool {
    let [Op { kind: OpKind::Path { edges, ink: Ink::Flat(0xFFFF_FFFF | 0xFF00_0000), .. }, .. }] = mask else { return false };
    let [a, b] = edges.as_slice() else { return false };
    let vertical = |e: &[f32; 4]| e[0] == e[2] && e[1].min(e[3]) <= b0.y0 && e[1].max(e[3]) >= b0.y1;
    vertical(a) && vertical(b) && a[0].min(b[0]) <= b0.x0 && a[0].max(b[0]) >= b0.x1
}

/// Przycinanie, które nic nie obcina, zależy od samego polecenia, a nie od tego, ile strony akurat widać.
/// A mark on the screen: its background and the area in which letters and lines take its colour.
struct Marked {
    back: Shape,
    color: Color,
    ink: Option<(Rect, Color)>,
}

/// Splits what is drawn between the colours of the marks it crosses. Each place is drawn once, so the edges of the old colour
/// don't show around the new one.
fn recolored(bounds: Rect, color: Color, marks: &[Marked]) -> Vec<(Rect, Color)> {
    let (mut rest, mut out) = (vec![bounds], vec![]);
    // The last mark lies on top. One without its own colour leaves what is under it.
    for (s, c) in marks.iter().rev().filter_map(|k| k.ink) {
        out.extend(rest.iter().map(|r| (r.and(&s), c)).filter(|r| !r.0.is_empty()));
        rest = rest.iter().flat_map(|r| r.without(&s)).collect();
    }
    out.extend(rest.into_iter().map(|r| (r, color)));
    out
}

fn tight(clip: &Rect, bounds: &Rect) -> Rect {
    let own = damage::pixels(bounds);
    if own.and(clip) == own { own } else { *clip }
}

fn union(ops: &[Op]) -> Option<Rect> {
    ops.iter().map(|o| o.bounds.and(&o.clip)).reduce(|a, b| a.or(&b))
}

/// Przenosi kształt na ekran i wyrównuje krawędzie do pikseli, żeby były ostre.
/// Układ, w którym maluje się grupę bez obrotu, i przejście z niego na ekran. Grupa ma skalę celu,
/// żeby powiększony tekst i krawędzie zostały ostre. `origin` to róg elementu.
fn flattened(base: &Matrix, matrix: &Plane, full: &Matrix, origin: (f32, f32)) -> Option<(Matrix, Plane)> {
    if !matrix.flat() {
        return Some((*base, Plane::from(*base).after(matrix).after(&invert(base)?.into())));
    }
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
    let m: Matrix = std::array::from_fn(|i| near(m[i], if i < 4 { 1e-6 } else { 2e-3 }));
    Some((flat, m.into()))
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
    /// Pixels from one row to the next. A place painted straight in a wider picture has more of them than its width.
    stride: usize,
    px: &'a mut [u32],
    coverage: Coverage,
}

/// Whether the chosen bits of all pixels have this value.
#[inline(always)]
fn all(px: &[u32], bits: u32, value: u32) -> bool {
    px.iter().fold(0, |d, p| d | (p & bits ^ value)) == 0
}

/// Goes over two rows eight pixels at a time. Whole groups that are empty or solid can then skip the arithmetic,
/// and the rest is a loop of a known length, which the compiler turns into vector instructions.
#[inline(always)]
fn eights(a: &mut [u32], b: &[u32], f: impl Fn(&mut [u32], &[u32])) {
    let ((a, a_rest), (b, b_rest)) = (a.as_chunks_mut::<8>(), b.as_chunks::<8>());
    a.iter_mut().zip(b).for_each(|(a, b)| f(a, b));
    f(a_rest, b_rest);
}

/// A row of pixels read from a picture `w` pixels wide, like [`sample`] would at `x`, `x + dx` and so on, all at the height `y`.
/// Two rows of the picture are mixed into one with the opacity, which is then read across. `mixed` is a memory to use again.
fn sample_row(data: &[u32], w: usize, (x, y): (f32, f32), dx: f32, opacity: f32, extend: bool, mixed: &mut Vec<[f32; 4]>, out: &mut [u32]) {
    let far = x + dx * (out.len().max(1) - 1) as f32;
    let (top, h) = ((y - 0.5).floor(), (data.len() / w.max(1)) as i32);
    let fy = y - 0.5 - top;
    // The columns between which the row lies. One more on each side is the edge once more, or nothing.
    let from = ((x.min(far) - 0.5).floor() as i32).clamp(-1, w as i32 - 1);
    let to = ((x.max(far) - 0.5).floor() as i32 + 1).clamp(from + 1, w as i32);
    let inside = from.max(0)..(to + 1).min(w as i32);
    let edge = (inside.start - from) as usize;
    mixed.clear();
    mixed.resize((to - from + 1) as usize, [0.0; 4]);
    for (row, k) in [(top as i32, (1.0 - fy) * opacity), (top as i32 + 1, fy * opacity)] {
        let row = if extend { row.clamp(0, h - 1) } else { row };
        if !(0..h).contains(&row) || k == 0.0 {
            continue;
        }
        let start = row as usize * w;
        for (o, c) in mixed[edge..].iter_mut().zip(&data[start + inside.start as usize..start + inside.end as usize]) {
            let c = c.to_le_bytes();
            (0..4).for_each(|i| o[i] += c[i] as f32 * k);
        }
    }
    if extend {
        let last = edge + inside.len() - 1;
        (0..edge).for_each(|i| mixed[i] = mixed[edge]);
        (last + 1..mixed.len()).for_each(|i| mixed[i] = mixed[last]);
    }
    // Only the places between the first and the last of these columns, so the loop has nothing to check.
    let last = mixed.len() - 2;
    let place = |i: usize| x + i as f32 * dx - 0.5 - from as f32;
    let within = |i: &usize| (0.0..=last as f32 + 1.0).contains(&place(*i));
    let Some(a) = (0..out.len()).find(within) else { return };
    let b = (a..out.len()).rev().find(within).map_or(a, |i| i + 1);
    for (i, px) in out[a..b].iter_mut().enumerate() {
        let x = place(a + i);
        let at = (x as u32 as usize).min(last);
        *px = across(&mixed[at], &mixed[at + 1], x - at as f32);
    }
}

/// Lays a row of ready pixels on another one, with opacity `k` of 255.
fn lay_row(row: &mut [u32], src: &[u32], k: u32) {
    eights(row, src, |px, c| {
        if all(c, !0, 0) {
        } else if k >= 255 && all(c, 0xFF00_0000, 0xFF00_0000) {
            px.copy_from_slice(c);
        } else {
            px.iter_mut().zip(c).for_each(|(px, &c)| over(px, scale_px(c, k.min(255))));
        }
    });
}

impl<'a> Canvas<'a> {
    fn new(x: i32, y: i32, w: usize, px: &'a mut [u32]) -> Self {
        Canvas { x, y, w, stride: w, px, coverage: Coverage::default() }
    }

    fn h(&self) -> usize {
        // The last row may end where the place does.
        (self.px.len() + self.stride - self.w) / self.stride.max(1)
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
        let h = self.h() as i32;
        let (x0, x1) = ((b.x0.floor() as i32).max(self.x), (b.x1.ceil() as i32).min(self.x + self.w as i32));
        let (y0, y1) = ((b.y0.floor() as i32).max(self.y), (b.y1.ceil() as i32).min(self.y + h));
        if x0 >= x1 {
            return;
        }
        for y in y0..y1 {
            let start = (y - self.y) as usize * self.stride;
            f(y, x0, &mut self.px[start + (x0 - self.x) as usize..start + (x1 - self.x) as usize]);
        }
    }

    /// Wypełnia kształt kolorem z `color`. Wnętrze idzie szybką drogą bez liczenia pokrycia.
    fn fill(&mut self, op: &Op, shape: &Shape, color: impl Fn(f32, f32) -> u32, flat: Option<u32>) {
        self.fill_rows(op, shape, &color, |y, x0, row| match flat {
            Some(c) if c >> 24 == 255 => row.fill(c),
            Some(c) => row.iter_mut().for_each(|px| over(px, c)),
            None => row.iter_mut().enumerate().for_each(|(i, px)| over(px, color((x0 + i as i32) as f32 + 0.5, y as f32 + 0.5))),
        });
    }

    /// Fills a shape: `color` gives single pixels at its edge, and `inside` paints whole rows between them.
    fn fill_rows(&mut self, op: &Op, shape: &Shape, color: impl Fn(f32, f32) -> u32, mut inside: impl FnMut(i32, i32, &mut [u32])) {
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
            if a < b {
                inside(y, a, &mut row[(a - x0) as usize..(b - x0) as usize]);
            }
        });
    }

    fn area(&self) -> Rect {
        Rect::new(self.x as f32, self.y as f32, self.w as f32, self.h() as f32)
    }

    /// Copies a picture of a film straight from the decoder's memory. `false` when it isn't shown in its own size.
    fn film(&mut self, op: &Op, shape: &Shape, tile: &Rect, tiling: &Tiling, p: &Still) -> bool {
        if (tile.w(), tile.h()) != (p.w as f32, p.h as f32) || tiling.part.is_some() {
            return false;
        }
        // The picture may be narrower or lower than its element, or stick out of it.
        let op = &Op { clip: op.clip.and(tile), rounded: op.rounded.clone(), bounds: op.bounds, kind: OpKind::Fill(*shape, 0) };
        match p.aside.load(Ordering::Relaxed) {
            film::SHOWN => {}
            film::LEFT | film::APART => return true,
            c => {
                self.fill(op, shape, |_, _| c, Some(c));
                return true;
            }
        }
        let (rows, x0, y0) = (p.rows(), tile.x0 as i32, tile.y0 as i32);
        let one = |x: f32, y: f32| {
            let mut c = [0];
            rows.row((x as i32 - x0) as usize, (y as i32 - y0) as usize, &mut c);
            c[0]
        };
        self.fill_rows(op, shape, one, |y, x, row| rows.row((x - x0) as usize, (y - y0) as usize, row));
        true
    }

    /// Paints on top of `background`, or of what is there already. What a later command hides completely isn't painted at all.
    fn run_on(&mut self, background: Option<u32>, ops: &[Op], glyphs: &[Bitmap]) {
        let own = self.area();
        let first = ops.iter().rposition(|o| o.hides(&own));
        if let Some(f) = ops[first.map_or(0, |i| i + 1)..].iter().rev().find_map(|o| o.shuts(&own)) {
            // Pages like to put a poster or a glow behind a film, and those cost much more than the film.
            let beside = Rect { y0: f.y0, y1: f.y1, ..own };
            for r in [Rect { y1: f.y0, ..own }, Rect { x1: f.x0, ..beside }, f, Rect { x0: f.x1, ..beside }, Rect { y0: f.y1, ..own }] {
                if !r.is_empty() {
                    let start = (r.y0 - own.y0) as usize * self.stride + (r.x0 - own.x0) as usize;
                    let (w, h) = (r.w() as usize, r.h() as usize);
                    let px = &mut self.px[start..][..(h - 1) * self.stride + w];
                    Canvas { stride: self.stride, ..Canvas::new(r.x0 as i32, r.y0 as i32, w, px) }.run_on(background, ops, glyphs);
                }
            }
            return;
        }
        if let (None, Some(c)) = (first, background) {
            let w = self.w;
            self.px.chunks_mut(self.stride.max(1)).for_each(|row| row[..w].fill(c));
        }
        self.run(&ops[first.unwrap_or(0)..], glyphs);
    }

    fn run(&mut self, ops: &[Op], glyphs: &[Bitmap]) {
        let own = self.area();
        for op in ops {
            if op.bounds.and(&op.clip).and(&own).is_empty() {
                continue;
            }
            match &op.kind {
                OpKind::Fill(s, c) => self.fill(op, s, |_, _| *c, Some(*c)),
                OpKind::Gradient { shape, tile, tiling, ramp } => {
                    let color = |x: f32, y: f32| wrap(x - tile.x0, y - tile.y0, tile, tiling).map_or(0, |(x, y)| ramp.at(x, y));
                    self.fill(op, shape, color, None);
                }
                OpKind::Image { shape, tile, tiling, texture } => {
                    let pixels = match texture {
                        Texture::Ready(p) => p.clone(),
                        Texture::Film(p) => {
                            if self.film(op, shape, tile, tiling, p) {
                                continue;
                            }
                            p.pixels()
                        }
                        Texture::Photo(p, level) => p.get(*level),
                        Texture::Canvas(s) => {
                            let Some(p) = s.pixels.upgrade() else { continue };
                            p
                        }
                    };
                    let (kx, ky) = (pixels.w as f32 / tile.w(), pixels.h as f32 / tile.h());
                    let exact = (kx - 1.0).abs() < 1e-4 && (ky - 1.0).abs() < 1e-4;
                    let r = shape.rect.and(&op.clip);
                    let once = r.and(tile) == r && !tiling.near && tiling.part.is_none();
                    let color = |x: f32, y: f32| {
                        let Some((x, y)) = wrap(x - tile.x0, y - tile.y0, tile, tiling) else { return 0 };
                        if exact {
                            return pixels.data[(y as u32).min(pixels.h - 1) as usize * pixels.w as usize + (x as u32).min(pixels.w - 1) as usize];
                        }
                        let (mut x, mut y) = (x * kx, y * ky);
                        if tiling.near {
                            (x, y) = (x.floor() + 0.5, y.floor() + 0.5);
                        }
                        if let Some(p) = &tiling.part {
                            let (w, h) = (pixels.w as f32, pixels.h as f32);
                            // Wycinek cieńszy od piksela ma kolor ze swojego środka.
                            let keep = |v: f32, a: f32, b: f32| if b - a > 1.0 { v.clamp(a + 0.5, b - 0.5) } else { (a + b) / 2.0 };
                            (x, y) = (keep(x, p.x0 * w, p.x1 * w), keep(y, p.y0 * h, p.y1 * h));
                        }
                        sample(&pixels.data, pixels.w as i32, pixels.h as i32, x, y, true)
                    };
                    if !once || pixels.data.is_empty() {
                        self.fill(op, shape, color, None);
                        continue;
                    }
                    // Whole rows between the edges of the shape are copied, or stretched.
                    let (w, h) = (pixels.w as usize, pixels.h as usize);
                    let (mut mixed, mut out) = (Vec::new(), Vec::new());
                    self.fill_rows(op, shape, color, |y, x0, row| {
                        let (x, y) = (x0 as f32 + 0.5 - tile.x0, y as f32 + 0.5 - tile.y0);
                        if exact {
                            let start = (y as usize).min(h - 1) * w + x as usize;
                            if x as usize + row.len() <= w {
                                return lay_row(row, &pixels.data[start..start + row.len()], 255);
                            }
                        }
                        out.clear();
                        out.resize(row.len(), 0);
                        sample_row(&pixels.data, w, (x * kx, y * ky), kx, 1.0, true, &mut mixed, &mut out);
                        lay_row(row, &out, 255);
                    });
                }
                OpKind::Border { outer, inner, widths, colors, styles } => self.border(op, outer, inner, widths, colors, styles),
                OpKind::Shadow { shape, hole, haze, color } => self.shadow(op, shape, hole, haze, *color),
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
                OpKind::Layer { content, .. } => self.layer(op, content, glyphs),
            }
        }
    }

    /// The shadow of a box: around `hole`, or inside it.
    fn shadow(&mut self, op: &Op, shape: &Shape, hole: &Shape, haze: &Haze, color: u32) {
        let (columns, lines) = haze.sides(&shape.rect);
        let area = op.bounds.and(&op.clip).and(&self.area());
        if area.is_empty() {
            return;
        }
        let some = |s: &Side, a: f32, b: f32| s.at(a.floor() as i32)..s.at(b.ceil() as i32 - 1) + 1;
        let used = some(&columns, area.x0, area.x1);
        let mut look = haze.look(used.clone(), some(&lines, area.y0, area.y1));
        self.rows(op, &op.bounds, |y, x0, row| {
            let (x1, cy, steps) = (x0 + row.len() as i32, y as f32 + 0.5, look.row(lines.at(y)));
            let at = |x: i32| columns.at(x) - used.start;
            // Pixels at round edges are counted one by one.
            let exact = |row: &mut [u32], a: i32, b: i32| {
                for x in a.max(x0)..b.min(x1) {
                    let cx = x as f32 + 0.5;
                    let clip = op.rounded.iter().fold(1.0, |k, s| k * s.coverage(cx, cy));
                    let inside = hole.coverage(cx, cy);
                    let part = if haze.inset { inside } else { 1.0 - inside };
                    if clip * part > 0.0 {
                        blend(&mut row[(x - x0) as usize], color, part * steps[at(x)] as f32 / 255.0 * clip);
                    }
                }
            };
            let (from, to) = op.rounded.iter().fold((x0, x1), |(a, b), s| {
                let (c, d) = s.solid(cy);
                (a.max(c), b.min(d))
            });
            let quick = |row: &mut [u32], a: i32, b: i32| {
                let (a, b) = (a.max(x0), b.min(x1));
                let (c, d) = (a.max(from), b.min(to));
                if c >= d {
                    return exact(row, a, b);
                }
                exact(row, a, c);
                exact(row, d, b);
                for (i, (a, b)) in columns.stretches(c, d).into_iter().enumerate().filter(|(_, (a, b))| a < b) {
                    let px = &mut row[(a - x0) as usize..(b - x0) as usize];
                    // Nothing and everything come out exactly, too, so no pixel has to be asked what it is.
                    if i % 2 == 0 {
                        let c = scale_px(color, steps[at(a)] as u32);
                        px.iter_mut().for_each(|px| over(px, c));
                    } else {
                        px.iter_mut().zip(&steps[at(a)..]).for_each(|(px, &k)| over(px, scale_px(color, k as u32)));
                    }
                }
            };
            // The columns the hole touches in this row, and those it covers whole.
            let r = &hole.rect;
            let (a, b) = if cy > r.y0 && cy < r.y1 && r.x0 < r.x1 { (r.x0 as i32, r.x1 as i32) } else { (x1, x1) };
            let (c, d) = if a < b { hole.solid(cy) } else { (b, b) };
            let (c, d) = if c < d { (c, d) } else { (b, b) };
            exact(row, a, c);
            exact(row, d, b);
            if haze.inset {
                quick(row, c, d);
            } else {
                quick(row, x0, a);
                quick(row, b, x1);
            }
        });
    }

    /// Nakłada grupę o zawartości `content`.
    fn layer(&mut self, op: &Op, content: &Content, glyphs: &[Bitmap]) {
        let OpKind::Layer { opacity, inverse, mask, blend: mode, .. } = &op.kind else { return };
        let area = op.bounds.and(&op.clip).and(&self.area());
        let source = inverse.map_or(area, |m| m.bounds(&area).grow([1.0; 4]).and(&content.bounds().unwrap_or_default().grow([1.0; 4])));
        if source.is_empty() {
            return;
        }
        let mut part = Flat::empty(&source);
        let (x, y, w, h) = (part.x, part.y, part.w, part.h);
        match content {
            Content::Ops(ops) => Canvas::new(x, y, w, &mut part.data).run(ops, glyphs),
            Content::Flat(f) => part.copy(f, (0, 0)),
            Content::Kept(_, f) => part.copy(f, (0, 0)),
            Content::Filtered(f, by) => part.copy(&f.flat(), (by.0 as i32, by.1 as i32)),
            Content::Over(_) => {}
        }
        let mut data = part.data;
        let mut mask = mask.as_ref().map(|m| m.alpha(x, y, w, h, glyphs));
        if !mode.clears() && let Some(mask) = mask.take() {
            eights(&mut data, &mask, |px, a| {
                if !(all(a, !0, 255) || all(px, !0, 0)) {
                    px.iter_mut().zip(a).filter(|p| *p.0 != 0).for_each(|(px, &a)| *px = scale_px(*px, a));
                }
            });
        }
        // An upright group with nothing special about it goes on in whole rows.
        if inverse.is_none() && op.rounded.is_empty() && matches!(mode, Mix::Blend(Blend::Normal)) {
            let k = (opacity * 255.0 + 0.5) as u32;
            return self.rows(op, &area, |cy, x0, row| {
                let from = (cy - y) as usize * w + (x0 - x) as usize;
                lay_row(row, &data[from..from + row.len()], k);
            });
        }
        // One that is only larger or smaller goes in rows too.
        if let Some(m) = inverse
            && m.flat()
            && (m.m[1], m.m[2]) == (0.0, 0.0)
            && op.rounded.is_empty()
            && matches!(mode, Mix::Blend(Blend::Normal))
        {
            let [dx, _, _, dy, ex, ey] = m.m;
            let (mut mixed, mut out) = (Vec::new(), Vec::new());
            return self.rows(op, &area, |cy, x0, row| {
                out.clear();
                out.resize(row.len(), 0);
                let from = ((x0 as f32 + 0.5) * dx + ex - x as f32, (cy as f32 + 0.5) * dy + ey - y as f32);
                sample_row(&data, w, from, dx, *opacity, false, &mut mixed, &mut out);
                lay_row(row, &out, 255);
            });
        }
        self.each(op, &area, |cx, cy, clip, px| {
            let c = match inverse {
                None => data[(cy as i32 - y) as usize * w + (cx as i32 - x) as usize],
                Some(m) => m.apply((cx, cy)).map_or(0, |p| sample(&data, w as i32, h as i32, p.0 - x as f32, p.1 - y as f32, false)),
            };
            match mode {
                Mix::Blend(Blend::Normal) if c == 0 => {}
                Mix::Blend(Blend::Normal) => blend(px, c, clip * opacity),
                _ if mode.clears() => {
                    // Tam, gdzie obszar jest widoczny tylko częściowo, zostaje część tego, co było.
                    let k = mask.as_ref().map_or(255, |m| m[(cy as i32 - y) as usize * w + (cx as i32 - x) as usize]);
                    let k = (clip * k as f32 + 0.5) as u32;
                    let old = *px;
                    mode.apply(px, scale_px(c, (opacity * 255.0 + 0.5) as u32));
                    if k < 255 {
                        *px = scale_px(*px, k) + scale_px(old, 255 - k);
                    }
                }
                _ => mode.apply(px, scale_px(c, (clip * opacity * 255.0 + 0.5) as u32)),
            }
        });
    }

    fn path(&mut self, op: &Op, edges: &[[f32; 4]], even_odd: bool, crisp: bool, ink: &Ink) {
        let mut coverage = std::mem::take(&mut self.coverage);
        let mut top = None;
        let area = op.bounds.and(&op.clip);
        let bottom = (self.y as f32 + self.h() as f32).min(area.y1.ceil());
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
                    Ink::Stamp(s) => s.at((start + i as i32) as f32 + 0.5, y as f32 + 0.5),
                    Ink::Erase => 0,
                };
                let px = &mut row[range];
                match ink {
                    Ink::Erase => px.iter_mut().enumerate().for_each(|(i, px)| {
                        let (cx, cy) = ((start + i as i32) as f32 + 0.5, y as f32 + 0.5);
                        let k = op.rounded.iter().fold(k as f32, |k, s| k * s.coverage(cx, cy));
                        *px = scale_px(*px, 255 - (k + 0.5) as u32);
                    }),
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
        // Dwie linie zaokrąglonej ramki to dwie osobne ramki, każda z własnymi promieniami.
        if outer.rounded() && styles.iter().zip(w).all(|(s, w)| *s == BorderStyle::Double && *w >= 3.0) {
            let at = |k: f32| outer.grow(w.map(|w| -(w * k).round()));
            let line = w.map(|w| (w / 3.0).round());
            self.border(op, outer, &at(1.0 / 3.0), &line, colors, &[BorderStyle::Solid; 4]);
            return self.border(op, &at(2.0 / 3.0), inner, &line, colors, &[BorderStyle::Solid; 4]);
        }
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
            self.rows(op, &bounds, |y, x0, row| {
                let y = y as f32 + 0.5;
                let end = x0 + row.len() as i32;
                // Between round corners most of a row lies inside the frame, where there is nothing to paint.
                let (a, b) = inner.solid(y);
                let (a, b) = if a < b { (a.clamp(x0, end), b.clamp(x0, end)) } else { (end, end) };
                for i in (x0..a).chain(b..end) {
                    let x = i as f32 + 0.5;
                    let k = outer.coverage(x, y) * (1.0 - inner.coverage(x, y));
                    let k = op.rounded.iter().fold(k, |k, s| if k > 0.0 { k * s.coverage(x, y) } else { k });
                    if k > 0.0 {
                        blend(&mut row[(i - x0) as usize], color(x, y), k);
                    }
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
        for (ops, how, luminance) in self.layers.iter().rev() {
            let mut data = vec![0u32; w * h];
            Canvas::new(x, y, w, &mut data).run(ops, glyphs);
            // The colour is already multiplied by alpha, so the luminance is too. The weights add up to one, so white gives 255.
            if *luminance {
                data.iter_mut().for_each(|c| *c = ((*c >> 16 & 255) * 13927 + (*c >> 8 & 255) * 46885 + (*c & 255) * 4725 + 0x8000) >> 16);
            } else {
                data.iter_mut().for_each(|c| *c >>= 24);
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
fn wrap(x: f32, y: f32, tile: &Rect, t: &Tiling) -> Option<(f32, f32)> {
    let one = |v: f32, size: f32, repeat: bool, gap: f32| {
        if (0.0..size).contains(&v) { Some(v) } else { repeat.then(|| v.rem_euclid(size + gap)).filter(|v| *v < size) }
    };
    Some((one(x, tile.w(), t.repeat.0, t.gap.0)?, one(y, tile.h(), t.repeat.1, t.gap.1)?))
}

/// Bilinear sampling. Outside the picture there is the colour of its edge or transparency. [`sample_row`] counts in the same way.
fn sample(data: &[u32], w: i32, h: i32, x: f32, y: f32, extend: bool) -> u32 {
    let (x, y) = (x - 0.5, y - 0.5);
    // `f32::floor` is a call into the C library on the oldest supported processors.
    let floor = |v: f32| v as i32 - (v < (v as i32) as f32) as i32;
    let (ix, iy) = (floor(x), floor(y));
    let (fx, fy) = (x - ix as f32, y - iy as f32);
    let at = |x: i32, y: i32| {
        if extend || (0..w).contains(&x) && (0..h).contains(&y) { data[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize] } else { 0 }
    };
    let [a, b, c, d] = [at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1)];
    // Most of a picture is even.
    if a == b && c == d && a == c {
        return a;
    }
    let mix = |a: u32, b: u32| {
        let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
        std::array::from_fn(|i| a[i] as f32 * (1.0 - fy) + b[i] as f32 * fy)
    };
    across(&mix(a, c), &mix(b, d), fx)
}

/// The colour between two others, rounded to whole numbers.
#[inline(always)]
fn across(a: &[f32; 4], b: &[f32; 4], t: f32) -> u32 {
    // Added to 2^23, a number has its whole part in its lowest bits. A cast would check for overflow, one channel at a time.
    let c: [u32; 4] = std::array::from_fn(|i| (a[i] + (b[i] - a[i]) * t + 8_388_608.0).to_bits() & 255);
    c[0] | c[1] << 8 | c[2] << 16 | c[3] << 24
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
    let scroll = ((view.scroll.0 * k).round(), (view.scroll.1 * k).round());
    let page = [k, 0.0, 0.0, k, -scroll.0, -scroll.1];
    let visible = Rect::new(0.0, 0.0, frame.w as f32, frame.h as f32);
    let area = visible.w() * visible.h();
    let zones = std::array::from_fn(|i| around(&visible, i as f32));
    let background = pack(list.background);
    let size = (frame.w, frame.h);
    let known = frame.px.len() == frame.w * frame.h && !list.bare;
    let last = frame.last.take().filter(|l| known && (l.size, l.background, l.glyphs) == (size, background, glyphs.issue));
    if frame.filtered.0 != glyphs.issue {
        frame.filtered = (glyphs.issue, vec![]);
    }
    let old = std::mem::take(&mut frame.filtered.1);
    let (key, mut found) = (Key::new(list, &view), last.is_some().then(Vec::new));
    let mut carried = None;
    let mut now = match last {
        Some(mut last) if key.is_some() && last.key == key => {
            // Only marked parts changed, so the other commands stay from the previous frame.
            // A drawing replaced by `List::redraw` belongs to nobody but this memory.
            glyphs.scenes.retain(|d| Rc::strong_count(&d.scene) > 1);
            let mut lower = Lower { list, tree, fonts, glyphs, seen: Vec::new(), screen, view, area, frame: 0, part: Part::All, room: room(area), probe: false, old, made: vec![], held: true };
            let (mut shift, mut frames) = (0, false);
            for (items, range) in &mut last.groups {
                *range = range.start.strict_add_signed(shift)..range.end.strict_add_signed(shift);
                let lives = list.lives(items);
                frames |= lives;
                if lives || list.touched_in(items, last.stamp) {
                    let mut new = lower.lower(items.clone(), &page, &zones);
                    lower.keep(&last.ops[range.clone()], &mut new);
                    damage::changed(&last.ops[range.clone()], &new, &visible, found.as_mut().unwrap());
                    let end = range.start + new.len();
                    shift += end as isize - range.end as isize;
                    last.ops.splice(range.clone(), new);
                    range.end = end;
                }
            }
            let same = |a: &Seen, b: &Seen| Arc::ptr_eq(&a.photo, &b.photo) && (a.level, a.zone) == (b.level, b.zone);
            // All the frames have just told what they show now.
            last.seen.retain(|s| !(frames && s.frame != 0) && !lower.seen.iter().any(|n| same(s, n)));
            last.seen.extend(lower.seen);
            frame.filtered.1 = lower.old.into_iter().filter(|f| Arc::strong_count(f) > 1).chain(lower.made).collect();
            last
        }
        last => {
            glyphs.scenes.iter_mut().for_each(|d| d.used = false);
            let mut lower = Lower { list, tree, fonts, glyphs, seen: Vec::new(), screen, view, area, frame: 0, part: Part::All, room: room(area), probe: false, old, made: vec![], held: false };
            let (mut ops, mut groups, mut done) = (Vec::new(), Vec::new(), 0);
            while done < list.items.len() {
                let (end, start) = (list.part_end(done), ops.len());
                ops.extend(lower.lower(done..end, &page, &zones));
                groups.push((done..end, start..ops.len()));
                done = end;
            }
            let seen = lower.seen;
            frame.filtered.1 = lower.made;
            glyphs.scenes.retain(|d| d.used);
            // Półprzezroczysta szarość suwaka jest czytelna na jasnym i ciemnym tle.
            let bars = view.bars.iter().flatten().map(|r| snap(&(*r).into(), &screen).rect);
            ops.extend(bars.map(|r| Op { clip: visible, rounded: vec![], bounds: r, kind: OpKind::Fill(r.into(), BAR) }));
            if let (Some(mut last), Some(found)) = (last, &mut found) {
                let by = (last.scroll.0 - scroll.0, last.scroll.1 - scroll.1);
                let kept = Rect { x0: by.0, y0: by.1, x1: visible.x1 + by.0, y1: visible.y1 + by.1 }.and(&visible);
                if by == (0.0, 0.0) {
                    damage::changed(&last.ops, &ops, &visible, found);
                } else if kept.is_empty() {
                    found.push(visible);
                } else {
                    // Most of the picture is ready, only somewhere else.
                    *found = damage::scrolled(&mut last.ops, &ops, by, &kept);
                    let edges = [Rect { y1: kept.y0, ..visible }, Rect { y0: kept.y1, ..visible }, Rect { x1: kept.x0, ..visible }, Rect { x0: kept.x1, ..visible }];
                    found.extend(edges.into_iter().filter(|r| !r.is_empty()));
                    carried = Some((by.0 as isize, by.1 as isize));
                }
            }
            Last { ops, groups, seen, size, background, glyphs: glyphs.issue, key, stamp: 0, scroll }
        }
    };
    now.stamp = list.stamp;
    let ops = &now.ops;
    frame.has_film = ops.iter().any(|o| matches!(o.kind, OpKind::Image { texture: Texture::Film(_), .. }));
    let mut film = frame.spared(ops, &visible, list.bare);
    let before = frame.film.take();
    let mut lids = vec![];
    if let Some(Spared { still: old, tile: r, direct }) = before {
        old.aside.store(film::SHOWN, Ordering::Relaxed);
        lids = direct.map_or(vec![], |d| d.lids);
        // Nothing has been painted in its place, which moves with the rest of the picture.
        let (dx, dy) = carried.map_or((0.0, 0.0), |(x, y)| (x as f32, y as f32));
        let bare = Rect { x0: r.x0 + dx, y0: r.y0 + dy, x1: r.x1 + dx, y1: r.y1 + dy };
        if film.is_none() {
            old.set_direct(false);
        }
        if film.as_ref().is_none_or(|f| f.tile != bare) {
            found.iter_mut().for_each(|f| f.extend(Some(bare.and(&visible)).filter(|r| !r.is_empty())));
        }
    }
    if let Some(Spared { still, direct: Some(shown), .. }) = &mut film {
        let ready = |l: &Lid| carried.is_none() && found.as_ref().is_some_and(|f| !f.iter().any(|r| !r.and(&l.rect()).is_empty())) && !ops.iter().any(waits);
        for l in &mut shown.lids {
            let old = lids.iter().find(|o: &&Lid| o.place == l.place);
            l.px = match old {
                Some(o) if ready(o) => o.px.clone(),
                _ => {
                    let px = l.paint(ops, &glyphs.list, background, still);
                    old.filter(|o| *o.px == px).map_or_else(|| Arc::new(px), |o| o.px.clone())
                }
            };
        }
    }
    film.iter().for_each(|f| f.still.aside.store(if f.direct.is_some() { film::APART } else { film::LEFT }, Ordering::Relaxed));
    frame.film = film;
    frame.fresh = None;
    if let Some(fresh) = found.and_then(|f| damage::patches(f, ops, &visible)) {
        carried.iter().for_each(|&(x, y)| frame.carry(x, y));
        if fresh.iter().any(|(_, around)| ops.iter().any(|o| waits(o) && !o.bounds.and(&o.clip).and(around).is_empty())) {
            // Each place with the surroundings its backdrop filters read.
            for (place, around) in &fresh {
                let mut part = Flat::empty(around);
                paint(ops, &glyphs.list, background, (part.x, part.y), part.w, &mut part.data);
                frame.put(&part, *place);
            }
        } else {
            // A place that shares no row with another is painted where it belongs, and the others are put there afterwards.
            let alone = |i: usize| fresh.iter().enumerate().all(|(j, (o, _))| { let p = fresh[i].0; j == i || o[1] >= p[1] + p[3] || p[1] >= o[1] + o[3] });
            let (mut here, mut apart) = (Vec::new(), Vec::new());
            for (i, (place, around)) in fresh.iter().enumerate() {
                if alone(i) { here.push(*place) } else { apart.push((*place, Flat::empty(around))) }
            }
            here.sort_unstable_by_key(|p| p[1]);
            let (stride, mut rest, mut done) = (frame.w, &mut frame.px[..], 0);
            let here: Vec<Canvas> = here.into_iter().map(|[x, y, w, h]| {
                let (px, after) = std::mem::take(&mut rest)[y * stride - done..].split_at_mut(h * stride);
                (rest, done) = (after, (y + h) * stride);
                Canvas { stride, ..Canvas::new(x as i32, y as i32, w, &mut px[x..(h - 1) * stride + x + w]) }
            }).collect();
            bands(ops, &glyphs.list, Some(background), here.into_iter().chain(apart.iter_mut().map(|(_, p)| Canvas::new(p.x, p.y, p.w, &mut p.data))));
            apart.iter().for_each(|(place, p)| frame.put(p, *place));
        }
        // After a scroll every pixel of the window is a different one.
        frame.fresh = carried.is_none().then(|| fresh.into_iter().map(|f| f.0).collect());
    } else {
        // A page without a background blends with transparency, and the white under it is added at the end.
        frame.px.resize(frame.w * frame.h, 0);
        paint(ops, &glyphs.list, if list.bare { 0 } else { background }, (0, 0), frame.w, &mut frame.px);
        if list.bare {
            frame.px.iter_mut().for_each(|px| {
                let top = std::mem::replace(px, background);
                over(px, top);
            });
        }
    }
    // A shadow no command of this frame uses goes away.
    glyphs.shades.retain(|_, p| Arc::strong_count(p) > 1);
    glyphs.hazes.tidy();
    let seen = now.seen.clone();
    frame.last = Some(now);
    seen
}

impl Lid {
    fn rect(&self) -> Rect {
        let [x, y, w, h] = self.place.map(|v| v as f32);
        Rect::new(x, y, w, h)
    }

    /// Whatever lies on a film, and however it mixes with it: painted over a black film and over a white one, it differs by what shines
    /// through.
    fn paint(&self, ops: &[Op], glyphs: &[Bitmap], background: u32, still: &Still) -> Vec<u32> {
        let [x, y, w, h] = self.place;
        let over = |c: u32| {
            still.aside.store(c, Ordering::Relaxed);
            let mut px = vec![0; w * h];
            paint(ops, glyphs, background, (x as i32, y as i32), w, &mut px);
            px
        };
        let (black, white) = (over(0xFF00_0000), over(0xFFFF_FFFF));
        let mix = |(b, w): (&u32, &u32)| {
            let part = |c: u32| (w >> c & 255).saturating_sub(b >> c & 255);
            (255 - part(0).min(part(8)).min(part(16))) << 24 | b & 0xFF_FFFF
        };
        black.iter().zip(&white).map(mix).collect()
    }
}

/// Wypełnia poleceniami obraz o szerokości `w`, którego lewy górny róg leży w `origin`. Pasy powstają równolegle.
fn paint(ops: &[Op], glyphs: &[Bitmap], background: u32, origin: (i32, i32), w: usize, px: &mut [u32]) {
    lay(ops, glyphs, Some(background), origin, w, px);
}

/// Paints the commands on a background, or on what the picture has already.
fn lay(ops: &[Op], glyphs: &[Bitmap], mut background: Option<u32>, origin: (i32, i32), w: usize, px: &mut [u32]) {
    let mut rest = ops;
    let own = Rect::new(origin.0 as f32, origin.1 as f32, w as f32, (px.len() / w.max(1)) as f32);
    // A backdrop filter waits until everything under it is ready.
    while let Some(i) = rest.iter().position(|o| waits(o) && !o.bounds.and(&o.clip).and(&own).is_empty()) {
        bands(&rest[..i], glyphs, background.take(), [Canvas::new(origin.0, origin.1, w, px)]);
        if let OpKind::Layer { content: Content::Over(o), .. } = &rest[i].kind {
            let flat = Content::Flat(o.flatten(glyphs, origin, w, px));
            Canvas::new(origin.0, origin.1, w, px).layer(&rest[i], &flat, glyphs);
        }
        rest = &rest[i + 1..];
    }
    bands(rest, glyphs, background, [Canvas::new(origin.0, origin.1, w, px)]);
}

/// Paints the commands on several places, all of them with one set of threads.
fn bands<'a>(ops: &[Op], glyphs: &[Bitmap], background: Option<u32>, parts: impl IntoIterator<Item = Canvas<'a>>) {
    if ops.is_empty() && background.is_none() {
        return;
    }
    // For a small picture, starting threads takes longer than painting.
    let parts: Vec<_> = parts.into_iter().collect();
    // Copying a film waits for the memory and not for the processor, so one thread is as fast as six and costs half as much.
    let light = |p: &Canvas| {
        let area = p.area();
        let first = ops.iter().rposition(|o| o.hides(&area)).unwrap_or(0);
        ops[first..].iter().filter(|o| !o.bounds.and(&o.clip).and(&area).is_empty()).all(|o| matches!(o.kind, OpKind::Image { texture: Texture::Film(_), .. }))
    };
    let small = parts.iter().filter(|p| !light(p)).map(|p| p.w * p.h()).sum::<usize>() < 40_000;
    let bands = parts.into_iter().flat_map(|Canvas { x, y, w, stride, px, .. }| px.chunks_mut((stride * BAND).max(1)).enumerate().map(move |(i, px)| Canvas { stride, ..Canvas::new(x, y + (i * BAND) as i32, w, px) }));
    let bands = Mutex::new(bands);
    let work = || {
        loop {
            let Some(mut band) = bands.lock().unwrap().next() else { break };
            band.run_on(background, ops, glyphs);
        }
    };
    if small { work() } else { work_together(work) }
}

/// The area of a command that reads the picture under it, and how far each of its pixels reads. `None` means all of it.
pub(crate) fn backdrop(op: &Op) -> Option<(Rect, Option<f32>)> {
    let OpKind::Layer { content: Content::Over(o), .. } = &op.kind else { return None };
    let far = effect::spread(&o.behind).zip(effect::spread(&o.effects)).filter(|_| o.forward.is_none()).map(|(a, b)| a + b);
    Some((op.bounds.and(&op.clip), far))
}

/// Czy polecenie czyta gotowy obraz pod sobą.
pub(crate) fn waits(op: &Op) -> bool {
    matches!(op.kind, OpKind::Layer { content: Content::Over(_), .. })
}

impl Over {
    /// Składa grupę: przefiltrowane tło z obrazu `px`, treść i filtry elementu.
    fn flatten(&self, glyphs: &[Bitmap], (x, y): (i32, i32), w: usize, px: &[u32]) -> Flat {
        let h = px.len() / w.max(1);
        let own = Rect::new(x as f32, y as f32, w as f32, h as f32);
        let mut part = Flat::empty(&if self.forward.is_some() { self.seen } else { self.seen.and(&own) });
        let (fx, fy, fw) = (part.x, part.y, part.w.max(1));
        effect::rows(&mut part.data, fw, |j, row| match &self.forward {
            None => {
                let start = (fy - y) as usize * w + j * w + (fx - x) as usize;
                row.copy_from_slice(&px[start..start + row.len()]);
            }
            Some(m) => row.iter_mut().enumerate().for_each(|(i, c)| {
                let at = m.apply(((fx + i as i32) as f32 + 0.5, (fy + j as i32) as f32 + 0.5));
                // Za krawędzią ekranu powtarza się ostatni piksel.
                let inside = |v: f32, n: usize| v.clamp(0.5, n as f32 - 0.5);
                *c = at.map_or(0, |p| sample(px, w as i32, h as i32, inside(p.0 - x as f32, w), inside(p.1 - y as f32, h), false));
            }),
        });
        part.filter(&self.behind, Edge::Mirror);
        // Filters of the element itself need all of it.
        let mut flat = Flat::empty(&if self.effects.is_empty() && self.forward.is_none() { self.area.and(&own) } else { self.area });
        let rect = part.rect();
        let color = |cx: f32, cy: f32| if rect.holds((cx, cy)) { part.data[(cy as i32 - fy) as usize * fw + (cx as i32 - fx) as usize] } else { 0 };
        let whole = Op { clip: Rect::ALL, rounded: vec![], bounds: self.shape.rect, kind: OpKind::Fill(self.shape, 0) };
        let origin = (flat.x, flat.y);
        Canvas::new(flat.x, flat.y, flat.w, &mut flat.data).fill(&whole, &self.shape, color, None);
        lay(&self.ops, glyphs, None, origin, flat.w, &mut flat.data);
        flat.filter(&self.effects, Edge::Clear);
        flat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_of_a_stretched_picture() {
        let (w, h) = (7, 5);
        let data: Vec<u32> = (0..w * h).map(|i| pack(Color { r: (i * 7) as u8, g: (i * 5) as u8, b: 200 - i as u8, a: 250 })).collect();
        for (n, (dx, dy, x, y)) in [(0.125, 0.11, -1.0, -1.0), (1.0, 1.0, 0.5, 0.5), (0.9, 1.3, -0.3, 0.2), (0.05, 0.1, 3.2, 1.0), (-0.1, 0.1, 6.9, 0.0)].into_iter().cycle().take(10).enumerate() {
            for j in 0..60 {
                let (extend, mut mixed, mut out) = (n >= 5, vec![], vec![0; 80]);
                let cy = y + j as f32 * dy;
                sample_row(&data, w, (x, cy), dx, 1.0, extend, &mut mixed, &mut out);
                for (i, &c) in out.iter().enumerate() {
                    let x = x + i as f32 * dx;
                    if extend && !(0.0..w as f32).contains(&x) {
                        continue;
                    }
                    let exact = sample(&data, w as i32, h as i32, x, cy, extend);
                    let far = c.to_le_bytes().iter().zip(exact.to_le_bytes()).map(|(a, b)| a.abs_diff(b)).max().unwrap();
                    assert!(far <= 1, "{i} {j}: {c:x} {exact:x}");
                }
            }
        }
    }

    /// A round box under a Gaussian blur, counted the long way: the covered part of each pixel, blurred along both axes.
    fn plain_shadow(shape: &Shape, sigma: f32, w: usize) -> Vec<f64> {
        const FINE: usize = 8;
        let (r, [a, b, c, d]) = (&shape.rect, shape.radii);
        let inside = |x: f32, y: f32| {
            let out = |dx: f32, dy: f32, (rx, ry): (f32, f32)| dx < rx && dy < ry && ((rx - dx) / rx).powi(2) + ((ry - dy) / ry).powi(2) > 1.0;
            let (l, t, e, u) = (x - r.x0, y - r.y0, r.x1 - x, r.y1 - y);
            l > 0.0 && t > 0.0 && e > 0.0 && u > 0.0 && !out(l, t, a) && !out(e, t, b) && !out(e, u, c) && !out(l, u, d)
        };
        let part = |i: usize| {
            let at = |k: usize| (k as f32 + 0.5) / FINE as f32;
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            (0..FINE * FINE).filter(|k| inside(x + at(k % FINE), y + at(k / FINE))).count() as f64 / (FINE * FINE) as f64
        };
        let far = (sigma * 5.0).ceil() as i32;
        let bell: Vec<f64> = (-far..=far).map(|i| (-(i as f64 / sigma as f64).powi(2) / 2.0).exp()).collect();
        let all: f64 = bell.iter().sum();
        let mut px: Vec<f64> = (0..w * w).map(part).collect();
        for (step, turn) in [(1, w), (w, 1)] {
            let old = px.clone();
            for i in 0..w * w {
                let at = (i / step % w) as i32;
                let one = |(j, k): (usize, &f64)| (0..w as i32).contains(&(at + j as i32 - far)).then(|| k * old[(i as i32 + (j as i32 - far) * step as i32) as usize]);
                px[i] = bell.iter().enumerate().filter_map(one).sum::<f64>() / all;
            }
            assert_eq!(step * turn, w);
        }
        px
    }

    fn painted(op: &Op, w: usize, band: usize) -> Vec<u32> {
        let mut px = vec![0; w * w];
        for (i, part) in px.chunks_mut(w * band).enumerate() {
            Canvas::new(0, (i * band) as i32, w, part).run(std::slice::from_ref(op), &[]);
        }
        px
    }

    #[test]
    fn a_shadow_is_a_blurred_box() {
        const W: usize = 200;
        let all = |r: f32| [(r, r); 4];
        let boxes = [(100.0, 60.0, all(12.0)), (90.0, 90.0, all(45.0)), (3.0, 50.0, all(1.5)), (80.0, 70.0, all(0.0)), (90.0, 80.0, [(40.0, 40.0), (0.0, 0.0), (20.0, 9.0), (5.0, 60.0)]), (60.0, 40.0, all(20.0))];
        for (w, h, radii) in boxes {
            for sigma in [1.0, 2.5, 6.0, 15.0] {
                let shape = Shape { rect: Rect::new(50.0, 48.0, w, h), radii }.normalize();
                let want = plain_shadow(&shape, sigma, W);
                for inset in [false, true] {
                    let whole = Rect::new(0.0, 0.0, W as f32, W as f32);
                    let hole = if inset { whole } else { Rect::default() }.into();
                    let bounds = if inset { whole } else { shape.rect.grow([sigma * 3.0; 4]) };
                    let op = Op { clip: whole, rounded: vec![], bounds, kind: OpKind::Shadow { shape, hole, haze: Hazes::default().get(&shape, sigma, inset), color: !0 } };
                    let got = painted(&op, W, W);
                    let far = |i: usize| if bounds.and(&Rect::new((i % W) as f32, (i / W) as f32, 1.0, 1.0)).is_empty() { 0.0 } else { ((got[i] & 255) as f64 - 255.0 * if inset { 1.0 - want[i] } else { want[i] }).abs() };
                    let most = (0..W * W).map(far).fold(0.0, f64::max);
                    // With one pixel the long way is a coarse one itself.
                    assert!(most < if sigma < 2.0 { 6.5 } else { 1.5 }, "{w} {h} {sigma} {inset}: {most}");
                }
            }
        }
    }

    /// However a shadow is cut into pieces, by itself or by the bands of the picture, and whether or not it is kept.
    #[test]
    fn pieces_of_a_shadow_fit() {
        const W: usize = 420;
        let (mut seed, mut hazes, mut count) = (1u32, Hazes::default(), 0);
        let mut below = |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % n
        };
        for case in 0..300 {
            let mut size = || if below(3) == 0 { below(20) + 1 } else { below(330) + 1 } as f32;
            let rect = Rect::new(0.0, 0.0, size(), size());
            let rect = slid(&rect, (below(200) as f32 - 40.0, below(200) as f32 - 40.0));
            let mut radius = || (below(4) * below(100)) as f32 / 4.0;
            let r = radius();
            let radii = match case % 4 { 0 => [(r, radius()), (r, 3.0), (0.0, 0.0), (9.5, r)], 1 => [(0.0, 0.0); 4], _ => [(r, r); 4] };
            let shape = Shape { rect, radii }.normalize();
            let sigma = [0.0, 0.2, 0.5, 1.0, 2.5, 6.0, 15.0, 24.0, 70.0][below(9) as usize];
            let (inset, by) = (below(3) == 0, (below(30) as f32 - 15.0, below(30) as f32 - 15.0));
            let grown = shape.grow([below(9) as f32 - if inset { 0.0 } else { 6.0 }; 4]);
            let hole = Shape { rect: slid(&grown.rect, by), ..grown };
            let bounds = if inset { hole.rect } else { rect.grow([sigma * 3.0; 4]) };
            let clip = Rect::new(below(60) as f32, below(60) as f32, 330.0, 330.0);
            let rounded = if below(3) == 0 { vec![Shape { rect: clip, radii: [(30.0, 30.0); 4] }] } else { vec![] };
            let color = pack(Color { r: 200, g: 20, b: below(256) as u8, a: [255, 255, 76][below(3) as usize] });
            let op = |haze: Arc<Haze>| Op { clip, rounded: rounded.clone(), bounds, kind: OpKind::Shadow { shape, hole, haze, color } };
            let whole = painted(&op(Arc::new(Haze::uncut(&shape, sigma, inset))), W, W);
            count += whole.iter().filter(|&&px| px != 0).count();
            let near = |a: &[u32], b: &[u32]| a.iter().zip(b).all(|(a, b)| a.to_le_bytes().iter().zip(b.to_le_bytes()).all(|(a, b)| a.abs_diff(b) <= 1));
            let (haze, about) = (hazes.get(&shape, sigma, inset), format!("{case}: {shape:?} {hole:?} {sigma} {inset}"));
            let kept = painted(&op(haze.clone()), W, W);
            assert!(near(&whole, &kept), "{about}");
            // Bands don't show at all.
            assert!(kept == painted(&op(haze), W, 53) && whole == painted(&op(Arc::new(Haze::uncut(&shape, sigma, inset))), W, 53), "{about}");
        }
        assert!(count > 1_000_000);
    }

    #[test]
    #[ignore = "a measurement"]
    fn large_round_shadows() {
        const W: usize = 1280;
        for (size, sigma) in [(300.0, 20.0), (900.0, 1.0), (2000.0, 1.0), (2000.0, 40.0), (20000.0, 2.0), (1e7, 1.0)] {
            let shape = Shape { rect: Rect::new(20.0, 20.0, size, size), radii: [(size / 2.0, size / 2.0); 4] };
            let all = Rect::new(0.0, 0.0, W as f32, W as f32);
            let op = Op { clip: all, rounded: vec![], bounds: shape.rect.grow([sigma * 3.0; 4]), kind: OpKind::Shadow { shape, hole: Rect::default().into(), haze: Hazes::default().get(&shape, sigma, false), color: !0 } };
            let best = (0..10).map(|_| {
                let start = std::time::Instant::now();
                painted(&op, W, 160);
                start.elapsed()
            });
            println!("{size} {sigma}: {:?}", best.min().unwrap());
        }
    }

    #[test]
    fn shadows_of_impossible_boxes() {
        const W: usize = 60;
        let all = Rect::new(0.0, 0.0, W as f32, W as f32);
        let sizes = [f32::NEG_INFINITY, -1e30, -5e9, -2e4, -7.0, 0.0, 1.0, 5e9, 1e30, f32::INFINITY, f32::NAN];
        for (w, h, from) in sizes.iter().flat_map(|w| sizes.iter().flat_map(move |h| [-1e30, -3e9, 5.0, 1e30].map(|x| (*w, *h, x)))) {
            for (sigma, r) in [(0.0, 0.0), (3.0, 0.0), (3.0, 9.0), (1e30, 4.0), (2.0, 1e30)] {
                for inset in [false, true] {
                    let shape = Shape { rect: Rect { x0: from, y0: 5.0, x1: from + w, y1: 5.0 + h }, radii: [(r, r); 4] };
                    let hole = if inset { all } else { Rect::default() }.into();
                    let op = Op { clip: all, rounded: vec![], bounds: all, kind: OpKind::Shadow { shape, hole, haze: Hazes::default().get(&shape, sigma, inset), color: !0 } };
                    let px = painted(&op, W, 25);
                    // Nothing casts no shadow, and leaves none of the inside free of it.
                    if w <= 0.0 || h <= 0.0 {
                        assert!(px.iter().all(|&p| p == if inset { !0 } else { 0 }), "{w} {h} {from} {sigma} {r} {inset}");
                    }
                }
            }
        }
    }

    #[test]
    fn shadows_keep_little() {
        let mut hazes = Hazes::default();
        let shape = |w: f32, r: f32| Shape { rect: Rect::new(0.0, 0.0, w, 300.0), radii: [(r, r); 4] };
        // However large the box, only its corners count, and boxes that differ in the middle share them.
        let a = hazes.get(&shape(900.0, 8.0), 10.0, false);
        assert!(Arc::ptr_eq(&a, &hazes.get(&shape(5000.0, 8.0), 10.0, false)));
        assert!(!Arc::ptr_eq(&a, &hazes.get(&shape(900.0, 9.0), 10.0, false)));
        // A page may ask for anything.
        let all: Vec<_> = (0..500).map(|i| hazes.get(&shape(300.0 + i as f32, 1.0), 60.0 + i as f32, i % 2 == 0)).collect();
        let huge = [1e4, 1e30, f32::INFINITY].map(|s| hazes.get(&shape(1e6, 5.0), s, false));
        assert!(hazes.bytes() <= 4 << 20 && hazes.bytes() > 1 << 20);
        drop((all, huge));
        hazes.tidy();
        assert!(hazes.bytes() > 0 && hazes.bytes() < 200_000);
        drop(a);
        hazes.tidy();
        assert_eq!(hazes.bytes(), 0);
    }
}
