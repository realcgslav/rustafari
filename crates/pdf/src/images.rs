//! Pictures of a page in the pixels of the screen.
//!
//! A scanned page has ten times more pixels than its place on the screen, so how it is made smaller decides whether it can be
//! read. Every pixel here is the mean of all those it covers. That is counted right away for the part that is seen, without
//! a large copy in between.

use hayro_interpret::{ImageData, LumaData, kurbo::{Affine, Point, Rect as Area}};
use rf_css::Color;
use rf_render::Pixels;
use std::sync::Arc;

/// A colour with alpha made `a` of 255 fainter.
pub fn faint(c: u32, a: u32) -> u32 {
    let one = |shift: u32| ((c >> shift & 255) * a + 127) / 255 << shift;
    one(24) | one(16) | one(8) | one(0)
}

/// Rows of samples, `N` numbers in each.
struct Samples<'a, const N: usize> {
    data: &'a [u8],
    w: usize,
    h: usize,
    /// Whether the file wants it smooth however large it gets.
    smooth: bool,
}

/// Which samples make a pixel along one side, and how much each of them counts. The weights of a pixel add up to one.
struct Side {
    first: Vec<(u32, u32)>,
    weights: Vec<f32>,
}

impl Side {
    /// `n` samples over pixels from `from` to `to`, perhaps in reverse, for the pixels `at..at + count`.
    fn new(n: usize, (from, to): (f64, f64), reverse: bool, hard: bool, at: i32, count: i32) -> Side {
        let step = n as f64 / (to - from);
        let mut side = Side { first: vec![], weights: vec![] };
        for i in at..at + count {
            let (mut a, mut b) = ((i as f64 - from) * step, (i as f64 + 1.0 - from) * step);
            if reverse {
                (a, b) = (n as f64 - b, n as f64 - a);
            }
            // Between samples a larger picture is smooth, as if each pixel covered one whole sample.
            if step < 1.0 && !hard {
                let middle = (a + b) / 2.0;
                (a, b) = (middle - 0.5, middle + 0.5);
            }
            let (lo, hi) = (a.floor().clamp(0.0, n as f64 - 1.0) as usize, b.ceil().clamp(1.0, n as f64) as usize);
            let hi = hi.max(lo + 1);
            side.first.push((lo as u32, side.weights.len() as u32));
            let from = side.weights.len();
            // What sticks out beyond the edge counts as the sample at the edge.
            side.weights.extend((lo..hi).map(|s| {
                let (l, r) = (if s == 0 { a.min(0.0) } else { s as f64 }, if s + 1 == n { b.max(n as f64) } else { s as f64 + 1.0 });
                (r.min(b) - l.max(a)).max(0.0) as f32
            }));
            let own = &mut side.weights[from..];
            let sum: f32 = own.iter().sum();
            own.iter_mut().for_each(|w| *w /= sum.max(1e-9));
        }
        side.first.push((0, side.weights.len() as u32));
        side
    }

    fn of(&self, i: usize) -> (usize, &[f32]) {
        (self.first[i].0 as usize, &self.weights[self.first[i].1 as usize..self.first[i + 1].1 as usize])
    }
}

/// How a picture lies on the page.
struct Lie {
    place: Area,
    seen: [i32; 4],
    /// Whether its rows run down the page, and which sides are reversed.
    turned: bool,
    back: (bool, bool),
}

