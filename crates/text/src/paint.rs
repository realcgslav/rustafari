//! Colour glyphs from the `COLR` table, both the flat layers of version 0 and the paint trees of version 1.
//!
//! `skrifa` walks the tree and calls `Painter`, which draws into an image of the glyph's size. The base matrix turns
//! font units into pixels with y down. Pixels are premultiplied, in floats, because layers stack.

use crate::{Bitmap, Face, Palette};
use skrifa::{
    FontRef, GlyphId, MetadataProvider, Tag,
    color::{Brush, ColorPainter, ColorStop, CompositeMode as Mode, Extend, Transform},
    instance::{Location, Size},
    outline::{DrawSettings, OutlinePen},
    raw::{TableProvider, types::{BoundingBox, Point}},
};
use swash::zeno::{Command, Format, Mask, Origin};

type Pixel = [f32; 4];

/// The most pixels of all layers and clips of one glyph together. A hostile font could stack 64 layers of any size.
const BUDGET: usize = 32 << 20;
/// The number of a colour that means the colour of the text.
const INK: u16 = 0xFFFF;

/// Whether the font can have glyphs in colours, and whether some are in the colour of the text.
pub fn kind(font: &swash::FontRef) -> (bool, bool) {
    let Some(colr) = font.table(crate::tag(b"COLR")) else { return (false, false) };
    let word = |at: usize| Some(u16::from_be_bytes(*colr.get(at..)?.first_chunk()?) as usize);
    let layers = || Some((word(8)? << 16 | word(10)?, word(12)?));
    let flat = layers().and_then(|(at, n)| colr.get(at..)?.chunks_exact(4).take(n).find(|l| l[2..] == INK.to_be_bytes())).is_some();
    // Searching the paint trees of version 1 would cost more than a second image of the glyph.
    (true, flat || word(0) > Some(0))
}

/// The colours of the palette chosen by `font-palette`.
fn colors(font: &FontRef, palette: Option<&Palette>) -> Vec<Pixel> {
    let all = font.color_palettes();
    let base = palette.map_or(0, |p| p.1);
    let number = if base < 0 {
        // Flags of palettes for light and for dark backgrounds.
        let flag = -base as u32;
        (0..all.len()).find(|&i| all.get(i).and_then(|p| p.palette_type()).is_some_and(|t| t.bits() & flag != 0))
    } else {
        u16::try_from(base).ok().filter(|&n| n < all.len())
    };
    let part = |v: u8| v as f32 / 255.0;
    let mut out: Vec<Pixel> = all.get(number.unwrap_or(0)).map(|p| p.colors().iter().map(|c| [c.red, c.green, c.blue, c.alpha].map(part)).collect()).unwrap_or_default();
    for (i, c) in palette.iter().flat_map(|p| &p.2) {
        if let Some(own) = out.get_mut(*i as usize) {
            *own = c.map(part);
        }
    }
    out
}

/// Whether the glyph has colours.
pub fn has(face: &Face, glyph: u16) -> bool {
    face.colored && face.place().is_some_and(|(font, _)| font.color_glyphs().get(GlyphId::from(glyph)).is_some())
}

