//! Przekształcenia z perspektywą. Każda grupa jest płaska, więc obraz w przestrzeni opisuje odwzorowanie płaszczyzny.

use crate::{
    list::{IDENTITY, Matrix, mul},
    shape::Rect,
};
use rf_css::style::{Style, Transform};

/// Macierz 4×4 kolumnami, tak jak w `matrix3d()`.
pub type Space = [f32; 16];

/// Odwzorowanie płaszczyzny: część afiniczna i mianownik `w = p.0 * x + p.1 * y + p.2`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub m: Matrix,
    p: [f32; 3],
}

impl From<Matrix> for Plane {
    fn from(m: Matrix) -> Plane {
        Plane { m, p: [0.0, 0.0, 1.0] }
    }
}

impl Plane {
    pub const IDENTITY: Plane = Plane { m: IDENTITY, p: [0.0, 0.0, 1.0] };

    pub fn flat(&self) -> bool {
        self.p == [0.0, 0.0, 1.0]
    }

    /// Obraz płaszczyzny `z = 0`.
    pub fn of(s: &Space) -> Plane {
        Plane { m: [s[0], s[1], s[4], s[5], s[12], s[13]], p: [s[3], s[7], s[15]] }
    }

    /// `self` po `b`: najpierw działa `b`.
    pub fn after(&self, b: &Plane) -> Plane {
        if self.flat() && b.flat() {
            return mul(&self.m, &b.m).into();
        }
        let ([a, b_, c, d, e, f], p) = (self.m, self.p);
        let col = |x: f32, y: f32, w: f32| (a * x + c * y + e * w, b_ * x + d * y + f * w, p[0] * x + p[1] * y + p[2] * w);
        let (x, y, o) = (col(b.m[0], b.m[1], b.p[0]), col(b.m[2], b.m[3], b.p[1]), col(b.m[4], b.m[5], b.p[2]));
        Plane { m: [x.0, x.1, y.0, y.1, o.0, o.1], p: [x.2, y.2, o.2] }
    }

    fn det(&self) -> f32 {
        let ([a, b, c, d, e, f], [g, h, i]) = (self.m, self.p);
        a * (d * i - f * h) - c * (b * i - f * g) + e * (b * h - d * g)
    }

    pub fn invert(&self) -> Option<Plane> {
        let ([a, b, c, d, e, f], [g, h, i]) = (self.m, self.p);
        let det = self.det();
        (det.abs() > 1e-9 && det.is_finite()).then(|| {
            let k = |v: f32| v / det;
            Plane {
                m: [k(d * i - f * h), k(f * g - b * i), k(e * h - c * i), k(a * i - e * g), k(c * f - e * d), k(e * b - a * f)],
                p: [k(b * h - d * g), k(c * g - a * h), k(a * d - c * b)],
            }
        })
    }

    /// `None` dla punktu za obserwatorem.
    pub fn apply(&self, (x, y): (f32, f32)) -> Option<(f32, f32)> {
        let m = &self.m;
        let w = self.p[0] * x + self.p[1] * y + self.p[2];
        (w > 1e-5).then(|| ((m[0] * x + m[2] * y + m[4]) / w, (m[1] * x + m[3] * y + m[5]) / w))
    }

    /// Prostokąt, w którym mieści się obraz `r`. Część za obserwatorem odpada.
    pub fn bounds(&self, r: &Rect) -> Rect {
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)];
        let depth = |q: (f32, f32)| self.p[0] * q.0 + self.p[1] * q.1 + self.p[2] - 1e-3;
        let mut out: Option<Rect> = None;
        for (i, &a) in corners.iter().enumerate() {
            let b = corners[(i + 1) % 4];
            let (da, db) = (depth(a), depth(b));
            let cut = ((da > 0.0) != (db > 0.0)).then(|| (a.0 + (b.0 - a.0) * da / (da - db), a.1 + (b.1 - a.1) * da / (da - db)));
            for q in (da > 0.0).then_some(a).into_iter().chain(cut).filter_map(|q| self.apply(q)) {
                let one = Rect { x0: q.0, y0: q.1, x1: q.0, y1: q.1 };
                out = Some(out.map_or(one, |o| Rect { x0: o.x0.min(q.0), y0: o.y0.min(q.1), x1: o.x1.max(q.0), y1: o.y1.max(q.1) }));
            }
        }
        out.unwrap_or_default()
    }
}

