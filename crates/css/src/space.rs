//! Macierze kroków `transform` i stany pośrednie między nimi.

use crate::{style::Transform, values::Len};
use std::rc::Rc;

/// Macierz 4×4 kolumnami, tak jak w `matrix3d()`.
pub type Space = [f32; 16];

const UNIT: Space = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// `a` po `b`: najpierw działa `b`.
pub fn product(a: &Space, b: &Space) -> Space {
    std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[i / 4 * 4 + k]).sum())
}

/// Złożenie kroków dla pudełka o podanym rozmiarze.
pub fn all<'a>(steps: impl IntoIterator<Item = &'a Transform>, w: f32, h: f32) -> Space {
    steps.into_iter().fold(UNIT, |m, t| product(&m, &t.matrix(w, h)))
}

/// Obrót wokół osi `axis`.
fn around(axis: [f32; 3], deg: f32) -> Space {
    let len = axis.iter().map(|v| v * v).sum::<f32>().sqrt();
    let [x, y, z] = if len > 0.0 { axis.map(|v| v / len) } else { [0.0; 3] };
    let (sin, cos) = if len > 0.0 { deg.to_radians().sin_cos() } else { (0.0, 1.0) };
    let k = 1.0 - cos;
    [
        x * x * k + cos, x * y * k + z * sin, x * z * k - y * sin, 0.0,
        x * y * k - z * sin, y * y * k + cos, y * z * k + x * sin, 0.0,
        x * z * k + y * sin, y * z * k - x * sin, z * z * k + cos, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ]
}

impl Transform {
    /// Czy krok wychodzi z płaszczyzny strony.
    pub fn deep(&self) -> bool {
        match self {
            Transform::Translate(.., z) => *z != 0.0,
            Transform::Scale([.., z]) => *z != 1.0,
            Transform::Rotate([x, y, _], _) => *x != 0.0 || *y != 0.0,
            Transform::Perspective(d) => d.is_some(),
            Transform::Space(_) => true,
            Transform::Skew(..) | Transform::Matrix(_) => false,
            Transform::Mix(m) => m.0.iter().chain(&m.1).any(Transform::deep),
        }
    }

    pub fn matrix(&self, w: f32, h: f32) -> Space {
        let mut m = UNIT;
        match self {
            Transform::Translate(x, y, z) => (m[12], m[13], m[14]) = (x.resolve(w), y.resolve(h), *z),
            Transform::Scale([x, y, z]) => (m[0], m[5], m[10]) = (*x, *y, *z),
            Transform::Rotate(axis, deg) => return around(*axis, *deg),
            Transform::Skew(v) => [m[4], m[1]] = v.map(|v| v.unwrap_or(0.0).to_radians().tan()),
            Transform::Perspective(d) => m[11] = d.map_or(0.0, |d| -1.0 / d.max(1.0)),
            Transform::Matrix([a, b, c, d, e, f]) => (m[0], m[1], m[4], m[5], m[12], m[13]) = (*a, *b, *c, *d, *e, *f),
            Transform::Space(s) => return **s,
            Transform::Mix(s) => {
                let (a, b) = (all(&s.0, w, h), all(&s.1, w, h));
                return between(&a, &b, s.2).unwrap_or(if s.2 < 0.5 { a } else { b });
            }
        }
        m
    }

    /// Krok tego samego rodzaju, który nic nie robi.
    pub(crate) fn still(&self) -> Transform {
        match self {
            Transform::Translate(..) => Transform::Translate(Len::ZERO, Len::ZERO, 0.0),
            Transform::Scale(_) => Transform::Scale([1.0; 3]),
            Transform::Rotate(axis, _) => Transform::Rotate(*axis, 0.0),
            Transform::Skew(v) => Transform::Skew(v.map(|v| v.map(|_| 0.0))),
            Transform::Perspective(_) => Transform::Perspective(None),
            Transform::Matrix(_) => Transform::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            Transform::Space(_) | Transform::Mix(_) => Transform::Space(Rc::new(UNIT)),
        }
    }