impl<const N: usize> Samples<'_, N> {
    /// The pixels `seen` of a picture that fills `place`, `N` numbers in each.
    fn fit(&self, lie: &Lie) -> Vec<[f32; N]> {
        let (p, [x, y, w, h]) = (&lie.place, lie.seen);
        // Samples as large as that are squares on purpose, such as those of a bar code. PDFium draws the line at the same place.
        let hard = !self.smooth && p.area() >= 8.0 * (self.w * self.h) as f64;
        let (across, down) = if lie.turned {
            (Side::new(self.h, (p.x0, p.x1), lie.back.1, hard, x, w), Side::new(self.w, (p.y0, p.y1), lie.back.0, hard, y, h))
        } else {
            (Side::new(self.w, (p.x0, p.x1), lie.back.0, hard, x, w), Side::new(self.h, (p.y0, p.y1), lie.back.1, hard, y, h))
        };
        let (w, h) = (w as usize, h as usize);
        let mut out = vec![[0.0; N]; w * h];
        let (cols, rows) = if lie.turned { (&down, &across) } else { (&across, &down) };
        let (n, m) = if lie.turned { (h, w) } else { (w, h) };
        // A row of samples made narrower serves every row of pixels that touches it.
        let mut line = vec![[0.0f32; N]; n];
        let mut last = usize::MAX;
        for j in 0..m {
            let (first, weights) = rows.of(j);
            for (s, k) in (first..).zip(weights) {
                if s != last {
                    let row = &self.data[s * self.w * N..][..self.w * N];
                    for (i, px) in line.iter_mut().enumerate() {
                        let (from, weights) = cols.of(i);
                        *px = [0.0; N];
                        for (c, k) in row[from * N..].as_chunks::<N>().0.iter().zip(weights) {
                            (0..N).for_each(|q| px[q] += c[q] as f32 * k);
                        }
                    }
                    last = s;
                }
                for (i, px) in line.iter().enumerate() {
                    let o = &mut out[if lie.turned { i * w + j } else { j * w + i }];
                    (0..N).for_each(|q| o[q] += px[q] * k);
                }
            }
        }
        out
    }

    /// The colour at a point of the picture, whose sides are 1 long, as a mean of an area `size` large in the same measure.
    fn at(&self, p: Point, size: (f64, f64)) -> [f32; N] {
        let span = |v: f64, size: f64, n: usize| {
            let (v, r) = (v * n as f64, (size * n as f64).clamp(1.0, 16.0) / 2.0);
            let lo = ((v - r).round().max(0.0) as usize).min(n - 1);
            (lo, ((v + r).round().max(0.0) as usize).clamp(lo + 1, n))
        };
        let ((x0, x1), (y0, y1)) = (span(p.x, size.0, self.w), span(p.y, size.1, self.h));
        let mut sum = [0u32; N];
        for y in y0..y1 {
            for c in self.data[(y * self.w + x0) * N..][..(x1 - x0) * N].as_chunks::<N>().0 {
                (0..N).for_each(|q| sum[q] += c[q] as u32);
            }
        }
        let n = ((x1 - x0) * (y1 - y0)) as f32;
        sum.map(|v| v as f32 / n)
    }

    /// The pixels `seen`, wherever the transform `m` of a picture with sides of 1 puts them.
    fn turn(&self, m: &Affine, [x, y, w, h]: [i32; 4]) -> Vec<[f32; N]> {
        let back = m.inverse();
        let [a, b, c, d, ..] = back.as_coeffs();
        let size = (a.abs() + c.abs(), b.abs() + d.abs());
        (0..h).flat_map(|j| (0..w).map(move |i| (i, j))).map(|(i, j)| self.at(back * Point::new((x + i) as f64 + 0.5, (y + j) as f64 + 0.5), size)).collect()
    }

    fn pixels(&self, unit: &Affine, place: Area, seen: [i32; 4]) -> Option<Vec<[f32; N]>> {
        if self.w == 0 || self.h == 0 || self.data.len() < self.w * self.h * N || unit.determinant().abs() < 1e-9 || !unit.determinant().is_finite() {
            return None;
        }
        let [a, b, c, d, ..] = unit.as_coeffs();
        let (plain, turned) = (b == 0.0 && c == 0.0, a == 0.0 && d == 0.0);
        if !(plain || turned) {
            return Some(self.turn(unit, seen));
        }
        let back = if turned { (b < 0.0, c < 0.0) } else { (a < 0.0, d < 0.0) };
        Some(self.fit(&Lie { place, seen, turned, back }))
    }
}

/// Which part of each pixel of a turned picture lies inside it. Edges along the pixels are whole already.
fn edge(m: &Affine, [x, y, w, h]: [i32; 4]) -> Option<Vec<f32>> {
    let [a, b, c, d, ..] = m.as_coeffs();
    if b == 0.0 && c == 0.0 || a == 0.0 && d == 0.0 {
        return None;
    }
    let back = m.inverse();
    let [a, b, c, d, ..] = back.as_coeffs();
    let (u, v) = (1.0 / a.hypot(c), 1.0 / b.hypot(d));
    let inside = |v: f64, k: f64| (v.min(1.0 - v) * k + 0.5).clamp(0.0, 1.0);
    let at = |i, j| back * Point::new((x + i) as f64 + 0.5, (y + j) as f64 + 0.5);
    Some((0..h).flat_map(|j| (0..w).map(move |i| (i, j))).map(|(i, j)| at(i, j)).map(|p| (inside(p.x, u) * inside(p.y, v)) as f32).collect())
}

