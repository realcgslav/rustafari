//! From the planes of a decoded picture (brightness and two of colour) to pixels in the wanted size, in one step.
//!
//! Colour has half the resolution in most films. The fast paths of `swscale` repeat it, which leaves steps on the edges of
//! red text, and its smooth path takes a whole core for 1080p60. This one is smooth and several times cheaper, because it
//! does nothing else: first rows are mixed, then columns, then colours.

use super::wire::Planar;
use std::ops::Range;

/// Weights add up to this.
const ONE: i32 = 1 << 14;
/// Between the steps a sample has 14 bits, whatever the film has.
const BITS: u32 = 14;

pub struct Plane<'a> {
    pub data: &'a [u8],
    /// Bytes from one row to the next.
    pub stride: usize,
    pub size: (usize, usize),
}

/// Which samples of a row or column make each output sample, and how much of each.
#[derive(Default)]
struct Axis {
    key: (usize, usize, usize, usize, (bool, bool)),
    from: Vec<u32>,
    taps: usize,
    weights: Vec<i16>,
    /// The same for `lanes` output samples at a time: where to read, which of the eight samples there go where, and the weights.
    lanes: usize,
    groups: Vec<(u32, [u8; 16])>,
    wide: Vec<[i16; 8]>,
}

/// Samples after a row that may be read, but don't matter.
const SPARE: usize = 64;

impl Axis {
    /// `full` is the length of the picture and `have` of its plane, `to` and `want` those of the result. `left` means that a colour
    /// sample lies on the first of the pixels it covers instead of in the middle, in the picture and in the result.
    fn set(&mut self, (full, have): (usize, usize), (to, want): (usize, usize), left: (bool, bool)) {
        let key = (full, have, to, want, left);
        if self.key == key {
            return;
        }
        let shared = |all: usize, samples: usize| (all as f64 / samples as f64).round().max(1.0);
        let (share, every) = (shared(full, have), shared(to, want));
        let step = full as f64 / to as f64 / share * every;
        // A tent as wide as the output pixel, so nothing is skipped when the picture gets smaller.
        let reach = step.max(1.0);
        let taps = (reach.ceil() as usize * 2).min(have);
        (self.key, self.taps) = (key, taps);
        self.from.clear();
        self.weights.clear();
        for i in 0..want {
            let pixel = (i as f64 * every + if left.1 { 0.5 } else { every / 2.0 }) * full as f64 / to as f64;
            let middle = if left.0 && share > 1.0 { (pixel - 0.5) / share } else { pixel / share - 0.5 };
            let first = (middle - reach).floor() as i64 + 1;
            let start = first.clamp(0, (have - taps) as i64);
            let mut w = vec![0.0; taps];
            // What sticks out past an edge goes to the sample on the edge.
            for k in first..first + reach.ceil() as i64 * 2 {
                let weight = (1.0 - (k as f64 - middle).abs() / reach).max(0.0);
                w[(k - start).clamp(0, taps as i64 - 1) as usize] += weight;
            }
            let sum: f64 = w.iter().sum();
            let mut whole: Vec<i32> = w.iter().map(|v| (v / sum * ONE as f64).round() as i32).collect();
            let most = (0..taps).max_by_key(|&k| whole[k]).unwrap_or(0);
            whole[most] += ONE - whole.iter().sum::<i32>();
            self.from.push(start as u32);
            self.weights.extend(whole.iter().map(|w| *w as i16));
        }
        self.groups.clear();
        self.wide.clear();
        let near = |n: usize| self.from.chunks(n).all(|c| c[c.len() - 1] - c[0] < 8);
        let Some(lanes) = [8, 4].into_iter().find(|n| near(*n)).filter(|_| taps + 8 < SPARE) else { return };
        self.lanes = lanes;
        for (from, w) in self.from.chunks(lanes).zip(self.weights.chunks(lanes * taps)) {
            let mut order = [0x80; 16];
            for (i, f) in from.iter().enumerate() {
                let at = (f - from[0]) as u8 * 2;
                (order[2 * i], order[2 * i + 1]) = (at, at + 1);
            }
            self.groups.push((from[0], order));
            self.wide.extend((0..taps).map(|t| std::array::from_fn(|i| w.get(i * taps + t).copied().unwrap_or(0))));
        }
    }

    fn at(&self, i: usize) -> (usize, &[i16]) {
        (self.from[i] as usize, &self.weights[i * self.taps..][..self.taps])
    }
}