    /// Stan pośredni dwóch kroków tego samego rodzaju.
    pub(crate) fn toward(&self, to: &Transform, t: f32) -> Option<Transform> {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Some(match (self, to) {
            (Transform::Translate(a, b, c), Transform::Translate(x, y, z)) => Transform::Translate(a.toward(x, t), b.toward(y, t), f(*c, *z)),
            (Transform::Scale(a), Transform::Scale(b)) => Transform::Scale(std::array::from_fn(|i| f(a[i], b[i]))),
            (Transform::Skew(a), Transform::Skew(b)) => Transform::Skew(pairs(a, b, f)?),
            // Dalsze kroki po parze macierzy mieszają się już osobno.
            (Transform::Matrix(_) | Transform::Space(_), Transform::Matrix(_) | Transform::Space(_)) => Transform::Mix(Rc::new((vec![self.clone()], vec![to.clone()], t))),
            (Transform::Perspective(a), Transform::Perspective(b)) => {
                let k = f(a.map_or(0.0, |d| 1.0 / d.max(1.0)), b.map_or(0.0, |d| 1.0 / d.max(1.0)));
                Transform::Perspective((k > 0.0).then(|| 1.0 / k))
            }
            (Transform::Rotate(a, p), Transform::Rotate(b, q)) => {
                let (u, v) = (unit(a), unit(b));
                let same = u.iter().zip(&v).all(|(a, b)| (a - b).abs() < 1e-4);
                if same || *q == 0.0 || v == [0.0; 3] {
                    Transform::Rotate(*a, f(*p, *q))
                } else if *p == 0.0 || u == [0.0; 3] {
                    Transform::Rotate(*b, f(*p, *q))
                } else {
                    turned(slerp(quarter(u, *p), quarter(v, *q), t))
                }
            }
            _ => return None,
        })
    }
}

fn unit(v: &Triple) -> Triple {
    let len = dot(*v, *v).sqrt();
    v.map(|v| if len > 0.0 { v / len } else { 0.0 })
}

/// Obrót o kąt wokół osi jednostkowej jako kwaternion.
fn quarter(axis: Triple, deg: f32) -> [f32; 4] {
    let (s, c) = (deg.to_radians() / 2.0).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

fn turned([x, y, z, w]: [f32; 4]) -> Transform {
    let axis = [x, y, z];
    let s = dot(axis, axis).sqrt();
    if s < 1e-6 { Transform::Rotate([0.0, 0.0, 1.0], 0.0) } else { Transform::Rotate(axis.map(|v| v / s), 2.0 * s.atan2(w).to_degrees()) }
}

/// Jeden obrót zamiast dwóch: najpierw działa `b`, a potem `a`.
pub(crate) fn twice((a, p): (&Triple, f32), (b, q): (&Triple, f32)) -> Transform {
    let ([x, y, z, w], [i, j, k, r]) = (quarter(unit(a), p), quarter(unit(b), q));
    let [cx, cy, cz] = cross([x, y, z], [i, j, k]);
    turned([w * i + r * x + cx, w * j + r * y + cy, w * k + r * z + cz, w * r - x * i - y * j - z * k])
}

/// Łączy pochylenia. `skewX()`, `skewY()` i `skew()` to trzy różne rodzaje kroków.
pub(crate) fn pairs(a: &[Option<f32>; 2], b: &[Option<f32>; 2], f: impl Fn(f32, f32) -> f32) -> Option<[Option<f32>; 2]> {
    let same = a.iter().zip(b).all(|(a, b)| a.is_some() == b.is_some());
    same.then(|| std::array::from_fn(|i| a[i].zip(b[i]).map(|(a, b)| f(a, b))))
}

/// Stan pośredni dwóch list kroków. Od pierwszej różnicy w rodzajach kroków mieszają się całe macierze.
pub(crate) fn lists(a: &[Transform], b: &[Transform], t: f32) -> Vec<Transform> {
    let mut out = Vec::new();
    for i in 0..a.len().max(b.len()) {
        let step = match (a.get(i), b.get(i)) {
            (Some(a), Some(b)) => a.toward(b, t),
            (Some(a), None) => a.toward(&a.still(), t),
            (None, Some(b)) => b.still().toward(b, t),
            (None, None) => None,
        };
        let Some(step) = step else {
            let rest = |l: &[Transform]| l.get(i..).unwrap_or_default().to_vec();
            out.push(Transform::Mix(Rc::new((rest(a), rest(b), t))));
            break;
        };
        out.push(step);
    }
    out
}

/// Stan pośredni dwóch macierzy: osobno mieszają się przesunięcie, obrót, skala i pochylenie. `None`, gdy któraś spłaszcza obraz do linii.
fn between(a: &Space, b: &Space, t: f32) -> Option<Space> {
    let flat = |m: &Space| [2, 3, 6, 7, 8, 9, 11, 14].iter().all(|&i| m[i] == 0.0) && m[10] == 1.0 && m[15] == 1.0;
    if flat(a) && flat(b) { Some(Flat::of(a)?.mix(Flat::of(b)?, t)) } else { Some(Solid::of(a)?.mix(&Solid::of(b)?, t)) }
}

/// Macierz płaska rozłożona na części.
struct Flat {
    shift: [f32; 2],
    scale: [f32; 2],
    deg: f32,
    /// Pochylenie: druga kolumna tego, co zostaje po odjęciu obrotu i skali.
    skew: [f32; 2],
}

impl Flat {
    fn of(m: &Space) -> Option<Flat> {
        let (a, b, c, d) = (m[0], m[1], m[4], m[5]);
        let det = a * d - b * c;
        if !(det.abs() > 1e-9) {
            return None;
        }
        let mut scale = [a.hypot(b), c.hypot(d)];
        if det < 0.0 {
            // Odbicie trafia do osi bliższej jednostkowej.
            scale[(a >= d) as usize] *= -1.0;
        }
        let (sin, cos) = (b / scale[0], a / scale[0]);
        let (x, y) = (c / scale[1], d / scale[1]);
        Some(Flat { shift: [m[12], m[13]], scale, deg: sin.atan2(cos).to_degrees(), skew: [cos * x + sin * y, cos * y - sin * x] })
    }

    fn mix(mut self, mut to: Flat, t: f32) -> Space {
        if self.scale[0] < 0.0 && to.scale[1] < 0.0 || self.scale[1] < 0.0 && to.scale[0] < 0.0 {
            self.scale = self.scale.map(|v| -v);
            self.deg += if self.deg < 0.0 { 180.0 } else { -180.0 };
        }
        // Krótszą drogą dookoła.
        if (self.deg - to.deg).abs() > 180.0 {
            *(if self.deg > to.deg { &mut self.deg } else { &mut to.deg }) -= 360.0;
        }
        let f = |a: f32, b: f32| a + (b - a) * t;
        let pair = |a: [f32; 2], b: [f32; 2]| [f(a[0], b[0]), f(a[1], b[1])];
        let ([x, y], [sx, sy], [kx, ky]) = (pair(self.shift, to.shift), pair(self.scale, to.scale), pair(self.skew, to.skew));
        let (sin, cos) = f(self.deg, to.deg).to_radians().sin_cos();
        let mut m = UNIT;
        (m[0], m[1], m[4], m[5], m[12], m[13]) = (cos * sx, sin * sx, (cos * kx - sin * ky) * sy, (sin * kx + cos * ky) * sy, x, y);
        m
    }
}

type Triple = [f32; 3];

fn dot(a: Triple, b: Triple) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Triple, b: Triple) -> Triple {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `a + b * k`
fn along(a: Triple, b: Triple, k: f32) -> Triple {
    std::array::from_fn(|i| a[i] + b[i] * k)
}

/// Droga między obrotami zapisanymi jako kwaterniony.
fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let d: f32 = a.iter().zip(&b).map(|(a, b)| a * b).sum::<f32>().clamp(-1.0, 1.0);
    let (b, d) = if d < 0.0 { (b.map(|v| -v), -d) } else { (b, d) };
    if d > 0.99999 {
        return std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
    }
    let angle = d.acos();
    let (p, q) = (((1.0 - t) * angle).sin() / angle.sin(), (t * angle).sin() / angle.sin());
    std::array::from_fn(|i| a[i] * p + b[i] * q)
}