fn unit(m: &Affine, w: u32, h: u32, (sx, sy): (f32, f32)) -> Affine {
    *m * Affine::scale_non_uniform(w as f64 * sx as f64, h as f64 * sy as f64)
}

fn luma(d: &LumaData) -> Samples<'_, 1> {
    Samples { data: &d.data, w: d.width as usize, h: d.height as usize, smooth: d.interpolate }
}

fn done(data: Vec<u32>, seen: [i32; 4]) -> Option<Arc<Pixels>> {
    Some(Arc::new(Pixels { w: seen[2] as u32, h: seen[3] as u32, data }))
}

/// A picture with its transparency. `m` leads from its pixels to the page, `place` is what it fills there, and `seen` the part to make.
pub fn picture(data: ImageData, alpha: Option<LumaData>, m: &Affine, place: Area, seen: [i32; 4]) -> Option<Arc<Pixels>> {
    let unit = unit(m, data.width(), data.height(), data.scale_factors());
    let clear = match &alpha {
        Some(a) => Some(luma(a).pixels(&unit, place, seen)?),
        None => None,
    };
    let edge = edge(&unit, seen);
    let of = |i: usize| clear.as_ref().map_or(1.0, |c| c[i][0] / 255.0) * edge.as_ref().map_or(1.0, |e| e[i]);
    let join = |i: usize, [r, g, b]: [f32; 3]| {
        let a = of(i);
        let one = |v: f32| (v * a + 0.5) as u32;
        one(255.0) << 24 | one(r).min(255) << 16 | one(g).min(255) << 8 | one(b).min(255)
    };
    let px = match &data {
        ImageData::Rgb(d) => Samples::<3> { data: &d.data, w: d.width as usize, h: d.height as usize, smooth: d.interpolate }.pixels(&unit, place, seen)?.into_iter().enumerate().map(|(i, c)| join(i, c)).collect(),
        ImageData::Luma(d) => luma(d).pixels(&unit, place, seen)?.into_iter().enumerate().map(|(i, [v])| join(i, [v; 3])).collect(),
    };
    done(px, seen)
}

/// One colour through the holes of a stencil.
pub fn stencil(data: &LumaData, color: Color, m: &Affine, place: Area, seen: [i32; 4]) -> Option<Arc<Pixels>> {
    let unit = unit(m, data.width, data.height, data.scale_factors);
    let (edge, ink) = (edge(&unit, seen), rf_render::pack(color));
    let px = luma(data).pixels(&unit, place, seen)?;
    done(px.into_iter().enumerate().map(|(i, [v])| faint(ink, (v * edge.as_ref().map_or(1.0, |e| e[i]) + 0.5) as u32)).collect(), seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(px: &[[f32; 1]]) -> Vec<u8> {
        px.iter().map(|p| (p[0] + 0.5) as u8).collect()
    }

    #[test]
    fn smaller_pictures_are_means_and_larger_ones_smooth() {
        let s = Samples::<1> { data: &[0, 100, 200, 100, 20, 40, 60, 80], w: 4, h: 2, smooth: false };
        let lie = |w: f64, h: f64, back, turned| Lie { place: Area::new(0.0, 0.0, w, h), seen: [0, 0, w as i32, h as i32], turned, back };
        assert_eq!(gray(&s.fit(&lie(2.0, 1.0, (false, false), false))), [40, 110]);
        assert_eq!(gray(&s.fit(&lie(4.0, 2.0, (false, false), false))), [0, 100, 200, 100, 20, 40, 60, 80]);
        assert_eq!(gray(&s.fit(&lie(4.0, 2.0, (true, true), false))), [80, 60, 40, 20, 100, 200, 100, 0]);
        assert_eq!(gray(&s.fit(&lie(2.0, 4.0, (false, false), true))), [0, 20, 100, 40, 200, 60, 100, 80]);
        let big = gray(&s.fit(&lie(8.0, 2.0, (false, false), false)));
        assert_eq!(big[..8], [0, 25, 75, 125, 175, 175, 125, 100]);
        assert_eq!(gray(&s.fit(&lie(16.0, 8.0, (false, false), false)))[..16], [0, 0, 0, 0, 100, 100, 100, 100, 200, 200, 200, 200, 100, 100, 100, 100]);
        // A part is the same as in the whole.
        let part = Lie { seen: [3, 1, 4, 1], ..lie(8.0, 2.0, (false, false), false) };
        assert_eq!(gray(&s.fit(&part)), gray(&s.fit(&lie(8.0, 2.0, (false, false), false)))[11..15]);
    }
}