/// The image of a colour glyph. `None` when it has no colours. `base` turns font units into pixels with y up.
pub fn render(face: &Face, glyph: u16, base: Transform, ink: [u8; 3]) -> Option<Bitmap> {
    let (font, place) = face.place()?;
    let color = font.color_glyphs().get(GlyphId::from(glyph))?;
    let mut bounds = Bounds { font: &font, place: &place, at: vec![base], all: None };
    if let Some(b) = color.bounding_box(&place, Size::unscaled()) {
        bounds.add(b);
    } else if color.paint(&place, &mut bounds).is_err() {
        // A tree that refers to itself. Like in Chrome, nothing is drawn.
        bounds.all = None;
    }
    let empty = Bitmap { left: 0, top: 0, width: 0, height: 0, color: true, data: vec![] };
    let Some(b) = bounds.all else { return Some(empty) };
    let (x0, y0, x1, y1) = (b.x_min.floor(), b.y_min.floor(), b.x_max.ceil(), b.y_max.ceil());
    let (w, h) = (x1 - x0, y1 - y0);
    if !(w > 0.0 && h > 0.0 && w * h <= BUDGET as f32) {
        return Some(empty);
    }
    let (w, h) = (w as usize, h as usize);
    let down = Transform { xx: 1.0, yx: 0.0, xy: 0.0, yy: -1.0, dx: -x0, dy: y1 };
    let mut p = Painter {
        font: &font,
        place: &place,
        colors: colors(&font, face.palette.as_ref()),
        ink: ink.map(|v| v as f32 / 255.0),
        size: (w, h),
        at: vec![down * base],
        clips: vec![],
        layers: vec![vec![[0.0; 4]; w * h]],
        full: false,
    };
    if color.paint(&place, &mut p).is_err() || p.full {
        return Some(empty);
    }
    let straight = |[r, g, b, a]: Pixel| [r / a, g / a, b / a, a].map(|v| if a > 0.0 { (v * 255.0 + 0.5) as u8 } else { 0 });
    let data = p.layers[0].iter().flat_map(|p| straight(*p)).collect();
    Some(Bitmap { left: x0 as i32, top: y1 as i32, width: w as u32, height: h as u32, color: true, data })
}

impl Face {
    /// The font for `skrifa` and its position on the axes.
    pub(crate) fn place(&self) -> Option<(FontRef<'_>, Location)> {
        let font = FontRef::from_index((*self.data).as_ref(), self.index as u32).ok()?;
        let place = font.axes().location(self.axes.iter().map(|a| (Tag::from_be_bytes(a.0.to_be_bytes()), a.1)));
        Some((font, place))
    }

    pub(crate) fn units_per_em(&self) -> f32 {
        self.place().and_then(|(f, _)| Some(f.head().ok()?.units_per_em())).filter(|u| *u > 0).unwrap_or(1000) as f32
    }
}

fn apply(m: &Transform, x: f32, y: f32) -> (f32, f32) {
    (m.xx * x + m.xy * y + m.dx, m.yx * x + m.yy * y + m.dy)
}

fn inverse(m: &Transform) -> Option<Transform> {
    let d = m.xx * m.yy - m.xy * m.yx;
    (d.is_finite() && d.abs() > 1e-12).then(|| Transform {
        xx: m.yy / d,
        yx: -m.yx / d,
        xy: -m.xy / d,
        yy: m.xx / d,
        dx: (m.xy * m.dy - m.yy * m.dx) / d,
        dy: (m.yx * m.dx - m.xx * m.dy) / d,
    })
}

/// Collects an outline moved by a matrix.
struct Pen(Transform, Vec<Command>);

impl Pen {
    fn point(&self, x: f32, y: f32) -> swash::zeno::Vector {
        apply(&self.0, x, y).into()
    }