/// Working memory, kept from picture to picture.
#[derive(Default)]
pub struct Painter {
    /// Brightness and colour, down and across.
    axes: [[Axis; 2]; 2],
    bands: [Band; 4],
}

/// Large pictures are painted in bands, each by its own thread. This is what one of them needs.
#[derive(Default)]
struct Band {
    mixed: Vec<i16>,
    /// A finished row of each plane.
    rows: [Vec<i16>; 3],
}

/// Pixels that are worth a thread of their own.
const WORTH: usize = 900_000;

/// How the planes make red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colours {
    /// FFmpeg's (and ITU-T H.273's) number of the matrix.
    pub matrix: i64,
    /// Whether samples use the whole range instead of 16 to 235.
    pub full: bool,
}

/// A product with 15 bits less, rounded. Processors have one instruction for a whole row of these.
#[inline(always)]
fn times(a: i16, b: i16) -> i16 {
    ((a as i32 * b as i32 + 0x4000) >> 15) as i16
}

#[inline(always)]
fn sample<const WIDE: bool>(row: &[u8], i: usize) -> i16 {
    if WIDE { u16::from_le_bytes([row[2 * i], row[2 * i + 1]]) as i16 } else { row[i] as i16 }
}

/// Mixes rows of a plane into one with 14-bit samples.
#[inline(always)]
fn down<const WIDE: bool>(p: &Plane, axis: &Axis, y: usize, up: u32, out: &mut [i16]) {
    let n = p.size.0;
    let (from, weights) = axis.at(y);
    let row = |k: usize| &p.data[(from + k) * p.stride..][..n << WIDE as usize];
    let out = &mut out[..n];
    if let Some(k) = weights.iter().position(|w| *w as i32 == ONE) {
        let r = row(k);
        for i in 0..n {
            out[i] = sample::<WIDE>(r, i) << up;
        }
        return;
    }
    out.fill(0);
    for (k, &w) in weights.iter().enumerate().filter(|w| *w.1 != 0) {
        let r = row(k);
        for i in 0..n {
            out[i] = out[i].wrapping_add(times(sample::<WIDE>(r, i) << (up + 1), w));
        }
    }
}

/// Mixes columns of a row.
#[inline(always)]
fn across<const FAST: bool>(axis: &Axis, row: &[i16], out: &mut [i16]) {
    let (full, have, _, want, left) = axis.key;
    if have == want && left.0 == left.1 {
        return out.copy_from_slice(&row[..want]);
    }
    if full == want && left.0 && have * 2 == full && have > 1 {
        // The most common case: every other pixel has a colour of its own, and those between take half of each neighbour.
        let row = &row[..have];
        for ((pair, a), b) in out.as_chunks_mut::<2>().0.iter_mut().zip(row).zip(&row[1..]) {
            // Fourteen bits leave room for the sum.
            *pair = [*a, (*a + *b + 1) >> 1];
        }
        out[want - 2..].fill(row[have - 1]);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if FAST && !axis.groups.is_empty() {
        // SAFETY: only the code for processors with AVX2 asks for the fast way.
        return unsafe { columns_avx2(axis, row, out) };
    }
    // A known number of weights lets the compiler do them all at once.
    match axis.taps {
        2 => columns::<2>(axis, row, out),
        4 => columns::<4>(axis, row, out),
        6 => columns::<6>(axis, row, out),
        8 => columns::<8>(axis, row, out),
        n => {
            for ((o, from), w) in out.iter_mut().zip(&axis.from).zip(axis.weights.chunks_exact(n)) {
                *o = one(&row[*from as usize..][..n], w);
            }
        }
    }
}

/// Moves colour from the left pixel to between the two, a quarter of a sample. With a cubic filter, because a linear one blurs it.
fn quarter(row: &[u8], out: &mut [u8]) {
    let mix = |a: u8, b: u8, c: u8, d: u8| ((111 * b as u16 + 29 * c as u16 + 64).saturating_sub(9 * a as u16 + 3 * d as u16) >> 7).min(255) as u8;
    let n = row.len();
    let near = |i: usize| row[i.min(n - 1)];
    for i in (0..n.min(1)).chain(n.saturating_sub(2).max(1)..n) {
        out[i] = mix(near(i.saturating_sub(1)), row[i], near(i + 1), near(i + 2));
    }
    for (o, [a, b, c, d]) in out.iter_mut().skip(1).zip(row.array_windows()) {
        *o = mix(*a, *b, *c, *d);
    }
}

/// Eight output samples at a time. For each weight one load gets the neighbourhood and one shuffle puts it in order.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn columns_avx2(axis: &Axis, row: &[i16], out: &mut [i16]) {
    use std::arch::x86_64::*;
    // SAFETY: both are 16 bytes of plain numbers.
    let load = |s: &[i16; 8]| unsafe { _mm_loadu_si128(s.as_ptr().cast()) };
    let bytes = |s: &[u8; 16]| unsafe { _mm_loadu_si128(s.as_ptr().cast()) };
    let mut last = [0i16; 8];
    for ((o, group), w) in out.chunks_mut(axis.lanes).zip(&axis.groups).zip(axis.wide.chunks_exact(axis.taps)) {
        let order = bytes(&group.1);
        let near = &row[group.0 as usize..][..axis.taps + 7];
        let mut sum = _mm_setzero_si128();
        for (s, w) in near.array_windows::<8>().zip(w) {
            let s = _mm_shuffle_epi8(load(s), order);
            sum = _mm_add_epi16(sum, _mm_mulhrs_epi16(_mm_add_epi16(s, s), load(w)));
        }
        // SAFETY: the array has room for the 16 bytes.
        unsafe { _mm_storeu_si128(last.as_mut_ptr().cast(), sum) };
        match o.first_chunk_mut::<8>() {
            Some(o) => *o = last,
            None => o.copy_from_slice(&last[..o.len()]),
        }
    }
}

