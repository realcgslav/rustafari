//! Shadows of boxes. How dark a pixel is depends only on how far it is from the edges, so what has been worked out for one frame is
//! good for the next ones, and for every box with the same corners and blur.
//!
//! The middle of a large box is all the same, and so are its edges along their length. Only the corners, one column and one row
//! between them are kept: nine pieces. Everything is counted in whole steps of 1/255, in which the painting rounds anyway.

use crate::shape::{Rect, Shape};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

/// The most bytes kept for one shadow and for all of them.
const ONE: usize = 512 << 10;
const ALL: usize = 4 << 20;

/// A shadow without a place: its size after the cut, corners, blur, and whether it falls inside the box.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key([u32; 12]);

pub(crate) struct Haze {
    key: Key,
    /// The box that casts it, at the origin and without the repeated middle.
    shape: Shape,
    sigma: f32,
    pub inset: bool,
    /// How much of the round shape there is in the mixture with the square one, and the scale of the blur.
    mix: f32,
    k: f32,
    /// So many pixels around the shape are counted.
    reach: i32,
    /// The number of columns and rows.
    size: (i32, i32),
    /// Without round corners a pixel is a product of what its column and its row give.
    across: Vec<f32>,
    down: Vec<f32>,
    /// Made by whoever paints them first. There are none when they would take too much memory.
    rows: Vec<OnceLock<Box<[u8]>>>,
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
        let (rect, radii) = (&shape.rect, shape.radii);
        let round = radii.iter().fold(0.0, |m: f32, r| m.max(r.0).max(r.1));
        // Beyond six deviations the blur is exactly nothing or everything.
        let far = (sigma * 6.0).ceil();
        let end = far.max(round.ceil()) + 1.0;
        // Different corners would still show in the middle.
        let cut = |v: f32| if radii.iter().all(|r| *r == radii[0]) { v.min(2.0 * end + 1.0) } else { v };
        let shape = Shape { rect: Rect::new(0.0, 0.0, cut(rect.w()), cut(rect.h())), radii };
        let corners = radii.map(|r| [r.0.to_bits(), r.1.to_bits()]);
        let mut key = [shape.rect.x1.to_bits(), shape.rect.y1.to_bits(), sigma.to_bits(), inset as u32, 0, 0, 0, 0, 0, 0, 0, 0];
        key[4..].copy_from_slice(corners.as_flattened());
        let key = Key(key);
        if let Some(h) = self.0.get(&key) {
            return h.clone();
        }
        // Outside of the box nothing is painted beyond three deviations.
        // Inside there is no such end, and past a corner `distance` grows at half the pace, or slower where the corner is skewed.
        let skew = radii.iter().filter(|r| r.0 > 0.0 && r.1 > 0.0).fold(1.0, |m: f32, r| m.max(r.0 / r.1).max(r.1 / r.0));
        let reach = if inset { far * 2.0 * skew } else { (sigma * 3.0).ceil() }.min(1e6) as i32 + 1;
        let k = 1.0 / (sigma * std::f32::consts::SQRT_2);
        let mix = (round / (2.0 * sigma)).clamp(0.0, 1.0);
        let size = (shape.rect.x1 as i32 + 2 * reach, shape.rect.y1 as i32 + 2 * reach);
        let bytes = size.0 as usize * size.1 as usize;
        let kept = bytes <= ONE && bytes + self.bytes() <= ALL;
        let rows = if kept { (0..size.1).map(|_| OnceLock::new()).collect() } else { vec![] };
        let mut haze = Haze { key: key.clone(), shape, sigma, inset, mix, k, reach, size, across: vec![], down: vec![], rows };
        // A page may ask for a blur of any size.
        if mix < 1.0 && size.0.max(size.1) < 1 << 14 {
            haze.across = (0..size.0).map(|i| haze.side(i, haze.shape.rect.x1)).collect();
            haze.down = (0..size.1).map(|j| haze.side(j, haze.shape.rect.y1)).collect();
        }
        let haze = Arc::new(haze);
        self.0.insert(key, haze.clone());
        haze
    }

    /// The most that all of them may take when every row has been made.
    pub fn bytes(&self) -> usize {
        self.0.values().map(|h| h.size.0 as usize * h.rows.len()).sum()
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
        let (size, whole) = (len - 2 * reach, (b - a) as i32);
        Side { from: a as i32, reach, len, middle: size / 2, more: whole - size }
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
    /// The columns and rows for a box on the screen.
    pub fn sides(&self, r: &Rect) -> (Side, Side) {
        (Side::new(r.x0, r.x1, self.size.0, self.reach), Side::new(r.y0, r.y1, self.size.1, self.reach))
    }

    /// What a column gives in a box of this width, or a row in one of this height.
    fn side(&self, i: i32, size: f32) -> f32 {
        let v = (i - self.reach) as f32 + 0.5;
        (erf(v * self.k) - erf((v - size) * self.k)) / 2.0
    }

    /// How much of the shadow is in a kept pixel.
    pub fn at(&self, i: usize, j: usize) -> f32 {
        let (x, y) = ((i as i32 - self.reach) as f32 + 0.5, (j as i32 - self.reach) as f32 + 0.5);
        let cov = if self.sigma < 0.3 {
            self.shape.coverage(x, y)
        } else {
            let one = |kept: &[f32], i: usize, size: f32| kept.get(i).copied().unwrap_or_else(|| self.side(i as i32, size));
            let square = if self.mix < 1.0 { one(&self.across, i, self.shape.rect.x1) * one(&self.down, j, self.shape.rect.y1) } else { 0.0 };
            let round = if self.mix > 0.0 { 0.5 - 0.5 * erf(self.shape.distance(x, y) * self.k) } else { 0.0 };
            square + (round - square) * self.mix
        };
        if self.inset { 1.0 - cov } else { cov }
    }

    fn step(&self, i: usize, j: usize) -> u8 {
        (self.at(i, j) * 255.0 + 0.5) as u8
    }

    /// The steps of kept row `j` for so many columns from `i` on. `spare` is for a shadow too large to keep.
    pub fn steps<'a>(&'a self, j: usize, i: usize, len: usize, spare: &'a mut Vec<u8>) -> &'a [u8] {
        if let Some(row) = self.rows.get(j) {
            return &row.get_or_init(|| (0..self.size.0 as usize).map(|i| self.step(i, j)).collect())[i..i + len];
        }
        spare.clear();
        spare.extend((i..i + len).map(|i| self.step(i, j)));
        spare
    }
}

/// The error function, exact enough for 8 bits.
pub(crate) fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.47047 * x.abs());
    let v = 1.0 - (0.3480242 * t - 0.0958798 * t * t + 0.7478556 * t * t * t) * (-x * x).exp();
    if x < 0.0 { -v } else { v }
}