pub fn product(a: &Space, b: &Space) -> Space {
    std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[i / 4 * 4 + k]).sum())
}

fn shift(x: f32, y: f32, z: f32) -> Space {
    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0]
}

fn raise(m: &Matrix) -> Space {
    [m[0], m[1], 0.0, 0.0, m[2], m[3], 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, m[4], m[5], 0.0, 1.0]
}

fn turn(deg: f32) -> Matrix {
    let (sin, cos) = deg.to_radians().sin_cos();
    [cos, sin, -sin, cos, 0.0, 0.0]
}

/// Czy przekształcenie elementu wychodzi z płaszczyzny strony.
pub fn deep(s: &Style) -> bool {
    let r = &s.rare;
    r.turn.is_some() || r.perspective.is_some() || r.preserve || s.transform.iter().flat_map(|l| l.iter()).any(|t| matches!(t, Transform::Space(_)))
}

/// Przekształcenie elementu o pudełku `b`, liczone z trzecim wymiarem.
pub fn space(s: &Style, b: &Rect) -> Space {
    let (w, h) = (b.w(), b.h());
    let (x, y) = origin(s, b).unwrap_or(b.center());
    let o = (x, y, s.rare.origin_z);
    let mut m = shift(o.0, o.1, o.2);
    let mut step = |s: &Space| m = product(&m, s);
    if let Some((x, y)) = &s.translate {
        step(&shift(x.resolve(w), y.resolve(h), s.rare.lift));
    }
    if let Some(t) = &s.rare.turn {
        step(t);
    }
    step(&raise(&turn(s.rotate)));
    step(&raise(&[s.scale.0, 0.0, 0.0, s.scale.1, 0.0, 0.0]));
    for t in s.transform.iter().flat_map(|l| l.iter()) {
        match t {
            Transform::Space(m) => step(m),
            t => step(&raise(&flat_step(t, w, h))),
        }
    }
    step(&shift(-o.0, -o.1, -o.2));
    m
}

/// Perspektywa, którą element nakłada na swoje dzieci.
pub fn perspective(s: &Style, b: &Rect) -> Option<Space> {
    let d = s.rare.perspective?.max(1.0);
    let (x, y) = (b.x0 + s.rare.perspective_origin.0.resolve(b.w()), b.y0 + s.rare.perspective_origin.1.resolve(b.h()));
    let mut eye = shift(0.0, 0.0, 0.0);
    eye[11] = -1.0 / d;
    Some(product(&product(&shift(x, y, 0.0), &eye), &shift(-x, -y, 0.0)))
}

/// Czy patrzymy na tylną stronę płaszczyzny. Odbicie w poziomie jej nie odsłania.
pub fn is_back(s: &Space) -> bool {
    Plane::of(s).det() * volume(s) < 0.0
}

/// Głębokość punktu płaszczyzny: im większa, tym bliżej obserwatora.
pub fn depth(s: &Space, (x, y): (f32, f32)) -> f32 {
    let at = |i: usize| s[i] * x + s[4 + i] * y + s[12 + i];
    at(2) / at(3).max(1e-3)
}

/// Wyznacznik macierzy 4×4.
fn volume(s: &Space) -> f32 {
    let at = |c: usize, r: usize| s[c * 4 + r];
    let pair = |c: usize, d: usize, r: usize, q: usize| at(c, r) * at(d, q) - at(d, r) * at(c, q);
    pair(0, 1, 0, 1) * pair(2, 3, 2, 3) - pair(0, 1, 0, 2) * pair(2, 3, 1, 3) + pair(0, 1, 0, 3) * pair(2, 3, 1, 2)
        + pair(0, 1, 1, 2) * pair(2, 3, 0, 3) - pair(0, 1, 1, 3) * pair(2, 3, 0, 2) + pair(0, 1, 2, 3) * pair(2, 3, 0, 1)
}