#[inline(always)]
fn one(samples: &[i16], weights: &[i16]) -> i16 {
    let s: i32 = samples.iter().zip(weights).map(|(s, w)| *s as i32 * *w as i32).sum();
    ((s + ONE / 2) >> 14) as i16
}

#[inline(always)]
fn columns<const N: usize>(axis: &Axis, row: &[i16], out: &mut [i16]) {
    for ((o, from), w) in out.iter_mut().zip(&axis.from).zip(axis.weights.as_chunks::<N>().0) {
        let from = *from as usize;
        if let Some(s) = row.get(from..from + N).and_then(|s| s.first_chunk::<N>()) {
            *o = one(s, w);
        }
    }
}

/// Weights of the planes with 13 bits after the point.
struct Matrix {
    black: i16,
    y: i16,
    rv: i16,
    gu: i16,
    gv: i16,
    bu: i16,
}

impl Matrix {
    fn new(c: Colours) -> Matrix {
        let (kr, kb) = match c.matrix {
            1 => (0.2126, 0.0722),
            4 => (0.30, 0.11),
            7 => (0.212, 0.087),
            9 | 10 => (0.2627, 0.0593),
            _ => (0.299, 0.114),
        };
        let kg = 1.0 - kr - kb;
        let (y, c, black) = if c.full { (1.0, 1.0, 0) } else { (255.0 / 219.0, 255.0 / 224.0, 16 << (BITS - 8)) };
        let whole = |v: f64| (v * 8192.0).round() as i16;
        Matrix { black, y: whole(y), rv: whole(2.0 * (1.0 - kr) * c), gu: whole(-2.0 * (1.0 - kb) * kb / kg * c), gv: whole(-2.0 * (1.0 - kr) * kr / kg * c), bu: whole(2.0 * (1.0 - kb) * c) }
    }
}

#[inline(always)]
fn colour(m: &Matrix, [y, u, v]: [&[i16]; 3], out: &mut [u8]) {
    const GREY: i16 = 128 << (BITS - 8);
    let n = out.len() / 4;
    let (y, u, v) = (&y[..n], &u[..n], &v[..n]);
    // Products have 12 bits, 4 more than the result.
    let end = |v: i16| (v >> 4).clamp(0, 255) as u32;
    for (i, p) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let l = times(y[i] - m.black, m.y).wrapping_add(8);
        let (u, v) = (u[i] - GREY, v[i] - GREY);
        let r = l.wrapping_add(times(v, m.rv));
        let g = l.wrapping_add(times(u, m.gu)).wrapping_add(times(v, m.gv));
        let b = l.wrapping_add(times(u, m.bu));
        *p = (0xFF00_0000 | end(r) << 16 | end(g) << 8 | end(b)).to_le_bytes();
    }
}

