//! Efekty grupy pikseli: rozmycie, macierze kolorów, cień i tryby mieszania.

use crate::shape::Rect;
use rf_css::style::{Blend, Filter};

/// Piksele prostokąta ekranu, którego lewy górny róg leży w (`x`, `y`).
#[derive(Clone, PartialEq)]
pub struct Flat {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub data: Vec<u32>,
}

/// Co leży poza krawędzią rozmywanego obrazu.
#[derive(Clone, Copy, PartialEq)]
pub enum Edge {
    Clear,
    /// Odbicie, żeby rozmyte tło nie jaśniało przy brzegu.
    Mirror,
}

/// O ile pikseli filtry wychodzą poza zawartość z każdej strony.
pub fn reach(filters: &[Filter], scale: f32) -> f32 {
    let one = |f: &Filter| match f {
        Filter::Tint(..) => 0.0,
        Filter::Blur(s) => s * 3.0 * scale,
        Filter::Shadow(s) => (s.blur * 3.0 + s.x.abs().max(s.y.abs())) * scale,
    };
    filters.iter().map(one).sum::<f32>().ceil()
}

/// Dzieli wiersze między wątki. Mały obraz przerabia od razu.
fn rows(data: &mut [u32], w: usize, f: impl Fn(usize, &mut [u32]) + Sync) {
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

fn split(c: u32) -> [u32; 4] {
    [c >> 16 & 255, c >> 8 & 255, c & 255, c >> 24]
}

fn join([r, g, b, a]: [u32; 4]) -> u32 {
    a << 24 | r << 16 | g << 8 | b
}

/// Rozmywa wiersz. Małe rozmycie liczy jądro Gaussa, a duże trzy średnie ruchome, których czas nie zależy od promienia.
fn blur_row(row: &mut [u32], sigma: f32, edge: Edge) {
    let n = row.len() as i32;
    let at = |src: &[u32], i: i32| -> [u32; 4] {
        if (0..n).contains(&i) {
            return split(src[i as usize]);
        }
        match edge {
            Edge::Clear => [0; 4],
            Edge::Mirror => {
                let k = i.rem_euclid(2 * n);
                split(src[k.min(2 * n - 1 - k) as usize])
            }
        }
    };
    if sigma < 2.0 {
        let r = (sigma * 3.0).ceil() as i32;
        let weights: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let total: f32 = weights.iter().sum();
        let src = row.to_vec();
        for (i, px) in row.iter_mut().enumerate() {
            let mut sum = [0.0f32; 4];
            for (k, w) in weights.iter().enumerate() {
                let c = at(&src, i as i32 + k as i32 - r);
                (0..4).for_each(|j| sum[j] += c[j] as f32 * w);
            }
            *px = join(sum.map(|v| (v / total + 0.5) as u32));
        }
        return;
    }
    let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as i32;
    // Przy parzystej szerokości okna dwa przejścia są przesunięte w przeciwne strony, a trzecie jest szersze o jeden.
    let windows = if d % 2 == 1 { [(d / 2, d / 2); 3] } else { [(d / 2, d / 2 - 1), (d / 2 - 1, d / 2), (d / 2, d / 2)] };
    for (before, after) in windows {
        let src = row.to_vec();
        let size = (before + after + 1) as u32;
        let mut sum = [0u32; 4];
        for i in -before..=after {
            let c = at(&src, i);
            (0..4).for_each(|j| sum[j] += c[j]);
        }
        for (i, px) in row.iter_mut().enumerate() {
            *px = join(sum.map(|v| (v + size / 2) / size));
            let (new, old) = (at(&src, i as i32 + after + 1), at(&src, i as i32 - before));
            (0..4).for_each(|j| sum[j] = sum[j] + new[j] - old[j]);
        }
    }
}

impl Flat {
    pub fn empty(r: &Rect) -> Flat {
        let (x, y) = (r.x0.floor() as i32, r.y0.floor() as i32);
        let (w, h) = ((r.x1.ceil() as i32 - x).max(0) as usize, (r.y1.ceil() as i32 - y).max(0) as usize);
        Flat { x, y, w, h, data: vec![0; w * h] }
    }

    /// Przepisuje wspólny obszar z `from`.
    pub fn copy(&mut self, from: &Flat) {
        let r = self.rect().and(&from.rect());
        if r.is_empty() {
            return;
        }
        let n = r.w() as usize;
        for y in r.y0 as i32..r.y1 as i32 {
            let at = |f: &Flat| (y - f.y) as usize * f.w + (r.x0 as i32 - f.x) as usize;
            let (to, src) = (at(self), at(from));
            self.data[to..to + n].copy_from_slice(&from.data[src..src + n]);
        }
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.x as f32, self.y as f32, self.w as f32, self.h as f32)
    }

    fn turned(&self) -> Flat {
        let mut data = vec![0; self.data.len()];
        rows(&mut data, self.h, |x, row| row.iter_mut().enumerate().for_each(|(y, px)| *px = self.data[y * self.w + x]));
        Flat { x: self.y, y: self.x, w: self.h, h: self.w, data }
    }

    pub fn blur(&mut self, sigma: f32, edge: Edge) {
        // Mniejszego rozmycia nie widać.
        if sigma < 0.05 || self.data.is_empty() {
            return;
        }
        for _ in 0..2 {
            let w = self.w;
            rows(&mut self.data, w, |_, row| blur_row(row, sigma, edge));
            *self = self.turned();
        }
    }

    pub fn filter(&mut self, filters: &[Filter], scale: f32, current: rf_css::Color, edge: Edge) {
        let mut rest = filters;
        while let Some(f) = rest.first() {
            rest = &rest[1..];
            match f {
                Filter::Blur(s) => self.blur(s * scale, edge),
                Filter::Tint(t, v) => {
                    let mut m = t.matrix(*v);
                    // Kolejne zmiany kolorów to jedna macierz, więc piksele przeliczamy tylko raz.
                    while let Some(Filter::Tint(t, v)) = rest.first() {
                        rest = &rest[1..];
                        let (old, n) = (m, t.matrix(*v));
                        for (i, row) in m.iter_mut().enumerate() {
                            for (j, v) in row.iter_mut().enumerate() {
                                *v = (0..4).map(|k| n[i][k] * old[k][j]).sum::<f32>() + if j == 4 { n[i][4] } else { 0.0 };
                            }
                        }
                    }
                    rows(&mut self.data, self.w.max(1), |_, row| {
                        let mut last = (0, matrix(&m, 0));
                        for px in row {
                            // Sąsiednie piksele są zwykle takie same.
                            if *px != last.0 {
                                last = (*px, matrix(&m, *px));
                            }
                            *px = last.1;
                        }
                    })
                }
                Filter::Shadow(s) => {
                    let ink = crate::raster::pack(s.color.resolve(current));
                    let (dx, dy) = ((s.x * scale).round() as i32, (s.y * scale).round() as i32);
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
                    shadow.blur(s.blur * scale, Edge::Clear);
                    self.data.iter_mut().zip(shadow.data).for_each(|(px, below)| {
                        let top = std::mem::replace(px, below);
                        crate::raster::over(px, top);
                    });
                }
            }
        }
    }
}