/// Macierz przestrzenna rozłożona na części, jak w CSS Transforms 2.
struct Solid {
    shift: Triple,
    scale: Triple,
    /// Pochylenia XY, XZ i YZ.
    skew: Triple,
    eye: [f32; 4],
    turn: [f32; 4],
}

impl Solid {
    fn of(m: &Space) -> Option<Solid> {
        let w = m[15];
        if w.abs() < 1e-9 {
            return None;
        }
        let m = m.map(|v| v / w);
        let mut rows: [Triple; 3] = std::array::from_fn(|i| [m[i * 4], m[i * 4 + 1], m[i * 4 + 2]]);
        let shift = [m[12], m[13], m[14]];
        // Perspektywa to ostatni wiersz przemnożony przez odwrotność reszty macierzy.
        let det = dot(rows[0], cross(rows[1], rows[2]));
        if !(det.abs() > 1e-9) {
            return None;
        }
        let last = [m[3], m[7], m[11]];
        let inverse = [cross(rows[1], rows[2]), cross(rows[2], rows[0]), cross(rows[0], rows[1])];
        let p: Triple = std::array::from_fn(|i| (0..3).map(|k| last[k] * inverse[k][i]).sum::<f32>() / det);
        let eye = [p[0], p[1], p[2], 1.0 - dot(p, shift)];

        let mut scale = [0.0; 3];
        let unit = |v: Triple| {
            let len = dot(v, v).sqrt();
            (v.map(|v| v / len), len)
        };
        (rows[0], scale[0]) = unit(rows[0]);
        let mut xy = dot(rows[0], rows[1]);
        rows[1] = along(rows[1], rows[0], -xy);
        (rows[1], scale[1]) = unit(rows[1]);
        xy /= scale[1];
        let mut xz = dot(rows[0], rows[2]);
        rows[2] = along(rows[2], rows[0], -xz);
        let mut yz = dot(rows[1], rows[2]);
        rows[2] = along(rows[2], rows[1], -yz);
        (rows[2], scale[2]) = unit(rows[2]);
        (xz, yz) = (xz / scale[2], yz / scale[2]);
        if dot(rows[0], cross(rows[1], rows[2])) < 0.0 {
            scale = scale.map(|v| -v);
            rows = rows.map(|r| r.map(|v| -v));
        }
        let [a, b, c] = rows;
        let q = |v: f32| 0.5 * v.max(0.0).sqrt();
        let sign = |v: f32, up: bool| if up { v } else { -v };
        let turn = [
            sign(q(1.0 + a[0] - b[1] - c[2]), b[2] >= c[1]),
            sign(q(1.0 - a[0] + b[1] - c[2]), c[0] >= a[2]),
            sign(q(1.0 - a[0] - b[1] + c[2]), a[1] >= b[0]),
            q(1.0 + a[0] + b[1] + c[2]),
        ];
        Some(Solid { shift, scale, skew: [xy, xz, yz], eye, turn })
    }

