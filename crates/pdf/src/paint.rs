//! What a page asks for, painted with `rf-render`.

use crate::{images, mend};
use hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Device, DrawMode, DrawProps, FillRule, ImageDrawProps, MaskType, Paint as Ink, RectExt, SoftMask, StrokeProps,
    color::AlphaColor,
    encode::EncodedShadingType,
    font::{Glyph, GlyphRun, HintingCache, OutlineGlyph},
    gradient::SvgGradientKind,
    hayro_cmap::WritingMode,
    kurbo::{self, Affine, BezPath, PathEl, Rect as Area, Shape as _},
    pattern::{Pattern, ShadingPattern, TilingPattern},
};
use rf_css::{
    Color,
    style::{Blend, LineCap, LineJoin},
};
use rf_render::{Brush, IDENTITY, Matrix, Mix, Paint, Path, Pixels, Ramp, RampKind, Region, Spread, Stroke, Surface};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

/// Shapes of letters worth keeping between pages.
const SHAPES: usize = 20_000;
/// Pictures of masks and patterns are kept for one page. Together they take at most this many pixels.
const KEPT: usize = 16 << 20;
/// More copies of a pattern than that in one tile mean a mistake.
const COPIES: i64 = 4096;

type Shapes = HashMap<(u128, u32), Option<Rc<BezPath>>>;

/// What stays from one page to the next.
#[derive(Default)]
pub struct Memory {
    shapes: RefCell<Shapes>,
    hints: HintingCache,
    /// Fonts that had to be mended before all their letters could be seen.
    mended: RefCell<HashMap<u128, Option<Vec<u8>>>>,
}

/// Pictures of the page being painted.
#[derive(Default)]
struct Kept {
    masks: HashMap<(u128, [i32; 4]), Rc<Vec<u8>>>,
    tiles: HashMap<(u128, [u64; 6]), (Arc<Pixels>, Affine)>,
    size: usize,
}

/// A group on its way to what is under it.
struct Layer {
    surface: Surface,
    /// Its corner on the page.
    at: (i32, i32),
    /// The part of the page still open to paint, for every clip that is in force.
    clips: Vec<(Region, Area)>,
    /// How it is laid down. `None` for a group that paints straight through.
    down: Option<Down>,
    /// Groups inside that paint straight through.
    through: Vec<bool>,
}

struct Down {
    opacity: f32,
    mask: Option<Rc<Vec<u8>>>,
    mix: Mix,
}

impl Layer {
    fn new(area: [i32; 4], opaque: bool, down: Option<Down>) -> Layer {
        let [x, y, w, h] = area;
        let open = Area::new(x as f64, y as f64, (x + w) as f64, (y + h) as f64);
        Layer { surface: Surface::new(w as u32, h as u32, opaque), at: (x, y), clips: vec![(Region::default(), open)], down, through: vec![] }
    }


    fn open(&self) -> &(Region, Area) {
        &self.clips[self.clips.len() - 1]
    }
}

pub struct Painter<'m> {
    memory: &'m Memory,
    kept: Kept,
    layers: Vec<Layer>,
    /// Patterns are small pictures that repeat, so thin lines in them stay thin.
    pattern: bool,
}

fn flat(m: &Affine) -> Matrix {
    m.as_coeffs().map(|v| v as f32)
}

fn color(c: AlphaColor) -> Color {
    let [r, g, b, a] = c.to_rgba8();
    Color { r, g, b, a }
}

fn blend(b: BlendMode) -> Mix {
    Mix::Blend(match b {
        BlendMode::Normal => Blend::Normal,
        BlendMode::Multiply => Blend::Multiply,
        BlendMode::Screen => Blend::Screen,
        BlendMode::Overlay => Blend::Overlay,
        BlendMode::Darken => Blend::Darken,
        BlendMode::Lighten => Blend::Lighten,
        BlendMode::ColorDodge => Blend::ColorDodge,
        BlendMode::ColorBurn => Blend::ColorBurn,
        BlendMode::HardLight => Blend::HardLight,
        BlendMode::SoftLight => Blend::SoftLight,
        BlendMode::Difference => Blend::Difference,
        BlendMode::Exclusion => Blend::Exclusion,
        BlendMode::Hue => Blend::Hue,
        BlendMode::Saturation => Blend::Saturation,
        BlendMode::Color => Blend::Color,
        BlendMode::Luminosity => Blend::Luminosity,
    })
}