/// Jeden krok przekształcenia na płaszczyźnie.
fn flat_step(t: &Transform, w: f32, h: f32) -> Matrix {
    match t {
        Transform::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, x.resolve(w), y.resolve(h)],
        Transform::Scale(x, y) => [*x, 0.0, 0.0, *y, 0.0, 0.0],
        Transform::Rotate(d) => turn(*d),
        Transform::Skew(x, y) => [1.0, y.to_radians().tan(), x.to_radians().tan(), 1.0, 0.0, 0.0],
        Transform::Matrix(m) => *m,
        Transform::Space(m) => Plane::of(m).m,
    }
}

/// Przekształcenie z CSS na płaszczyźnie dla elementu o podanym pudełku.
pub fn css_transform(s: &Style, b: &Rect) -> Option<Matrix> {
    s.transformed().then(|| about(origin(s, b).unwrap_or(b.center()), &flat(s, b)))
}

/// Przekształcenie `m` wokół punktu.
pub fn about((x, y): (f32, f32), m: &Matrix) -> Matrix {
    mul(&mul(&[1.0, 0.0, 0.0, 1.0, x, y], m), &[1.0, 0.0, 0.0, 1.0, -x, -y])
}

/// Punkt podany w `transform-origin`.
pub fn origin(s: &Style, b: &Rect) -> Option<(f32, f32)> {
    s.transform_origin.as_ref().map(|(x, y)| (b.x0 + x.resolve(b.w()), b.y0 + y.resolve(b.h())))
}

/// Kroki przekształcenia na płaszczyźnie, liczone od początku układu.
pub fn flat(s: &Style, b: &Rect) -> Matrix {
    let (w, h) = (b.w(), b.h());
    let mut m = IDENTITY;
    if let Some((x, y)) = &s.translate {
        m = mul(&m, &[1.0, 0.0, 0.0, 1.0, x.resolve(w), y.resolve(h)]);
    }
    m = mul(&mul(&m, &turn(s.rotate)), &[s.scale.0, 0.0, 0.0, s.scale.1, 0.0, 0.0]);
    for t in s.transform.iter().flat_map(|l| l.iter()) {
        m = mul(&m, &flat_step(t, w, h));
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odwracanie_i_strona() {
        let mut eye = shift(0.0, 0.0, 0.0);
        eye[11] = -1.0 / 200.0;
        let (sin, cos) = 45f32.to_radians().sin_cos();
        let y = |sin: f32, cos: f32| [cos, 0.0, -sin, 0.0, 0.0, 1.0, 0.0, 0.0, sin, 0.0, cos, 0.0, 0.0, 0.0, 0.0, 1.0];
        let s = product(&eye, &y(sin, cos));
        let p = Plane::of(&s);
        let q = p.apply((50.0, 20.0)).unwrap();
        // Prawa krawędź oddala się od obserwatora: x = 50·cos / (1 + 50·sin / 200).
        assert!((q.0 - 50.0 * cos / (1.0 + 50.0 * sin / 200.0)).abs() < 1e-3);
        let back = p.invert().unwrap().apply(q).unwrap();
        assert!((back.0 - 50.0).abs() < 1e-2 && (back.1 - 20.0).abs() < 1e-2);
        assert!((p.after(&p.invert().unwrap()).apply((7.0, 9.0)).unwrap().0 - 7.0).abs() < 1e-3);
        // Obrót o 180° pokazuje tył, a odbicie w poziomie nie.
        assert!(!is_back(&s) && is_back(&y(0.0, -1.0)));
        assert!(!is_back(&raise(&[-1.0, 0.0, 0.0, 1.0, 0.0, 0.0])));
    }

    #[test]
    fn zasieg_z_perspektywa() {
        // Mianownik maleje z x, więc część prostokąta jest za obserwatorem.
        let p = Plane { m: IDENTITY, p: [-0.01, 0.0, 1.0] };
        let r = p.bounds(&Rect::new(0.0, 0.0, 200.0, 10.0));
        assert!(r.x0 == 0.0 && r.x1 > 1000.0);
        assert_eq!(p.apply((150.0, 0.0)), None);
    }
}