fn matrix(m: &[[f32; 5]; 4], px: u32) -> u32 {
    let c = split(px).map(|v| v as f32 / 255.0);
    let plain = |v: f32| if c[3] > 0.0 { v / c[3] } else { 0.0 };
    let input = [plain(c[0]), plain(c[1]), plain(c[2]), c[3]];
    let out = m.map(|r| (r[0] * input[0] + r[1] * input[1] + r[2] * input[2] + r[3] * input[3] + r[4]).clamp(0.0, 1.0));
    let a = out[3];
    join([out[0] * a, out[1] * a, out[2] * a, a].map(|v| (v * 255.0 + 0.5) as u32))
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
        *dst = join(std::array::from_fn(|i| ((split(src)[i] * fs + split(*dst)[i] * fd + 127) / 255).min(255)));
    }
}

/// Kładzie `src` na `dst` w trybie mieszania. Oba kolory są przemnożone przez alfę.
fn mix(dst: &mut u32, src: u32, mode: Blend) {
    let (s, d) = (split(src).map(|v| v as f32 / 255.0), split(*dst).map(|v| v as f32 / 255.0));
    let (sa, da) = (s[3], d[3]);
    if sa == 0.0 {
        return;
    }
    if mode == Blend::PlusLighter {
        *dst = join(std::array::from_fn(|i| ((s[i] + d[i]).min(1.0) * 255.0 + 0.5) as u32));
        return;
    }
    let plain = |c: [f32; 4]| if c[3] > 0.0 { [c[0] / c[3], c[1] / c[3], c[2] / c[3]] } else { [0.0; 3] };
    let (cs, cb) = (plain(s), plain(d));
    let mixed = combine(mode, cb, cs);
    let a = sa + da - sa * da;
    let c = |i: usize| s[i] * (1.0 - da) + d[i] * (1.0 - sa) + sa * da * mixed[i];
    *dst = join([c(0), c(1), c(2), a].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32));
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

    #[test]
    fn rozmycie_zachowuje_sume_i_srodek() {
        for sigma in [0.8, 1.9, 2.0, 3.0, 7.5] {
            let mut f = Flat { x: 0, y: 0, w: 101, h: 101, data: vec![0; 101 * 101] };
            (40..61).for_each(|y| f.data[y * 101 + 40..y * 101 + 61].fill(0xFFFF_FFFF));
            f.blur(sigma, Edge::Clear);
            let alpha = |x: usize, y: usize| (f.data[y * 101 + x] >> 24) as i32;
            let sum: i32 = (0..101 * 101).map(|i| (f.data[i] >> 24) as i32).sum();
            assert!((sum - 21 * 21 * 255).abs() < 21 * 21 * 6, "{sigma}: {sum}");
            assert!((alpha(30, 50) - alpha(70, 50)).abs() <= 1 && (alpha(50, 30) - alpha(30, 50)).abs() <= 1, "{sigma}: niesymetryczne");
        }
    }

    #[test]
    fn odbicie_na_krawedzi_nie_zmienia_jednolitego_tla() {
        let mut f = Flat { x: 0, y: 0, w: 9, h: 5, data: vec![0xFF20_4060; 45] };
        f.blur(6.0, Edge::Mirror);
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
