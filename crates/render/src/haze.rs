//! Shadows of boxes: a box with round corners under a Gaussian blur. How dark a pixel is depends only on where the edges are, so
//! what has been worked out for one frame is good for the next ones, and for every box with the same corners and blur.
//!
//! The middle of a large box is all the same, and so are its edges along their length. Only the corners, one column and one row
//! between them are kept: nine pieces. Everything is counted in whole steps of 1/255, in which the painting rounds anyway.

use crate::shape::{Rect, Shape};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, OnceLock},
};

/// The most bytes kept for one shadow and for all of them.
const ONE: usize = 512 << 10;
const ALL: usize = 4 << 20;
/// A blur below this many pixels can't be seen.
const SHARP: f32 = 0.3;

/// Sizes and places beyond this are cut, so that all of them can be counted in whole pixels.
const FAR: f32 = 1e9;

/// A shadow inside of a box may have eaten all of it and more. What is no number is nothing, which `clamp` would let through.
fn length(v: f32) -> f32 {
    v.max(0.0).min(FAR)
}

/// A shadow without a place: its size after the cut, corners, blur, and whether it falls inside the box.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key([u32; 12]);

pub(crate) struct Haze {
    key: Key,
    /// The box that casts it, at the origin and without the repeated middle.
    shape: Shape,
    sigma: f32,
    pub inset: bool,
    /// So many pixels around the shape are counted.
    reach: i32,
    /// The number of columns and rows.
    size: (i32, i32),
    /// All steps, made by whoever paints them first. `None` when they would take too much memory.
    kept: Option<OnceLock<Box<[u8]>>>,
}

/// Two of the same kind look the same, whatever has been made of them.
impl PartialEq for Haze {
    fn eq(&self, other: &Haze) -> bool {
        self.key == other.key
    }
}

/// Shadows used by the last frame.
#[derive(Default)]
pub(crate) struct Hazes(HashMap<Key, Arc<Haze>>);

impl Hazes {
    pub fn get(&mut self, shape: &Shape, sigma: f32, inset: bool) -> Arc<Haze> {
        let rect = Rect::new(0.0, 0.0, length(shape.rect.w()), length(shape.rect.h()));
        let radii = Shape { rect, radii: shape.radii }.normalize().radii;
        // Beyond six deviations the blur is exactly nothing or everything.
        let far = (sigma * 6.0).ceil() + 1.0;
        let end = radii.iter().fold(0.0, |m: f32, r| m.max(r.0).max(r.1)).ceil() + far;
        let cut = |v: f32| v.min(2.0 * end + 1.0);
        let shape = Shape { rect: Rect::new(0.0, 0.0, cut(rect.w()), cut(rect.h())), radii };
        let mut key = [shape.rect.x1.to_bits(), shape.rect.y1.to_bits(), sigma.to_bits(), inset as u32, 0, 0, 0, 0, 0, 0, 0, 0];
        key[4..].copy_from_slice(radii.map(|r| [r.0.to_bits(), r.1.to_bits()]).as_flattened());
        let key = Key(key);
        if let Some(h) = self.0.get(&key) {
            return h.clone();
        }
        // Around a box nothing is painted beyond three deviations. A page may ask for a blur of any size.
        let reach = if inset { far } else { (sigma * 3.0).ceil() + 1.0 }.min(1e6) as i32;
        let size = (shape.rect.x1 as i32 + 2 * reach, shape.rect.y1 as i32 + 2 * reach);
        let mut haze = Haze { key: key.clone(), shape, sigma, inset, reach, size, kept: None };
        if haze.bytes() <= ONE && haze.bytes() + self.bytes() <= ALL {
            haze.kept = Some(OnceLock::new());
        }
        let haze = Arc::new(haze);
        self.0.insert(key, haze.clone());
        haze
    }

    /// The most that the kept ones may take when all have been made.
    pub fn bytes(&self) -> usize {
        self.0.values().filter(|h| h.kept.is_some()).map(|h| h.bytes()).sum()
    }

    /// Lets go of what no command uses.
    pub fn tidy(&mut self) {
        self.0.retain(|_, h| Arc::strong_count(h) > 1);
    }
}

/// Where the columns or rows of a shadow lie on the screen.
#[derive(Clone, Copy)]
pub(crate) struct Side {
    /// The first pixel of the box, and how far from it the shadow begins.
    from: i32,
    reach: i32,
    len: i32,
    /// The repeated piece: where it begins, counted from `from`, and how many times more it is there.
    middle: i32,
    more: i32,
}