    fn outline(font: &FontRef, place: &Location, glyph: GlyphId, m: Transform) -> Vec<Command> {
        let mut pen = Pen(m, vec![]);
        if let Some(o) = font.outline_glyphs().get(glyph) {
            _ = o.draw(DrawSettings::unhinted(Size::unscaled(), place), &mut pen);
        }
        pen.1
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.1.push(Command::MoveTo(self.point(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.1.push(Command::LineTo(self.point(x, y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.1.push(Command::QuadTo(self.point(cx, cy), self.point(x, y)));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.1.push(Command::CurveTo(self.point(ax, ay), self.point(bx, by), self.point(x, y)));
    }
    fn close(&mut self) {
        self.1.push(Command::Close);
    }
}

fn corners(b: &BoundingBox<f32>) -> [(f32, f32); 4] {
    [(b.x_min, b.y_min), (b.x_max, b.y_min), (b.x_max, b.y_max), (b.x_min, b.y_max)]
}

/// The area covered by all shapes, for glyphs that do not say it themselves.
struct Bounds<'a> {
    font: &'a FontRef<'a>,
    place: &'a Location,
    at: Vec<Transform>,
    all: Option<BoundingBox<f32>>,
}

impl Bounds<'_> {
    fn add(&mut self, b: BoundingBox<f32>) {
        for (x, y) in corners(&b).map(|(x, y)| apply(&self.at[self.at.len() - 1], x, y)) {
            let a = self.all.get_or_insert(BoundingBox { x_min: x, y_min: y, x_max: x, y_max: y });
            *a = BoundingBox { x_min: a.x_min.min(x), y_min: a.y_min.min(y), x_max: a.x_max.max(x), y_max: a.y_max.max(y) };
        }
    }
}

impl ColorPainter for Bounds<'_> {
    fn push_transform(&mut self, t: Transform) {
        self.at.push(self.at[self.at.len() - 1] * t);
    }
    fn pop_transform(&mut self) {
        self.at.pop();
    }
    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        if let Some(b) = self.font.glyph_metrics(Size::unscaled(), self.place).bounds(glyph) {
            self.add(b);
        }
    }
    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        self.add(b);
    }
    fn pop_clip(&mut self) {}
    fn fill(&mut self, _: Brush<'_>) {}
    fn push_layer(&mut self, _: Mode) {}
}

struct Painter<'a> {
    font: &'a FontRef<'a>,
    place: &'a Location,
    colors: Vec<Pixel>,
    ink: [f32; 3],
    size: (usize, usize),
    at: Vec<Transform>,
    /// Coverage of the clips, each already limited by the ones below it.
    clips: Vec<Vec<u8>>,
    layers: Vec<Vec<Pixel>>,
    /// The glyph needs more memory than it may have.
    full: bool,
}

impl Painter<'_> {
    fn matrix(&self) -> Transform {
        self.at[self.at.len() - 1]
    }

    fn fits(&mut self) -> bool {
        self.full |= (self.layers.len() + self.clips.len() + 1) * self.size.0 * self.size.1 > BUDGET;
        !self.full
    }

    fn clip(&mut self, path: Vec<Command>) {
        if !self.fits() {
            return self.clips.push(vec![]);
        }
        let mut mask = vec![0; self.size.0 * self.size.1];
        if !path.is_empty() {
            Mask::new(&path[..]).format(Format::Alpha).origin(Origin::TopLeft).size(self.size.0 as u32, self.size.1 as u32).render_into(&mut mask, None);
        }
        if let Some(below) = self.clips.last() {
            mask.iter_mut().zip(below).for_each(|(m, b)| *m = ((*m as u32 * *b as u32 + 127) / 255) as u8);
        }
        self.clips.push(mask);
    }

    /// Colour with straight alpha.
    fn color(&self, number: u16, alpha: f32) -> Pixel {
        let [r, g, b, a] = if number == INK { [self.ink[0], self.ink[1], self.ink[2], 1.0] } else { self.colors.get(number as usize).copied().unwrap_or_default() };
        [r, g, b, (a * alpha).clamp(0.0, 1.0)]
    }
}

fn premultiplied([r, g, b, a]: Pixel) -> Pixel {
    [r * a, g * a, b * a, a]
}

