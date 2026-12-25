//! Powierzchnia `<canvas>`. Maluje te same polecenia co strona, ale zbiera je i wykonuje dopiero wtedy,
//! gdy ktoś chce zobaczyć piksele. Klatka zaczęta od wyczyszczenia całości porzuca więc to, czego nikt nie widział,
//! a powierzchnia, na której nic nie narysowano, nie zajmuje pamięci.

use super::*;
use crate::effect::Mix;
use std::cell::RefCell;

/// This many places are worth remembering apart. More count as the whole surface.
const PLACES: usize = 1000;

/// Tyle krawędzi może czekać na narysowanie, zanim zaczną ważyć więcej niż piksele.
const QUEUE: usize = 100_000;

pub struct Surface {
    pub w: u32,
    pub h: u32,
    /// Płótno bez przezroczystości ma pod spodem czerń.
    opaque: bool,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    /// `None` oznacza same przezroczyste piksele.
    pixels: Option<Arc<Pixels>>,
    queue: Vec<Op>,
    weight: usize,
    /// Where anything has been painted since the surface was last empty.
    ink: Vec<Rect>,
    /// What has to be erased before the queue is painted.
    wipe: Vec<Rect>,
    /// What has changed since the surface was last shown, and which version that was.
    changed: Vec<Rect>,
    shown: u64,
}

/// A version of the surface as a frame shows it. The pixels stay with the surface, so the next version needs no copy of them.
pub(crate) struct Sheet {
    pub pixels: Weak<Pixels>,
    pub size: (u32, u32),
    pub id: u64,
    /// The version shown before and the places that differ from it.
    pub from: u64,
    pub changed: Vec<Rect>,
}

/// Obszar, poza którym nic nie powstaje.
#[derive(Clone)]
pub struct Region {
    rect: Rect,
    shapes: Vec<Shape>,
    masks: Vec<(Rc<[[f32; 4]]>, bool)>,
}

impl Default for Region {
    fn default() -> Self {
        Region { rect: Rect::ALL, shapes: vec![], masks: vec![] }
    }
}

impl Region {
    /// Zawęża obszar do wnętrza ścieżki.
    pub fn and(&mut self, path: &Path, m: &Matrix, even_odd: bool, (w, h): (u32, u32)) {
        let straight = m[1] == 0.0 && m[2] == 0.0 || m[0] == 0.0 && m[3] == 0.0;
        if let Some(r) = path.as_rect().filter(|_| straight).map(|r| map_bounds(m, &r)) {
            if [r.x0, r.y0, r.x1, r.y1].iter().any(|v| v.fract() != 0.0) {
                self.shapes.push(r.into());
            }
            self.rect = self.rect.and(&r);
            return;
        }
        let mut edges = Edges::new(Rect::new(0.0, 0.0, w as f32, h as f32));
        edges.fill(path, m);
        self.rect = if path.is_empty() { Rect::default() } else { self.rect.and(&edges.bounds) };
        self.masks.push((edges.list.into(), even_odd));
    }
}

/// Czym maluje pędzel.
#[derive(Clone)]
pub enum Paint {
    Color(Color),
    /// Gradient w układzie, który `Matrix` prowadzi na powierzchnię.
    Ramp(Arc<Ramp>, Matrix),
    /// Obraz: część, z której wolno brać piksele, i powtarzanie w poziomie i pionie. Bez powtarzania
    /// brzeg się rozciąga, bo za krawędzią ścieżki i tak go nie widać.
    Image { pixels: Arc<Pixels>, area: Rect, repeat: Option<(bool, bool)>, smooth: bool, matrix: Matrix },
}

#[derive(Clone, Copy)]
pub struct Shade {
    pub color: Color,
    pub sigma: f32,
    pub by: (f32, f32),
}

/// Ustawienia wspólne dla wszystkiego, co się maluje.
pub struct Brush<'a> {
    pub region: &'a Region,
    pub mix: Mix,
    pub alpha: f32,
    pub shade: Option<Shade>,
}

/// Wzór w pikselach powierzchni.
pub(crate) struct Stamp {
    pixels: Arc<Pixels>,
    area: [i32; 4],
    repeat: Option<(bool, bool)>,
    smooth: bool,
    inverse: Matrix,
    opacity: u32,
}

/// Polecenia płótna nie zostają do następnej klatki, więc nie ma ich z czym porównywać.
impl PartialEq for Stamp {
    fn eq(&self, _: &Stamp) -> bool {
        false
    }
}