impl Painter {
    /// Writes `to` pixels, blue first, with no space between rows. `bits` is what a sample of the planes has. `left` says that colour
    /// lies on the left one of each two pixels, as in all common films, and not between them.
    pub fn paint(&mut self, planes: &[Plane; 3], bits: u32, colours: Colours, left: bool, to: (usize, usize), out: &mut [u8]) {
        let full = planes[0].size;
        for (axes, p) in self.axes.iter_mut().zip(planes) {
            axes[0].set((full.1, p.size.1), (to.1, to.1), (false, false));
            axes[1].set((full.0, p.size.0), (to.0, to.0), (left, false));
        }
        let (m, axes) = (Matrix::new(colours), &self.axes);
        let bands = (to.0 * to.1 / WORTH + 1).min(self.bands.len()).min(to.1);
        let tall = to.1.div_ceil(bands);
        std::thread::scope(|scope| {
            let mut parts = self.bands.iter_mut().zip(out.chunks_mut(tall * to.0 * 4)).enumerate().take(bands).map(|(i, (band, out))| {
                let rows = i * tall..((i + 1) * tall).min(to.1);
                let m = &m;
                move || band.paint(axes, planes, bits, m, to.0, rows, out)
            });
            let own = parts.next();
            for p in parts {
                scope.spawn(p);
            }
            own.into_iter().for_each(|p| p());
        });
    }

    /// Writes the picture as planes of 8 bits again, one after another. Colour with half of the samples lies between two pixels, because
    /// that is where graphics cards look for it. An odd picture repeats its last column or row then.
    pub fn planes(&mut self, planes: &[Plane; 3], bits: u32, p: &Planar, out: &mut [u8]) {
        let (full, to) = (planes[0].size, (p.size.0 as usize, p.size.1 as usize));
        let [even, colour] = p.sides();
        let (light, rest) = out.split_at_mut(even.0 * even.1);
        let (u, v) = rest.split_at_mut(colour.0 * colour.1);
        for (axes, (p, want)) in self.axes.iter_mut().zip(planes.iter().zip([to, colour])) {
            axes[0].set((full.1, p.size.1), (to.1, want.1), (false, false));
            axes[1].set((full.0, p.size.0), (to.0, want.0), (true, false));
        }
        for (i, (out, wide)) in [(light, even.0), (u, colour.0), (v, colour.0)].into_iter().enumerate() {
            let axes = &self.axes[i.min(1)];
            self.bands[0].plane(axes, &planes[i], bits, wide, out);
        }
        if to.0 < even.0 {
            out.chunks_exact_mut(even.0).take(to.1).for_each(|row| row[to.0] = row[to.0 - 1]);
        }
        if to.1 < even.1 {
            out.copy_within((to.1 - 1) * even.0..to.1 * even.0, to.1 * even.0);
        }
    }
}

impl Band {
    /// Makes one plane, its rows `wide` bytes apart.
    fn plane(&mut self, axes: &[Axis; 2], p: &Plane, bits: u32, wide: usize, out: &mut [u8]) {
        let [tall, across] = axes;
        let (full, _, to, want, left) = across.key;
        let rows = out.chunks_exact_mut(wide).take(tall.key.3);
        if bits == 8 && full == to && p.size == (want, tall.key.3) {
            let half = full > want && left.0;
            let row = |(out, row): (&mut [u8], &[u8])| if half { quarter(&row[..want], &mut out[..want]) } else { out[..want].copy_from_slice(&row[..want]) };
            return rows.zip(p.data.chunks(p.stride)).for_each(row);
        }
        self.mixed.resize(p.size.0 + SPARE, 0);
        self.rows[0].resize(want, 0);
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has just said that it knows these instructions.
            return rows.enumerate().for_each(|(y, out)| unsafe { self.line_avx2(axes, p, bits, y, &mut out[..want]) });
        }
        rows.enumerate().for_each(|(y, out)| self.line::<false>(axes, p, bits, y, &mut out[..want]));
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn line_avx2(&mut self, axes: &[Axis; 2], p: &Plane, bits: u32, y: usize, out: &mut [u8]) {
        self.line::<true>(axes, p, bits, y, out);
    }

    /// One row of one plane.
    #[inline(always)]
    fn line<const FAST: bool>(&mut self, [tall, wide]: &[Axis; 2], p: &Plane, bits: u32, y: usize, out: &mut [u8]) {
        if bits > 8 {
            down::<true>(p, tall, y, BITS - bits, &mut self.mixed);
        } else {
            down::<false>(p, tall, y, BITS - 8, &mut self.mixed);
        }
        across::<FAST>(wide, &self.mixed, &mut self.rows[0]);
        const HALF: i16 = 1 << (BITS - 9);
        out.iter_mut().zip(&self.rows[0]).for_each(|(o, v)| *o = ((v + HALF) >> (BITS - 8)).clamp(0, 255) as u8);
    }

