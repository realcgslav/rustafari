//! Ścieżki: krzywe, obrys i zamiana na krawędzie w pikselach ekranu.

use crate::{list::Matrix, shape::Rect};
use rf_css::style::{LineCap, LineJoin};
use rf_text::Command;
use std::f32::consts::{PI, TAU};

pub type Point = (f32, f32);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Verb {
    Move,
    Line,
    Cubic,
    Close,
}

/// Ścieżka z prostych i krzywych trzeciego stopnia. Resztę krzywych zamienia na nie przy dodawaniu.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Path {
    verbs: Vec<Verb>,
    points: Vec<Point>,
}

#[derive(Clone, Debug)]
pub struct Stroke {
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter: f32,
    /// Na przemian kreski i przerwy. Pusta lista to linia ciągła.
    pub dashes: Vec<f32>,
    pub offset: f32,
    /// Czy odcinek bez długości zostawia kropkę. Tak jest w SVG, a w `<canvas>` nie.
    pub dots: bool,
}

/// Największe odchylenie łamanej od krzywej, w pikselach ekranu.
const TOLERANCE: f32 = 0.03;

pub fn apply(m: &Matrix, (x, y): Point) -> Point {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn add(a: Point, b: Point) -> Point {
    (a.0 + b.0, a.1 + b.1)
}
fn sub(a: Point, b: Point) -> Point {
    (a.0 - b.0, a.1 - b.1)
}
fn scaled(a: Point, k: f32) -> Point {
    (a.0 * k, a.1 * k)
}
fn dot(a: Point, b: Point) -> f32 {
    a.0 * b.0 + a.1 * b.1
}
fn cross(a: Point, b: Point) -> f32 {
    a.0 * b.1 - a.1 * b.0
}

impl Path {
    /// Dopisuje kontur glifu, który ma oś y skierowaną w górę.
    pub fn glyph(&mut self, commands: &[Command], (x, y): Point) {
        let at = |p: rf_text::Vector| (x + p.x, y - p.y);
        for c in commands {
            match *c {
                Command::MoveTo(p) => self.move_to(at(p)),
                Command::LineTo(p) => self.line_to(at(p)),
                Command::QuadTo(c, p) => self.quad_to(at(c), at(p)),
                Command::CurveTo(a, b, p) => self.cubic_to(at(a), at(b), at(p)),
                Command::Close => self.close(),
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.points.len() < 2
    }

    /// Początek ostatniej części i miejsce, w którym skończyło się rysowanie.
    pub fn pen(&self) -> Option<(Point, Point)> {
        let last = self.verbs.iter().rposition(|v| *v == Verb::Move)?;
        let after: usize = self.verbs[last + 1..].iter().map(|v| match v { Verb::Close => 0, Verb::Cubic => 3, _ => 1 }).sum();
        let start = self.points[self.points.len() - after - 1];
        Some((start, if self.verbs.last() == Some(&Verb::Close) { start } else { *self.points.last()? }))
    }

    /// Czy punkt leży w środku ścieżki albo na jej krawędzi.
    pub fn holds(&self, m: &Matrix, at: Point, even_odd: bool) -> bool {
        let mut e = Edges::new(EVERYWHERE);
        e.fill(self, m);
        e.holds(at, even_odd)
    }

    /// Czy punkt leży na obrysie.
    pub fn stroke_holds(&self, s: &Stroke, m: &Matrix, at: Point) -> bool {
        let mut e = Edges::new(EVERYWHERE);
        e.stroke(self, s, m);
        e.holds(at, false)
    }

    pub fn move_to(&mut self, p: Point) {
        self.verbs.push(Verb::Move);
        self.points.push(p);
    }

    pub fn line_to(&mut self, p: Point) {
        self.verbs.push(Verb::Line);
        self.points.push(p);
    }

    pub fn cubic_to(&mut self, a: Point, b: Point, p: Point) {
        self.verbs.push(Verb::Cubic);
        self.points.extend([a, b, p]);
    }

    pub fn quad_to(&mut self, c: Point, p: Point) {
        let from = self.points.last().copied().unwrap_or_default();
        let toward = |a: Point| add(a, scaled(sub(c, a), 2.0 / 3.0));
        self.cubic_to(toward(from), toward(p), p);
    }

    /// Prostokąt o bokach równoległych do osi, jeśli ścieżka jest właśnie nim.
    pub fn as_rect(&self) -> Option<Rect> {
        let [a, b, c, d] = self.points[..] else { return None };
        let straight = self.verbs.starts_with(&[Verb::Move, Verb::Line, Verb::Line, Verb::Line]);
        let square = a.1 == b.1 && b.0 == c.0 && c.1 == d.1 && d.0 == a.0 || a.0 == b.0 && b.1 == c.1 && c.0 == d.0 && d.1 == a.1;
        (straight && square).then(|| Rect { x0: a.0.min(c.0), y0: a.1.min(c.1), x1: a.0.max(c.0), y1: a.1.max(c.1) })
    }

    pub fn close(&mut self) {
        self.verbs.push(Verb::Close);
    }

    /// Łuk elipsy według dodatku B.2 specyfikacji SVG.
    pub fn arc_to(&mut self, rx: f32, ry: f32, degrees: f32, large: bool, sweep: bool, to: Point) {
        let from = self.points.last().copied().unwrap_or_default();
        let (mut rx, mut ry) = (rx.abs(), ry.abs());
        if from == to {
            return;
        }
        if rx < 1e-6 || ry < 1e-6 {
            return self.line_to(to);
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let half = scaled(sub(from, to), 0.5);
        let p = (cos * half.0 + sin * half.1, cos * half.1 - sin * half.0);
        // Za małe promienie rosną tak, by łuk dosięgnął końca.
        let need = (p.0 / rx).powi(2) + (p.1 / ry).powi(2);
        if need > 1.0 {
            (rx, ry) = (rx * need.sqrt(), ry * need.sqrt());
        }
        let k = (1.0 / need.min(1.0) - 1.0).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
        let c = (k * rx * p.1 / ry, -k * ry * p.0 / rx);
        let mid = scaled(add(from, to), 0.5);
        let start = ((p.1 - c.1) / ry).atan2((p.0 - c.0) / rx);
        let end = ((-p.1 - c.1) / ry).atan2((-p.0 - c.0) / rx);
        let mut turn = end - start;
        if sweep && turn < 0.0 {
            turn += TAU;
        } else if !sweep && turn > 0.0 {
            turn -= TAU;
        }
        let center = (cos * c.0 - sin * c.1 + mid.0, sin * c.0 + cos * c.1 + mid.1);
        self.arc(&[cos * rx, sin * rx, -sin * ry, cos * ry, center.0, center.1], start, turn);
        // Koniec ma trafić dokładnie w podany punkt, inaczej zostają szczeliny.
        *self.points.last_mut().unwrap() = to;
    }

    /// Dokłada łuk okręgu jednostkowego przekształconego przez `m`.
    pub fn arc(&mut self, m: &Matrix, start: f32, turn: f32) {
        let n = (turn.abs() / (PI / 2.0) - 1e-3).ceil().clamp(1.0, 4.0);
        let step = turn / n;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        for i in 0..n as usize {
            let ((s0, c0), (s1, c1)) = ((start + step * i as f32).sin_cos(), (start + step * (i + 1) as f32).sin_cos());
            self.cubic_to(apply(m, (c0 - k * s0, s0 + k * c0)), apply(m, (c1 + k * s1, s1 - k * c1)), apply(m, (c1, s1)));
        }
    }

    pub fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Path {
        let mut p = Path::default();
        p.move_to((cx + rx, cy));
        p.arc(&[rx, 0.0, 0.0, ry, cx, cy], 0.0, TAU);
        p.close();
        p
    }

    pub fn rect(x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32) -> Path {
        let (rx, ry) = (rx.clamp(0.0, w / 2.0), ry.clamp(0.0, h / 2.0));
        let mut p = Path::default();
        if rx == 0.0 || ry == 0.0 {
            p.move_to((x, y));
            [(x + w, y), (x + w, y + h), (x, y + h)].into_iter().for_each(|q| p.line_to(q));
        } else {
            p.move_to((x + rx, y));
            for (i, (cx, cy, to)) in [
                (x + w - rx, y + ry, (x + w - rx, y)),
                (x + w - rx, y + h - ry, (x + w, y + h - ry)),
                (x + rx, y + h - ry, (x + rx, y + h)),
                (x + rx, y + ry, (x, y + ry)),
            ]
            .into_iter()
            .enumerate()
            {
                p.line_to(to);
                p.arc(&[rx, 0.0, 0.0, ry, cx, cy], PI / 2.0 * (i as f32 - 1.0), PI / 2.0);
            }
        }
        p.close();
        p
    }

    pub fn extend(&mut self, other: &Path, m: &Matrix) {
        self.verbs.extend_from_slice(&other.verbs);
        self.points.extend(other.points.iter().map(|&p| apply(m, p)));
    }

    /// Zamienia ścieżkę na łamane. Krzywe dzieli tak, by po przekształceniu `m` błąd był niewidoczny.
    /// Miejsce, w którym jedna krzywa gładko przechodzi w drugą, jest wierzchołkiem tylko dla znaczników (`every`).
    pub fn flatten(&self, m: &Matrix, tolerance: f32, every: bool) -> Vec<Line> {
        let mut out: Vec<Line> = Vec::new();
        let mut points = self.points.iter().map(|&p| apply(m, p));
        let mut next = || points.next().unwrap_or_default();
        let mut start = (0.0, 0.0);
        let mut open = false;
        // Kierunek, w którym skończyła się poprzednia krzywa.
        let mut last: Option<Point> = None;
        for v in &self.verbs {
            let before = last.take();
            if *v == Verb::Move {
                start = next();
                out.push(Line::new(start));
                open = true;
                continue;
            }
            if *v == Verb::Close {
                if let Some(l) = out.last_mut().filter(|_| open) {
                    l.closed = true;
                }
                open = false;
                continue;
            }
            if !open {
                // Po zamknięciu rysowanie toczy się dalej od początku poprzedniej części.
                out.push(Line::new(start));
                open = true;
            }
            let line = out.last_mut().unwrap();
            if *v == Verb::Line {
                line.push(next(), true);
                continue;
            }
            let (p, a, b, q) = (line.points[line.points.len() - 1].0, next(), next(), next());
            if let Some(d) = before.filter(|_| !every)
                && dot(d, sub(a, p)) > 0.0
                && cross(d, sub(a, p)).abs() < 1e-3 * dot(d, sub(a, p))
            {
                line.points.last_mut().unwrap().1 = false;
            }
            last = Some(sub(q, b));
            let bend = |a: Point, b: Point, c: Point| {
                let d = add(sub(a, scaled(b, 2.0)), c);
                dot(d, d).sqrt()
            };
            let n = (0.75 * bend(p, a, b).max(bend(a, b, q)) / tolerance).sqrt().ceil().clamp(1.0, 256.0) as usize;
            for i in 1..n {
                let t = i as f32 / n as f32;
                let s = 1.0 - t;
                let k = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
                line.push((k[0] * p.0 + k[1] * a.0 + k[2] * b.0 + k[3] * q.0, k[0] * p.1 + k[1] * a.1 + k[2] * b.1 + k[3] * q.1), false);
            }
            line.push(q, true);
        }
        out
    }

    /// Prostokąt otaczający po przekształceniu.
    pub fn bounds(&self, m: &Matrix) -> Option<Rect> {
        let around = |b: Rect, p: Point| Rect { x0: b.x0.min(p.0), y0: b.y0.min(p.1), x1: b.x1.max(p.0), y1: b.y1.max(p.1) };
        let rough = self.points.iter().map(|&p| apply(m, p)).fold(EMPTY, around);
        let tolerance = (rough.w().max(rough.h()) / 1000.0).max(1e-6);
        let b = self.flatten(m, tolerance, false).iter().flat_map(|l| &l.points).fold(EMPTY, |b, p| around(b, p.0));
        (b.x0 <= b.x1 && b.w().is_finite() && b.h().is_finite()).then_some(b)
    }

    /// Liczba punktów, czyli koszt pamięci i rysowania.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn length(&self) -> f32 {
        self.walk(0.0).0
    }

    /// The length, and the point `at` that distance from the start. Past the end it is the last point.
    pub fn walk(&self, at: f32) -> (f32, Point) {
        let (mut length, mut place) = (0.0, None);
        let lines = self.flatten(&crate::list::IDENTITY, TOLERANCE, false);
        let mut end = lines.first().and_then(|l| l.points().next()).unwrap_or_default();
        for ((a, _), (b, _)) in lines.iter().flat_map(Line::sides) {
            let side = (b.0 - a.0).hypot(b.1 - a.1);
            if place.is_none() && length + side >= at && side > 0.0 {
                let t = (at - length) / side;
                place = Some((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
            length += side;
            end = b;
        }
        (length, place.unwrap_or(end))
    }

    /// Kierunki na początku, w wierzchołkach i na końcu części, dla znaczników: położenie i styczna.
    pub fn vertices(&self) -> Vec<(Point, Point)> {
        let mut out = Vec::new();
        for l in self.flatten(&crate::list::IDENTITY, 0.5, true) {
            let p = &l.points;
            let n = p.len();
            let direction = |i: usize, j: usize| {
                let d = sub(p[j].0, p[i].0);
                scaled(d, 1.0 / dot(d, d).sqrt().max(1e-9))
            };
            for i in (0..n).filter(|&i| p[i].1) {
                let before = if i > 0 { direction(i - 1, i) } else { (0.0, 0.0) };
                let after = if i + 1 < n { direction(i, i + 1) } else { (0.0, 0.0) };
                out.push((p[i].0, add(before, after)));
            }
            if l.closed && n > 1 {
                let back = direction(n - 1, 0);
                out.push((p[0].0, if back == (0.0, 0.0) { direction(n - 2, n - 1) } else { back }));
            }
        }
        out
    }
}

const EVERYWHERE: Rect = Rect { x0: f32::MIN, y0: f32::MIN, x1: f32::MAX, y1: f32::MAX };
const EMPTY: Rect = Rect { x0: f32::MAX, y0: f32::MAX, x1: f32::MIN, y1: f32::MIN };

/// Łamana. Znacznik przy punkcie mówi, czy to prawdziwy wierzchołek, czy środek krzywej.
pub struct Line {
    points: Vec<(Point, bool)>,
    closed: bool,
}

impl Line {
    fn new(p: Point) -> Line {
        Line { points: vec![(p, true)], closed: false }
    }

    pub(crate) fn closed(&self) -> bool {
        self.closed
    }

    /// Consecutive pairs of points, with the closing one.
    pub(crate) fn sides(&self) -> impl Iterator<Item = ((Point, bool), (Point, bool))> {
        let ends = self.closed.then(|| (self.points[self.points.len() - 1], self.points[0]));
        self.points.windows(2).map(|w| (w[0], w[1])).chain(ends)
    }

    pub fn points(&self) -> impl Iterator<Item = Point> {
        self.points.iter().map(|p| p.0)
    }

    fn push(&mut self, p: Point, corner: bool) {
        self.points.push((p, corner));
    }
}

/// Krawędzie w pikselach ekranu: `x0, y0, x1, y1`. Poziome i niewidoczne pomijamy od razu.
pub struct Edges {
    pub list: Vec<[f32; 4]>,
    pub bounds: Rect,
    clip: Rect,
}

impl Edges {
    pub fn new(clip: Rect) -> Edges {
        Edges { list: Vec::new(), bounds: EMPTY, clip }
    }

    /// Czy punkt albo coś tuż obok niego jest w środku. Dzięki temu krawędź też się liczy.
    fn holds(&self, at: Point, even_odd: bool) -> bool {
        const NEAR: f32 = 1e-3;
        [(0.0, 0.0), (NEAR, NEAR), (-NEAR, NEAR), (NEAR, -NEAR), (-NEAR, -NEAR)].into_iter().any(|d| {
            let (x, y) = add(at, d);
            let right = |e: &&[f32; 4]| (e[1] <= y) != (e[3] <= y) && e[0] + (y - e[1]) / (e[3] - e[1]) * (e[2] - e[0]) > x;
            let turns: i32 = self.list.iter().filter(right).map(|e| if e[3] > e[1] { 1 } else { -1 }).sum();
            if even_odd { turns % 2 != 0 } else { turns != 0 }
        })
    }

    fn polygon(&mut self, points: impl Iterator<Item = Point>) {
        let mut points = points.filter(|p| p.0.is_finite() && p.1.is_finite());
        let Some(first) = points.next() else { return };
        let mut last = first;
        for p in points.chain([first]) {
            let b = &mut self.bounds;
            *b = Rect { x0: b.x0.min(p.0), y0: b.y0.min(p.1), x1: b.x1.max(p.0), y1: b.y1.max(p.1) };
            let hidden = last.1.max(p.1) <= self.clip.y0 || last.1.min(p.1) >= self.clip.y1 || last.0.min(p.0) >= self.clip.x1;
            if last.1 != p.1 && !hidden {
                self.list.push([last.0, last.1, p.0, p.1]);
            }
            last = p;
        }
    }

    /// Whether the path lies whole on one side of the clip, so that nothing of it can be seen. Curves stay between their
    /// control points. A page with a sheet of a thousand icons draws all of them for every single one it shows.
    fn misses(&self, path: &Path, m: &Matrix, reach: f32) -> bool {
        let mut b = EMPTY;
        for &p in &path.points {
            let (x, y) = apply(m, p);
            b = Rect { x0: b.x0.min(x), y0: b.y0.min(y), x1: b.x1.max(x), y1: b.y1.max(y) };
        }
        b.x1 + reach <= self.clip.x0 || b.x0 - reach >= self.clip.x1 || b.y1 + reach <= self.clip.y0 || b.y0 - reach >= self.clip.y1
    }

    pub fn fill(&mut self, path: &Path, m: &Matrix) {
        if self.misses(path, m, 0.0) {
            return;
        }
        for l in path.flatten(m, TOLERANCE, false) {
            self.polygon(l.points.iter().map(|p| p.0));
        }
    }

    /// Obrys liczymy w układzie ścieżki, bo `m` może go rozciągać nierówno.
    pub fn stroke(&mut self, path: &Path, s: &Stroke, m: &Matrix) {
        let scale = (m[0].hypot(m[1])).max(m[2].hypot(m[3]));
        if !(s.width > 0.0 && scale > 0.0 && scale.is_finite()) {
            return;
        }
        // The longest thing that stands out of the line is the tip of a corner, or else the corner of a square end.
        if self.misses(path, m, s.width * scale * s.miter.max(1.5)) {
            return;
        }
        let tolerance = TOLERANCE / scale;
        for line in path.flatten(&crate::list::IDENTITY, tolerance, false) {
            if !s.dots && line.points.iter().all(|p| p.0 == line.points[0].0) {
                continue;
            }
            for piece in dash(line, s) {
                self.outline(&piece, s, tolerance, m);
            }
        }
    }

    fn outline(&mut self, line: &Line, s: &Stroke, tolerance: f32, m: &Matrix) {
        let r = s.width / 2.0;
        let mut p = line.points.clone();
        p.dedup_by(|b, a| {
            let same = a.0 == b.0;
            a.1 |= same && b.1;
            same
        });
        let closed = line.closed;
        if closed && p.len() > 1 && p[0].0 == p[p.len() - 1].0 {
            p.pop();
        }
        if p.len() < 2 {
            // Kropka: punkt bez długości widać tylko z zaokrąglonym lub kwadratowym końcem.
            let (x, y) = p[0].0;
            let dot = match s.cap {
                LineCap::Butt => return,
                LineCap::Round => Path::ellipse(x, y, r, r),
                LineCap::Square => Path::rect(x - r, y - r, s.width, s.width, 0.0, 0.0),
            };
            return self.fill(&dot, m);
        }
        let step = 2.0 * (1.0 - tolerance / r).clamp(-1.0, 1.0).acos().max(0.05);
        let mut out = Vec::with_capacity(p.len() * 2 + 8);
        // Dwa przejścia: tam jedną stroną linii i z powrotem drugą.
        for _ in 0..2 {
            let n = p.len();
            let count = if closed { n } else { n - 1 };
            let normal = |i: usize| {
                let d = sub(p[(i + 1) % n].0, p[i % n].0);
                let k = r / dot(d, d).sqrt();
                (d.1 * k, -d.0 * k)
            };
            let mut last = if closed { normal(n - 1) } else { normal(0) };
            for i in 0..count {
                let (at, corner) = p[i];
                let next = normal(i);
                if closed || i > 0 {
                    join(&mut out, at, last, next, r, corner.then_some(s.join), s.miter, step);
                } else {
                    out.push(add(at, next));
                }
                last = next;
            }
            if closed {
                self.polygon(out.drain(..).map(|q| apply(m, q)));
            } else {
                let end = p[n - 1].0;
                out.push(add(end, last));
                match s.cap {
                    LineCap::Butt => {}
                    LineCap::Square => {
                        let ahead = add(end, (-last.1, last.0));
                        out.extend([add(ahead, last), sub(ahead, last)]);
                    }
                    LineCap::Round => fan(&mut out, end, last, PI, step),
                }
            }
            p.reverse();
        }
        self.polygon(out.drain(..).map(|q| apply(m, q)));
    }
}

/// Punkty łuku od `center + from`, obróconego o kąt `turn`.
fn fan(out: &mut Vec<Point>, center: Point, from: Point, turn: f32, step: f32) {
    let n = (turn / step).ceil().clamp(1.0, 256.0);
    for i in 1..n as usize {
        let (sin, cos) = (turn * i as f32 / n).sin_cos();
        out.push(add(center, (from.0 * cos - from.1 * sin, from.0 * sin + from.1 * cos)));
    }
}

#[allow(clippy::too_many_arguments)]
/// Przejście między odcinkami o normalnych `a` i `b`. Brak rodzaju oznacza środek krzywej.
fn join(out: &mut Vec<Point>, p: Point, a: Point, b: Point, r: f32, kind: Option<LineJoin>, miter: f32, step: f32) {
    let (turn, along) = (cross(a, b), dot(a, b) / (r * r));
    out.push(add(p, a));
    if along > 0.9999 {
        return;
    }
    if turn < 0.0 {
        // Strona wewnętrzna: przejście przez wierzchołek nie wychodzi poza linię. Krzywa odsuwa się w całości.
        out.extend(kind.map(|_| p));
    } else if matches!(kind, None | Some(LineJoin::Round)) {
        fan(out, p, a, turn.atan2(along * r * r).abs(), step);
    } else if kind == Some(LineJoin::Miter) && 2.0 <= miter * miter * (1.0 + along) {
        out.push(add(p, scaled(add(a, b), 1.0 / (1.0 + along))));
    }
    out.push(add(p, b));
}

/// Dzieli łamaną na kreski.
fn dash(line: Line, s: &Stroke) -> Vec<Line> {
    let period: f32 = s.dashes.iter().sum::<f32>() * if s.dashes.len() % 2 == 1 { 2.0 } else { 1.0 };
    let mut points = line.points.clone();
    if line.closed {
        points.push(points[0]);
    }
    let length = |a: Point, b: Point| (a.0 - b.0).hypot(a.1 - b.1);
    let total: f32 = points.windows(2).map(|w| length(w[0].0, w[1].0)).sum();
    // Kreski gęstsze niż da się zobaczyć (albo złośliwe) rysujemy jako linię ciągłą.
    if !(period > 0.0 && period.is_finite() && total / period < 20_000.0) || s.dashes.iter().any(|d| *d < 0.0) {
        return vec![line];
    }
    let size = |i: usize| s.dashes[i % s.dashes.len()];
    let mut left = s.offset.rem_euclid(period);
    let mut i = 0;
    while left >= size(i) && i < s.dashes.len() * 2 {
        left -= size(i);
        i += 1;
    }
    let mut left = size(i) - left;
    let begins = i % 2 == 0;
    let mut out: Vec<Line> = Vec::new();
    if begins {
        out.push(Line::new(points[0].0));
    }
    for w in points.windows(2) {
        let (a, (b, corner)) = (w[0].0, w[1]);
        let len = length(a, b);
        let mut done = 0.0;
        while len - done > left {
            done += left;
            let at = add(a, scaled(sub(b, a), done / len));
            if i % 2 == 0 {
                out.last_mut().unwrap().push(at, true);
            } else {
                out.push(Line::new(at));
            }
            i += 1;
            left = size(i);
        }
        left -= len - done;
        if i % 2 == 0 {
            out.last_mut().unwrap().push(b, corner);
        }
    }
    // W zamkniętej figurze ostatnia kreska przechodzi w pierwszą.
    if line.closed && begins && i % 2 == 0 && out.len() > 1 {
        let first = out.remove(0);
        out.last_mut().unwrap().points.extend(first.points);
    }
    out
}

/// Bufor pokrycia: dla każdego piksela zmiana pola względem lewego sąsiada.
#[derive(Default)]
pub struct Coverage {
    w: usize,
    sums: Vec<f32>,
    /// Zakres zmienionych komórek wiersza.
    spans: Vec<(u32, u32)>,
}

impl Coverage {
    /// Liczy dokładne pole ścieżki w pikselach obszaru o początku w `x, y`.
    pub fn draw(&mut self, edges: &[[f32; 4]], (x, y): (i32, i32), w: usize, h: usize) {
        self.w = w;
        self.sums.clear();
        self.sums.resize((w + 2) * h, 0.0);
        self.spans.clear();
        self.spans.resize(h, (u32::MAX, 0));
        let (ox, oy, right, bottom) = (x as f32, y as f32, w as f32, h as f32);
        for e in edges {
            let (dir, [x0, y0, x1, y1]) = if e[1] < e[3] { (1.0, *e) } else { (-1.0, [e[2], e[3], e[0], e[1]]) };
            let (mut x0, mut y0, x1, y1) = (x0 - ox, y0 - oy, x1 - ox, y1 - oy);
            if y1 <= 0.0 || y0 >= bottom || x0.min(x1) >= right {
                continue;
            }
            let slope = (x1 - x0) / (y1 - y0);
            if y0 < 0.0 {
                (x0, y0) = (x0 - y0 * slope, 0.0);
            }
            let y1 = y1.min(bottom);
            // Na lewo od obszaru liczy się tylko wysokość krawędzi, a na prawo nic.
            let mut cuts = [y0, y1, y1, y1];
            if slope != 0.0 {
                let mut at = [y0 - x0 / slope, y0 + (right - x0) / slope].map(|c| if c.is_finite() { c.clamp(y0, y1) } else { y1 });
                at.sort_by(f32::total_cmp);
                cuts = [y0, at[0], at[1], y1];
            }
            for c in cuts.windows(2).filter(|c| c[1] > c[0]) {
                let at = |y: f32| x0 + (y - y0) * slope;
                let middle = at((c[0] + c[1]) / 2.0);
                if middle < 0.0 {
                    self.edge(0.0, c[0], 0.0, c[1], dir);
                } else if middle < right {
                    self.edge(at(c[0]).clamp(0.0, right), c[0], at(c[1]).clamp(0.0, right), c[1], dir);
                }
            }
        }
    }

    fn edge(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, dir: f32) {
        let slope = (x1 - x0) / (y1 - y0);
        let (lo, hi) = (x0.min(x1), x0.max(x1));
        let mut x = x0;
        for row in y0 as usize..(y1.ceil() as usize).min(self.spans.len()) {
            let dy = (y1.min((row + 1) as f32) - y0.max(row as f32)).max(0.0);
            let next = (x + slope * dy).clamp(lo, hi);
            let (a, b) = if x < next { (x, next) } else { (next, x) };
            let d = dy * dir;
            let first = a as usize;
            let cells = &mut self.sums[row * (self.w + 2)..][..self.w + 2];
            let last = (b.ceil() as usize).max(first + 1);
            if last == first + 1 {
                // Cały odcinek w jednym pikselu: pole to trapez.
                let right = (a + b) / 2.0 - first as f32;
                cells[first] += d * (1.0 - right);
                cells[first + 1] += d * right;
            } else {
                let k = 1.0 / (b - a);
                let head = 1.0 - (a - first as f32);
                let start = 0.5 * k * head * head;
                let tail = b - (last - 1) as f32;
                let end = 0.5 * k * tail * tail;
                cells[first] += d * start;
                if last == first + 2 {
                    cells[first + 1] += d * (1.0 - start - end);
                } else {
                    let second = k * (1.5 - (a - first as f32));
                    cells[first + 1] += d * (second - start);
                    cells[first + 2..last - 1].iter_mut().for_each(|c| *c += d * k);
                    let before = second + (last - first - 3) as f32 * k;
                    cells[last - 1] += d * (1.0 - before - end);
                }
                cells[last] += d * end;
            }
            let span = &mut self.spans[row];
            *span = (span.0.min(first as u32), span.1.max(last as u32 + 1));
            x = next;
        }
    }

    /// Podaje kolejne odcinki wiersza o stałym pokryciu od 0 do 255.
    pub fn row(&self, row: usize, even_odd: bool, crisp: bool, mut f: impl FnMut(std::ops::Range<usize>, u32)) {
        let (lo, hi) = self.spans[row];
        let (lo, hi) = (lo as usize, (hi as usize).min(self.w));
        if lo >= hi {
            return;
        }
        let cells = &self.sums[row * (self.w + 2)..][..self.w];
        let (mut sum, mut start, mut level) = (0.0f32, lo, 0);
        for (i, c) in cells[..hi].iter().enumerate().skip(lo) {
            if *c == 0.0 {
                continue;
            }
            sum += c;
            let a = sum.abs();
            let a = if !even_odd { a.min(1.0) } else if a % 2.0 > 1.0 { 2.0 - a % 2.0 } else { a % 2.0 };
            let new = if crisp { if a >= 0.5 { 255 } else { 0 } } else { (a * 255.0 + 0.5) as u32 };
            if new != level {
                if level > 0 && i > start {
                    f(start..i, level);
                }
                (start, level) = (i, new);
            }
        }
        // Reszta wiersza ma już stałe pokrycie, także gdy prawa krawędź leży poza obszarem.
        if level > 0 {
            f(start..self.w, level);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::IDENTITY;

    /// Pokrycie obszaru 20×20 w skali od 0 do 255.
    fn cover(edges: &Edges, even_odd: bool) -> Vec<u32> {
        let mut c = Coverage::default();
        c.draw(&edges.list, (0, 0), 20, 20);
        let mut out = vec![0; 400];
        (0..20).for_each(|y| c.row(y, even_odd, false, |r, k| out[y * 20 + r.start..y * 20 + r.end].fill(k)));
        out
    }
    fn area(edges: &Edges) -> f32 {
        cover(edges, false).iter().sum::<u32>() as f32 / 255.0
    }
    fn screen() -> Edges {
        Edges::new(Rect::new(0.0, 0.0, 20.0, 20.0))
    }
    fn filled(p: &Path) -> Edges {
        let mut e = screen();
        e.fill(p, &IDENTITY);
        e
    }
    fn stroked(p: &Path, s: Stroke) -> Edges {
        let mut e = screen();
        e.stroke(p, &s, &IDENTITY);
        e
    }
    fn line(points: &[Point]) -> Path {
        let mut p = Path::default();
        p.move_to(points[0]);
        points[1..].iter().for_each(|q| p.line_to(*q));
        p
    }
    fn pen(width: f32, cap: LineCap, join: LineJoin) -> Stroke {
        Stroke { width, cap, join, miter: 4.0, dashes: vec![], offset: 0.0, dots: true }
    }
    fn near(a: f32, b: f32, what: &str) {
        assert!((a - b).abs() < 0.3 + b * 0.015, "{what}: {a} zamiast {b}");
    }

    #[test]
    fn dokladne_pole() {
        let c = cover(&filled(&Path::rect(2.5, 3.25, 4.0, 2.0, 0.0, 0.0)), false);
        assert_eq!((c[3 * 20 + 2], c[3 * 20 + 3], c[4 * 20 + 3], c[5 * 20 + 6], c[6 * 20 + 3]), (96, 191, 255, 32, 0));
        near(area(&filled(&Path::ellipse(10.0, 10.0, 8.0, 5.0))), PI * 40.0, "elipsa");
        near(area(&filled(&line(&[(1.0, 1.0), (19.0, 4.0), (6.0, 18.5)]))), 0.5 * (18.0 * 17.5 - 5.0 * 3.0), "trójkąt");
        near(area(&filled(&Path::rect(1.0, 1.0, 18.0, 18.0, 4.0, 4.0))), 324.0 - 16.0 * (4.0 - PI), "zaokrąglenie");
    }

    /// A path is left out only when nothing of it can be seen.
    #[test]
    fn a_path_beside_the_clip() {
        for (x, y) in [(-9.0, 5.0), (25.0, 5.0), (5.0, -9.0), (5.0, 25.0)] {
            assert!(filled(&Path::rect(x, y, 4.0, 4.0, 1.0, 1.0)).list.is_empty());
            // Half of the line reaches a pixel into the clip.
            let side = stroked(&Path::rect(x, y, 4.0, 4.0, 0.0, 0.0), pen(12.0, LineCap::Butt, LineJoin::Miter));
            assert!(area(&side) > 9.0, "{x} {y}: {}", area(&side));
        }
        near(area(&filled(&Path::rect(-5.0, -5.0, 30.0, 30.0, 0.0, 0.0))), 400.0, "around the clip");
    }

    #[test]
    fn przycinanie_do_obszaru() {
        // Figura wystaje z każdej strony, a w środku widać tylko jej część.
        near(area(&filled(&Path::rect(-100.0, -50.0, 1000.0, 60.0, 0.0, 0.0))), 200.0, "prostokąt");
        near(area(&filled(&line(&[(-10.0, 0.0), (30.0, 0.0), (10.0, 20.0)]))), 300.0, "trójkąt");
        near(area(&filled(&Path::ellipse(0.0, 0.0, 10.0, 10.0))), PI * 25.0, "ćwiartka");
        assert_eq!(area(&filled(&Path::rect(30.0, 0.0, 10.0, 10.0, 0.0, 0.0))), 0.0);
        assert_eq!(area(&filled(&line(&[(f32::NAN, 0.0), (f32::INFINITY, 5.0), (3.0, 1e30)]))), 0.0);
    }

    #[test]
    fn reguly_wypelniania() {
        let mut p = Path::rect(2.0, 2.0, 10.0, 10.0, 0.0, 0.0);
        p.extend(&Path::rect(4.0, 4.0, 6.0, 6.0, 0.0, 0.0), &IDENTITY);
        let sum = |c: Vec<u32>| c.iter().sum::<u32>() / 255;
        assert_eq!((sum(cover(&filled(&p), false)), sum(cover(&filled(&p), true))), (100, 64));
        // Odwrócony kierunek robi dziurę także przy `nonzero`.
        let mut p = Path::rect(2.0, 2.0, 10.0, 10.0, 0.0, 0.0);
        p.extend(&line(&[(4.0, 4.0), (4.0, 10.0), (10.0, 10.0), (10.0, 4.0)]), &IDENTITY);
        assert_eq!(sum(cover(&filled(&p), false)), 64);
    }

    #[test]
    fn luki() {
        let arc = |large, sweep, to| {
            let mut p = Path::default();
            p.move_to((5.0, 10.0));
            p.arc_to(5.0, 5.0, 0.0, large, sweep, to);
            area(&filled(&p))
        };
        near(arc(false, true, (15.0, 10.0)), PI * 12.5, "półkole");
        let small = 25.0 * (PI / 4.0 - 0.5);
        near(arc(false, true, (10.0, 5.0)), small, "mały łuk");
        near(arc(true, true, (10.0, 5.0)), PI * 25.0 - small, "duży łuk");
        let mut p = Path::default();
        p.move_to((5.0, 10.0));
        p.arc_to(1.0, 1.0, 30.0, false, false, (15.0, 10.0));
        near(area(&filled(&p)), PI * 12.5, "za mały promień");
    }

    #[test]
    fn obrys() {
        use {LineCap::*, LineJoin::*};
        let flat = line(&[(5.0, 10.0), (15.0, 10.0)]);
        near(area(&stroked(&flat, pen(4.0, Butt, Miter))), 40.0, "prosty koniec");
        near(area(&stroked(&flat, pen(4.0, Square, Miter))), 56.0, "kwadratowy koniec");
        near(area(&stroked(&flat, pen(4.0, LineCap::Round, Miter))), 40.0 + 4.0 * PI, "okrągły koniec");
        let corner = line(&[(4.0, 14.0), (14.0, 14.0), (14.0, 4.0)]);
        near(area(&stroked(&corner, pen(4.0, Butt, Miter))), 80.0, "ostry róg");
        near(area(&stroked(&corner, pen(4.0, Butt, Bevel))), 78.0, "ścięty róg");
        near(area(&stroked(&corner, pen(4.0, Butt, LineJoin::Round))), 76.0 + PI, "okrągły róg");
        near(area(&stroked(&corner, Stroke { miter: 1.0, ..pen(4.0, Butt, Miter) })), 78.0, "limit ostrza");
        near(area(&stroked(&Path::ellipse(10.0, 10.0, 7.0, 7.0), pen(2.0, Butt, Miter))), PI * 28.0, "okrąg");
        near(area(&stroked(&Path::rect(4.0, 4.0, 10.0, 10.0, 0.0, 0.0), pen(2.0, Butt, Miter))), 80.0, "kwadrat");
        near(area(&stroked(&line(&[(5.0, 5.0), (5.0, 5.0)]), pen(4.0, LineCap::Round, Miter))), 4.0 * PI, "kropka");
        // Zawrócenie w miejscu i powtórzone punkty nie mogą dać dziur.
        near(area(&stroked(&line(&[(5.0, 10.0), (15.0, 10.0), (15.0, 10.0), (5.0, 10.0)]), pen(4.0, Butt, Miter))), 40.0, "zawrócenie");
        assert_eq!(area(&stroked(&flat, pen(0.0, Butt, Miter))), 0.0);
    }

    #[test]
    fn kreski() {
        let dashed = |dashes: &[f32], offset| {
            let s = Stroke { dashes: dashes.to_vec(), offset, ..pen(2.0, LineCap::Butt, LineJoin::Miter) };
            area(&stroked(&line(&[(2.0, 10.0), (18.0, 10.0)]), s))
        };
        near(dashed(&[2.0, 2.0], 0.0), 16.0, "równe");
        near(dashed(&[3.0], 0.0), 18.0, "nieparzyste");
        near(dashed(&[4.0, 12.0], 2.0), 2.0 * 2.0 + 2.0 * 2.0, "przesunięcie");
        near(dashed(&[4.0, 12.0], -2.0), 2.0 * 4.0, "ujemne przesunięcie");
        near(dashed(&[0.0, 0.0], 0.0), 32.0, "same zera");
        near(dashed(&[1e-9, 1e-9], 0.0), 32.0, "złośliwe");
        let s = Stroke { dashes: vec![5.0, 5.0], offset: 2.0, ..pen(2.0, LineCap::Butt, LineJoin::Miter) };
        near(area(&stroked(&Path::rect(4.0, 4.0, 10.0, 10.0, 0.0, 0.0), s)), 40.0, "zamknięta figura");
    }
}