impl Stamp {
    pub fn at(&self, x: f32, y: f32) -> u32 {
        let (x, y) = apply(&self.inverse, (x, y));
        let [x0, y0, x1, y1] = self.area;
        let one = |v: i32, lo: i32, hi: i32, repeat: Option<bool>| match repeat {
            None => Some(v.clamp(lo, hi - 1)),
            Some(true) => Some(lo + (v - lo).rem_euclid(hi - lo)),
            Some(false) => (lo..hi).contains(&v).then_some(v),
        };
        let at = |ix: i32, iy: i32| match (one(ix, x0, x1, self.repeat.map(|r| r.0)), one(iy, y0, y1, self.repeat.map(|r| r.1))) {
            (Some(ix), Some(iy)) => self.pixels.data[iy as usize * self.pixels.w as usize + ix as usize],
            _ => 0,
        };
        let c = if self.smooth {
            let (x, y) = (x - 0.5, y - 0.5);
            let (ix, iy) = (x.floor() as i32, y.floor() as i32);
            let (fx, fy) = (((x - ix as f32) * 255.0 + 0.5) as u32, ((y - iy as f32) * 255.0 + 0.5) as u32);
            let lerp = |a: u32, b: u32, t: u32| if t == 0 || a == b { a } else { scale_px(a, 255 - t) + scale_px(b, t) };
            lerp(lerp(at(ix, iy), at(ix.saturating_add(1), iy), fx), lerp(at(ix, iy.saturating_add(1)), at(ix.saturating_add(1), iy.saturating_add(1)), fx), fy)
        } else {
            at(x.floor() as i32, y.floor() as i32)
        };
        if self.opacity == 255 { c } else { scale_px(c, self.opacity) }
    }
}

/// Zmniejsza obraz o połowę tyle razy, żeby reszta pomniejszenia była mniejsza niż dwukrotna.
pub(super) fn shrunk(pixels: &Arc<Pixels>, area: Rect, scale: f32) -> (Arc<Pixels>, Rect) {
    let (mut p, mut area, mut scale) = (pixels.clone(), area, scale);
    while scale < 0.5 && p.w > 1 && p.h > 1 && area.w() >= 2.0 && area.h() >= 2.0 {
        p = Arc::new(crate::photo::half(&p));
        area = Rect { x0: area.x0 / 2.0, y0: area.y0 / 2.0, x1: area.x1 / 2.0, y1: area.y1 / 2.0 };
        scale *= 2.0;
    }
    (p, area)
}

impl Paint {
    fn ink(&self, alpha: f32) -> Option<Ink> {
        let opacity = (alpha * 255.0 + 0.5) as u32;
        Some(match self {
            Paint::Color(c) => Ink::Flat(pack(Color { a: (c.a as f32 * alpha + 0.5) as u8, ..*c })),
            Paint::Ramp(r, m) => Ink::Ramp(r.clone(), opacity, invert(m)?),
            Paint::Image { pixels, area, repeat, smooth, matrix } => {
                if pixels.data.is_empty() || area.is_empty() {
                    return None;
                }
                let scale = matrix[0].hypot(matrix[1]).max(matrix[2].hypot(matrix[3]));
                let (small, part) = if *smooth { shrunk(pixels, *area, scale) } else { (pixels.clone(), *area) };
                let k = (part.w() / area.w(), part.h() / area.h());
                let inverse = mul(&[k.0, 0.0, 0.0, k.1, 0.0, 0.0], &invert(matrix)?);
                // Piksel w piksel nie ma czego wygładzać.
                let exact = inverse[..4] == [1.0, 0.0, 0.0, 1.0] && inverse[4].fract() == 0.0 && inverse[5].fract() == 0.0;
                let area = [part.x0.floor().max(0.0) as i32, part.y0.floor().max(0.0) as i32, (part.x1.ceil() as i32).min(small.w as i32), (part.y1.ceil() as i32).min(small.h as i32)];
                if area[0] >= area[2] || area[1] >= area[3] {
                    return None;
                }
                Ink::Stamp(Box::new(Stamp { pixels: small, area, repeat: *repeat, smooth: *smooth && !exact, inverse, opacity }))
            }
        })
    }
}

impl Surface {
    pub fn new(w: u32, h: u32, opaque: bool) -> Surface {
        Surface { w, h, opaque, state: RefCell::default() }
    }