    fn paint(&mut self, axes: &[[Axis; 2]; 2], planes: &[Plane; 3], bits: u32, m: &Matrix, wide: usize, rows: Range<usize>, out: &mut [u8]) {
        self.mixed.resize(planes[0].size.0 + SPARE, 0);
        self.rows.iter_mut().for_each(|r| r.resize(wide, 0));
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has just said that it knows these instructions.
            return unsafe { self.go_avx2(axes, planes, bits, m, wide, rows, out) };
        }
        self.go::<false>(axes, planes, bits, m, wide, rows, out);
    }

    /// The same code, for processors that take sixteen numbers at a time.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(clippy::too_many_arguments)]
    fn go_avx2(&mut self, axes: &[[Axis; 2]; 2], planes: &[Plane; 3], bits: u32, m: &Matrix, wide: usize, rows: Range<usize>, out: &mut [u8]) {
        self.go::<true>(axes, planes, bits, m, wide, rows, out);
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn go<const FAST: bool>(&mut self, axes: &[[Axis; 2]; 2], planes: &[Plane; 3], bits: u32, m: &Matrix, wide: usize, rows: Range<usize>, out: &mut [u8]) {
        for (y, line) in rows.zip(out.chunks_exact_mut(wide * 4)) {
            for (i, p) in planes.iter().enumerate() {
                let [tall, wide] = &axes[i.min(1)];
                if bits > 8 {
                    down::<true>(p, tall, y, BITS - bits, &mut self.mixed);
                } else {
                    down::<false>(p, tall, y, BITS - 8, &mut self.mixed);
                }
                across::<FAST>(wide, &self.mixed, &mut self.rows[i]);
            }
            let [y, u, v] = &self.rows;
            colour(m, [y, u, v], line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TV: Colours = Colours { matrix: 1, full: false };

    type Sample<'a> = &'a dyn Fn(usize, usize) -> u8;

    fn paint(w: usize, h: usize, yuv: [Sample; 3], to: (usize, usize), c: Colours) -> Vec<[u8; 4]> {
        let half = (w.div_ceil(2), h.div_ceil(2));
        let [y, u, v] = yuv;
        let plane = |f: Sample, (w, h): (usize, usize)| (0..w * h).map(|i| f(i % w, i / w)).collect::<Vec<u8>>();
        let data = [plane(y, (w, h)), plane(u, half), plane(v, half)];
        let planes = [0, 1, 2].map(|i| Plane { data: &data[i], stride: if i == 0 { w } else { half.0 }, size: if i == 0 { (w, h) } else { half } });
        let mut out = vec![0; to.0 * to.1 * 4];
        Painter::default().paint(&planes, 8, c, true, to, &mut out);
        out.chunks_exact(4).map(|p| p.try_into().unwrap()).collect()
    }

    #[test]
    fn known_colours_come_out_exact_in_every_size() {
        // Values of ITU-R BT.709 for black, white, red and blue: blue first, then green and red.
        for (yuv, want) in [([16, 128, 128], [0, 0, 0]), ([235, 128, 128], [255; 3]), ([63, 102, 240], [0, 0, 255]), ([32, 240, 118], [255, 0, 0])] {
            for to in [(16, 10), (7, 5), (3, 3), (40, 31), (1, 1)] {
                for p in paint(16, 10, [&|_, _| yuv[0], &|_, _| yuv[1], &|_, _| yuv[2]], to, TV) {
                    assert!((0..3).all(|i| p[i].abs_diff(want[i]) <= 2) && p[3] == 255, "{yuv:?} {to:?} {p:?}");
                }
            }
        }
    }

    /// Planes made smaller first and coloured later look like the picture made at once.
    #[test]
    fn planes_give_the_same_picture() {
        let yuv: [Sample; 3] = [&|x, y| (40 + x * 2 + y) as u8, &|x, y| (90 + x * 3 + y) as u8, &|x, y| (160 - x - y * 2) as u8];
        let (w, h) = (64, 48);
        let half = (w / 2, h / 2);
        let made = |size: (usize, usize), f: Sample| (0..size.0 * size.1).map(|i| f(i % size.0, i / size.0)).collect::<Vec<u8>>();
        let data = [made((w, h), yuv[0]), made(half, yuv[1]), made(half, yuv[2])];
        let plane = |i: usize| Plane { data: &data[i], stride: if i == 0 { w } else { half.0 }, size: if i == 0 { (w, h) } else { half } };
        for (to, dense) in [((64, 48), false), ((40, 30), false), ((33, 25), false), ((64, 25), false), ((40, 30), true), ((33, 25), true)] {
            let p = Planar { size: (to.0 as u32, to.1 as u32), dense, colours: TV };
            let [even, half] = p.sides();
            let mut out = vec![0; p.len()];
            Painter::default().planes(&[plane(0), plane(1), plane(2)], 8, &p, &mut out);
            if to == (w, h) {
                assert_eq!(out[..w * h], data[0]);
            }
            let (light, colour) = out.split_at(even.0 * even.1);
            let (u, v) = colour.split_at(colour.len() / 2);
            let small = [Plane { data: light, stride: even.0, size: even }, Plane { data: u, stride: half.0, size: half }, Plane { data: v, stride: half.0, size: half }];
            let mut later = vec![0; even.0 * even.1 * 4];
            Painter::default().paint(&small, 8, TV, false, even, &mut later);
            let once = paint(w, h, yuv, to, TV);
            for (i, p) in once.iter().enumerate() {
                let (x, y) = (i % to.0, i / to.0);
                // At the edges there is nothing to mix with.
                if dense || (2..to.0 - 2).contains(&x) && (2..to.1 - 2).contains(&y) {
                    let q = &later[(y * even.0 + x) * 4..][..3];
                    assert!((0..3).all(|c| p[c].abs_diff(q[c]) <= if dense { 2 } else { 4 }), "{to:?} {x} {y}: {p:?} {q:?}");
                }
            }
        }
    }

    #[test]
    fn brightness_in_the_same_size_is_untouched_and_colour_is_smooth() {
        let grey = |_: usize, _: usize| 128;
        let whole = Colours { matrix: 5, full: true };
        let p = paint(9, 7, [&|x, y| (x * 20 + y * 5) as u8, &grey, &grey], (9, 7), whole);
        assert!((0..63).all(|i| p[i][0] as usize == i % 9 * 20 + i / 9 * 5));
        // Red grows along the row, without equal pairs.
        let p = paint(16, 4, [&grey, &grey, &|x, _| (128 + x * 8) as u8], (16, 4), whole);
        assert!(p[..15].windows(2).all(|w| w[1][2] > w[0][2] || w[1][2] == 255), "{p:?}");
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn the_fast_way_gives_the_same() {
        let noise: Vec<u8> = (0..200 * 100u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let plane = |w, h| Plane { data: &noise, stride: w, size: (w, h) };
        for to in [(200, 100), (150, 75), (101, 51), (77, 30), (31, 9), (333, 170), (1, 1)] {
            let mut p = Painter::default();
            let planes = [plane(200, 100), plane(100, 50), plane(100, 50)];
            let mut fast = vec![0; to.0 * to.1 * 4];
            p.paint(&planes, 8, TV, true, to, &mut fast);
            let mut plain = fast.clone();
            p.bands[0].go::<false>(&p.axes, &planes, 8, &Matrix::new(TV), to.0, 0..to.1, &mut plain);
            assert!(fast.iter().zip(&plain).all(|(a, b)| a.abs_diff(*b) <= 1), "{to:?}");
        }
    }

    /// `cargo test --profile pomiar -p rf-media paint -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn cost() {
        let data = vec![90; 1920 * 1080];
        let plane = |w, h| Plane { data: &data, stride: w, size: (w, h) };
        let planes = [plane(1920, 1080), plane(960, 540), plane(960, 540)];
        let mut p = Painter::default();
        for to in [(1920, 1080), (1280, 720), (853, 480), (2560, 1440)] {
            let mut out = vec![0; to.0 * to.1 * 4];
            p.paint(&planes, 8, TV, true, to, &mut out);
            let run = |_| {
                let start = std::time::Instant::now();
                p.paint(&planes, 8, TV, true, to, &mut out);
                start.elapsed()
            };
            // The best run is the one that nothing else disturbed.
            println!("{to:?}: {:?}", (0..40).map(run).min());
        }
    }

    #[test]
    fn a_smaller_picture_is_an_average() {
        let grey = |_: usize, _: usize| 128;
        let p = paint(64, 64, [&|x, _| if x % 2 == 0 { 0 } else { 200 }, &grey, &grey], (16, 16), Colours { matrix: 5, full: true });
        assert!(p.iter().enumerate().all(|(i, p)| p[1].abs_diff(100) < if matches!(i % 16, 0 | 15) { 25 } else { 2 }));
    }
}
