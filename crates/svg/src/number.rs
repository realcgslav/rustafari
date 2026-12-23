//! Liczby, dane ścieżek i przekształcenia w składni SVG.

use rf_css::{Units, values::Cur};
use rf_render::{IDENTITY, Matrix, Path, Point, mul};

/// Czyta liczby rozdzielone spacjami lub przecinkami. Znak i kropka też zaczynają nową liczbę.
pub struct Numbers<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Numbers<'a> {
    pub fn new(src: &'a str) -> Self {
        Numbers { src, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_whitespace() || b == b',') {
            self.pos += 1;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let b = self.peek().filter(|b| b.is_ascii_alphabetic())?;
        self.pos += 1;
        Some(b)
    }

    /// Flaga łuku: jedna cyfra, po której liczba może stać bez odstępu.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let b = self.peek().filter(|b| matches!(b, b'0' | b'1'))?;
        self.pos += 1;
        Some(b == b'1')
    }

    fn point(&mut self) -> Option<Point> {
        Some((self.next()?, self.next()?))
    }
}

impl Iterator for Numbers<'_> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        self.skip();
        let b = &self.src.as_bytes()[self.pos..];
        let at = |i: usize| b.get(i).copied().unwrap_or(0);
        let digits = |mut i: usize| {
            while at(i).is_ascii_digit() {
                i += 1;
            }
            i
        };
        let sign = matches!(at(0), b'+' | b'-') as usize;
        let mut end = digits(sign);
        let mut any = end > sign;
        if at(end) == b'.' {
            let fraction = digits(end + 1);
            any |= fraction > end + 1;
            end = fraction;
        }
        if !any {
            return None;
        }
        if matches!(at(end), b'e' | b'E') {
            let from = end + 1 + matches!(at(end + 1), b'+' | b'-') as usize;
            if digits(from) > from {
                end = digits(from);
            }
        }
        let v = self.src[self.pos..self.pos + end].parse::<f32>().ok().filter(|v| v.is_finite());
        self.pos += end;
        v
    }
}

/// Atrybut `d`. Błąd kończy ścieżkę w tym miejscu, a wcześniejsza część zostaje.
pub fn path(d: &str) -> Path {
    let mut out = Path::default();
    commands(&mut Numbers::new(d), &mut out);
    out
}

fn commands(n: &mut Numbers, out: &mut Path) -> Option<()> {
    let (mut at, mut start): (Point, Point) = ((0.0, 0.0), (0.0, 0.0));
    // Punkt kontrolny poprzedniej krzywej i jej stopień, potrzebne skrótom `S` i `T`.
    let mut control: Option<(Point, u8)> = None;
    let mut command = n.command().filter(|c| c.eq_ignore_ascii_case(&b'm'))?;
    loop {
        let (kind, relative) = (command.to_ascii_uppercase(), command.is_ascii_lowercase());
        let base = if relative { at } else { (0.0, 0.0) };
        let shift = |p: Point| (p.0 + base.0, p.1 + base.1);
        let reflected = |degree: u8| match control {
            Some((c, d)) if d == degree => (2.0 * at.0 - c.0, 2.0 * at.1 - c.1),
            _ => at,
        };
        let mut next = None;
        match kind {
            b'M' => {
                at = shift(n.point()?);
                start = at;
                out.move_to(at);
                // Kolejne pary po `M` to zwykłe odcinki.
                command = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                at = shift(n.point()?);
                out.line_to(at);
            }
            b'H' => {
                at.0 = n.next()? + base.0;
                out.line_to(at);
            }
            b'V' => {
                at.1 = n.next()? + base.1;
                out.line_to(at);
            }
            b'C' | b'S' => {
                let a = if kind == b'C' { shift(n.point()?) } else { reflected(3) };
                let (b, p) = (shift(n.point()?), shift(n.point()?));
                out.cubic_to(a, b, p);
                (next, at) = (Some((b, 3)), p);
            }
            b'Q' | b'T' => {
                let c = if kind == b'Q' { shift(n.point()?) } else { reflected(2) };
                let p = shift(n.point()?);
                out.quad_to(c, p);
                (next, at) = (Some((c, 2)), p);
            }
            b'A' => {
                let (rx, ry, turn) = (n.next()?, n.next()?, n.next()?);
                let (large, sweep) = (n.flag()?, n.flag()?);
                at = shift(n.point()?);
                out.arc_to(rx, ry, turn, large, sweep, at);
            }
            b'Z' => {
                out.close();
                at = start;
            }
            _ => return None,
        }
        control = next;
        n.skip();
        match n.peek() {
            None => return Some(()),
            Some(b) if b.is_ascii_alphabetic() => {
                command = b;
                n.pos += 1;
            }
            // Po `Z` musi przyjść nowe polecenie.
            Some(_) if kind == b'Z' => return None,
            Some(_) => {}
        }
        if kind == b'Z' && !matches!(command.to_ascii_uppercase(), b'M' | b'Z') {
            out.move_to(start);
        }
    }
}