    fn rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.w as f32, self.h as f32)
    }

    fn push(&self, op: Op) {
        let s = &mut *self.state.borrow_mut();
        s.weight += match &op.kind {
            OpKind::Path { edges, .. } => 8 + edges.len(),
            OpKind::Layer { content: Content::Flat(f), .. } => 8 + f.data.len() / 4,
            _ => 32,
        };
        s.queue.push(op);
        if s.weight > QUEUE {
            self.finish(s);
        }
    }

    /// Wykonuje zaległe polecenia.
    fn finish(&self, s: &mut State) {
        s.weight = 0;
        let (queue, wipe) = (std::mem::take(&mut s.queue), std::mem::take(&mut s.wipe));
        note(&mut s.changed, &wipe, &self.rect());
        if queue.is_empty() {
            // An empty surface takes no memory.
            if !wipe.is_empty() {
                s.pixels = None;
            }
            return;
        }
        let blank = || Arc::new(Pixels { w: self.w, h: self.h, data: vec![self.base(); self.w as usize * self.h as usize] });
        let mut p = s.pixels.take().unwrap_or_else(blank);
        let data = &mut Arc::make_mut(&mut p).data;
        let w = self.w as usize;
        for r in &wipe {
            (r.y0 as usize..r.y1 as usize).for_each(|y| data[y * w + r.x0 as usize..y * w + r.x1 as usize].fill(self.base()));
        }
        let places: Vec<Rect> = queue.iter().map(|o| damage::pixels(&o.bounds.and(&o.clip)).and(&self.rect())).filter(|r| !r.is_empty()).collect();
        if damage::total(&places) < 40_000.0 {
            // Starting threads would take longer than painting.
            Canvas::new(0, 0, w, data).run(&queue, &[]);
        } else {
            bands(&queue, &[], None, [Canvas::new(0, 0, w, &mut data[..])]);
        }
        note(&mut s.ink, &places, &self.rect());
        note(&mut s.changed, &places, &self.rect());
        if self.opaque {
            data.iter_mut().filter(|px| **px >> 24 != 255).for_each(|px| {
                let top = std::mem::replace(px, 0xFF00_0000);
                over(px, top);
            });
        }
        s.pixels = Some(p);
    }

    fn base(&self) -> u32 {
        if self.opaque { 0xFF00_0000 } else { 0 }
    }

    /// Gotowe piksele albo `None`, gdy wszystkie są przezroczyste.
    pub fn pixels(&self) -> Option<Arc<Pixels>> {
        let s = &mut *self.state.borrow_mut();
        self.finish(s);
        if s.pixels.is_none() && self.opaque && self.w * self.h > 0 {
            s.pixels = Some(Arc::new(Pixels { w: self.w, h: self.h, data: vec![self.base(); self.w as usize * self.h as usize] }));
        }
        s.pixels.clone()
    }

    /// What a frame shows now. `None` when all the pixels are transparent.
    pub(crate) fn sheet(&self) -> Option<Sheet> {
        let pixels = Arc::downgrade(&self.pixels()?);
        let s = &mut *self.state.borrow_mut();
        let from = s.shown;
        let changed = std::mem::take(&mut s.changed);
        if !changed.is_empty() || from == 0 {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            s.shown = NEXT.fetch_add(1, Ordering::Relaxed);
        }
        Some(Sheet { pixels, size: (self.w, self.h), id: s.shown, from, changed })
    }

    pub fn bytes(&self) -> usize {
        self.state.borrow().pixels.as_ref().map_or(0, |p| p.data.capacity() * 4)
    }

    /// Porzuca wszystko, co narysowano.
    pub fn reset(&self) {
        let s = &mut *self.state.borrow_mut();
        let ink = std::mem::take(&mut s.ink);
        note(&mut s.wipe, &ink, &self.rect());
        s.queue.clear();
        s.weight = 0;
    }

    /// Podmienia całą zawartość.
    pub fn replace(&self, p: Arc<Pixels>) {
        let all = || vec![self.rect()];
        let s = &mut *self.state.borrow_mut();
        *s = State { pixels: Some(p), ink: all(), changed: all(), shown: s.shown, ..State::default() };
    }

    /// Czy ścieżka zakrywa całą powierzchnię.
    fn covered(&self, path: &Path, m: &Matrix, region: &Region) -> bool {
        let all = self.rect();
        let whole = |r: &Rect| r.and(&all) == all;
        region.masks.is_empty() && region.shapes.is_empty() && whole(&region.rect) && m[1] == 0.0 && m[2] == 0.0 && path.as_rect().is_some_and(|r| whole(&map_bounds(m, &r)))
    }

    /// Wymazuje wnętrze ścieżki.
    pub fn clear(&self, path: &Path, m: &Matrix, region: &Region) {
        if self.covered(path, m, region) {
            return self.reset();
        }
        if region.masks.is_empty() {
            return self.draw(path, m, false, None, Ink::Erase, &Brush { region, mix: Mix::Blend(Blend::Normal), alpha: 1.0, shade: None });
        }
        self.draw(path, m, false, None, Ink::Flat(!0), &Brush { region, mix: Mix::DstOut, alpha: 1.0, shade: None });
    }

    /// Wypełnia ścieżkę albo rysuje jej obrys.
    pub fn paint(&self, path: &Path, m: &Matrix, even_odd: bool, stroke: Option<&Stroke>, paint: &Paint, brush: &Brush) {
        let Some(ink) = paint.ink(brush.alpha) else { return };
        let solid = matches!(ink, Ink::Flat(c) if c >> 24 == 255) && matches!(brush.mix, Mix::Blend(Blend::Normal) | Mix::Copy);
        if solid && brush.shade.is_none() && stroke.is_none() && self.covered(path, m, brush.region) {
            // To, co było pod spodem, już się nie pokaże.
            self.reset();
        }
        self.draw(path, m, even_odd, stroke, ink, brush);
    }

    fn draw(&self, path: &Path, m: &Matrix, even_odd: bool, stroke: Option<&Stroke>, ink: Ink, brush: &Brush) {
        let clip = brush.region.rect.and(&self.rect());
        let clip = Rect { x0: clip.x0.floor(), y0: clip.y0.floor(), x1: clip.x1.ceil(), y1: clip.y1.ceil() };
        if clip.is_empty() || !m.iter().all(|v| v.is_finite()) {
            return;
        }
        // Cień bywa widoczny także wtedy, gdy jego kształt leży poza powierzchnią.
        let shade = brush.shade.filter(|s| s.color.a > 0 && (s.sigma > 0.0 || s.by != (0.0, 0.0)) && s.by.0.is_finite() && s.by.1.is_finite());
        let source = shade.map(|s| Rect { x0: clip.x0 - s.by.0, y0: clip.y0 - s.by.1, x1: clip.x1 - s.by.0, y1: clip.y1 - s.by.1 }.grow([(s.sigma * 3.0).ceil(); 4]));
        let far = source.map_or(clip, |s| Rect { x0: s.x0.min(clip.x0), y0: s.y0.min(clip.y0), x1: s.x1.max(clip.x1), y1: s.y1.max(clip.y1) });
        let mut edges = Edges::new(far);
        match stroke {
            Some(s) => edges.stroke(path, s, m),
            None => edges.fill(path, m),
        }
        if edges.list.is_empty() && !brush.mix.clears() {
            return;
        }
        let bounds = if edges.list.is_empty() { Rect::default() } else { edges.bounds };
        let kind = OpKind::Path { edges: edges.list, even_odd, crisp: false, ink };
        let rounded = &brush.region.shapes;
        let masks = &brush.region.masks;
        if brush.mix == Mix::Blend(Blend::Normal) && shade.is_none() && masks.is_empty() {
            return self.push(Op { clip, rounded: rounded.clone(), bounds, kind });
        }
        let own = Op { clip: far, rounded: vec![], bounds, kind };
        let layer = |content: Content, bounds: Rect| {
            let bounds = if brush.mix.clears() { clip } else { bounds };
            let white = |(edges, even_odd): &(Rc<[[f32; 4]]>, bool)| {
                let kind = OpKind::Path { edges: edges.to_vec(), even_odd: *even_odd, crisp: false, ink: Ink::Flat(!0) };
                (vec![Op { clip, rounded: vec![], bounds: clip, kind }], Composite::Intersect, false)
            };
            let mask = (!masks.is_empty()).then(|| Mask { layers: masks.iter().map(white).collect() });
            self.push(Op { clip, rounded: rounded.clone(), bounds, kind: OpKind::Layer { content, opacity: 1.0, inverse: None, mask, blend: brush.mix } });
        };
        if let (Some(s), Some(source)) = (shade, source) {
            let reach = [(s.sigma * 3.0).ceil() + 1.0; 4];
            let mut flat = Flat::empty(&bounds.and(&source).grow(reach));
            if !bounds.and(&source).is_empty() {
                bands(std::slice::from_ref(&own), &[], None, [Canvas::new(flat.x, flat.y, flat.w, &mut flat.data[..])]);
                let ink = pack(s.color);
                flat.data.iter_mut().for_each(|px| *px = scale_px(ink, *px >> 24));
                flat.blur((s.sigma, s.sigma), Edge::Clear);
            } else {
                flat = Flat::empty(&Rect::default());
            }
            (flat.x, flat.y) = (flat.x + s.by.0.round() as i32, flat.y + s.by.1.round() as i32);
            let place = flat.rect();
            layer(Content::Flat(flat), place);
        }
        layer(Content::Ops(vec![own]), bounds);
    }

    /// Kopia prostokąta w kolejności RGBA, bez przemnożenia przez alfę. Poza powierzchnią jest pustka.
    pub fn read(&self, x: i32, y: i32, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0; w as usize * h as usize * 4];
        let Some(p) = self.pixels() else { return out };
        for (row, line) in out.chunks_exact_mut((w as usize * 4).max(1)).enumerate() {
            let Some(from) = y.checked_add(row as i32).filter(|v| (0..self.h as i32).contains(v)) else { continue };
            let source = &p.data[from as usize * self.w as usize..][..self.w as usize];
            for (col, out) in line.chunks_exact_mut(4).enumerate() {
                let Some(&c) = x.checked_add(col as i32).and_then(|v| usize::try_from(v).ok()).and_then(|v| source.get(v)) else { continue };
                out.copy_from_slice(&plain(c));
            }
        }
        out
    }

    /// Zastępuje piksele prostokąta `part` obrazu `data` szerokiego na `w`, położonego w (`x`, `y`).
    pub fn write(&self, data: &[u8], w: u32, (x, y): (i32, i32), part: [i32; 4]) {
        let s = &mut *self.state.borrow_mut();
        self.finish(s);
        let blank = || Arc::new(Pixels { w: self.w, h: self.h, data: vec![self.base(); self.w as usize * self.h as usize] });
        let place = Rect::new(x as f32 + part[0] as f32, y as f32 + part[1] as f32, (part[2] - part[0]) as f32, (part[3] - part[1]) as f32).and(&self.rect());
        note(&mut s.ink, &[place], &self.rect());
        note(&mut s.changed, &[place], &self.rect());
        let own = &mut Arc::make_mut(s.pixels.get_or_insert_with(blank)).data;
        for row in part[1]..part[3] {
            let Some(to) = y.checked_add(row).filter(|v| (0..self.h as i32).contains(v)) else { continue };
            for col in part[0]..part[2] {
                let Some(at) = x.checked_add(col).filter(|v| (0..self.w as i32).contains(v)) else { continue };
                let c = &data[(row as usize * w as usize + col as usize) * 4..][..4];
                own[to as usize * self.w as usize + at as usize] = if self.opaque { over_black(c) } else { packed(c) };
            }
        }
    }
}