fn between(a: Pixel, b: Pixel, t: f32) -> Pixel {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Colour in a place of a gradient. Like in Skia, alpha is multiplied in after the interpolation.
fn shade(stops: &[(f32, Pixel)], extend: Extend, t: f32) -> Pixel {
    let t = match extend {
        Extend::Repeat => t - t.floor(),
        Extend::Reflect => 1.0 - ((t.rem_euclid(2.0)) - 1.0).abs(),
        _ => t,
    };
    let next = stops.partition_point(|s| s.0 <= t);
    premultiplied(match (next.checked_sub(1).map(|i| stops[i]), stops.get(next)) {
        (Some(a), Some(b)) => between(a.1, b.1, (t - a.0) / (b.0 - a.0)),
        (Some(a), None) => a.1,
        (None, Some(b)) => b.1,
        (None, None) => return [0.0; 4],
    })
}

/// Place of a point between two circles: the largest `t` with a radius that is not negative.
fn conical(p: (f32, f32), c0: Point<f32>, r0: f32, c1: Point<f32>, r1: f32) -> Option<f32> {
    let (cx, cy, dr) = (c1.x - c0.x, c1.y - c0.y, r1 - r0);
    let (px, py) = (p.0 - c0.x, p.1 - c0.y);
    let a = cx * cx + cy * cy - dr * dr;
    let b = px * cx + py * cy + r0 * dr;
    let c = px * px + py * py - r0 * r0;
    let good = |t: f32| (t.is_finite() && r0 + t * dr >= 0.0).then_some(t);
    if a.abs() < 1e-6 * (cx * cx + cy * cy + dr * dr) {
        return good(c / (2.0 * b));
    }
    let root = (b * b - a * c).max(-1.0);
    if root < 0.0 {
        return None;
    }
    let (s, t) = ((b + root.sqrt()) / a, (b - root.sqrt()) / a);
    good(s.max(t)).or_else(|| good(s.min(t)))
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, t: Transform) {
        self.at.push(self.matrix() * t);
    }

    fn pop_transform(&mut self) {
        self.at.pop();
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        self.clip(Pen::outline(self.font, self.place, glyph, self.matrix()));
    }

    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        let mut pen = Pen(self.matrix(), vec![]);
        for (i, (x, y)) in corners(&b).into_iter().enumerate() {
            if i == 0 { pen.move_to(x, y) } else { pen.line_to(x, y) }
        }
        pen.close();
        self.clip(pen.1);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        if self.full {
            return;
        }
        let stops = |list: &[ColorStop]| list.iter().map(|s| (s.offset, self.color(s.palette_index, s.alpha))).collect::<Vec<_>>();
        type Shader = Box<dyn Fn(f32, f32) -> Pixel>;
        let paint: Shader = match brush {
            Brush::Solid { palette_index, alpha } => {
                let c = premultiplied(self.color(palette_index, alpha));
                Box::new(move |_, _| c)
            }
            Brush::LinearGradient { p0, p1, color_stops, extend } => {
                let (stops, d) = (stops(color_stops), (p1.x - p0.x, p1.y - p0.y));
                let long = d.0 * d.0 + d.1 * d.1;
                Box::new(move |x, y| if long > 0.0 { shade(&stops, extend, ((x - p0.x) * d.0 + (y - p0.y) * d.1) / long) } else { [0.0; 4] })
            }
            Brush::RadialGradient { c0, r0, c1, r1, color_stops, extend } => {
                let stops = stops(color_stops);
                Box::new(move |x, y| conical((x, y), c0, r0, c1, r1).map_or([0.0; 4], |t| shade(&stops, extend, t)))
            }
            Brush::SweepGradient { c0, start_angle, end_angle, color_stops, extend } => {
                let (stops, turn) = (stops(color_stops), end_angle - start_angle);
                // Angles run clockwise, and y points up here.
                Box::new(move |x, y| {
                    let angle = (c0.y - y).atan2(x - c0.x).to_degrees().rem_euclid(360.0);
                    let t = if turn != 0.0 { (angle - start_angle) / turn } else if angle < start_angle { 0.0 } else { 1.0 };
                    shade(&stops, extend, t)
                })
            }
        };
        let Some(back) = inverse(&self.matrix()) else { return };
        let (w, clip) = (self.size.0, self.clips.last());
        let Some(layer) = self.layers.last_mut() else { return };
        for (i, d) in layer.iter_mut().enumerate() {
            let k = clip.map_or(255, |c| c[i]) as f32 / 255.0;
            if k > 0.0 {
                let (x, y) = apply(&back, (i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let s = paint(x, y).map(|v| v * k);
                *d = std::array::from_fn(|j| s[j] + d[j] * (1.0 - s[3]));
            }
        }
    }

    fn push_layer(&mut self, _: Mode) {
        let layer = if self.fits() { vec![[0.0; 4]; self.size.0 * self.size.1] } else { vec![] };
        self.layers.push(layer);
    }

    fn pop_layer_with_mode(&mut self, mode: Mode) {
        let (Some(top), Some(below)) = (self.layers.pop(), self.layers.last_mut()) else { return };
        let clip = self.clips.last();
        for (i, (d, s)) in below.iter_mut().zip(top).enumerate().take(if self.full { 0 } else { usize::MAX }) {
            let k = clip.map_or(255, |c| c[i]) as f32 / 255.0;
            *d = between(*d, compose(mode, s, *d), k);
        }
    }
}

/// Source `s` laid on `d`, both premultiplied. Formulas come from Compositing and Blending.
fn compose(mode: Mode, s: Pixel, d: Pixel) -> Pixel {
    let (sa, da) = (s[3], d[3]);
    let parts = |a: f32, b: f32| std::array::from_fn(|i| (s[i] * a + d[i] * b).clamp(0.0, 1.0));
    match mode {
        Mode::Clear => return [0.0; 4],
        Mode::Src => return s,
        Mode::Dest => return d,
        Mode::SrcOver => return parts(1.0, 1.0 - sa),
        Mode::DestOver => return parts(1.0 - da, 1.0),
        Mode::SrcIn => return parts(da, 0.0),
        Mode::DestIn => return parts(0.0, sa),
        Mode::SrcOut => return parts(1.0 - da, 0.0),
        Mode::DestOut => return parts(0.0, 1.0 - sa),
        Mode::SrcAtop => return parts(da, 1.0 - sa),
        Mode::DestAtop => return parts(1.0 - da, sa),
        Mode::Xor => return parts(1.0 - da, 1.0 - sa),
        Mode::Plus => return parts(1.0, 1.0),
        _ => {}
    }
    let straight = |p: Pixel| -> [f32; 3] { std::array::from_fn(|i| if p[3] > 0.0 { p[i] / p[3] } else { 0.0 }) };
    let (cs, cb) = (straight(s), straight(d));
    let each = |f: fn(f32, f32) -> f32| -> [f32; 3] { std::array::from_fn(|i| f(cb[i], cs[i])) };
    fn hard(b: f32, s: f32) -> f32 {
        if s <= 0.5 { b * 2.0 * s } else { b + (2.0 * s - 1.0) - b * (2.0 * s - 1.0) }
    }
    let mixed = match mode {
        Mode::Multiply => each(|b, s| b * s),
        Mode::Screen => each(|b, s| b + s - b * s),
        Mode::Overlay => each(|b, s| hard(s, b)),
        Mode::Darken => each(f32::min),
        Mode::Lighten => each(f32::max),
        Mode::ColorDodge => each(|b, s| if b <= 0.0 { 0.0 } else if s >= 1.0 { 1.0 } else { (b / (1.0 - s)).min(1.0) }),
        Mode::ColorBurn => each(|b, s| if b >= 1.0 { 1.0 } else if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - b) / s).min(1.0) }),
        Mode::HardLight => each(hard),
        Mode::SoftLight => each(|b, s| {
            let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
            if s <= 0.5 { b - (1.0 - 2.0 * s) * b * (1.0 - b) } else { b + (2.0 * s - 1.0) * (d - b) }
        }),
        Mode::Difference => each(|b, s| (b - s).abs()),
        Mode::Exclusion => each(|b, s| b + s - 2.0 * b * s),
        Mode::HslHue => with_light(with_saturation(cs, saturation(cb)), light(cb)),
        Mode::HslSaturation => with_light(with_saturation(cb, saturation(cs)), light(cb)),
        Mode::HslColor => with_light(cs, light(cb)),
        Mode::HslLuminosity => with_light(cb, light(cs)),
        _ => cs,
    };
    std::array::from_fn(|i| if i == 3 { sa + da - sa * da } else { s[i] * (1.0 - da) + d[i] * (1.0 - sa) + mixed[i] * sa * da })
}

fn light(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn edges(c: [f32; 3]) -> (f32, f32) {
    (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]))
}

fn saturation(c: [f32; 3]) -> f32 {
    edges(c).1 - edges(c).0
}

fn with_saturation(c: [f32; 3], s: f32) -> [f32; 3] {
    let (lo, hi) = edges(c);
    c.map(|v| if hi > lo { (v - lo) * s / (hi - lo) } else { 0.0 })
}

fn with_light(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - light(c);
    let c = c.map(|v| v + d);
    let (lo, hi) = edges(c);
    let c = if lo < 0.0 { c.map(|v| l + (v - l) * l / (l - lo)) } else { c };
    if hi > 1.0 { c.map(|v| l + (v - l) * (1.0 - l) / (hi - l)) } else { c }
}
