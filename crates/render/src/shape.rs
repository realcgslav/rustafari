//! Prostokąt z zaokrąglonymi rogami i jego pokrycie pikseli.

use crate::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub const ALL: Rect = Rect { x0: -1e9, y0: -1e9, x1: 1e9, y1: 1e9 };
    pub const NONE: Rect = Rect { x0: 0.0, y0: 0.0, x1: 0.0, y1: 0.0 };
    /// Adds nothing to another one in [`Rect::or`].
    pub const NOTHING: Rect = Rect { x0: f32::MAX, y0: f32::MAX, x1: f32::MIN, y1: f32::MIN };

    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x0: x, y0: y, x1: x + w, y1: y + h }
    }
    pub fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> f32 {
        self.y1 - self.y0
    }
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    pub fn holds(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
    pub fn and(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }
    /// Najmniejszy prostokąt, który obejmuje oba.
    pub fn or(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    pub fn moved(&self, x: f32, y: f32) -> Rect {
        Rect { x0: self.x0 + x, y0: self.y0 + y, x1: self.x1 + x, y1: self.y1 + y }
    }
    pub fn center(&self) -> (f32, f32) {
        ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }
    /// Odsuwa krawędzie na zewnątrz: góra, prawo, dół, lewo.
    /// What is left of the rectangle outside `o`.
    pub fn without(&self, o: &Rect) -> impl Iterator<Item = Rect> + use<> {
        let i = self.and(o);
        let parts = if i.is_empty() {
            [*self, Rect::default(), Rect::default(), Rect::default()]
        } else {
            [Rect { y1: i.y0, ..*self }, Rect { y0: i.y1, ..*self }, Rect { x1: i.x0, y0: i.y0, y1: i.y1, ..*self }, Rect { x0: i.x1, y0: i.y0, y1: i.y1, ..*self }]
        };
        parts.into_iter().filter(|r| !r.is_empty())
    }

    pub fn grow(&self, [t, r, b, l]: [f32; 4]) -> Rect {
        Rect { x0: self.x0 - l, y0: self.y0 - t, x1: self.x1 + r, y1: self.y1 + b }
    }
}

/// Promienie poziomy i pionowy rogów: lewy górny, prawy górny, prawy dolny, lewy dolny.
pub type Radii = [(f32, f32); 4];

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Shape {
    pub rect: Rect,
    pub radii: Radii,
}

/// Położenie i rozmiar.
impl From<(f32, f32, f32, f32)> for Rect {
    fn from((x, y, w, h): (f32, f32, f32, f32)) -> Rect {
        Rect::new(x, y, w, h)
    }
}

impl From<Rect> for Shape {
    fn from(rect: Rect) -> Self {
        Shape { rect, radii: Radii::default() }
    }
}

impl Shape {
    pub fn path(&self) -> Path {
        let r = &self.rect;
        if !self.rounded() {
            return Path::rect(r.x0, r.y0, r.w(), r.h(), 0.0, 0.0);
        }
        // Róg leży między dwoma punktami, a krzywa trzeciego stopnia przybliża ćwiartkę elipsy.
        const K: f32 = 0.552_284_8;
        let mut p = Path::default();
        let [a, b, c, d] = self.radii;
        p.move_to((r.x0 + a.0, r.y0));
        p.line_to((r.x1 - b.0, r.y0));
        p.cubic_to((r.x1 - b.0 * (1.0 - K), r.y0), (r.x1, r.y0 + b.1 * (1.0 - K)), (r.x1, r.y0 + b.1));
        p.line_to((r.x1, r.y1 - c.1));
        p.cubic_to((r.x1, r.y1 - c.1 * (1.0 - K)), (r.x1 - c.0 * (1.0 - K), r.y1), (r.x1 - c.0, r.y1));
        p.line_to((r.x0 + d.0, r.y1));
        p.cubic_to((r.x0 + d.0 * (1.0 - K), r.y1), (r.x0, r.y1 - d.1 * (1.0 - K)), (r.x0, r.y1 - d.1));
        p.line_to((r.x0, r.y0 + a.1));
        p.cubic_to((r.x0, r.y0 + a.1 * (1.0 - K)), (r.x0 + a.0 * (1.0 - K), r.y0), (r.x0 + a.0, r.y0));
        p.close();
        p
    }

    pub fn rounded(&self) -> bool {
        self.radii.iter().any(|r| r.0 > 0.0 && r.1 > 0.0)
    }

    /// The rows between the corners, which are covered from side to side.
    pub fn straight(&self) -> Rect {
        let [a, b, c, d] = self.radii.map(|r| if r.0 > 0.0 { r.1 } else { 0.0 });
        Rect { y0: self.rect.y0 + a.max(b), y1: self.rect.y1 - c.max(d), ..self.rect }
    }

    /// Kształt odsunięty na zewnątrz (albo do środka przy ujemnych wartościach). Ostre rogi zostają ostre.
    pub fn grow(&self, by: [f32; 4]) -> Shape {
        let [t, r, b, l] = by;
        let f = |(x, y): (f32, f32), dx: f32, dy: f32| if x > 0.0 && y > 0.0 { ((x + dx).max(0.0), (y + dy).max(0.0)) } else { (0.0, 0.0) };
        let q = self.radii;
        Shape { rect: self.rect.grow(by), radii: [f(q[0], l, t), f(q[1], r, t), f(q[2], r, b), f(q[3], l, b)] }
    }

    /// Zmniejsza promienie, które nie mieszczą się na wspólnej krawędzi.
    pub fn normalize(mut self) -> Shape {
        let (w, h, r) = (self.rect.w(), self.rect.h(), self.radii);
        // `calc(infinity * 1px)` is the largest number there is, and two of them have no sum. Halves do.
        let k = [(w, r[0].0, r[1].0), (w, r[3].0, r[2].0), (h, r[0].1, r[3].1), (h, r[1].1, r[2].1)]
            .into_iter()
            .map(|(size, a, b)| (size / 2.0, a / 2.0 + b / 2.0))
            .map(|(size, sum)| if sum > size { size / sum } else { 1.0 })
            .fold(1.0, f32::min);
        self.radii.iter_mut().for_each(|r| *r = (r.0 * k, r.1 * k));
        self
    }

    /// Odległość od brzegu w pikselach, dodatnia na zewnątrz.
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        let r = &self.rect;
        let (left, top) = (x < (r.x0 + r.x1) / 2.0, y < (r.y0 + r.y1) / 2.0);
        // Duży róg może sięgać za połowę boku, gdy sąsiedni jest mniejszy.
        let sides = [(true, true), (false, true), (false, false), (true, false)];
        let inside = |i: usize| {
            let ((rx, ry), (left, top)) = (self.radii[i], sides[i]);
            (if left { x < r.x0 + rx } else { x > r.x1 - rx }) && if top { y < r.y0 + ry } else { y > r.y1 - ry }
        };
        let own = sides.iter().position(|&s| s == (left, top)).unwrap();
        let corner = if inside(own) { own } else { (0..4).find(|&i| inside(i)).unwrap_or(own) };
        let ((rx, ry), (left, top)) = (self.radii[corner], sides[corner]);
        // Odległość od środka łuku, dodatnia w stronę rogu.
        let dx = if left { r.x0 - x } else { x - r.x1 } + rx;
        let dy = if top { r.y0 - y } else { y - r.y1 } + ry;
        if dx > 0.0 && dy > 0.0 && rx > 0.0 && ry > 0.0 {
            let (ex, ey) = (dx / (rx * rx), dy / (ry * ry));
            let f = dx * ex + dy * ey;
            return (f - 1.0) / (2.0 * (ex * ex + ey * ey).sqrt()).max(1e-6);
        }
        let (ox, oy) = (dx - rx, dy - ry);
        if ox > 0.0 && oy > 0.0 { ox.hypot(oy) } else { ox.max(oy) }
    }

    /// Jaka część piksela o podanym środku leży w kształcie.
    pub fn coverage(&self, x: f32, y: f32) -> f32 {
        let r = &self.rect;
        let span = |c: f32, a: f32, b: f32| ((c + 0.5).min(b) - (c - 0.5).max(a)).clamp(0.0, 1.0);
        let flat = span(x, r.x0, r.x1) * span(y, r.y0, r.y1);
        if flat == 0.0 || !self.rounded() {
            return flat;
        }
        flat.min((0.5 - self.distance(x, y)).clamp(0.0, 1.0))
    }

    /// Zakres pikseli wiersza o środku `y`, które leżą w kształcie w całości.
    pub fn solid(&self, y: f32) -> (i32, i32) {
        let r = &self.rect;
        if y - 0.5 < r.y0 || y + 0.5 > r.y1 {
            return (0, 0);
        }
        let q = &self.radii;
        let side = |top: (f32, f32), bottom: (f32, f32)| {
            let a = if y - 0.5 < r.y0 + top.1 { top.0 } else { 0.0 };
            let b = if y + 0.5 > r.y1 - bottom.1 { bottom.0 } else { 0.0 };
            a.max(b)
        };
        ((r.x0 + side(q[0], q[3])).ceil() as i32, (r.x1 - side(q[1], q[2])).floor() as i32)
    }
}