/// Adds places to a list, which becomes the whole surface when it grows too long.
fn note(list: &mut Vec<Rect>, places: &[Rect], all: &Rect) {
    list.extend(places.iter().filter(|r| !r.is_empty()));
    if list.len() > PLACES {
        *list = vec![*all];
    }
}

impl Clone for Pixels {
    fn clone(&self) -> Self {
        Pixels { w: self.w, h: self.h, data: self.data.clone() }
    }
}

fn over_black(c: &[u8]) -> u32 {
    let mut out = 0xFF00_0000;
    over(&mut out, packed(c));
    out
}

/// Składowe RGBA bez przemnożenia przez alfę.
pub fn plain(c: u32) -> [u8; 4] {
    let a = c >> 24;
    let one = |shift: u32| match a {
        0 => 0,
        255 => (c >> shift) as u8,
        _ => (((c >> shift & 255) * 255 + a / 2) / a).min(255) as u8,
    };
    [one(16), one(8), one(0), a as u8]
}

/// Odwrotność [`plain`].
pub fn packed(c: &[u8]) -> u32 {
    let a = c[3] as u32;
    let one = |v: u8| (v as u32 * a + 127) / 255;
    a << 24 | one(c[0]) << 16 | one(c[1]) << 8 | one(c[2])
}

/// Rysunek wektorowy o rozmiarze `size` w pikselach CSS zapisany na `w` × `h` pikselach.
pub fn trace(s: &Rc<Scene>, (w, h): (u32, u32), size: (f32, f32)) -> Arc<Pixels> {
    let mut out = Vec::new();
    let fit = mul(&[w as f32 / size.0, 0.0, 0.0, h as f32 / size.1, 0.0, 0.0], &s.matrix(size.0, size.1));
    let all = Rect::new(0.0, 0.0, w as f32, h as f32);
    scene(s, &fit, &all, &all, room(all.w() * all.h()), &mut out);
    let mut data = vec![0; w as usize * h as usize];
    bands(&out, &[], None, [Canvas::new(0, 0, w as usize, &mut data[..])]);
    Arc::new(Pixels { w, h, data })
}
