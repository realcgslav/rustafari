//! Przekształcenia z perspektywą. Każda grupa jest płaska, więc obraz w przestrzeni opisuje odwzorowanie płaszczyzny.

use crate::{
    list::{IDENTITY, Matrix, mul},
    offset,
    shape::Rect,
};
use rf_css::{
    space::all,
    style::{Style, Transform, TransformBox},
};
pub use rf_css::space::{Space, product};
use rf_layout::{Id, Tree};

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
        let (m, p) = ([s[0], s[1], s[4], s[5], s[12], s[13]], [s[3], s[7], s[15]]);
        // Perspektywa na wprost to zwykłe powiększenie, a takie nie rozmywa krawędzi.
        if p[0] == 0.0 && p[1] == 0.0 && p[2] > 1e-5 { m.map(|v| v / p[2]).into() } else { Plane { m, p } }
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

fn shift(x: f32, y: f32, z: f32) -> Space {
    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0]
}

/// Czy przekształcenie elementu wychodzi z płaszczyzny strony.
pub fn deep(s: &Style) -> bool {
    let r = &s.rare;
    r.perspective.is_some() || r.preserve || s.steps().any(Transform::deep)
}

/// Przekształcenie elementu o pudełku `b`, liczone z trzecim wymiarem.
pub fn space(s: &Style, b: &Rect, motion: Option<Matrix>) -> Space {
    let (x, y) = origin(s, b).unwrap_or(b.center());
    let z = s.transform_origin.as_ref().map_or(0.0, |o| o.2);
    product(&product(&shift(x, y, z), &steps(s, b, motion)), &shift(-x, -y, -z))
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

/// Whether a transform squeezes space into nothing, so that the element does not show.
pub fn is_flat(s: &Space) -> bool {
    volume(s) == 0.0
}

/// Wyznacznik macierzy 4×4.
fn volume(s: &Space) -> f32 {
    let at = |c: usize, r: usize| s[c * 4 + r];
    let pair = |c: usize, d: usize, r: usize, q: usize| at(c, r) * at(d, q) - at(d, r) * at(c, q);
    pair(0, 1, 0, 1) * pair(2, 3, 2, 3) - pair(0, 1, 0, 2) * pair(2, 3, 1, 3) + pair(0, 1, 0, 3) * pair(2, 3, 1, 2)
        + pair(0, 1, 1, 2) * pair(2, 3, 0, 3) - pair(0, 1, 1, 3) * pair(2, 3, 0, 2) + pair(0, 1, 2, 3) * pair(2, 3, 0, 1)
}

/// The part of a box from which `transform-box` measures. `area` is its border box.
pub fn reference(b: &rf_layout::Box, area: &Rect) -> Rect {
    if !matches!(b.style.rare.transform_box, TransformBox::Content | TransformBox::Fill) {
        return *area;
    }
    let (e, p) = (&b.border, &b.padding);
    Rect::new(area.x0 + e.left + p.left, area.y0 + e.top + p.top, area.w() - e.left - e.right - p.left - p.right, area.h() - e.top - e.bottom - p.top - p.bottom)
}

/// CSS transform of a box in the plane of the page. `area` is its border box.
pub fn css_transform(tree: &Tree, id: Id, area: &Rect) -> Option<Matrix> {
    transform_as(tree, id, &tree.boxes[id].style, area)
}

/// The same for a box that would have the style `s`.
pub(crate) fn transform_as(tree: &Tree, id: Id, s: &Style, area: &Rect) -> Option<Matrix> {
    let b = &tree.boxes[id];
    s.transformed().then(|| {
        let r = reference(b, area);
        about(origin(s, &r).unwrap_or(r.center()), &flat(s, &r, offset::of_box(tree, id, &r)))
    })
}

/// Przekształcenie `m` wokół punktu.
pub fn about((x, y): (f32, f32), m: &Matrix) -> Matrix {
    mul(&mul(&[1.0, 0.0, 0.0, 1.0, x, y], m), &[1.0, 0.0, 0.0, 1.0, -x, -y])
}

/// Punkt podany w `transform-origin`.
pub fn origin(s: &Style, b: &Rect) -> Option<(f32, f32)> {
    s.transform_origin.as_ref().map(|(x, y, _)| (b.x0 + x.resolve(b.w()), b.y0 + y.resolve(b.h())))
}

/// Kroki przekształcenia na płaszczyźnie, liczone od początku układu.
pub fn flat(s: &Style, b: &Rect, motion: Option<Matrix>) -> Matrix {
    Plane::of(&steps(s, b, motion)).m
}

/// All steps of the transform. The motion path acts between `scale` and `transform`.
fn steps(s: &Style, b: &Rect, motion: Option<Matrix>) -> Space {
    let Some([a, b_, c, d, e, f]) = motion else { return all(s.steps(), b.w(), b.h()) };
    let path = [a, b_, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, e, f, 0.0, 1.0];
    let n = s.steps_before();
    product(&product(&all(s.steps().take(n), b.w(), b.h()), &path), &all(s.steps().skip(n), b.w(), b.h()))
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
        assert!(!is_back(&Transform::Scale([-1.0, 1.0, 1.0]).matrix(0.0, 0.0)));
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