impl Side {
    fn new(a: f32, b: f32, len: i32, reach: i32) -> Side {
        let (size, whole) = (len - 2 * reach, length(b - a) as i32);
        Side { from: a.clamp(-FAR, FAR) as i32, reach, len, middle: size / 2, more: whole - size }
    }

    /// The kept column or row for pixel `v` of the screen.
    pub fn at(&self, v: i32) -> usize {
        let v = v - self.from;
        let v = if v <= self.middle { v } else { (v - self.more).max(self.middle) };
        (v + self.reach).clamp(0, self.len - 1) as usize
    }

    /// Cuts pixels `a..b` of the screen into stretches. In every second one, the first one included, all pixels are alike, and in
    /// the others each has the next column.
    pub fn stretches(&self, a: i32, b: i32) -> [(i32, i32); 5] {
        let (first, middle) = (self.from - self.reach, self.from + self.middle);
        let cuts = [a, first, middle, middle + self.more + 1, first + self.len + self.more, b].map(|v| v.clamp(a, b));
        std::array::from_fn(|i| (cuts[i], cuts[i + 1]))
    }
}

impl Haze {
    /// One with its whole middle, that isn't kept.
    #[cfg(test)]
    pub fn uncut(shape: &Shape, sigma: f32, inset: bool) -> Haze {
        let reach = (sigma * 6.0).ceil() as i32 + 9;
        let shape = Shape { rect: Rect::new(0.0, 0.0, shape.rect.w(), shape.rect.h()), radii: shape.radii };
        Haze { key: Key([0; 12]), sigma, inset, reach, size: (shape.rect.x1 as i32 + 2 * reach, shape.rect.y1 as i32 + 2 * reach), kept: None, shape }
    }

    fn bytes(&self) -> usize {
        self.size.0 as usize * self.size.1 as usize
    }

    /// The columns and rows for a box on the screen.
    pub fn sides(&self, r: &Rect) -> (Side, Side) {
        (Side::new(r.x0, r.x1, self.size.0, self.reach), Side::new(r.y0, r.y1, self.size.1, self.reach))
    }

    /// Looks at some of the kept columns and rows.
    pub fn look(&self, columns: Range<usize>, rows: Range<usize>) -> Look<'_> {
        let wide = self.size.0 as usize;
        if let Some(kept) = &self.kept {
            let all = kept.get_or_init(|| {
                let (blur, mut out) = (Blur::new(self, 0..wide, 0..self.size.1 as usize), vec![0; self.bytes()]);
                let mut sum = vec![];
                out.chunks_exact_mut(wide).enumerate().for_each(|(j, row)| blur.row(j, &mut sum, row));
                out.into()
            });
            return Look { kept: Some((all, wide, columns)), blur: None, sum: vec![], row: vec![] };
        }
        Look { row: vec![0; columns.len()], blur: Some(Blur::new(self, columns, rows)), kept: None, sum: vec![] }
    }
}

pub(crate) struct Look<'a> {
    kept: Option<(&'a [u8], usize, Range<usize>)>,
    blur: Option<Blur<'a>>,
    sum: Vec<f32>,
    row: Vec<u8>,
}

impl Look<'_> {
    /// The steps of row `j` in the columns looked at.
    pub fn row(&mut self, j: usize) -> &[u8] {
        if let Some((all, wide, columns)) = &self.kept {
            return &all[j * wide..][columns.clone()];
        }
        if let Some(blur) = &self.blur {
            blur.row(j, &mut self.sum, &mut self.row);
        }
        &self.row
    }
}

/// The blur itself. The box is cut into strips across, each from its left edge to its right one. Along a strip the blur is known
/// exactly, and down the columns strips add up with the weight they have in a row.
struct Blur<'a> {
    haze: &'a Haze,
    columns: Range<usize>,
    strips: Vec<Strip>,
    /// What strips give in the columns near their edges, one after another.
    along: Vec<f32>,
}

/// Where a strip begins and ends, the columns it is blurred in, and those between them, which it covers whole.
struct Strip {
    y: (f32, f32),
    /// Its first place in `along`.
    at: usize,
    soft: [Range<usize>; 2],
    full: Range<usize>,
}