/// Adds a path after a transform. That is counted in full precision, because drawings of whole towns have coordinates in millions.
fn add(to: &mut Path, path: &BezPath, m: Affine) {
    let p = |p: kurbo::Point| {
        let p = m * p;
        (p.x as f32, p.y as f32)
    };
    for e in path.elements() {
        match *e {
            PathEl::MoveTo(a) => to.move_to(p(a)),
            PathEl::LineTo(a) => to.line_to(p(a)),
            PathEl::QuadTo(a, b) => to.quad_to(p(a), p(b)),
            PathEl::CurveTo(a, b, c) => to.cubic_to(p(a), p(b), p(c)),
            PathEl::ClosePath => to.close(),
        }
    }
}

/// How much a transform enlarges across and down.
pub fn scales(m: &Affine) -> (f64, f64) {
    let [a, b, c, d, ..] = m.as_coeffs();
    (a.hypot(b), c.hypot(d))
}

/// The whole pixels around an area.
fn around(a: Area) -> Area {
    // A hair over the edge of a pixel is a rounding error.
    const HAIR: f64 = 1e-3;
    Area::new((a.x0 + HAIR).floor(), (a.y0 + HAIR).floor(), (a.x1 - HAIR).ceil(), (a.y1 - HAIR).ceil())
}

/// The pixels which a filled rectangle takes. Lines of tables are drawn as thin rectangles, and they have to be equally
/// sharp and thick wherever they fall. PDFium does the same.
fn whole(r: Area) -> Area {
    let side = |a: f64, b: f64| {
        let n = (b - a - 1e-3).ceil().max(1.0);
        let (from, to) = (a.floor(), b.ceil());
        if to - from <= n {
            (from, from + n)
        } else if a - from > to - b {
            (to - n, to)
        } else {
            (from, from + n)
        }
    };
    let ((x0, x1), (y0, y1)) = (side(r.x0, r.x1), side(r.y0, r.y1));
    Area::new(x0, y0, x1, y1)
}

fn straight(m: &Affine) -> bool {
    let [a, b, c, d, ..] = m.as_coeffs();
    b == 0.0 && c == 0.0 || a == 0.0 && d == 0.0
}