pub fn points(s: &str, close: bool) -> Path {
    let mut out = Path::default();
    let mut n = Numbers::new(s);
    if let Some(p) = n.point() {
        out.move_to(p);
        while let Some(p) = n.point() {
            out.line_to(p);
        }
        if close {
            out.close();
        }
    }
    out
}

/// Atrybut `transform`. W odróżnieniu od CSS liczby nie mają jednostek, a obrót może mieć środek.
pub fn transform(s: &str) -> Matrix {
    let mut m = IDENTITY;
    let mut rest = s;
    while let Some((name, tail)) = rest.split_once('(') {
        let Some((args, tail)) = tail.split_once(')') else { break };
        rest = tail;
        let v: Vec<f32> = Numbers::new(args).collect();
        let or = |i: usize, d: f32| v.get(i).copied().unwrap_or(d);
        let step = match (name.trim_matches(|c: char| c == ',' || c.is_whitespace()), v.len()) {
            (_, 0) => continue,
            ("translate", _) => [1.0, 0.0, 0.0, 1.0, v[0], or(1, 0.0)],
            ("scale", _) => [v[0], 0.0, 0.0, or(1, v[0]), 0.0, 0.0],
            ("rotate", _) => {
                let (sin, cos) = v[0].to_radians().sin_cos();
                let (x, y) = (or(1, 0.0), or(2, 0.0));
                [cos, sin, -sin, cos, x - cos * x + sin * y, y - sin * x - cos * y]
            }
            ("skewX", _) => [1.0, 0.0, v[0].to_radians().tan(), 1.0, 0.0, 0.0],
            ("skewY", _) => [1.0, v[0].to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            ("matrix", 6) => [v[0], v[1], v[2], v[3], v[4], v[5]],
            _ => continue,
        };
        m = mul(&m, &step);
    }
    m
}

/// Długość z atrybutu: liczba bez jednostki, jednostka CSS albo procent `base`.
pub fn length(s: &str, em: f32, base: f32) -> Option<f32> {
    // Prawie wszystkie atrybuty to zwykłe liczby.
    if let Ok(v) = s.trim().parse::<f32>() {
        return Some(v).filter(|v| v.is_finite());
    }
    let mut c = Cur::new(s, Units { em, rem: 16.0, viewport: (0.0, 0.0) });
    c.number().or_else(|| c.len().map(|l| l.resolve(base))).filter(|v| c.done() && v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liczby() {
        let v: Vec<f32> = Numbers::new("1-2.5.5e1,-.25 +3e-1,7e").collect();
        assert_eq!(v, [1.0, -2.5, 5.0, -0.25, 0.3, 7.0]);
        assert_eq!(length("50%", 16.0, 80.0), Some(40.0));
        assert_eq!((length("2em", 10.0, 0.0), length(" 3 ", 0.0, 0.0), length("x", 0.0, 0.0), length("NaN", 0.0, 0.0)), (Some(20.0), Some(3.0), None, None));
    }

    #[test]
    fn dane_sciezki() {
        let p = |d: &str| path(d);
        assert_eq!(p("M1 2h3v4H1z"), p("m1,2 3,0 0 4L1 6Z"));
        assert_eq!(p("M0 0C1 1 2 1 3 0S5-1 6 0"), p("M0 0c1 1 2 1 3 0C4-1 5-1 6 0"));
        assert_eq!(p("M0 0Q1 1 2 0T4 0"), p("M0 0q1 1 2 0Q3-1 4 0"));
        assert_eq!(p("M0 0a5 5 0 016 6"), p("M0 0A5 5 0 0 1 6 6"));
        // Po zamknięciu rysowanie wraca do początku części.
        assert_eq!(p("M5 5h1v1zl2 2"), p("M5 5h1v1zM5 5L7 7"));
        // Błąd zostawia to, co było przed nim.
        assert_eq!(p("M0 0L5 5L6 x 9"), p("M0 0L5 5"));
        for d in ["", "L1 1", "x", "M", "M1", "zzz", "M0 0a", "M0 0A1 1 0 2 0 1 1"] {
            assert!(p(d).is_empty(), "{d}");
        }
    }

    #[test]
    fn przeksztalcenia() {
        let at = |s: &str, p| {
            let (x, y) = rf_render::apply(&transform(s), p);
            ((x * 100.0).round() / 100.0, (y * 100.0).round() / 100.0)
        };
        assert_eq!(at("translate(10) scale(2)", (1.0, 3.0)), (12.0, 6.0));
        assert_eq!(at("rotate(90 5,5)", (10.0, 5.0)), (5.0, 10.0));
        assert_eq!(at("matrix(1 0 0 1 4 5), skewX(45)", (1.0, 1.0)), (6.0, 6.0));
        assert_eq!(at("foo(1) scale() translate(1 1", (1.0, 1.0)), (1.0, 1.0));
    }
}