    fn mix(&self, to: &Solid, t: f32) -> Space {
        let f = |a: Triple, b: Triple| -> Triple { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t) };
        let mut eye = UNIT;
        for i in 0..4 {
            eye[i * 4 + 3] = self.eye[i] + (to.eye[i] - self.eye[i]) * t;
        }
        let [x, y, z, w] = slerp(self.turn, to.turn, t);
        let turn = [
            1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w), 0.0,
            2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w), 0.0,
            2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y), 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let (shift, scale, [xy, xz, yz]) = (f(self.shift, to.shift), f(self.scale, to.scale), f(self.skew, to.skew));
        let mut m = UNIT;
        (m[12], m[13], m[14]) = (shift[0], shift[1], shift[2]);
        let mut skew = UNIT;
        (skew[4], skew[8], skew[9]) = (xy, xz, yz);
        let mut size = UNIT;
        (size[0], size[5], size[10]) = (scale[0], scale[1], scale[2]);
        product(&product(&product(&product(&eye, &m), &turn), &skew), &size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: &Space, b: &Space) {
        // Macierze różne o wspólny czynnik opisują to samo przekształcenie.
        assert!(a.iter().zip(b).all(|(p, q)| (p / a[15] - q / b[15]).abs() < 1e-3), "{a:?}\n{b:?}");
    }

    #[test]
    fn rozklad_macierzy_wraca_do_poczatku() {
        let z = |deg| Transform::Rotate([0.0, 0.0, 1.0], deg);
        let flat = all(&[Transform::Translate(Len::px(5.0), Len::px(7.0), 0.0), z(30.0), Transform::Skew([Some(20.0), None]), Transform::Scale([2.0, -3.0, 1.0])], 0.0, 0.0);
        let solid = all(&[Transform::Perspective(Some(400.0)), Transform::Rotate([1.0, 2.0, 0.5], 40.0), Transform::Scale([1.0, 2.0, 3.0]), Transform::Translate(Len::px(5.0), Len::ZERO, 9.0)], 0.0, 0.0);
        for m in [flat, solid] {
            near(&between(&m, &UNIT, 0.0).unwrap(), &m);
            near(&between(&UNIT, &m, 1.0).unwrap(), &m);
        }
        // Połowa drogi między brakiem obrotu a 90° to 45°.
        near(&between(&UNIT, &z(90.0).matrix(0.0, 0.0), 0.5).unwrap(), &z(45.0).matrix(0.0, 0.0));
        assert!(between(&UNIT, &Transform::Scale([0.0, 1.0, 1.0]).matrix(0.0, 0.0), 0.5).is_none());
    }

    #[test]
    fn listy_mieszaja_sie_krok_po_kroku() {
        let y = |deg| Transform::Rotate([0.0, 1.0, 0.0], deg);
        assert_eq!(lists(&[], &[y(360.0)], 0.25), [y(90.0)]);
        let moved = Transform::Translate(Len::px(10.0), Len::ZERO, 0.0);
        let [Transform::Translate(..), Transform::Mix(_)] = &lists(&[moved.clone(), y(10.0)], &[moved.clone(), moved], 0.5)[..] else { panic!() };
    }
}