impl<'a> Blur<'a> {
    fn new(haze: &'a Haze, columns: Range<usize>, rows: Range<usize>) -> Blur<'a> {
        let (shape, sigma) = (&haze.shape, haze.sigma);
        let (w, h, [a, b, c, d]) = (shape.rect.x1, shape.rect.y1, shape.radii);
        let mut blur = Blur { haze, columns, strips: vec![], along: vec![] };
        if sigma < SHARP {
            return blur;
        }
        // The straight part is one strip. The others are the thinner the nearer they are to the tip of a corner, where the edge is
        // almost level, and a quarter of the deviation where it is steep.
        let (thin, far) = ((sigma / 4.0).max(1.0), sigma * 6.0);
        let (from, to) = (haze.middle(rows.start) - far, haze.middle(rows.end) + far);
        let (top, bottom) = (a.1.max(b.1), h - c.1.max(d.1));
        let mut add = |y0: f32, y1: f32| {
            let y = (y0 + y1) / 2.0;
            // How far the edge is from the side of the box, `v` below the top of a corner.
            let round = |(rx, ry): (f32, f32), v: f32| if v < ry { rx * (1.0 - (1.0 - ((ry - v) / ry).powi(2)).max(0.0).sqrt()) } else { 0.0 };
            let (left, right) = (round(a, y).max(round(d, h - y)), w - round(b, y).max(round(c, h - y)));
            // The columns looked at that lie before `v`.
            let before = |v: f32| ((v + haze.reach as f32 - 0.5).ceil().max(0.0) as usize).clamp(blur.columns.start, blur.columns.end) - blur.columns.start;
            let (a, d) = (before(left - far), before(right + far));
            let (b, c) = (before(left + far), before(right - far));
            let soft = if b < c { [a..b, c..d] } else { [a..d, d..d] };
            let at = blur.along.len();
            for i in soft.iter().cloned().flatten() {
                blur.along.push(haze.between(haze.middle(i + blur.columns.start), left, right));
            }
            blur.strips.push(Strip { y: (y0, y1), at, full: soft[0].end..soft[1].start, soft });
        };
        // Strips from the top or the bottom to `deep`, of those that lie between `near` and `last`.
        let mut cut = |deep: f32, near: f32, last: f32, place: &dyn Fn(f32) -> f32| {
            let n = (2.0 * deep / thin).ceil().min(1e6);
            let at = |i: f32| deep * (i / n).powi(2);
            let mut i = (n * (near / deep).clamp(0.0, 1.0).sqrt()).floor();
            while i < n && at(i) < last {
                let (a, b) = (place(at(i)), place(at(i + 1.0)));
                add(a.min(b), a.max(b));
                i += 1.0;
            }
        };
        let meet = (top + bottom) / 2.0;
        let (high, low) = if top < bottom { (top, bottom) } else { (meet, meet) };
        cut(high, from, to, &|v| v);
        cut(h - low, h - to, h - from, &|v| h - v);
        if high < low {
            add(high, low);
        }
        blur
    }

    /// Counts row `j`. `sum` is a place to work in.
    fn row(&self, j: usize, sum: &mut Vec<f32>, out: &mut [u8]) {
        let (haze, y) = (self.haze, self.haze.middle(j));
        sum.clear();
        if haze.sigma < SHARP {
            sum.extend(self.columns.clone().map(|i| haze.shape.coverage(haze.middle(i), y)));
        } else {
            sum.resize(out.len(), 0.0);
            let far = haze.sigma * 6.0;
            for strip in self.strips.iter().filter(|s| s.y.1 > y - far && s.y.0 < y + far) {
                let weight = haze.between(y, strip.y.0, strip.y.1);
                let mut along = &self.along[strip.at..];
                for soft in &strip.soft {
                    sum[soft.clone()].iter_mut().zip(along).for_each(|(s, a)| *s += a * weight);
                    along = &along[soft.len()..];
                }
                sum[strip.full.clone()].iter_mut().for_each(|s| *s += weight);
            }
        }
        out.iter_mut().zip(sum).for_each(|(k, s)| *k = (if haze.inset { 1.0 - *s } else { *s } * 255.0 + 0.5) as u8);
    }
}

impl Haze {
    /// The middle of a kept column or row, from the edge of the box.
    fn middle(&self, i: usize) -> f32 {
        (i as i32 - self.reach) as f32 + 0.5
    }

    /// How much of the blur around `v` lies between `a` and `b`.
    fn between(&self, v: f32, a: f32, b: f32) -> f32 {
        let k = 1.0 / (self.sigma * std::f32::consts::SQRT_2);
        (erf((v - a) * k) - erf((v - b) * k)) / 2.0
    }
}

/// The error function, exact enough for 8 bits.
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.47047 * x.abs());
    let v = 1.0 - (0.3480242 * t - 0.0958798 * t * t + 0.7478556 * t * t * t) * (-x * x).exp();
    if x < 0.0 { -v } else { v }
}