impl<'m> Painter<'m> {
    /// Paints the part `area` of the page, on white.
    pub fn new(memory: &'m Memory, area: [i32; 4]) -> Painter<'m> {
        let p = Painter::bare(memory, area);
        p.layers[0].surface.paint(&Path::rect(0.0, 0.0, area[2] as f32, area[3] as f32, 0.0, 0.0), &IDENTITY, false, None, &Paint::Color(Color { r: 255, g: 255, b: 255, a: 255 }), &Brush { region: &Region::default(), mix: blend(BlendMode::Normal), alpha: 1.0, shade: None });
        p
    }

    fn bare(memory: &'m Memory, area: [i32; 4]) -> Painter<'m> {
        Painter { memory, kept: Kept::default(), layers: vec![Layer::new(area, false, None)], pattern: false }
    }

    pub fn finish(mut self) -> Vec<u32> {
        while self.layers.len() > 1 {
            self.layers.last_mut().unwrap().through.clear();
            self.lay_down();
        }
        let s = &self.layers[0].surface;
        let n = s.w as usize * s.h as usize;
        let done = s.pixels();
        drop(self.layers);
        done.map_or_else(|| vec![0; n], |p| Arc::try_unwrap(p).map_or_else(|p| p.data.clone(), |p| p.data))
    }

    fn top(&self) -> &Layer {
        &self.layers[self.layers.len() - 1]
    }

    /// From the page to the pixels of the group.
    fn shift(&self) -> Affine {
        let (x, y) = self.top().at;
        Affine::translate((-x as f64, -y as f64))
    }

    /// The whole pixels of `area` that can be painted now.
    fn seen(&self, area: Area) -> Option<[i32; 4]> {
        let a = around(area).intersect(self.top().open().1);
        (a.width() >= 1.0 && a.height() >= 1.0).then(|| [a.x0 as i32, a.y0 as i32, a.width() as i32, a.height() as i32])
    }

    // --- Groups ---

    fn begin(&mut self, area: Area, opacity: f32, mask: Option<&SoftMask<'_>>, mix: Mix) {
        let area = self.seen(area).unwrap_or([self.top().at.0, self.top().at.1, 0, 0]);
        let mask = mask.map(|m| self.mask(m, area));
        self.layers.push(Layer::new(area, false, Some(Down { opacity, mask, mix })));
    }

    /// Ends the group on top.
    fn lay_down(&mut self) {
        if self.layers.len() < 2 {
            return;
        }
        let Some(l) = self.layers.pop() else { return };
        let (Some(down), Some(mut px)) = (l.down, l.surface.pixels()) else { return };
        if let Some(mask) = &down.mask {
            let data = &mut Arc::make_mut(&mut px).data;
            data.iter_mut().zip(mask.iter()).for_each(|(p, m)| *p = images::faint(*p, *m as u32));
        }
        self.stamp(px, l.at, down.opacity, down.mix);
    }

    /// Puts ready pixels at a place on the page.
    fn stamp(&self, px: Arc<Pixels>, (x, y): (i32, i32), alpha: f32, mix: Mix) {
        let to = self.top();
        let (x, y) = ((x - to.at.0) as f32, (y - to.at.1) as f32);
        let (w, h) = (px.w as f32, px.h as f32);
        let paint = Paint::Image { area: rf_render::Rect::new(0.0, 0.0, w, h), pixels: px, repeat: None, smooth: false, matrix: [1.0, 0.0, 0.0, 1.0, x, y] };
        to.surface.paint(&Path::rect(x, y, w, h, 0.0, 0.0), &IDENTITY, false, None, &paint, &Brush { region: &to.open().0, mix, alpha, shade: None });
    }

    /// How much of each pixel of `area` a mask lets through.
    fn mask(&mut self, m: &SoftMask<'_>, area: [i32; 4]) -> Rc<Vec<u8>> {
        let key = (m.cache_key(), area);
        if let Some(m) = self.kept.masks.get(&key) {
            return m.clone();
        }
        let light = m.mask_type() == MaskType::Luminosity;
        let mut p = Painter::bare(self.memory, area);
        m.interpret(&mut p);
        let back = m.background_color().to_rgba().components();
        let back = 0.3 * back[0] + 0.59 * back[1] + 0.11 * back[2];
        let px = p.finish();
        // The answer to every value there can be, instead of asking for each pixel.
        let bent = m.transfer_function().map(|f| {
            let mut all: Vec<u8> = (0..=255).collect();
            f.apply_to(&mut all);
            all
        });
        let mask: Vec<u8> = px
            .into_iter()
            .map(|c| {
                let a = c >> 24;
                let v = if light {
                    let sum = 77 * (c >> 16 & 255) + 151 * (c >> 8 & 255) + 28 * (c & 255);
                    ((sum + 128 >> 8) as f32 + back * (255 - a) as f32 + 0.5).min(255.0) as usize
                } else {
                    a as usize
                };
                bent.as_ref().map_or(v as u8, |b| b[v])
            })
            .collect();
        let mask = Rc::new(mask);
        if self.keep(mask.len() / 4) {
            self.kept.masks.insert(key, mask.clone());
        }
        mask
    }

    /// Whether there is room to keep another picture of `n` pixels.
    fn keep(&mut self, n: usize) -> bool {
        let fits = self.kept.size + n <= KEPT;
        self.kept.size += if fits { n } else { 0 };
        fits
    }

    // --- Paint ---

    /// Paints a path given in pixels of the page, or its outline, which is as wide as `stroke` says before the transform `m`.
    /// `area` is where it can reach.
    fn draw(&mut self, path: &Path, m: Affine, rule: FillRule, stroke: Option<&Stroke>, props: &DrawProps<'_>, area: Area) {
        if self.seen(area).is_none() {
            return;
        }
        let mix = blend(props.blend_mode);
        if props.soft_mask.is_some() {
            self.begin(area, 1.0, props.soft_mask.as_ref(), mix);
            self.draw(path, m, rule, stroke, &DrawProps { soft_mask: None, blend_mode: BlendMode::Normal, ..props.clone() }, area);
            return self.lay_down();
        }
        let Some((paint, alpha, within)) = self.paint_of(&props.paint, area) else { return };
        let to = self.shift();
        let clipped = within.map(|p| {
            let l = self.top();
            let (mut region, mut own) = (l.open().0.clone(), Path::default());
            add(&mut own, &p, to);
            region.and(&own, &IDENTITY, false, (l.surface.w, l.surface.h));
            region
        });
        let l = self.top();
        let brush = Brush { region: clipped.as_ref().unwrap_or(&l.open().0), mix, alpha, shade: None };
        l.surface.paint(path, &flat(&(to * m)), rule == FillRule::EvenOdd, stroke, &paint, &brush);
    }

    /// The paint in the pixels of the group, its opacity, and a shape on the page outside which it paints nothing.
    fn paint_of(&mut self, ink: &Ink<'_>, area: Area) -> Option<(Paint, f32, Option<BezPath>)> {
        let to = self.shift();
        match ink {
            Ink::Color(c) => Some((Paint::Color(color(c.to_rgba())), 1.0, None)),
            Ink::Pattern(p) => match &**p {
                Pattern::Shading(s) => Some((self.shading(s, area)?, 1.0, s.shading.clip_path.clone())),
                Pattern::Tiling(t) => {
                    let (pixels, m, repeat) = self.tiles(t, area)?;
                    let whole = rf_render::Rect::new(0.0, 0.0, pixels.w as f32, pixels.h as f32);
                    Some((Paint::Image { pixels, area: whole, repeat: Some((repeat, repeat)), smooth: true, matrix: flat(&(to * m)) }, t.opacity, None))
                }
            },
        }
    }

    fn shading(&self, s: &ShadingPattern, area: Area) -> Option<Paint> {
        let to = self.shift();
        let all = s.encode();
        if let EncodedShadingType::RadialAxial(g) = &all.shading_type
            && let Some(g) = g.as_svg_gradient(&all, 0.01)
        {
            let point = |p: kurbo::Point| (p.x as f32, p.y as f32);
            let kind = match g.kind {
                SvgGradientKind::Linear { start, end } => {
                    let (dx, dy) = (end.x - start.x, end.y - start.y);
                    let n = dx * dx + dy * dy;
                    RampKind::Linear((dx / n) as f32, (dy / n) as f32, (-(start.x * dx + start.y * dy) / n) as f32)
                }
                SvgGradientKind::Radial { start_center: a, start_radius: r, end_center: b, end_radius: r1 } => RampKind::Cone { from: point(a), r, by: ((b.x - a.x) as f32, (b.y - a.y) as f32), grow: r1 - r },
            };
            let stops: Vec<(f32, Color)> = g.stops.iter().map(|s| (s.offset, color(AlphaColor::new(s.color)))).collect();
            return Some(Paint::Ramp(Arc::new(Ramp::vector(kind, Spread::Pad, &stops)), flat(&(to * g.transform))));
        }
        let [x, y, w, h] = self.seen(area)?;
        let mut data = Vec::with_capacity(w as usize * h as usize);
        let (w, h, m) = all.sample_texture(Area::new(x as f64, y as f64, (x + w) as f64, (y + h) as f64), 1.0, |c| data.push(rf_render::pack(color(AlphaColor::new(c)))));
        Some(Paint::Image { pixels: Arc::new(Pixels { w, h, data }), area: rf_render::Rect::new(0.0, 0.0, w as f32, h as f32), repeat: None, smooth: false, matrix: flat(&(to * m)) })
    }

    /// One tile of a pattern, or all that can be seen when it wouldn't repeat, its way to the page, and whether to repeat it.
    fn tiles(&mut self, t: &TilingPattern<'_>, area: Area) -> Option<(Arc<Pixels>, Affine, bool)> {
        let [x, y, w, h] = self.seen(area)?;
        let seen = Area::new(x as f64, y as f64, (x + w) as f64, (y + h) as f64);
        let inside = t.matrix.inverse().transform_rect_bbox(seen);
        let (kx, ky) = scales(&t.matrix);
        let step = (t.x_step.abs() as f64, t.y_step.abs() as f64);
        let repeat = inside.width() >= step.0 || inside.height() >= step.1;
        // A repeated tile takes whole pixels, or a seam would show between any two of them.
        let k = if repeat { ((step.0 * kx).round().max(1.0) / step.0, (step.1 * ky).round().max(1.0) / step.1) } else { (kx, ky) };
        let start = if repeat { (t.bbox.x0, t.bbox.y0) } else { (inside.x0, inside.y0) };
        let size = if repeat { step } else { (inside.width(), inside.height()) };
        // Turned patterns are painted straight and turned with the rest, so they may need more than there is to see.
        let size = ((size.0 * k.0).ceil().clamp(1.0, 4096.0) as u32, (size.1 * k.1).ceil().clamp(1.0, 4096.0) as u32);
        let to_tile = Affine::scale_non_uniform(k.0, k.1) * Affine::translate((-start.0, -start.1));
        let key = (t.cache_key(), to_tile.as_coeffs().map(f64::to_bits));
        if let Some((px, m)) = self.kept.tiles.get(&key).filter(|_| repeat) {
            return Some((px.clone(), *m, repeat));
        }
        let reach = |from: f64, to: f64, a: f64, b: f64, step: f64| (((from - b) / step).floor() as i64 + 1, ((to - a) / step).ceil() as i64 - 1);
        let (i0, i1) = reach(start.0, start.0 + size.0 as f64 / k.0, t.bbox.x0, t.bbox.x1, step.0);
        let (j0, j1) = reach(start.1, start.1 + size.1 as f64 / k.1, t.bbox.y0, t.bbox.y1, step.1);
        if (i1 - i0 + 1).checked_mul(j1 - j0 + 1).is_none_or(|n| n > COPIES) {
            return None;
        }
        let mut p = Painter::bare(self.memory, [0, 0, size.0 as i32, size.1 as i32]);
        p.pattern = true;
        for (j, i) in (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (j, i))) {
            t.interpret(&mut p, to_tile * Affine::translate((i as f64 * step.0, j as f64 * step.1)));
        }
        let px = Arc::new(Pixels { w: size.0, h: size.1, data: p.finish() });
        let m = t.matrix * to_tile.inverse();
        if repeat && self.keep(px.data.len()) {
            self.kept.tiles.insert(key, (px.clone(), m));
        }
        Some((px, m, repeat))
    }

    // --- Paths ---

    fn fill(&mut self, path: &BezPath, rule: FillRule, props: &DrawProps<'_>) {
        let mut own = Path::default();
        add(&mut own, path, props.transform);
        self.draw(&own, Affine::IDENTITY, rule, None, props, (props.transform * path.control_box().to_path(0.1)).control_box());
    }

    /// `least`: how many pixels wide a line has to be.
    fn stroke(&mut self, path: &BezPath, s: &StrokeProps, props: &DrawProps<'_>, least: f64) {
        let m = props.transform;
        let (kx, ky) = scales(&m);
        let k = kx.max(ky);
        if !(k > 0.0 && k.is_finite()) {
            return;
        }
        let width = (s.line_width as f64).max(if self.pattern { 0.01 } else { least } / k);
        // Alike in both directions, so the path can go to pixels first, in full precision.
        let [a, b, c, d, ..] = m.as_coeffs();
        let even = (kx - ky).abs() < 1e-3 * k && (a * c + b * d).abs() < 1e-3 * k * k;
        let (first, then, up) = if even { (m, Affine::IDENTITY, k) } else { (Affine::IDENTITY, m, 1.0) };
        // Dashes that can't be told apart are a line.
        let sum: f64 = s.dash_array.iter().map(|d| d.abs() as f64).sum();
        let dashes = if sum * k >= 0.1 && s.dash_array.iter().all(|d| *d >= 0.0) { s.dash_array.iter().map(|d| (*d as f64 * up) as f32).collect() } else { vec![] };
        let stroke = Stroke {
            width: (width * up) as f32,
            cap: match s.line_cap {
                kurbo::Cap::Butt => LineCap::Butt,
                kurbo::Cap::Round => LineCap::Round,
                kurbo::Cap::Square => LineCap::Square,
            },
            join: match s.line_join {
                kurbo::Join::Miter => LineJoin::Miter,
                kurbo::Join::Round => LineJoin::Round,
                kurbo::Join::Bevel => LineJoin::Bevel,
            },
            miter: s.miter_limit.max(1.0),
            dashes,
            offset: (s.dash_offset as f64 * up) as f32,
            dots: true,
        };
        let mut own = Path::default();
        add(&mut own, path, first);
        let far = width / 2.0 * (s.miter_limit as f64).max(1.5);
        let area = (m * path.control_box().inflate(far, far).to_path(0.1)).control_box();
        self.draw(&own, then, FillRule::NonZero, Some(&stroke), props, area);
    }

    // --- Letters ---

    fn shape(&self, g: &OutlineGlyph, ppem: f32) -> Option<Rc<BezPath>> {
        let mut all = self.memory.shapes.borrow_mut();
        if all.len() > SHAPES {
            all.clear();
        }
        // A mended font has no hints worth following.
        let make = || match self.mended(g) {
            Some(path) => (ppem == 0.0).then_some(path),
            None if ppem == 0.0 => Some(g.outline()),
            None => g.hinted_outline(ppem, &self.memory.hints).filter(|s| !s.elements().is_empty()),
        };
        all.entry((g.identifier().glyph_key(), ppem.to_bits())).or_insert_with(|| make().map(Rc::new)).clone()
    }

    /// The letter from a font that couldn't be read as it is. Every font is looked at once.
    fn mended(&self, g: &OutlineGlyph) -> Option<BezPath> {
        let f = g.font_data()?;
        let mut all = self.memory.mended.borrow_mut();
        let font = all.entry(f.cache_key).or_insert_with(|| mend::mended((*f.data).as_ref())).as_ref()?;
        mend::outline(font, g.glyph_id().to_u32())
    }

    fn letters(&mut self, run: &GlyphRun<'_, '_>, props: &DrawProps<'_>) {
        let mut all = Path::default();
        let mut area: Option<Area> = None;
        for g in run.glyphs() {
            let Glyph::Outline(o) = &**g else { continue };
            let m = props.transform * g.transform();
            let [a, b, c, d, e, f] = m.as_coeffs();
            let ppem = d.abs() * 1000.0;
            // Heights of letters are fitted to pixels, like those of all other text. Widths stay as the page has them.
            let fitted = (b == 0.0 && run.writing_mode() == WritingMode::Horizontal && (4.0..=128.0).contains(&ppem)).then(|| self.shape(o, ppem as f32)).flatten();
            let (shape, m) = match fitted {
                Some(s) => (s, Affine::new([a, b, c, d, e, f.round()])),
                None => (self.shape(o, 0.0).unwrap_or_default(), m),
            };
            if shape.elements().is_empty() {
                continue;
            }
            let own = (m * shape.control_box().to_path(0.1)).control_box();
            if self.seen(own).is_some() {
                area = Some(area.map_or(own, |a| a.union(own)));
                add(&mut all, &shape, m);
            }
        }
        if let Some(area) = area {
            self.draw(&all, Affine::IDENTITY, FillRule::NonZero, None, props, area);
        }
    }

    fn outlines(&mut self, run: &GlyphRun<'_, '_>, props: &DrawProps<'_>, s: &StrokeProps) {
        let mut all = BezPath::new();
        for g in run.glyphs() {
            if let Glyph::Outline(o) = &**g {
                all.extend(g.transform() * &*self.shape(o, 0.0).unwrap_or_default());
            }
        }
        // A whole pixel would make small letters look bold.
        self.stroke(&all, s, props, 0.25);
    }
}

impl<'a> Device<'a> for Painter<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if let DrawMode::Fill(rule) | DrawMode::FillAndStroke(rule, _) = mode {
            self.fill(path, *rule, &props);
        }
        if let DrawMode::Stroke(s) | DrawMode::FillAndStroke(_, s) = mode {
            self.stroke(path, s, &props, 1.0);
        }
    }

    fn draw_rect(&mut self, rect: &Area, props: DrawProps<'a>, mode: &DrawMode) {
        if let DrawMode::Fill(rule) | DrawMode::FillAndStroke(rule, _) = mode {
            if straight(&props.transform) && !self.pattern {
                let r = whole(props.transform.transform_rect_bbox(*rect));
                self.fill(&r.to_path(0.1), *rule, &DrawProps { transform: Affine::IDENTITY, ..props.clone() });
            } else {
                self.fill(&rect.to_path(0.1), *rule, &props);
            }
        }
        if let DrawMode::Stroke(s) | DrawMode::FillAndStroke(_, s) = mode {
            self.stroke(&rect.to_path(0.1), s, &props, 1.0);
        }
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        let to = self.shift();
        let l = self.layers.last_mut().unwrap();
        let (mut region, open) = l.open().clone();
        let mut own = Path::default();
        add(&mut own, &clip.path, to);
        region.and(&own, &IDENTITY, clip.fill == FillRule::EvenOdd, (l.surface.w, l.surface.h));
        l.clips.push((region, open.intersect(around(clip.path.control_box()))));
    }

    fn push_clip_rect(&mut self, rect: &Area) {
        // Whole pixels, so that strips of a cut picture leave no seams between them.
        self.push_clip_path(&ClipPath { path: around(*rect).to_path(0.1), fill: FillRule::NonZero });
    }

    fn pop_clip(&mut self) {
        let l = self.layers.last_mut().unwrap();
        if l.clips.len() > 1 {
            l.clips.pop();
        }
    }

    fn push_transparency_group(&mut self, opacity: f32, mask: Option<SoftMask<'a>>, mode: BlendMode, isolated: bool, knockout: bool) {
        // What is inside blends with the page itself, so a picture of its own would only make it worse.
        let through = opacity >= 1.0 && mask.is_none() && mode == BlendMode::Normal && !isolated && !knockout;
        if !through {
            self.begin(self.top().open().1, opacity, mask.as_ref(), blend(mode));
        }
        self.layers.last_mut().unwrap().through.push(through);
    }

    fn pop_transparency_group(&mut self) {
        match self.layers.last_mut().unwrap().through.pop() {
            Some(false) => self.lay_down(),
            _ => {}
        }
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let fills = matches!(mode, DrawMode::Fill(_) | DrawMode::FillAndStroke(..));
        if fills {
            self.letters(run, &props);
        }
        if let DrawMode::Stroke(s) | DrawMode::FillAndStroke(_, s) = mode {
            self.outlines(run, &props, s);
        }
        if !matches!(mode, DrawMode::Invisible) {
            for g in run.glyphs() {
                if let Glyph::Type3(t) = &**g {
                    t.interpret(self, props.transform, g.transform(), &props.paint);
                }
            }
        }
    }

    fn draw_image(&mut self, image: hayro_interpret::Image<'a, '_>, props: ImageDrawProps<'a>) {
        let m = props.transform;
        let area = m.transform_rect_bbox(Area::new(0.0, 0.0, image.width() as f64, image.height() as f64));
        let place = if straight(&m) { whole(area) } else { area };
        let Some(seen) = self.seen(place) else { return };
        let mix = blend(props.blend_mode);
        if props.soft_mask.is_some() {
            self.begin(place, 1.0, props.soft_mask.as_ref(), mix);
            self.draw_image(image, ImageDrawProps { soft_mask: None, blend_mode: BlendMode::Normal, ..props });
            return self.lay_down();
        }
        let (kx, ky) = scales(&m);
        let wanted = |w: u32, h: u32| Some(((kx * w as f64).ceil().max(1.0) as u32, (ky * h as f64).ceil().max(1.0) as u32));
        let size = wanted(image.width(), image.height());
        match image {
            hayro_interpret::Image::Raster(r) => r.with_rgba(
                |data, alpha| {
                    if let Some(px) = images::picture(data, alpha, &m, place, seen) {
                        self.stamp(px, (seen[0], seen[1]), 1.0, mix);
                    }
                },
                size,
            ),
            hayro_interpret::Image::Stencil(s) => s.with_stencil(
                |data, ink| match ink {
                    Ink::Color(c) => {
                        if let Some(px) = images::stencil(&data, color(c.to_rgba()), &m, place, seen) {
                            self.stamp(px, (seen[0], seen[1]), 1.0, mix);
                        }
                    }
                    Ink::Pattern(_) => {
                        let Some(px) = images::stencil(&data, Color { r: 0, g: 0, b: 0, a: 255 }, &m, place, seen) else { return };
                        self.begin(place, 1.0, None, mix);
                        let props = DrawProps { transform: Affine::IDENTITY, paint: ink.clone(), soft_mask: None, blend_mode: BlendMode::Normal };
                        self.fill(&place.to_path(0.1), FillRule::NonZero, &props);
                        self.stamp(px, (seen[0], seen[1]), 1.0, Mix::DstIn);
                        self.lay_down();
                    }
                },
                size,
            ),
        }
    }
}

/// The part of a page on the paper: its corner is that of the crop box.
pub fn clip_to_page(p: &mut Painter<'_>, page: hayro_interpret::hayro_syntax::object::Rect, m: Affine) {
    // A box without any size is a mistake, and the page has the usual one instead.
    if page.width() > 0.0 && page.height() > 0.0 {
        p.push_clip_rect(&m.transform_rect_bbox(page.to_kurbo()));
    }
}
